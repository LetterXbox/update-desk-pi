//! proc/sqlite: durable dispatch (DESIGN 5.7, PLAN Task 21b).

mod common;

use chrono::Duration;
use common::*;
use ud_store::{DispatchRefusal, DispatchRequest, Store};

const RES: &str = "demo-local/npm_global";
const CLAIM: &str = "durable-claim";

#[test]
fn every_connection_synchronous_full() {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    assert_eq!(s.synchronous_level().unwrap(), 2);
    let other = s.connection().unwrap();
    assert_eq!(other.synchronous_level().unwrap(), 2);
    drop((s, other));
    let again = reopen(&d.path().join("state"));
    assert_eq!(again.synchronous_level().unwrap(), 2);
}

fn ready_batch() -> (tempfile::TempDir, Store, String) {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &s,
        vec![item(
            "a",
            &t,
            "1.0.0",
            "1.1.0",
            vec![vec![t.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    s.claim_with_resources(
        &b,
        "i1",
        CLAIM,
        t0() + Duration::hours(1),
        &[RES.into()],
        t0() - Duration::minutes(1),
    )
    .unwrap();
    assert!(
        s.transition(&b, "i1", "claimed", "ready", None, t0())
            .unwrap()
    );
    (d, s, b)
}

/// The clock may lag the high-water mark by five minutes (DESIGN 5.2), but
/// never reads earlier than the approval (DESIGN 5.7).
#[test]
fn dispatch_refused_before_approval_time() {
    let (_d, s, b) = ready_batch();
    let sha = ud_core::canonical::hex(&s.load_snapshot(&b).unwrap().unwrap().1);
    let res = [RES.to_owned()];
    let req = DispatchRequest {
        batch_id: &b,
        item_id: "i1",
        claim_id: CLAIM,
        step_id: "i1.s1",
        step_index: 0,
        resources: &res,
        expected_sha: &sha,
    };
    let early = clock_at(t0() - Duration::seconds(1));
    assert_eq!(
        s.begin_dispatch(&req, &*early).unwrap(),
        Err(DispatchRefusal::ClockMovedBackwards)
    );
    assert_eq!(s.dispatch_count(&b, "i1.s1").unwrap(), 0);
    let on_time = clock_at(t0());
    assert!(s.begin_dispatch(&req, &*on_time).unwrap().is_ok());
    assert_eq!(s.dispatch_count(&b, "i1.s1").unwrap(), 1);
}

/// `Store::open`, retrying briefly while another test's fork still holds an
/// inherited copy of the lock (see [`reopen`]).
fn open_settled(state: &std::path::Path) -> Result<Store, ud_store::StoreError> {
    for _ in 0..100 {
        match Store::open(state) {
            Err(ud_store::StoreError::AlreadyRunning) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r,
        }
    }
    Store::open(state)
}

/// DESIGN 5.7: the directory chain is made durable before anything is
/// dispatched; a failed directory fsync refuses startup.
#[test]
fn startup_refused_on_directory_fsync_failure() {
    let d = private_tempdir();
    let state = d.path().join("state");
    let before = ud_store::faults::dir_fsyncs_reached();
    ud_store::faults::fail_next_dir_fsync();
    assert!(!matches!(
        open_settled(&state),
        Ok(_) | Err(ud_store::StoreError::AlreadyRunning)
    ));
    assert!(
        ud_store::faults::dir_fsyncs_reached() > before,
        "the fault point was reached"
    );
    // Nothing was left half-open: the next start succeeds.
    reopen(&state);
}

// ---------------------------------------------------------------------
// Adoption (DESIGN 5.7, reviews P90-C2 and P91-C2).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_core::snapshot::Executor;
use ud_exec::{ExecError, StepStart, Supervisor, SupervisorConfig, recover, run_batch};

const LAUNCH: &str = "launch-a";

/// A state directory under a parent that can be moved.
fn moving_state() -> (tempfile::TempDir, PathBuf) {
    let d = private_tempdir();
    let parent = d.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(
        &parent,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    (d, parent.join("state"))
}

/// Moves the state directory's parent, so the identity changes.
fn moved(d: &tempfile::TempDir) -> PathBuf {
    let to = d.path().join("moved");
    // A copy, not a rename: a rename keeps the inode.
    std::fs::create_dir(&to).unwrap();
    std::fs::set_permissions(
        &to,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    let from = d.path().join("parent/state");
    let state = to.join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(
        &state,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    std::fs::copy(from.join("desk.db"), state.join("desk.db")).unwrap();
    state
}

/// Adopts `state`, retrying briefly as [`reopen`] does: another test's
/// fork may still hold an inherited copy of the lock until it execs.
fn adopt(state: &Path, restored: bool) -> ud_store::AdoptionPlan {
    for _ in 0..100 {
        match Store::open_for_adoption(state) {
            Err(ud_store::StoreError::AlreadyRunning) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => {
                return r
                    .unwrap()
                    .adopt(restored, t0() + Duration::hours(1))
                    .unwrap();
            }
        }
    }
    panic!("the store stayed locked");
}

fn tool_item(d: &Path, record: &str) -> ud_core::plan::PlanItem {
    let t = Tool::new(d, record, "1.0.0", "");
    item(
        record,
        &t,
        "1.0.0",
        "1.1.0",
        vec![vec![t.install(), "1.1.0".into()]],
    )
}

fn hold_reason(state: &Path, resource: &str) -> Option<String> {
    let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    c.query_row(
        "SELECT reason FROM resource_holds WHERE resource = ?1 AND state = 'quarantined'",
        [resource],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn adopt_stops_open_batches_and_quarantines_their_resources() {
    let (d, state) = moving_state();
    let (b1, b2);
    {
        let s = reopen(&state);
        b1 = approve(&s, vec![tool_item(d.path(), "a")], t0(), 24);
        b2 = approve(&s, vec![tool_item(d.path(), "b")], t0(), 24);
    }
    let state = moved(&d);
    assert!(matches!(
        open_settled(&state),
        Err(ud_store::StoreError::Refused(m)) if m.contains("state adopt")
    ));
    let plan = adopt(&state, false);
    let mut batches: Vec<_> = plan.batches.iter().map(|(b, _)| b.clone()).collect();
    batches.sort();
    let mut want = vec![b1.clone(), b2.clone()];
    want.sort();
    assert_eq!(batches, want);
    assert_eq!(plan.resources, [RES]);
    let s = reopen(&state);
    for b in [&b1, &b2] {
        assert_eq!(s.batch_state(b).unwrap().as_deref(), Some("stopped"));
        assert_eq!(s.batch_item(b, "i1").unwrap().unwrap().state, "not_started");
    }
    let holds = s.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].state, "quarantined");
    assert_eq!(holds[0].resource, RES);
    drop(s);
    assert_eq!(
        hold_reason(&state, RES).as_deref(),
        Some(ud_store::ADOPTION_REASON)
    );
}

#[test]
fn adopt_keeps_dispatch_records_uncertainty_and_quarantine() {
    let (d, state) = moving_state();
    let (b1, b2, gen_before);
    {
        let s = reopen(&state);
        // b1: a step dispatched and still open.
        b1 = approve(&s, vec![tool_item(d.path(), "a")], t0(), 24);
        s.claim_with_resources(
            &b1,
            "i1",
            CLAIM,
            t0() + Duration::hours(1),
            &[RES.into()],
            t0(),
        )
        .unwrap();
        assert!(
            s.transition(&b1, "i1", "claimed", "ready", None, t0())
                .unwrap()
        );
        dispatch_at_t0(&s, &b1, "i1", CLAIM, RES, "i1.s1").unwrap();
        // b2: already uncertain, its resource quarantined.
        b2 = approve(&s, vec![tool_item(d.path(), "b")], t0(), 24);
        let other = "demo-local/other";
        let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
        c.execute(
            "INSERT INTO resource_gens(resource, gen) VALUES (?1, 7)",
            [other],
        )
        .unwrap();
        c.execute(
            "INSERT INTO resource_holds(resource, batch_id, item_id, state, quarantine_gen, since)
             VALUES (?1, ?2, 'i1', 'quarantined', 7, '2026-10-29T00:00:00.000000Z')",
            rusqlite::params![other, b2],
        )
        .unwrap();
        gen_before = 7;
    }
    let state = moved(&d);
    adopt(&state, false);
    let s = reopen(&state);
    // The open dispatch is uncertain, and its record kept.
    assert_eq!(s.batch_item(&b1, "i1").unwrap().unwrap().state, "uncertain");
    assert_eq!(s.dispatch_count(&b1, "i1.s1").unwrap(), 1);
    // Its held resource is quarantined now; the existing quarantine is
    // unchanged.
    let holds = s.active_holds().unwrap();
    let get = |r: &str| holds.iter().find(|h| h.resource == r).unwrap().clone();
    assert_eq!(get(RES).state, "quarantined");
    assert_eq!(get(RES).batch_id, b1);
    let other = get("demo-local/other");
    assert_eq!(other.quarantine_gen, Some(gen_before));
    assert_eq!(other.batch_id, b2);
}

#[tokio::test]
async fn adoption_survives_restart_and_blocks_startup_start_and_step_next() {
    let (d, state) = moving_state();
    let (ordinary, supervised);
    {
        let s = reopen(&state);
        let conversation = s.start_conversation(LAUNCH, 0, t0()).unwrap();
        ordinary = approve(&s, vec![tool_item(d.path(), "a")], t0(), 24);
        supervised = approve_as(
            &s,
            vec![tool_item(d.path(), "b")],
            t0(),
            24,
            Executor::Assistant,
        );
        s.bind_delegation(&supervised, LAUNCH, conversation, 0, t0())
            .unwrap()
            .unwrap();
    }
    let state = moved(&d);
    adopt(&state, false);
    // Restarted twice: the adoption holds.
    drop(reopen(&state));
    let store = Arc::new(reopen(&state));
    let clock = clock_at(t0() + Duration::hours(2));
    let fetch = FixtureFetch::new();
    let c = ctx(&store, &LocalTransport, &fetch, &*clock);
    assert!(recover(&c).await.unwrap().is_empty());
    // Start refuses the stopped batch.
    assert!(matches!(
        run_batch(&c, &ordinary).await,
        Err(ExecError::NotApproved(s)) if s == "stopped"
    ));
    // `ud_step_next` refuses: the delegation was revoked.
    let sv = Supervisor::new(SupervisorConfig {
        store: store.clone(),
        transport: Arc::new(LocalTransport),
        fetch: Arc::new(FixtureFetch::new()),
        endpoints: Default::default(),
        clock: clock.clone(),
        redact: Arc::new(|s: &str| s.to_owned()),
        step_timeout: std::time::Duration::from_secs(60),
        probe_timeout: std::time::Duration::from_secs(10),
        lease: std::time::Duration::from_secs(600),
    });
    let started = sv.step_next(LAUNCH, &supervised, "call-1");
    assert!(
        !matches!(started, Ok(StepStart::Started(_))),
        "a step started after adoption"
    );
    for (b, step) in [(&ordinary, "i1.s1"), (&supervised, "i1.s1")] {
        assert_eq!(store.dispatch_count(b, step).unwrap(), 0);
    }
}

/// The backup was taken before a dispatch that then ran. Restored in
/// place, the item it shows as pending cannot run, and nothing it approved
/// can be approved again.
#[test]
fn restored_backup_pending_item_needs_new_approval_on_new_evidence() {
    let d = private_tempdir();
    let state = d.path().join("state");
    let dest = d.path().join("backups");
    std::fs::create_dir(&dest).unwrap();
    std::fs::set_permissions(
        &dest,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    ud_store::faults::pretend_filesystem(Some(0xEF53));
    let (b, backup);
    {
        let s = reopen(&state);
        b = approve(&s, vec![tool_item(d.path(), "a")], t0(), 24);
        backup = s.backup(&dest.join("before.db")).unwrap().path;
        // After the backup, the step is dispatched.
        s.claim_with_resources(
            &b,
            "i1",
            CLAIM,
            t0() + Duration::hours(1),
            &[RES.into()],
            t0(),
        )
        .unwrap();
        assert!(
            s.transition(&b, "i1", "claimed", "ready", None, t0())
                .unwrap()
        );
        dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    }
    // Restored in place: the backup shows the item pending.
    std::fs::remove_file(state.join("desk.db")).unwrap();
    std::fs::copy(&backup, state.join("desk.db")).unwrap();
    assert!(matches!(
        open_settled(&state),
        Err(ud_store::StoreError::Refused(m)) if m.contains("adopt --restored")
    ));
    let plan = adopt(&state, true);
    assert!(plan.needs_adoption);
    let s = reopen(&state);
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("stopped"));
    assert_eq!(
        s.batch_item(&b, "i1").unwrap().unwrap().state,
        "not_started"
    );
    // Its resource waits for the owner to check the host.
    let holds = s.active_holds().unwrap();
    assert!(
        holds
            .iter()
            .any(|h| h.resource == RES && h.state == "quarantined")
    );
    // Its plan is superseded: approving it again is refused, so any update
    // needs a new plan, rendered from checks made after the adoption.
    let plan_id = s.load_snapshot(&b).unwrap().unwrap().0.plan_id;
    let c = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    let superseded: Option<String> = c
        .query_row(
            "SELECT superseded_at FROM plans WHERE plan_id = ?1",
            [&plan_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(superseded.is_some());
}

// ---------------------------------------------------------------------
// Around the dispatch commit (DESIGN 5.7, review P92-C4). The fault is
// armed by the dispatch row's own step ID, which no other row holds, so it
// strikes that commit and no other. The tool's log counts the step's runs.

use ud_store::faults::{FileFault, FileWatch};

struct Run {
    _d: tempfile::TempDir,
    state: PathBuf,
    store: Arc<Store>,
    tool: Tool,
    batch: String,
    /// The supervisor, for a supervised batch.
    sv: Option<Arc<Supervisor>>,
}

impl Run {
    fn marker(&self) -> Vec<u8> {
        format!("{}/i1.s1", self.batch).into_bytes()
    }

    fn dispatches(&self) -> i64 {
        let c = rusqlite::Connection::open(self.state.join("desk.db")).unwrap();
        c.query_row(
            "SELECT COUNT(*) FROM dispatches WHERE step_id = ?1",
            [format!("{}/i1.s1", self.batch)],
            |r| r.get(0),
        )
        .unwrap()
    }
}

fn prepared(supervised: bool) -> Run {
    let d = private_tempdir();
    let state = d.path().join("state");
    let store = Arc::new(reopen(&state));
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let it = item(
        "a",
        &tool,
        "1.0.0",
        "1.1.0",
        vec![vec![tool.install(), "1.1.0".into()]],
    );
    let (batch, sv) = if supervised {
        let conversation = store.start_conversation(LAUNCH, 0, t0()).unwrap();
        let b = approve_as(&store, vec![it], t0(), 24, Executor::Assistant);
        store
            .bind_delegation(&b, LAUNCH, conversation, 0, t0())
            .unwrap()
            .unwrap();
        let sv = Supervisor::new(SupervisorConfig {
            store: store.clone(),
            transport: Arc::new(LocalTransport),
            fetch: Arc::new(FixtureFetch::new()),
            endpoints: Default::default(),
            clock: clock_at(t0()),
            redact: Arc::new(|s: &str| s.to_owned()),
            step_timeout: std::time::Duration::from_secs(60),
            probe_timeout: std::time::Duration::from_secs(10),
            lease: std::time::Duration::from_secs(600),
        });
        (b, Some(sv))
    } else {
        (approve(&store, vec![it], t0(), 24), None)
    };
    Run {
        _d: d,
        state,
        store,
        tool,
        batch,
        sv,
    }
}

/// Runs the batch's first step on another thread: the executor for an
/// ordinary batch, one `ud_step_next` for a supervised one. The result is
/// whether it reported success; a refusal or error is `false`.
/// Tests that run a step in this binary take this lock, so a process-wide
/// fault hook sees only its own test's dispatches (review P110-C3).
static STEPS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn steps_alone() -> std::sync::MutexGuard<'static, ()> {
    STEPS.lock().unwrap_or_else(|p| p.into_inner())
}

fn start(r: &Run) -> std::thread::JoinHandle<bool> {
    let store = r.store.clone();
    let b = r.batch.clone();
    let sv = r.sv.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            match sv {
                None => {
                    let fetch = FixtureFetch::new();
                    let clock = clock_at(t0());
                    let c = ctx(&store, &LocalTransport, &fetch, &*clock);
                    run_batch(&c, &b).await.is_ok()
                }
                Some(sv) => match sv.step_next(LAUNCH, &b, "call-1") {
                    Ok(StepStart::Started(rx)) => match rx.await {
                        Ok(Ok(a)) => !a.contains("error") && !a.contains("refused"),
                        _ => false,
                    },
                    Ok(StepStart::Answered(a)) => !a.contains("error"),
                    _ => false,
                },
            }
        })
    })
}

#[test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
fn dispatch_waits_for_commit_before_transport() {
    let _alone = steps_alone();
    for supervised in [false, true] {
        let r = prepared(supervised);
        let w = FileWatch::new(&r.state, &r.marker(), FileFault::HoldSync);
        let h = start(&r);
        assert!(
            w.wait_held(std::time::Duration::from_secs(60)),
            "supervised {supervised}: the dispatch commit was reached"
        );
        // Held: the dispatch is not committed, and the step has not run.
        assert_eq!(r.tool.log_lines(), 0, "supervised {supervised}");
        assert_eq!(r.dispatches(), 0, "supervised {supervised}");
        w.release();
        h.join().unwrap();
        assert_eq!(r.dispatches(), 1, "supervised {supervised}");
        assert_eq!(r.tool.log_lines(), 1, "supervised {supervised}");
    }
}

fn failed_commit_never_dispatches(fault: FileFault) {
    let _alone = steps_alone();
    for supervised in [false, true] {
        let r = prepared(supervised);
        let w = FileWatch::new(&r.state, &r.marker(), fault);
        let ok = start(&r).join().unwrap();
        assert_eq!(
            w.injected(),
            1,
            "supervised {supervised}: the fault was reached"
        );
        assert!(!ok, "supervised {supervised}: the failure was reported");
        assert_eq!(r.dispatches(), 0, "supervised {supervised}");
        assert_eq!(
            r.tool.log_lines(),
            0,
            "supervised {supervised}: the step never ran"
        );
    }
}

#[test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
fn dispatch_commit_write_failure_never_dispatches() {
    failed_commit_never_dispatches(FileFault::FailWrite);
}

#[test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
fn dispatch_commit_sync_failure_never_dispatches() {
    failed_commit_never_dispatches(FileFault::FailSync);
}

/// Review P110-C3: the two fault points VM stage A paused at sit where
/// PLAN says, for the ordinary executor and a supervised claim:
/// `dispatch.after_commit` once the dispatch is committed and before the
/// step runs, `dispatch.before_exit_record` once the step has run and
/// before its exit is recorded.
#[test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
fn dispatch_fault_points_sit_where_claimed() {
    use std::sync::Mutex;
    use ud_store::faults::{clear_failpoint_any, on_failpoint_any};
    type Seen = Arc<Mutex<Vec<(&'static str, i64, Option<i64>, usize)>>>;
    /// Clears both hooks however the test ends, before the lock is
    /// released and the fixture removed (review P111-C2).
    struct Cleared;
    impl Drop for Cleared {
        fn drop(&mut self) {
            clear_failpoint_any("dispatch.after_commit");
            clear_failpoint_any("dispatch.before_exit_record");
        }
    }
    let _alone = steps_alone();
    for supervised in [false, true] {
        let r = prepared(supervised);
        let seen: Seen = Arc::default();
        // Declared after the fixture, so dropped before it.
        let cleared = Cleared;
        for name in ["dispatch.after_commit", "dispatch.before_exit_record"] {
            let (seen, db) = (seen.clone(), r.state.join("desk.db"));
            let step = format!("{}/i1.s1", r.batch);
            let log = r.tool.dir.join(format!("log-{}", r.tool.name));
            on_failpoint_any(name, move || {
                let c = rusqlite::Connection::open(&db).unwrap();
                let (n, exit): (i64, Option<i64>) = c
                    .query_row(
                        "SELECT COUNT(*), MAX(exit_code) FROM dispatches WHERE step_id = ?1",
                        [&step],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap();
                let runs = std::fs::read_to_string(&log)
                    .map(|s| s.lines().count())
                    .unwrap_or(0);
                seen.lock().unwrap().push((name, n, exit, runs));
            });
        }
        let ok = start(&r).join().unwrap();
        drop(cleared);
        assert!(ok, "supervised {supervised}");
        assert_eq!(
            *seen.lock().unwrap(),
            [
                ("dispatch.after_commit", 1, None, 0),
                ("dispatch.before_exit_record", 1, None, 1),
            ],
            "supervised {supervised}: (point, dispatches, exit recorded, step runs)"
        );
        // Afterwards the exit is recorded.
        let c = rusqlite::Connection::open(r.state.join("desk.db")).unwrap();
        let exit: Option<i64> = c
            .query_row("SELECT exit_code FROM dispatches", [], |r| r.get(0))
            .unwrap();
        assert_eq!(exit, Some(0), "supervised {supervised}");
    }
}
