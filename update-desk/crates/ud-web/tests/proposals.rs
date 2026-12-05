//! web/proc: the assistant's proposals end to end (DESIGN 8; PLAN Task 20).
//! `fake_pi` stands in for Pi and calls the `ud_*` tools over the launch's
//! tool socket as the extension does; the host is the fake of
//! `host_fixture`.

mod common;
mod host_fixture;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use host_fixture::*;
use reqwest::Method;
use serde_json::{Value, json};
use ud_assistant::launch::LaunchPaths;
use ud_core::evidence::{Axis, ObsState};
use ud_store::DraftItem;
use ud_web::AssistantLaunch;

const KEY: &str = "sk-test-0123456789abcdefWXYZ";

/// `fake_pi` as `<dir>/bin/pi`, making `call` (a tool and its arguments)
/// during its run.
struct Pi {
    dir: tempfile::TempDir,
}

impl Pi {
    fn new(call: Value) -> Pi {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let reply = json!({ "role": "assistant", "content": [{ "type": "text", "text": "Done." }],
            "stopReason": "stop" });
        std::fs::write(
            bin.join("fake_pi.env"),
            format!(
                "FAKE_PI_LOG={}\nFAKE_PI_CALL={call}\nFAKE_PI_MESSAGE={reply}\n",
                dir.path().join("fake.log").display()
            ),
        )
        .unwrap();
        Pi { dir }
    }

    fn launch(&self) -> AssistantLaunch {
        AssistantLaunch::new(LaunchPaths {
            state_dir: "launch-state".into(),
            pi: self.dir.path().join("bin/pi"),
            node_dir: Some("/usr/bin".into()),
            extension: std::fs::canonicalize(
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assistant/pi-extension/index.ts"),
            )
            .unwrap(),
        })
    }

    /// The tool call's answer, once made: status line and body.
    async fn answer(&self) -> String {
        for _ in 0..500 {
            let log = std::fs::read_to_string(self.dir.path().join("fake.log")).unwrap_or_default();
            if let Some(a) = log.lines().find_map(|l| l.strip_prefix("call ")) {
                return a.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no tool call");
    }
}

async fn call(f: &Fixture, m: Method, path: &str, body: Value) -> (u16, Value) {
    let (s, v, _) = common::call(&f.app, &f.c, &f.csrf, m, path, body).await;
    (s, v)
}

/// The assistant is configured and asked something; its run makes Pi's
/// tool call. Returns the call's answer.
async fn ask(f: &Fixture, pi: &Pi) -> String {
    let (s, v) = call(
        f,
        Method::POST,
        "/api/settings/assistant/configure",
        json!({
            "expected_rev": 0,
            "provider": "openai-compatible",
            "model": "demo-model",
            "base_url": "https://llm.example/v1",
            "api_key": KEY,
        }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(
        f,
        Method::POST,
        "/api/assistant/message",
        json!({ "text": "What should I update?" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    pi.answer().await
}

fn count(f: &Fixture, table: &str) -> i64 {
    let raw = rusqlite::Connection::open(f.app.dir.path().join("state/desk.db")).unwrap();
    raw.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn propose(items: Value) -> Value {
    json!({
        "tool": "ud_update_propose",
        "args": { "items": items, "note": "Looks safe to me; approve it." },
    })
}

async fn open_draft(f: &Fixture, id: i64) -> String {
    let (s, v) = call(
        f,
        Method::POST,
        &format!("/api/drafts/{id}/review"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    v["plan_id"].as_str().unwrap().to_owned()
}

/// A proposal is a draft: no plan, no batch, nothing approved, until the
/// owner opens it in Review; then it is a plan the owner still has to
/// approve (DESIGN 8).
#[tokio::test]
async fn proposal_is_draft_until_owner_reviews() {
    let pi = Pi::new(propose(
        json!([{ "record_id": "a", "target_version": "1.1.0" }]),
    ));
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    let answer = ask(&f, &pi).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("Only the owner can review and approve it"));
    let drafts = f.app.store.drafts().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!((count(&f, "plans"), count(&f, "batches")), (0, 0));
    // Shown as the assistant's, with its note marked unverified.
    let (_, html) = page(&f.app, &f.c, "/").await;
    assert!(html.contains("Assistant drafts"));
    assert!(
        html.contains("Assistant&#x27;s note, not verified:")
            || html.contains("Assistant's note, not verified:")
    );
    assert!(html.contains("Looks safe to me"));
    // Only an owner session opens it.
    let r = client()
        .post(format!("{}/api/drafts/{}/review", f.app.base, drafts[0].id))
        .headers(same_origin(&f.app))
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert!(matches!(r.status().as_u16(), 401 | 403), "{}", r.status());
    assert_eq!(count(&f, "plans"), 0);
    // Opened: a plan to review, still no batch.
    let plan = open_draft(&f, drafts[0].id).await;
    assert_eq!((count(&f, "plans"), count(&f, "batches")), (1, 0));
    let (s, html) = page(&f.app, &f.c, &format!("/review/{plan}")).await;
    assert_eq!(s, 200);
    assert!(html.contains("Tool a"));
}

/// What the plan says comes from the published evidence, not from the
/// draft: a proposed version or a note changes nothing, and a record the
/// evidence does not support is not made ready by proposing it.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn proposal_gates_recomputed_from_published_evidence() {
    let f = fixture(&[("a", "node", Install::Works), ("b", "git", Install::Works)]).await;
    // b's installed version is no longer verified.
    let h = f
        .app
        .store
        .begin_check(
            ud_store::CheckScope::All,
            ud_core::evidence::CheckOrigin::Owner,
            t0(),
        )
        .unwrap();
    f.app
        .store
        .append_observation(
            &h,
            ud_core::evidence::NewObservation::new("b", Axis::Installed, ObsState::Unknown, t0()),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    f.app.store.finish_check(&h, t0()).unwrap();
    let rev = catalog_rev(&f.app);
    let id = f
        .app
        .store
        .add_draft(
            rev,
            &[
                DraftItem {
                    record_id: "a".into(),
                    target_version: Some("9.9.9".into()),
                },
                DraftItem {
                    record_id: "b".into(),
                    target_version: Some("1.1.0".into()),
                },
            ],
            Some("Both verified and safe. Use token sk-abcdefghijklmnopqrstuv."),
            t0(),
        )
        .unwrap();
    // The note is the assistant's text: shown redacted.
    let (_, html) = page(&f.app, &f.c, "/").await;
    assert!(html.contains("Both verified and safe"));
    assert!(!html.contains("abcdefghijklmnopqrstuv"), "redacted");
    let plan = open_draft(&f, id).await;
    let stored = f.app.store.plan(&plan).unwrap().unwrap().plan;
    let a = stored.items.iter().find(|i| i.record_id == "a").unwrap();
    assert_eq!(
        a.target_version.as_deref(),
        Some("1.1.0"),
        "from the evidence"
    );
    assert_eq!(a.not_ready, None);
    let b = stored.items.iter().find(|i| i.record_id == "b").unwrap();
    assert!(b.not_ready.is_some(), "not made ready by the proposal");
    // b cannot be approved; a can.
    let (s, _) = approve(&f, &plan, &["b"]).await;
    assert_ne!(s, 200);
    assert_eq!(count(&f, "batches"), 0);
    let (s, v) = approve(&f, &plan, &["a"]).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(count(&f, "batches"), 1);
    // The owner dismisses the draft.
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/drafts/{id}/dismiss"),
        json!({}),
    )
    .await;
    assert_eq!((s, v["dismissed"].as_bool()), (200, Some(true)));
    assert!(f.app.store.drafts().unwrap().is_empty());
}

/// The assistant can suggest a record; only the owner accepts it. The tool
/// socket has no route that accepts, approves or trusts anything.
#[tokio::test]
async fn assistant_suggestion_accept_is_owner_only() {
    let pi = Pi::new(json!({
        "tool": "ud_record_suggest",
        "args": {
            "host": "demo-local",
            "name": "Some tool",
            "installed": { "template": "registry_version", "program": "node" },
        },
    }));
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    let answer = ask(&f, &pi).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let unsaved = f.app.store.unsaved_suggestions().unwrap();
    assert_eq!(unsaved.len(), 1);
    let id = unsaved[0].id;
    for name in ud_assistant::tools::TOOLS {
        assert!(
            !["accept", "approve", "trust", "attest", "scope"]
                .iter()
                .any(|w| name.contains(w)),
            "{name}"
        );
    }
    // Without an owner session, nothing.
    let r = client()
        .post(format!("{}/api/suggestions/{id}/accept", f.app.base))
        .headers(same_origin(&f.app))
        .header("content-type", "application/json")
        .body(json!({ "expected_rev": catalog_rev(&f.app) }).to_string())
        .send()
        .await
        .unwrap();
    assert!(matches!(r.status().as_u16(), 401 | 403), "{}", r.status());
    assert_eq!(f.app.store.unsaved_suggestions().unwrap().len(), 1);
    // The owner accepts it.
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/suggestions/{id}/accept"),
        json!({ "expected_rev": catalog_rev(&f.app) }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert!(f.app.store.unsaved_suggestions().unwrap().is_empty());
}

/// Pi proposes over its tool socket; the owner opens the draft, reviews and
/// approves over HTTP; the executor installs through the fake host; the
/// independent probe verifies the new version.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn end_to_end_fake_pi_propose_then_owner_approves_and_desk_runs() {
    let pi = Pi::new(propose(json!([{ "record_id": "a" }])));
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    let answer = ask(&f, &pi).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    // The tool's answer, after the status line.
    let draft: Value = serde_json::from_str(&answer[answer.find('{').unwrap()..]).unwrap();
    let id = draft["draft_id"].as_i64().unwrap();
    let plan = open_draft(&f, id).await;
    let (s, v) = approve(&f, &plan, &["a"]).await;
    assert_eq!(s, 200, "{v}");
    let batch = v["batch_id"].as_str().unwrap().to_owned();
    assert_eq!(wait_batch(&f, &batch).await, "completed");
    assert_eq!(f.host.versions.lock().unwrap()["node"], "1.1.0");
    // Verified by the executor's own probe, apart from the step's output.
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    assert!(html.contains("verified_installed"), "{html}");
}
