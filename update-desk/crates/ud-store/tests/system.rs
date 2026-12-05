mod common;

use common::*;
use ud_core::clock::TestClock;
use ud_core::system::{Pending, Vector};
use ud_store::{ClickOutcome, SystemClickRequest};

fn vector() -> Vector {
    Vector {
        pending: ["udpi-sys-app", "udpi-sys-base", "udpi-sys-lib"]
            .iter()
            .map(|p| Pending {
                package: p.to_string(),
                installed: "1.0".into(),
                candidate: "1.1".into(),
                origin: fake_origin(p, "1.1"),
            })
            .collect(),
    }
}

fn req(s: &ud_store::Store, click: &str, seq: i64, excluded: &[&str]) -> SystemClickRequest {
    let (_, cat) = s.current_catalog().unwrap().unwrap();
    SystemClickRequest {
        click_id: click.into(),
        host_id: "demo-remote".into(),
        enrolment_rev: 1,
        vector_seq: seq,
        excluded: excluded.iter().map(|s| s.to_string()).collect(),
        restart: Vec::new(),
        tracked_sha256: ud_core::system::tracked_sha256(
            &s.system_tracked(&cat, "demo-remote").unwrap(),
        ),
    }
}

#[test]
fn a_system_click_freezes_the_two_sets() {
    let f = click_fixture();
    let s = &f.store;
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    assert_eq!(
        s.latest_system_vector("demo-remote").unwrap().unwrap().seq,
        seq
    );
    let clock = TestClock::new(t(200));
    let fresh = ud_core::status::Freshness::product_default();
    let ClickOutcome::Created { batch_id } = s
        .click_system(
            &req(s, "click-sys-1", seq, &["udpi-sys-lib"]),
            fresh,
            &clock,
        )
        .unwrap()
    else {
        panic!("not created");
    };
    let snap = s.click_snapshot(&batch_id).unwrap().unwrap();
    let item = &snap.items[0];
    let sys = item.system.as_ref().unwrap();
    assert_eq!(sys.selection.vector, seq);
    assert_eq!(
        sys.selection.selected,
        vec![
            ("udpi-sys-app".to_owned(), "1.1".to_owned()),
            ("udpi-sys-base".to_owned(), "1.1".to_owned())
        ]
    );
    assert_eq!(
        sys.selection.excluded,
        vec![("udpi-sys-lib".to_owned(), "1.0".to_owned())]
    );
    assert_eq!(item.apt_origins.len(), 2);
    assert_eq!(item.record_id, ud_core::system::SYSTEM_RECORD);
    assert_eq!(
        s.click_system(
            &req(s, "click-sys-1", seq, &["udpi-sys-lib"]),
            fresh,
            &clock
        )
        .unwrap(),
        ClickOutcome::AlreadyClicked {
            batch_id: batch_id.clone()
        }
    );
    assert_eq!(
        s.click_system(&req(s, "click-sys-1", seq, &[]), fresh, &clock)
            .unwrap(),
        ClickOutcome::ClickIdReused
    );
}

#[test]
fn a_system_click_needs_the_vector_on_screen_and_fresh() {
    let f = click_fixture();
    let s = &f.store;
    let fresh = ud_core::status::Freshness::product_default();
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    let out = |r: &SystemClickRequest, at: i64| match s
        .click_system(r, fresh, &TestClock::new(t(at)))
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => why,
        o => panic!("{o:?}"),
    };
    assert!(out(&req(s, "click-sys-2", seq, &[]), 100 + 25 * 3600).contains("too long ago"));
    let newer = s
        .record_system_vector("demo-remote", 1, &vector(), t(150))
        .unwrap();
    assert!(out(&req(s, "click-sys-3", seq, &[]), 200).contains("newer check"));
    assert!(out(&req(s, "click-sys-4", newer, &["udpi-gone"]), 200).contains("not pending"));
    assert!(
        out(
            &req(
                s,
                "click-sys-5",
                newer,
                &["udpi-sys-app", "udpi-sys-base", "udpi-sys-lib"]
            ),
            200
        )
        .contains("no package")
    );
    let mut r = req(s, "click-sys-6", newer, &[]);
    r.restart = vec!["demo-agent.service".into()];
    assert!(out(&r, 200).contains("may restart changed"));
}

#[test]
fn one_row_kind_per_click() {
    let f = click_fixture();
    let s = &f.store;
    let fresh = ud_core::status::Freshness::product_default();
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    let ClickOutcome::Created { batch_id } = s
        .click_system(
            &req(s, "click-sys-7", seq, &[]),
            fresh,
            &TestClock::new(t(200)),
        )
        .unwrap()
    else {
        panic!("not created");
    };
    let system = s
        .click_snapshot(&batch_id)
        .unwrap()
        .unwrap()
        .items
        .remove(0);
    let tracked = f
        .items()
        .into_iter()
        .find(|i| i.host_id == "demo-remote")
        .unwrap();
    let both = ud_core::click::ClickSnapshot {
        batch_id: "pb-both".into(),
        click_id: "click-pb-both".into(),
        created_at: t(300),
        items: vec![system.clone(), tracked.clone()],
    };
    let e = both.validate().unwrap_err();
    assert!(e.0.contains("not both"), "{e:?}");
    assert!(s.insert_click_snapshot(&both).is_err());
    let other = f
        .items()
        .into_iter()
        .find(|i| i.host_id != "demo-remote")
        .unwrap();
    let apart = ud_core::click::ClickSnapshot {
        items: vec![system, other],
        ..both
    };
    apart.validate().unwrap();
}

#[test]
fn only_in_scope_cards_the_checker_accepted_are_tracked() {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let f = click_fixture();
    let s = &f.store;
    let (rev, cat) = s.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.records
        .push(v2_card("demo-other", "demo-remote", "demo-other"));
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    s.save_catalog(&cat, ud_store::Actor::Owner, rev).unwrap();
    let scope_rev = s.scope().unwrap().rev;
    s.save_scope(
        &ud_store::ScopeSet::draft_from(&cat),
        ud_store::Actor::Owner,
        scope_rev,
    )
    .unwrap();
    let ids = |s: &ud_store::Store| -> Vec<String> {
        s.system_tracked(&cat, "demo-remote")
            .unwrap()
            .into_iter()
            .map(|t| t.record_id)
            .collect()
    };
    assert_eq!(ids(s), ["demo-agent"]);
    let mut set = ud_store::ScopeSet::draft_from(&cat);
    set.set("demo-agent", false);
    let scope_rev = s.scope().unwrap().rev;
    s.save_scope(&set, ud_store::Actor::Owner, scope_rev)
        .unwrap();
    assert!(ids(s).is_empty());
}

#[test]
fn an_unusable_observation_withdraws_the_earlier_vector() {
    let f = click_fixture();
    let s = &f.store;
    let fresh = ud_core::status::Freshness::product_default();
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    let unusable = s
        .record_unusable_system_vector(
            "demo-remote",
            1,
            "more than 64 packages are pending",
            t(150),
        )
        .unwrap();
    let latest = s.latest_system_vector("demo-remote").unwrap().unwrap();
    assert_eq!(latest.seq, unusable);
    assert_eq!(
        latest.unusable.as_deref(),
        Some("more than 64 packages are pending")
    );
    for (click, at) in [("click-sys-u1", seq), ("click-sys-u2", unusable)] {
        match s
            .click_system(&req(s, click, at, &[]), fresh, &TestClock::new(t(200)))
            .unwrap()
        {
            ClickOutcome::OutOfDate { why, .. } => assert!(why.contains("form no vector"), "{why}"),
            o => panic!("{o:?}"),
        }
    }
}

#[test]
fn a_catalog_with_a_card_named_like_the_system_row_still_opens() {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let f = click_fixture();
    let (rev, cat) = f.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.records.push(v2_card(
        ud_core::system::SYSTEM_RECORD,
        "demo-remote",
        "demo-tool",
    ));
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let saved = f
        .store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let ClickFixture { dir, store, .. } = f;
    drop(store);
    let s = ud_store::Store::open(dir.path()).unwrap();
    let (now, cat) = s.current_catalog().unwrap().unwrap();
    assert_eq!(now, saved);
    assert!(cat.record(ud_core::system::SYSTEM_RECORD).is_some());
    assert!(
        s.catalog_at(saved)
            .unwrap()
            .record(ud_core::system::SYSTEM_RECORD)
            .is_some()
    );
}

#[test]
fn a_scope_change_after_the_page_was_shown_refuses_the_click() {
    let f = click_fixture();
    let s = &f.store;
    let (_, cat) = s.current_catalog().unwrap().unwrap();
    let scope = |on: bool| {
        let mut set = ud_store::ScopeSet::draft_from(&cat);
        set.set("demo-agent", on);
        let rev = s.scope().unwrap().rev;
        s.save_scope(&set, ud_store::Actor::Owner, rev).unwrap();
    };
    scope(false);
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    let shown = req(s, "click-sys-scope", seq, &[]);
    assert!(
        s.system_tracked(&cat, "demo-remote")
            .unwrap()
            .iter()
            .all(|t| t.record_id != "demo-agent")
    );
    scope(true);
    assert!(
        s.system_tracked(&cat, "demo-remote")
            .unwrap()
            .iter()
            .any(|t| t.record_id == "demo-agent")
    );
    let fresh = ud_core::status::Freshness::product_default();
    match s
        .click_system(&shown, fresh, &TestClock::new(t(200)))
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("tracked items changed"), "{why}");
        }
        o => panic!("{o:?}"),
    }
    let now = req(s, "click-sys-scope-2", seq, &[]);
    assert!(matches!(
        s.click_system(&now, fresh, &TestClock::new(t(200)))
            .unwrap(),
        ClickOutcome::Created { .. }
    ));
}

/// DESIGN 2.1 item 3 (PLAN Task 33 Batch 6; review P341 finding 1): the
/// system click's transaction, after its same-id replay check, refuses
/// another outstanding system click for the host, one still awaiting its
/// first run included, so a stale tab with a fresh click id enqueues
/// nothing.
#[test]
fn a_second_system_click_for_the_host_is_refused_while_one_is_outstanding() {
    let f = click_fixture();
    let s = &f.store;
    let seq = s
        .record_system_vector("demo-remote", 1, &vector(), t(100))
        .unwrap();
    let clock = TestClock::new(t(200));
    let fresh = ud_core::status::Freshness::product_default();
    let ClickOutcome::Created { batch_id } = s
        .click_system(&req(s, "click-sys-1", seq, &[]), fresh, &clock)
        .unwrap()
    else {
        panic!("not created");
    };
    assert_eq!(
        s.click_system(&req(s, "click-sys-1", seq, &[]), fresh, &clock)
            .unwrap(),
        ClickOutcome::AlreadyClicked { batch_id }
    );
    match s
        .click_system(&req(s, "click-sys-2", seq, &[]), fresh, &clock)
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("A run of this row has not ended"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}
