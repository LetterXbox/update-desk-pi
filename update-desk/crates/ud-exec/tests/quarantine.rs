//! proc/sqlite: quarantined resources, advisory checks and owner lifts
//! (DESIGN 5.2; PLAN Task 11, part 2).

mod common;

use std::time::Duration;

use chrono::Duration as CDuration;
use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, LocalTransport, TransportError};
use ud_core::templates::ProbeRegistry;
use ud_exec::{check_quiescence, lift_quarantine, run_batch};
use ud_store::{Advisory, LiftError, Store};

/// A batch whose only step was lost mid-run: its `demo-local/npm_global`
/// hold is quarantined (generation `n` for the n-th time). Returns
/// `(batch, hold_id, generation)`.
fn quarantined(store: &Store, d: &std::path::Path, name: &str) -> (String, i64, i64) {
    quarantined_on(store, d, name, "demo-local/npm_global")
}

fn quarantined_on(
    store: &Store,
    d: &std::path::Path,
    name: &str,
    resource: &str,
) -> (String, i64, i64) {
    let tool = Tool::new(d, name, "1.0.0", "");
    let art = d.join(format!("{name}.v1.tgz"));
    let i = with_artifact(
        item(
            name,
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        ),
        &art,
        b"artifact",
    );
    let b = approve(store, vec![i], t0(), 24);
    store
        .claim_with_resources(
            &b,
            "i1",
            "c",
            t0() + CDuration::hours(1),
            &[resource.to_owned()],
            t0(),
        )
        .unwrap();
    store
        .transition(&b, "i1", "claimed", "ready", None, t0())
        .unwrap();
    dispatch_at_t0(store, &b, "i1", "c", resource, "i1.s1").unwrap();
    store
        .mark_uncertain(&b, "i1", "connection lost", t0())
        .unwrap();
    let h = store
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.batch_id == b)
        .unwrap();
    assert_eq!(h.state, "quarantined");
    (b, h.hold_id, h.quarantine_gen.unwrap())
}

fn open(d: &std::path::Path) -> Store {
    reopen(&d.join("state"))
}

#[tokio::test]
async fn surviving_child_without_artifact_argument_not_called_quiescent() {
    let d = private_tempdir();
    let store = open(d.path());
    let (b, hold, generation) = quarantined(&store, d.path(), "a");
    let snap = store.load_snapshot(&b).unwrap().unwrap().0;
    let path = snap.items[0]
        .target
        .artifact
        .as_ref()
        .unwrap()
        .local_path
        .clone();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let c = ctx(&store, &LocalTransport, &fetch, &*at);
    let reg = ProbeRegistry::builtin();
    // The installer's surviving child no longer carries the artifact path:
    // the advisory sees no holder, which is not proof of anything.
    let mut survivor = std::process::Command::new("sleep")
        .arg("5")
        .spawn()
        .unwrap();
    let (o, detail) = check_quiescence(&c, &reg, hold, generation).await.unwrap();
    assert_eq!(o, Advisory::NoHolderSeen, "{detail}");
    for word in ["quiescent", "verified", "finished", "safe"] {
        assert!(!detail.to_lowercase().contains(word), "{detail}");
    }
    assert_eq!(
        store.hold(hold).unwrap().unwrap().state,
        "quarantined",
        "nothing lifts it"
    );
    // A process that does carry the path is seen.
    let mut holder = std::process::Command::new("sh")
        .args(["-c", "sleep 5", "installer"])
        .arg(&path)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let (o, _) = check_quiescence(&c, &reg, hold, generation).await.unwrap();
    assert_eq!(o, Advisory::Busy);
    holder.kill().unwrap();
    survivor.kill().unwrap();
    let _ = (holder.wait(), survivor.wait());
    let ev = store.item_events(&b).unwrap();
    assert!(ev.iter().filter(|e| e.2 == "quiescence").count() == 2);
}

#[tokio::test]
async fn advisory_classification_never_turns_errors_into_no_holder() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let reg = ProbeRegistry::builtin();
    for (answer, want) in [
        (Ok(Some(0)), Advisory::Busy),
        (Ok(Some(1)), Advisory::NoHolderSeen),
        (Ok(Some(2)), Advisory::Inconclusive),
        (Ok(None), Advisory::Inconclusive),
        (Err(TransportError::NotFound), Advisory::Inconclusive),
        (Err(TransportError::Timeout), Advisory::Inconclusive),
    ] {
        let fake = FakeTransport::new(move |_, argv| {
            assert_eq!(argv[0], "pgrep");
            assert_eq!(&argv[1..3], ["-f", "--"]);
            // The artifact path is escaped for an extended regex.
            assert!(argv[3].contains("\\.v1\\.tgz"), "{argv:?}");
            answer.clone().map(|code| CmdOutput {
                code,
                stdout: String::new(),
                stderr: String::new(),
                program_path: None,
            })
        });
        let c = ctx(&store, &fake, &fetch, &*at);
        let (o, _) = check_quiescence(&c, &reg, hold, generation).await.unwrap();
        assert_eq!(o, want);
    }
}

#[tokio::test]
async fn busy_advisory_blocks_lift() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    store
        .record_quiescence(
            hold,
            generation,
            Advisory::Busy,
            "a process still matches",
            t0(),
        )
        .unwrap();
    assert!(matches!(
        store.lift_quarantine(hold, generation, t0()),
        Err(LiftError::LatestAdvisoryBusy)
    ));
    // A later check that sees no holder allows the attested lift.
    store
        .record_quiescence(hold, generation, Advisory::NoHolderSeen, "none seen", t0())
        .unwrap();
    store.lift_quarantine(hold, generation, t0()).unwrap();
    assert!(store.hold(hold).unwrap().is_none(), "released");
}

#[tokio::test]
async fn inconclusive_advisory_allows_attested_lift_only() {
    let d = private_tempdir();
    let store = open(d.path());
    let (b, hold, generation) = quarantined(&store, d.path(), "a");
    store
        .record_quiescence(
            hold,
            generation,
            Advisory::Inconclusive,
            "could not run",
            t0(),
        )
        .unwrap();
    // Nothing but the owner's lift releases it.
    assert_eq!(store.hold(hold).unwrap().unwrap().state, "quarantined");
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let c = ctx(&store, &LocalTransport, &fetch, &*at);
    lift_quarantine(&c, hold, generation).unwrap();
    assert_eq!(
        store.lift_claims(hold).unwrap(),
        [(
            Some("inconclusive".to_owned()),
            ud_store::LIFT_ATTESTATION.to_owned()
        )]
    );
    let ev = store.item_events(&b).unwrap();
    let lift = ev.iter().find(|e| e.2 == "lift").unwrap();
    assert!(lift.3.starts_with("owner claim:"), "{lift:?}");
    // The item still needs the owner's decision.
    assert_eq!(store.batch_items(&b).unwrap()[0].state, "uncertain");
    // Lifting again: not quarantined any more.
    assert!(matches!(
        store.lift_quarantine(hold, generation, t0()),
        Err(LiftError::NotQuarantined)
    ));
}

#[tokio::test]
async fn stale_lift_after_new_quarantine_rejected() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold1, gen1) = quarantined(&store, d.path(), "a");
    store.lift_quarantine(hold1, gen1, t0()).unwrap();
    // The resource is used and quarantined again: a new hold, generation 2.
    let (_, hold2, gen2) = quarantined(&store, d.path(), "c");
    assert!(hold2 > hold1, "hold ids are never reused");
    assert_eq!((gen1, gen2), (1, 2));
    // A request built from the old page refers to generation 1.
    assert!(matches!(
        store.lift_quarantine(hold1, gen1, t0()),
        Err(LiftError::NotQuarantined)
    ));
    assert!(matches!(
        store.lift_quarantine(hold2, gen1, t0()),
        Err(LiftError::StaleGeneration {
            requested: 1,
            current: 2
        })
    ));
    assert!(matches!(
        store.record_quiescence(hold2, gen1, Advisory::NoHolderSeen, "x", t0()),
        Err(LiftError::StaleGeneration { .. })
    ));
    assert_eq!(
        store.hold(hold2).unwrap().unwrap().state,
        "quarantined",
        "untouched"
    );
}

#[tokio::test]
async fn hold_ids_never_reused_and_generation_survives_restart() {
    let d = private_tempdir();
    let (hold1, gen1) = {
        let store = open(d.path());
        let (_, h, g) = quarantined(&store, d.path(), "a");
        store.lift_quarantine(h, g, t0()).unwrap();
        (h, g)
    };
    let store = open(d.path());
    let (_, hold2, gen2) = quarantined(&store, d.path(), "c");
    assert!(hold2 > hold1 && gen2 == gen1 + 1);
    drop(store);
    let store = open(d.path());
    assert!(store.lift_quarantine(hold1, gen1, t0()).is_err());
    assert!(store.lift_quarantine(hold2, gen1, t0()).is_err());
    store.lift_quarantine(hold2, gen2, t0()).unwrap();
}

#[tokio::test]
async fn advisory_for_a_released_hold_refused() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    store.lift_quarantine(hold, generation, t0()).unwrap();
    assert!(matches!(
        store.record_quiescence(hold, generation, Advisory::Busy, "x", t0()),
        Err(LiftError::NotQuarantined)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn waiting_batch_proceeds_after_the_lift() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    let c_tool = Tool::new(d.path(), "c", "1.0.0", "");
    let b2 = approve(
        &store,
        vec![item(
            "c",
            &c_tool,
            "1.0.0",
            "1.1.0",
            vec![vec![c_tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let s2 = store.connection().unwrap();
    let lift = async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        s2.lift_quarantine(hold, generation, t0()).unwrap();
    };
    let c = ctx(&store, &LocalTransport, &fetch, &*at);
    let (r, ()) = tokio::join!(run_batch(&c, &b2), lift);
    assert_eq!(r.unwrap().state, "completed");
    assert_eq!(c_tool.log_lines(), 1);
}

#[tokio::test]
async fn advisory_over_ssh_or_without_entry_is_inconclusive() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let fake = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let c = ctx(&store, &fake, &fetch, &*at);
    // A registry without an npm_global entry.
    let empty = ProbeRegistry::from_toml("rev = 9\\n")
        .unwrap_or_else(|_| ProbeRegistry::from_toml("rev = 9").unwrap());
    let (o, detail) = check_quiescence(&c, &empty, hold, generation)
        .await
        .unwrap();
    assert_eq!(o, Advisory::Inconclusive);
    assert!(detail.contains("no advisory check"), "{detail}");
}

#[tokio::test]
async fn a_lift_releases_that_one_hold_only() {
    let d = private_tempdir();
    let store = open(d.path());
    let (_, a, ga) = quarantined_on(&store, d.path(), "a", "demo-local/npm_global");
    let (_, c, gc) = quarantined_on(&store, d.path(), "c", "demo-local/dpkg");
    store.lift_quarantine(a, ga, t0()).unwrap();
    assert!(store.hold(a).unwrap().is_none());
    let other = store.hold(c).unwrap().unwrap();
    assert_eq!(
        (other.state.as_str(), other.quarantine_gen),
        ("quarantined", Some(gc))
    );
}

/// Review P25-C3: the advisory's detail is redacted both where it is stored
/// and where it is returned (to the web response).
#[tokio::test]
async fn advisory_detail_is_redacted_stored_and_returned() {
    const SECRET: &str = "synthetic-quiescence-secret";
    let d = private_tempdir();
    let store = open(d.path());
    let (_, hold, generation) = quarantined(&store, d.path(), "a");
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let fake = FakeTransport::new(|_, _| Err(TransportError::Connect(SECRET.into())));
    let r = ud_core::redact::Redactor::new(at.clone());
    r.add(ud_core::redact::SecretMatcher::new(SECRET));
    let redact = move |x: &str| r.redact(x);
    let mut c = ctx(&store, &fake, &fetch, &*at);
    c.redact = &redact;
    let (_, detail) = check_quiescence(&c, &ProbeRegistry::builtin(), hold, generation)
        .await
        .unwrap();
    assert!(
        !detail.contains(SECRET) && detail.contains("[REDACTED]"),
        "{detail}"
    );
    let raw = rusqlite::Connection::open(d.path().join("state/desk.db")).unwrap();
    let stored: String = raw
        .query_row("SELECT detail FROM quiescence_checks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, detail);
}
