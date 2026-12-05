//! sqlite: the run state machine's record (PLAN Task 28 Part B; DESIGN
//! 14.5 *Steps*, 5.7; migration 0037): the append-only steps, the budget
//! moved forward only, ending with the lock quarantined, skipping an item,
//! and the runs a desk crash or an adoption interrupted.

mod common;

use chrono::Duration;
use common::*;
use ud_core::clock::TestClock;
use ud_store::{RunClaim, RunStart, Store};

const RUN: &str = "0123456789abcdef0123456789abcdef";
const RUN2: &str = "fedcba9876543210fedcba9876543210";
const LOCK: &str = "demo-local/machine";
const AT: &str = "2026-10-22T10:00:00.000000Z";

fn clock(secs: i64) -> TestClock {
    TestClock::new(t(secs))
}

fn running(f: &ClickFixture) {
    let c = clock(20);
    assert_eq!(
        f.store.claim_run("pb-1", "i1", RUN, &[], &c).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        f.store.start_run(RUN, Duration::hours(1), &c).unwrap(),
        RunStart::Started { .. }
    ));
}

fn raw(f: &ClickFixture) -> rusqlite::Connection {
    rusqlite::Connection::open(f.dir.path().join("desk.db")).unwrap()
}

fn refused_sql(c: &rusqlite::Connection, sql: &str) {
    assert!(c.execute_batch(sql).is_err(), "{sql} was accepted");
}

fn holds(store: &Store) -> Vec<(String, String)> {
    store
        .active_holds()
        .unwrap()
        .into_iter()
        .map(|h| (h.resource, h.state))
        .collect()
}

/// The record is append-only (review P202-C1's rule for every unique key:
/// the table's one, its primary key), written only while the run is
/// *running* or *uncertain*, and holds valid JSON.
#[test]
fn run_steps_are_append_only_and_written_only_while_the_run_runs() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    // Not before the run starts.
    assert!(f.store.record_run_step(RUN, "backup", "{}", t(20)).is_err());
    f.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    assert!(
        f.store.record_run_step(RUN, "backup", "{}", t(20)).is_err(),
        "claimed is not running"
    );
    f.store
        .start_run(RUN, Duration::hours(1), &clock(20))
        .unwrap();
    assert_eq!(
        f.store
            .record_run_step(RUN, "backup", "{\"phase\":\"begun\"}", t(21))
            .unwrap(),
        1
    );
    assert_eq!(
        f.store
            .record_run_step(RUN, "covered", "{\"manifest_sha256\":\"x\"}", t(22))
            .unwrap(),
        2
    );
    assert_eq!(
        f.store
            .record_run_step(RUN, "covered", "{\"manifest_sha256\":\"y\"}", t(23))
            .unwrap(),
        3
    );
    assert_eq!(
        f.store.run_covered(RUN).unwrap().as_deref(),
        Some("{\"manifest_sha256\":\"y\"}"),
        "the latest covered row is the run's covered set"
    );
    // Unknown kinds and invalid JSON are refused.
    assert!(f.store.record_run_step(RUN, "other", "{}", t(24)).is_err());
    assert!(f.store.record_run_step(RUN, "report", "{", t(24)).is_err());
    let c = raw(&f);
    let s = |v: &str| v.to_owned();
    // The one unique key, and its guard.
    let keys: Vec<(String, bool)> = {
        let mut q = c
            .prepare(
                "SELECT name, partial FROM pragma_index_list('run_steps') WHERE \"unique\" = 1",
            )
            .unwrap();
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .map(|(name, p)| {
                let cols: Vec<String> = c
                    .prepare(&format!(
                        "SELECT name FROM pragma_index_info('{name}') ORDER BY seqno"
                    ))
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                (cols.join(","), p)
            })
            .collect()
    };
    assert_eq!(keys, vec![(s("run_id,seq"), false)]);
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO run_steps(run_id, seq, kind, detail_json, at)
             VALUES ('{RUN}', 1, 'report', '{{}}', '{AT}')"
        ),
    );
    refused_sql(
        &c,
        &format!(
            "REPLACE INTO run_steps(run_id, seq, kind, detail_json, at)
             VALUES ('{RUN}', 2, 'report', '{{}}', '{AT}')"
        ),
    );
    refused_sql(&c, "UPDATE run_steps SET detail_json = '{}' WHERE seq = 1");
    refused_sql(&c, "DELETE FROM run_steps WHERE seq = 1");
    let steps = f.store.run_steps(RUN).unwrap();
    assert_eq!(
        steps.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(),
        vec!["backup", "covered", "covered"]
    );
    // An ended run's record is final.
    assert!(f.store.end_run(RUN, "updated", "ok", t(30)).unwrap());
    assert!(f.store.record_run_step(RUN, "report", "{}", t(31)).is_err());
    refused_sql(
        &c,
        &format!(
            "INSERT INTO run_steps(run_id, seq, kind, detail_json, at)
             VALUES ('{RUN}', 9, 'report', '{{}}', '{AT}')"
        ),
    );
}

/// The budget moves forward only, for a running run only, with the clock
/// read inside.
#[test]
fn run_budget_moves_forward_only() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f);
    let first = f.store.run(RUN).unwrap().unwrap().budget_until.unwrap();
    assert_eq!(first, t(20) + Duration::hours(1));
    // 20 minutes from now is before the hour: unchanged.
    assert_eq!(
        f.store.extend_run_budget(RUN, 20, &clock(60)).unwrap(),
        Some(first)
    );
    // From later, it moves.
    let later = t(3600) + Duration::minutes(20);
    assert_eq!(
        f.store.extend_run_budget(RUN, 20, &clock(3600)).unwrap(),
        Some(later)
    );
    assert_eq!(f.store.run(RUN).unwrap().unwrap().budget_until, Some(later));
    assert!(f.store.end_run(RUN, "updated", "ok", t(4000)).unwrap());
    assert_eq!(
        f.store.extend_run_budget(RUN, 20, &clock(5000)).unwrap(),
        None
    );
}

/// *Failed, not restored* ends the run and keeps its lock quarantined with
/// a new generation, in one transaction; never with a command running.
#[test]
fn ending_quarantined_keeps_the_lock_for_the_owner() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &i1,
        send_to: ud_store::SendTo {
            host_id: &i1.host_id,
            destination: &i1.destination,
            login: None,
            login_key_id: &i1.login_key_id,
        },
        tool_call_id: "t1",
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: Duration::minutes(15),
        not_after: None,
    };
    let id = format!("{:032x}", 7);
    f.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    assert_eq!(
        f.store
            .conclude_run(RUN, "failed_not_restored", "no", "{}", true, false, t(22))
            .unwrap(),
        ud_store::RunConclusion::NotEnded,
        "a command is running"
    );
    f.store.finish_command(&id, "{}", t(23)).unwrap();
    assert_eq!(
        f.store
            .conclude_run(
                RUN,
                "failed_not_restored",
                "the restore failed",
                "{}",
                true,
                false,
                t(24)
            )
            .unwrap(),
        ud_store::RunConclusion::Ended
    );
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.outcome.as_deref()),
        ("ended", Some("failed_not_restored"))
    );
    let h = f.store.active_holds().unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(
        (h[0].resource.as_str(), h[0].state.as_str()),
        (LOCK, "quarantined")
    );
    assert_eq!(h[0].quarantine_gen, Some(1), "the resource's first");
    // Another item of the account waits on it.
    f.click("pb-2", t(30));
    assert_eq!(
        f.store
            .claim_run("pb-2", "i1", RUN2, &[], &clock(31))
            .unwrap(),
        RunClaim::Waiting {
            resource: LOCK.into(),
            quarantined: true
        }
    );
    // Once only.
    assert_eq!(
        f.store
            .conclude_run(RUN, "failed_not_restored", "x", "{}", true, false, t(32))
            .unwrap(),
        ud_store::RunConclusion::NotEnded
    );
}

/// A skipped item is recorded ended, claiming nothing, and the id of the
/// run stored is returned; an item with a run is not skipped. A claimed
/// run that would resume (owner decision 46) is ended instead, under its
/// own id, which is the one returned (review P218-C3).
#[test]
fn skipping_an_item_claims_nothing() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f);
    assert_eq!(
        f.store
            .skip_item("pb-1", "i1", RUN2, "skipped_host_unknown", "x", t(21))
            .unwrap(),
        None
    );
    assert_eq!(
        f.store
            .skip_item("pb-1", "i2", RUN2, "skipped_host_unknown", "host", t(21))
            .unwrap()
            .as_deref(),
        Some(RUN2)
    );
    let r = f.store.item_run("pb-1", "i2").unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.outcome.as_deref(), r.run_id.as_str()),
        ("ended", Some("skipped_host_unknown"), RUN2)
    );
    assert_eq!(holds(&f.store), vec![(LOCK.to_owned(), "held".to_owned())]);
    assert!(
        f.store
            .skip_item("pb-1", "i9", RUN2, "x", "x", t(21))
            .is_err()
    );

    // A claimed run a restart left to resume keeps its id.
    let g = click_fixture();
    g.click("pb-1", t(10));
    g.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    g.store.recover_interrupted_runs(t(30)).unwrap();
    assert!(g.store.run_resumes(RUN).unwrap());
    let skipped = g
        .store
        .skip_item("pb-1", "i1", RUN2, "skipped_host_unknown", "host", t(31))
        .unwrap();
    assert_eq!(skipped.as_deref(), Some(RUN));
    let r = g.store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        (r.run_id.as_str(), r.state.as_str(), r.outcome.as_deref()),
        (RUN, "ended", Some("skipped_host_unknown"))
    );
    assert!(g.store.run(RUN2).unwrap().is_none(), "no second run");
}

/// 5.7 at the desk's start: a running run is uncertain, its running
/// commands too, its lock quarantined; a claimed one stays claimed with
/// its lock released, to resume (owner decision 46); ended and uncertain
/// runs are left as they are.
#[test]
fn interrupted_runs_are_recovered_never_replayed() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    f.click("pb-2", t(10));
    running(&f);
    f.store
        .claim_run("pb-1", "i2", RUN2, &[], &clock(20))
        .unwrap();
    let found = f.store.recover_interrupted_runs(t(40)).unwrap();
    assert_eq!(found.len(), 2);
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_eq!(
        f.store.run_steps(RUN).unwrap().last().unwrap().kind,
        "interrupted"
    );
    let other = f.store.run(RUN2).unwrap().unwrap();
    assert_eq!(
        (other.state.as_str(), other.outcome.as_deref()),
        ("claimed", None)
    );
    assert!(f.store.run_resumes(RUN2).unwrap());
    assert!(found.iter().any(|r| r.run_id == RUN2 && r.resumes));
    assert_eq!(
        holds(&f.store),
        vec![(LOCK.to_owned(), "quarantined".to_owned())]
    );
    assert!(f.store.recover_interrupted_runs(t(41)).unwrap().is_empty());
    // An uncertain run's record still takes rows (the owner's decision is
    // Task 29's).
    f.store.record_run_step(RUN, "report", "{}", t(42)).unwrap();
}

/// PLAN Task 28 Part C2: recovery makes a running run uncertain but
/// leaves its running command *running* in the ledger, with its stored
/// bound, for the follower the desk restarts; the command is found by its
/// own state, so a second start finds it again though its run is already
/// uncertain. An adoption still makes the command uncertain. The dispatch
/// finds the click batches with an item not yet taken up, oldest first.
#[test]
fn recovery_leaves_running_commands_for_their_followers() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    f.click("pb-2", t(11));
    assert_eq!(
        f.store.pending_click_batches().unwrap(),
        vec!["pb-1".to_owned(), "pb-2".to_owned()]
    );
    running(&f);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &i1,
        send_to: ud_store::SendTo {
            host_id: &i1.host_id,
            destination: &i1.destination,
            login: None,
            login_key_id: &i1.login_key_id,
        },
        tool_call_id: "t1",
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: Duration::minutes(15),
        not_after: None,
    };
    let id = format!("{:032x}", 9);
    f.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    let by = f.store.command_recovery(&id, t(500)).unwrap();
    assert_eq!(by, Some(t(500)));
    // `pb-1` still has `i2` to take up.
    assert_eq!(
        f.store.pending_click_batches().unwrap(),
        vec!["pb-1".to_owned(), "pb-2".to_owned()]
    );
    let found = f.store.recover_interrupted_runs(t(40)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(f.store.run(RUN).unwrap().unwrap().state, "uncertain");
    let cmd = f.store.command(&id).unwrap().unwrap();
    assert_eq!(
        (cmd.state.as_str(), cmd.recover_by),
        ("running", Some(t(500)))
    );
    assert_eq!(
        holds(&f.store),
        vec![(LOCK.to_owned(), "quarantined".to_owned())]
    );
    // A second start: no run to recover, the command found again.
    assert!(f.store.recover_interrupted_runs(t(41)).unwrap().is_empty());
    let left: Vec<String> = f
        .store
        .running_commands()
        .unwrap()
        .into_iter()
        .map(|c| c.command_id)
        .collect();
    assert_eq!(left, vec![id.clone()]);
    // Its follower ends it; nothing is left running.
    assert!(f.store.finish_command(&id, "{}", t(42)).unwrap());
    assert!(f.store.running_commands().unwrap().is_empty());

    // An adoption makes a running command uncertain.
    let g = click_fixture();
    let j1 = g.items().remove(0);
    g.click("pb-1", t(10));
    running(&g);
    let call = ud_store::CommandCall { item: &j1, ..call };
    g.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    g.store.adopt(false, t(40)).unwrap();
    assert_eq!(g.store.command(&id).unwrap().unwrap().state, "uncertain");
    assert!(g.store.running_commands().unwrap().is_empty());

    // Review P216-C2: recovery, then an adoption, then a start. Recovery
    // leaves the command running under an uncertain run; the desk stops
    // again before its follower ends it; the adoption makes it uncertain
    // though its run was already uncertain, so the next start finds no
    // command to follow.
    let h = click_fixture();
    let k1 = h.items().remove(0);
    h.click("pb-1", t(10));
    running(&h);
    let call = ud_store::CommandCall { item: &k1, ..call };
    h.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    assert_eq!(h.store.recover_interrupted_runs(t(40)).unwrap().len(), 1);
    assert_eq!(h.store.run(RUN).unwrap().unwrap().state, "uncertain");
    assert_eq!(h.store.command(&id).unwrap().unwrap().state, "running");
    h.store.adopt(true, t(50)).unwrap();
    let cmd = h.store.command(&id).unwrap().unwrap();
    assert_eq!(cmd.state, "uncertain", "{cmd:?}");
    assert!(
        cmd.result_json
            .as_deref()
            .unwrap()
            .contains(ud_store::ADOPTED_COMMAND_REASON),
        "{cmd:?}"
    );
    // The start after it: nothing to recover, no command to follow.
    assert!(h.store.recover_interrupted_runs(t(60)).unwrap().is_empty());
    assert!(h.store.running_commands().unwrap().is_empty());
    assert_eq!(h.store.run(RUN).unwrap().unwrap().state, "uncertain");
}

/// Owner decision 46 (designer's call, coordinator): a run a crash caught
/// *claimed* resumes. Recovery releases its lock and leaves it claimed,
/// never moved back; it counts as pending; the next claim takes the lock
/// again under the same run id ([`RunClaim::Resumed`]) and the run starts
/// as any other. A second start before then changes nothing. One with a
/// stored Stop ends *not started* instead. One that resumes past its 6
/// hours expires, and Stop batch cancels one, as an item with no run.
#[test]
fn a_run_caught_claimed_resumes_under_its_own_id() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    assert_eq!(
        f.store
            .claim_run("pb-1", "i1", RUN, &[], &clock(20))
            .unwrap(),
        RunClaim::Claimed
    );
    let found = f.store.recover_interrupted_runs(t(30)).unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].resumes);
    assert!(holds(&f.store).is_empty(), "its lock released");
    assert!(f.store.run_resumes(RUN).unwrap());
    assert_eq!(
        f.store.pending_click_batches().unwrap(),
        vec!["pb-1".to_owned()]
    );
    assert!(f.store.recover_interrupted_runs(t(31)).unwrap().is_empty());
    assert_eq!(
        f.store
            .claim_run("pb-1", "i1", RUN2, &[], &clock(40))
            .unwrap(),
        RunClaim::Resumed {
            run_id: RUN.to_owned()
        }
    );
    assert!(!f.store.run_resumes(RUN).unwrap());
    assert_eq!(holds(&f.store), vec![(LOCK.to_owned(), "held".to_owned())]);
    assert!(f.store.run(RUN2).unwrap().is_none(), "no second run");
    // Taken up again, it is claimed and runs as any run.
    assert!(matches!(
        f.store
            .claim_run("pb-1", "i1", RUN2, &[], &clock(41))
            .unwrap(),
        RunClaim::Taken { .. }
    ));
    assert!(matches!(
        f.store
            .start_run(RUN, Duration::hours(1), &clock(42))
            .unwrap(),
        RunStart::Started { .. }
    ));

    // A stored Stop: it ends not started.
    let g = click_fixture();
    g.click("pb-1", t(10));
    g.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    assert!(
        g.store
            .request_run_stop(RUN, t(21), Duration::minutes(5))
            .unwrap()
    );
    let found = g.store.recover_interrupted_runs(t(30)).unwrap();
    assert!(!found[0].resumes);
    let r = g.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.outcome.as_deref()),
        ("ended", Some(ud_store::INTERRUPTED_NOT_STARTED))
    );

    // Past its 6 hours it expires; Stop batch cancels another.
    let h = click_fixture();
    h.click("pb-1", t(10));
    h.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    h.store
        .claim_run("pb-1", "i2", RUN2, &[], &clock(20))
        .unwrap();
    h.store.recover_interrupted_runs(t(30)).unwrap();
    let done = h
        .store
        .stop_click_batch("pb-1", &clock(31), Duration::minutes(5))
        .unwrap()
        .unwrap();
    assert!(done.stopped.is_empty(), "{done:?}");
    assert_eq!(done.cancelled, vec!["i1".to_owned(), "i2".to_owned()]);
    let r = h.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.outcome.as_deref()),
        ("ended", Some(ud_store::STOPPED_NOT_STARTED))
    );
    let e = click_fixture();
    e.click("pb-1", t(10));
    e.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    e.store.recover_interrupted_runs(t(30)).unwrap();
    let late = TestClock::new(t(10) + Duration::hours(6));
    assert_eq!(
        e.store.expire_pending_clicks(&late).unwrap(),
        vec![
            ("pb-1".to_owned(), "i1".to_owned()),
            ("pb-1".to_owned(), "i2".to_owned())
        ]
    );
    let r = e.store.run(RUN).unwrap().unwrap();
    assert_eq!(r.outcome.as_deref(), Some(ud_store::EXPIRED_NOT_STARTED));
    // Review P218-C3: one that expires as it is claimed again is ended
    // under its own id, and that is the id the claim returns.
    let x = click_fixture();
    x.click("pb-1", t(10));
    x.store
        .claim_run("pb-1", "i1", RUN, &[], &clock(20))
        .unwrap();
    x.store.recover_interrupted_runs(t(30)).unwrap();
    assert_eq!(
        x.store
            .claim_run("pb-1", "i1", RUN2, &[], &clock(10 + 6 * 3600))
            .unwrap(),
        RunClaim::Expired {
            run_id: RUN.to_owned()
        }
    );
    let r = x.store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        (r.run_id.as_str(), r.outcome.as_deref()),
        (RUN, Some(ud_store::EXPIRED_NOT_STARTED))
    );
    assert!(x.store.run(RUN2).unwrap().is_none(), "no second run");
    assert!(holds(&x.store).is_empty());
}

/// Review P216-C1: an adoption ends every clicked item not yet taken up
/// (*not started: the desk was restored from a backup*) and quarantines
/// its host-and-account lock, in its one transaction, so the dispatch has
/// nothing pending and no claim on that lock can start until the owner
/// checks the host and lifts it. The plan shown before names the items.
#[test]
fn adoption_retires_clicked_items_not_yet_taken_up() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    f.click("pb-2", t(11));
    running(&f);
    let plan = f.store.adoption_plan().unwrap();
    assert_eq!(
        plan.click_items,
        vec![
            ("pb-1".to_owned(), "i2".to_owned()),
            ("pb-2".to_owned(), "i1".to_owned()),
            ("pb-2".to_owned(), "i2".to_owned()),
        ]
    );
    let remote = "demo-remote/machine";
    assert!(plan.resources.contains(&remote.to_owned()), "{plan:?}");
    assert!(plan.resources.contains(&LOCK.to_owned()), "{plan:?}");
    f.store.adopt(true, t(40)).unwrap();
    assert!(f.store.pending_click_batches().unwrap().is_empty());
    for (b, i) in [("pb-1", "i2"), ("pb-2", "i1"), ("pb-2", "i2")] {
        let r = f.store.item_run(b, i).unwrap().unwrap();
        assert_eq!(
            (r.state.as_str(), r.outcome.as_deref(), r.detail.as_deref()),
            (
                "ended",
                Some(ud_store::INTERRUPTED_NOT_STARTED),
                Some(ud_store::RESTORED_NOT_STARTED_DETAIL)
            ),
            "{b} {i}"
        );
        // A later claim finds the run, so nothing is taken up.
        assert!(matches!(
            f.store.claim_run(b, i, RUN2, &[], &clock(50)).unwrap(),
            RunClaim::Taken { .. }
        ));
    }
    // The running run is uncertain; both locks quarantined.
    assert_eq!(f.store.run(RUN).unwrap().unwrap().state, "uncertain");
    let mut h = holds(&f.store);
    h.sort();
    assert_eq!(
        h,
        vec![
            (LOCK.to_owned(), "quarantined".to_owned()),
            (remote.to_owned(), "quarantined".to_owned()),
        ]
    );
    // A move rather than a restore says so.
    let g = click_fixture();
    g.click("pb-1", t(10));
    g.store.adopt(false, t(40)).unwrap();
    let r = g.store.item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        r.detail.as_deref(),
        Some(ud_store::ADOPTED_NOT_STARTED_DETAIL)
    );
}

/// Review P216-C3: a clicked item not taken up ends *expired, not started*
/// at its click's 6 hours, by the store alone, claiming nothing; one with
/// a run, or before the 6 hours, is left alone.
#[test]
fn pending_clicks_expire_without_a_driver() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    f.click("pb-2", t(20));
    running(&f);
    let six = Duration::hours(6);
    let before = TestClock::new(t(10) + six - Duration::seconds(1));
    assert!(f.store.expire_pending_clicks(&before).unwrap().is_empty());
    let at = TestClock::new(t(10) + six);
    assert_eq!(
        f.store.expire_pending_clicks(&at).unwrap(),
        vec![("pb-1".to_owned(), "i2".to_owned())]
    );
    let r = f.store.item_run("pb-1", "i2").unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.outcome.as_deref(), r.detail.as_deref()),
        (
            "ended",
            Some(ud_store::EXPIRED_NOT_STARTED),
            Some(ud_store::EXPIRED_DETAIL)
        )
    );
    // The running item is untouched, its lock still held; pb-2 not yet.
    assert_eq!(f.store.run(RUN).unwrap().unwrap().state, "running");
    assert_eq!(holds(&f.store), vec![(LOCK.to_owned(), "held".to_owned())]);
    assert_eq!(
        f.store.pending_click_batches().unwrap(),
        vec!["pb-2".to_owned()]
    );
    let later = TestClock::new(t(20) + six);
    assert_eq!(f.store.expire_pending_clicks(&later).unwrap().len(), 2);
    assert!(f.store.pending_click_batches().unwrap().is_empty());
    assert!(f.store.expire_pending_clicks(&later).unwrap().is_empty());
}

/// Owner decision 47: **Stop batch** in one transaction, ordered with the
/// dispatch's claim by the write lock. Claimed first, the item is stopped
/// as a run (the Stop stored on it, a running command's bound moved to the
/// grace as one item's Stop moves it) and the rest cancelled; stopped
/// first, every item is cancelled and a later claim finds its run. Never
/// both, never neither. Nothing left to stop: nothing done. Not a click
/// batch: `None`.
#[test]
fn stop_batch_stops_the_running_item_and_cancels_the_rest() {
    let grace = Duration::minutes(5);
    // Claimed and running first, with a running command.
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &i1,
        send_to: ud_store::SendTo {
            host_id: &i1.host_id,
            destination: &i1.destination,
            login: None,
            login_key_id: &i1.login_key_id,
        },
        tool_call_id: "t1",
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: Duration::minutes(15),
        not_after: None,
    };
    let id = format!("{:032x}", 9);
    f.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    let done = f
        .store
        .stop_click_batch("pb-1", &clock(30), grace)
        .unwrap()
        .unwrap();
    assert_eq!(done.stopped, vec![RUN.to_owned()]);
    assert_eq!(done.cancelled, vec!["i2".to_owned()]);
    assert!(done.expired.is_empty());
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.stop_requested_at),
        ("running", Some(t(30)))
    );
    assert_eq!(
        f.store.command(&id).unwrap().unwrap().recover_by,
        Some(t(30) + grace),
        "the command's bound moves as one item's Stop moves it"
    );
    let r = f.store.item_run("pb-1", "i2").unwrap().unwrap();
    assert_eq!(
        (r.state.as_str(), r.outcome.as_deref()),
        ("ended", Some(ud_store::STOPPED_NOT_STARTED))
    );
    assert!(matches!(
        f.store
            .claim_run("pb-1", "i2", RUN2, &[], &clock(31))
            .unwrap(),
        RunClaim::Taken { .. }
    ));
    // Only the running item's lock is held; none for the cancelled item.
    assert_eq!(holds(&f.store), vec![(LOCK.to_owned(), "held".to_owned())]);
    // Again: the run already stopped, nothing pending: nothing done.
    let again = f
        .store
        .stop_click_batch("pb-1", &clock(32), grace)
        .unwrap()
        .unwrap();
    assert!(!again.did_something(), "{again:?}");
    assert!(
        f.store
            .stop_click_batch("no-such-batch", &clock(32), grace)
            .unwrap()
            .is_none()
    );

    // Racing a claim, the claim first: the claimed run gets the Stop.
    let g = click_fixture();
    g.click("pb-1", t(10));
    assert_eq!(
        g.store
            .claim_run("pb-1", "i1", RUN, &[], &clock(20))
            .unwrap(),
        RunClaim::Claimed
    );
    let done = g
        .store
        .stop_click_batch("pb-1", &clock(21), grace)
        .unwrap()
        .unwrap();
    assert_eq!(
        (done.stopped, done.cancelled),
        (vec![RUN.to_owned()], vec!["i2".to_owned()])
    );
    let run = g.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.stop_requested_at),
        ("claimed", Some(t(21)))
    );

    // The Stop first: the claim then finds the item's run.
    let h = click_fixture();
    h.click("pb-1", t(10));
    let done = h
        .store
        .stop_click_batch("pb-1", &clock(20), grace)
        .unwrap()
        .unwrap();
    assert!(done.stopped.is_empty());
    assert_eq!(done.cancelled, vec!["i1".to_owned(), "i2".to_owned()]);
    assert_eq!(
        h.store
            .claim_run("pb-1", "i1", RUN, &[], &clock(21))
            .unwrap(),
        RunClaim::Taken {
            state: "ended".into()
        }
    );
    assert!(h.store.pending_click_batches().unwrap().is_empty());
    assert!(holds(&h.store).is_empty());
    let again = h
        .store
        .stop_click_batch("pb-1", &clock(22), grace)
        .unwrap()
        .unwrap();
    assert!(!again.did_something());

    // Past the 6 hours, an item not taken up is recorded expired, not
    // cancelled; with nothing else, nothing was stopped.
    let e = click_fixture();
    e.click("pb-1", t(10));
    let late = TestClock::new(t(10) + Duration::hours(6));
    let done = e
        .store
        .stop_click_batch("pb-1", &late, grace)
        .unwrap()
        .unwrap();
    assert_eq!(done.expired, vec!["i1".to_owned(), "i2".to_owned()]);
    assert!(!done.did_something());
}

/// Review P205-C3: the report and the run's end are one transaction that
/// yields to a stored Stop: an end that would release the lock is refused,
/// writing nothing, once the owner's Stop is stored; the stopped end, which
/// does not yield, then writes its report and keeps the lock quarantined.
#[test]
fn conclusion_yields_to_a_stored_stop_in_its_transaction() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f);
    assert!(
        f.store
            .request_run_stop(RUN, t(21), chrono::Duration::minutes(5))
            .unwrap()
    );
    assert_eq!(
        f.store
            .conclude_run(
                RUN,
                "updated",
                "verified",
                "{\"outcome\":\"updated\"}",
                false,
                true,
                t(22)
            )
            .unwrap(),
        ud_store::RunConclusion::Stopped
    );
    // Nothing was written: no report row, the run still running, the lock
    // still held.
    assert!(f.store.run_steps(RUN).unwrap().is_empty());
    assert_eq!(f.store.run(RUN).unwrap().unwrap().state, "running");
    assert_eq!(holds(&f.store), vec![(LOCK.to_owned(), "held".to_owned())]);
    assert_eq!(
        f.store
            .conclude_run(
                RUN,
                "stopped_after_change",
                "stopped",
                "{\"outcome\":\"stopped_after_change\"}",
                true,
                false,
                t(23)
            )
            .unwrap(),
        ud_store::RunConclusion::Ended
    );
    let steps = f.store.run_steps(RUN).unwrap();
    assert_eq!(steps.last().unwrap().kind, ud_store::STEP_REPORT);
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.outcome.as_deref()),
        ("ended", Some("stopped_after_change"))
    );
    assert_eq!(
        holds(&f.store),
        vec![(LOCK.to_owned(), "quarantined".to_owned())]
    );
    // Ended once only.
    assert_eq!(
        f.store
            .conclude_run(RUN, "updated", "again", "{}", false, false, t(24))
            .unwrap(),
        ud_store::RunConclusion::NotEnded
    );

    // Without a Stop the end releases the lock, its report the last row;
    // never with a command running.
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f);
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &i1,
        send_to: ud_store::SendTo {
            host_id: &i1.host_id,
            destination: &i1.destination,
            login: None,
            login_key_id: &i1.login_key_id,
        },
        tool_call_id: "t1",
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: Duration::minutes(15),
        not_after: None,
    };
    let id = format!("{:032x}", 7);
    f.store
        .admit_command_as(&call, &id, &clock(21), None)
        .unwrap();
    assert_eq!(
        f.store
            .conclude_run(RUN, "updated", "verified", "{}", false, true, t(22))
            .unwrap(),
        ud_store::RunConclusion::NotEnded
    );
    f.store.finish_command(&id, "{}", t(23)).unwrap();
    assert_eq!(
        f.store
            .conclude_run(
                RUN,
                "updated",
                "verified",
                "{\"outcome\":\"updated\"}",
                false,
                true,
                t(24)
            )
            .unwrap(),
        ud_store::RunConclusion::Ended
    );
    assert_eq!(
        f.store.run_steps(RUN).unwrap().last().unwrap().kind,
        ud_store::STEP_REPORT
    );
    assert!(holds(&f.store).is_empty());
}

/// Review P205-C2: a call's own window (`not_after`) is checked inside
/// admission's transaction, after the write lock: at or after it nothing is
/// written, and a command admitted before it has its deadline no later.
#[test]
fn admission_refuses_past_the_call_window_and_caps_the_deadline() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f);
    let call = |id: &'static str, not_after| ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &i1,
        send_to: ud_store::SendTo {
            host_id: &i1.host_id,
            destination: &i1.destination,
            login: None,
            login_key_id: &i1.login_key_id,
        },
        tool_call_id: id,
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: Duration::minutes(15),
        not_after,
    };
    let a = format!("{:032x}", 1);
    match f
        .store
        .admit_command_as(&call("t1", Some(t(300))), &a, &clock(21), None)
        .unwrap()
    {
        ud_store::CommandAdmission::Admitted { deadline_at, .. } => {
            assert_eq!(deadline_at, t(300), "the window, not 15 minutes")
        }
        other => panic!("{other:?}"),
    }
    f.store.finish_command(&a, "{}", t(22)).unwrap();
    // At the window's end, refused; nothing written.
    let b = format!("{:032x}", 2);
    assert_eq!(
        f.store
            .admit_command_as(&call("t2", Some(t(300))), &b, &clock(300), None)
            .unwrap(),
        ud_store::CommandAdmission::Refused(ud_store::CommandRefusal::WindowPassed)
    );
    assert_eq!(f.store.run_commands(RUN).unwrap().len(), 1);
    // The desk's own commands, without a window, are bounded by the budget
    // and their limit.
    match f
        .store
        .admit_command_as(&call("t3", None), &b, &clock(300), None)
        .unwrap()
    {
        ud_store::CommandAdmission::Admitted { deadline_at, .. } => {
            assert_eq!(deadline_at, t(300) + Duration::minutes(15))
        }
        other => panic!("{other:?}"),
    }
}

/// Review P234-C4: a run whose result rests on the account's own evidence
/// (its `evidence` step) keeps its label when a restarted desk makes it
/// uncertain, and when an adoption does; a run without one gets the plain
/// reason. The label is added once.
#[test]
fn a_restart_keeps_the_runs_evidence_label() {
    let label = "on the account's own evidence, not confirmed as root: the host has no \
                 root wrapper installed";
    for adopted in [false, true] {
        let f = click_fixture();
        f.click("pb-1", t(10));
        running(&f);
        f.store
            .record_run_step(
                RUN,
                ud_store::STEP_BACKUP,
                &serde_json::json!({ ud_store::EVIDENCE_LABEL_KEY: label }).to_string(),
                t(21),
            )
            .unwrap();
        if adopted {
            f.store.adopt(false, t(40)).unwrap();
        } else {
            f.store.recover_interrupted_runs(t(40)).unwrap();
        }
        let run = f.store.run(RUN).unwrap().unwrap();
        assert_eq!(run.state, "uncertain");
        let detail = run.detail.unwrap_or_default();
        assert!(detail.contains(label), "{adopted}: {detail}");
        assert_eq!(detail.matches(label).count(), 1);
        assert!(!f.store.note_uncertain_run(RUN, label).unwrap());
    }
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f);
    f.store.recover_interrupted_runs(t(40)).unwrap();
    let detail = f
        .store
        .run(RUN)
        .unwrap()
        .unwrap()
        .detail
        .unwrap_or_default();
    assert!(!detail.contains("account's own evidence"), "{detail}");
}

/// Review P235-C2: a run a desk before review P234 left running keeps its
/// label when the new desk recovers it, or an adoption does: that desk
/// recorded no `evidence_label`, but its backup step's
/// `root_read.unconfirmed` (each path and why), which is read as that desk
/// labelled it. An empty `unconfirmed` (every path confirmed) gives no
/// label. Nothing is rewritten.
#[test]
fn a_run_from_before_review_p234_keeps_its_label_at_recovery_and_adoption() {
    let why = "/home/demo is on a network file system (nfs4)";
    for (adopted, unconfirmed) in [(false, true), (true, true), (false, false), (true, false)] {
        let f = click_fixture();
        f.click("pb-1", t(10));
        running(&f);
        let legacy = if unconfirmed {
            serde_json::json!({ "root_read": {
                "confirmed": [],
                "unconfirmed": [{ "path": "/home/demo/app", "why": why }],
            } })
        } else {
            serde_json::json!({ "root_read": {
                "confirmed": ["/home/demo/app"],
                "unconfirmed": [],
            } })
        };
        f.store
            .record_run_step(RUN, ud_store::STEP_BACKUP, &legacy.to_string(), t(21))
            .unwrap();
        let before = f.store.run_steps(RUN).unwrap();
        if adopted {
            f.store.adopt(false, t(40)).unwrap();
        } else {
            f.store.recover_interrupted_runs(t(40)).unwrap();
        }
        let run = f.store.run(RUN).unwrap().unwrap();
        assert_eq!(run.state, "uncertain");
        let detail = run.detail.unwrap_or_default();
        let label = format!("{}: {why}", ud_store::ACCOUNT_EVIDENCE_LABEL);
        assert_eq!(
            detail.contains(&label),
            unconfirmed,
            "{adopted} {unconfirmed}: {detail}"
        );
        assert!(
            unconfirmed || !detail.contains(ud_store::ACCOUNT_EVIDENCE_LABEL),
            "{detail}"
        );
        // The legacy step is left as it was.
        let after = f.store.run_steps(RUN).unwrap();
        assert_eq!(after[..before.len()], before[..]);
    }
}

/// Owner decision 76 (review P297 §2): a run whose account entries went
/// through the wrapperless exception records its admission label, and
/// every end the desk writes later (a restart's or an adoption's
/// uncertainty) keeps it, once, beside decision 49's evidence label: the
/// two axes are separate. A run without it gets neither.
#[test]
fn a_restart_keeps_the_runs_admission_label() {
    let admission = ud_core::separation::WRAPPERLESS_LABEL;
    let evidence = "on the account's own evidence, not confirmed as root: the host has no \
                    root wrapper installed";
    for adopted in [false, true] {
        let f = click_fixture();
        f.click("pb-1", t(10));
        running(&f);
        f.store
            .record_run_step(
                RUN,
                ud_store::STEP_BACKUP,
                &serde_json::json!({
                    ud_store::ADMISSION_LABEL_KEY: admission,
                    ud_store::EVIDENCE_LABEL_KEY: evidence,
                })
                .to_string(),
                t(21),
            )
            .unwrap();
        if adopted {
            f.store.adopt(false, t(40)).unwrap();
        } else {
            f.store.recover_interrupted_runs(t(40)).unwrap();
        }
        let run = f.store.run(RUN).unwrap().unwrap();
        assert_eq!(run.state, "uncertain");
        let detail = run.detail.unwrap_or_default();
        assert_eq!(detail.matches(admission).count(), 1, "{adopted}: {detail}");
        assert_eq!(detail.matches(evidence).count(), 1, "{adopted}: {detail}");
    }
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f);
    f.store.recover_interrupted_runs(t(40)).unwrap();
    let detail = f
        .store
        .run(RUN)
        .unwrap()
        .unwrap()
        .detail
        .unwrap_or_default();
    assert!(!detail.contains("Admission not checked"), "{detail}");
}
