//! proc/sqlite: the executor state machine (DESIGN 5.2, 5.4; PLAN Task 11).

mod common;

use std::sync::Arc;

use chrono::Duration;
use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, LocalTransport, TransportError};
use ud_core::clock::Clock;
use ud_core::evidence::Axis;
use ud_exec::{ExecError, recover, request_stop, run_batch};
use ud_store::Store;

fn open(dir: &std::path::Path) -> Store {
    reopen(&dir.join("state"))
}

fn state(store: &Store, batch: &str) -> (String, Vec<(String, String, Option<String>)>) {
    (
        store.batch_state(batch).unwrap().unwrap(),
        store
            .batch_items(batch)
            .unwrap()
            .into_iter()
            .map(|i| (i.item_id, i.state, i.detail))
            .collect(),
    )
}

/// A host that records every command and runs none.
fn refusing_host() -> FakeTransport {
    FakeTransport::new(|_, _| Err(TransportError::NotFound))
}

fn npm_batch(store: &Store, tool: &Tool, record: &str) -> String {
    approve(
        store,
        vec![item(
            record,
            tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    )
}

/// An approved batch holding the version-1
/// `npm_global_install`, stored before it stopped being approvable, sends
/// nothing when it starts: no probe and no step. Its item ends *not
/// started* with the reason, and no hold is taken.
#[tokio::test]
async fn a_stored_version1_npm_step_is_refused_at_start() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = npm_batch(&store, &tool, "a");
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let host = refusing_host();
    let out = run_batch(&ctx(&store, &host, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items, [("i1".to_owned(), "not_started".to_owned())]);
    let it = &store.batch_items(&b).unwrap()[0];
    assert!(
        it.detail
            .as_deref()
            .is_some_and(|d| d.contains(ud_core::readiness::NPM_V1_REFUSAL)),
        "{it:?}"
    );
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert_eq!(tool.log_lines(), 0);
    assert_eq!(store.dispatch_count(&b, "i1.s1").unwrap(), 0);
    assert!(store.active_holds().unwrap().is_empty());
}

/// Startup recovery of a version-1 npm item caught
/// mid-step or mid-verification, from before the refusal, reads nothing
/// through its frozen probe (which runs npm as the desk's own account).
#[tokio::test]
async fn recovery_reads_nothing_for_a_version1_npm_item() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let claim = |b: &str| {
        store
            .claim_with_resources(
                b,
                "i1",
                "claim-x",
                t0() + Duration::hours(1),
                &["demo-local/npm_global".into()],
                t0(),
            )
            .unwrap();
    };
    let dispatched = npm_batch(&store, &tool, "a");
    claim(&dispatched);
    assert!(
        store
            .transition(&dispatched, "i1", "claimed", "ready", None, t0())
            .unwrap()
    );
    dispatch_at_t0(
        &store,
        &dispatched,
        "i1",
        "claim-x",
        "demo-local/npm_global",
        "i1.s1",
    )
    .unwrap();
    let tool_b = Tool::new(d.path(), "b", "1.0.0", "");
    let verifying = npm_batch(&store, &tool_b, "b");
    assert!(
        store
            .transition(&verifying, "i1", "pending", "verifying", None, t0())
            .unwrap()
    );
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let host = refusing_host();
    let mut r = recover(&ctx(&store, &host, &fetch, &*at)).await.unwrap();
    r.sort();
    let mut want = vec![
        (
            dispatched.clone(),
            "i1".to_owned(),
            "needs_decision".to_owned(),
        ),
        (
            verifying.clone(),
            "i1".to_owned(),
            "verify_unavailable".to_owned(),
        ),
    ];
    want.sort();
    assert_eq!(r, want);
    for b in [&dispatched, &verifying] {
        let it = &store.batch_items(b).unwrap()[0];
        assert!(
            it.detail
                .as_deref()
                .is_some_and(|d| d.contains("verification was not read")),
            "{it:?}"
        );
    }
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn happy_path_runs_step_and_verifies_independently() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let at = clock_at(t0());
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.state, "completed", "{:?}", state(&store, &b));
    assert_eq!(
        out.items,
        [("i1".to_owned(), "verified_installed".to_owned())]
    );
    assert_eq!(tool.log_lines(), 1);
    assert_eq!(store.dispatch_count(&b, "i1.s1").unwrap(), 1);
    // Verification is an observation from an independent probe, published
    // as installed evidence, never the step's exit code.
    let o = store.published("a", Axis::Installed).unwrap();
    assert!(o.is_none() || o.unwrap().obs.parsed_version.as_deref() == Some("1.1.0"));
    let events = store.item_events(&b).unwrap();
    let v = events.iter().find(|e| e.2 == "verified_installed").unwrap();
    assert!(
        v.3.contains("observed version 1.1.0") && v.3.contains("expected 1.1.0"),
        "{v:?}"
    );
    assert!(store.active_holds().unwrap().is_empty(), "holds released");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn verified_only_from_independent_probe() {
    // The installer exits 0 but changes nothing: a mismatch, not success.
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "exit 0");
    let at = clock_at(t0());
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "verify_mismatch");
    assert_eq!(out.state, "failed", "never completed");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn installed_newer_than_target_is_mismatch() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(
        d.path(),
        "a",
        "1.0.0",
        "echo 1.2.0 > \"$(dirname \"$0\")/../version-a\"; exit 0",
    );
    let at = clock_at(t0());
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(tool.version(), "1.2.0");
    assert_eq!(out.items[0].1, "verify_mismatch");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn runs_exact_frozen_argv_and_env() {
    let d = private_tempdir();
    let store = open(d.path());
    let envfile = d.path().join("env");
    let tool = Tool::new(
        d.path(),
        "a",
        "1.0.0",
        &format!(
            "env > {}; printf '%s\\n' \"$@\" > {}.args",
            envfile.display(),
            envfile.display()
        ),
    );
    let at = clock_at(t0());
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![
                tool.install(),
                "1.1.0".into(),
                "two words".into(),
                "$HOME;x".into(),
            ]],
        )],
        t0(),
        24,
    );
    let fetch = FixtureFetch::new();
    run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    let env = std::fs::read_to_string(&envfile).unwrap();
    assert!(env.contains("PATH=/usr/local/bin:/usr/bin:/bin\n"), "{env}");
    assert!(
        env.contains("LANG=C.UTF-8\n") && env.contains("HOME=/nonexistent-home\n"),
        "{env}"
    );
    for leaked in ["USER=", "CARGO", "RUST", "SSH_"] {
        assert!(
            !env.lines().any(|l| l.starts_with(leaked)),
            "{leaked} leaked: {env}"
        );
    }
    let args = std::fs::read_to_string(format!("{}.args", envfile.display())).unwrap();
    assert_eq!(args, "1.1.0\ntwo words\n$HOME;x\n");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn catalog_and_host_edit_after_approval_ignored() {
    use ud_core::catalog::{Catalog, CatalogSources};
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    // After approval the catalog changes completely: other host, no records.
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: "[[host]]\nid = \"elsewhere\"\nname = \"Elsewhere\"\ntransport = \"ssh\"\nuser = \"x\"\nhost = \"elsewhere.example\"\n".into(),
            records: Vec::new(),
        },
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.state, "completed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn concurrent_run_batch_claims_once() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "sleep 0.2");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let s2 = store.connection().unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let c1 = ctx(&store, &LocalTransport, &fetch, &*at);
    let c2 = ctx(&s2, &LocalTransport, &fetch, &*at);
    let (r1, r2) = tokio::join!(run_batch(&c1, &b), run_batch(&c2, &b),);
    assert!(r1.is_ok() != r2.is_ok(), "exactly one runs: {r1:?} {r2:?}");
    assert!(matches!(
        r1.err().or(r2.err()),
        Some(ExecError::NotApproved(_))
    ));
    assert_eq!(tool.log_lines(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn conflicting_batches_serialize_on_resource() {
    let d = private_tempdir();
    let store = open(d.path());
    let span = d.path().join("spans");
    let body = format!(
        "echo start >> {0}; sleep 0.3; echo end >> {0}",
        span.display()
    );
    let a = Tool::new(d.path(), "a", "1.0.0", &body);
    let c = Tool::new(d.path(), "c", "1.0.0", &body);
    let b1 = approve(
        &store,
        vec![item(
            "a",
            &a,
            "1.0.0",
            "1.1.0",
            vec![vec![a.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let b2 = approve(
        &store,
        vec![item(
            "c",
            &c,
            "1.0.0",
            "1.1.0",
            vec![vec![c.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let s2 = store.connection().unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let c1 = ctx(&store, &LocalTransport, &fetch, &*at);
    let c2 = ctx(&s2, &LocalTransport, &fetch, &*at);
    let (r1, r2) = tokio::join!(run_batch(&c1, &b1), run_batch(&c2, &b2),);
    assert_eq!(r1.unwrap().state, "completed");
    assert_eq!(r2.unwrap().state, "completed");
    let spans = std::fs::read_to_string(&span).unwrap();
    assert_eq!(
        spans, "start\nend\nstart\nend\n",
        "the npm_global resource serialized them"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn expiry_during_resource_wait_not_dispatched() {
    let d = private_tempdir();
    let store = open(d.path());
    let a = Tool::new(d.path(), "a", "1.0.0", "");
    let c = Tool::new(d.path(), "c", "1.0.0", "");
    let b1 = approve(
        &store,
        vec![item(
            "a",
            &a,
            "1.0.0",
            "1.1.0",
            vec![vec![a.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let b2 = approve(
        &store,
        vec![item(
            "c",
            &c,
            "1.0.0",
            "1.1.0",
            vec![vec![c.install(), "1.1.0".into()]],
        )],
        t0(),
        1,
    );
    // Batch 1's item holds demo-local/npm_global and does not finish.
    store
        .claim_with_resources(
            &b1,
            "i1",
            "claim-x",
            t0() + Duration::hours(1),
            &["demo-local/npm_global".into()],
            t0(),
        )
        .unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let clock = at.clone();
    let advance = async move {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        clock.advance(std::time::Duration::from_secs(2 * 3600));
    };
    let c1 = ctx(&store, &LocalTransport, &fetch, &*at);
    let (r, ()) = tokio::join!(run_batch(&c1, &b2), advance);
    assert_eq!(r.unwrap().items[0].1, "not_started");
    assert_eq!(c.log_lines(), 0);
    let ev = store.item_events(&b2).unwrap();
    assert!(
        ev.iter()
            .any(|e| e.3.contains("Waiting for demo-local/npm_global")),
        "{ev:?}"
    );
}

#[tokio::test]
async fn expiry_during_slow_preflight_not_dispatched() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        1,
    );
    let at = clock_at(t0());
    // The preflight probe is slow: the approval expires meanwhile.
    let clock = at.clone();
    let tool_path = tool.tool();
    let (user, uid) = me();
    let fake = FakeTransport::new(move |_, argv| {
        let ok = |s: &str| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        match argv[0].as_str() {
            "id" if argv[1] == "-un" => ok(&user),
            "id" => ok(&uid.to_string()),
            p if p == tool_path => {
                clock.advance(std::time::Duration::from_secs(2 * 3600));
                ok("1.0.0\n")
            }
            _ => panic!("dispatched {argv:?}"),
        }
    });
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &fake, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "not_started");
    assert_eq!(store.dispatch_count(&b, "i1.s1").unwrap(), 0);
    assert!(store.active_holds().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn backward_clock_stops_item() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    store
        .bump_clock_high_water(t0() + Duration::minutes(30))
        .unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "not_started");
    let (_, items) = state(&store, &b);
    assert!(
        items[0]
            .2
            .as_deref()
            .unwrap()
            .contains("clock moved backwards")
    );
    assert_eq!(tool.log_lines(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn stop_prevents_next_dispatch_not_current() {
    let d = private_tempdir();
    let store = Arc::new(open(d.path()));
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![
                vec![tool.install(), "1.0.5".into()],
                vec![tool.install(), "1.1.0".into()],
            ],
        )],
        t0(),
        24,
    );
    let at = clock_at(t0());
    // The owner presses Stop while step 1 runs; step 1 completes.
    let (s, bb, inst, tool_path, (user, uid)) =
        (store.clone(), b.clone(), tool.install(), tool.tool(), me());
    let dir = d.path().to_owned();
    let fake = FakeTransport::new(move |_, argv| {
        let ok = |s: &str| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        match argv[0].as_str() {
            "id" if argv[1] == "-un" => ok(&user),
            "id" => ok(&uid.to_string()),
            p if p == tool_path => ok(&std::fs::read_to_string(dir.join("version-a")).unwrap()),
            p if p == inst => {
                request_stop(&s, &bb, t0()).unwrap();
                std::fs::write(dir.join("version-a"), format!("{}\n", argv[1])).unwrap();
                ok("")
            }
            _ => panic!("{argv:?}"),
        }
    });
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &fake, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(
        store.dispatch_count(&b, "i1.s1").unwrap(),
        1,
        "the current step ran"
    );
    assert_eq!(
        store.dispatch_count(&b, "i1.s2").unwrap(),
        0,
        "the next did not"
    );
    assert_eq!(out.items[0].1, "needs_decision");
    assert_eq!(out.state, "stopped");
    assert_eq!(tool.version(), "1.0.5");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn nonzero_exit_is_step_failed_and_releases() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "exit 7");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "step_failed");
    assert_eq!(out.state, "failed");
    assert!(store.active_holds().unwrap().is_empty());
    let ev = store.item_events(&b).unwrap();
    assert!(
        ev.iter().any(|e| e.2 == "step_failed" && e.3 == "exit 7"),
        "{ev:?}"
    );
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn ssh_disconnect_is_uncertain_remote_may_complete() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let mut i = item(
        "a",
        &tool,
        "1.0.0",
        "1.1.0",
        vec![vec!["remote-install".into(), "1.1.0".into()]],
    );
    i.destination.transport = "ssh".into();
    i.destination.ssh_user = Some("deploy".into());
    i.destination.ssh_host = Some("demo-remote.example".into());
    i.destination.ssh_port = Some(22);
    i.destination.host_key_fingerprint = Some("SHA256:synthetic".into());
    i.destination.effective_user = Some("deploy".into());
    i.destination.effective_uid = Some(1001);
    let b = approve(&store, vec![i], t0(), 24);
    store
        .set_host_key(
            "demo-local",
            &ud_store::HostKey {
                fingerprint: "SHA256:synthetic".into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t0(),
            },
        )
        .unwrap();
    // The connection drops; the remote installer keeps going and finishes.
    let dir = d.path().to_owned();
    let tool_path = tool.tool();
    let fake = FakeTransport::new(move |h, argv| {
        assert_eq!(h.destination_display(), "deploy@demo-remote.example:22");
        let ok = |s: &str| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        match argv[0].as_str() {
            "id" if argv[1] == "-un" => ok("deploy"),
            "id" => ok("1001"),
            p if p == tool_path => ok(&std::fs::read_to_string(dir.join("version-a")).unwrap()),
            "remote-install" => {
                std::fs::write(dir.join("version-a"), "1.1.0\n").unwrap();
                Err(TransportError::Connect("connection lost".into()))
            }
            _ => panic!("{argv:?}"),
        }
    });
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &fake, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "needs_decision");
    let (_, items) = state(&store, &b);
    let detail = items[0].2.clone().unwrap();
    assert!(
        detail.contains("outcome unknown") && detail.contains("observed version 1.1.0"),
        "{detail}"
    );
    let holds = store.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].state, "quarantined");
    assert_eq!(holds[0].quarantine_gen, Some(1));
    assert_eq!(store.dispatch_count(&b, "i1.s1").unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn second_batch_blocked_while_surviving_installer_runs() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let c = Tool::new(d.path(), "c", "1.0.0", "");
    let b1 = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    // Batch 1's step is lost mid-run: its resource is quarantined.
    store
        .claim_with_resources(
            &b1,
            "i1",
            "c1",
            t0() + Duration::hours(1),
            &["demo-local/npm_global".into()],
            t0(),
        )
        .unwrap();
    store
        .transition(&b1, "i1", "claimed", "ready", None, t0())
        .unwrap();
    dispatch_at_t0(&store, &b1, "i1", "c1", "demo-local/npm_global", "i1.s1").unwrap();
    store
        .mark_uncertain(&b1, "i1", "connection lost", t0())
        .unwrap();
    // Even after the version shows the update finished, batch 2 waits until
    // it expires; nothing is dispatched.
    std::fs::write(d.path().join("version-a"), "1.1.0\n").unwrap();
    let b2 = approve(
        &store,
        vec![item(
            "c",
            &c,
            "1.0.0",
            "1.1.0",
            vec![vec![c.install(), "1.1.0".into()]],
        )],
        t0(),
        1,
    );
    let at = clock_at(t0());
    let clock = at.clone();
    let fetch = FixtureFetch::new();
    let advance = async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        clock.advance(std::time::Duration::from_secs(2 * 3600));
    };
    let c1 = ctx(&store, &LocalTransport, &fetch, &*at);
    let (r, ()) = tokio::join!(run_batch(&c1, &b2), advance);
    assert_eq!(r.unwrap().items[0].1, "not_started");
    assert_eq!(c.log_lines(), 0);
    let ev = store.item_events(&b2).unwrap();
    assert!(
        ev.iter().any(|e| e
            .3
            .contains("is quarantined: an earlier installer may still be running")),
        "{ev:?}"
    );
}

#[tokio::test]
async fn quarantine_survives_restart_and_partial_batch() {
    let d = private_tempdir();
    {
        let store = open(d.path());
        let tool = Tool::new(d.path(), "a", "1.0.0", "");
        let b = approve(
            &store,
            vec![item(
                "a",
                &tool,
                "1.0.0",
                "1.1.0",
                vec![vec![tool.install(), "1.1.0".into()]],
            )],
            t0(),
            24,
        );
        store
            .claim_with_resources(
                &b,
                "i1",
                "c1",
                t0() + Duration::hours(1),
                &["demo-local/npm_global".into()],
                t0(),
            )
            .unwrap();
        store
            .transition(&b, "i1", "claimed", "ready", None, t0())
            .unwrap();
        dispatch_at_t0(&store, &b, "i1", "c1", "demo-local/npm_global", "i1.s1").unwrap();
        store
            .mark_uncertain(&b, "i1", "connection lost", t0())
            .unwrap();
        store.set_batch_state(&b, &["approved"], "partial").unwrap();
    }
    let store = open(d.path());
    let holds = store.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].state, "quarantined");
}

#[tokio::test]
async fn version_observation_does_not_lift_quarantine() {
    use ud_core::evidence::{CheckOrigin, NewObservation, ObsState};
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    store
        .claim_with_resources(
            &b,
            "i1",
            "c1",
            t0() + Duration::hours(1),
            &["demo-local/npm_global".into()],
            t0(),
        )
        .unwrap();
    store
        .transition(&b, "i1", "claimed", "ready", None, t0())
        .unwrap();
    dispatch_at_t0(&store, &b, "i1", "c1", "demo-local/npm_global", "i1.s1").unwrap();
    store
        .mark_uncertain(&b, "i1", "connection lost", t0())
        .unwrap();
    {
        use ud_core::catalog::{Catalog, CatalogSources};
        let cat = Catalog::from_sources(
            &CatalogSources {
                hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
                records: vec!["id = \"a\"\nname = \"A\"\nkind = \"app\"\nhost = \"demo-local\"\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n".into()],
            },
            &ud_core::templates::ProbeRegistry::builtin(),
        )
        .unwrap();
        store.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
        store
            .save_scope(
                &ud_store::ScopeSet::draft_from(&cat),
                ud_store::Actor::Owner,
                0,
            )
            .unwrap();
    }
    let h = store
        .begin_check(ud_store::CheckScope::All, CheckOrigin::Owner, t0())
        .unwrap();
    let mut o = NewObservation::new("a", Axis::Installed, ObsState::Verified, t0());
    o.parsed_version = Some("1.1.0".into());
    store
        .append_observation(&h, o, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    store.finish_check(&h, t0()).unwrap();
    assert_eq!(
        store
            .published("a", Axis::Installed)
            .unwrap()
            .unwrap()
            .obs
            .parsed_version
            .as_deref(),
        Some("1.1.0"),
        "the observation was published"
    );
    assert_eq!(store.active_holds().unwrap()[0].state, "quarantined");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn preflight_version_drift_needs_decision() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    std::fs::write(d.path().join("version-a"), "1.0.1\n").unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "needs_decision");
    let (_, items) = state(&store, &b);
    assert!(
        items[0]
            .2
            .as_deref()
            .unwrap()
            .starts_with("installed version or executable path differs")
    );
    assert_eq!(tool.log_lines(), 0);
    assert!(store.active_holds().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn executable_path_drift_needs_decision() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let mut i = item(
        "a",
        &tool,
        "1.0.0",
        "1.1.0",
        vec![vec![tool.install(), "1.1.0".into()]],
    );
    i.installed_obs.as_mut().unwrap().observed_path = Some("/opt/elsewhere/tool-a".into());
    let b = approve(&store, vec![i], t0(), 24);
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "needs_decision");
    let (_, items) = state(&store, &b);
    assert!(
        items[0].2.as_deref().unwrap().contains("executable now at"),
        "{items:?}"
    );
    assert_eq!(tool.log_lines(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn artifact_bytes_changed_stops() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let art = d.path().join("a.tgz");
    let i = with_artifact(
        item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        ),
        &art,
        b"good",
    );
    let b = approve(&store, vec![i], t0(), 24);
    std::fs::write(&art, b"evil").unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "needs_decision");
    let (_, items) = state(&store, &b);
    assert_eq!(
        items[0].2.as_deref(),
        Some("artifact bytes differ from snapshot")
    );
    assert_eq!(tool.log_lines(), 0);
}

#[tokio::test]
async fn verify_observes_version_and_path_only() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b)
        .await
        .unwrap();
    let snap = store.load_snapshot(&b).unwrap().unwrap().0;
    assert_eq!(snap.items[0].verify.observes, ["version", "path"]);
    for (_, _, kind, detail) in store.item_events(&b).unwrap() {
        for word in ["health", "working", "success", "up to date"] {
            assert!(!detail.to_lowercase().contains(word), "{kind}: {detail}");
        }
    }
}

#[tokio::test]
async fn hash_mismatch_refuses_to_run() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let raw = rusqlite_like(d.path());
    raw.execute_batch("DROP TRIGGER batches_snapshot_immutable")
        .unwrap();
    raw.execute(
        "UPDATE batches SET snapshot_json = replace(snapshot_json, '1.1.0', '9.9.9')",
        [],
    )
    .unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    assert!(matches!(
        run_batch(&ctx(&store, &LocalTransport, &fetch, &*at), &b).await,
        Err(ExecError::HashMismatch)
    ));
    assert_eq!(tool.log_lines(), 0);
}

fn rusqlite_like(dir: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.join("state/desk.db")).unwrap()
}

#[tokio::test]
async fn interrupted_before_dispatch_needs_decision_on_recovery() {
    let d = private_tempdir();
    let store = open(d.path());
    let tool = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &store,
        vec![item(
            "a",
            &tool,
            "1.0.0",
            "1.1.0",
            vec![vec![tool.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    store.set_batch_state(&b, &["approved"], "running").unwrap();
    store
        .claim_with_resources(
            &b,
            "i1",
            "c1",
            t0() + Duration::hours(1),
            &["demo-local/npm_global".into()],
            t0(),
        )
        .unwrap();
    let at = clock_at(t0());
    let fetch = FixtureFetch::new();
    let r = recover(&ctx(&store, &LocalTransport, &fetch, &*at))
        .await
        .unwrap();
    assert_eq!(
        r,
        [(b.clone(), "i1".to_owned(), "needs_decision".to_owned())]
    );
    let (bs, items) = state(&store, &b);
    assert_eq!(items[0].2.as_deref(), Some("interrupted before dispatch"));
    assert_eq!(bs, "failed");
    assert!(store.active_holds().unwrap().is_empty());
    let _ = at.now_utc();
}
