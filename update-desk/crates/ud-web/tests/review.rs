//! web/proc: Review, approval and Batches end to end (DESIGN 4.4, 5;
//! PLAN Task 12). The host is a fake transport; artifacts come from a
//! fixture registry; `npm` on the fixed PATH is a placeholder file.

mod common;
mod host_fixture;

use std::time::Duration;

use common::*;
use host_fixture::*;
use serde_json::json;

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn review_shows_enforced_top_level_caveat_and_every_hashed_input() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan = review(&f, &["a"]).await;
    let (s, html) = page(&f.app, &f.c, &format!("/review/{plan}")).await;
    assert_eq!(s, 200);
    let stored = f.app.store.plan(&plan).unwrap().unwrap().plan;
    let item = &stored.items[0];
    assert_eq!(item.not_ready, None);
    let esc = |s: &str| s.replace('"', "&#34;");
    for argv in &item.steps[0].argv {
        assert!(html.contains(&esc(argv)), "argv {argv} not shown");
    }
    let env = &item.steps[0].env;
    for v in [
        env.path.as_str(),
        env.lang.as_str(),
        env.home.as_deref().unwrap(),
    ] {
        assert!(html.contains(v), "env {v} not shown");
    }
    let a = item.artifact.as_ref().unwrap();
    for want in [
        a.sha512.as_str(),
        a.integrity.as_str(),
        a.path.as_str(),
        "Top-level artifact fixed; dependencies are resolved by the package manager at install time and are not frozen.",
        "Health not checked",
        "Backup restore not tested",
        "runs from /",
        "deploy (uid 1000)",
        "registry_version@1",
        "approval expired, stopped or revoked before the step starts",
        "1.1.0",
    ] {
        assert!(html.contains(want), "{want} not shown");
    }
    assert!(html.contains("Approve selected"));
}

#[tokio::test]
async fn approve_requires_recent_auth_csrf_origin() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan = plan_rendered_before(&f, "a").await.plan_id;
    // No CSRF token, or a foreign Origin: rejected before anything else.
    let body = json!({ "selected": ["a"], "expiry_hours": 24 }).to_string();
    let r =
        f.c.post(format!("{}/api/review/{plan}/approve", f.app.base))
            .headers(same_origin(&f.app))
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .unwrap();
    assert_eq!(r.status(), 403);
    let r =
        f.c.post(format!("{}/api/review/{plan}/approve", f.app.base))
            .header("origin", "https://evil.example")
            .header("x-ud-csrf", &f.csrf)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
    assert_eq!(r.status(), 403);
    // A password entered more than ten minutes ago is not enough.
    f.app.clock.advance(Duration::from_secs(11 * 60));
    let (s, v) = approve(&f, &plan, &["a"]).await;
    assert_eq!(s, 403, "{v}");
    assert!(f.app.store.batches().unwrap().is_empty());
    assert_eq!(
        api(
            &f.app,
            &f.c,
            &f.csrf,
            "/api/reauth",
            json!({ "password": PASSWORD })
        )
        .await
        .0,
        200
    );
    let (s, v) = approve(&f, &plan, &["a"]).await;
    assert_eq!(s, 422, "past the guard, the version-1 refusal: {v}");
    assert!(f.app.store.batches().unwrap().is_empty());
}

#[tokio::test]
async fn approve_with_stale_plan_id_409() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let old = review(&f, &["a"]).await;
    let _new = review(&f, &["a"]).await;
    let (s, v) = approve(&f, &old, &["a"]).await;
    assert_eq!(s, 409, "{v}");
    let (_, html) = page(&f.app, &f.c, &format!("/review/{old}")).await;
    assert!(html.contains("re-rendered since") && !html.contains("Approve selected"));
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn batch_with_mismatch_is_partial_not_completed() {
    let f = fixture(&[
        ("a", "node", Install::Works),
        ("b", "git", Install::NoChange),
    ])
    .await;
    let plan = review(&f, &["a", "b"]).await;
    let (s, v) = approve(&f, &plan, &["a", "b"]).await;
    assert_eq!(s, 200, "{v}");
    let batch = v["batch_id"].as_str().unwrap().to_owned();
    assert_eq!(wait_batch(&f, &batch).await, "partial");
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    let items: Vec<_> = f
        .app
        .store
        .batch_items(&batch)
        .unwrap()
        .into_iter()
        .map(|i| (i.state, i.detail))
        .collect();
    assert!(
        html.contains("verify_mismatch") && html.contains("verified_installed"),
        "{items:?}"
    );
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn uncertain_item_shows_observation_and_decision() {
    let f = fixture(&[("a", "node", Install::Lost)]).await;
    let plan = review(&f, &["a"]).await;
    let (_, v) = approve(&f, &plan, &["a"]).await;
    let batch = v["batch_id"].as_str().unwrap().to_owned();
    assert_eq!(wait_batch(&f, &batch).await, "failed");
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    assert!(html.contains("outcome unknown"), "uncertainty shown");
    assert!(
        html.contains("observed version 1.0.0"),
        "the observation beside it"
    );
    assert!(html.contains("Accept observation"));
    assert!(html.contains("Quarantined resources"));
    // Accepting the observation resolves the item; nothing else changes.
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/batches/{batch}/items/i1/accept"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        f.app.store.batch_items(&batch).unwrap()[0].state,
        "resolved"
    );
    assert_eq!(f.app.store.batch_state(&batch).unwrap().unwrap(), "failed");
    assert_eq!(f.app.store.active_holds().unwrap()[0].state, "quarantined");
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/batches/{batch}/items/i1/accept"),
        json!({}),
    )
    .await;
    assert_eq!(s, 409, "only once");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn quarantine_banner_and_lift_flow() {
    let f = fixture(&[("a", "node", Install::Lost)]).await;
    let plan = review(&f, &["a"]).await;
    let (_, v) = approve(&f, &plan, &["a"]).await;
    let batch = v["batch_id"].as_str().unwrap().to_owned();
    wait_batch(&f, &batch).await;
    let hold = f.app.store.active_holds().unwrap().remove(0);
    let generation = hold.quarantine_gen.unwrap();
    let (_, list) = page(&f.app, &f.c, "/batches").await;
    assert!(list.contains("Quarantined resources") && list.contains("demo-local/npm_global"));
    let (_, html) = page(&f.app, &f.c, &format!("/batches/{batch}")).await;
    assert!(html.contains(&format!("hold {} · generation {generation}", hold.hold_id)));
    for word in ["quiescent", "verified as finished"] {
        assert!(!html.to_lowercase().contains(word));
    }
    // The advisory check says busy: the lift is refused.
    *f.host.pgrep_exit.lock().unwrap() = 0;
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/check", hold.hold_id),
        json!({ "generation": generation }),
    )
    .await;
    assert_eq!((s, v["outcome"].as_str()), (200, Some("busy")), "{v}");
    let lift = |att: bool| json!({ "generation": generation, "attested": att });
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/lift", hold.hold_id),
        lift(true),
    )
    .await;
    assert_eq!(s, 422);
    // No holder seen: still needs the attestation and recent auth.
    *f.host.pgrep_exit.lock().unwrap() = 1;
    api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/check", hold.hold_id),
        json!({ "generation": generation }),
    )
    .await;
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/lift", hold.hold_id),
        lift(false),
    )
    .await;
    assert_eq!(s, 422);
    f.app.clock.advance(Duration::from_secs(11 * 60));
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/lift", hold.hold_id),
        lift(true),
    )
    .await;
    assert_eq!(s, 403);
    api(
        &f.app,
        &f.c,
        &f.csrf,
        "/api/reauth",
        json!({ "password": PASSWORD }),
    )
    .await;
    // A stale generation is refused.
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/lift", hold.hold_id),
        json!({ "generation": generation + 1, "attested": true }),
    )
    .await;
    assert_eq!(s, 409);
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/holds/{}/lift", hold.hold_id),
        lift(true),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert!(f.app.store.active_holds().unwrap().is_empty());
    let claims = f.app.store.lift_claims(hold.hold_id).unwrap();
    assert_eq!(claims[0].1, ud_store::LIFT_ATTESTATION);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn reapproval_after_needs_decision_waits_on_the_quarantine() {
    let f = fixture(&[("a", "node", Install::Lost)]).await;
    let plan = review(&f, &["a"]).await;
    let (_, v) = approve(&f, &plan, &["a"]).await;
    let first = v["batch_id"].as_str().unwrap().to_owned();
    wait_batch(&f, &first).await;
    // Approving again is allowed (the first batch is over), but the new
    // batch waits on the quarantined resource and dispatches nothing.
    f.host
        .installs
        .lock()
        .unwrap()
        .values_mut()
        .for_each(|v| v.2 = Install::Works);
    let plan = review(&f, &["a"]).await;
    let (s, v) = approve(&f, &plan, &["a"]).await;
    assert_eq!(s, 200, "{v}");
    let second = v["batch_id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        f.app.store.batch_state(&second).unwrap().unwrap(),
        "running"
    );
    assert_eq!(f.app.store.dispatch_count(&second, "i1.s1").unwrap(), 0);
    let ev = f.app.store.item_events(&second).unwrap();
    assert!(ev.iter().any(|e| e.3.contains("is quarantined")), "{ev:?}");
    // Stop ends it without dispatching.
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/batches/{second}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(wait_batch(&f, &second).await, "stopped");
    assert_eq!(f.app.store.dispatch_count(&second, "i1.s1").unwrap(), 0);
}

#[tokio::test]
async fn stop_button_owner_only() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let batch = approved_before(&f, "a", ud_core::snapshot::Executor::Desk).await;
    // Without an owner session.
    let r = client()
        .post(format!("{}/api/batches/{batch}/stop", f.app.base))
        .headers(same_origin(&f.app))
        .header("x-ud-csrf", &f.csrf)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert!(r.status() == 401 || r.status() == 403, "{}", r.status());
    assert!(!f.app.store.batches().unwrap()[0].stop_requested);
}

/// A plan rendered before version-1 npm updates
/// stopped being approvable, with its `npm_global_install` step, is not
/// approved: refused with the reason, no batch, nothing run.
#[tokio::test]
async fn a_plan_rendered_before_with_a_version1_npm_step_is_not_approved() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan = plan_rendered_before(&f, "a").await;
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/review/{}/approve", plan.plan_id),
        json!({ "selected": ["a"], "expiry_hours": 24 }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains(ud_core::readiness::NPM_V1_REFUSAL),
        "{v}"
    );
    assert!(f.app.store.batches().unwrap().is_empty());
}

#[tokio::test]
async fn owner_attested_pair_disclosed_in_review() {
    use ud_core::plan::{
        Candidate, CollateralParser, CollateralSpec, EffectMember, GuaranteeName, ProbeSpec,
        Revalidation, UnpinnedKindName, UnpinnedPlan,
    };
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan_id = review(&f, &["a"]).await;
    // A stored plan with an unpinned custom pair (as render produces one).
    let mut plan = f.app.store.plan(&plan_id).unwrap().unwrap().plan;
    plan.plan_id = ud_store::new_plan_id().unwrap();
    let it = &mut plan.items[0];
    it.guarantee = Some(GuaranteeName::Unpinned);
    it.artifact = None;
    it.not_ready = None;
    let env = ud_core::plan::StepEnv {
        path: "/usr/bin:/bin".into(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let installed_obs = it.installed_obs.clone();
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
            installed_obs,
            listing_name: Some("tool-a".into()),
        }],
        resources: vec!["demo-local/pm".into()],
        source: None,
        pair_attestation: Some("pair1-sha256:abc".into()),
    });
    f.app.store.save_plan(&plan).unwrap();
    let (_, html) = page(&f.app, &f.c, &format!("/review/{}", plan.plan_id)).await;
    for want in [
        "Unpinned: installs whatever is current at run time",
        "Candidate check owner-attested: Update Desk cannot verify that this query reflects what the update command installs",
        "/opt/pm",
        "outdated",
        "-- end --",
        "demo plugins",
        "pair1-sha256:abc",
        "listed as tool-a",
        "I understand this step installs whatever is current at run time",
    ] {
        assert!(html.contains(want), "{want} not shown");
    }
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/review/{}/approve", plan.plan_id),
        json!({ "selected": ["a"], "acknowledged": ["a"], "expiry_hours": 24 }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains(ud_core::readiness::CUSTOM_STEP_REFUSAL),
        "{v}"
    );
    assert!(f.app.store.batches().unwrap().is_empty());
}

/// Review P18-C5: Stop on an approved batch with no executor (after a
/// restart) ends it and frees its records for a new approval.
#[tokio::test]
async fn stop_unstarted_batch_frees_its_records() {
    use ud_core::snapshot::{Executor, Gates, build_snapshot};
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan = plan_rendered_before(&f, "a").await;
    let plan_id = plan.plan_id.clone();
    let batch = ud_store::new_batch_id(t0()).unwrap();
    // Approved directly in the store: no executor was spawned.
    let snap = build_snapshot(
        &plan,
        &["a".into()],
        &Gates::default(),
        &batch,
        t0(),
        chrono::Duration::hours(24),
        Executor::Desk,
    )
    .unwrap();
    f.app.store.approve(&plan_id, &snap).unwrap();
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/batches/{batch}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        f.app.store.batch_state(&batch).unwrap().as_deref(),
        Some("stopped")
    );
    let (s, _) = api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/batches/{batch}/start"),
        json!({}),
    )
    .await;
    assert_eq!(s, 409);
    approved_before(&f, "a", ud_core::snapshot::Executor::Desk).await;
    assert_eq!(f.app.store.dispatch_count(&batch, "i1.s1").unwrap(), 0);
}

/// Review P18-C6: Review shows each probe's stream and the installed
/// path the approval freezes.
#[tokio::test]
async fn review_shows_probe_stream_and_installed_path() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan_id = review(&f, &["a"]).await;
    let mut plan = f.app.store.plan(&plan_id).unwrap().unwrap().plan;
    plan.plan_id = ud_store::new_plan_id().unwrap();
    plan.items[0].installed_obs.as_mut().unwrap().observed_path =
        Some("/opt/synthetic-reviewed-path".into());
    if let Some(ud_core::plan::ProbeSpec::Argv { stream, .. }) = &mut plan.items[0].probes.installed
    {
        *stream = ud_core::templates::Stream::Stderr;
    }
    f.app.store.save_plan(&plan).unwrap();
    let (_, html) = page(&f.app, &f.c, &format!("/review/{}", plan.plan_id)).await;
    assert!(html.contains("at /opt/synthetic-reviewed-path"));
    assert!(html.contains("reads stderr") && html.contains("reads stdout"));
}

/// Owner decision 16: Review shows the frozen Node engine check.
#[tokio::test]
async fn review_shows_the_node_engine_check() {
    let f = fixture(&[("a", "node", Install::Works)]).await;
    let plan_id = review(&f, &["a"]).await;
    let mut plan = f.app.store.plan(&plan_id).unwrap().unwrap().plan;
    plan.plan_id = ud_store::new_plan_id().unwrap();
    plan.items[0].engine = Some(ud_core::plan::EngineCheck {
        requirement: "^20.17.0 || >=22.9.0".into(),
        node_path: "/opt/synthetic/bin/node".into(),
        node_version: "20.19.2".into(),
        probe: plan.items[0].probes.installed.clone().unwrap(),
    });
    f.app.store.save_plan(&plan).unwrap();
    let (_, html) = page(&f.app, &f.c, &format!("/review/{}", plan.plan_id)).await;
    assert!(
        html.contains(
            "requires ^20.17.0 || &gt;=22.9.0; npm runs on Node 20.19.2 at /opt/synthetic/bin/node"
        ) || html.contains(
            "requires ^20.17.0 || &#62;=22.9.0; npm runs on Node 20.19.2 at /opt/synthetic/bin/node"
        ),
        "engine shown"
    );
    assert!(html.contains("Re-checked before the step"));
}
