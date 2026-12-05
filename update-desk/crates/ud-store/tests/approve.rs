//! sqlite: approval, idempotency, supersession and immutable snapshots
//! (DESIGN 4.4; PLAN Task 10).

mod common;

use chrono::{DateTime, Duration, Utc};
use common::private_tempdir;
use ud_core::plan::{
    Destination, GuaranteeName, ObsRef, PlanItem, PlanStep, ProbeSpec, ProbeSpecs, RenderedPlan,
    StepEnv,
};
use ud_core::snapshot::{Executor, Gates, Snapshot, build_snapshot};
use ud_core::templates::{Parser, Stream};
use ud_store::{ApproveError, Store, StoreError, new_batch_id, new_plan_id};

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn env() -> StepEnv {
    StepEnv {
        path: "/usr/bin:/bin".into(),
        lang: "C.UTF-8".into(),
        home: None,
    }
}

fn item(id: &str) -> PlanItem {
    let probe = ProbeSpec::Argv {
        template: "registry_version@1".into(),
        argv: vec!["node".into(), "--version".into()],
        parser: Parser::FirstLine,
        stream: Stream::Stdout,
        env: env(),
    };
    let obs = |seq| {
        Some(ObsRef {
            seq,
            observed_at: t0(),
            observed_path: None,
        })
    };
    PlanItem {
        record_id: id.into(),
        name: id.into(),
        not_ready: None,
        destination: Destination {
            host_id: "demo-local".into(),
            transport: "local".into(),
            ssh_destination: None,
            ssh_user: None,
            ssh_host: None,
            ssh_port: None,
            host_key_fingerprint: None,
            identity_path: None,
            identity_fingerprint: None,
            effective_user: Some("demo".into()),
            effective_uid: Some(1000),
        },
        installed_version: Some("1.0.0".into()),
        installed_obs: obs(1),
        upstream_obs: obs(2),
        target_version: Some("1.1.0".into()),
        scheme: Some("semver".into()),
        channel: Some("latest".into()),
        guarantee: Some(GuaranteeName::EnforcedTopLevel),
        steps: vec![PlanStep {
            template: "npm_global_install@1".into(),
            resource: Some("demo-local/npm_global".into()),
            argv: vec![
                "/usr/bin/npm".into(),
                "install".into(),
                "--global".into(),
                "/a.tgz".into(),
            ],
            env: env(),
        }],
        artifact: None,
        restart: Vec::new(),
        coordination_group: None,
        coordination_members: Vec::new(),
        parent: None,
        probes: ProbeSpecs {
            installed: Some(probe.clone()),
            verify: Some(probe),
        },
        probe_rev: Some(1),
        unpinned: None,
        engine: None,
        inherited: Vec::new(),
    }
}

fn saved_plan(store: &Store, ids: &[&str]) -> RenderedPlan {
    let plan = RenderedPlan {
        plan_id: new_plan_id().unwrap(),
        catalog_rev: 1,
        scope_rev: 1,
        rendered_at: t0(),
        app_build: "0.1.0".into(),
        items: ids.iter().map(|i| item(i)).collect(),
    };
    store.save_plan(&plan).unwrap();
    plan
}

fn snapshot(plan: &RenderedPlan, ids: &[&str]) -> Snapshot {
    let at = t0() + Duration::hours(1);
    let sel: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    build_snapshot(
        plan,
        &sel,
        &Gates::default(),
        &new_batch_id(at).unwrap(),
        at,
        Duration::hours(24),
        Executor::Desk,
    )
    .unwrap()
}

fn open() -> (tempfile::TempDir, Store) {
    let dir = private_tempdir();
    let store = Store::open(&dir.path().join("state")).unwrap();
    (dir, store)
}

#[test]
fn approve_stores_snapshot_and_hash() {
    let (_d, store) = open();
    let plan = saved_plan(&store, &["demo"]);
    let snap = snapshot(&plan, &["demo"]);
    let id = store.approve(&plan.plan_id, &snap).unwrap();
    assert_eq!(id, snap.batch_id);
    assert!(id.starts_with("b-20261026-") && id.len() == "b-20261026-".len() + 8);
    let (loaded, sha) = store.load_snapshot(&id).unwrap().unwrap();
    assert_eq!(loaded, snap);
    assert_eq!(sha, ud_core::snapshot::snapshot_sha256(&snap).unwrap());
    assert_eq!(store.batch_state(&id).unwrap().as_deref(), Some("approved"));
}

#[test]
fn double_approve_same_plan_returns_same_batch() {
    let (_d, store) = open();
    let plan = saved_plan(&store, &["demo"]);
    let snap = snapshot(&plan, &["demo"]);
    let ids: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let conn = store.connection().unwrap();
                let (pid, snap) = (plan.plan_id.clone(), snap.clone());
                s.spawn(move || conn.approve(&pid, &snap).unwrap())
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(ids[0], ids[1]);
    // A different snapshot for the same plan is a conflict, not a second batch.
    let other = snapshot(&plan, &["demo"]);
    assert!(matches!(
        store.approve(&plan.plan_id, &other),
        Err(ApproveError::Conflict)
    ));
}

#[test]
fn approve_refuses_superseded_plan_id() {
    let (_d, store) = open();
    let old = saved_plan(&store, &["demo"]);
    let snap = snapshot(&old, &["demo"]);
    let _new = saved_plan(&store, &["demo"]);
    assert!(matches!(
        store.approve(&old.plan_id, &snap),
        Err(ApproveError::Superseded(_))
    ));
    assert!(matches!(
        store.approve(
            "plan-unknown",
            &Snapshot {
                plan_id: "plan-unknown".into(),
                ..snap.clone()
            }
        ),
        Err(ApproveError::UnknownPlan(_))
    ));
    assert!(matches!(
        store.approve("plan-other", &snap),
        Err(ApproveError::PlanMismatch { .. })
    ));
}

#[test]
fn same_item_in_two_batches_refused() {
    let (_d, store) = open();
    let first = saved_plan(&store, &["demo"]);
    store
        .approve(&first.plan_id, &snapshot(&first, &["demo"]))
        .unwrap();
    let second = saved_plan(&store, &["demo", "other"]);
    assert!(matches!(
        store.approve(&second.plan_id, &snapshot(&second, &["demo", "other"])),
        Err(ApproveError::ItemBusy { .. })
    ));
    // Another record on the same host is fine.
    let third = saved_plan(&store, &["other"]);
    store
        .approve(&third.plan_id, &snapshot(&third, &["other"]))
        .unwrap();
}

#[test]
fn snapshot_rows_have_no_update_path() {
    let dir = private_tempdir();
    let state = dir.path().join("state");
    let store = Store::open(&state).unwrap();
    let plan = saved_plan(&store, &["demo"]);
    let id = store
        .approve(&plan.plan_id, &snapshot(&plan, &["demo"]))
        .unwrap();
    let raw = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    for sql in [
        "UPDATE batches SET snapshot_json = '{}'",
        "UPDATE batches SET snapshot_sha256 = 'x'",
        "UPDATE batches SET expires_at = '2099-01-01T00:00:00Z'",
        "UPDATE batches SET plan_id = 'plan-x'",
        "DELETE FROM batches",
        "UPDATE batch_items SET record_id = 'other'",
    ] {
        let e = raw.execute(sql, []).unwrap_err().to_string();
        assert!(
            e.contains("immutable") || e.contains("never deleted"),
            "{sql}: {e}"
        );
    }
    // State is the only mutable column.
    raw.execute("UPDATE batches SET state = 'running'", [])
        .unwrap();
    // If the snapshot is altered anyway (triggers dropped), loading refuses.
    raw.execute_batch("DROP TRIGGER batches_snapshot_immutable")
        .unwrap();
    raw.execute(
        "UPDATE batches SET snapshot_json = replace(snapshot_json, '/a.tgz', '/b.tgz')",
        [],
    )
    .unwrap();
    assert!(matches!(
        store.load_snapshot(&id),
        Err(StoreError::Corrupt(_))
    ));
}

#[test]
fn major_acceptances_round_trip() {
    let (_d, store) = open();
    store.accept_major("demo", "2.0.0", t0()).unwrap();
    store.accept_major("demo", "2.0.0", t0()).unwrap();
    assert_eq!(
        store.major_acceptances().unwrap(),
        [("demo".to_owned(), "2.0.0".to_owned())].into()
    );
}

#[test]
fn unpinned_item_holds_its_record_once() {
    use ud_core::plan::{
        Candidate, CollateralParser, CollateralSpec, EffectMember, Revalidation, UnpinnedKindName,
        UnpinnedPlan,
    };
    let (_d, store) = open();
    let mut i = item("demo");
    i.guarantee = Some(GuaranteeName::Unpinned);
    i.unpinned = Some(UnpinnedPlan {
        kind: UnpinnedKindName::CustomPair,
        candidate: Candidate::ByConstruction {
            version: "1.1.0".into(),
        },
        revalidation: Revalidation {
            adapter: Default::default(),
            scheme: "semver".into(),
            channel: "latest".into(),
            constraint: None,
            upstream_probe_rev: None,
        },
        collateral: CollateralSpec {
            template: "custom_listing@1".into(),
            argv: vec!["/usr/bin/demo".into(), "list".into()],
            env: env(),
            parser: CollateralParser::Listing {
                line_regex: r"^(?P<name>\S+) (?P<version>\S+)$".into(),
                end_marker: None,
            },
            scope: "demo".into(),
        },
        effect_members: vec![EffectMember {
            record_id: "demo".into(),
            installed_version: Some("1.0.0".into()),
            installed_obs: Some(ObsRef {
                seq: 5,
                observed_at: t0(),
                observed_path: None,
            }),
            listing_name: Some("demo".into()),
        }],
        resources: Vec::new(),
        source: None,
        pair_attestation: None,
    });
    let plan = RenderedPlan {
        plan_id: new_plan_id().unwrap(),
        catalog_rev: 1,
        scope_rev: 1,
        rendered_at: t0(),
        app_build: "0.1.0".into(),
        items: vec![i],
    };
    store.save_plan(&plan).unwrap();
    let at = t0() + Duration::hours(1);
    let gates = Gates {
        unpinned_acknowledged: ["demo".to_owned()].into(),
        ..Gates::default()
    };
    let snap = build_snapshot(
        &plan,
        &["demo".to_owned()],
        &gates,
        &new_batch_id(at).unwrap(),
        at,
        Duration::hours(24),
        Executor::Desk,
    )
    .unwrap();
    // The member is the item's own record: held once, not "busy" with
    // itself (review P16-C5).
    store.approve(&plan.plan_id, &snap).unwrap();
}

#[test]
fn replace_cannot_change_an_approval() {
    // Review P16-C1: INSERT OR REPLACE skips the delete trigger.
    let dir = private_tempdir();
    let state = dir.path().join("state");
    let store = Store::open(&state).unwrap();
    let plan = saved_plan(&store, &["demo"]);
    let id = store
        .approve(&plan.plan_id, &snapshot(&plan, &["demo"]))
        .unwrap();
    let raw = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    for sql in [
        "INSERT OR REPLACE INTO batches(batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at, state)
         SELECT batch_id, plan_id, replace(snapshot_json, '/a.tgz', '/b.tgz'), 'x', approved_at, expires_at, state FROM batches",
        "REPLACE INTO batches(batch_id, plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at, state)
         SELECT 'other-id', plan_id, snapshot_json, snapshot_sha256, approved_at, expires_at, state FROM batches",
        "INSERT OR REPLACE INTO batch_items(batch_id, item_id, host_id, record_id, state)
         SELECT batch_id, item_id, host_id, 'other', state FROM batch_items",
        "DELETE FROM batch_items",
    ] {
        let e = raw.execute(sql, []).unwrap_err().to_string();
        assert!(e.contains("immutable") || e.contains("never deleted"), "{sql}: {e}");
    }
    let (snap, _) = store.load_snapshot(&id).unwrap().unwrap();
    assert_eq!(snap.items[0].steps[0].argv[3], "/a.tgz");
}

#[test]
fn nested_unknown_fields_refused_on_load() {
    // Review P16-C6: an unknown field anywhere is corruption, not ignored.
    let dir = private_tempdir();
    let state = dir.path().join("state");
    let store = Store::open(&state).unwrap();
    let plan = saved_plan(&store, &["demo"]);
    let id = store
        .approve(&plan.plan_id, &snapshot(&plan, &["demo"]))
        .unwrap();
    let raw = rusqlite::Connection::open(state.join("desk.db")).unwrap();
    raw.execute_batch("DROP TRIGGER batches_snapshot_immutable")
        .unwrap();
    raw.execute(
        r#"UPDATE batches SET snapshot_json = replace(snapshot_json, '"LANG":"C.UTF-8"', '"LANG":"C.UTF-8","EXTRA":"1"')"#,
        [],
    )
    .unwrap();
    assert!(matches!(
        store.load_snapshot(&id),
        Err(StoreError::Corrupt(_))
    ));
}

/// DESIGN 3.7.6: a record an unfinished batch holds cannot be retired;
/// once the batch has ended it can.
#[test]
fn retirement_refused_while_a_batch_holds_the_record() {
    let (_d, store) = open();
    let cat = ud_core::catalog::Catalog::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    store.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
    let plan = saved_plan(&store, &["demo-node"]);
    let snap = snapshot(&plan, &["demo-node"]);
    let id = store.approve(&plan.plan_id, &snap).unwrap();
    let e = store
        .retire_record("demo-node", "replaced", ud_store::Actor::Owner, 1, t0())
        .unwrap_err();
    assert!(
        matches!(&e, StoreError::Invalid(m) if m.contains(&id)),
        "{e}"
    );
    assert!(store.retirements().unwrap().is_empty());
    // Stop on a batch that has not started ends it at once.
    store.request_stop(&id, t0() + Duration::hours(2)).unwrap();
    assert_eq!(
        store
            .retire_record("demo-node", "replaced", ud_store::Actor::Owner, 1, t0())
            .unwrap(),
        2
    );
}
