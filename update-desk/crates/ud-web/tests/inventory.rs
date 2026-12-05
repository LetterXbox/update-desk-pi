//! web: the read-only inventory page.

mod common;

use chrono::Duration;
use common::*;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState};
use ud_core::version::Release;
use ud_store::CheckScope;

fn record_evidence(app: &App) {
    let s = &app.store;
    let h = s
        .begin_check(
            CheckScope::All,
            CheckOrigin::Owner,
            t0() - Duration::minutes(10),
        )
        .unwrap();
    let at = t0() - Duration::minutes(9);
    // example-cli: npm metadata only, upstream 3.5.0 (and 4.0.0 outside the pin).
    let mut i = NewObservation::new("example-cli", Axis::Installed, ObsState::MetadataOnly, at);
    i.parsed_version = Some("3.4.1".into());
    s.append_observation(&h, i, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    let mut u = NewObservation::new("example-cli", Axis::Upstream, ObsState::Fetched, at);
    u.releases = ["3.4.1", "3.5.0", "4.0.0"]
        .iter()
        .map(|v| {
            let mut r = Release::new(v);
            if *v == "3.5.0" {
                r.tags.push("latest".into());
            }
            r
        })
        .collect();
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    // example-tool on the SSH host: offline.
    let mut o = NewObservation::new("example-tool", Axis::Installed, ObsState::Offline, at);
    o.error_class = Some("connect".into());
    s.append_observation(&h, o, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    s.finish_check(&h, at).unwrap();
}

#[tokio::test]
async fn unauthenticated_pages_redirect() {
    let app = start(Options::default()).await;
    // Without a password the first visit opens the page (DESIGN 14.13).
    let r = client().get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    owner_client(&app).await;
    let r = client().get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/login");
    // API routes answer 401 rather than redirecting.
    let r = client()
        .get(format!("{}/api/status", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn inventory_renders_cant_verify_reason() {
    let app = start(Options::default()).await;
    record_evidence(&app);
    let c = owner_client(&app).await;
    let (s, html) = page(&app, &c, "/").await;
    assert_eq!(s, 200);
    assert!(html.contains("Example tool"), "{html}");
    assert!(html.contains("Can&#39;t verify") || html.contains("Can't verify"));
    assert!(html.contains("Host offline or unreachable"), "{html}");
    assert!(html.contains("(connect)"));
    // Hosts group the table.
    assert!(html.contains("demo-remote") && html.contains("demo-local"));
}

#[tokio::test]
async fn schedule_shows_not_set() {
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("Schedule: <b>not set</b>"), "{html}");
    assert!(html.contains("No check has run yet"));
}

#[tokio::test]
async fn metadata_only_row_not_selectable_with_reason() {
    let app = start(Options::default()).await;
    record_evidence(&app);
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let row = row_of(&html, "Example CLI");
    assert!(row.contains("Update available"), "{row}");
    assert!(row.contains("→ 3.5.0"), "{row}");
    assert!(row.contains("metadata only"), "{row}");
    assert!(
        row.contains("Not selectable: installed version is not verified"),
        "{row}"
    );
    assert!(row.contains("disabled"), "{row}");
    // The record follows npm's `latest` dist-tag, which names one version
    // (3.5.0), so 4.0.0 is outside the channel rather than outside the pin.
    assert!(!row.contains("outside pin"), "{row}");
}

#[tokio::test]
async fn draft_scope_and_not_monitored_rows() {
    let app = start(Options {
        catalog: false,
        ..Options::default()
    })
    .await;
    app.store
        .save_catalog(&examples(), ud_store::Actor::Owner, 0)
        .unwrap();
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(
        html.contains("Proposed configuration · not saved"),
        "{html}"
    );
    assert!(html.contains("Not monitored"));
}

#[tokio::test]
async fn never_says_up_to_date() {
    let app = start(Options::default()).await;
    record_evidence(&app);
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let l = html.to_lowercase();
    assert!(!l.contains("up to date") && !l.contains("up-to-date"));
}

/// Review P422 finding 5: without configured checks, both check starts
/// answer 503 as the desk's own refusal, JSON with its `error`, so the page
/// says it rather than waiting as it does after a gateway's 503. Review
/// P423 B: its `reason` names it, which a gateway's JSON does not.
#[tokio::test]
async fn a_check_start_without_checks_is_refused_with_its_error() {
    let app = start(Options {
        no_checks: true,
        pi_updates: true,
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    for path in ["/api/checks/run", "/api/records/demo-daemon/recheck"] {
        let r = c
            .post(format!("{}{path}", app.base))
            .headers(same_origin(&app))
            .header("x-ud-csrf", csrf_of(&html))
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let text = r.text().await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(
            (status, v["error"].as_str(), v["reason"].as_str()),
            (
                503,
                Some("Checks are not configured"),
                Some("checks_not_configured")
            ),
            "{path}: {text}"
        );
    }
}

#[tokio::test]
async fn run_check_now_runs_the_runner() {
    let app = start(Options::default()).await;
    use_system_readers(&app);
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let r = c
        .post(format!("{}/api/checks/run", app.base))
        .headers(same_origin(&app))
        .header("x-ud-csrf", csrf_of(&html))
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
    for _ in 0..100 {
        if app
            .store
            .last_check()
            .unwrap()
            .is_some_and(|c| c.finished_at.is_some())
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let node = app
        .store
        .published("demo-node", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(node.obs.parsed_version.as_deref(), Some("22.19.0"));
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("22.19.0"));
}

/// The `<tr>` containing `name`.
fn row_of<'a>(html: &'a str, name: &str) -> &'a str {
    let i = html
        .find(name)
        .unwrap_or_else(|| panic!("{name} not in page"));
    let start = html[..i].rfind("<tr").unwrap();
    let end = i + html[i..].find("</tr>").unwrap();
    &html[start..end]
}

/// An assistant launch's tools share the owner's check flag and the
/// process's re-check budget (PLAN Task 17, review P47).
#[tokio::test]
async fn assistant_tools_share_the_owners_check_flag() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    let app = start(Options::default()).await;
    let a = app.state.tool_deps();
    let b = app.state.tool_deps();
    assert!(Arc::ptr_eq(&a.check_gate, &b.check_gate));
    assert!(Arc::ptr_eq(&a.budget, &b.budget));
    assert!(a.checks.is_some());
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let run = || {
        c.post(format!("{}/api/checks/run", app.base))
            .headers(same_origin(&app))
            .header("x-ud-csrf", csrf_of(&html))
            .header("content-type", "application/json")
            .body("{}")
            .send()
    };
    // A re-check holding the flag refuses the owner's check …
    a.check_gate.store(true, Ordering::SeqCst);
    assert_eq!(run().await.unwrap().status(), 409);
    // … and once it is released, the owner's check takes it.
    a.check_gate.store(false, Ordering::SeqCst);
    assert_eq!(run().await.unwrap().status(), 202);
}
