//! sqlite: a clicked item's run, its lock and its command ledger (PLAN
//! Task 28 Part A; DESIGN 14.5 *Locks* and *Commands*, 14.1 item 6, 5.7).

mod common;

use chrono::Duration;
use common::*;
use ud_core::click::ClickItem;
use ud_core::clock::TestClock;
use ud_store::{
    CommandAdmission, CommandCall, CommandKind, CommandRefusal, RunClaim, RunStart, SendTo,
    Signing, Store,
};

const RUN: &str = "0123456789abcdef0123456789abcdef";
const RUN2: &str = "fedcba9876543210fedcba9876543210";
const LOCK: &str = "demo-local/machine";

fn cmd_id(n: u8) -> String {
    format!("{:032x}", 0xc0de_0000_u128 + u128::from(n))
}

fn clock(secs: i64) -> TestClock {
    TestClock::new(t(secs))
}

/// A call for `item` (the local item `i1` unless a test changes it), sent
/// where its snapshot says.
fn call<'a>(
    run: &'a str,
    batch: &'a str,
    item: &'a ClickItem,
    tool: &'a str,
    request: &'a str,
) -> CommandCall<'a> {
    CommandCall {
        run_id: run,
        batch_id: batch,
        item,
        send_to: SendTo {
            host_id: &item.host_id,
            destination: &item.destination,
            login: None,
            login_key_id: &item.login_key_id,
        },
        tool_call_id: tool,
        kind: CommandKind::Host,
        request_json: request,
        limit: Duration::minutes(15),
        not_after: None,
    }
}

fn running(f: &ClickFixture, batch: &str) {
    let c = clock(20);
    assert_eq!(
        f.store
            .claim_run(batch, "i1", RUN, &["demo-local/dpkg".into()], &c)
            .unwrap(),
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

fn holds(f: &ClickFixture) -> Vec<(String, String, String)> {
    f.store
        .active_holds()
        .unwrap()
        .into_iter()
        .map(|h| (h.resource, h.batch_id, h.state))
        .collect()
}

#[test]
fn claim_holds_the_account_lock_and_records_the_resources() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "running");
    assert_eq!(run.lock_key, LOCK);
    assert_eq!(run.resources, vec!["demo-local/dpkg".to_owned()]);
    assert_eq!(run.started_at, Some(t(20)));
    assert_eq!(run.budget_until, Some(t(20) + Duration::hours(1)));
    // Only the account lock is held; the resources are recorded, not locked.
    assert_eq!(
        holds(&f),
        vec![(LOCK.to_owned(), "pb-1".to_owned(), "held".to_owned())]
    );
    // An item has one run.
    assert_eq!(
        f.store
            .claim_run("pb-1", "i1", RUN2, &[], &clock(21))
            .unwrap(),
        RunClaim::Taken {
            state: "running".into()
        }
    );
    assert!(f.store.end_run(RUN, "done", "test", t(30)).unwrap());
    assert!(holds(&f).is_empty());
}

#[test]
fn claim_six_hours_after_the_click_records_expired_and_holds_nothing() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    // At exactly 6 hours after the click, it expires.
    let at = 10 + 6 * 3600;
    assert_eq!(
        f.store
            .claim_run("pb-1", "i1", RUN, &[], &clock(at))
            .unwrap(),
        RunClaim::Expired {
            run_id: RUN.to_owned()
        }
    );
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "ended");
    assert_eq!(run.outcome.as_deref(), Some(ud_store::EXPIRED_NOT_STARTED));
    assert!(holds(&f).is_empty());
    // Claimed in time, started too late: ended, lock released.
    let c = clock(at - 1);
    assert_eq!(
        f.store.claim_run("pb-1", "i2", RUN2, &[], &c).unwrap(),
        RunClaim::Claimed
    );
    c.advance(std::time::Duration::from_secs(1));
    assert_eq!(
        f.store.start_run(RUN2, Duration::hours(1), &c).unwrap(),
        RunStart::Expired
    );
    assert_eq!(
        f.store.run(RUN2).unwrap().unwrap().outcome.as_deref(),
        Some(ud_store::EXPIRED_NOT_STARTED)
    );
    assert!(holds(&f).is_empty());
}

/// PLAN Task 33 Batch 1 (found on the test VM): a clock with nanoseconds
/// admits a command whose deadline, as returned, is the one the ledger
/// stored, so a `go` capped at it is never later than the command.
#[test]
fn admitted_deadline_is_the_stored_one() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    let c = ud_core::clock::TestClock::new(t(20) + Duration::nanoseconds(123_456_789));
    f.store.claim_run("pb-1", "i1", RUN, &[], &c).unwrap();
    f.store.start_run(RUN, Duration::hours(1), &c).unwrap();
    let req = r#"{"command":"true"}"#;
    let CommandAdmission::Admitted { deadline_at, .. } = f
        .store
        .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(1), &c, None)
        .unwrap()
    else {
        panic!("not admitted");
    };
    let stored = f.store.command(&cmd_id(1)).unwrap().unwrap().deadline_at;
    assert_eq!(deadline_at, stored);
}

#[test]
fn admission_refusals_write_nothing() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    let c = clock(20);
    let req = r#"{"command":"true"}"#;
    // No run.
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(1), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::NoRun)
    );
    // Claimed, not running.
    f.store.claim_run("pb-1", "i1", RUN, &[], &c).unwrap();
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(1), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::OutsideRun {
            state: "claimed".into()
        })
    );
    f.store.start_run(RUN, Duration::hours(1), &c).unwrap();
    // Another batch's item id, another host, another account.
    let other = call(RUN, "pb-2", &i1, "t1", req);
    assert_eq!(
        f.store
            .admit_command_as(&other, &cmd_id(1), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::NoRun)
    );
    let mut moved = i1.clone();
    moved.host_id = "demo-remote".into();
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &moved, "t1", req), &cmd_id(1), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::OtherHost)
    );
    let mut as_other = i1.clone();
    as_other.account = "alice".into();
    assert_eq!(
        f.store
            .admit_command_as(
                &call(RUN, "pb-1", &as_other, "t1", req),
                &cmd_id(1),
                &c,
                None
            )
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::OtherAccount)
    );
    // Any other field of the item: not the snapshot's (review P202-C2).
    let mut changed = i1.clone();
    changed.target_version = "9.9.9".into();
    assert_eq!(
        f.store
            .admit_command_as(
                &call(RUN, "pb-1", &changed, "t1", req),
                &cmd_id(1),
                &c,
                None
            )
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::NotTheClickedItem)
    );
    // Past the budget.
    let late = clock(20 + 3600);
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(1), &late, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::BudgetSpent)
    );
    assert!(f.store.run_commands(RUN).unwrap().is_empty());
    // Admitted once; the same tool-call id with another request is refused.
    assert!(matches!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(1), &c, None)
            .unwrap(),
        CommandAdmission::Admitted { seq: 1, .. }
    ));
    assert_eq!(
        f.store
            .admit_command_as(
                &call(RUN, "pb-1", &i1, "t1", r#"{"command":"false"}"#),
                &cmd_id(2),
                &c,
                None
            )
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::ToolCallReused)
    );
    // While it runs, another is refused; the same call is the recorded one.
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t2", req), &cmd_id(2), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::Busy {
            command_id: cmd_id(1)
        })
    );
    assert!(matches!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t1", req), &cmd_id(3), &c, None)
            .unwrap(),
        CommandAdmission::Repeated(row) if row.command_id == cmd_id(1)
    ));
    assert_eq!(f.store.run_commands(RUN).unwrap().len(), 1);
    // A run with a command running cannot end; once finished it can.
    assert!(!f.store.end_run(RUN, "done", "test", t(30)).unwrap());
    assert!(f.store.finish_command(&cmd_id(1), "{}", t(25)).unwrap());
    assert!(!f.store.finish_command(&cmd_id(1), "{}", t(26)).unwrap());
    // A Stop refuses the next call.
    assert!(
        f.store
            .request_run_stop(RUN, t(27), chrono::Duration::minutes(5))
            .unwrap()
    );
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t3", req), &cmd_id(4), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::Stopped)
    );
}

#[test]
fn uncertain_command_makes_the_run_uncertain_and_quarantines_its_lock() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    f.click("pb-2", t(11));
    running(&f, "pb-1");
    let c = clock(21);
    f.store
        .admit_command_as(&call(RUN, "pb-1", &i1, "t1", "{}"), &cmd_id(1), &c, None)
        .unwrap();
    assert!(
        f.store
            .command_uncertain(&cmd_id(1), "the unit remains after a stop", t(22))
            .unwrap()
    );
    let run = f.store.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    let cmd = f.store.command(&cmd_id(1)).unwrap().unwrap();
    assert_eq!(cmd.state, "uncertain");
    assert_eq!(
        holds(&f),
        vec![(LOCK.to_owned(), "pb-1".to_owned(), "quarantined".to_owned())]
    );
    // Nothing more is admitted, the run cannot be ended here, and the same
    // account's item in another batch waits on the quarantine.
    assert_eq!(
        f.store
            .admit_command_as(&call(RUN, "pb-1", &i1, "t2", "{}"), &cmd_id(2), &c, None)
            .unwrap(),
        CommandAdmission::Refused(CommandRefusal::OutsideRun {
            state: "uncertain".into()
        })
    );
    assert!(!f.store.end_run(RUN, "done", "test", t(30)).unwrap());
    assert_eq!(
        f.store.claim_run("pb-2", "i1", RUN2, &[], &c).unwrap(),
        RunClaim::Waiting {
            resource: LOCK.into(),
            quarantined: true
        }
    );
}

fn refused_sql(c: &rusqlite::Connection, sql: &str) {
    assert!(c.execute_batch(sql).is_err(), "{sql} was accepted");
}

#[test]
fn runs_and_ledger_rows_only_move_forward() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    f.store
        .admit_command_as(
            &call(RUN, "pb-1", &i1, "t1", "{}"),
            &cmd_id(1),
            &clock(21),
            None,
        )
        .unwrap();
    f.store.finish_command(&cmd_id(1), "{}", t(22)).unwrap();
    let c = raw(&f);
    refused_sql(&c, "DELETE FROM item_runs");
    refused_sql(&c, "DELETE FROM run_commands");
    refused_sql(&c, "UPDATE item_runs SET state = 'claimed'");
    refused_sql(&c, "UPDATE item_runs SET lock_key = 'other'");
    refused_sql(
        &c,
        "UPDATE run_commands SET state = 'running', finished_at = NULL",
    );
    refused_sql(&c, "UPDATE run_commands SET result_json = 'x'");
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO run_commands SELECT * FROM run_commands WHERE command_id = '{}'",
            cmd_id(1)
        ),
    );
    refused_sql(
        &c,
        &format!("INSERT OR REPLACE INTO item_runs SELECT * FROM item_runs WHERE run_id = '{RUN}'"),
    );
    drop(c);
    assert!(f.store.end_run(RUN, "done", "test", t(30)).unwrap());
    let c = raw(&f);
    refused_sql(&c, "UPDATE item_runs SET detail = 'changed'");
}

/// Review P204-C2: admission compares the login's identity key id with
/// the click snapshot's. P204-C3 and its note on P202-C6: a running
/// command's recovery bound is kept in the ledger and only ever moves
/// earlier, by the store and by direct SQL alike.
#[test]
fn login_key_checked_and_recovery_bound_only_moves_earlier() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    let c = clock(21);
    let mut other_key = call(RUN, "pb-1", &i1, "t1", "{}");
    other_key.send_to.login_key_id = "SHA256:other-identity";
    assert!(matches!(
        f.store.admit_command_as(&other_key, &cmd_id(1), &c, None).unwrap(),
        CommandAdmission::Refused(CommandRefusal::OtherDestination(why))
            if why.contains("identity key")
    ));
    assert!(f.store.run_commands(RUN).unwrap().is_empty());
    f.store
        .admit_command_as(&call(RUN, "pb-1", &i1, "t1", "{}"), &cmd_id(1), &c, None)
        .unwrap();
    let id = cmd_id(1);
    assert_eq!(f.store.command(&id).unwrap().unwrap().recover_by, None);
    assert_eq!(f.store.command_recovery(&id, t(400)).unwrap(), Some(t(400)));
    assert_eq!(f.store.command_recovery(&id, t(500)).unwrap(), Some(t(400)));
    assert_eq!(f.store.command_recovery(&id, t(300)).unwrap(), Some(t(300)));
    assert_eq!(
        f.store.command(&id).unwrap().unwrap().recover_by,
        Some(t(300))
    );
    let db = raw(&f);
    refused_sql(&db, "UPDATE run_commands SET recover_by = NULL");
    refused_sql(
        &db,
        "UPDATE run_commands SET recover_by = '2099-01-01T00:00:00.000000Z'",
    );
    db.execute_batch("UPDATE run_commands SET recover_by = '2026-10-22T10:04:00.000000Z'")
        .unwrap();
    drop(db);
    assert_eq!(
        f.store.command(&id).unwrap().unwrap().recover_by,
        Some(t(240))
    );
    // Once it has ended, nothing is recorded.
    f.store.finish_command(&id, "{}", t(22)).unwrap();
    assert_eq!(f.store.command_recovery(&id, t(100)).unwrap(), None);
}

/// Review P206-C3: the owner's Stop moves a running command's stored
/// recovery bound to the grace after the Stop (or after the command's
/// deadline, if earlier) in the Stop's own transaction, and never later
/// than a bound already recorded; a repeated Stop and an ended command
/// change nothing.
#[test]
fn stop_shortens_running_commands_recovery_bound_in_its_transaction() {
    let grace = Duration::minutes(5);
    for (recorded, limit, stop_at, want) in [
        // No bound yet: the Stop's time and the grace.
        (None, Duration::minutes(15), 30, t(330)),
        // A bound already earlier stays.
        (Some(t(100)), Duration::minutes(15), 30, t(100)),
        // A later bound moves earlier.
        (Some(t(2000)), Duration::minutes(15), 30, t(330)),
        // The deadline (a minute after admission at t(21)) before the Stop.
        (None, Duration::minutes(1), 200, t(81 + 300)),
    ] {
        let f = click_fixture();
        let i1 = f.items().remove(0);
        f.click("pb-1", t(10));
        running(&f, "pb-1");
        let mut c = call(RUN, "pb-1", &i1, "t1", "{}");
        c.limit = limit;
        f.store
            .admit_command_as(&c, &cmd_id(1), &clock(21), None)
            .unwrap();
        let id = cmd_id(1);
        if let Some(r) = recorded {
            f.store.command_recovery(&id, r).unwrap();
        }
        assert!(f.store.request_run_stop(RUN, t(stop_at), grace).unwrap());
        assert_eq!(
            f.store.command(&id).unwrap().unwrap().recover_by,
            Some(want),
            "{recorded:?} {limit} {stop_at}"
        );
        assert_eq!(
            f.store.run(RUN).unwrap().unwrap().stop_requested_at,
            Some(t(stop_at))
        );
        // A second Stop is refused and changes nothing.
        assert!(!f.store.request_run_stop(RUN, t(25), grace).unwrap());
        assert_eq!(
            f.store.command(&id).unwrap().unwrap().recover_by,
            Some(want)
        );
    }
    // An ended command keeps no bound.
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    f.store
        .admit_command_as(
            &call(RUN, "pb-1", &i1, "t1", "{}"),
            &cmd_id(1),
            &clock(21),
            None,
        )
        .unwrap();
    f.store.finish_command(&cmd_id(1), "{}", t(22)).unwrap();
    assert!(f.store.request_run_stop(RUN, t(30), grace).unwrap());
    assert_eq!(
        f.store.command(&cmd_id(1)).unwrap().unwrap().recover_by,
        None
    );
}

/// Migration 0036 rebuilds the claim table of 5.2 without its reference to
/// `batches`, keeping every row, id, counter and guard, and the tables that
/// name its holds still do. Run again over a database holding a hold, an
/// advisory and a lift claim, the rebuild keeps them.
#[test]
fn migration_0036_rebuilds_the_claim_table_keeping_rows_and_guards() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    let ClickFixture {
        dir: tmp, store, ..
    } = f;
    drop(store);
    let dir = tmp.path().to_owned();
    {
        let c = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
        c.execute_batch(
            "INSERT INTO resource_holds(hold_id, resource, batch_id, item_id, state,
                 quarantine_gen, since, reason)
             VALUES (41, 'demo-local/dpkg', 'pb-1', 'i1', 'quarantined', 1, '2026-10-22T10:00:00.000000Z', 'test');
             INSERT INTO resource_holds(hold_id, resource, batch_id, item_id, state, since,
                 released_at)
             VALUES (57, 'demo-local/npm', 'pb-1', 'i2', 'released', '2026-10-22T10:00:00.000000Z', '2026-10-22T10:01:00.000000Z');
             INSERT INTO quiescence_checks(seq, hold_id, quarantine_gen, outcome, detail, at)
             VALUES (5, 41, 1, 'no_holder_seen', 'd', '2026-10-22T10:00:00.000000Z');
             INSERT INTO lift_claims(seq, hold_id, quarantine_gen, advisory_seq, attestation, at)
             VALUES (9, 57, 1, 5, 'a', '2026-10-22T10:00:00.000000Z');
             UPDATE sqlite_sequence SET seq = 90 WHERE name = 'resource_holds';
             DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs;
             PRAGMA user_version = 35;",
        )
        .unwrap();
    }
    let store = Store::open(&dir).unwrap();
    let held = store.active_holds().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        (
            held[0].hold_id,
            held[0].resource.as_str(),
            held[0].state.as_str()
        ),
        (41, "demo-local/dpkg", "quarantined")
    );
    assert_eq!(store.lift_claims(57).unwrap().len(), 1);
    drop(store);
    let c = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    // The counter kept its place: a new hold gets an id after 90.
    c.execute_batch(
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-local/account:x', 'pb-1', 'i1', 'held', '2026-10-22T10:00:00.000000Z')",
    )
    .unwrap();
    let id: i64 = c
        .query_row(
            "SELECT hold_id FROM resource_holds WHERE resource = 'demo-local/account:x'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(id, 91);
    // The children still name the claim table (and the advisories).
    for (child, parents) in [
        ("quiescence_checks", "resource_holds"),
        ("lift_claims", "quiescence_checks,resource_holds"),
    ] {
        let got: String = c
            .query_row(
                &format!(
                    "SELECT group_concat(t, ',') FROM (SELECT \"table\" AS t
                     FROM pragma_foreign_key_list('{child}') ORDER BY t)"
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(got, parents, "{child}");
    }
    // Every guard is back, and the new one: a hold names a known batch.
    refused_sql(&c, "DELETE FROM resource_holds WHERE hold_id = 57");
    refused_sql(
        &c,
        "UPDATE resource_holds SET state = 'held' WHERE hold_id = 41",
    );
    refused_sql(
        &c,
        "UPDATE resource_holds SET state = 'held' WHERE hold_id = 57",
    );
    refused_sql(
        &c,
        "INSERT OR REPLACE INTO resource_holds(hold_id, resource, batch_id, item_id, state, since)
         VALUES (41, 'demo-local/dpkg', 'pb-1', 'i1', 'held', '2026-10-22T10:00:00.000000Z')",
    );
    refused_sql(
        &c,
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-local/dpkg', 'pb-1', 'i9', 'held', '2026-10-22T10:00:00.000000Z')",
    );
    refused_sql(
        &c,
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-local/other', 'no-such-batch', 'i1', 'held', '2026-10-22T10:00:00.000000Z')",
    );
    refused_sql(&c, "DELETE FROM quiescence_checks");
    refused_sql(&c, "UPDATE lift_claims SET attestation = 'b'");
    refused_sql(&c, "DELETE FROM lift_claims");
    // The ledger's one-running index exists.
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'run_commands_one_running'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

const AT: &str = "2026-10-22T10:00:00.000000Z";

fn count(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Review P202-C1: an `INSERT OR REPLACE` whose command id, sequence and
/// tool-call id are all new, for the same run and *running*, collides only
/// with the one-running index; the insert guard refuses it, so the running
/// command is never replaced. Once that command has finished, the same row
/// is an ordinary admission and goes in.
#[test]
fn ledger_replace_with_fresh_identities_refused_while_running() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    f.store
        .admit_command_as(
            &call(RUN, "pb-1", &i1, "t1", "{}"),
            &cmd_id(1),
            &clock(21),
            None,
        )
        .unwrap();
    let c = raw(&f);
    let fresh = |verb: &str| {
        format!(
            "{verb} INTO run_commands(command_id, run_id, seq, tool_call_id, kind, account,
                 request_json, request_sha256, state, admitted_at, deadline_at)
             VALUES ('{}', '{RUN}', 7, 'fresh-call', 'host', 'update-desk', '{{}}', '{}',
                 'running', '{AT}', '{AT}')",
            cmd_id(9),
            "a".repeat(64)
        )
    };
    refused_sql(&c, &fresh("INSERT OR REPLACE"));
    refused_sql(&c, &fresh("REPLACE"));
    refused_sql(&c, &fresh("INSERT"));
    let original = f.store.command(&cmd_id(1)).unwrap().unwrap();
    assert_eq!(
        (original.state.as_str(), original.tool_call_id.as_str()),
        ("running", "t1"),
        "the running command is still the admitted one"
    );
    assert_eq!(count(&c, "SELECT count(*) FROM run_commands"), 1);
    drop(c);
    assert!(f.store.finish_command(&cmd_id(1), "{}", t(22)).unwrap());
    let c = raw(&f);
    c.execute_batch(&fresh("INSERT")).unwrap();
    assert_eq!(count(&c, "SELECT count(*) FROM run_commands"), 2);
}

/// The unique keys of `table` (an index's columns, and whether it is
/// partial), sorted; a rowid primary key is not an index and not listed.
fn unique_keys(c: &rusqlite::Connection, table: &str) -> Vec<(String, bool)> {
    let mut q = c
        .prepare(&format!(
            "SELECT name, partial FROM pragma_index_list('{table}') WHERE \"unique\" = 1"
        ))
        .unwrap();
    let mut keys: Vec<(String, bool)> = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .map(|(name, partial)| {
            let mut cols = c
                .prepare(&format!(
                    "SELECT name FROM pragma_index_info('{name}') ORDER BY seqno"
                ))
                .unwrap();
            let cols: Vec<String> = cols
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (cols.join(","), partial)
        })
        .collect();
    keys.sort();
    keys
}

/// Review P202-C1, for every append-only table of migration 0036: each
/// unique key (partial indexes included) is listed here, so a key added
/// later fails this test until its guard is checked too, and an
/// `INSERT OR REPLACE` colliding on that key alone is refused, leaving the
/// row it would have replaced.
#[test]
fn every_unique_key_of_the_0036_tables_refuses_replace() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    // A finished command (seq 1, t1) and a running one (seq 2, t2).
    f.store
        .admit_command_as(
            &call(RUN, "pb-1", &i1, "t1", "{}"),
            &cmd_id(1),
            &clock(21),
            None,
        )
        .unwrap();
    f.store.finish_command(&cmd_id(1), "{}", t(22)).unwrap();
    f.store
        .admit_command_as(
            &call(RUN, "pb-1", &i1, "t2", "{}"),
            &cmd_id(2),
            &clock(23),
            None,
        )
        .unwrap();
    let c = raw(&f);
    let s = |v: &str| v.to_owned();
    assert_eq!(
        unique_keys(&c, "run_commands"),
        vec![
            (s("command_id"), false),
            (s("run_id"), true),
            (s("run_id,seq"), false),
            (s("run_id,tool_call_id"), false),
        ]
    );
    assert_eq!(
        unique_keys(&c, "item_runs"),
        vec![(s("batch_id,item_id"), false), (s("run_id"), false)]
    );
    assert_eq!(
        unique_keys(&c, "resource_holds"),
        vec![(s("resource"), true)]
    );
    assert!(unique_keys(&c, "quiescence_checks").is_empty());
    assert!(unique_keys(&c, "lift_claims").is_empty());
    // The ledger: each key alone.
    let cmd = |id: &str, seq: i64, tool: &str, state: &str| {
        let fin = if state == "running" {
            "NULL".to_owned()
        } else {
            format!("'{AT}'")
        };
        format!(
            "INSERT OR REPLACE INTO run_commands(command_id, run_id, seq, tool_call_id, kind,
                 account, request_json, request_sha256, state, admitted_at, deadline_at,
                 finished_at)
             VALUES ('{id}', '{RUN}', {seq}, '{tool}', 'host', 'update-desk', '{{}}', '{}',
                 '{state}', '{AT}', '{AT}', {fin})",
            "a".repeat(64)
        )
    };
    refused_sql(&c, &cmd(&cmd_id(1), 9, "x1", "finished"));
    refused_sql(&c, &cmd(&cmd_id(8), 1, "x2", "finished"));
    refused_sql(&c, &cmd(&cmd_id(8), 9, "t1", "finished"));
    refused_sql(&c, &cmd(&cmd_id(8), 9, "x3", "running"));
    let ledger: Vec<(String, i64, String, String)> = {
        let mut q = c
            .prepare("SELECT command_id, seq, tool_call_id, state FROM run_commands ORDER BY seq")
            .unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        ledger,
        vec![
            (cmd_id(1), 1, s("t1"), s("finished")),
            (cmd_id(2), 2, s("t2"), s("running")),
        ]
    );
    // The run: its id, and its item.
    let run = |id: &str, item: &str| {
        format!(
            "INSERT OR REPLACE INTO item_runs(run_id, batch_id, item_id, lock_key,
                 resources_json, state, claimed_at)
             VALUES ('{id}', 'pb-1', '{item}', 'k', '[]', 'claimed', '{AT}')"
        )
    };
    refused_sql(&c, &run(RUN, "i2"));
    refused_sql(&c, &run(RUN2, "i1"));
    assert_eq!(f.store.run(RUN).unwrap().unwrap().state, "running");
    // The claim table: a hold's id, and the active hold of a resource.
    let hold_id: i64 = c
        .query_row("SELECT hold_id FROM resource_holds", [], |r| r.get(0))
        .unwrap();
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO resource_holds(hold_id, resource, batch_id, item_id, state,
                 since, released_at)
             VALUES ({hold_id}, 'demo-local/other', 'pb-1', 'i2', 'released', '{AT}', '{AT}')"
        ),
    );
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO resource_holds(resource, batch_id, item_id, state, since)
             VALUES ('{LOCK}', 'pb-1', 'i2', 'held', '{AT}')"
        ),
    );
    assert_eq!(
        holds(&f),
        vec![(LOCK.to_owned(), "pb-1".to_owned(), "held".to_owned())]
    );
    // Advisories and lift claims: their sequence numbers.
    c.execute_batch(&format!(
        "INSERT INTO quiescence_checks(seq, hold_id, quarantine_gen, outcome, detail, at)
         VALUES (5, {hold_id}, 1, 'busy', 'd', '{AT}');
         INSERT INTO lift_claims(seq, hold_id, quarantine_gen, advisory_seq, attestation, at)
         VALUES (9, {hold_id}, 1, 5, 'a', '{AT}');"
    ))
    .unwrap();
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO quiescence_checks(seq, hold_id, quarantine_gen, outcome,
                 detail, at)
             VALUES (5, {hold_id}, 1, 'inconclusive', 'changed', '{AT}')"
        ),
    );
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO lift_claims(seq, hold_id, quarantine_gen, advisory_seq,
                 attestation, at)
             VALUES (9, {hold_id}, 1, 5, 'changed', '{AT}')"
        ),
    );
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM quiescence_checks WHERE detail = 'd'"
        ),
        1
    );
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM lift_claims WHERE attestation = 'a'"
        ),
        1
    );
}

/// The reviewer's note on P202: migration 0036 over a genuine schema-35
/// database, built by migrations 0001 to 0035 alone, whose claim table
/// still names `batches`. It holds an approved batch's holds, an advisory
/// and a lift claim, and all three tables' AUTOINCREMENT counters are
/// raised above their largest ids; after the upgrade every row is kept,
/// every counter continues where it was, and the guards are in place.
#[test]
fn migration_0036_upgrades_a_genuine_schema_35_database() {
    let dir = private_tempdir();
    drop(Store::open(dir.path()).unwrap());
    let db = dir.path().join("desk.db");
    let identity: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key = 'root_identity'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db.clone().into_os_string();
        p.push(suffix);
        let _ = std::fs::remove_file(p);
    }
    let migrations = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/migrations");
    let mut files: Vec<_> = std::fs::read_dir(&migrations)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sql"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 67);
    assert!(files[35].ends_with("0036_item_runs.sql"));
    {
        let mut c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        let tx = c.transaction().unwrap();
        for f in &files[..35] {
            tx.execute_batch(&std::fs::read_to_string(f).unwrap())
                .unwrap();
        }
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('root_identity', ?1)",
            [&identity],
        )
        .unwrap();
        tx.execute_batch("PRAGMA user_version = 35;").unwrap();
        tx.commit().unwrap();
        // Genuinely schema 35: the claim table names `batches`, and there
        // are no run tables.
        let parents: String = c
            .query_row(
                "SELECT group_concat(\"table\", ',') FROM pragma_foreign_key_list('resource_holds')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(parents, "batches");
        assert_eq!(
            count(
                &c,
                "SELECT count(*) FROM sqlite_schema WHERE name IN ('item_runs', 'run_commands')"
            ),
            0
        );
        c.execute_batch(&format!(
            "INSERT INTO plans(plan_id, catalog_rev, created_at, plan_json)
             VALUES ('plan-1', 1, '{AT}', '{{}}');
             INSERT INTO batches(batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at,
                 expires_at, state)
             VALUES ('ab-1', 'plan-1', '{{}}', '{}', '{AT}', '{AT}', 'approved');
             INSERT INTO resource_holds(hold_id, resource, batch_id, item_id, state,
                 quarantine_gen, since, reason)
             VALUES (41, 'demo-local/dpkg', 'ab-1', 'i1', 'quarantined', 1, '{AT}', 'test');
             INSERT INTO resource_holds(hold_id, resource, batch_id, item_id, state, since,
                 released_at)
             VALUES (57, 'demo-local/npm', 'ab-1', 'i2', 'released', '{AT}', '{AT}');
             INSERT INTO quiescence_checks(seq, hold_id, quarantine_gen, outcome, detail, at)
             VALUES (5, 41, 1, 'no_holder_seen', 'd', '{AT}');
             INSERT INTO lift_claims(seq, hold_id, quarantine_gen, advisory_seq, attestation, at)
             VALUES (9, 57, 1, 5, 'a', '{AT}');
             UPDATE sqlite_sequence SET seq = 90 WHERE name = 'resource_holds';
             UPDATE sqlite_sequence SET seq = 70 WHERE name = 'quiescence_checks';
             UPDATE sqlite_sequence SET seq = 50 WHERE name = 'lift_claims';",
            "b".repeat(64)
        ))
        .unwrap();
        assert_eq!(
            count(
                &c,
                "SELECT count(*) FROM sqlite_sequence WHERE (name, seq) IN \
                 (VALUES ('resource_holds', 90), ('quiescence_checks', 70), ('lift_claims', 50))"
            ),
            3
        );
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let held = store.active_holds().unwrap();
    assert_eq!(
        held.iter()
            .map(|h| (h.hold_id, h.resource.as_str(), h.state.as_str()))
            .collect::<Vec<_>>(),
        vec![(41, "demo-local/dpkg", "quarantined")]
    );
    assert_eq!(store.lift_claims(57).unwrap().len(), 1);
    drop(store);
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    assert_eq!(count(&c, "PRAGMA user_version"), 67);
    let parents: String = c
        .query_row(
            "SELECT coalesce(group_concat(\"table\", ','), '') FROM pragma_foreign_key_list('resource_holds')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(parents, "", "the reference to batches is now a trigger");
    // Each counter continues where it was, above the largest kept id.
    c.execute_batch(&format!(
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-local/account:x', 'ab-1', 'i3', 'held', '{AT}');
         INSERT INTO quiescence_checks(hold_id, quarantine_gen, outcome, detail, at)
         VALUES (41, 1, 'busy', 'new', '{AT}');
         INSERT INTO lift_claims(hold_id, quarantine_gen, attestation, at)
         VALUES (41, 1, 'new', '{AT}');"
    ))
    .unwrap();
    assert_eq!(
        count(
            &c,
            "SELECT hold_id FROM resource_holds WHERE resource = 'demo-local/account:x'"
        ),
        91
    );
    assert_eq!(
        count(&c, "SELECT seq FROM quiescence_checks WHERE detail = 'new'"),
        71
    );
    assert_eq!(
        count(&c, "SELECT seq FROM lift_claims WHERE attestation = 'new'"),
        51
    );
    // The kept rows, and their guards.
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM quiescence_checks WHERE seq = 5 AND hold_id = 41"
        ),
        1
    );
    refused_sql(&c, "DELETE FROM resource_holds WHERE hold_id = 57");
    refused_sql(
        &c,
        "UPDATE resource_holds SET state = 'held' WHERE hold_id = 41",
    );
    refused_sql(&c, "DELETE FROM quiescence_checks");
    refused_sql(&c, "UPDATE lift_claims SET attestation = 'b'");
    refused_sql(
        &c,
        &format!(
            "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
             VALUES ('demo-local/other', 'no-such-batch', 'i1', 'held', '{AT}')"
        ),
    );
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('item_runs', 'run_commands', \
             'run_commands_one_running', 'run_commands_no_replace')"
        ),
        4
    );
}

// ---------------------------------------------------------------------------
// Reviews P228-C1, P229: a quarantine is not lifted, nor a lock let go,
// while a signed `go` of the run (or a single-phase `act` from before
// migration 0040) may still start or run on its host.

/// A root command of the run, admitted, its `act` signed through the
/// recording gate with `expires_at`, and its `go` too when `go`.
fn signed_root(
    f: &ClickFixture,
    i1: &ClickItem,
    n: u8,
    tool: &str,
    expires_at: chrono::DateTime<chrono::Utc>,
    go: bool,
) {
    let mut c = call(RUN, "pb-1", i1, tool, "{}");
    c.kind = CommandKind::Root;
    f.store
        .admit_command_as(&c, &cmd_id(n), &clock(21), None)
        .unwrap();
    f.store
        .with_run_gate_recording("demo-local", RUN, &cmd_id(n), |_, _, gate| {
            assert_eq!(
                gate.command.as_ref().map(|c| c.command_id.as_str()),
                Some(cmd_id(n).as_str())
            );
            assert!(!gate.act_signed && !gate.go_signed);
            ((), Some(Signing::Act(expires_at)))
        })
        .unwrap();
    if go {
        f.store
            .with_run_gate_recording("demo-local", RUN, &cmd_id(n), |_, _, gate| {
                assert!(gate.act_signed && !gate.go_signed);
                ((), Some(Signing::Go(expires_at)))
            })
            .unwrap();
    }
}

/// The quarantined hold's id and generation.
fn quarantined(f: &ClickFixture) -> (i64, i64) {
    let h = f
        .store
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.resource == LOCK && h.state == "quarantined")
        .unwrap();
    (h.hold_id, h.quarantine_gen.unwrap())
}

/// Review P229-C1: a signed `go` with no sealed terminal evidence keeps
/// the quarantine past every deadline the desk could compute (its expiry,
/// the unit's `RuntimeMaxSec`, any stop timeout): there is no expiry
/// fallback. Only a recorded closure lifts it. A second `go`, or a second
/// `act`, of one command is refused by the tables, and so is a `go` with
/// no `act`; every row is append-only.
#[test]
fn a_signed_go_keeps_the_quarantine_until_closed_whatever_its_expiry() {
    let expires = t(21) + Duration::minutes(15);
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    signed_root(&f, &i1, 1, "t1", expires, true);
    for signing in [Signing::Act(expires), Signing::Go(expires)] {
        assert!(
            f.store
                .with_run_gate_recording("demo-local", RUN, &cmd_id(1), |_, _, _| (
                    (),
                    Some(signing)
                ))
                .is_err(),
            "{signing:?} twice"
        );
    }
    // A `go` for a command whose `act` was never signed.
    let mut c = call(RUN, "pb-1", &i1, "t2", "{}");
    c.kind = CommandKind::Root;
    f.store
        .admit_command_as(&c, &cmd_id(2), &clock(21), None)
        .unwrap();
    assert!(
        f.store
            .with_run_gate_recording("demo-local", RUN, &cmd_id(2), |_, _, _| (
                (),
                Some(Signing::Go(expires))
            ))
            .is_err()
    );
    f.store
        .finish_command(&cmd_id(2), r#"{"kind":"root","state":"not_signed"}"#, t(21))
        .unwrap();
    f.store
        .command_uncertain(&cmd_id(1), "no sealed answer to its cancel", t(22))
        .unwrap();
    let (hold, generation) = quarantined(&f);
    let open = f.store.hold_outstanding(hold).unwrap();
    assert_eq!(
        open,
        vec![ud_store::Outstanding {
            command_id: cmd_id(1),
            run_id: RUN.into(),
            single_phase: false,
        }]
    );
    // Long past the expiry, the unit's bound and any stop timeout.
    for at in [
        t(30),
        expires + Duration::hours(2),
        expires + Duration::days(365),
    ] {
        let refused = f.store.lift_quarantine(hold, generation, at).unwrap_err();
        assert!(
            matches!(&refused, ud_store::LiftError::OutstandingRequests { ids } if ids == &[cmd_id(1)]),
            "{refused:?}"
        );
        assert!(refused.to_string().contains("may still start or run"));
    }
    assert!(
        f.store
            .record_request_closed(&cmd_id(1), "cancelled_before_start", t(31))
            .unwrap()
    );
    assert!(
        !f.store
            .record_request_closed(&cmd_id(1), "ended", t(32))
            .unwrap(),
        "recorded once"
    );
    assert!(f.store.hold_outstanding(hold).unwrap().is_empty());
    f.store.lift_quarantine(hold, generation, t(33)).unwrap();
    assert!(holds(&f).is_empty());
    let c = raw(&f);
    refused_sql(&c, "UPDATE request_closures SET state = 'ended'");
    refused_sql(&c, "DELETE FROM request_closures");
    refused_sql(
        &c,
        "UPDATE signed_acts SET expires_at = '2000-01-01T00:00:00.000000Z'",
    );
    refused_sql(&c, "DELETE FROM signed_acts");
    refused_sql(
        &c,
        "UPDATE signed_gos SET expires_at = '2000-01-01T00:00:00.000000Z'",
    );
    refused_sql(&c, "DELETE FROM signed_gos");
    refused_sql(
        &c,
        &format!(
            "INSERT INTO single_phase_acts(command_id) VALUES ('{}')",
            cmd_id(1)
        ),
    );
}

/// Reviews P228-C1, P229, no false negative: a command with a signed
/// `act` and no `go` (claimed on its host, inert) keeps nothing, even
/// uncertain; one whose `go` ended (a sealed terminal result), or never
/// signed, keeps nothing; a run whose root command, with a `go`, finished
/// with a result that is not terminal keeps its lock quarantined when it
/// ends, whatever path ends it; and a closure needs a signed request.
#[test]
fn only_a_signed_go_without_terminal_evidence_is_outstanding() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    let expires = t(21) + Duration::minutes(15);
    signed_root(&f, &i1, 1, "t1", expires, true);
    f.store
        .finish_command(&cmd_id(1), r#"{"kind":"root","state":"ended"}"#, t(22))
        .unwrap();
    // Admitted, never signed.
    let mut c = call(RUN, "pb-1", &i1, "t2", "{}");
    c.kind = CommandKind::Root;
    f.store
        .admit_command_as(&c, &cmd_id(2), &clock(23), None)
        .unwrap();
    f.store
        .finish_command(&cmd_id(2), r#"{"kind":"root","state":"not_signed"}"#, t(24))
        .unwrap();
    assert!(f.store.outstanding_requests(RUN).unwrap().is_empty());
    assert!(
        f.store
            .record_request_closed(&cmd_id(2), "ended", t(25))
            .is_err(),
        "no signed request"
    );
    // An `act` alone, its answer lost: claimed at most, and inert.
    signed_root(&f, &i1, 4, "t4", expires, false);
    f.store
        .finish_command(&cmd_id(4), r#"{"kind":"root","state":"not_signed"}"#, t(25))
        .unwrap();
    assert!(f.store.outstanding_requests(RUN).unwrap().is_empty());
    // A `go` whose finished result shows nothing terminal.
    signed_root(&f, &i1, 3, "t3", expires, true);
    f.store
        .finish_command(&cmd_id(3), r#"{"kind":"root","state":"running"}"#, t(26))
        .unwrap();
    assert_eq!(f.store.outstanding_requests(RUN).unwrap().len(), 1);
    assert!(f.store.end_run(RUN, "updated", "verified", t(28)).unwrap());
    assert_eq!(
        holds(&f),
        vec![(LOCK.to_owned(), "pb-1".to_owned(), "quarantined".to_owned())]
    );
    let reason: String = raw(&f)
        .query_row(
            "SELECT reason FROM resource_holds WHERE state = 'quarantined'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reason, ud_store::OUTSTANDING_REASON);
}

/// Review P229-C3: the `act`s signed before migration 0040 were
/// single-phase (their wrapper started a unit on the `act` alone), so the
/// migration marks every one; each stays outstanding until a sealed
/// answer recorded since closes it. A finished `refused` never counts
/// (a pre-P227 `refused` could hide a running first invocation), nor any
/// other finished result but `not_signed` (nothing was sent), nor any
/// expiry: the 0039 backfill's never-expiring rows and an `act` the
/// 0039-era desk signed alike. `act`s signed after it are two-phase.
#[test]
fn migration_0040_marks_single_phase_acts_closed_only_by_a_sealed_answer() {
    let f = click_fixture();
    let i1 = f.items().remove(0);
    f.click("pb-1", t(10));
    running(&f, "pb-1");
    let expires = t(21) + Duration::minutes(15);
    for (n, state) in [
        (1, "refused"),
        (2, "ended"),
        (3, "cancelled_before_start"),
        (4, "not_signed"),
    ] {
        signed_root(&f, &i1, n, &format!("t{n}"), expires, false);
        f.store
            .finish_command(
                &cmd_id(n),
                &format!(r#"{{"kind":"root","state":"{state}"}}"#),
                t(22),
            )
            .unwrap();
    }
    // As 0039 backfilled them: never expiring.
    signed_root(
        &f,
        &i1,
        5,
        "t5",
        chrono::DateTime::<chrono::Utc>::MAX_UTC,
        false,
    );
    f.store
        .command_uncertain(&cmd_id(5), "an old ledger's command", t(22))
        .unwrap();
    // The database as it stood at schema 39.
    let ClickFixture { dir, store, .. } = f;
    drop(store);
    {
        let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        c.execute_batch(
            "DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; PRAGMA user_version = 39;",
        )
        .unwrap();
    }
    let store = ud_store::Store::open(dir.path()).unwrap();
    let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        67
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM single_phase_acts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        5,
        "every act signed before the migration"
    );
    let open: Vec<(String, bool)> = store
        .outstanding_requests(RUN)
        .unwrap()
        .into_iter()
        .map(|o| (o.command_id, o.single_phase))
        .collect();
    assert_eq!(
        open,
        vec![
            (cmd_id(1), true),
            (cmd_id(2), true),
            (cmd_id(3), true),
            (cmd_id(5), true)
        ]
    );
    for n in [1, 2, 3, 5] {
        assert!(
            store
                .record_request_closed(&cmd_id(n), "cancelled_before_start", t(40))
                .unwrap()
        );
    }
    assert!(store.outstanding_requests(RUN).unwrap().is_empty());
    // The marks are the migration's alone.
    refused_sql(
        &c,
        &format!(
            "INSERT INTO single_phase_acts(command_id) VALUES ('{}')",
            cmd_id(9)
        ),
    );
    refused_sql(&c, "DELETE FROM single_phase_acts");
    refused_sql(&c, "UPDATE single_phase_acts SET command_id = 'x'");
    drop(dir);
}

/// PLAN Task 28 Part B2d: a user-level item's root read goes as the
/// host's dedicated account, the desk's control account. Admission takes
/// it only for the account the host's record at the snapshot's revision
/// marks dedicated, logging in as it with that record's login key, while
/// the latest record still enrols it so; the ledger's row names that
/// account. Any other account, login or key is refused, and the item's own
/// admission never takes the dedicated login.
#[test]
fn a_control_read_goes_only_as_the_snapshots_dedicated_account() {
    let f = click_fixture();
    f.store
        .set_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: CLICK_FP.into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(0),
            },
        )
        .unwrap();
    let mut items = f.items();
    items[1].account = "alice".into();
    let alice = items[1].clone();
    f.store
        .insert_click_snapshot(&ud_core::click::ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items,
        })
        .unwrap();
    let c = clock(20);
    assert_eq!(
        f.store.claim_run("pb-1", "i2", RUN, &[], &c).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        f.store.start_run(RUN, Duration::hours(1), &c).unwrap(),
        RunStart::Started { .. }
    ));
    let req = r#"{"verb":"path-read"}"#;
    let as_login = |login: &'static str, key: &'static str| CommandCall {
        send_to: SendTo {
            host_id: &alice.host_id,
            destination: &alice.destination,
            login: Some(login),
            login_key_id: key,
        },
        kind: CommandKind::Root,
        ..call(RUN, "pb-1", &alice, "t1", req)
    };
    let other = |m: &str| CommandAdmission::Refused(CommandRefusal::OtherDestination(m.into()));
    let ok = as_login("update-desk", CLICK_REMOTE_KEY);
    // The item's own admission never takes another account's login.
    assert!(matches!(
        f.store.admit_command_as(&ok, &cmd_id(1), &c, None).unwrap(),
        CommandAdmission::Refused(CommandRefusal::OtherDestination(_))
    ));
    // Not the dedicated account, not its login, not its key.
    assert_eq!(
        f.store
            .admit_command_as(
                &as_login("alice", CLICK_REMOTE_KEY),
                &cmd_id(1),
                &c,
                Some("alice")
            )
            .unwrap(),
        other("the account is not the host's dedicated account in the record the click named")
    );
    assert_eq!(
        f.store
            .admit_command_as(
                &as_login("alice", CLICK_REMOTE_KEY),
                &cmd_id(1),
                &c,
                Some("update-desk")
            )
            .unwrap(),
        other("the login is not the click's account")
    );
    assert_eq!(
        f.store
            .admit_command_as(
                &as_login("update-desk", "SHA256:other"),
                &cmd_id(1),
                &c,
                Some("update-desk")
            )
            .unwrap(),
        other("the login's identity key is not the click's login key")
    );
    assert_eq!(
        f.store
            .check_control_send_to("pb-1", &alice, "update-desk", &ok.send_to)
            .unwrap(),
        None
    );
    assert!(f.store.run_commands(RUN).unwrap().is_empty());
    // Admitted as the dedicated account, and recorded so.
    assert!(matches!(
        f.store
            .admit_command_as(&ok, &cmd_id(1), &c, Some("update-desk"))
            .unwrap(),
        CommandAdmission::Admitted { seq: 1, .. }
    ));
    let rows = f.store.run_commands(RUN).unwrap();
    assert_eq!(rows[0].account, "update-desk");
    assert!(f.store.finish_command(&cmd_id(1), "{}", t(21)).unwrap());
    // The latest record marks another account dedicated: refused.
    let mut e = click_remote_enrolment(30);
    for a in &mut e.accounts {
        a.dedicated = a.name == "alice";
    }
    f.store.record_host_enrolment(&e).unwrap();
    let ok2 = CommandCall {
        tool_call_id: "t2",
        ..ok
    };
    assert_eq!(
        f.store
            .admit_command_as(&ok2, &cmd_id(2), &c, Some("update-desk"))
            .unwrap(),
        other("the host's current record does not enrol the click's account and login key")
    );
}
