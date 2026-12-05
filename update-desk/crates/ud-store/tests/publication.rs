mod common;

use chrono::Duration;
use common::*;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState};
use ud_store::{Actor, CheckScope, StoreError};

#[test]
fn observations_reject_update_and_delete() {
    let (dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    let upd = conn.execute("UPDATE observations SET parsed_version = '9.9.9'", []);
    assert!(upd.is_err(), "UPDATE succeeded");
    let del = conn.execute("DELETE FROM observations", []);
    assert!(del.is_err(), "DELETE succeeded");
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM observations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn newer_fast_failure_supersedes_older_slow_success() {
    let (_dir, store) = open_with_catalog();
    let a = store
        .begin_check(CheckScope::All, CheckOrigin::Scheduled, t(0))
        .unwrap();
    let b = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(1))
        .unwrap();
    assert!(b.started_seq > a.started_seq);
    let mut fail = NewObservation::new("example-cli", Axis::Installed, ObsState::Offline, t(2));
    fail.error_class = Some("timeout".into());
    store
        .append_observation(&b, fail, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    store
        .append_observation(
            &a,
            installed("example-cli", ObsState::Verified, "3.4.0", t(30)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let p = store
        .published("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(p.started_seq, b.started_seq);
    assert_eq!(p.obs.state, ObsState::Offline);
    assert_eq!(p.obs.error_class.as_deref(), Some("timeout"));
}

#[test]
fn reverse_completion_order_keeps_newest_started() {
    let (_dir, store) = open_with_catalog();
    let a = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    let b = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(1))
        .unwrap();
    store
        .append_observation(
            &b,
            installed("example-cli", ObsState::Verified, "3.5.0", t(2)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    store
        .append_observation(
            &a,
            installed("example-cli", ObsState::Verified, "3.4.0", t(3)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let p = store
        .published("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(p.obs.parsed_version.as_deref(), Some("3.5.0"));
    // Both are kept.
    assert_eq!(
        store.history("example-cli", Axis::Installed).unwrap().len(),
        2
    );
}

#[test]
fn probe_change_makes_old_observations_ineligible() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    store
        .append_observation(
            &h,
            installed("demo-node", ObsState::Verified, "22.19.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let before = store
        .probe_rev("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();

    let mut cat = examples();
    edit_record(&mut cat, "example-cli", |r| {
        r.replacen(
            "package = \"@example/cli\"\n",
            "package = \"@example/cli-ng\"\n",
            1,
        )
    });
    let rev = store.current_catalog().unwrap().unwrap().0;
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();

    let after = store
        .probe_rev("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    assert!(after > before);
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.history("example-cli", Axis::Installed).unwrap().len(),
        1
    );
    // An unrelated record keeps its publication.
    assert!(
        store
            .published("demo-node", Axis::Installed)
            .unwrap()
            .is_some()
    );
}

#[test]
fn pin_change_keeps_upstream_publication() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            NewObservation::new("example-cli", Axis::Upstream, ObsState::Fetched, t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let mut cat = examples();
    edit_record(&mut cat, "example-cli", |r| r.replace(">=3, <4", ">=3, <5"));
    let rev = store.current_catalog().unwrap().unwrap().0;
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    assert!(
        store
            .published("example-cli", Axis::Upstream)
            .unwrap()
            .is_some()
    );
}

#[test]
fn catalog_edit_during_check_binds_old_probe_rev() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    let mut cat = examples();
    edit_record(&mut cat, "example-cli", |r| {
        r.replacen(
            "package = \"@example/cli\"\n",
            "package = \"@example/cli-ng\"\n",
            1,
        )
    });
    let rev = store.current_catalog().unwrap().unwrap().0;
    store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    // The check started under the old catalog finishes afterwards.
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(5)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
}

#[test]
fn scope_removal_keeps_history_unpublished() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let scope = store.scope().unwrap();
    let mut set = scope.set.clone();
    set.set("example-cli", false);
    store.save_scope(&set, Actor::Owner, scope.rev).unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.history("example-cli", Axis::Installed).unwrap().len(),
        1
    );
    // Back in scope: the same evidence is published again.
    let scope = store.scope().unwrap();
    let mut set = scope.set.clone();
    set.set("example-cli", true);
    store.save_scope(&set, Actor::Owner, scope.rev).unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_some()
    );
}

#[test]
fn verification_observation_ordered_by_its_start() {
    let (_dir, store) = open_with_catalog();
    let check = store
        .begin_check(CheckScope::All, CheckOrigin::Scheduled, t(0))
        .unwrap();
    let verify = store
        .begin_check(
            CheckScope::Records(vec!["example-cli".into()]),
            CheckOrigin::Verification,
            t(1),
        )
        .unwrap();
    store
        .append_observation(
            &verify,
            installed("example-cli", ObsState::Verified, "3.5.0", t(2)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    // The earlier-started check finishes later with the old version.
    store
        .append_observation(
            &check,
            installed("example-cli", ObsState::Verified, "3.4.0", t(9)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let p = store
        .published("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(p.origin, CheckOrigin::Verification);
    assert_eq!(p.obs.parsed_version.as_deref(), Some("3.5.0"));
    // A check started after the verification supersedes it.
    let later = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(10))
        .unwrap();
    store
        .append_observation(
            &later,
            installed("example-cli", ObsState::Verified, "3.5.1", t(11)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let p = store
        .published("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(p.obs.parsed_version.as_deref(), Some("3.5.1"));
}

#[test]
fn concurrent_begin_check_sequences_unique() {
    let (_dir, store) = open_with_catalog();
    let other = store.connection().unwrap();
    let run = |s: ud_store::Store| {
        std::thread::spawn(move || {
            (0..100)
                .map(|i| {
                    s.begin_check(CheckScope::All, CheckOrigin::Owner, t(i))
                        .unwrap()
                        .started_seq
                })
                .collect::<Vec<_>>()
        })
    };
    let a = run(store.connection().unwrap());
    let b = run(other);
    let mut all: Vec<i64> = a.join().unwrap();
    all.extend(b.join().unwrap());
    let n = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), n, "duplicate started_seq");
    assert_eq!(n, 200);
}

#[test]
fn observation_state_must_match_axis_and_record() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    let bad = NewObservation::new("example-cli", Axis::Installed, ObsState::Fetched, t(1));
    assert!(matches!(
        store.append_observation(&h, bad, ud_core::evidence::ReadingSource::Desk),
        Err(StoreError::Invalid(_))
    ));
    let bad = NewObservation::new("demo-unknown", Axis::Installed, ObsState::Verified, t(1));
    assert!(
        store
            .append_observation(&h, bad, ud_core::evidence::ReadingSource::Desk)
            .is_err()
    );
    // No upstream probe on demo-remote-os.
    let bad = NewObservation::new("demo-remote-os", Axis::Upstream, ObsState::Fetched, t(1));
    assert!(
        store
            .append_observation(&h, bad, ud_core::evidence::ReadingSource::Desk)
            .is_err()
    );
}

#[test]
fn upstream_releases_round_trip() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    let mut o = NewObservation::new("example-cli", Axis::Upstream, ObsState::Fetched, t(1));
    let mut r = ud_core::version::Release::new("3.5.0");
    r.tags.push("latest".into());
    o.releases = vec![r, ud_core::version::Release::new("4.0.0")];
    o.adapter = "npm_registry".into();
    o.target = "@example/cli".into();
    store
        .append_observation(&h, o.clone(), ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    let p = store
        .published("example-cli", Axis::Upstream)
        .unwrap()
        .unwrap();
    assert_eq!(p.obs, o);
    assert_eq!(p.started_at, t(0));
    assert!(p.obs.finished_at - p.started_at == Duration::seconds(1));
}

#[test]
fn begin_check_needs_saved_scope_and_catalog() {
    let dir = private_tempdir();
    let store = ud_store::Store::open(dir.path()).unwrap();
    assert!(matches!(
        store.begin_check(CheckScope::All, CheckOrigin::Owner, t(0)),
        Err(StoreError::NoCatalog)
    ));
    store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    assert!(matches!(
        store.begin_check(CheckScope::All, CheckOrigin::Owner, t(0)),
        Err(StoreError::ScopeNotSaved)
    ));
}

// --- Astra M1-A finding 4: probe fingerprints follow this build's registry ---

fn tamper_probe_hash(dir: &std::path::Path, record: &str) {
    let conn = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
    let n = conn
        .execute(
            "UPDATE record_probes SET probe_hash = 'from-an-older-build'
             WHERE record_id = ?1 AND axis = 'installed'",
            [record],
        )
        .unwrap();
    assert!(n > 0);
}

#[test]
fn registry_change_reconciled_before_check() {
    let (dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    store
        .append_observation(
            &h,
            installed("demo-node", ObsState::Verified, "22.19.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let rev_before = store.current_catalog().unwrap().unwrap().0;
    let probe_before = store
        .probe_rev("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    // Simulate fingerprints stored by an older binary whose registry differed.
    tamper_probe_hash(dir.path(), "example-cli");
    let h2 = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(10))
        .unwrap();
    assert_eq!(
        h2.catalog_rev,
        rev_before + 1,
        "reconciliation adds a revision"
    );
    assert!(
        store
            .probe_rev("example-cli", Axis::Installed)
            .unwrap()
            .unwrap()
            > probe_before
    );
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .published("demo-node", Axis::Installed)
            .unwrap()
            .is_some()
    );
    // Nothing to reconcile the second time.
    let h3 = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(20))
        .unwrap();
    assert_eq!(h3.catalog_rev, h2.catalog_rev);
}

#[test]
fn registry_change_reconciled_on_open() {
    let (dir, store) = open_with_catalog();
    let rev = store.current_catalog().unwrap().unwrap().0;
    drop(store);
    tamper_probe_hash(dir.path(), "example-cli");
    let store = ud_store::Store::open(dir.path()).unwrap();
    assert_eq!(store.current_catalog().unwrap().unwrap().0, rev + 1);
}

// --- Minor 2: the scope a check started under ---

#[test]
fn scope_at_returns_the_recorded_revision() {
    let (_dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    let s = store.scope().unwrap();
    let mut set = s.set.clone();
    set.set("example-cli", false);
    store.save_scope(&set, Actor::Owner, s.rev).unwrap();
    assert!(store.scope_at(h.scope_rev).unwrap().in_scope("example-cli"));
    assert!(!store.scope().unwrap().in_scope("example-cli"));
}

/// Review P250-C1: an observation of the version-1 engine, which no
/// checker run made, needs no kept provenance and is shown, as before.
#[test]
fn p250_c1_version_1_observations_are_shown() {
    let (dir, store) = open_with_catalog();
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(0))
        .unwrap();
    store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.4.0", t(1)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    let seq: i64 = conn
        .query_row("SELECT seq FROM observations", [], |r| r.get(0))
        .unwrap();
    assert!(store.installed_shown(seq).unwrap());
}
