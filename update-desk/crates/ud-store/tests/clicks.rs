//! PLAN Task 27b: version-2 cards produce observations, and the click
//! transaction (DESIGN 14.1 items 3 and 4), on a real on-disk database.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use common::*;
use ud_core::checker::{
    Author, CheckInput, CheckResult, InstalledOutcome, UpstreamOutcome, Verdict,
};
use ud_core::clock::{Clock, TestClock};
use ud_core::evidence::{Axis, ObsState};
use ud_core::status::Freshness;
use ud_store::{
    CardCheckOrigin, Claim, ClickOutcome, ClickRequest, ClickRequestItem, ClickWrite, OnPass,
    Store, StoreError,
};

fn enrol(store: &Store) {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    store
        .record_host_enrolment(&HostEnrolment {
            host_id: "demo-local".into(),
            destination: Destination::Local,
            host_key: None,
            accounts: vec![EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "key-update-desk".into(),
                user_manager: true,
            }],
            exploration_roots: vec!["/opt/example".into()],
            account_homes: Some(vec!["/home/demo".into()]),
            capability: HostCapability {
                systemd: true,
                wrapper: None,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: t(0),
                separation: None,
                separation_result: None,
            },
        })
        .unwrap();
}

fn setup() -> (tempfile::TempDir, Store) {
    let (dir, store) = open_with_catalog();
    add_v2_cards(&store);
    enrol(&store);
    (dir, store)
}

fn failed() -> Verdict {
    Verdict::Failed {
        step: 3,
        class: "upstream_unreadable".into(),
        reason: "the upstream apt_candidate could not be read (exit_100)".into(),
    }
}

/// An owner's run of `demo-daemon`'s card renamed to `name`, finished with
/// `verdict`: a pass saves the catalog, a failure saves nothing.
fn owner_run(store: &Store, name: &str, verdict: Verdict, at: i64) -> i64 {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let i = cat
        .records()
        .iter()
        .position(|r| r.id == "demo-daemon")
        .unwrap();
    src.records[i] =
        src.records[i].replace("name = \"demo-daemon\"", &format!("name = \"{name}\""));
    let next = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    let r = next.record("demo-daemon").unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(next.host("demo-local").unwrap());
    let id = store
        .claim_card_check(
            &Claim {
                host_id: "demo-local",
                record_id: "demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: &settings,
                origin: CardCheckOrigin::Owner,
                authored_by: Author::Owner,
            },
            t(at),
        )
        .unwrap()
        .unwrap();
    let mut input = CheckInput::new(&text, "demo-local", None, Author::Owner, Vec::new());
    input.evidence.installed = Some(ud_core::checker::InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: "demo-local dpkg_version".into(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Version {
            version: "2.4.1-1".into(),
        },
    });
    input.evidence.upstream = Some(ud_core::checker::UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "apt_candidate".into(),
        target: "demo-local apt_candidate".into(),
        bodies: Vec::new(),
        outcome: UpstreamOutcome::Fetched {
            version: Some("2.4.3-1".into()),
            eligible: Some("2.4.2-1".into()),
            releases: 2,
            unparsed: 0,
        },
    });
    let passed = verdict.passed();
    let out = store
        .finish_card_check(
            id,
            &serde_json::to_string(&input).unwrap(),
            &CheckResult {
                checker_version: ud_core::checker::CHECKER_VERSION.into(),
                verdict,
                steps: Vec::new(),
            },
            OnPass::Save {
                catalog: &next,
                expected_rev: rev,
            },
            &text,
            t(at + 1),
        )
        .unwrap();
    assert_eq!(out.catalog_rev.is_some(), passed);
    id
}

/// Box 4: a run that saved its card, and every scheduled re-check, records
/// its installed and upstream reads as observations it names; a rejected
/// card, or a run whose input does not parse, records none. They are never
/// published as a version-1 record's evidence, and their check rows are not
/// the inventory's last check.
#[test]
fn checker_runs_record_observations() {
    let (_d, store) = setup();
    // Accepted and saved: both reads, the target being the newest release
    // the channel and pin allow.
    let id = owner_run(&store, "Demo daemon", Verdict::Accepted, 10);
    let run = store.card_check(id).unwrap().unwrap();
    let ans = store
        .card_answer_with_observations(
            "demo-daemon",
            run.card_sha256.as_deref().unwrap(),
            Some(1),
            run.settings_sha256.as_deref().unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(ans.run.id, id);
    let inst = ans.installed.unwrap();
    let up = ans.upstream.unwrap();
    assert_eq!(Some(inst.seq), run.installed_obs);
    assert_eq!(Some(up.seq), run.upstream_obs);
    assert_eq!(
        (
            inst.obs.axis,
            inst.obs.state,
            inst.obs.parsed_version.as_deref()
        ),
        (Axis::Installed, ObsState::Verified, Some("2.4.1-1"))
    );
    assert_eq!(inst.obs.adapter, "dpkg_version");
    assert_eq!(
        (up.obs.axis, up.obs.state, up.obs.parsed_version.as_deref()),
        (Axis::Upstream, ObsState::Fetched, Some("2.4.2-1"))
    );
    assert_eq!(inst.origin, ud_core::evidence::CheckOrigin::CardCheck);
    assert_eq!(inst.obs.finished_at, t(11));
    assert_eq!(inst.started_at, t(10));
    // Not DESIGN 3.5's published evidence, and not the last check.
    assert_eq!(
        store.published("demo-daemon", Axis::Installed).unwrap(),
        None
    );
    assert_eq!(
        store.published("demo-daemon", Axis::Upstream).unwrap(),
        None
    );
    assert_eq!(store.last_check().unwrap(), None);

    // A rejected card saves nothing and records nothing.
    let rejected = owner_run(&store, "Demo daemon 2", failed(), 20);
    let r = store.card_check(rejected).unwrap().unwrap();
    assert_eq!((r.installed_obs, r.upstream_obs), (None, None));

    // A scheduled re-check records whatever its verdict, including reads
    // that failed.
    let sched = card_run(
        &store,
        "demo-daemon",
        Some(1),
        Some(InstalledOutcome::NotInstalled),
        Some(UpstreamOutcome::Failed {
            class: "timeout".into(),
        }),
        failed(),
        t(30),
    );
    let r = store.card_check(sched).unwrap().unwrap();
    let ans = store
        .card_answer_with_observations(
            "demo-daemon",
            r.card_sha256.as_deref().unwrap(),
            Some(1),
            r.settings_sha256.as_deref().unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(ans.run.id, sched);
    let inst = ans.installed.unwrap();
    assert_eq!(
        (
            inst.obs.state,
            inst.obs.error_class.as_deref(),
            inst.obs.parsed_version
        ),
        (ObsState::Unknown, Some("not_installed"), None)
    );
    let up = ans.upstream.unwrap();
    assert_eq!(
        (up.obs.state, up.obs.error_class.as_deref()),
        (ObsState::FetchFailed, Some("timeout"))
    );
    // A read that did not happen is no observation.
    let none = card_run(&store, "demo-daemon", Some(1), None, None, failed(), t(40));
    let r = store.card_check(none).unwrap().unwrap();
    assert_eq!((r.installed_obs, r.upstream_obs), (None, None));

    // A finished run's observations cannot be renamed afterwards.
    let raw = rusqlite::Connection::open(_d.path().join("desk.db")).unwrap();
    assert!(
        raw.execute(
            "UPDATE card_checks SET installed_obs = NULL WHERE id = ?1",
            [id]
        )
        .is_err()
    );
}

/// A store input that does not parse records nothing (as Task 25's store
/// tests finish runs).
#[test]
fn unparsed_input_records_no_observations() {
    let (_d, store) = setup();
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-daemon").unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(cat.host("demo-local").unwrap());
    let id = store
        .claim_card_check(
            &Claim {
                host_id: "demo-local",
                record_id: "demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: &settings,
                origin: CardCheckOrigin::Scheduled,
                authored_by: Author::Owner,
            },
            t(1),
        )
        .unwrap()
        .unwrap();
    store
        .finish_card_check(
            id,
            "{}",
            &CheckResult {
                checker_version: ud_core::checker::CHECKER_VERSION.into(),
                verdict: Verdict::Accepted,
                steps: Vec::new(),
            },
            OnPass::Nothing,
            &text,
            t(2),
        )
        .unwrap();
    let r = store.card_check(id).unwrap().unwrap();
    assert_eq!((r.installed_obs, r.upstream_obs), (None, None));
}

fn request(click_id: &str, items: Vec<ClickRequestItem>) -> ClickRequest {
    ClickRequest {
        click_id: click_id.into(),
        items,
    }
}

/// What a page showing `demo-daemon`'s latest answer would carry.
fn shown(store: &Store) -> ClickRequestItem {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-daemon").unwrap();
    let run = store.latest_card_check("demo-daemon").unwrap().unwrap();
    ClickRequestItem {
        record_id: "demo-daemon".into(),
        catalog_rev: rev,
        card_sha256: ud_core::click::card_sha256(r),
        enrolment_rev: store.host_enrolment("demo-local").unwrap().unwrap().rev,
        installed_obs: run.installed_obs.unwrap(),
        upstream_obs: run.upstream_obs.unwrap(),
    }
}

fn nothing_written(store: &Store) {
    assert!(store.click_batches().unwrap().is_empty());
}

/// What a page showing this snapshot item carried.
fn shown_of(i: &ud_core::click::ClickItem) -> ClickRequestItem {
    ClickRequestItem {
        record_id: i.record_id.clone(),
        catalog_rev: i.catalog_rev,
        card_sha256: i.card_sha256.clone(),
        enrolment_rev: i.enrolment_rev,
        installed_obs: i.installed.observation,
        upstream_obs: i.upstream.observation,
    }
}

/// Review P195-C1: a click id that already made a batch returns it only
/// for the same request, compared with the stored snapshot and never with
/// the current state; any other request under that id is refused and
/// nothing is written.
#[test]
fn reused_click_id_returns_batch_only_for_same_request() {
    let f = Fixture::new();
    f.store.insert_click_snapshot(&f.snapshot()).unwrap();
    let clock = TestClock::new(t(50));
    let page = shown_of(&f.item);
    // The same request: its batch, although the current state (a stored
    // result that is not a whole accepted one) offers no Update now.
    assert_eq!(
        f.store
            .click_update(
                &request("click-1", vec![page.clone()]),
                Freshness::product_default(),
                &clock,
            )
            .unwrap(),
        ClickOutcome::AlreadyClicked {
            batch_id: "pb-1".into()
        }
    );
    // Each field of the request differing, another item, or one more.
    let with = |g: &dyn Fn(&mut ClickRequestItem)| {
        let mut i = page.clone();
        g(&mut i);
        vec![i]
    };
    let mut other = page.clone();
    other.record_id = "demo-agent".into();
    let stale = ClickRequestItem {
        record_id: "no-such-record".into(),
        catalog_rev: 1,
        card_sha256: "0".repeat(64),
        enrolment_rev: 9,
        installed_obs: 1,
        upstream_obs: 2,
    };
    for (what, items) in [
        ("record", with(&|i| i.record_id = "demo-agent".into())),
        ("catalog revision", with(&|i| i.catalog_rev += 1)),
        ("card", with(&|i| i.card_sha256 = "0".repeat(64))),
        ("enrolment revision", with(&|i| i.enrolment_rev += 1)),
        ("installed observation", with(&|i| i.installed_obs += 1)),
        ("upstream observation", with(&|i| i.upstream_obs += 1)),
        ("another item", vec![stale.clone()]),
        ("one more item", vec![page.clone(), other]),
    ] {
        assert_eq!(
            f.store
                .click_update(
                    &request("click-1", items),
                    Freshness::product_default(),
                    &clock,
                )
                .unwrap(),
            ClickOutcome::ClickIdReused,
            "{what}"
        );
        assert_eq!(f.store.click_batches().unwrap().len(), 1, "{what}");
        assert_eq!(
            f.store.click_snapshot("pb-1").unwrap(),
            Some(f.snapshot()),
            "{what}"
        );
    }
    // A new click with the stale contents is compared, and refused.
    assert!(matches!(
        f.store
            .click_update(
                &request("click-2", vec![stale]),
                Freshness::product_default(),
                &clock,
            )
            .unwrap(),
        ClickOutcome::OutOfDate { .. }
    ));
    assert_eq!(f.store.click_batches().unwrap().len(), 1);
}

// --- clicks the current state accepts --------------------------------------

/// The desk's trusted wrapper release, as enrolled.
fn wrapper() -> ud_core::enrolment::WrapperInstall {
    ud_core::enrolment::WrapperInstall {
        version: "1".into(),
        sha256: "a".repeat(64),
    }
}

/// Enrols `host` with the desk's trusted wrapper, so its root items are
/// actionable (review P194-C1).
fn enrol_actionable(store: &Store, host: &str, at: i64) -> i64 {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    let (destination, host_key) = if host == "demo-local" {
        (Destination::Local, None)
    } else {
        (
            Destination::Ssh {
                address: format!("{host}.example"),
                port: 22,
            },
            Some(format!("SHA256:{}", "A".repeat(43))),
        )
    };
    store
        .record_host_enrolment(&HostEnrolment {
            host_id: host.into(),
            destination,
            host_key,
            accounts: vec![EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "key-update-desk".into(),
                user_manager: true,
            }],
            exploration_roots: vec!["/opt/example".into()],
            account_homes: Some(vec!["/home/demo".into()]),
            capability: HostCapability {
                systemd: true,
                wrapper: Some(wrapper()),
                wrapper_trusted: true,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: t(at),
                separation: None,
                separation_result: None,
            },
        })
        .unwrap()
}

/// Both version-2 cards, each host enrolled with the trusted wrapper and
/// each card accepted by a re-check finished at `t(5)`: both rows offer
/// Update until `t(5)` plus 24 hours.
fn clickable() -> (tempfile::TempDir, Store) {
    let (dir, store) = open_with_catalog();
    add_v2_cards(&store);
    store.trust_wrapper_release(&wrapper(), t(0)).unwrap();
    for host in ["demo-local", "demo-remote"] {
        assert_eq!(enrol_actionable(&store, host, 0), 1);
    }
    for id in ["demo-daemon", "demo-agent"] {
        accepted_run(&store, id, 1, "2.4.1-1", "2.4.2-1", t(5));
    }
    (dir, store)
}

/// What a page showing record `id`'s latest answer would carry.
fn shown_record(store: &Store, id: &str) -> ClickRequestItem {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record(id).unwrap();
    let run = store.latest_card_check(id).unwrap().unwrap();
    ClickRequestItem {
        record_id: id.into(),
        catalog_rev: rev,
        card_sha256: ud_core::click::card_sha256(r),
        enrolment_rev: store.host_enrolment(&r.host).unwrap().unwrap().rev,
        installed_obs: run.installed_obs.unwrap(),
        upstream_obs: run.upstream_obs.unwrap(),
    }
}

fn created(o: ClickOutcome) -> String {
    match o {
        ClickOutcome::Created { batch_id } => batch_id,
        other => panic!("{other:?}"),
    }
}

/// Review P195-C1: the same click submitted again returns its batch even
/// after the current state has moved on (a newer check, a new enrolment
/// revision, the evidence aged out), and writes nothing.
#[test]
fn identical_retry_returns_batch_after_state_changed() {
    let (_d, store) = clickable();
    let req = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    let fresh = Freshness::product_default();
    let batch = created(
        store
            .click_update(&req, fresh, &TestClock::new(t(60)))
            .unwrap(),
    );
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    accepted_run(&store, "demo-daemon", 1, "2.4.1-1", "2.4.2-1", t(70));
    // A new wrapper release withdraws trust: a new enrolment revision.
    store
        .trust_wrapper_release(
            &ud_core::enrolment::WrapperInstall {
                version: "2".into(),
                sha256: "b".repeat(64),
            },
            t(80),
        )
        .unwrap();
    assert_eq!(store.host_enrolment("demo-local").unwrap().unwrap().rev, 2);
    let later = TestClock::new(t(5 + 48 * 3600));
    assert_eq!(
        store.click_update(&req, fresh, &later).unwrap(),
        ClickOutcome::AlreadyClicked {
            batch_id: batch.clone()
        }
    );
    assert_eq!(store.click_batches().unwrap().len(), 1);
    assert_eq!(store.click_snapshot(&batch).unwrap(), Some(snap));
    // Under a new click id the same page is now out of date.
    assert!(matches!(
        store
            .click_update(&request("c-2", req.items.clone()), fresh, &later)
            .unwrap(),
        ClickOutcome::OutOfDate { .. }
    ));
}

/// Review P195-C1 (P197 note): a used click id with the same items in
/// another order is another request, refused with nothing written; the
/// same order returns the batch.
#[test]
fn reordered_retry_of_a_click_id_refused() {
    let (_d, store) = clickable();
    let (daemon, agent) = (
        shown_record(&store, "demo-daemon"),
        shown_record(&store, "demo-agent"),
    );
    let fresh = Freshness::product_default();
    let clock = TestClock::new(t(60));
    let req = request("c-1", vec![daemon.clone(), agent.clone()]);
    let batch = created(store.click_update(&req, fresh, &clock).unwrap());
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    assert_eq!(snap.items.len(), 2);
    assert_eq!(
        store
            .click_update(&request("c-1", vec![agent, daemon]), fresh, &clock)
            .unwrap(),
        ClickOutcome::ClickIdReused
    );
    assert_eq!(store.click_batches().unwrap().len(), 1);
    assert_eq!(store.click_snapshot(&batch).unwrap(), Some(snap));
    assert_eq!(
        store.click_update(&req, fresh, &clock).unwrap(),
        ClickOutcome::AlreadyClicked { batch_id: batch }
    );
}

/// PLAN Task 27b part 2: several selected items are one click and make
/// one batch holding every item, in the request's order.
#[test]
fn selected_items_make_one_batch() {
    let (_d, store) = clickable();
    let req = request(
        "c-1",
        vec![
            shown_record(&store, "demo-agent"),
            shown_record(&store, "demo-daemon"),
        ],
    );
    let batch = created(
        store
            .click_update(&req, Freshness::product_default(), &TestClock::new(t(60)))
            .unwrap(),
    );
    let batches = store.click_batches().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!((batches[0].0.as_str(), batches[0].2), (batch.as_str(), 2));
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    let items: Vec<ClickRequestItem> = snap.items.iter().map(shown_of).collect();
    assert_eq!(items, req.items);
    assert_eq!(
        snap.items
            .iter()
            .map(|i| i.host_id.as_str())
            .collect::<Vec<_>>(),
        ["demo-remote", "demo-local"]
    );
}

/// PLAN Task 27b part 2: one stale item among several refuses the whole
/// click, naming it, and nothing is written; the others alone are
/// accepted.
#[test]
fn one_stale_item_among_several_refuses_the_click() {
    let (_d, store) = clickable();
    let (daemon, agent) = (
        shown_record(&store, "demo-daemon"),
        shown_record(&store, "demo-agent"),
    );
    // A newer check of demo-agent after the page was rendered.
    accepted_run(&store, "demo-agent", 1, "2.4.1-1", "2.4.2-1", t(6));
    let fresh = Freshness::product_default();
    let clock = TestClock::new(t(60));
    for items in [
        vec![daemon.clone(), agent.clone()],
        vec![agent.clone(), daemon.clone()],
    ] {
        match store
            .click_update(&request("c-1", items), fresh, &clock)
            .unwrap()
        {
            ClickOutcome::OutOfDate { record_id, why } => {
                assert_eq!(record_id, "demo-agent");
                assert!(
                    why.contains("A newer check recorded other observations."),
                    "{why}"
                );
            }
            other => panic!("{other:?}"),
        }
        nothing_written(&store);
    }
    created(
        store
            .click_update(&request("c-1", vec![daemon]), fresh, &clock)
            .unwrap(),
    );
}

/// PLAN Task 27b part 2: one click selects at most `MAX_SELECTED` items.
/// One more is refused before anything is read, and nothing is written;
/// at the bound the items are compared (here, none exists).
#[test]
fn a_click_selects_at_most_max_selected_items() {
    let (_d, store) = clickable();
    let page = shown_record(&store, "demo-daemon");
    let many = |n: usize| -> Vec<ClickRequestItem> {
        (0..n)
            .map(|k| ClickRequestItem {
                record_id: format!("absent-{k}"),
                ..page.clone()
            })
            .collect()
    };
    let max = ud_core::click::MAX_SELECTED;
    assert!(max <= ud_core::click::MAX_ITEMS);
    let fresh = Freshness::product_default();
    let clock = TestClock::new(t(60));
    match store.click_update(&request("c-1", many(max + 1)), fresh, &clock) {
        Err(StoreError::Invalid(m)) => assert!(m.contains(&format!("1-{max} items")), "{m}"),
        other => panic!("{other:?}"),
    }
    nothing_written(&store);
    assert!(matches!(
        store
            .click_update(&request("c-1", many(max)), fresh, &clock)
            .unwrap(),
        ClickOutcome::OutOfDate { .. }
    ));
    nothing_written(&store);
}

/// Review P195-C1: the same click id submitted twice at once, from two
/// connections. The same request: one batch, and both get it. Two
/// different requests: one batch, and the other is refused.
#[test]
fn concurrent_submissions_of_one_click_id() {
    let race = |store: &Store, reqs: [ClickRequest; 2]| -> Vec<ClickOutcome> {
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|sc| {
            let handles: Vec<_> = reqs
                .into_iter()
                .map(|req| {
                    let conn = store.connection().unwrap();
                    let barrier = &barrier;
                    sc.spawn(move || {
                        barrier.wait();
                        conn.click_update(
                            &req,
                            Freshness::product_default(),
                            &TestClock::new(t(60)),
                        )
                        .unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        })
    };
    // The same request twice.
    let (_d, store) = clickable();
    let req = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    let out = race(&store, [req.clone(), req]);
    let batches = store.click_batches().unwrap();
    assert_eq!(batches.len(), 1);
    let batch = batches[0].0.clone();
    let mut got: Vec<ClickOutcome> = out;
    got.sort_by_key(|o| matches!(o, ClickOutcome::AlreadyClicked { .. }));
    assert_eq!(
        got,
        vec![
            ClickOutcome::Created {
                batch_id: batch.clone()
            },
            ClickOutcome::AlreadyClicked { batch_id: batch }
        ]
    );
    // Two different requests, each current, under one click id.
    let (_d, store) = clickable();
    let daemon = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    let agent = request("c-1", vec![shown_record(&store, "demo-agent")]);
    let out = race(&store, [daemon, agent]);
    let batches = store.click_batches().unwrap();
    assert_eq!(batches.len(), 1);
    let snap = store.click_snapshot(&batches[0].0).unwrap().unwrap();
    assert_eq!(snap.items.len(), 1);
    let winner = snap.items[0].record_id.clone();
    let mut got = out;
    got.sort_by_key(|o| matches!(o, ClickOutcome::ClickIdReused));
    assert_eq!(
        got,
        vec![
            ClickOutcome::Created {
                batch_id: batches[0].0.clone()
            },
            ClickOutcome::ClickIdReused
        ],
        "winner {winner}"
    );
}

/// Review P195-C2: the decision time is read inside the transaction, after
/// the write lock is held, once; the snapshot is dated by it.
#[test]
fn click_reads_its_clock_once_inside_the_transaction() {
    struct Probe {
        db: std::path::PathBuf,
        at: chrono::DateTime<chrono::Utc>,
        reads: AtomicUsize,
        locked: AtomicBool,
    }
    impl Clock for Probe {
        fn now_utc(&self) -> chrono::DateTime<chrono::Utc> {
            let raw = rusqlite::Connection::open(&self.db).unwrap();
            raw.busy_timeout(std::time::Duration::ZERO).unwrap();
            let held = raw.execute_batch("BEGIN IMMEDIATE").is_err();
            if !held {
                raw.execute_batch("ROLLBACK").unwrap();
            }
            self.locked.store(held, Ordering::SeqCst);
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.at
        }
        fn monotonic(&self) -> std::time::Instant {
            std::time::Instant::now()
        }
    }
    let probe = |d: &tempfile::TempDir, at| Probe {
        db: d.path().join("desk.db"),
        at,
        reads: AtomicUsize::new(0),
        locked: AtomicBool::new(false),
    };
    let fresh = Freshness::product_default();
    // Read under the lock, past the window: refused, nothing written.
    let (d, store) = clickable();
    let req = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    let late = probe(&d, t(5 + 24 * 3600 + 1));
    match store.click_update(&req, fresh, &late).unwrap() {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("older than 24 hours"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    assert!(late.locked.load(Ordering::SeqCst), "clock read outside");
    assert_eq!(late.reads.load(Ordering::SeqCst), 1);
    nothing_written(&store);
    // Within it: written, dated at the one reading.
    let ok = probe(&d, t(5 + 24 * 3600));
    let batch = created(store.click_update(&req, fresh, &ok).unwrap());
    assert!(ok.locked.load(Ordering::SeqCst), "clock read outside");
    assert_eq!(ok.reads.load(Ordering::SeqCst), 1);
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    assert_eq!(snap.created_at, t(5 + 24 * 3600));
}

/// Review P195-C2: a click that waits for the SQLite write lock while its
/// evidence crosses the 24-hour window is decided after the wait, and
/// refused.
#[test]
fn lock_wait_across_the_window_refuses_the_click() {
    let (d, store) = clickable();
    let req = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    // Submitted one second before the evidence expires.
    let clock = TestClock::new(t(5 + 24 * 3600 - 1));
    let holder = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let conn = store.connection().unwrap();
    let out = std::thread::scope(|sc| {
        let h = sc.spawn(|| conn.click_update(&req, Freshness::product_default(), &clock));
        // The click is waiting for the lock while time passes.
        std::thread::sleep(std::time::Duration::from_millis(300));
        clock.advance(std::time::Duration::from_secs(2));
        holder.execute_batch("ROLLBACK").unwrap();
        h.join().unwrap().unwrap()
    });
    match out {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("older than 24 hours"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    nothing_written(&store);
}

/// Review P195-C2: a wall clock that stepped back before the evidence
/// was recorded refuses the click: the evidence is from the future.
#[test]
fn clock_stepped_back_refuses_future_evidence() {
    let (_d, store) = clickable();
    let req = request("c-1", vec![shown_record(&store, "demo-daemon")]);
    let clock = TestClock::new(t(60));
    clock.set_wall(t(0));
    match store
        .click_update(&req, Freshness::product_default(), &clock)
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => assert!(why.contains("in the future"), "{why}"),
        other => panic!("{other:?}"),
    }
    nothing_written(&store);
}

/// Each difference between the page and the current state refuses the
/// whole click, and nothing is written; so does an item whose row no
/// longer offers Update. Malformed requests are refused before anything.
#[test]
fn stale_click_request_refused_nothing_written() {
    let (_d, store) = setup();
    card_run(
        &store,
        "demo-daemon",
        Some(1),
        read("2.4.1-1"),
        fetched("2.4.2-1"),
        Verdict::Accepted,
        t(5),
    );
    let page = shown(&store);
    let out_of_date = |req: ClickRequest, needle: &str| {
        match store
            .click_update(&req, Freshness::product_default(), &TestClock::new(t(60)))
            .unwrap()
        {
            ClickOutcome::OutOfDate { why, .. } => assert!(why.contains(needle), "{needle}: {why}"),
            other => panic!("{needle}: {other:?}"),
        }
        nothing_written(&store);
    };
    let with = |g: &dyn Fn(&mut ClickRequestItem)| {
        let mut i = page.clone();
        g(&mut i);
        request("c-1", vec![i])
    };
    out_of_date(
        with(&|i| i.card_sha256 = "0".repeat(64)),
        "Its card changed.",
    );
    out_of_date(
        with(&|i| i.enrolment_rev = 2),
        "The host's enrolment changed.",
    );
    out_of_date(
        with(&|i| i.installed_obs += 100),
        "A newer check recorded other observations.",
    );
    out_of_date(
        with(&|i| i.record_id = "demo-agent".into()),
        "Its card changed.",
    );
    out_of_date(
        with(&|i| i.record_id = "example-cli".into()),
        "The record is not a version-2 card.",
    );
    out_of_date(
        with(&|i| i.record_id = "gone".into()),
        "The record no longer exists.",
    );
    // Current in every way, but the stored result is not a valid accepted
    // one: the row offers no Update, so neither does the click.
    out_of_date(
        request("c-1", vec![page.clone()]),
        "Can be updated reliably: no",
    );
    // A newer check after the page was rendered.
    card_run(
        &store,
        "demo-daemon",
        Some(1),
        read("2.4.1-1"),
        fetched("2.4.2-1"),
        Verdict::Accepted,
        t(6),
    );
    out_of_date(
        request("c-1", vec![page.clone()]),
        "A newer check recorded other observations.",
    );
    // One stale item refuses the whole click.
    let fresh = shown(&store);
    let mut agent = fresh.clone();
    agent.record_id = "demo-agent".into();
    out_of_date(request("c-1", vec![fresh.clone(), agent]), "");
    // Malformed: refused before anything is read.
    for req in [
        request("", vec![fresh.clone()]),
        request("bad id", vec![fresh.clone()]),
        request("c-1", Vec::new()),
        request("c-1", vec![fresh.clone(), fresh.clone()]),
    ] {
        assert!(matches!(
            store.click_update(&req, Freshness::product_default(), &TestClock::new(t(60))),
            Err(StoreError::Invalid(_))
        ));
    }
    nothing_written(&store);
}

/// Migration 0034 on a database at schema 33: the checker runs gain their
/// observation columns, kept runs read back with none, and a run finished
/// afterwards records them.
#[test]
fn migration_0034_adds_observation_columns() {
    let d = private_tempdir();
    {
        let store = Store::open(d.path()).unwrap();
        store
            .save_catalog(&examples(), ud_store::Actor::Owner, 0)
            .unwrap();
        let scope = store.scope().unwrap();
        store
            .save_scope(&scope.set, ud_store::Actor::Owner, 0)
            .unwrap();
        add_v2_cards(&store);
        enrol(&store);
    }
    // Back to schema 33: `card_checks` as 0029 to 0032 left it, holding a
    // finished run.
    {
        let c = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/migrations");
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
        let v32 = read("0032_host_settings.sql");
        let v32 = &v32[v32.find("ALTER TABLE card_checks").unwrap()..];
        c.execute_batch(
            "DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs; DROP TABLE trusted_wrapper; DROP TABLE card_not_tracked; DROP TABLE card_checks;",
        )
        .unwrap();
        for sql in [
            read("0029_card_checks.sql"),
            read("0030_card_check_hashes.sql"),
            read("0031_card_check_context.sql"),
            v32.to_owned(),
        ] {
            c.execute_batch(&sql).unwrap();
        }
        c.execute_batch(
            "INSERT INTO card_checks(id, host_id, record_id, item_key, origin, authored_by, state,
                 checker_version, input_json, result_json, created_at, finished_at)
             VALUES (7, 'demo-local', 'demo-daemon', 'k', 'scheduled', 'owner', 'failed',
                 'checker-8', '{}', '{}', 'x', 'y');
             PRAGMA user_version = 33;",
        )
        .unwrap();
        let cols: i64 = c
            .query_row(
                "SELECT count(*) FROM pragma_table_info('card_checks') \
                 WHERE name IN ('installed_obs', 'upstream_obs')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cols, 0);
    }
    let store = Store::open(d.path()).unwrap();
    let c = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert!(v >= 34, "{v}");
    let kept: (Option<i64>, Option<i64>) = c
        .query_row(
            "SELECT installed_obs, upstream_obs FROM card_checks WHERE id = 7",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, (None, None));
    // The kept run is still immutable.
    assert!(
        c.execute_batch("UPDATE card_checks SET installed_obs = 1 WHERE id = 7")
            .is_err()
    );
    let id = card_run(
        &store,
        "demo-daemon",
        Some(1),
        read("2.4.1-1"),
        fetched("2.4.2-1"),
        Verdict::Accepted,
        t(5),
    );
    let r = store.card_check(id).unwrap().unwrap();
    assert!(r.installed_obs.is_some() && r.upstream_obs.is_some());
    let fk: i64 = c
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk, 0);
}

// --- a two-item snapshot for the idempotence test --------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    item: ud_core::click::ClickItem,
}

impl Fixture {
    fn new() -> Fixture {
        let (dir, store) = setup();
        let run = card_run(
            &store,
            "demo-daemon",
            Some(1),
            read("2.4.1-1"),
            fetched("2.4.2-1"),
            Verdict::Accepted,
            t(5),
        );
        let run = store.card_check(run).unwrap().unwrap();
        let (rev, cat) = store.current_catalog().unwrap().unwrap();
        let r = cat.record("demo-daemon").unwrap();
        let item = ud_core::click::ClickItem {
            item_id: "demo-daemon".into(),
            item_key: r.machine.as_ref().unwrap().identity("demo-local").key(),
            host_id: "demo-local".into(),
            enrolment_rev: 1,
            destination: ud_core::enrolment::Destination::Local,
            host_key: None,
            account: "update-desk".into(),
            login_key_id: "key-update-desk".into(),
            record_id: "demo-daemon".into(),
            catalog_rev: rev,
            card_sha256: ud_core::click::card_sha256(r),
            installed: ud_core::click::ObservedVersion {
                observation: run.installed_obs.unwrap(),
                version: "2.4.1-1".into(),
            },
            upstream: ud_core::click::ObservedVersion {
                observation: run.upstream_obs.unwrap(),
                version: "2.4.2-1".into(),
            },
            target_version: "2.4.2-1".into(),
            wrapper: None,
            user_files_on_network: false,
            apt_origins: Vec::new(),
            npm_origin: None,
            command_approval: None,
            system: None,
        };
        Fixture {
            _dir: dir,
            store,
            item,
        }
    }

    fn snapshot(&self) -> ud_core::click::ClickSnapshot {
        ud_core::click::ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-1".into(),
            created_at: t(10),
            items: vec![self.item.clone()],
        }
    }
}

#[test]
fn snapshot_of_a_version_2_card_reads_back() {
    let f = Fixture::new();
    assert_eq!(
        f.store.insert_click_snapshot(&f.snapshot()).unwrap(),
        ClickWrite::Written
    );
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(f.snapshot()));
}

/// Owner decision 50: the owner's host setting *user files are on network
/// storage* is read in the click's transaction and frozen in each item of
/// the snapshot. Off unless set; a change after the click does not change
/// that click's items, only later clicks'. A bad host id is refused.
#[test]
fn the_network_storage_setting_is_frozen_in_the_click_snapshot() {
    let (_d, store) = clickable();
    assert!(!store.user_files_on_network("demo-local").unwrap());
    store
        .set_user_files_on_network("demo-local", true, t(55))
        .unwrap();
    assert!(store.user_files_on_network("demo-local").unwrap());
    let fresh = Freshness::product_default();
    let clock = TestClock::new(t(60));
    let first = created(
        store
            .click_update(
                &request("c-1", vec![shown_record(&store, "demo-daemon")]),
                fresh,
                &clock,
            )
            .unwrap(),
    );
    let item = |b: &str| store.click_snapshot(b).unwrap().unwrap().items[0].clone();
    assert!(item(&first).user_files_on_network);
    // Turned off after the click: that click keeps it on.
    store
        .set_user_files_on_network("demo-local", false, t(61))
        .unwrap();
    assert!(item(&first).user_files_on_network);
    let second = created(
        store
            .click_update(
                &request("c-2", vec![shown_record(&store, "demo-daemon")]),
                fresh,
                &clock,
            )
            .unwrap(),
    );
    assert!(!item(&second).user_files_on_network);
    assert!(item(&first).user_files_on_network);
    assert!(
        store
            .set_user_files_on_network("../bad", true, t(62))
            .is_err()
    );
}

/// PLAN Task 33 Batch 5 (decision 76's opt-in retired; DESIGN 15.2.4): a
/// store written at the old schema, holding a host's admission policy
/// revision, a snapshot item's frozen setting, mode and revision, and a
/// reading classified under that revision, still loads. The migration
/// drops the three tables with their triggers; the snapshot keeps every
/// other part, the reading keeps its class, and a new click freezes
/// nothing of the retired policy.
#[test]
fn a_store_written_with_the_retired_opt_in_still_loads() {
    let (d, store) = clickable();
    let fresh = Freshness::product_default();
    let clock = TestClock::new(t(60));
    let click = |store: &ud_store::Store, id: &str| {
        created(
            store
                .click_update(
                    &request(id, vec![shown_record(store, "demo-daemon")]),
                    fresh,
                    &clock,
                )
                .unwrap(),
        )
    };
    let first = click(&store, "c-1");
    let before = store.click_snapshot(&first).unwrap().unwrap();
    drop(store);
    let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    raw.execute_batch(include_str!(
        "../src/migrations/0043_wrapperless_user_work.sql"
    ))
    .unwrap();
    raw.execute_batch(include_str!("../src/migrations/0044_admission_policy.sql"))
        .unwrap();
    let seq: i64 = raw
        .query_row("SELECT max(seq) FROM observations", [], |r| r.get(0))
        .unwrap();
    raw.execute_batch(&format!(
        "INSERT INTO host_admission_policy(host_id, rev, declared_wrapperless, allowed,
             settings_sha256, content_sha256, changed_at)
         VALUES ('demo-local', 1, 1, 1, '{}', 'x', '2026-01-01T00:00:00Z');
         INSERT INTO click_item_admission(batch_id, item_id, allowed, mode)
             SELECT batch_id, item_id, 1, 'wrapperless' FROM click_items;
         INSERT INTO click_item_policy(batch_id, item_id, policy_rev)
             SELECT batch_id, item_id, 1 FROM click_items;
         INSERT INTO observation_evidence(seq, class, policy_rev, recorded_at)
             VALUES ({seq}, 'wrapperless_transport', 1, '2026-01-01T00:00:00Z');
         PRAGMA user_version = 51;",
        "ab".repeat(32)
    ))
    .unwrap();
    drop(raw);
    let store = ud_store::Store::open(d.path()).unwrap();
    assert_eq!(store.click_snapshot(&first).unwrap().unwrap(), before);
    assert_eq!(
        store.transport_evidence(seq).unwrap().map(|c| c.policy_rev),
        Some(1)
    );
    let second = click(&store, "c-2");
    assert_eq!(
        store.click_snapshot(&second).unwrap().unwrap().items.len(),
        1
    );
    let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    let one = |sql: &str| -> i64 { raw.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(one("PRAGMA user_version"), 67);
    assert_eq!(
        one(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'click_item_admission%'
                 OR name LIKE 'click_item_policy%' OR name LIKE 'host_admission_policy%'"
        ),
        0
    );
}

/// An account npm card `demo-tool` on `demo-remote` as `alice`, checked
/// with an established origin and an accepted identity: its row is
/// clickable wherever the host is known to be another machine.
fn account_npm_card(store: &Store) {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let sections: serde_json::Map<String, serde_json::Value> = serde_json::from_value(
        serde_json::json!({
            "installed": { "template": "dpkg_version", "package": "demo-tool" },
            "upstream": { "adapter": "apt_candidate", "package": "demo-tool", "scheme": "debian", "channel": "stable" },
            "update": { "kind": "npm", "package": "demo-tool", "prefix": "/srv/demo/npm" },
            "health": {},
            "backup": {},
        }),
    )
    .unwrap();
    src.records.push(
        ud_core::checker::assistant_card(
            "demo-tool",
            "demo-tool",
            "demo-remote",
            &sections,
            None,
            &[],
            t(0),
        )
        .unwrap(),
    );
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            scope_rev,
        )
        .unwrap();
    let enrolment_rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    npm_card_run(store, enrolment_rev);
    approve_npm(store, "https://registry.example/");
}

/// A checker run accepting `demo-tool` under enrolment revision `rev`, its
/// account `alice` and its registry observed.
fn npm_card_run(store: &Store, enrolment_rev: i64) {
    use ud_core::checker::{AccountFact, HostFacts, PathFact, PathKind};
    card_run_with(
        store,
        "demo-tool",
        Some(enrolment_rev),
        read("1.0.0"),
        fetched("1.1.0"),
        &accepted_result(false),
        Some(HostFacts {
            acquired: true,
            paths: Some(vec![PathFact {
                path: "/srv/demo/npm".into(),
                kind: PathKind::Dir,
                uid: Some(1001),
                mode: Some(0o755),
                target: None,
            }]),
            accounts: Some(vec![
                AccountFact {
                    name: "update-desk".into(),
                    uid: 990,
                },
                AccountFact {
                    name: "alice".into(),
                    uid: 1001,
                },
            ]),
            item_identity: Some(Ok(())),
            npm_origin: Some(Ok(ud_core::npm_origin::NpmOrigin {
                package: "demo-tool".into(),
                registry: "https://registry.example/".into(),
                approval: None,
            })),
            ..HostFacts::default()
        }),
        t(5),
    );
}

/// The owner's approval of `registry` for `demo-tool` (DESIGN 15.2.3), as
/// the page shows the card now.
fn approve_npm(store: &Store, registry: &str) -> ud_core::approval::Approval {
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    store
        .approve_on_card(
            &ud_core::approval::Binding {
                record_id: "demo-tool".into(),
                card_sha256: ud_core::click::card_sha256(cat.record("demo-tool").unwrap()),
                host_id: "demo-remote".into(),
                enrolment_rev: store.host_enrolment("demo-remote").unwrap().unwrap().rev,
                account: "alice".into(),
            },
            &ud_core::approval::Inputs::Origin {
                package: "demo-tool".into(),
                prefix: "/srv/demo/npm".into(),
                registry: registry.into(),
            },
            t(6),
        )
        .unwrap()
}

/// An account click on `demo-remote` is refused while the host's machine
/// is unknown, and accepted once it is known to be another machine than
/// the desk's. Unknown includes a first host key recorded after a known
/// machine id with no fresh read of the id (review P421 finding 8; the
/// same enrolment, so the row shown before is refused for the machine),
/// and an id that could not be read. The id read through the key the
/// desk trusts makes it another again.
#[test]
fn an_account_click_is_accepted_only_on_a_machine_known_to_be_another() {
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    let item = shown_record(store, "demo-tool");
    let fresh = Freshness::product_default();
    let machine = || store.desk_machine("demo-remote", false).unwrap();
    let refused = |id: &str| match store
        .click_update(
            &request(id, vec![item.clone()]),
            fresh,
            &TestClock::new(t(60)),
        )
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains(ud_core::update_row::MACHINE_UNKNOWN), "{why}");
            nothing_written(store);
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(machine(), ud_core::identity::DeskMachine::Unknown);
    refused("c-unknown");
    let other = "0".repeat(64);
    store
        .record_host_machine("demo-remote", None, Some(&other), t(31))
        .unwrap();
    assert_eq!(machine(), ud_core::identity::DeskMachine::Different);
    let rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    let key = format!("SHA256:{}", "A".repeat(43));
    store
        .record_host_machine("demo-remote", Some(&key), None, t(32))
        .unwrap();
    assert_eq!(machine(), ud_core::identity::DeskMachine::Unknown);
    assert_eq!(
        store.host_enrolment("demo-remote").unwrap().unwrap().rev,
        rev
    );
    refused("c-first-key");
    store
        .set_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: key.clone(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(33),
            },
        )
        .unwrap();
    store
        .record_probed_machine("demo-remote", Some(&key), Some(&other), t(33))
        .unwrap();
    assert_eq!(machine(), ud_core::identity::DeskMachine::Different);
    store
        .record_probed_machine("demo-remote", None, None, t(34))
        .unwrap();
    assert_eq!(machine(), ud_core::identity::DeskMachine::Unknown);
    refused("c-unreadable");
    store
        .record_probed_machine("demo-remote", None, Some(&other), t(35))
        .unwrap();
    assert_eq!(machine(), ud_core::identity::DeskMachine::Different);
    let batch = created(
        store
            .click_update(
                &request("c-other", vec![item]),
                fresh,
                &TestClock::new(t(60)),
            )
            .unwrap(),
    );
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    assert_eq!(snap.items[0].account, "alice");
}

/// An account click on `demo-remote` whose machine is the desk's own is
/// refused: the account is a local one.
#[test]
fn an_account_click_on_the_desks_own_machine_is_refused() {
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    let item = shown_record(store, "demo-tool");
    let own = ud_store::desk_machine_id().expect("the desk's machine id");
    store
        .record_host_machine("demo-remote", None, Some(&own), t(30))
        .unwrap();
    match store
        .click_update(
            &request("c-own", vec![item]),
            Freshness::product_default(),
            &TestClock::new(t(60)),
        )
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains(ud_core::update_row::LOCAL_ACCOUNT), "{why}")
        }
        other => panic!("{other:?}"),
    }
    nothing_written(store);
}

/// A new host key at `demo-remote`, after its key and machine were known
/// and the machine another, is another machine (P421 item 1): its machine is unknown, the
/// host is recorded as unobserved, and a click from the row shown before
/// is refused as the enrolment changed, writing nothing.
#[test]
fn an_account_click_after_a_new_host_key_is_refused() {
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    let item = shown_record(store, "demo-tool");
    store
        .record_host_machine(
            "demo-remote",
            Some(&format!("SHA256:{}", "A".repeat(43))),
            Some(&"0".repeat(64)),
            t(31),
        )
        .unwrap();
    let rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    store
        .record_host_machine(
            "demo-remote",
            Some(&format!("SHA256:{}", "B".repeat(43))),
            None,
            t(34),
        )
        .unwrap();
    assert_eq!(
        store.desk_machine("demo-remote", false).unwrap(),
        ud_core::identity::DeskMachine::Unknown
    );
    assert_eq!(
        store.host_enrolment("demo-remote").unwrap().unwrap().rev,
        rev + 1
    );
    match store
        .click_update(
            &request("c-new-key", vec![item]),
            Freshness::product_default(),
            &TestClock::new(t(60)),
        )
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("enrolment changed"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    nothing_written(store);
}

/// Review P348 finding 1 (PLAN Task 33 Batch 6; DESIGN 15.2.4): a machine
/// id a store recorded before migration 0054, whether 0053 marked it
/// current or runs only now, does not establish that the host is another
/// machine. The click is refused, and the run's decision is *unknown*,
/// until a probe reads the id again.
#[test]
fn a_historical_machine_id_does_not_establish_another_machine() {
    use ud_core::identity::DeskMachine;
    let f = click_fixture();
    account_npm_card(&f.store);
    let other = "0".repeat(64);
    f.store
        .record_probed_machine("demo-remote", None, Some(&other), t(31))
        .unwrap();
    assert_eq!(
        f.store.desk_machine("demo-remote", false).unwrap(),
        DeskMachine::Different
    );
    let ClickFixture { dir, store, .. } = f;
    drop(store);
    let fresh = Freshness::product_default();
    for schema in [52, 53] {
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        raw.execute_batch("DROP TABLE host_machine_current;")
            .unwrap();
        if schema == 53 {
            raw.execute_batch(include_str!(
                "../src/migrations/0053_machine_id_current.sql"
            ))
            .unwrap();
        }
        raw.execute_batch(&format!("PRAGMA user_version = {schema};"))
            .unwrap();
        drop(raw);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store.desk_machine("demo-remote", false).unwrap(),
            DeskMachine::Unknown,
            "schema {schema}"
        );
        let item = shown_record(&store, "demo-tool");
        match store
            .click_update(
                &request(&format!("c-{schema}"), vec![item.clone()]),
                fresh,
                &TestClock::new(t(60)),
            )
            .unwrap()
        {
            ClickOutcome::OutOfDate { why, .. } => {
                assert!(why.contains(ud_core::update_row::MACHINE_UNKNOWN), "{why}")
            }
            other => panic!("schema {schema}: {other:?}"),
        }
        nothing_written(&store);
        store
            .record_probed_machine("demo-remote", None, Some(&other), t(40 + schema))
            .unwrap();
        assert_eq!(
            store.desk_machine("demo-remote", false).unwrap(),
            DeskMachine::Different,
            "schema {schema}"
        );
        if schema == 53 {
            approve_npm(&store, "https://registry.example/");
            let batch = created(
                store
                    .click_update(
                        &request("c-read-again", vec![item]),
                        fresh,
                        &TestClock::new(t(60)),
                    )
                    .unwrap(),
            );
            assert_eq!(
                store.click_snapshot(&batch).unwrap().unwrap().items.len(),
                1
            );
        }
    }
}

/// DESIGN 15.2.3 and 2.1's acceptance criteria (PLAN Task 33 Batch 6),
/// through the shared operation and the normal click: the owner's origin
/// approval is refused unless it is for the card, enrolment and inputs the
/// page showed; the click freezes it beside the origin; and a withdrawal or
/// a new enrolment lapses it, so the next click is refused as *Needs your
/// approval* and a frozen one reads as lapsed.
#[test]
fn an_origin_approval_is_bound_frozen_and_lapses() {
    use ud_core::approval::{Binding, Inputs, Kind};
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    let other = "0".repeat(64);
    store
        .record_probed_machine("demo-remote", None, Some(&other), t(31))
        .unwrap();
    let live = store.approvals("demo-tool").unwrap();
    assert_eq!(live.len(), 1);
    let approval = live[0].clone();
    let shown = approval.binding.clone();
    let inputs = approval.inputs.clone();
    let refused = |b: &Binding, i: &Inputs, why: &str| {
        let e = store.approve_on_card(b, i, t(40)).unwrap_err();
        assert!(e.to_string().contains(why), "{e}");
        assert_eq!(
            store.approvals("demo-tool").unwrap(),
            vec![approval.clone()]
        );
    };
    refused(
        &Binding {
            card_sha256: "e".repeat(64),
            ..shown.clone()
        },
        &inputs,
        "the card changed",
    );
    refused(
        &Binding {
            enrolment_rev: shown.enrolment_rev + 1,
            ..shown.clone()
        },
        &inputs,
        "the host's enrolment changed",
    );
    refused(
        &Binding {
            account: "update-desk".into(),
            ..shown.clone()
        },
        &inputs,
        "is not an enrolled account",
    );
    refused(
        &shown,
        &Inputs::Origin {
            package: "demo-tool".into(),
            prefix: "/srv/other".into(),
            registry: "https://registry.example/".into(),
        },
        "not that npm package in that prefix",
    );
    refused(
        &shown,
        &Inputs::Command {
            argv: vec!["/bin/true".into()],
        },
        "not that argv",
    );
    let fresh = Freshness::product_default();
    let item = shown_record(store, "demo-tool");
    let batch = created(
        store
            .click_update(
                &request("c-approved", vec![item.clone()]),
                fresh,
                &TestClock::new(t(60)),
            )
            .unwrap(),
    );
    let snap = store.click_snapshot(&batch).unwrap().unwrap();
    let frozen = snap.items[0].npm_origin.clone().unwrap().approval.unwrap();
    assert_eq!(frozen, approval.frozen());
    assert_eq!(
        store
            .approval_lapse(frozen.approval_id, &frozen.digest)
            .unwrap(),
        None
    );
    assert!(
        store
            .withdraw_approval("demo-tool", Kind::Origin, t(61))
            .unwrap()
    );
    let why = store
        .approval_lapse(frozen.approval_id, &frozen.digest)
        .unwrap()
        .unwrap();
    assert!(why.contains("withdrew"), "{why}");
    match store
        .click_update(
            &request("c-withdrawn", vec![item]),
            fresh,
            &TestClock::new(t(62)),
        )
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("Needs your approval"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    let again = approve_npm(store, "https://registry.example/");
    assert_eq!(
        store
            .approval_lapse(again.approval_id, &again.digest)
            .unwrap(),
        None
    );
    let mut e = click_remote_enrolment(70);
    e.exploration_roots.push("/srv/new".into());
    store.record_host_enrolment(&e).unwrap();
    let why = store
        .approval_lapse(again.approval_id, &again.digest)
        .unwrap()
        .unwrap();
    assert!(why.contains("the host's enrolment changed"), "{why}");
}

/// DESIGN 15.2.3: an approval stands only on what
/// the desk offers for the card as it observes it now. With the card's
/// digest and the enrolment revision right, another registry than the one
/// observed, or another enrolled account than the item's, is refused, and
/// nothing is written.
#[test]
fn an_approval_the_desk_does_not_offer_now_is_refused() {
    use ud_core::approval::{Binding, Inputs};
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    assert!(
        store
            .withdraw_approval("demo-tool", ud_core::approval::Kind::Origin, t(7))
            .unwrap()
    );
    let mut e = click_remote_enrolment(70);
    e.accounts
        .push(click_account("bob", false, CLICK_REMOTE_KEY));
    let rev = store.record_host_enrolment(&e).unwrap();
    npm_card_run(store, rev);
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let shown = Binding {
        record_id: "demo-tool".into(),
        card_sha256: ud_core::click::card_sha256(cat.record("demo-tool").unwrap()),
        host_id: "demo-remote".into(),
        enrolment_rev: rev,
        account: "alice".into(),
    };
    let origin = |registry: &str| Inputs::Origin {
        package: "demo-tool".into(),
        prefix: "/srv/demo/npm".into(),
        registry: registry.into(),
    };
    for (b, i) in [
        (shown.clone(), origin("https://other.example/")),
        (
            Binding {
                account: "bob".into(),
                ..shown.clone()
            },
            origin("https://registry.example/"),
        ),
    ] {
        let e = store.approve_on_card(&b, &i, t(80)).unwrap_err();
        assert!(e.to_string().contains("does not offer"), "{e}");
        assert!(store.approvals("demo-tool").unwrap().is_empty());
    }
    store
        .approve_on_card(&shown, &origin("https://registry.example/"), t(80))
        .unwrap();
}

/// Saves the catalog with each record `edit` changes.
fn edit_records(store: &Store, edit: impl FnOnce(&mut Vec<String>)) {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    edit(&mut src.records);
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
}

/// DESIGN 15.2.3: an approval lapses for good with
/// its card. Editing the card and reverting it, or removing the record and
/// restoring the same one, each lapses it, and the frozen approval reads
/// as lapsed with the reason. Another record's edit and an observation
/// refresh leave it live.
#[test]
fn an_approval_lapses_for_good_with_its_cards_revision() {
    let f = click_fixture();
    let store = &f.store;
    account_npm_card(store);
    let live = || store.approvals("demo-tool").unwrap();
    let lapse =
        |a: &ud_core::approval::Approval| store.approval_lapse(a.approval_id, &a.digest).unwrap();
    let first = live()[0].clone();
    let original = |records: &[String]| {
        records
            .iter()
            .find(|r| r.contains("id = \"demo-tool\""))
            .unwrap()
            .clone()
    };
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let card = original(&cat.to_sources().records);
    edit_records(store, |records| {
        let other = records
            .iter_mut()
            .find(|r| !r.contains("id = \"demo-tool\"") && r.contains("name = "))
            .unwrap();
        *other = other.replacen("name = \"", "name = \"Renamed ", 1);
    });
    let enrolment_rev = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    npm_card_run(store, enrolment_rev);
    assert_eq!(live(), vec![first.clone()], "another record and a refresh");
    assert_eq!(lapse(&first), None);
    edit_records(store, |records| {
        let r = records
            .iter_mut()
            .find(|r| r.contains("id = \"demo-tool\""))
            .unwrap();
        *r = r.replacen("name = \"demo-tool\"", "name = \"Demo tool\"", 1);
    });
    assert!(live().is_empty());
    edit_records(store, |records| {
        let r = records
            .iter_mut()
            .find(|r| r.contains("id = \"demo-tool\""))
            .unwrap();
        *r = card.clone();
    });
    assert!(live().is_empty(), "reverting the card brings none back");
    let why = lapse(&first).unwrap();
    assert!(why.contains("the card has a new revision"), "{why}");
    let second = approve_npm(store, "https://registry.example/");
    assert_eq!(lapse(&second), None);
    edit_records(store, |records| {
        records.retain(|r| !r.contains("id = \"demo-tool\""));
    });
    edit_records(store, |records| records.push(card.clone()));
    assert!(live().is_empty(), "restoring the record brings none back");
    let why = lapse(&second).unwrap();
    assert!(why.contains("the record was removed"), "{why}");
}

/// Migration 0059 lapses every approval that was
/// live when it ran, and so the clicks resting on one: none comes out
/// valid by backfill. It runs once: an approval issued after
/// it stays live through the next normal open, and the first run's lapse
/// reason is kept.
#[test]
fn migration_0059_lapses_every_live_approval_and_its_clicks() {
    let f = click_fixture();
    account_npm_card(&f.store);
    f.store
        .record_probed_machine("demo-remote", None, Some(&"0".repeat(64)), t(31))
        .unwrap();
    let item = shown_record(&f.store, "demo-tool");
    let batch = created(
        f.store
            .click_update(
                &request("c-before", vec![item]),
                Freshness::product_default(),
                &TestClock::new(t(60)),
            )
            .unwrap(),
    );
    let snap = f.store.click_snapshot(&batch).unwrap().unwrap();
    let frozen = snap.items[0].npm_origin.clone().unwrap().approval.unwrap();
    assert_eq!(
        f.store
            .approval_lapse(frozen.approval_id, &frozen.digest)
            .unwrap(),
        None
    );
    let ClickFixture { dir, store, .. } = f;
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute_batch(
        "DROP TABLE click_item_command_approval;
         ALTER TABLE card_approvals RENAME TO card_approvals_old;",
    )
    .unwrap();
    raw.execute_batch(
        "CREATE TABLE card_approvals (
             approval_id INTEGER PRIMARY KEY, record_id TEXT NOT NULL,
             card_sha256 TEXT NOT NULL, host_id TEXT NOT NULL, enrolment_rev INTEGER NOT NULL,
             account TEXT NOT NULL, kind TEXT NOT NULL, inputs_json TEXT NOT NULL,
             digest TEXT NOT NULL, approved_at TEXT NOT NULL, withdrawn_at TEXT);
         INSERT INTO card_approvals SELECT approval_id, record_id, card_sha256, host_id,
             enrolment_rev, account, kind, inputs_json, digest, approved_at, withdrawn_at
             FROM card_approvals_old;
         DROP TABLE card_approvals_old;
         PRAGMA user_version = 58;",
    )
    .unwrap();
    let live: i64 = raw
        .query_row(
            "SELECT count(*) FROM card_approvals WHERE withdrawn_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(live, 1);
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    assert!(store.approvals("demo-tool").unwrap().is_empty());
    let why = store
        .approval_lapse(frozen.approval_id, &frozen.digest)
        .unwrap()
        .unwrap();
    assert!(why.contains("lapsed"), "{why}");
    let again = approve_npm(&store, "https://registry.example/");
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(
        store
            .approvals("demo-tool")
            .unwrap()
            .iter()
            .map(|a| a.approval_id)
            .collect::<Vec<_>>(),
        [again.approval_id]
    );
    assert_eq!(
        store
            .approval_lapse(again.approval_id, &again.digest)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .approval_lapse(frozen.approval_id, &frozen.digest)
            .unwrap(),
        Some(why)
    );
}

/// DESIGN 2.1 item 13 (PLAN Task 33 Batch 6; review P343): after the host
/// card's destination changes, its enrolment stays in storage, and a check
/// recorded since is against it. The click's transaction compares the
/// enrolment's destination with the card's and refuses, writing nothing,
/// until the host is enrolled again.
#[test]
fn a_click_on_an_enrolment_for_another_destination_is_refused() {
    let (_d, store) = clickable();
    let store = &store;
    let enrolled = store.host_enrolment("demo-remote").unwrap().unwrap().rev;
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    assert!(src.hosts.contains("demo-remote.example"));
    src.hosts = src
        .hosts
        .replace("demo-remote.example", "demo-moved.example");
    let moved = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&moved, ud_store::Actor::Owner, rev)
        .unwrap();
    assert!(store.host_enrolment("demo-remote").unwrap().is_none());
    accepted_run(store, "demo-agent", 1, "2.4.1-1", "2.4.2-1", t(6));
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let run = store.latest_card_check("demo-agent").unwrap().unwrap();
    let item = ClickRequestItem {
        record_id: "demo-agent".into(),
        catalog_rev: rev,
        card_sha256: ud_core::click::card_sha256(cat.record("demo-agent").unwrap()),
        enrolment_rev: enrolled,
        installed_obs: run.installed_obs.unwrap(),
        upstream_obs: run.upstream_obs.unwrap(),
    };
    match store
        .click_update(
            &request("c-moved", vec![item]),
            Freshness::product_default(),
            &TestClock::new(t(60)),
        )
        .unwrap()
    {
        ClickOutcome::OutOfDate { why, .. } => {
            assert!(why.contains("enrolment changed"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    nothing_written(store);
}
