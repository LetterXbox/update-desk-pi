//! PLAN Task 25: checker runs, the catalog revisions they save, attempts
//! and *Not tracked* items, on a real on-disk database.

mod common;

use common::*;
use ud_core::checker::{Author, CheckResult, Verdict, assistant_card, attempt_key};
use ud_store::{Budget, CardCheckOrigin, ClaimRefusal, OnPass, Store};

/// A host settings hash for runs whose host settings do not matter here.
const SETTINGS: &str = "5e7716f55e7716f55e7716f55e7716f55e7716f55e7716f55e7716f55e7716f5";

fn sections() -> serde_json::Map<String, serde_json::Value> {
    serde_json::from_str(
        r#"{"installed":{"template":"dpkg_version","package":"demo-daemon"},
            "upstream":{"adapter":"apt_candidate","package":"demo-daemon","scheme":"debian","channel":"stable"},
            "update":{"kind":"apt","packages":["demo-daemon"]},
            "health":{},"backup":{}}"#,
    )
    .unwrap()
}

fn card(name: &str) -> String {
    assistant_card(
        &ud_core::suggestion::record_id_for("demo-local", name),
        name,
        "demo-local",
        &sections(),
        None,
        &[format!("sha256:{}", "e".repeat(64))],
        t(100),
    )
    .unwrap()
}

fn result(verdict: Verdict) -> CheckResult {
    CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict,
        steps: vec![],
    }
}

fn failed() -> CheckResult {
    result(Verdict::Failed {
        step: 3,
        class: "upstream_unreadable".into(),
        reason: "the upstream apt_candidate could not be read (exit_100)".into(),
    })
}

/// Claims a run; the card hash is a stand-in where a test does not show
/// the row.
fn claim_run(
    store: &Store,
    record_id: &str,
    item_key: &str,
    origin: CardCheckOrigin,
    authored_by: Author,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<Result<i64, ClaimRefusal>, ud_store::StoreError> {
    let sha = ud_core::checker::card_sha256(record_id);
    store.claim_card_check(
        &ud_store::Claim {
            host_id: "demo-local",
            record_id,
            item_key,
            card_sha256: &sha,
            card: "",
            enrolment_rev: None,
            settings_sha256: SETTINGS,
            origin,
            authored_by,
        },
        at,
    )
}

fn session(store: &Store, launch: &str) -> i64 {
    store
        .start_discovery("demo-local", None, launch, Budget::default(), t(0))
        .unwrap()
}

#[test]
fn pass_writes_revision_with_checker_provenance() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let text = card("Demo daemon");
    let key = attempt_key("demo-local", &text);
    let (before, _) = store.current_catalog().unwrap().unwrap();
    let id = claim_run(
        &store,
        "demo-local-demo-daemon",
        &key,
        CardCheckOrigin::Assistant { session: s },
        Author::Assistant,
        t(101),
    )
    .unwrap()
    .unwrap();
    let out = store
        .finish_card_check(
            id,
            "{\"stored\":\"input\"}",
            &result(Verdict::Accepted),
            OnPass::Add { record: &text },
            &text,
            t(102),
        )
        .unwrap();
    let rev = out.catalog_rev.unwrap();
    assert_eq!(rev, before + 1);
    assert_eq!(
        store.catalog_actor(rev).unwrap().as_deref(),
        Some("checker")
    );
    let (cur, cat) = store.current_catalog().unwrap().unwrap();
    assert_eq!(cur, rev);
    let r = cat.record("demo-local-demo-daemon").unwrap();
    assert_eq!(r.card_version(), 2);
    for sec in ["installed", "upstream", "update", "health", "backup"] {
        assert_eq!(
            r.provenance[sec].source,
            ud_core::card::Source::Assistant,
            "{sec}"
        );
        assert_eq!(r.provenance[sec].evidence.len(), 1);
    }
    let run = store.card_check(id).unwrap().unwrap();
    assert_eq!(run.state, "accepted");
    assert_eq!(run.authored_by, "assistant");
    assert_eq!(run.catalog_rev, Some(rev));
    assert_eq!(run.input_json.as_deref(), Some("{\"stored\":\"input\"}"));
    assert_eq!(run.result().unwrap().verdict, Verdict::Accepted);
    assert!(!out.not_tracked);
    // A finished run is not finished again.
    assert!(
        store
            .finish_card_check(id, "{}", &failed(), OnPass::Nothing, "", t(103))
            .is_err()
    );

    // The same item again, under another name, is not added twice; nothing
    // is written and the run stays claimed.
    let again = card("Demo daemon again");
    let id2 = claim_run(
        &store,
        "demo-local-demo-daemon-again",
        &attempt_key("demo-local", &again),
        CardCheckOrigin::Assistant { session: s },
        Author::Assistant,
        t(104),
    )
    .unwrap()
    .unwrap();
    let e = store
        .finish_card_check(
            id2,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Add { record: &again },
            &again,
            t(105),
        )
        .unwrap_err();
    assert!(e.to_string().contains("already tracked"), "{e}");
    assert_eq!(store.current_catalog().unwrap().unwrap().0, rev);
    assert_eq!(store.card_check(id2).unwrap().unwrap().state, "running");

    // The owner's edit of the card: authored_by owner, saved by the
    // checker, monitor only included.
    let edited = text.replace("Demo daemon", "Demo daemon (edited)");
    let mut src = cat.to_sources();
    let i = cat
        .records()
        .iter()
        .position(|r| r.id == "demo-local-demo-daemon")
        .unwrap();
    src.records[i] = edited.clone();
    let next = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    let id3 = claim_run(
        &store,
        "demo-local-demo-daemon",
        &attempt_key("demo-local", &edited),
        CardCheckOrigin::Owner,
        Author::Owner,
        t(106),
    )
    .unwrap()
    .unwrap();
    let out = store
        .finish_card_check(
            id3,
            "{}",
            &result(Verdict::MonitorOnly {
                class: "no_wrapper".into(),
                reason: "monitor only: needs root and the host has no wrapper".into(),
            }),
            OnPass::Save {
                catalog: &next,
                expected_rev: rev,
            },
            &edited,
            t(107),
        )
        .unwrap();
    let rev2 = out.catalog_rev.unwrap();
    assert_eq!(
        store.catalog_actor(rev2).unwrap().as_deref(),
        Some("checker")
    );
    let run = store.card_check(id3).unwrap().unwrap();
    assert_eq!(
        (run.authored_by.as_str(), run.state.as_str()),
        ("owner", "monitor_only")
    );
    assert_eq!(run.class.as_deref(), Some("no_wrapper"));
    assert_eq!(
        store
            .latest_card_check("demo-local-demo-daemon")
            .unwrap()
            .unwrap()
            .id,
        id3
    );
    // A stale owner edit saves nothing.
    let id4 = claim_run(
        &store,
        "demo-local-demo-daemon",
        &attempt_key("demo-local", &edited),
        CardCheckOrigin::Owner,
        Author::Owner,
        t(108),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(
        store.finish_card_check(
            id4,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Save {
                catalog: &next,
                expected_rev: rev,
            },
            &edited,
            t(109),
        ),
        Err(ud_store::StoreError::Conflict { .. })
    ));
}

#[test]
fn third_failure_marks_not_tracked_and_keeps_draft() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let draft = card("Demo daemon");
    let key = attempt_key("demo-local", &draft);
    let claim = |store: &Store, session: i64| {
        claim_run(
            store,
            "demo-local-demo-daemon",
            &key,
            CardCheckOrigin::Assistant { session },
            Author::Assistant,
            t(200),
        )
    };
    for n in 1..=3 {
        let id = claim(&store, s).unwrap().unwrap();
        let out = store
            .finish_card_check(id, "{}", &failed(), OnPass::Nothing, &draft, t(200 + n))
            .unwrap();
        assert_eq!(out.attempts, n);
        assert_eq!(out.not_tracked, n == 3, "attempt {n}");
        assert_eq!(out.catalog_rev, None);
    }
    let marked = store.not_tracked(Some("demo-local")).unwrap();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].draft, draft);
    assert_eq!(marked[0].session_id, s);
    assert!(marked[0].reason.contains("could not be read"));
    assert!(store.not_tracked(Some("demo-remote")).unwrap().is_empty());
    // No fourth run in this session.
    match claim(&store, s).unwrap() {
        Err(ClaimRefusal::NotTracked { reason }) => assert!(reason.contains("could not be read")),
        other => panic!("{other:?}"),
    }
    // The owner's runs have no limit.
    for n in 0..5 {
        let id = claim_run(
            &store,
            "demo-local-demo-daemon",
            &key,
            CardCheckOrigin::Owner,
            Author::Owner,
            t(300 + n),
        )
        .unwrap()
        .unwrap();
        store
            .finish_card_check(id, "{}", &failed(), OnPass::Nothing, &draft, t(300 + n))
            .unwrap();
    }

    // Two connections racing for an item's last attempt: one wins, the
    // other is told a run is in progress.
    let s2 = session(&store, "launch-2");
    for _ in 0..2 {
        let id = claim(&store, s2).unwrap().unwrap();
        store
            .finish_card_check(id, "{}", &failed(), OnPass::Nothing, &draft, t(400))
            .unwrap();
    }
    let other = store.connection().unwrap();
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|sc| {
        let a = sc.spawn(|| {
            barrier.wait();
            claim(&store, s2).unwrap()
        });
        let b = sc.spawn(|| {
            barrier.wait();
            claim(&other, s2).unwrap()
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        [a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(),
        1,
        "{a:?} {b:?}"
    );
    assert!(matches!(
        if a.is_err() { a } else { b },
        Err(ClaimRefusal::Running)
    ));
}

/// Review P132-C5: one running run per item and session; exhaustion is
/// decided from completed failures, whatever order runs finish in, and a
/// success after failures leaves the item tracked.
#[test]
fn overlapping_claims_serialized_and_finished_in_any_order() {
    let (_d, store) = open_with_catalog();
    let draft = card("Demo daemon");
    let key = attempt_key("demo-local", &draft);
    let claim = |session: i64, at| {
        claim_run(
            &store,
            "demo-local-demo-daemon",
            &key,
            CardCheckOrigin::Assistant { session },
            Author::Assistant,
            at,
        )
        .unwrap()
    };
    let finish = |id: i64, r: &CheckResult, at| {
        store
            .finish_card_check(id, "{}", r, OnPass::Nothing, &draft, at)
            .unwrap()
    };

    // A second claim while the first runs is refused.
    let s = session(&store, "launch-1");
    let a = claim(s, t(10)).unwrap();
    assert_eq!(claim(s, t(11)), Err(ClaimRefusal::Running));
    assert_eq!(finish(a, &failed(), t(12)).attempts, 1);
    let b = claim(s, t(13)).unwrap();
    assert_eq!(finish(b, &failed(), t(14)).attempts, 2);
    // A success after two failures: tracked, never Not tracked.
    let c = claim(s, t(15)).unwrap();
    let out = finish(c, &result(Verdict::Accepted), t(16));
    assert!(!out.not_tracked);
    assert_eq!(out.attempts, 2);
    assert!(store.not_tracked(None).unwrap().is_empty());

    // A run the desk never finished stops blocking after the window; it is
    // marked abandoned then and counts at once (review P133-C4), and it can
    // no longer finish.
    let s2 = session(&store, "launch-2");
    let old = claim(s2, t(100)).unwrap();
    assert_eq!(claim(s2, t(100 + 29 * 60)), Err(ClaimRefusal::Running));
    let newer = claim(s2, t(100 + 31 * 60)).unwrap();
    let out = finish(newer, &failed(), t(100 + 32 * 60));
    assert_eq!((out.attempts, out.not_tracked), (2, false));
    assert!(
        store
            .finish_card_check(
                old,
                "{}",
                &failed(),
                OnPass::Nothing,
                &draft,
                t(100 + 33 * 60)
            )
            .is_err()
    );
    let last = claim(s2, t(100 + 34 * 60)).unwrap();
    let out = finish(last, &failed(), t(100 + 35 * 60));
    assert_eq!((out.attempts, out.not_tracked), (3, true));
    assert_eq!(store.not_tracked(None).unwrap().len(), 1);
    assert_eq!(
        claim(s2, t(100 + 36 * 60)).unwrap_err(),
        ClaimRefusal::NotTracked {
            reason: "the upstream apt_candidate could not be read (exit_100)".into()
        }
    );
}

/// Review P132-C6: the row shows an answer only about the card the record
/// has now; a rejected edit or a lost save race is never that answer.
#[test]
fn row_answer_matches_current_card() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let text = card("Demo daemon");
    let sha = ud_core::checker::card_sha256(&text);
    let key = attempt_key("demo-local", &text);
    let claim = |card_sha: &str, origin| {
        store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-local",
                    record_id: "demo-local-demo-daemon",
                    item_key: &key,
                    card_sha256: card_sha,
                    card: "",
                    enrolment_rev: None,
                    settings_sha256: SETTINGS,
                    origin,
                    authored_by: Author::Owner,
                },
                t(500),
            )
            .unwrap()
            .unwrap()
    };
    let accepted = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card: "",
                enrolment_rev: None,
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Assistant { session: s },
                authored_by: Author::Assistant,
            },
            t(500),
        )
        .unwrap()
        .unwrap();
    let rev = store
        .finish_card_check(
            accepted,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Add { record: &text },
            &text,
            t(501),
        )
        .unwrap()
        .catalog_rev
        .unwrap();
    // The saved card's canonical form is what the row is compared with.
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let current =
        ud_core::checker::card_sha256(&cat.record("demo-local-demo-daemon").unwrap().to_toml());
    assert_eq!(current, sha);
    assert_eq!(
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .unwrap()
            .id,
        accepted
    );

    // A rejected owner edit (another card) is newer but not the answer.
    let edited = text.replace("Demo daemon", "Demo daemon (edited)");
    let edited_sha = ud_core::checker::card_sha256(&edited);
    let rejected = claim(&edited_sha, CardCheckOrigin::Owner);
    store
        .finish_card_check(rejected, "{}", &failed(), OnPass::Nothing, &edited, t(502))
        .unwrap();
    assert_eq!(
        store
            .latest_card_check("demo-local-demo-daemon")
            .unwrap()
            .unwrap()
            .id,
        rejected
    );
    assert_eq!(
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .unwrap()
            .id,
        accepted
    );
    // A passing edit whose save lost a race is not the answer either.
    let lost = claim(&edited_sha, CardCheckOrigin::Owner);
    let stale = ud_core::catalog::Catalog::from_sources(
        &cat.to_sources(),
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&stale, ud_store::Actor::Owner, rev)
        .unwrap();
    assert!(
        store
            .finish_card_check(
                lost,
                "{}",
                &result(Verdict::Accepted),
                OnPass::Save {
                    catalog: &stale,
                    expected_rev: rev
                },
                &edited,
                t(503),
            )
            .is_err()
    );
    store
        .finish_card_check(
            lost,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Nothing,
            &edited,
            t(504),
        )
        .unwrap();
    assert_eq!(
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .unwrap()
            .id,
        accepted
    );
    assert!(
        store
            .card_answer("demo-local-demo-daemon", &edited_sha, None, SETTINGS)
            .unwrap()
            .is_none()
    );
    // A scheduled re-check of the current card is the answer.
    let sched = claim(&sha, CardCheckOrigin::Scheduled);
    store
        .finish_card_check(sched, "{}", &failed(), OnPass::Nothing, &text, t(505))
        .unwrap();
    assert_eq!(
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .unwrap()
            .id,
        sched
    );
}

fn claim_card(
    store: &Store,
    session: i64,
    card: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<i64, ClaimRefusal> {
    let key = attempt_key("demo-local", card);
    let sha = ud_core::checker::card_sha256(card);
    store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card,
                enrolment_rev: None,
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Assistant { session },
                authored_by: Author::Assistant,
            },
            at,
        )
        .unwrap()
}

/// Review P133-C4: claims spaced beyond the window are marked abandoned
/// at the next claim, durably; they count as attempts, and the item whose
/// last attempt was abandoned is Not tracked with that run's card.
#[test]
fn abandoned_claims_count_and_cannot_finish() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let drafts: Vec<String> = (0..4)
        .map(|n| {
            card(&format!("Demo daemon v{n}")).replace(
                &format!("demo-local-demo-daemon-v{n}"),
                "demo-local-demo-daemon",
            )
        })
        .collect();
    let step = 31 * 60;
    let a = claim_card(&store, s, &drafts[0], t(0)).unwrap();
    let b = claim_card(&store, s, &drafts[1], t(step)).unwrap();
    assert!(store.card_check(a).unwrap().unwrap().abandoned);
    let c = claim_card(&store, s, &drafts[2], t(2 * step)).unwrap();
    assert!(store.card_check(b).unwrap().unwrap().abandoned);
    // The fourth: three abandoned attempts; Not tracked with the last card.
    match claim_card(&store, s, &drafts[3], t(3 * step)) {
        Err(ClaimRefusal::NotTracked { reason }) => {
            assert!(reason.contains("interrupted"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    assert!(store.card_check(c).unwrap().unwrap().abandoned);
    let marked = store.not_tracked(None).unwrap();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].draft, drafts[2]);
    assert_eq!(marked[0].check_id, c);
    // An abandoned run cannot be finished, whatever its result.
    for id in [a, b, c] {
        assert!(
            store
                .finish_card_check(
                    id,
                    "{}",
                    &result(Verdict::Accepted),
                    OnPass::Nothing,
                    "",
                    t(4 * step)
                )
                .is_err()
        );
    }
}

/// Review P133-C4: a late success after three failures (one of them an
/// abandoned run) cannot save or contradict Not tracked.
#[test]
fn late_success_after_failures_is_refused() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let text = card("Demo daemon");
    let (rev0, _) = store.current_catalog().unwrap().unwrap();
    let late = claim_card(&store, s, &text, t(0)).unwrap();
    let step = 31 * 60;
    let b = claim_card(&store, s, &text, t(step)).unwrap();
    let out = store
        .finish_card_check(b, "{}", &failed(), OnPass::Nothing, &text, t(step + 1))
        .unwrap();
    assert_eq!((out.attempts, out.not_tracked), (2, false));
    let c = claim_card(&store, s, &text, t(step + 2)).unwrap();
    let out = store
        .finish_card_check(c, "{}", &failed(), OnPass::Nothing, &text, t(step + 3))
        .unwrap();
    assert_eq!((out.attempts, out.not_tracked), (3, true));
    let e = store
        .finish_card_check(
            late,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Add { record: &text },
            &text,
            t(step + 4),
        )
        .unwrap_err();
    assert!(e.to_string().contains("abandoned"), "{e}");
    assert_eq!(store.current_catalog().unwrap().unwrap().0, rev0);
    assert_eq!(store.not_tracked(None).unwrap().len(), 1);
    assert_eq!(store.card_check(late).unwrap().unwrap().state, "running");
}

/// Review P133-C5: an answer is shown only under the enrolment revision it
/// was checked under.
#[test]
fn answer_bound_to_enrolment_revision() {
    let (_d, store) = open_with_catalog();
    let text = card("Demo daemon");
    let sha = ud_core::checker::card_sha256(&text);
    let key = attempt_key("demo-local", &text);
    let id = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Scheduled,
                authored_by: Author::Assistant,
            },
            t(0),
        )
        .unwrap()
        .unwrap();
    store
        .finish_card_check(
            id,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Nothing,
            &text,
            t(1),
        )
        .unwrap();
    let run = store.card_check(id).unwrap().unwrap();
    assert_eq!(run.enrolment_rev, Some(1));
    assert!(
        store
            .card_answer("demo-local-demo-daemon", &sha, Some(1), SETTINGS)
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .card_answer("demo-local-demo-daemon", &sha, Some(2), SETTINGS)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .card_answered_elsewhere("demo-local-demo-daemon", &sha)
            .unwrap()
    );
}

/// A database with checker runs from migration 0029 upgrades through 0030
/// and 0031 keeping them; a finished run's card hash, card and enrolment
/// revision cannot be changed afterwards.
#[test]
fn populated_0029_upgrades_and_hashes_stay_fixed() {
    let dir = private_tempdir();
    drop(Store::open(dir.path()).unwrap());
    {
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        let v29 = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/migrations/0029_card_checks.sql"),
        )
        .unwrap();
        raw.execute_batch(
            "DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs; DROP TABLE trusted_wrapper; DROP TABLE host_request_keys; DROP TABLE card_not_tracked; DROP TABLE card_checks; \
             DROP TRIGGER host_enrolments_settings_immutable; \
             ALTER TABLE host_enrolments DROP COLUMN settings_sha256;",
        )
        .unwrap();
        raw.execute_batch(&v29).unwrap();
        raw.execute_batch(
            "INSERT INTO card_checks(id, host_id, record_id, item_key, origin, authored_by, state,
                                     checker_version, input_json, result_json, created_at,
                                     finished_at)
             VALUES (7, 'demo-local', 'demo-local-x', 'unidentified:demo-local', 'owner',
                     'owner', 'failed', 'checker-1', '{}', '{}', '2026-11-01T00:00:00Z',
                     '2026-11-01T00:00:01Z');
             PRAGMA user_version = 29;",
        )
        .unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let old = store.card_check(7).unwrap().unwrap();
    assert_eq!(old.state, "failed");
    assert_eq!(
        (old.card_sha256, old.enrolment_rev, old.abandoned),
        (None, None, false)
    );
    // A new run, finished, then tampered with directly.
    let text = card("Demo daemon");
    let sha = ud_core::checker::card_sha256(&text);
    let id = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: "unidentified:demo-local",
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(3),
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Owner,
                authored_by: Author::Owner,
            },
            t(0),
        )
        .unwrap()
        .unwrap();
    store
        .finish_card_check(id, "{}", &failed(), OnPass::Nothing, &text, t(1))
        .unwrap();
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    for set in [
        format!("card_sha256 = '{}'", "f".repeat(64)),
        "card = 'other'".to_owned(),
        "enrolment_rev = 4".to_owned(),
        "abandoned_at = '2026-11-01T00:00:00Z'".to_owned(),
    ] {
        let e = raw
            .execute(&format!("UPDATE card_checks SET {set} WHERE id = ?1"), [id])
            .unwrap_err();
        assert!(e.to_string().contains("immutable"), "{set}: {e}");
    }
    let e = raw
        .execute("UPDATE card_checks SET card_sha256 = 'x' WHERE id = 7", [])
        .unwrap_err();
    assert!(
        e.to_string().contains("immutable") || e.to_string().contains("CHECK"),
        "{e}"
    );
}

/// Review P134 (non-blocking): a running row's identity is fixed too: its
/// card, card hash, enrolment revision and settings hash cannot change
/// while it runs.
#[test]
fn running_rows_keep_their_identity() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let text = card("Demo daemon");
    let sha = ud_core::checker::card_sha256(&text);
    let id = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: "unidentified:demo-local",
                card_sha256: &sha,
                card: &text,
                enrolment_rev: Some(1),
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Owner,
                authored_by: Author::Owner,
            },
            t(0),
        )
        .unwrap()
        .unwrap();
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    for set in [
        format!("card_sha256 = '{}'", "f".repeat(64)),
        "card = 'other'".to_owned(),
        "enrolment_rev = 2".to_owned(),
        format!("settings_sha256 = '{}'", "e".repeat(64)),
    ] {
        let e = raw
            .execute(&format!("UPDATE card_checks SET {set} WHERE id = ?1"), [id])
            .unwrap_err();
        assert!(e.to_string().contains("immutable"), "{set}: {e}");
    }
    let state: String = raw
        .query_row("SELECT state FROM card_checks WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(state, "running");
}

/// Review P134-C4: an enrolment recorded under a host card keeps that
/// card's settings hash; a change of settings is a new revision; the
/// answer of a run needs the current settings.
#[test]
fn enrolment_keeps_host_settings() {
    use ud_core::enrolment::{
        Destination, EnrolledAccount, HostCapability, HostEnrolment, settings_sha256,
    };
    let (_d, store) = open_with_catalog();
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let host = cat.host("demo-remote").unwrap().clone();
    let ud_core::hosts::Transport::Ssh {
        host: name, port, ..
    } = &host.transport
    else {
        panic!("demo-remote is an SSH host");
    };
    let e = HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: name.argv_form(),
            port: *port,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: vec![EnrolledAccount {
            name: "update-desk".into(),
            dedicated: true,
            login_key_id: "key-1".into(),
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
    };
    let r1 = store.record_host_enrolment_for(&e, &host).unwrap();
    let got = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(
        got.settings_sha256.as_deref(),
        Some(settings_sha256(&host).as_str())
    );
    // The same settings again: the same revision.
    let mut later = e.clone();
    later.capability.observed_at = t(10);
    assert_eq!(store.record_host_enrolment_for(&later, &host).unwrap(), r1);
    // Another login account: a new revision.
    let mut other = host.clone();
    if let ud_core::hosts::Transport::Ssh { user, .. } = &mut other.transport {
        *user = "deploy2".into();
    }
    assert_ne!(settings_sha256(&other), settings_sha256(&host));
    later.capability.observed_at = t(20);
    assert_eq!(
        store.record_host_enrolment_for(&later, &other).unwrap(),
        r1 + 1
    );
    // Another host's card is refused.
    let local = cat.host("demo-local").unwrap().clone();
    assert!(store.record_host_enrolment_for(&later, &local).is_err());
}

// --- review P244 ----------------------------------------------------------------

/// P244-C5: an answer holds only under the host's denylist as it was when
/// the run was claimed. Tightening the owner's patterns makes it no answer
/// (the row is not selectable and a click refuses it) until a re-check;
/// putting the same patterns back makes it the answer again.
#[test]
fn p244_c5_a_tightened_denylist_retires_the_answer() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let text = card("Demo daemon");
    let sha = ud_core::checker::card_sha256(&text);
    let key = attempt_key("demo-local", &text);
    let id = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: &key,
                card_sha256: &sha,
                card: "",
                enrolment_rev: None,
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Assistant { session: s },
                authored_by: Author::Assistant,
            },
            t(500),
        )
        .unwrap()
        .unwrap();
    store
        .finish_card_check(
            id,
            "{}",
            &result(Verdict::Accepted),
            OnPass::Add { record: &text },
            &text,
            t(501),
        )
        .unwrap();
    let answer = |store: &Store| {
        store
            .card_answer("demo-local-demo-daemon", &sha, None, SETTINGS)
            .unwrap()
            .map(|r| r.id)
    };
    assert_eq!(answer(&store), Some(id));
    let set = |patterns: &[&str]| {
        store
            .set_discovery_host(&ud_store::DiscoveryHost {
                host_id: "demo-local".into(),
                enabled: true,
                roots: vec![],
                denylist: patterns.iter().map(|p| (*p).to_owned()).collect(),
            })
            .unwrap();
    };
    set(&["srv/tool"]);
    assert_eq!(answer(&store), None);
    set(&[]);
    assert_eq!(answer(&store), Some(id));

    // A run whose real stored input carries the owner's patterns: the same
    // patterns now keep it the answer; others, or none, do not.
    set(&["srv/tool"]);
    let mut input =
        ud_core::checker::CheckInput::new(&text, "demo-local", None, Author::Owner, vec![]);
    input.denylist = vec!["srv/tool".into()];
    let json = serde_json::to_string(&input).unwrap();
    let edited = text.replace("Demo daemon", "Demo daemon (owner)");
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let at = src
        .records
        .iter()
        .position(|r| r.contains("demo-local-demo-daemon"))
        .unwrap();
    src.records[at] = edited.clone();
    let edited_cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    let saved = ud_core::checker::card_sha256(
        &edited_cat
            .record("demo-local-demo-daemon")
            .unwrap()
            .to_toml(),
    );
    let owner = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: "demo-local",
                record_id: "demo-local-demo-daemon",
                item_key: &key,
                card_sha256: &saved,
                card: &edited,
                enrolment_rev: None,
                settings_sha256: SETTINGS,
                origin: CardCheckOrigin::Owner,
                authored_by: Author::Owner,
            },
            t(600),
        )
        .unwrap()
        .unwrap();
    store
        .finish_card_check(
            owner,
            &json,
            &result(Verdict::Accepted),
            OnPass::Save {
                catalog: &edited_cat,
                expected_rev: rev,
            },
            &edited,
            t(601),
        )
        .unwrap();
    let owner_answer = |store: &Store| {
        store
            .card_answer("demo-local-demo-daemon", &saved, None, SETTINGS)
            .unwrap()
            .map(|r| r.id)
    };
    assert_eq!(owner_answer(&store), Some(owner));
    set(&["srv/other"]);
    assert_eq!(owner_answer(&store), None);
    set(&[]);
    assert_eq!(owner_answer(&store), None);
    set(&["SRV/tool/"]);
    // The owner's patterns compare as the matcher normalises them.
    assert_eq!(owner_answer(&store), Some(owner));
}

/// P244-C6: one rule for running claims, abandonment and the count: the
/// identity key or the record id. Four cards with one name and four
/// identities, claimed together: one runs; the others are refused as
/// running. A run left past the window is abandoned by the next claim of
/// the same name under another identity, and counts.
#[test]
fn p244_c6_concurrent_identities_share_one_limit() {
    let (_d, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let claim = |key: &str, at| {
        claim_run(
            &store,
            "demo-local-tool",
            key,
            CardCheckOrigin::Assistant { session: s },
            Author::Assistant,
            at,
        )
        .unwrap()
    };
    let first = claim("k1", t(100)).unwrap();
    for key in ["k2", "k3", "k4"] {
        assert_eq!(claim(key, t(101)), Err(ClaimRefusal::Running), "{key}");
    }
    // Past the running window, another identity abandons the first run.
    let later = t(100) + chrono::Duration::minutes(31);
    let second = claim("k2", later).unwrap();
    assert!(store.card_check(first).unwrap().unwrap().abandoned);
    store
        .finish_card_check(second, "{}", &failed(), OnPass::Nothing, "", later)
        .unwrap();
    let third = claim("k3", later).unwrap();
    let out = store
        .finish_card_check(third, "{}", &failed(), OnPass::Nothing, "", later)
        .unwrap();
    // The abandoned run and two failures: the name's three attempts.
    assert_eq!(out.attempts, 3);
    assert!(out.not_tracked);
    assert!(matches!(
        claim("k4", later),
        Err(ClaimRefusal::NotTracked { .. })
    ));
}

/// Review P248-C2: a *Not tracked* reason an assistant card's check saved
/// under a checker before the provenance rule (here `checker-9`, whose
/// step 5 repeated the value read) is kept, and given back masked by its
/// originating check, as every surface shows it.
#[test]
fn p248_c2_an_old_not_tracked_reason_is_masked() {
    const MARKER: &str = "zq248-old-value";
    let (dir, store) = open_with_catalog();
    let s = session(&store, "launch-1");
    let old = |id: i64| {
        rusqlite::Connection::open(dir.path().join("desk.db"))
            .unwrap()
            .execute(
                "UPDATE card_checks SET checker_version = 'checker-9' WHERE id = ?1",
                [id],
            )
            .unwrap();
    };
    let reason = format!("the installed version {MARKER:?} does not parse under semver");
    let mut last = None;
    for n in 0..3 {
        let id = claim_run(
            &store,
            "demo-local-tool",
            &format!("k{n}"),
            CardCheckOrigin::Assistant { session: s },
            Author::Assistant,
            t(100 + n),
        )
        .unwrap()
        .unwrap();
        old(id);
        let out = store
            .finish_card_check(
                id,
                "{}",
                &result(Verdict::Failed {
                    step: 5,
                    class: "installed_unparsed".into(),
                    reason: reason.clone(),
                }),
                OnPass::Nothing,
                "",
                t(100 + n),
            )
            .unwrap();
        last = Some(out);
    }
    assert!(last.unwrap().not_tracked);
    let rows = store.not_tracked(None).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].reason.contains(MARKER), "the stored row is kept");
    assert!(!store.check_shown(rows[0].check_id).unwrap());
    match claim_run(
        &store,
        "demo-local-tool",
        "k9",
        CardCheckOrigin::Assistant { session: s },
        Author::Assistant,
        t(200),
    )
    .unwrap()
    {
        Err(ClaimRefusal::NotTracked { reason }) => {
            assert_eq!(reason, ud_core::checker::MASKED_INSTALLED);
        }
        other => panic!("{other:?}"),
    }
}

/// Reviews P304-C2 to C5, the checker's path: an installed reading's
/// durable class is written by the store in the observation's own
/// transaction. A reading acquired through a declared wrapperless host's
/// transport login keeps the policy revision fixed when it was acquired,
/// though the policy changed before it was stored (C3); a desk-side
/// reading on that host gets none (C5); a stored reading whose source is
/// not stated is dropped and the check saved as refused, so no policy at
/// storage time ever decides a class; a local reading gets none; and when
/// the class cannot be written, the observation is not stored either (C2).
#[test]
fn checker_readings_are_classified_in_their_own_transaction() {
    use ud_core::evidence::ReadingSource;
    let (d, store) = open_with_catalog();
    add_v2_cards(&store);
    // Revisions as a declared host's policy had them: the second came
    // after the reading was acquired, before it was stored.
    let (first, second) = (1, 2);
    let installed = |run: i64| {
        store
            .card_check(run)
            .unwrap()
            .unwrap()
            .installed_obs
            .unwrap()
    };
    let (run, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(ReadingSource::Transport {
            wrapperless_policy_rev: Some(first),
        }),
        Some(ReadingSource::Desk),
        t(10),
    );
    done.unwrap();
    let class = store.transport_evidence(installed(run)).unwrap().unwrap();
    assert_eq!(class.policy_rev, first, "the acquisition's revision");
    // A desk-side reading on the same host: no class.
    let (run, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(ReadingSource::Desk),
        Some(ReadingSource::Desk),
        t(20),
    );
    done.unwrap();
    assert_eq!(store.transport_evidence(installed(run)).unwrap(), None);
    // A stored reading whose source is not stated (review P304): the check
    // is still saved, as refused with the reason, and the reading is
    // dropped; no policy at storage time stands in for the source.
    let (run, done) =
        card_run_sourced(&store, "demo-agent", None, Some(ReadingSource::Desk), t(30));
    done.unwrap();
    let saved = store.card_check(run).unwrap().unwrap();
    assert_eq!(saved.state, "failed");
    assert_eq!(
        saved.class.as_deref(),
        Some(ud_core::checker::class::READING_SOURCE_UNKNOWN)
    );
    assert!(saved.reason.as_deref().unwrap().contains("dropped"));
    assert_eq!(saved.installed_obs, None, "the reading is dropped");
    assert!(
        !saved
            .input_json
            .as_deref()
            .unwrap()
            .contains("\"installed\":"),
        "and gone from the stored input"
    );
    // A reading on the desk's own machine: none.
    let (run, done) = card_run_sourced(
        &store,
        "demo-daemon",
        Some(ReadingSource::Desk),
        Some(ReadingSource::Desk),
        t(40),
    );
    done.unwrap();
    assert_eq!(store.transport_evidence(installed(run)).unwrap(), None);
    // C2: the class's write fails, so the observation is not stored.
    let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    let count = |raw: &rusqlite::Connection| -> i64 {
        raw.query_row("SELECT count(*) FROM observations", [], |r| r.get(0))
            .unwrap()
    };
    let before = count(&raw);
    raw.execute_batch(
        "CREATE TRIGGER fail_class BEFORE INSERT ON observation_evidence
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .unwrap();
    let (_, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(ReadingSource::Transport {
            wrapperless_policy_rev: Some(second),
        }),
        Some(ReadingSource::Desk),
        t(50),
    );
    assert!(done.is_err());
    assert_eq!(count(&raw), before, "no observation without its class");
    // A desk-side reading needs no class and is stored.
    let (_, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(ReadingSource::Desk),
        Some(ReadingSource::Desk),
        t(60),
    );
    done.unwrap();
    assert!(count(&raw) > before);
}

/// Review P305-C1: an upstream reading is classified by its own reader's
/// source, as an installed one is. An `apt_candidate` upstream read through
/// a declared wrapperless host's login keeps the revision fixed when it was
/// acquired, though the policy changed before it was stored, while a
/// desk-side upstream fetch on the same host gets no class; an upstream
/// reading stored without its source is dropped and the check saved as
/// refused.
#[test]
fn upstream_readings_are_classified_by_their_own_source() {
    use ud_core::evidence::ReadingSource;
    let (_d, store) = open_with_catalog();
    add_v2_cards(&store);
    let (first, second) = (1, 2);
    let run_of = |run: i64| store.card_check(run).unwrap().unwrap();
    // apt-cache policy through the login, acquired under `first`.
    let through_login = ReadingSource::Transport {
        wrapperless_policy_rev: Some(first),
    };
    let (run, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(through_login),
        Some(through_login),
        t(10),
    );
    done.unwrap();
    let up = run_of(run).upstream_obs.unwrap();
    assert_eq!(
        store.transport_evidence(up).unwrap().map(|c| c.policy_rev),
        Some(first),
        "the acquisition's revision, not {second}"
    );
    // A desk-side upstream fetch on the same host: no class.
    let (run, done) = card_run_sourced(
        &store,
        "demo-agent",
        Some(through_login),
        Some(ReadingSource::Desk),
        t(20),
    );
    done.unwrap();
    let saved = run_of(run);
    assert_eq!(
        store
            .transport_evidence(saved.upstream_obs.unwrap())
            .unwrap(),
        None
    );
    assert!(
        store
            .transport_evidence(saved.installed_obs.unwrap())
            .unwrap()
            .is_some()
    );
    // An upstream reading stored without its source: dropped, the check
    // saved as refused, the installed reading kept.
    let (run, done) = card_run_sourced(&store, "demo-agent", Some(through_login), None, t(30));
    done.unwrap();
    let saved = run_of(run);
    assert_eq!(saved.state, "failed");
    assert_eq!(
        saved.class.as_deref(),
        Some(ud_core::checker::class::READING_SOURCE_UNKNOWN)
    );
    assert_eq!(saved.upstream_obs, None);
}

/// PLAN Task 33 Batch 3 (migration 0048): a checker run may end at step 8,
/// failed (a check that fails now) or monitor only (one whose read was
/// unavailable, a command check awaiting approval); the row names step 8.
#[test]
fn a_run_ending_at_step_8_is_stored_at_step_8() {
    use ud_core::checker::{STEPS, StepOutcome, StepResult};
    let f = click_fixture();
    let s = &f.store;
    let result = |outcome: StepOutcome, verdict: Verdict| CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict,
        steps: (1..=8u8)
            .map(|n| StepResult {
                step: n,
                name: STEPS[usize::from(n - 1)].into(),
                outcome: if n == 8 {
                    outcome.clone()
                } else {
                    StepOutcome::Pass
                },
                checks: Vec::new(),
            })
            .collect(),
    };
    let (class, reason) = ("check_unavailable", "the process check was not read");
    let id = card_run_with(
        s,
        "demo-daemon",
        Some(1),
        None,
        None,
        &result(
            StepOutcome::MonitorOnly {
                class: class.into(),
                reason: reason.into(),
            },
            Verdict::MonitorOnly {
                class: class.into(),
                reason: reason.into(),
            },
        ),
        None,
        t(5),
    );
    let run = s.card_check(id).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.step, run.class.as_deref()),
        ("monitor_only", Some(8), Some(class))
    );
    let (class, reason) = ("check_fails", "no process of the host runs /usr/sbin/demo");
    let id = card_run_with(
        s,
        "demo-daemon",
        Some(1),
        None,
        None,
        &result(
            StepOutcome::Fail {
                class: class.into(),
                reason: reason.into(),
            },
            Verdict::Failed {
                step: 8,
                class: class.into(),
                reason: reason.into(),
            },
        ),
        None,
        t(6),
    );
    let run = s.card_check(id).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.step, run.class.as_deref()),
        ("failed", Some(8), Some(class))
    );
}

/// Migration 0048 rebuilds `card_checks` (and `card_not_tracked`, which
/// refers to it) with their rows and triggers, from a schema-47 database.
#[test]
fn migration_0048_keeps_checker_runs_and_not_tracked_marks() {
    let f = click_fixture();
    let before: i64 = {
        let c = rusqlite::Connection::open(f.dir.path().join("desk.db")).unwrap();
        c.query_row("SELECT count(*) FROM card_checks", [], |r| r.get(0))
            .unwrap()
    };
    assert!(before > 0);
    let dir = f.dir;
    drop(f.store);
    {
        // Back to schema 47's `card_checks` (steps 1 to 7).
        let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'card_checks'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.contains("BETWEEN 1 AND 8"), "{sql}");
        c.execute_batch(&format!(
            "DROP TABLE click_item_system; DROP TABLE system_vectors;
             PRAGMA writable_schema = ON;
             UPDATE sqlite_master SET sql = '{}' WHERE name = 'card_checks';
             PRAGMA writable_schema = OFF;
             PRAGMA user_version = 47;",
            sql.replace("BETWEEN 1 AND 8", "BETWEEN 1 AND 7")
                .replace('\'', "''")
        ))
        .unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    let after: i64 = c
        .query_row("SELECT count(*) FROM card_checks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before);
    let sql: String = c
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'card_checks'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.contains("BETWEEN 1 AND 8"), "{sql}");
    let version: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 67);
    // The triggers came back: a finished run is still immutable.
    assert!(
        c.execute(
            "UPDATE card_checks SET reason = 'x' WHERE state <> 'running'",
            []
        )
        .is_err()
    );
    drop(store);
}
