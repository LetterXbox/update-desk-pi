//! web/proc: supervised runs end to end (DESIGN 5.3; PLAN Task 21). The
//! owner approves a batch to be supervised by the assistant and starts it
//! on the batch page; `fake_pi` stands in for Pi and asks for steps over
//! the launch's tool socket as the extension does; the host is the fake of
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
use ud_core::clock::Clock;
use ud_web::AssistantLaunch;

const KEY: &str = "sk-test-0123456789abcdefWXYZ";
const KEY2: &str = "sk-test-9876543210fedcbaQRST";

/// `fake_pi` as `<dir>/bin/pi`; each run makes the tool call set last.
struct Pi {
    dir: tempfile::TempDir,
}

impl Pi {
    fn new() -> Pi {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let pi = Pi { dir };
        pi.set_call(None);
        pi
    }

    /// What the next session's runs call; read when Pi starts.
    fn set_call(&self, call: Option<Value>) {
        let reply = json!({ "role": "assistant", "content": [{ "type": "text", "text": "Done." }],
            "stopReason": "stop" });
        let mut env = format!(
            "FAKE_PI_LOG={}\nFAKE_PI_MESSAGE={reply}\n",
            self.dir.path().join("fake.log").display()
        );
        if let Some(c) = call {
            env.push_str(&format!("FAKE_PI_CALL={c}\n"));
        }
        std::fs::write(self.dir.path().join("bin/fake_pi.env"), env).unwrap();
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

    /// The n-th tool call's answer (1-based), once made.
    async fn answer(&self, n: usize) -> String {
        for _ in 0..500 {
            let log = std::fs::read_to_string(self.dir.path().join("fake.log")).unwrap_or_default();
            if let Some(a) = log
                .lines()
                .filter_map(|l| l.strip_prefix("call "))
                .nth(n - 1)
            {
                return a.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no tool call {n}");
    }
}

async fn call(f: &Fixture, m: Method, path: &str, body: Value) -> (u16, Value) {
    let (s, v, _) = common::call(&f.app, &f.c, &f.csrf, m, path, body).await;
    (s, v)
}

async fn configure(f: &Fixture) {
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
}

/// Sends a message and waits until its run has ended.
async fn ask(f: &Fixture) {
    let (s, v) = call(
        f,
        Method::POST,
        "/api/assistant/message",
        json!({ "text": "Go on with the batch." }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    for _ in 0..500 {
        let v: Value =
            f.c.get(format!("{}/api/assistant/transcript", f.app.base))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
        if v["phase"] == "idle" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the run did not end");
}

async fn approve_supervised(f: &Fixture) -> String {
    approved_before(f, "a", ud_core::snapshot::Executor::Assistant).await
}

fn step_next(batch: &str) -> Value {
    json!({ "tool": "ud_step_next", "args": { "batch_id": batch } })
}

async fn supervise(f: &Fixture, batch: &str) -> (u16, Value) {
    call(
        f,
        Method::POST,
        &format!("/api/batches/{batch}/supervise"),
        json!({}),
    )
    .await
}

/// Approval stores who runs the batch and starts nothing; the desk's Start
/// refuses it; Start supervised run binds it to the running session, whose
/// next step request runs the step and verifies it.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn supervised_run_end_to_end() {
    let pi = Pi::new();
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    configure(&f).await;
    let batch = approve_supervised(&f).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        f.app.store.batch_state(&batch).unwrap().unwrap(),
        "approved"
    );
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    assert!(html.contains("Supervised by the assistant.") && html.contains("Start supervised run"));
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/batches/{batch}/start"),
        json!({}),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    // No session yet.
    let (s, v) = supervise(&f, &batch).await;
    assert_eq!(s, 409, "{v}");
    // A session whose run asks for a step before the batch is bound.
    pi.set_call(Some(step_next(&batch)));
    ask(&f).await;
    assert!(pi.answer(1).await.starts_with("HTTP/1.1 403"));
    let (s, v) = supervise(&f, &batch).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(f.app.store.batch_state(&batch).unwrap().unwrap(), "running");
    ask(&f).await;
    let a = pi.answer(2).await;
    assert!(a.starts_with("HTTP/1.1 200"), "{a}");
    assert_eq!(
        f.app.store.batch_state(&batch).unwrap().unwrap(),
        "completed"
    );
    let items = f.app.store.batch_items(&batch).unwrap();
    assert_eq!(items[0].state, "verified_installed");
    // Bound once: it cannot be started or bound again.
    let (s, _) = supervise(&f, &batch).await;
    assert_eq!(s, 409);
}

/// The assistant panel's Stop revokes the bound batch in the transaction
/// recording it; the batch stops and no later step is dispatched.
#[tokio::test]
async fn assistant_stop_revokes_bound_delegation() {
    let pi = Pi::new();
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    configure(&f).await;
    let batch = approve_supervised(&f).await;
    // Pi reads what its runs call when it starts.
    pi.set_call(Some(step_next(&batch)));
    ask(&f).await;
    assert!(pi.answer(1).await.starts_with("HTTP/1.1 403"));
    assert_eq!(supervise(&f, &batch).await.0, 200);
    let (s, v) = call(&f, Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!(s, 200, "{v}");
    assert!(f.app.store.delegation(&batch).unwrap().unwrap().1);
    assert_eq!(f.app.store.batch_state(&batch).unwrap().unwrap(), "stopped");
    assert_eq!(
        f.app.store.batch_items(&batch).unwrap()[0].state,
        "not_started"
    );
    // The same session asks again: refused.
    ask(&f).await;
    assert!(pi.answer(2).await.starts_with("HTTP/1.1 403"));
    assert_eq!(f.app.store.dispatch_count(&batch, "i1.s1").unwrap(), 0);
}

/// A new configuration revision revokes in its own transaction: a bound
/// batch stops and nothing of it is dispatched.
async fn revoked_by_new_revision(m: Method, path: &str, body: Value) {
    let pi = Pi::new();
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    configure(&f).await;
    let batch = approve_supervised(&f).await;
    ask(&f).await;
    assert_eq!(supervise(&f, &batch).await.0, 200);
    let (s, v) = call(&f, m.clone(), path, body).await;
    assert_eq!(s, 200, "{m} {path}: {v}");
    assert!(
        f.app.store.delegation(&batch).unwrap().unwrap().1,
        "{m} {path}"
    );
    assert_eq!(f.app.store.batch_state(&batch).unwrap().unwrap(), "stopped");
    assert_eq!(f.app.store.dispatch_count(&batch, "i1.s1").unwrap(), 0);
}

#[tokio::test]
async fn key_replace_revokes_delegation() {
    revoked_by_new_revision(
        Method::PUT,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 1, "api_key": KEY2 }),
    )
    .await;
}

#[tokio::test]
async fn config_change_or_key_delete_revokes_bound_batch() {
    revoked_by_new_revision(
        Method::DELETE,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 1 }),
    )
    .await;
    revoked_by_new_revision(
        Method::PUT,
        "/api/settings/assistant",
        json!({ "expected_rev": 1, "provider": "openai-compatible", "model": "other-model",
                "base_url": "https://llm.example/v1" }),
    )
    .await;
}

/// The batch page's Stop revokes a bound batch.
#[tokio::test]
async fn batch_stop_revokes_bound_batch() {
    let pi = Pi::new();
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    configure(&f).await;
    let batch = approve_supervised(&f).await;
    ask(&f).await;
    assert_eq!(supervise(&f, &batch).await.0, 200);
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/batches/{batch}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert!(f.app.store.delegation(&batch).unwrap().unwrap().1);
    assert_eq!(f.app.store.batch_state(&batch).unwrap().unwrap(), "stopped");
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    assert!(html.contains("was revoked"));
}

/// Supervision covers pinned steps only: a plan with an unpinned step
/// cannot be approved to be supervised.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn unpinned_step_cannot_be_supervised() {
    use ud_core::plan::{
        Candidate, CollateralParser, CollateralSpec, EffectMember, GuaranteeName, ProbeSpec,
        Revalidation, UnpinnedKindName, UnpinnedPlan,
    };
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan_id = review(&f, &["a"]).await;
    let mut plan = f.app.store.plan(&plan_id).unwrap().unwrap().plan;
    plan.plan_id = ud_store::new_plan_id().unwrap();
    let it = &mut plan.items[0];
    it.guarantee = Some(GuaranteeName::Unpinned);
    it.artifact = None;
    let env = it.steps[0].env.clone();
    it.unpinned = Some(UnpinnedPlan {
        kind: UnpinnedKindName::CustomPair,
        candidate: Candidate::Probe {
            probe: ProbeSpec::Argv {
                template: "custom_candidate@1".into(),
                argv: vec!["/opt/pm".into(), "outdated".into()],
                parser: ud_core::templates::Parser::FirstLine,
                stream: ud_core::templates::Stream::Stdout,
                env: env.clone(),
            },
        },
        revalidation: Revalidation {
            adapter: [("adapter".to_owned(), "npm_registry".to_owned())].into(),
            scheme: "semver".into(),
            channel: "latest".into(),
            constraint: None,
            upstream_probe_rev: None,
        },
        collateral: CollateralSpec {
            template: "custom_listing@1".into(),
            argv: vec!["/opt/pm".into(), "list".into()],
            env,
            parser: CollateralParser::Listing {
                line_regex: "^(?P<name>\\S+) (?P<version>\\S+)$".into(),
                end_marker: Some("-- end --".into()),
            },
            scope: "demo plugins".into(),
        },
        effect_members: vec![EffectMember {
            record_id: "a".into(),
            installed_version: Some("1.0.0".into()),
            installed_obs: None,
            listing_name: Some("tool-a".into()),
        }],
        resources: vec!["demo-local/pm".into()],
        source: None,
        pair_attestation: Some("pair1-sha256:abc".into()),
    });
    f.app.store.save_plan(&plan).unwrap();
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/review/{}/approve", plan.plan_id),
        json!({ "selected": ["a"], "acknowledged": ["a"], "expiry_hours": 24,
                "executor": "assistant" }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("Unpinned steps"),
        "{v}"
    );
    assert!(f.app.store.batches().unwrap().is_empty());
    let (s, _) = call(
        &f,
        Method::POST,
        &format!("/api/review/{}/approve", plan.plan_id),
        json!({ "selected": ["a"], "expiry_hours": 24, "executor": "someone" }),
    )
    .await;
    assert_eq!(s, 422);
}

/// PLAN Task 21: a remedy runs only after the owner trusts its commands,
/// accepts it and approves a new plan. The original snapshot never covers
/// it, and a plan rendered before the acceptance cannot be approved.
#[tokio::test]
async fn remedy_runs_only_after_trust_and_new_approval() {
    let pi = Pi::new();
    let f = fixture_with(&[("a", "node", Install::Works)], Some(pi.launch())).await;
    configure(&f).await;
    let batch = approve_supervised(&f).await;
    ask(&f).await;
    assert_eq!(supervise(&f, &batch).await.0, 200);
    let (_, sha_before) = f.app.store.load_snapshot(&batch).unwrap().unwrap();
    // The assistant reports, with a remedy, as `ud_item_report` stores it.
    let (launch, _) = f.app.store.delegation(&batch).unwrap().unwrap();
    let (_, cat) = f.app.store.current_catalog().unwrap().unwrap();
    let context = cat.trust_context("demo-local").unwrap();
    let specs: Vec<ud_core::suggestion::ProposedSpec> = serde_json::from_value(json!([
        { "id": "fix", "argv": ["/opt/pm", "migrate", "tool-a"], "purpose": "update_step",
          "parser": { "kind": "first_line" },
          "effect": { "records": ["a"], "listing_names": { "a": "tool-a" } },
          "source": { "channel": "stable" } },
        { "id": "fix-candidate", "argv": ["/opt/pm", "outdated", "tool-a"], "purpose": "candidate",
          "parser": { "kind": "version_regex", "pattern": "([0-9.]+)" }, "step": "fix" },
        { "id": "fix-listing", "argv": ["/opt/pm", "list"], "purpose": "collateral_listing",
          "parser": { "kind": "listing", "line_regex": "^(?P<name>\\S+) (?P<version>\\S+)$",
                      "end_marker": "-- end --" },
          "step": "fix", "scope": "demo packages" },
    ]))
    .unwrap();
    let remedy = ud_core::suggestion::Suggestion {
        host: "demo-local".into(),
        record_id: "a".into(),
        name: "a".into(),
        installed: None,
        upstream: None,
        observed_version: None,
        source: ud_core::suggestion::SuggestionSource::Assistant,
        about: None,
        evidence: Vec::new(),
        proposed: specs
            .into_iter()
            .map(|spec| ud_core::suggestion::ProposedCommand {
                spec,
                execution_context: context.clone(),
            })
            .collect(),
    };
    ud_core::suggestion::validate_remedy(&remedy).unwrap();
    f.app
        .store
        .report_item(
            &batch,
            "i1",
            &launch,
            "agent_needs_decision",
            "migrate first",
            true,
            Some(&remedy),
            f.app.clock.now_utc(),
        )
        .unwrap();
    assert_eq!(
        f.app.store.batch_items(&batch).unwrap()[0].state,
        "needs_decision"
    );
    let id = f.app.store.unsaved_suggestions().unwrap()[0].id;
    let (_, html) = page(&f.app, &f.c, "/monitoring").await;
    assert!(html.contains(&format!("Remedy for item i1 of batch {batch}")));
    // A plan rendered before the remedy is accepted.
    let before = review(&f, &["a"]).await;
    // Not before every command is trusted.
    let accept_path = format!("/api/suggestions/{id}/accept");
    let accept = |rev| {
        call(
            &f,
            Method::POST,
            &accept_path,
            json!({ "expected_rev": rev }),
        )
    };
    let (s, v) = accept(catalog_rev(&f.app)).await;
    assert_eq!(s, 422, "{v}");
    for cid in ["fix", "fix-candidate", "fix-listing"] {
        let (s, v) = call(
            &f,
            Method::POST,
            &format!("/api/suggestions/{id}/commands/{cid}/trust"),
            json!({ "acknowledged": true }),
        )
        .await;
        assert_eq!(s, 200, "{cid}: {v}");
    }
    let (s, v) = accept(catalog_rev(&f.app)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["remedy_id"], format!("remedy-{id}"));
    // The record keeps its update plan and gains the remedy.
    let (_, cat) = f.app.store.current_catalog().unwrap().unwrap();
    let rec = cat.record("a").unwrap();
    assert!(!rec.update_plan.as_ref().unwrap().steps.is_empty());
    assert_eq!(rec.remedy.as_ref().unwrap().custom_steps[0].id, "fix");
    assert_eq!(f.app.store.open_obligations("a").unwrap().len(), 1);
    // The original approval never covers it.
    let (snap, sha_after) = f.app.store.load_snapshot(&batch).unwrap().unwrap();
    assert_eq!(sha_after, sha_before);
    assert!(
        snap.items[0]
            .steps
            .iter()
            .all(|s| !s.argv.contains(&"/opt/pm".to_owned()))
    );
    // A plan rendered before cannot be approved, and its obligation stays.
    let (s, v) = approve(&f, &before, &["a"]).await;
    assert_eq!(s, 409, "{v}");
    let stale = plan_rendered_before(&f, "a").await;
    let (s, v) = approve(&f, &stale.plan_id, &["a"]).await;
    assert!(s == 409 || s == 422, "{s}: {v}");
    assert_eq!(f.app.store.open_obligations("a").unwrap().len(), 1);
    // A new review renders the remedy, unpinned, and never selectable: a
    // custom step does not run, its pair attested or not.
    let plan_of = |id: &str| f.app.store.plan(id).unwrap().unwrap().plan.items[0].clone();
    let refused = |item: &ud_core::plan::PlanItem| {
        item.not_ready
            .as_deref()
            .is_some_and(|r| r.contains(ud_core::readiness::CUSTOM_STEP_REFUSAL))
            && item.steps.is_empty()
    };
    let item = plan_of(&review(&f, &["a"]).await);
    assert_eq!(item.guarantee, Some(ud_core::plan::GuaranteeName::Unpinned));
    assert!(refused(&item), "{item:?}");
    assert_eq!(item.inherited.len(), 1);
    let (s, v) = call(
        &f,
        Method::POST,
        "/api/records/a/steps/fix/attest",
        json!({ "expected_rev": catalog_rev(&f.app), "acknowledged": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let attested = review(&f, &["a"]).await;
    let item = plan_of(&attested);
    assert!(refused(&item), "{item:?}");
    // A second remedy is refused while the record has one.
    f.app
        .store
        .report_item(
            &batch,
            "i1",
            &launch,
            "agent_needs_decision",
            "another try",
            true,
            Some(&remedy),
            f.app.clock.now_utc(),
        )
        .unwrap();
    let second = f.app.store.unsaved_suggestions().unwrap()[0].id;
    for cid in ["fix", "fix-candidate", "fix-listing"] {
        call(
            &f,
            Method::POST,
            &format!("/api/suggestions/{second}/commands/{cid}/trust"),
            json!({ "acknowledged": true }),
        )
        .await;
    }
    let (s, v) = call(
        &f,
        Method::POST,
        &format!("/api/suggestions/{second}/accept"),
        json!({ "expected_rev": catalog_rev(&f.app) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("already has a remedy"),
        "{v}"
    );
    // Once its obligations are cleared, the record updates by its own
    // plan again, and nothing is inherited.
    let ids: Vec<i64> = f
        .app
        .store
        .open_obligations("a")
        .unwrap()
        .iter()
        .map(|o| o.id)
        .collect();
    f.app
        .store
        .clear_obligations(&ids, "b-remedy", "i1", f.app.clock.now_utc())
        .unwrap();
    // Clearing changes what renders: plans rendered before are superseded.
    assert_eq!(approve(&f, &attested, &["a"]).await.0, 409);
    let item = plan_of(&review(&f, &["a"]).await);
    assert_ne!(item.guarantee, Some(ud_core::plan::GuaranteeName::Unpinned));
    assert!(item.inherited.is_empty());
}

/// Review P86-C1: a record renders from its remedy only while its own
/// obligations are open. Two records with the same remedy id, only `a`
/// with obligations: `b` keeps its update plan, alone, beside `a`, and in
/// the inventory.
#[tokio::test]
async fn remedy_activates_only_from_its_own_records_obligations() {
    let f = fixture(&[("a", "node", Install::Works), ("b", "git", Install::Works)]).await;
    let (rev, cat) = f.app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context("demo-local").unwrap();
    let trust = format!(
        "custom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    );
    let mut src = cat.to_sources();
    for rec in ["a", "b"] {
        let i = src
            .records
            .iter()
            .position(|r| r.contains(&format!("id = \"{rec}\"")))
            .unwrap();
        src.records[i].push_str(&format!(
            r#"
[remedy]
id = "remedy-1"
batch = "b-20261028-abcd"
item = "i1"

[[remedy.custom_steps]]
id = "fix-{rec}"
argv = ["/opt/pm", "migrate", "tool-{rec}"]
{trust}
[remedy.custom_steps.candidate]
argv = ["/opt/pm", "outdated", "tool-{rec}"]
version_regex = '([0-9.]+)'
{trust}
[remedy.custom_steps.collateral]
argv = ["/opt/pm", "list"]
line_regex = '^(?P<name>\S+) (?P<version>\S+)$'
end_marker = "-- end --"
scope = "demo packages"
{trust}
[remedy.custom_steps.effect]
records = ["{rec}"]

[remedy.custom_steps.effect.listing_names]
{rec} = "tool-{rec}"

[remedy.custom_steps.source]
channel = "stable"
"#
        ));
    }
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    f.app
        .store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let raw = rusqlite::Connection::open(f.app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO remedy_obligations(remedy_id, record_id, resource, source_batch,
                                        source_item, added_at)
         VALUES ('remedy-1', 'a', 'demo-local/npm_global', 'b-20261028-abcd', 'i1',
                 '2026-10-26T10:00:00.000000Z')",
        [],
    )
    .unwrap();
    let unpinned = Some(ud_core::plan::GuaranteeName::Unpinned);
    let items = |id: String| f.app.store.plan(&id).unwrap().unwrap().plan.items;
    let alone = items(review(&f, &["b"]).await);
    assert_ne!(alone[0].guarantee, unpinned, "{:?}", alone[0]);
    let both = items(review(&f, &["a", "b"]).await);
    let of = |r: &str| both.iter().find(|i| i.record_id == r).unwrap().clone();
    assert_eq!(of("a").guarantee, unpinned);
    assert_ne!(of("b").guarantee, unpinned, "{:?}", of("b"));
    assert!(of("b").inherited.is_empty());
    // The inventory says the same: only `a`'s remedy is refused.
    let (_, html) = page(&f.app, &f.c, "/").await;
    assert_eq!(
        html.matches("custom update steps do not run").count(),
        1,
        "{html}"
    );
}
