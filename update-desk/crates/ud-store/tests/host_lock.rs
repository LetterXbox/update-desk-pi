//! PLAN Task 33 Batch 2 (DESIGN 15.2.5, 15.2.7, 15.2.8 step 7): one
//! host-operation lock per machine, its epoch, drain and reads, apt
//! maintenance, the daily health results, and the owner's recovery
//! decision, taken over in one compare-and-set.

mod common;

use chrono::Duration;
use common::*;
use ud_core::clock::TestClock;
use ud_store::{
    LiftError, ReadEnd, RecoveryKind, RunClaim, RunConclusion, RunStart, STEP_COVERED, TakenOver,
};

const RUN: &str = "0123456789abcdef0123456789abcdef";
const RUN2: &str = "fedcba9876543210fedcba9876543210";
const LOCK: &str = "demo-local/machine";

fn clock(secs: i64) -> TestClock {
    TestClock::new(t(secs))
}

fn running(f: &ClickFixture, batch: &str, run: &str) {
    let c = clock(20);
    assert_eq!(
        f.store.claim_run(batch, "i1", run, &[], &c).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        f.store.start_run(run, Duration::hours(1), &c).unwrap(),
        RunStart::Started { .. }
    ));
}

fn raw(f: &ClickFixture) -> rusqlite::Connection {
    rusqlite::Connection::open(f.dir.path().join("desk.db")).unwrap()
}

/// The run ended *failed, not restored*, its lock quarantined, after it
/// recorded a backup when `backup`.
fn quarantined(f: &ClickFixture, backup: bool) -> (i64, i64) {
    f.click("pb-1", t(10));
    running(f, "pb-1", RUN);
    if backup {
        f.store
            .record_run_step(
                RUN,
                STEP_COVERED,
                r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
                t(21),
            )
            .unwrap();
    }
    assert_eq!(
        f.store
            .conclude_run(
                RUN,
                "failed_not_restored",
                "not restored",
                "{}",
                true,
                false,
                t(30)
            )
            .unwrap(),
        RunConclusion::Ended
    );
    let h = f
        .store
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    (h.hold_id, h.quarantine_gen.unwrap())
}

/// DESIGN 15.2.5: one machine enrolled as two hosts is refused, naming
/// the other, whichever fact matches; nothing is recorded. A fact not
/// given keeps the one recorded.
#[test]
fn duplicate_machine_refused() {
    let f = click_fixture();
    let s = &f.store;
    s.record_host_machine("demo-local", Some("SHA256:key-a"), None, t(1))
        .unwrap();
    let e = s
        .record_host_machine("demo-remote", Some("SHA256:key-a"), None, t(2))
        .unwrap_err();
    assert!(e.to_string().contains("\"demo-local\""), "{e}");
    s.record_host_machine("demo-local", None, Some(&"1".repeat(64)), t(3))
        .unwrap();
    let e = s
        .record_host_machine(
            "demo-remote",
            Some("SHA256:key-b"),
            Some(&"1".repeat(64)),
            t(4),
        )
        .unwrap_err();
    assert!(e.to_string().contains("duplicate"), "{e}");
    let c = raw(&f);
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM host_machines WHERE host_id = 'demo-remote'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    let (key, id): (Option<String>, Option<String>) = c
        .query_row(
            "SELECT host_key, machine_id_sha256 FROM host_machines WHERE host_id = 'demo-local'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (key.as_deref(), id.as_deref()),
        (Some("SHA256:key-a"), Some("1".repeat(64).as_str()))
    );
    // Another machine is another host; the lock is the host's, fixed.
    s.record_host_machine("demo-remote", Some("SHA256:key-b"), None, t(5))
        .unwrap();
    assert_eq!(s.host_lock_key("demo-local").unwrap(), LOCK);
}

/// DESIGN 15.2.5 *Drain*: a drain stops admitting reads; the read in
/// flight is overlapped by the epoch the claim raises, and the claim
/// ends the drain.
#[test]
fn drain_then_overlap() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    assert_eq!(s.admit_read("r1", LOCK, t(11)).unwrap(), Some(0));
    s.begin_drain(LOCK, t(12)).unwrap();
    assert_eq!(s.admit_read("r2", LOCK, t(12)).unwrap(), None);
    assert_eq!(s.reads_in_flight(LOCK).unwrap(), 1);
    running(&f, "pb-1", RUN);
    assert_eq!(s.lock_epoch(LOCK).unwrap(), 1);
    assert_eq!(s.end_read("r1").unwrap(), ReadEnd::Overlapped);
    // While the run holds the lock, no read is admitted.
    assert_eq!(s.admit_read("r3", LOCK, t(25)).unwrap(), None);
    assert!(s.end_run(RUN, "updated", "ok", t(30)).unwrap());
    assert_eq!(s.admit_read("r4", LOCK, t(31)).unwrap(), Some(1));
    assert_eq!(s.end_read("r4").unwrap(), ReadEnd::Published);
}

/// DESIGN 15.2.5: a read overlapped by apt maintenance is not published,
/// and no *Not working* comes of it; maintenance waits for a pending
/// click and for the drain (the lowest priority).
#[test]
fn overlapped_read_unpublished() {
    let f = click_fixture();
    let s = &f.store;
    assert_eq!(s.admit_read("r1", LOCK, t(1)).unwrap(), Some(0));
    assert!(s.begin_maintenance(LOCK, t(2)).unwrap());
    assert_eq!(s.end_read("r1").unwrap(), ReadEnd::Overlapped);
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), None);
    // While maintenance holds the lock, a clicked item waits.
    f.click("pb-1", t(10));
    assert!(matches!(
        s.claim_run("pb-1", "i1", RUN, &[], &clock(11)).unwrap(),
        RunClaim::Waiting {
            quarantined: false,
            ..
        }
    ));
    s.end_maintenance(LOCK).unwrap();
    // A pending click of the machine keeps maintenance out.
    assert!(!s.begin_maintenance(LOCK, t(12)).unwrap());
    // A published failure marks the row *Not working since*; a pass clears it.
    let fail = serde_json::json!({ "check": "service" });
    s.record_health("demo-daemon", "demo-local", false, &fail, t(40))
        .unwrap();
    s.record_health("demo-daemon", "demo-local", false, &fail, t(50))
        .unwrap();
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), Some(t(40)));
    s.record_health("demo-daemon", "demo-local", true, &fail, t(60))
        .unwrap();
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), None);
}

/// A stopped desk's maintenance, reads and drains are ended at its next
/// start; a hold from before Batch 2 (`<host>/account:…`) still blocks.
#[test]
fn transients_end_at_start_and_old_holds_still_block() {
    let f = click_fixture();
    let s = &f.store;
    assert!(s.begin_maintenance(LOCK, t(1)).unwrap());
    assert_eq!(
        s.admit_read("r1", "demo-remote/machine", t(1)).unwrap(),
        Some(0)
    );
    s.begin_drain("demo-remote/machine", t(2)).unwrap();
    assert_eq!(s.clear_host_lock_transients().unwrap(), 3);
    assert_eq!(s.reads_in_flight("demo-remote/machine").unwrap(), 0);
    assert!(s.begin_maintenance(LOCK, t(3)).unwrap());
    s.end_maintenance(LOCK).unwrap();
    f.click("pb-1", t(10));
    raw(&f)
        .execute_batch(
            "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
             VALUES ('demo-local/account:deploy', 'pb-1', 'i2', 'held',
                     '2026-10-22T10:00:00.000000Z')",
        )
        .unwrap();
    assert_eq!(
        s.claim_run("pb-1", "i1", RUN, &[], &clock(11)).unwrap(),
        RunClaim::Waiting {
            resource: "demo-local/account:deploy".into(),
            quarantined: false
        }
    );
    assert_eq!(s.admit_read("r2", LOCK, t(12)).unwrap(), None);
}

/// DESIGN 15.2.5 *Recovery takes over the lock* (the coordinator's
/// ruling): Restore takes the quarantined hold over in one
/// compare-and-set, the host never free: a pending click cannot claim
/// meanwhile; a second takeover of the same generation, or a stale one, is
/// refused; the run is reopened for recovery 1, and its end closes it.
#[test]
fn recovery_takes_lock_cas() {
    let f = click_fixture();
    let s = &f.store;
    let (hold, generation) = quarantined(&f, true);
    let epoch = s.lock_epoch(LOCK).unwrap();
    f.click("pb-2", t(31));
    assert!(matches!(
        s.claim_run("pb-2", "i1", RUN2, &[], &clock(32)).unwrap(),
        RunClaim::Waiting {
            quarantined: true,
            ..
        }
    ));
    assert!(matches!(
        s.take_over(hold, generation + 1, RecoveryKind::Restore, t(33)),
        Err(LiftError::StaleGeneration { .. })
    ));
    assert_eq!(
        s.take_over(hold, generation, RecoveryKind::Restore, t(34))
            .unwrap(),
        TakenOver::Restore {
            run_id: RUN.into(),
            recovery: 1
        }
    );
    // One winner: the same decision again finds nothing quarantined.
    assert!(matches!(
        s.take_over(hold, generation, RecoveryKind::Accept, t(35)),
        Err(LiftError::NotQuarantined)
    ));
    let active = s.active_holds().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(
        (active[0].resource.as_str(), active[0].state.as_str()),
        (LOCK, "held")
    );
    assert_ne!(active[0].hold_id, hold);
    assert_eq!(s.lock_epoch(LOCK).unwrap(), epoch + 1);
    // The other batch's item still waits: the host was never free.
    assert!(matches!(
        s.claim_run("pb-2", "i1", RUN2, &[], &clock(36)).unwrap(),
        RunClaim::Waiting {
            quarantined: false,
            ..
        }
    ));
    let run = s.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.outcome.as_deref()),
        ("running", None)
    );
    assert_eq!(s.open_recovery(RUN).unwrap(), Some(1));
    assert_eq!(s.lift_claims(hold).unwrap().len(), 1);
    // The reopened run's end closes the recovery and releases the lock.
    assert!(
        s.end_run(RUN, "failed_restored", "restored", t(40))
            .unwrap()
    );
    let r = s.run_recoveries(RUN).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(
        (
            r[0].kind.as_str(),
            r[0].prior_outcome.as_deref(),
            r[0].outcome.as_deref()
        ),
        (
            "restore",
            Some("failed_not_restored"),
            Some("failed_restored")
        )
    );
    assert_eq!(s.open_recovery(RUN).unwrap(), None);
    assert_eq!(
        s.claim_run("pb-2", "i1", RUN2, &[], &clock(41)).unwrap(),
        RunClaim::Claimed
    );
}

/// Restore needs a recorded backup; Accept releases the lock with the
/// owner's attestation and leaves an ended run as it was.
#[test]
fn accept_releases_and_restore_needs_a_backup() {
    let f = click_fixture();
    let s = &f.store;
    let (hold, generation) = quarantined(&f, false);
    assert!(matches!(
        s.take_over(hold, generation, RecoveryKind::Restore, t(31)),
        Err(LiftError::NotRecoverable(_))
    ));
    assert_eq!(
        s.take_over(hold, generation, RecoveryKind::Accept, t(32))
            .unwrap(),
        TakenOver::Accepted { run_id: RUN.into() }
    );
    assert!(s.active_holds().unwrap().is_empty());
    assert_eq!(
        s.lift_claims(hold).unwrap(),
        vec![(None, ud_store::ACCEPT_ATTESTATION.to_owned())]
    );
    let run = s.run(RUN).unwrap().unwrap();
    assert_eq!(run.outcome.as_deref(), Some("failed_not_restored"));
    let r = s.run_recoveries(RUN).unwrap();
    assert_eq!(r[0].outcome.as_deref(), Some(ud_store::ACCEPTED_AS_IS));
}

/// An uncertain run the owner accepts ends *accepted as it is*.
#[test]
fn an_accepted_uncertain_run_ends() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    assert!(
        s.run_uncertain(RUN, "the transport was cut", t(25))
            .unwrap()
    );
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        RecoveryKind::Accept,
        t(30),
    )
    .unwrap();
    let run = s.run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.outcome.as_deref()),
        ("ended", Some(ud_store::ACCEPTED_AS_IS))
    );
    // A reopened run is refused by the schema without an open recovery.
    let c = raw(&f);
    assert!(
        c.execute(
            "UPDATE item_runs SET state = 'running', outcome = NULL, ended_at = NULL WHERE run_id = ?1",
            [RUN],
        )
        .is_err()
    );
}

/// Review P320-C5: a claimed run from before Batch 2 (its key
/// `<host>/account:…`) that a restart left resumes in the machine lock's
/// domain: it waits while maintenance holds `<host>/machine`, and its
/// resumption moves its key there and advances the machine's epoch.
#[test]
fn a_legacy_claim_resumes_under_the_machine_lock() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    raw(&f)
        .execute(
            "INSERT INTO item_runs(run_id, batch_id, item_id, lock_key, resources_json, state,
                 claimed_at)
             VALUES (?1, 'pb-1', 'i1', 'demo-local/account:update-desk', '[]', 'claimed',
                     '2026-10-22T10:00:11.000000Z')",
            [RUN],
        )
        .unwrap();
    assert!(
        s.begin_maintenance(LOCK, t(12)).unwrap() || {
            // A pending click keeps maintenance out; take it as the scheduler
            // would once the item is claimed elsewhere: by hand here.
            raw(&f)
                .execute(
                    "INSERT INTO host_maintenance(lock_key, started_at)
                 VALUES ('demo-local/machine', '2026-10-22T10:00:12.000000Z')",
                    [],
                )
                .unwrap();
            true
        }
    );
    assert!(matches!(
        s.claim_run("pb-1", "i1", RUN2, &[], &clock(13)).unwrap(),
        RunClaim::Waiting { .. }
    ));
    assert_eq!(
        s.run(RUN).unwrap().unwrap().lock_key,
        "demo-local/account:update-desk"
    );
    s.end_maintenance(LOCK).unwrap();
    let before = s.lock_epoch(LOCK).unwrap();
    assert_eq!(
        s.claim_run("pb-1", "i1", RUN2, &[], &clock(14)).unwrap(),
        RunClaim::Resumed { run_id: RUN.into() }
    );
    assert_eq!(s.run(RUN).unwrap().unwrap().lock_key, LOCK);
    assert_eq!(s.lock_epoch(LOCK).unwrap(), before + 1);
    let held: Vec<String> = s
        .active_holds()
        .unwrap()
        .into_iter()
        .map(|h| h.resource)
        .collect();
    assert_eq!(held, vec![LOCK.to_owned()]);
}

/// Review P320-C1: a maintenance request whose end is not established
/// keeps the lock, across a desk restart; only once it is followed to its
/// end does the left maintenance release it.
#[test]
fn maintenance_keeps_the_lock_until_its_requests_end() {
    let f = click_fixture();
    let s = &f.store;
    let req = "aa".repeat(16);
    assert!(s.begin_maintenance(LOCK, t(1)).unwrap());
    let cat = s.catalog_at(f.catalog_rev).unwrap();
    let ctx_local: &'static str =
        Box::leak(cat.trust_context("demo-local").unwrap().into_boxed_str());
    let ctx_remote: &'static str =
        Box::leak(cat.trust_context("demo-remote").unwrap().into_boxed_str());
    let new = |id: &'static str, host: &'static str, record: &'static str| ud_store::NewRequest {
        request_id: id,
        host_id: host,
        record_id: record,
        check_id: RUN,
        enrolment_rev: 1,
        verb: "apt-plan",
        catalog_rev: f.catalog_rev,
        connection: if host == "demo-local" {
            ctx_local
        } else {
            ctx_remote
        },
        key_slot: "slot-1",
    };
    let req2 = "bb".repeat(16);
    let (r1, r2): (&'static str, &'static str) = (
        Box::leak(req.clone().into_boxed_str()),
        Box::leak(req2.clone().into_boxed_str()),
    );
    // Never outside maintenance.
    assert!(
        s.maintenance_request_started(&new(r1, "demo-remote", "demo-agent"), t(2))
            .is_err()
    );
    s.maintenance_request_started(&new(r1, "demo-local", "demo-daemon"), t(2))
        .unwrap();
    // Review P321-C1: while it is not known to have ended, no further
    // request on the machine is admitted, from any card.
    let e = s
        .maintenance_request_started(&new(r2, "demo-local", "demo-other"), t(3))
        .unwrap_err();
    assert!(e.to_string().contains("not known to have ended"), "{e}");
    // Its reply was lost: the holder ends, the lock stays, left for the
    // follower (nothing waits for it).
    assert!(!s.maintenance_left(LOCK).unwrap());
    assert!(!s.end_maintenance(LOCK).unwrap());
    assert!(s.maintenance_left(LOCK).unwrap());
    f.click("pb-1", t(10));
    assert!(matches!(
        s.claim_run("pb-1", "i1", RUN, &[], &clock(11)).unwrap(),
        RunClaim::Waiting { .. }
    ));
    // A restart keeps it too, and leaves it to the follower.
    s.clear_host_lock_transients().unwrap();
    assert!(s.lock_holder(LOCK).unwrap().is_some());
    let left = s.left_maintenance_requests().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].request_id, req);
    assert_eq!(
        (left[0].catalog_rev, left[0].key_slot.as_str()),
        (f.catalog_rev, "slot-1")
    );
    assert_eq!(s.end_left_maintenance().unwrap(), 0);
    s.maintenance_request_ended(&req, t(20)).unwrap();
    assert_eq!(s.end_left_maintenance().unwrap(), 1);
    assert_eq!(
        s.claim_run("pb-1", "i1", RUN, &[], &clock(21)).unwrap(),
        RunClaim::Claimed
    );
}

/// Review P320-C2: while a host's machine is unresolved (here, its lock
/// quarantined), its identity is neither cleared nor moved, and the
/// machine cannot be enrolled again as another host.
#[test]
fn an_unresolved_host_keeps_its_identity() {
    let f = click_fixture();
    let s = &f.store;
    s.record_host_machine("demo-local", Some("SHA256:key-a"), None, t(1))
        .unwrap();
    quarantined(&f, true);
    let e = s.clear_host_state("demo-local", t(2)).unwrap_err();
    assert!(e.to_string().contains("quarantined"), "{e}");
    let e = s
        .record_host_machine("demo-remote", Some("SHA256:key-a"), None, t(40))
        .unwrap_err();
    assert!(e.to_string().contains("duplicate"), "{e}");
    assert!(s.host_unresolved("demo-local").unwrap().is_some());
    assert!(s.host_unresolved("demo-remote").unwrap().is_none());
}

/// Review P348 finding 2 (PLAN Task 33 Batch 6; DESIGN 15.2.4 and 15.2.5):
/// an enrolment of `demo-remote` replaces the key of a destination that
/// `demo-local` shares. `demo-local`'s machine id, read through the old
/// key, no longer establishes another machine, and its own lock cannot
/// admit work on the replacement machine: both hosts are in conflict and
/// its item waits, quarantined, until the owner removes one.
#[test]
fn a_key_shared_through_another_hosts_enrolment_ends_the_siblings_eligibility() {
    use ud_core::identity::DeskMachine;
    let f = click_fixture();
    let s = &f.store;
    let key = |fp: &str| ud_store::HostKey {
        fingerprint: fp.into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(1),
    };
    s.set_host_key("demo-local", &key("SHA256:key-a")).unwrap();
    s.record_probed_machine(
        "demo-local",
        Some("SHA256:key-a"),
        Some(&"1".repeat(64)),
        t(1),
    )
    .unwrap();
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Different
    );
    s.record_probed_machine(
        "demo-remote",
        Some("SHA256:key-b"),
        Some(&"2".repeat(64)),
        t(2),
    )
    .unwrap();
    s.set_host_key("demo-remote", &key("SHA256:key-b")).unwrap();
    s.share_host_key("demo-local", &key("SHA256:key-b"), t(2))
        .unwrap();
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Unknown
    );
    assert!(s.machine_conflict("demo-local").unwrap());
    assert!(s.machine_conflict("demo-remote").unwrap());
    f.click("pb-1", t(10));
    match s.claim_run("pb-1", "i1", RUN, &[], &clock(11)).unwrap() {
        RunClaim::Waiting {
            resource,
            quarantined: true,
        } => assert!(resource.contains("enrolled as two hosts"), "{resource}"),
        other => panic!("{other:?}"),
    }
    s.clear_host_state("demo-remote", t(3)).unwrap();
    assert!(!s.machine_conflict("demo-local").unwrap());
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Unknown
    );
}

/// Review P422 finding 1b: while a host's recorded machine id is not
/// current (a Re-check could not read it), its staged helper serves no
/// read, though it stays staged; once the id is read again it serves.
#[test]
fn a_staged_helper_serves_nothing_while_the_machine_is_unconfirmed() {
    let f = click_fixture();
    let s = &f.store;
    s.set_read_helper(&ud_store::ReadHelper {
        host: "demo-local".into(),
        platform: "linux-x86_64".into(),
        sha256: "a".repeat(64),
        path: "/var/cache/update-desk/helper/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: t(1),
    })
    .unwrap();
    s.record_probed_machine("demo-local", None, Some(&"1".repeat(64)), t(1))
        .unwrap();
    assert!(s.read_helper("demo-local").unwrap().is_some());
    s.record_probed_machine("demo-local", None, None, t(2))
        .unwrap();
    assert!(
        s.read_helper("demo-local").unwrap().is_none(),
        "the helper serves while the machine is unconfirmed"
    );
    s.record_probed_machine("demo-local", None, Some(&"1".repeat(64)), t(3))
        .unwrap();
    assert!(s.read_helper("demo-local").unwrap().is_some());
}

/// Review P422 finding 1 (siblings): an enrolment's confirmation that
/// meets another machine resets the hosts sharing its destination in the
/// same write as its own reset, so a stop right after that write leaves no
/// sibling's discovery on or helper staged for the old machine.
#[test]
fn an_enrolment_meeting_another_machine_resets_its_siblings_in_the_same_write() {
    let f = click_fixture();
    let s = &f.store;
    let key = ud_store::HostKey {
        fingerprint: "SHA256:key-a".into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(1),
    };
    s.set_host_key("demo-remote", &key).unwrap();
    s.record_probed_machine(
        "demo-remote",
        Some("SHA256:key-a"),
        Some(&"1".repeat(64)),
        t(1),
    )
    .unwrap();
    s.share_host_key("demo-local", &key, t(1)).unwrap();
    s.set_discovery_host(&ud_store::DiscoveryHost {
        host_id: "demo-local".into(),
        enabled: true,
        roots: vec!["/srv".into()],
        denylist: vec![],
    })
    .unwrap();
    s.set_read_helper(&ud_store::ReadHelper {
        host: "demo-local".into(),
        platform: "linux-x86_64".into(),
        sha256: "a".repeat(64),
        path: "/var/cache/update-desk/helper/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: t(1),
    })
    .unwrap();
    let machine = s
        .record_enrolled_machine(
            "demo-remote",
            Some("SHA256:key-b"),
            Some(&"2".repeat(64)),
            &["demo-local".to_owned()],
            t(2),
        )
        .unwrap();
    assert_eq!(machine, ud_store::Continuity::Another);
    let sibling = s.discovery_host("demo-local").unwrap().unwrap();
    assert!(
        !sibling.enabled
            && sibling.roots.is_empty()
            && s.read_helper("demo-local").unwrap().is_none(),
        "the sibling keeps the old machine's set-up after the primary's write: {sibling:?}"
    );
}

/// Review P348 finding 1 (PLAN Task 33 Batch 6, I(a)): the machine id
/// counts only while the key it was read through is the host's trusted key.
/// A trusted key changed alone, with nothing else about the machine
/// recorded, leaves the host's machine unknown, and its account click is
/// refused, until a probe reads the id through the new key.
#[test]
fn a_machine_id_read_through_a_key_no_longer_trusted_is_not_current() {
    use ud_core::identity::DeskMachine;
    let f = click_fixture();
    let s = &f.store;
    let key = |fp: &str| ud_store::HostKey {
        fingerprint: fp.into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(1),
    };
    let id = "1".repeat(64);
    s.set_host_key("demo-local", &key("SHA256:key-a")).unwrap();
    s.record_probed_machine("demo-local", Some("SHA256:key-a"), Some(&id), t(1))
        .unwrap();
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Different
    );
    s.set_host_key("demo-local", &key("SHA256:key-c")).unwrap();
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Unknown
    );
    assert_eq!(s.current_machine_id("demo-local").unwrap(), None);
    s.record_probed_machine("demo-local", Some("SHA256:key-c"), Some(&id), t(2))
        .unwrap();
    assert_eq!(
        s.desk_machine("demo-local", false).unwrap(),
        DeskMachine::Different
    );
}

/// Review P320-C2: two existing enrolments of one machine found when 0047
/// backfills them are a conflict: neither is claimed until the owner
/// resolves it; removing one settles the other.
#[test]
fn a_backfilled_duplicate_is_refused_until_resolved() {
    let f = click_fixture();
    let s = &f.store;
    let c = raw(&f);
    c.execute_batch(
        "INSERT INTO host_machines(host_id, host_key, recorded_at, conflict)
         VALUES ('demo-local', 'SHA256:same', '2026-10-22T10:00:00.000000Z', 1),
                ('demo-remote', 'SHA256:same', '2026-10-22T10:00:00.000000Z', 1)",
    )
    .unwrap();
    assert!(s.machine_conflict("demo-local").unwrap());
    f.click("pb-1", t(10));
    match s.claim_run("pb-1", "i1", RUN, &[], &clock(11)).unwrap() {
        RunClaim::Waiting {
            resource,
            quarantined: true,
        } => assert!(resource.contains("enrolled as two hosts"), "{resource}"),
        other => panic!("{other:?}"),
    }
    assert!(!s.begin_maintenance(LOCK, t(12)).unwrap());
    s.clear_host_state("demo-remote", t(3)).unwrap();
    assert!(!s.machine_conflict("demo-local").unwrap());
    assert_eq!(
        s.claim_run("pb-1", "i1", RUN, &[], &clock(13)).unwrap(),
        RunClaim::Claimed
    );
}

/// Review P321-C4: while a host's machine is unresolved, enrolling it
/// again as another machine is refused in the upsert's transaction; the
/// same identity still records, and once resolved a new one may.
#[test]
fn an_unresolved_machine_keeps_its_established_identity() {
    let f = click_fixture();
    let s = &f.store;
    s.record_host_machine(
        "demo-local",
        Some("SHA256:key-a"),
        Some(&"1".repeat(64)),
        t(1),
    )
    .unwrap();
    let (hold, generation) = quarantined(&f, true);
    let e = s
        .record_host_machine("demo-local", Some("SHA256:key-b"), None, t(31))
        .unwrap_err();
    assert!(
        e.to_string().contains("unresolved") && e.to_string().contains("Restore"),
        "{e}"
    );
    let e = s
        .record_host_machine("demo-local", None, Some(&"2".repeat(64)), t(31))
        .unwrap_err();
    assert!(e.to_string().contains("unresolved"), "{e}");
    s.record_host_machine("demo-local", Some("SHA256:key-a"), None, t(32))
        .unwrap();
    s.take_over(hold, generation, RecoveryKind::Accept, t(33))
        .unwrap();
    s.record_host_machine("demo-local", Some("SHA256:key-b"), None, t(34))
        .unwrap();
}

/// Review P321-C5: a resumable claim of a machine that 0047 found enrolled
/// as two hosts is not resumed, before any hold; and a claim meets the
/// holds of another host recorded with the same machine identity.
#[test]
fn conflicts_and_machine_holders_bar_a_resumed_claim() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    let c = raw(&f);
    c.execute(
        "INSERT INTO item_runs(run_id, batch_id, item_id, lock_key, resources_json, state,
             claimed_at)
         VALUES (?1, 'pb-1', 'i1', 'demo-local/account:update-desk', '[]', 'claimed',
                 '2026-10-22T10:00:11.000000Z')",
        [RUN],
    )
    .unwrap();
    c.execute_batch(
        "INSERT INTO host_machines(host_id, host_key, recorded_at, conflict)
         VALUES ('demo-local', 'SHA256:same', '2026-10-22T10:00:00.000000Z', 1),
                ('demo-remote', 'SHA256:same', '2026-10-22T10:00:00.000000Z', 1)",
    )
    .unwrap();
    match s.claim_run("pb-1", "i1", RUN2, &[], &clock(12)).unwrap() {
        RunClaim::Waiting {
            resource,
            quarantined: true,
        } => assert!(resource.contains("enrolled as two hosts"), "{resource}"),
        other => panic!("{other:?}"),
    }
    assert!(s.active_holds().unwrap().is_empty(), "no hold was taken");
    assert_eq!(
        s.run(RUN).unwrap().unwrap().lock_key,
        "demo-local/account:update-desk"
    );
    // The conflict settled by hand, the other host's quarantine on the same
    // machine still holds it.
    c.execute_batch(
        "UPDATE host_machines SET conflict = 0;
         INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-remote/machine', 'pb-1', 'i2', 'held', '2026-10-22T10:00:13.000000Z')",
    )
    .unwrap();
    assert_eq!(
        s.claim_run("pb-1", "i1", RUN2, &[], &clock(14)).unwrap(),
        RunClaim::Waiting {
            resource: "demo-remote/machine".into(),
            quarantined: false
        }
    );
}

/// Review P322-C2: a host edited after a check began (its login changed in
/// a newer catalog revision) is not sent to on the check's older snapshot:
/// the request is refused at admission, nothing recorded.
#[test]
fn a_host_edited_since_the_check_began_is_not_sent_to() {
    let f = click_fixture();
    let s = &f.store;
    let before = s.catalog_at(f.catalog_rev).unwrap();
    let ctx = before.trust_context("demo-remote").unwrap();
    let mut src = before.to_sources();
    let edited_hosts = src.hosts.replacen("user = \"deploy\"", "user = \"ops\"", 1);
    assert_ne!(edited_hosts, src.hosts, "the fixture's login is edited");
    src.hosts = edited_hosts;
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let edited = ud_core::catalog::Catalog::from_sources(&src, &reg).unwrap();
    s.save_catalog(&edited, ud_store::Actor::Owner, f.catalog_rev)
        .unwrap();
    let key = "demo-remote/machine";
    assert!(s.begin_maintenance(key, t(1)).unwrap());
    let req = "ee".repeat(16);
    let e = s
        .maintenance_request_started(
            &ud_store::NewRequest {
                request_id: &req,
                host_id: "demo-remote",
                record_id: "demo-agent",
                check_id: RUN,
                enrolment_rev: 1,
                verb: "apt-refresh",
                catalog_rev: f.catalog_rev,
                connection: &ctx,
                key_slot: "slot-1",
            },
            t(2),
        )
        .unwrap_err();
    assert!(e.to_string().contains("connection changed"), "{e}");
    assert!(s.end_maintenance(key).unwrap(), "nothing was recorded");
}

/// Review P322-C2: a host re-enrolled under another host key after a check
/// began (the owner confirmed a replaced key) is not sent to under the
/// check's older enrolment.
#[test]
fn a_host_rekeyed_since_the_check_began_is_not_sent_to() {
    let f = click_fixture();
    let s = &f.store;
    let ctx = s
        .catalog_at(f.catalog_rev)
        .unwrap()
        .trust_context("demo-remote")
        .unwrap();
    let mut rekeyed = click_remote_enrolment(5);
    rekeyed.host_key = Some("SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB".into());
    s.record_host_enrolment(&rekeyed).unwrap();
    let key = "demo-remote/machine";
    assert!(s.begin_maintenance(key, t(6)).unwrap());
    let req = "ef".repeat(16);
    let e = s
        .maintenance_request_started(
            &ud_store::NewRequest {
                request_id: &req,
                host_id: "demo-remote",
                record_id: "demo-agent",
                check_id: RUN,
                enrolment_rev: 1,
                verb: "apt-refresh",
                catalog_rev: f.catalog_rev,
                connection: &ctx,
                key_slot: "slot-1",
            },
            t(7),
        )
        .unwrap_err();
    assert!(e.to_string().contains("identity changed"), "{e}");
    assert!(s.end_maintenance(key).unwrap(), "nothing was recorded");
}

/// PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): a *Not working*
/// row's Restore reopens the item's last update, which kept its backup and
/// whose checks passed before it, under the host's lock; it is refused
/// while the row works, when the installed version is not that update's,
/// when the backup was not kept or its checks did not pass, and while the
/// host is held.
#[test]
fn a_not_working_row_restores_the_last_kept_update() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    let step = |kind: &str, detail: &str, at: i64| {
        s.record_run_step(RUN, kind, detail, t(at)).unwrap();
    };
    step(
        ud_store::STEP_BACKUP,
        r#"{"phase":"checks","passed":true,"failures":[]}"#,
        21,
    );
    step(
        STEP_COVERED,
        r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
        22,
    );
    let refused = |want: &str| {
        let why = s.row_restore("demo-daemon").unwrap().refused.unwrap();
        assert!(why.contains(want), "{why}");
    };
    // Running: not an ended update.
    refused("did not end updated");
    step(ud_store::STEP_BACKUP, r#"{"phase":"kept","ok":true}"#, 29);
    assert_eq!(
        s.conclude_run(RUN, "updated", "verified", "{}", false, false, t(30))
            .unwrap(),
        RunConclusion::Ended
    );
    let c = raw(&f);
    // Working: not offered.
    refused("not *Not working*");
    let fail = serde_json::json!({ "service": { "ok": false } });
    s.record_health("demo-daemon", "demo-local", false, &fail, t(40))
        .unwrap();
    let row = s.row_restore("demo-daemon").unwrap();
    assert_eq!(row.refused, None, "{row:?}");
    assert_eq!(row.target_version.as_deref(), Some("3.5.0"));
    let offer = row.offer.unwrap();
    assert_eq!(
        (
            offer.run_id.as_str(),
            offer.host_id.as_str(),
            offer.manifest_sha256.as_str()
        ),
        (RUN, "demo-local", "aa")
    );
    // Review P324-C2: an offer that is not the current one (another run,
    // another backup, another item) is refused, nothing taken.
    for stale in [
        ud_store::RowOffer {
            run_id: RUN2.into(),
            ..offer.clone()
        },
        ud_store::RowOffer {
            manifest_sha256: "bb".into(),
            ..offer.clone()
        },
        ud_store::RowOffer {
            item_key: "item1-sha256:00".into(),
            ..offer.clone()
        },
    ] {
        let e = s
            .restore_from_row("demo-daemon", &stale, t(41))
            .unwrap_err();
        assert!(e.to_string().contains("changed since the page"), "{e}");
    }
    assert!(s.active_holds().unwrap().is_empty());
    // The host held: refused.
    c.execute(
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since)
         VALUES ('demo-local/machine', 'pb-1', 'i2', 'held', '2026-10-22T10:00:42.000000Z')",
        [],
    )
    .unwrap();
    let e = s
        .restore_from_row("demo-daemon", &offer, t(42))
        .unwrap_err();
    assert!(e.to_string().contains("busy"), "{e}");
    c.execute(
        "UPDATE resource_holds SET state = 'released', released_at = '2026-10-22T10:00:42.500000Z'
         WHERE item_id = 'i2'",
        [],
    )
    .unwrap();
    // Taken: the run reopened for recovery 1 under a held lock.
    let epoch = s.lock_epoch(LOCK).unwrap();
    assert_eq!(
        s.restore_from_row("demo-daemon", &offer, t(43)).unwrap(),
        TakenOver::Restore {
            run_id: RUN.into(),
            recovery: 1
        }
    );
    assert!(s.lock_epoch(LOCK).unwrap() > epoch);
    let run = s.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, ud_store::RUN_RUNNING);
    assert_eq!(s.open_recovery(RUN).unwrap(), Some(1));
    let held = s.active_holds().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].resource.as_str(), held[0].state.as_str()),
        (LOCK, "held")
    );
    // Twice: not an ended update any more.
    let e = s
        .restore_from_row("demo-daemon", &offer, t(44))
        .unwrap_err();
    assert!(e.to_string().contains("did not end updated"), "{e}");
}

/// A backup taken while the item's checks failed is never offered.
#[test]
fn a_backup_taken_while_failing_is_not_restored_from_the_row() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    s.record_run_step(
        RUN,
        STEP_COVERED,
        r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
        t(20),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"checks","passed":false,"failures":["the unit demo-daemon.service is failed (failed), not active and running"]}"#,
        t(21),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"kept","ok":true}"#,
        t(29),
    )
    .unwrap();
    s.conclude_run(RUN, "updated", "verified", "{}", false, false, t(30))
        .unwrap();
    s.record_health(
        "demo-daemon",
        "demo-local",
        false,
        &serde_json::json!({}),
        t(40),
    )
    .unwrap();
    let why = s.row_restore("demo-daemon").unwrap().refused.unwrap();
    assert!(
        why.contains("did not pass when that backup was taken"),
        "{why}"
    );
    assert!(
        s.restore_from_row(
            "demo-daemon",
            &ud_store::RowOffer {
                run_id: RUN.into(),
                host_id: "demo-local".into(),
                item_key: String::new(),
                manifest_sha256: String::new(),
            },
            t(41)
        )
        .is_err()
    );
}

/// A backup whose checks could not be read, or were not sampled, is not
/// offered either, and the row says which.
#[test]
fn a_backup_whose_checks_were_not_read_is_not_restored_from_the_row() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    s.record_run_step(
        RUN,
        STEP_COVERED,
        r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
        t(20),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"checks","passed":false,"failures":[],"unavailable":["the unit's status could not be read: refused (unit_query_failed)"]}"#,
        t(21),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"kept","ok":true}"#,
        t(29),
    )
    .unwrap();
    s.conclude_run(RUN, "updated", "verified", "{}", false, false, t(30))
        .unwrap();
    s.record_health(
        "demo-daemon",
        "demo-local",
        false,
        &serde_json::json!({}),
        t(40),
    )
    .unwrap();
    let why = s.row_restore("demo-daemon").unwrap().refused.unwrap();
    assert!(
        why.contains("could not be read when that backup was taken"),
        "{why}"
    );
    assert!(
        s.restore_from_row(
            "demo-daemon",
            &ud_store::RowOffer {
                run_id: RUN.into(),
                host_id: "demo-local".into(),
                item_key: String::new(),
                manifest_sha256: String::new(),
            },
            t(41)
        )
        .is_err()
    );
}

/// A backup the wrapper did not mark kept is never offered.
#[test]
fn an_unkept_backup_is_not_restored_from_the_row() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    s.record_run_step(
        RUN,
        STEP_COVERED,
        r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
        t(20),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"checks","passed":true,"failures":[]}"#,
        t(21),
    )
    .unwrap();
    s.record_run_step(
        RUN,
        ud_store::STEP_BACKUP,
        r#"{"phase":"kept","ok":false,"error":"refused (unusable)"}"#,
        t(29),
    )
    .unwrap();
    s.conclude_run(RUN, "updated", "verified", "{}", false, false, t(30))
        .unwrap();
    s.record_health(
        "demo-daemon",
        "demo-local",
        false,
        &serde_json::json!({}),
        t(40),
    )
    .unwrap();
    let why = s.row_restore("demo-daemon").unwrap().refused.unwrap();
    assert!(why.contains("not kept"), "{why}");
}

/// Review P324-C7: a health read's result is published only in the
/// transaction that finds its epoch unchanged; one overlapped by an
/// operation that took the lock meanwhile records nothing, so it never
/// overwrites what that operation published.
#[test]
fn a_health_result_is_published_with_its_epoch_check() {
    let f = click_fixture();
    let s = &f.store;
    let fail = serde_json::json!({ "service": { "ok": false } });
    assert_eq!(s.admit_read("r1", LOCK, t(1)).unwrap(), Some(0));
    assert!(s.begin_maintenance(LOCK, t(2)).unwrap());
    assert_eq!(
        s.end_read_with_health("r1", "demo-daemon", "demo-local", false, &fail, t(3), None)
            .unwrap(),
        ReadEnd::Overlapped
    );
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), None);
    s.end_maintenance(LOCK).unwrap();
    let r2 = s.admit_read("r2", LOCK, t(4)).unwrap();
    assert!(r2.is_some());
    assert_eq!(
        s.end_read_with_health("r2", "demo-daemon", "demo-local", false, &fail, t(5), None)
            .unwrap(),
        ReadEnd::Published
    );
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), Some(t(5)));
}

/// Review P411-4: a health result read in a full check is recorded with
/// that check, for good; one read in no check names none. Migration 64
/// keeps every earlier result as it was, naming no check.
#[test]
fn a_health_result_names_the_check_it_was_read_in() {
    let f = click_fixture();
    let s = &f.store;
    let ok = serde_json::json!({ "service": { "ok": true } });
    s.record_health("demo-daemon", "demo-local", false, &ok, t(1))
        .unwrap();
    let db = f.dir.path().join("desk.db");
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute_batch("DROP TABLE health_result_checks; PRAGMA user_version = 63;")
        .unwrap();
    drop(raw);
    drop(f.store);
    let s = ud_store::Store::open(f.dir.path()).unwrap();
    let h = s
        .begin_check(
            ud_store::CheckScope::All,
            ud_core::evidence::CheckOrigin::Owner,
            t(2),
        )
        .unwrap();
    assert!(s.admit_read("r1", LOCK, t(3)).unwrap().is_some());
    assert_eq!(
        s.end_read_with_health(
            "r1",
            "demo-daemon",
            "demo-local",
            true,
            &ok,
            t(4),
            Some(h.check_id)
        )
        .unwrap(),
        ReadEnd::Published
    );
    assert!(s.admit_read("r2", LOCK, t(5)).unwrap().is_some());
    assert_eq!(
        s.end_read_with_health("r2", "demo-daemon", "demo-local", true, &ok, t(6), None)
            .unwrap(),
        ReadEnd::Published
    );
    let raw = rusqlite::Connection::open(&db).unwrap();
    let named: Vec<(String, Option<i64>)> = raw
        .prepare(
            "SELECT h.at, c.check_id FROM health_results h
             LEFT JOIN health_result_checks c USING (seq) ORDER BY h.seq",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let at = |n| t(n).to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    assert_eq!(
        named,
        vec![(at(1), None), (at(4), Some(h.check_id)), (at(6), None)]
    );
    assert!(
        raw.execute("UPDATE health_result_checks SET check_id = check_id", [])
            .is_err(),
        "immutable"
    );
}

/// Review P324-C2: the row's Restore follows the item the record's current
/// card names. A card edited to another package is another item: no run of
/// it, nothing offered. And a restore's health is published only while its
/// run holds the lock, for the card it updated.
#[test]
fn a_row_restore_follows_the_current_cards_item() {
    let f = click_fixture();
    let s = &f.store;
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    for (kind, detail, at) in [
        (
            ud_store::STEP_BACKUP,
            r#"{"phase":"checks","passed":true,"failures":[],"unavailable":[]}"#,
            21,
        ),
        (
            STEP_COVERED,
            r#"{"manifest_sha256":"aa","packages":{},"paths":[]}"#,
            22,
        ),
        (ud_store::STEP_BACKUP, r#"{"phase":"kept","ok":true}"#, 29),
    ] {
        s.record_run_step(RUN, kind, detail, t(at)).unwrap();
    }
    s.conclude_run(RUN, "updated", "verified", "{}", false, false, t(30))
        .unwrap();
    s.record_health(
        "demo-daemon",
        "demo-local",
        false,
        &serde_json::json!({}),
        t(40),
    )
    .unwrap();
    let offer = s.row_restore("demo-daemon").unwrap().offer.unwrap();
    // The restore's health: not while the run does not hold the lock.
    assert!(
        !s.publish_restore_health(RUN, "demo-daemon", &serde_json::json!({}), t(41))
            .unwrap()
    );
    s.restore_from_row("demo-daemon", &offer, t(42)).unwrap();
    // Holding it, for the card it updated: published.
    assert!(
        s.publish_restore_health(RUN, "demo-daemon", &serde_json::json!({}), t(43))
            .unwrap()
    );
    assert_eq!(s.not_working_since("demo-daemon").unwrap(), None);
    // The card edited to another package: another item.
    let (rev, cat) = s.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    for r in &mut src.records {
        if r.contains("id = \"demo-daemon\"") {
            *r = r.replace("\"demo-daemon\"]", "\"demo-other\"]");
        }
    }
    let reg = ud_core::templates::ProbeRegistry::builtin();
    let edited = ud_core::catalog::Catalog::from_sources(&src, &reg).unwrap();
    assert_ne!(
        edited.record("demo-daemon").unwrap().to_toml(),
        cat.record("demo-daemon").unwrap().to_toml()
    );
    s.save_catalog(&edited, ud_store::Actor::Owner, rev)
        .unwrap();
    // The edited card's health is not the old card's verification.
    assert!(
        !s.publish_restore_health(RUN, "demo-daemon", &serde_json::json!({}), t(44))
            .unwrap()
    );
}

/// Review P325-C5: a scheduled re-check run as a read is saved, or
/// abandoned, in the transaction that ends the read: one whose lock was
/// taken between the end of its reads and its saving records nothing, and
/// the row keeps its answer.
#[test]
fn a_recheck_result_is_saved_with_its_epoch_check() {
    use ud_core::checker::{Author, CheckInput, CheckResult, Verdict};
    let f = click_fixture();
    let s = &f.store;
    let (_, cat) = s.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-daemon").unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(cat.host(&r.host).unwrap());
    let claim = |at: i64| {
        s.claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id: &r.id,
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: &settings,
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: Author::Owner,
            },
            t(at),
        )
        .unwrap()
        .unwrap()
    };
    let input = serde_json::to_string(&CheckInput::new(
        &text,
        &r.host,
        None,
        Author::Owner,
        vec![],
    ))
    .unwrap();
    let result = CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict: Verdict::Failed {
            step: 3,
            class: "upstream_unreadable".into(),
            reason: "synthetic".into(),
        },
        steps: Vec::new(),
    };
    // The lock taken after the reads ended, before the result is saved.
    assert!(s.admit_read("r1", LOCK, t(100)).unwrap().is_some());
    let id = claim(101);
    assert!(s.begin_maintenance(LOCK, t(102)).unwrap());
    assert_eq!(
        s.finish_card_check_read(
            "r1",
            id,
            &input,
            &result,
            ud_store::OnPass::Nothing,
            &text,
            t(103)
        )
        .unwrap()
        .0,
        ReadEnd::Overlapped
    );
    let run = s.card_check(id).unwrap().unwrap();
    assert!(run.abandoned, "{run:?}");
    assert_eq!(run.state, "running");
    s.end_maintenance(LOCK).unwrap();
    // Unchanged: saved.
    assert!(s.admit_read("r2", LOCK, t(110)).unwrap().is_some());
    let id = claim(111);
    assert_eq!(
        s.finish_card_check_read(
            "r2",
            id,
            &input,
            &result,
            ud_store::OnPass::Nothing,
            &text,
            t(112)
        )
        .unwrap()
        .0,
        ReadEnd::Published
    );
    assert_eq!(s.card_check(id).unwrap().unwrap().state, "failed");
}

#[test]
fn migration_0050_keeps_runs_referring_to_click_items() {
    let f = click_fixture();
    f.click("pb-1", t(10));
    running(&f, "pb-1", RUN);
    let dir = f.dir;
    drop(f.store);
    {
        let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        c.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE click_item_system;
             DROP TABLE system_vectors;
             CREATE TABLE click_items_old (
                 batch_id TEXT NOT NULL REFERENCES click_batches(batch_id),
                 item_id TEXT NOT NULL, ordinal INTEGER NOT NULL, item_key TEXT NOT NULL,
                 host_id TEXT NOT NULL, enrolment_rev INTEGER NOT NULL, transport TEXT NOT NULL,
                 address TEXT, port INTEGER, host_key TEXT, account TEXT NOT NULL,
                 login_key_id TEXT NOT NULL, record_id TEXT NOT NULL,
                 catalog_rev INTEGER NOT NULL REFERENCES catalog_revs(rev),
                 card_sha256 TEXT NOT NULL,
                 installed_obs INTEGER NOT NULL REFERENCES observations(seq),
                 installed_version TEXT NOT NULL,
                 upstream_obs INTEGER NOT NULL REFERENCES observations(seq),
                 upstream_version TEXT NOT NULL, target_version TEXT NOT NULL,
                 wrapper_version TEXT, wrapper_sha256 TEXT,
                 PRIMARY KEY (batch_id, item_id)
             ) STRICT, WITHOUT ROWID;
             INSERT INTO click_items_old SELECT batch_id, item_id, ordinal, item_key, host_id,
                 enrolment_rev, transport, address, port, host_key, account, login_key_id,
                 record_id, catalog_rev, card_sha256, installed_obs, installed_version,
                 upstream_obs, upstream_version, target_version, wrapper_version,
                 wrapper_sha256 FROM click_items;
             DROP TABLE click_items;
             ALTER TABLE click_items_old RENAME TO click_items;
             PRAGMA user_version = 48;",
        )
        .unwrap();
    }
    let store = ud_store::Store::open(dir.path()).unwrap();
    let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    let one = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(one("PRAGMA user_version"), 67);
    assert_eq!(one("SELECT count(*) FROM item_runs"), 1);
    assert_eq!(
        one("SELECT count(*) FROM click_items WHERE kind = 'record'"),
        2
    );
    assert_eq!(one("SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(one("PRAGMA foreign_keys"), 1, "foreign keys on again");
    assert!(
        c.execute("UPDATE click_items SET record_id = 'x'", [])
            .is_err()
    );
    assert!(store.run(RUN).unwrap().is_some());
}

/// PLAN Task 33 Batch 6: a destination change forgets the read helpers
/// staged in the host's accounts' own caches, which were staged after
/// checks on the old destination's machine; the control login's stays.
#[test]
fn a_destination_change_forgets_the_accounts_read_helpers() {
    let dir = common::private_tempdir();
    let s = ud_store::Store::open(dir.path()).unwrap();
    let row = |sha: char| ud_store::ReadHelper {
        host: "demo-remote".into(),
        platform: "linux-x86_64".into(),
        sha256: sha.to_string().repeat(64),
        path: "/home/demo/.cache/update-desk/helper/x/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: chrono::Utc::now(),
    };
    current_machine(&s, &"1".repeat(64));
    s.set_read_helper(&row('a')).unwrap();
    stage_account(&s, &remote_spec(), "alice", &row('b'));
    assert!(
        s.account_read_helper("demo-remote", "alice")
            .unwrap()
            .is_some()
    );
    s.clear_host_state("demo-remote", t(3)).unwrap();
    assert_eq!(s.account_read_helper("demo-remote", "alice").unwrap(), None);
    assert!(s.read_helper("demo-remote").unwrap().is_some());
}

/// `demo-remote`'s enrolment, its trusted key and its current machine id
/// `id`.
fn current_machine(s: &ud_store::Store, id: &str) {
    if s.host_enrolment("demo-remote").unwrap().is_none() {
        s.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
        s.record_host_enrolment(&click_remote_enrolment(0)).unwrap();
    }
    s.set_host_key(
        "demo-remote",
        &ud_store::HostKey {
            fingerprint: "SHA256:key-a".into(),
            key_type: "ssh-ed25519".into(),
            enrolled_at: t(1),
        },
    )
    .unwrap();
    s.record_probed_machine("demo-remote", Some("SHA256:key-a"), Some(id), t(1))
        .unwrap();
}

/// An account's read helper is bound to the account's enrolment (its login
/// key) and the machine it was staged under. Another machine id, or none,
/// another login key, or an enrolment without the account, stops its use;
/// new roots do not.
#[test]
fn an_accounts_read_helper_is_used_only_on_the_machine_it_was_staged_on() {
    let dir = common::private_tempdir();
    let s = ud_store::Store::open(dir.path()).unwrap();
    let row = |sha: char| ud_store::ReadHelper {
        host: "demo-remote".into(),
        platform: "linux-x86_64".into(),
        sha256: sha.to_string().repeat(64),
        path: "/home/demo/.cache/update-desk/helper/x/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: chrono::Utc::now(),
    };
    let staged = || s.account_read_helper("demo-remote", "alice").unwrap();
    stage_account(&s, &remote_spec(), "alice", &row('a'));
    assert_eq!(staged(), None, "staged with no current machine");
    current_machine(&s, &"1".repeat(64));
    assert_eq!(staged(), None);
    stage_account(&s, &remote_spec(), "alice", &row('b'));
    assert!(staged().is_some());
    s.record_probed_machine(
        "demo-remote",
        Some("SHA256:key-a"),
        Some(&"2".repeat(64)),
        t(2),
    )
    .unwrap();
    assert_eq!(staged(), None, "another machine id");
    stage_account(&s, &remote_spec(), "alice", &row('c'));
    assert!(staged().is_some());
    let mut e = click_remote_enrolment(20);
    e.exploration_roots.push("/srv/new".into());
    s.record_host_enrolment(&e).unwrap();
    assert!(staged().is_some(), "new roots keep the account's enrolment");
    let mut rekeyed = e.clone();
    rekeyed.capability.observed_at += chrono::Duration::seconds(1);
    for a in rekeyed.accounts.iter_mut().filter(|a| a.name == "alice") {
        a.login_key_id = "c".repeat(64);
    }
    s.record_host_enrolment(&rekeyed).unwrap();
    assert_eq!(staged(), None, "another login key for the account");
    stage_account(&s, &remote_spec(), "alice", &row('d'));
    assert!(staged().is_some());
    let mut gone = rekeyed.clone();
    gone.capability.observed_at += chrono::Duration::seconds(1);
    gone.accounts.retain(|a| a.name != "alice");
    s.record_host_enrolment(&gone).unwrap();
    assert_eq!(staged(), None, "the account no longer enrolled");
    s.record_host_enrolment(&{
        let mut back = rekeyed.clone();
        back.capability.observed_at += chrono::Duration::seconds(2);
        back
    })
    .unwrap();
    assert!(staged().is_some());
    s.machine_not_current("demo-remote").unwrap();
    assert_eq!(staged(), None, "an id that could not be read");
    assert!(s.account_read_helpers("demo-remote").unwrap().is_empty());
}

/// A Stage publishes only under the binding it
/// checked. Once the host's machine id or the account's enrolled login key
/// changes after the check, nothing is written, the control login's helper
/// included; checked again, the rows are bound to what was checked.
#[test]
fn a_stage_publishes_only_under_the_binding_it_checked() {
    let dir = common::private_tempdir();
    let s = ud_store::Store::open(dir.path()).unwrap();
    let host = ud_core::hosts::HostSpec::ssh(
        "demo-remote",
        "Demo remote",
        "update-desk",
        "demo-remote.example",
        None,
        None,
    )
    .unwrap();
    let row = |sha: char| ud_store::ReadHelper {
        host: "demo-remote".into(),
        platform: "linux-x86_64".into(),
        sha256: sha.to_string().repeat(64),
        path: "/home/demo/.cache/update-desk/helper/x/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: chrono::Utc::now(),
    };
    let accounts = [("alice".to_owned(), Some(row('b')))];
    let control = row('a');
    let publish = |checked: &ud_store::AccountBinding| {
        s.publish_staging(
            &host,
            &ud_store::StagePublication {
                control: &control,
                accounts: &accounts,
                checked,
            },
        )
        .unwrap()
    };
    current_machine(&s, &"1".repeat(64));
    let checked = s.account_binding(&host).unwrap();
    assert_eq!(checked.machine, Some("1".repeat(64)));
    s.record_probed_machine(
        "demo-remote",
        Some("SHA256:key-a"),
        Some(&"2".repeat(64)),
        t(2),
    )
    .unwrap();
    assert!(!publish(&checked), "another machine id");
    assert_eq!(s.read_helper("demo-remote").unwrap(), None);
    assert!(s.account_binding(&host).unwrap().helpers.is_empty());
    let checked = s.account_binding(&host).unwrap();
    let mut rekeyed = click_remote_enrolment(20);
    for a in rekeyed.accounts.iter_mut().filter(|a| a.name == "alice") {
        a.login_key_id = "c".repeat(64);
    }
    s.record_host_enrolment(&rekeyed).unwrap();
    assert!(!publish(&checked), "another login key for the account");
    assert_eq!(s.read_helper("demo-remote").unwrap(), None);
    let checked = s.account_binding(&host).unwrap();
    assert!(publish(&checked));
    let now = s.account_binding(&host).unwrap();
    assert_eq!(now.machine, Some("2".repeat(64)));
    assert_eq!(
        now.helpers
            .iter()
            .map(|h| (h.account.as_str(), h.login_key_id.clone()))
            .collect::<Vec<_>>(),
        [("alice", "c".repeat(64))]
    );
    assert_eq!(
        s.read_helper("demo-remote").unwrap().map(|r| r.sha256),
        Some("a".repeat(64))
    );
}

/// Stages `h` as `account`'s helper on `card`'s host through the Stage
/// publication, under the host's binding as it is now.
fn stage_account(
    store: &ud_store::Store,
    card: &ud_core::hosts::HostSpec,
    account: &str,
    h: &ud_store::ReadHelper,
) {
    let checked = store.account_binding(card).unwrap();
    let control = store
        .read_helper(&card.id)
        .unwrap()
        .unwrap_or_else(|| h.clone());
    assert!(
        store
            .publish_staging(
                card,
                &ud_store::StagePublication {
                    control: &control,
                    accounts: &[(account.to_owned(), Some(h.clone()))],
                    checked: &checked,
                },
            )
            .unwrap()
    );
}

/// `demo-remote`'s host card, as the fixture enrols it, with `alice`.
fn remote_spec() -> ud_core::hosts::HostSpec {
    ud_core::hosts::HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        None,
    )
    .unwrap()
    .with_accounts(&[("alice", None)])
    .unwrap()
}
