//! proc/sqlite: regressions for Astra review P17 (docs/reviews/astra-p17.md),
//! adapted from the reviewer's reproductions.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Duration;
use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, LocalTransport};
use ud_core::clock::Clock;
use ud_core::evidence::Axis;
use ud_exec::{ExecError, recover, run_batch};
use ud_store::{DispatchRefusal, DispatchRequest, Store};

const RES: &str = "demo-local/npm_global";
const CLAIM: &str = "review-claim";

fn setup() -> (tempfile::TempDir, Store, Tool, String) {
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
    (d, s, t, b)
}

fn ready(s: &Store, b: &str, i: &str, resource: &str) {
    s.claim_with_resources(
        b,
        i,
        CLAIM,
        t0() + Duration::hours(1),
        &[resource.into()],
        t0(),
    )
    .unwrap();
    assert!(s.transition(b, i, "claimed", "ready", None, t0()).unwrap());
}

fn request<'a>(
    b: &'a str,
    sha: &'a str,
    claim: &'a str,
    resources: &'a [String],
) -> DispatchRequest<'a> {
    DispatchRequest {
        batch_id: b,
        item_id: "i1",
        claim_id: claim,
        step_id: "i1.s1",
        step_index: 0,
        resources,
        expected_sha: sha,
    }
}

fn sha(s: &Store, b: &str) -> String {
    ud_core::canonical::hex(&s.load_snapshot(b).unwrap().unwrap().1)
}

/// C1: the dispatch decision's clock is read while the write lock is held,
/// so time spent waiting for SQLite counts against expiry.
#[test]
fn dispatch_reads_the_clock_inside_its_transaction() {
    struct LockProbe {
        db: std::path::PathBuf,
        locked: AtomicBool,
    }
    impl Clock for LockProbe {
        fn now_utc(&self) -> chrono::DateTime<chrono::Utc> {
            let raw = rusqlite::Connection::open(&self.db).unwrap();
            raw.busy_timeout(std::time::Duration::ZERO).unwrap();
            let held = raw.execute_batch("BEGIN IMMEDIATE").is_err();
            if !held {
                raw.execute_batch("ROLLBACK").unwrap();
            }
            self.locked.store(held, Ordering::SeqCst);
            // Time passed while the caller waited: the approval expired.
            t0() + Duration::hours(30)
        }
        fn monotonic(&self) -> std::time::Instant {
            std::time::Instant::now()
        }
    }
    let (d, s, _t, b) = setup();
    ready(&s, &b, "i1", RES);
    let clock = LockProbe {
        db: d.path().join("state/desk.db"),
        locked: AtomicBool::new(false),
    };
    let sha = sha(&s, &b);
    let res = [RES.to_owned()];
    let r = s
        .begin_dispatch(&request(&b, &sha, CLAIM, &res), &clock)
        .unwrap();
    assert!(
        clock.locked.load(Ordering::SeqCst),
        "clock read outside the transaction"
    );
    assert_eq!(r, Err(DispatchRefusal::Expired));
    assert_eq!(s.dispatch_count(&b, "i1.s1").unwrap(), 0);
}

/// C2: dispatch requires this claim, a live lease and every hold.
#[test]
fn dispatch_requires_claim_lease_and_holds() {
    let (_d, s, _t, b) = setup();
    ready(&s, &b, "i1", RES);
    let sha = sha(&s, &b);
    let res = [RES.to_owned()];
    let at = |t| clock_at(t);
    assert_eq!(
        s.begin_dispatch(&request(&b, &sha, "other", &res), &*at(t0()))
            .unwrap(),
        Err(DispatchRefusal::LostClaim)
    );
    assert_eq!(
        s.begin_dispatch(
            &request(&b, &sha, CLAIM, &res),
            &*at(t0() + Duration::hours(2))
        )
        .unwrap(),
        Err(DispatchRefusal::LeaseExpired)
    );
    let more = [RES.to_owned(), "demo-local/other".to_owned()];
    assert_eq!(
        s.begin_dispatch(&request(&b, &sha, CLAIM, &more), &*at(t0()))
            .unwrap(),
        Err(DispatchRefusal::MissingHold {
            resource: "demo-local/other".into()
        })
    );
    s.release_holds(&b, "i1", t0()).unwrap();
    assert!(matches!(
        s.begin_dispatch(&request(&b, &sha, CLAIM, &res), &*at(t0()))
            .unwrap(),
        Err(DispatchRefusal::MissingHold { .. })
    ));
    assert_eq!(s.dispatch_count(&b, "i1.s1").unwrap(), 0);
    // A lapsed lease is not renewed.
    assert!(
        !s.renew_lease(
            &b,
            "i1",
            CLAIM,
            Duration::hours(1),
            &*at(t0() + Duration::hours(2))
        )
        .unwrap()
    );
}

/// C3: recovery leaves alone an item that moved after it was listed.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn recovery_stale_row_cannot_release_running_step() {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let a = Tool::new(d.path(), "a", "1.0.0", "");
    let t = Tool::new(d.path(), "b", "1.0.0", "");
    let ia = item(
        "a",
        &a,
        "1.0.0",
        "1.1.0",
        vec![vec![a.install(), "1.1.0".into()]],
    );
    let mut ib = item(
        "b",
        &t,
        "1.0.0",
        "1.1.0",
        vec![vec![t.install(), "1.1.0".into()]],
    );
    ib.steps[0].resource = Some("demo-local/other".into());
    let b = approve(&s, vec![ia, ib], t0(), 24);
    s.set_batch_state(&b, &["approved"], "running").unwrap();
    ready(&s, &b, "i1", RES);
    dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    ready(&s, &b, "i2", "demo-local/other");
    let s2 = s.connection().unwrap();
    let b2 = b.clone();
    let fake = FakeTransport::new(move |_, _| {
        // Recovery has listed i2 as ready; it is dispatched while recovery
        // awaits i1's read-only probe.
        dispatch_at_t0(&s2, &b2, "i2", CLAIM, "demo-local/other", "i2.s1").unwrap();
        Ok(CmdOutput {
            code: Some(0),
            stdout: "1.0.0".into(),
            stderr: String::new(),
            program_path: None,
        })
    });
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    recover(&ctx(&s, &fake, &fetch, &*clock)).await.unwrap();
    assert_eq!(s.batch_item(&b, "i2").unwrap().unwrap().state, "dispatched");
    assert!(
        s.active_holds()
            .unwrap()
            .iter()
            .any(|h| h.item_id == "i2" && h.state == "held"),
        "recovery released a live dispatch's hold"
    );
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("running"));
}

/// C3: a worker whose item moved under it reports the loss, not success.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn live_worker_reports_lost_item_not_completion() {
    let (_d, s, t, b) = setup();
    let s2 = s.connection().unwrap();
    let b2 = b.clone();
    let install = t.install();
    let (user, uid) = me();
    let phase = AtomicBool::new(false);
    let fake = FakeTransport::new(move |_, argv| {
        let value = if argv[0] == "id" {
            if argv[1] == "-un" {
                user.clone()
            } else {
                uid.to_string()
            }
        } else if argv[0] == install {
            // What recovery would write while the step is in flight.
            s2.mark_uncertain(&b2, "i1", "recovery", t0()).unwrap();
            s2.transition(&b2, "i1", "uncertain", "needs_decision", None, t0())
                .unwrap();
            phase.store(true, Ordering::SeqCst);
            String::new()
        } else if phase.load(Ordering::SeqCst) {
            "1.1.0".into()
        } else {
            "1.0.0".into()
        };
        Ok(CmdOutput {
            code: Some(0),
            stdout: value,
            stderr: String::new(),
            program_path: None,
        })
    });
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    let r = run_batch(&ctx(&s, &fake, &fetch, &*clock), &b).await;
    assert!(
        matches!(&r, Err(ExecError::LostItem { state, .. }) if state == "needs_decision"),
        "{r:?}"
    );
    assert_eq!(
        s.batch_item(&b, "i1").unwrap().unwrap().state,
        "needs_decision"
    );
    assert_ne!(s.batch_state(&b).unwrap().as_deref(), Some("completed"));
    let holds = s.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].state, "quarantined", "late exit released nothing");
    let events = s.item_events(&b).unwrap();
    assert!(events.iter().any(|e| e.2 == "late_exit"), "{events:?}");
}

/// C4: a crash just after `approved → running` is recovered.
#[tokio::test]
async fn recover_running_batch_with_pending_items() {
    let (_d, s, _t, b) = setup();
    s.set_batch_state(&b, &["approved"], "running").unwrap();
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = recover(&ctx(&s, &LocalTransport, &fetch, &*clock))
        .await
        .unwrap();
    assert_eq!(out, [(b.clone(), "i1".into(), "not_started".into())]);
    let it = s.batch_item(&b, "i1").unwrap().unwrap();
    assert_eq!(it.state, "not_started");
    assert_eq!(
        it.detail.as_deref(),
        Some("the executor stopped before this item started")
    );
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("failed"));
    // Running recovery again changes nothing.
    let again = recover(&ctx(&s, &LocalTransport, &fetch, &*clock))
        .await
        .unwrap();
    assert!(again.is_empty());
}

/// C4: a terminal item whose release and batch finalization were
/// interrupted is repaired; quarantine is untouched.
#[tokio::test]
async fn recover_repairs_interrupted_release_and_finalization() {
    let (_d, s, _t, b) = setup();
    s.set_batch_state(&b, &["approved"], "running").unwrap();
    ready(&s, &b, "i1", RES);
    let (id, _) = dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    s.finish_dispatch(id, Some(0), None, None, None, true, t0())
        .unwrap();
    s.transition(&b, "i1", "step_done", "verifying", None, t0())
        .unwrap();
    s.transition(&b, "i1", "verifying", "verified_installed", None, t0())
        .unwrap();
    // Crash before the release and the batch's final state.
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    recover(&ctx(&s, &LocalTransport, &fetch, &*clock))
        .await
        .unwrap();
    assert!(
        s.active_holds().unwrap().is_empty(),
        "terminal item's hold leaked"
    );
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("completed"));
}

#[tokio::test]
async fn recover_never_releases_quarantine() {
    let (_d, s, _t, b) = setup();
    s.set_batch_state(&b, &["approved"], "running").unwrap();
    ready(&s, &b, "i1", RES);
    dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    s.mark_uncertain(&b, "i1", "connection lost", t0()).unwrap();
    s.transition(&b, "i1", "uncertain", "needs_decision", None, t0())
        .unwrap();
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    recover(&ctx(&s, &LocalTransport, &fetch, &*clock))
        .await
        .unwrap();
    let holds = s.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].state, "quarantined");
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("failed"));
}

/// C5: a step killed by a signal may have left children running.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn signal_death_quarantines() {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let marker = d.path().join("survived");
    let gate = d.path().join("release-child");
    let body = format!(
        "(while [ ! -f '{}' ]; do sleep 0.02; done; echo alive > '{}') >/dev/null 2>&1 &\nkill -KILL $$",
        gate.display(),
        marker.display()
    );
    let t = Tool::new(d.path(), "a", "1.0.0", &body);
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
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&s, &LocalTransport, &fetch, &*clock), &b)
        .await
        .unwrap();
    let holds = s.active_holds().unwrap();
    std::fs::write(&gate, "").unwrap();
    for _ in 0..250 {
        if marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(marker.exists(), "the synthetic child survived");
    assert_eq!(out.items[0].1, "needs_decision", "{out:?}");
    assert!(
        holds.iter().any(|h| h.state == "quarantined"),
        "outcome={out:?}, holds={holds:?}"
    );
    let it = s.batch_item(&b, "i1").unwrap().unwrap();
    assert!(
        it.detail.unwrap().contains("killed by a signal"),
        "the reason names the signal"
    );
}

#[test]
fn finish_dispatch_refuses_a_bare_signal_exit() {
    let (_d, s, _t, b) = setup();
    ready(&s, &b, "i1", RES);
    let (id, _) = dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    assert!(
        s.finish_dispatch(id, None, None, None, None, true, t0())
            .is_err()
    );
    assert_eq!(s.batch_item(&b, "i1").unwrap().unwrap().state, "dispatched");
}

/// C6: dispatch history, holds, generations and events cannot be replaced,
/// rewritten or deleted.
#[test]
fn executor_history_is_append_only() {
    let (d, s, _t, b) = setup();
    ready(&s, &b, "i1", RES);
    let (id, _) = dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    s.mark_uncertain(&b, "i1", "connection lost", t0()).unwrap();
    let raw = rusqlite::Connection::open(d.path().join("state/desk.db")).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=ON; PRAGMA recursive_triggers=OFF;")
        .unwrap();
    let refused = |sql: &str| {
        let r = raw.execute_batch(sql);
        assert!(r.is_err(), "{sql} was accepted");
    };
    // Dispatches.
    refused(&format!(
        "INSERT OR REPLACE INTO dispatches(dispatch_id, batch_id, item_id, step_id, attempt, dispatched_at)
         VALUES ({id}, '{b}', 'i1', 'replacement', 1, '2026-10-26T10:00:00Z')"
    ));
    refused(&format!(
        "INSERT INTO dispatches(batch_id, item_id, step_id, attempt, dispatched_at)
         VALUES ('{b}', 'i1', '{b}/i1.s1', 1, '2026-10-26T10:00:00Z')
         ON CONFLICT(step_id) DO UPDATE SET item_id = 'other'"
    ));
    refused(&format!(
        "UPDATE dispatches SET step_id = 'moved' WHERE dispatch_id = {id}"
    ));
    refused(&format!(
        "UPDATE dispatches SET dispatched_at = '2026-01-01T00:00:00Z' WHERE dispatch_id = {id}"
    ));
    refused(&format!("DELETE FROM dispatches WHERE dispatch_id = {id}"));
    assert_eq!(s.dispatch_count(&b, "i1.s1").unwrap(), 1);
    // Exit recorded once.
    raw.execute_batch(&format!(
        "UPDATE dispatches SET exit_code = 0, finished_at = '2026-10-26T10:00:00Z' WHERE dispatch_id = {id}"
    ))
    .unwrap();
    refused(&format!(
        "UPDATE dispatches SET exit_code = 1 WHERE dispatch_id = {id}"
    ));
    // Holds.
    let h = s.active_holds().unwrap()[0].clone();
    let hid = h.hold_id;
    refused(&format!(
        "INSERT OR REPLACE INTO resource_holds(hold_id, resource, batch_id, item_id, state, since)
         VALUES ({hid}, 'x', '{b}', 'i1', 'released', '2026-10-26T10:00:00Z')"
    ));
    refused(&format!("DELETE FROM resource_holds WHERE hold_id = {hid}"));
    refused(&format!(
        "UPDATE resource_holds SET resource = 'x' WHERE hold_id = {hid}"
    ));
    refused(&format!(
        "UPDATE resource_holds SET quarantine_gen = 99 WHERE hold_id = {hid}"
    ));
    refused(&format!(
        "UPDATE resource_holds SET state = 'held' WHERE hold_id = {hid}"
    ));
    // Generations.
    refused(&format!(
        "INSERT OR REPLACE INTO resource_gens(resource, gen) VALUES ('{RES}', 0)"
    ));
    refused(&format!(
        "UPDATE resource_gens SET gen = 0 WHERE resource = '{RES}'"
    ));
    refused(&format!(
        "DELETE FROM resource_gens WHERE resource = '{RES}'"
    ));
    // Events.
    refused("UPDATE item_events SET detail = 'x'");
    refused("DELETE FROM item_events");
    refused(
        "INSERT OR REPLACE INTO item_events(seq, batch_id, item_id, at, kind, detail)
         VALUES (1, 'x', 'x', 'x', 'x', 'x')",
    );
    let h2 = s.active_holds().unwrap()[0].clone();
    assert_eq!(
        (h2.state.as_str(), h2.quarantine_gen),
        ("quarantined", h.quarantine_gen)
    );
}

/// C6: generations still increase through the store after the guards.
#[test]
fn quarantine_generation_increases() {
    let (d, s, _t, b) = setup();
    ready(&s, &b, "i1", RES);
    dispatch_at_t0(&s, &b, "i1", CLAIM, RES, "i1.s1").unwrap();
    s.mark_uncertain(&b, "i1", "lost", t0()).unwrap();
    let g1 = s.active_holds().unwrap()[0].quarantine_gen.unwrap();
    s.lift_quarantine(s.active_holds().unwrap()[0].hold_id, g1, t0())
        .unwrap();
    let t2 = Tool::new(d.path(), "c", "1.0.0", "");
    let b2 = approve(
        &s,
        vec![item(
            "c",
            &t2,
            "1.0.0",
            "1.1.0",
            vec![vec![t2.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    ready(&s, &b2, "i1", RES);
    dispatch_at_t0(&s, &b2, "i1", CLAIM, RES, "i1.s1").unwrap();
    s.mark_uncertain(&b2, "i1", "lost", t0()).unwrap();
    let g2 = s.active_holds().unwrap()[0].quarantine_gen.unwrap();
    assert_eq!(g2, g1 + 1);
}

/// C7: a frozen probe's result is published only under the probe revision
/// it was frozen with.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn verification_published_only_under_its_frozen_probe() {
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::templates::ProbeRegistry;
    use ud_store::Actor;
    for changed in [false, true] {
        let (_d, s, _t, b) = setup();
        let mut sources = CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n"
                .into(),
            records: vec!["id = \"a\"\nname = \"A\"\nkind = \"app\"\nhost = \"demo-local\"\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n".into()],
        };
        let cat = Catalog::from_sources(&sources, &ProbeRegistry::builtin()).unwrap();
        s.save_catalog(&cat, Actor::Owner, 0).unwrap();
        s.save_scope(&ud_store::ScopeSet::draft_from(&cat), Actor::Owner, 0)
            .unwrap();
        // The snapshot froze probe revision 1.
        assert_eq!(s.probe_rev("a", Axis::Installed).unwrap(), Some(1));
        if changed {
            sources.records[0] = sources.records[0].replace("\"node\"", "\"npm\"");
            let cat2 = Catalog::from_sources(&sources, &ProbeRegistry::builtin()).unwrap();
            s.save_catalog(&cat2, Actor::Owner, 1).unwrap();
            assert_eq!(s.probe_rev("a", Axis::Installed).unwrap(), Some(2));
        }
        let clock = clock_at(t0());
        let fetch = FixtureFetch::new();
        let out = run_batch(&ctx(&s, &LocalTransport, &fetch, &*clock), &b)
            .await
            .unwrap();
        assert_eq!(out.state, "completed");
        let obs = s.published("a", Axis::Installed).unwrap();
        if changed {
            assert!(obs.is_none(), "frozen result relabelled: {obs:?}");
        } else {
            let o = obs.expect("published under the frozen probe revision");
            assert_eq!(o.obs.parsed_version.as_deref(), Some("1.1.0"));
            assert!(o.obs.target.ends_with("(verification)"), "{o:?}");
        }
    }
}

/// C8: snapshots approved before the SSH destination fields existed keep
/// their canonical encoding and hash.
#[test]
fn legacy_destination_encoding_keeps_its_hash() {
    let (_d, s, _t, b) = setup();
    let (snap, sha) = s.load_snapshot(&b).unwrap().unwrap();
    let v = serde_json::to_value(&snap).unwrap();
    for it in v["items"].as_array().unwrap() {
        let dest = it["destination"].as_object().unwrap();
        for k in ["ssh_user", "ssh_host", "ssh_port"] {
            assert!(!dest.contains_key(k), "local destination encodes {k}");
        }
    }
    assert_eq!(ud_core::canonical::canonical_sha256(&v).unwrap(), sha);
}

/// C8, end to end: a version-9 database with a Task 10 snapshot migrates
/// and its snapshot still loads.
#[test]
fn task10_snapshot_survives_migration() {
    let d = private_tempdir();
    let src = reopen(&d.path().join("source"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &src,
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
    let (snap, _) = src.load_snapshot(&b).unwrap().unwrap();
    let old = serde_json::to_value(&snap).unwrap();
    let sha = ud_core::canonical::hex(&ud_core::canonical::canonical_sha256(&old).unwrap());
    let state = d.path().join("state");
    std::fs::create_dir(&state).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let raw = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    let migrations =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ud-store/src/migrations");
    let mut files: Vec<_> = std::fs::read_dir(migrations)
        .unwrap()
        .map(|r| r.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap() < "0010")
        .collect();
    files.sort();
    for f in files {
        raw.execute_batch(&std::fs::read_to_string(f).unwrap())
            .unwrap();
    }
    raw.execute_batch("PRAGMA user_version=9;").unwrap();
    let source_raw = rusqlite::Connection::open(d.path().join("source/desk.db")).unwrap();
    let plan_json: String = source_raw
        .query_row(
            "SELECT plan_json FROM plans WHERE plan_id = ?1",
            [&snap.plan_id],
            |r| r.get(0),
        )
        .unwrap();
    raw.execute(
        "INSERT INTO plans(plan_id, catalog_rev, created_at, plan_json) VALUES (?1, 1, ?2, ?3)",
        rusqlite::params![snap.plan_id, snap.approved_at.to_rfc3339(), plan_json],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO batches(batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'approved')",
        rusqlite::params![
            b,
            snap.plan_id,
            old.to_string(),
            sha,
            snap.approved_at.to_rfc3339(),
            snap.expires_at.to_rfc3339()
        ],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO batch_items(batch_id, item_id, host_id, record_id, state)
         VALUES (?1, 'i1', 'demo-local', 'a', 'approved')",
        [&b],
    )
    .unwrap();
    drop(raw);
    // As the store creates it: the desk refuses a database more open than
    // 0600 (DESIGN 5.7).
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            state.join("desk.db"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let s = reopen(&state);
    assert_eq!(s.batch_item(&b, "i1").unwrap().unwrap().state, "pending");
    let loaded = s.load_snapshot(&b);
    assert!(
        loaded.is_ok(),
        "Task 10 snapshot became corrupt: {loaded:?}"
    );
}
