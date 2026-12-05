//! web: bounded discovery and owner-accepted suggestions.

mod common;

use common::*;
use serde_json::json;

async fn owner() -> (App, reqwest::Client, String) {
    let app = start(Options::default()).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    (app, c, csrf)
}

async fn discover(app: &App, c: &reqwest::Client, csrf: &str) -> (u16, serde_json::Value) {
    api(
        app,
        c,
        csrf,
        "/api/hosts/demo-local/discover",
        json!({ "template": "dpkg_list" }),
    )
    .await
}

#[tokio::test]
async fn discovery_never_modifies_scope_or_catalog() {
    let (app, c, csrf) = owner().await;
    let rev = catalog_rev(&app);
    let scope = app.store.scope().unwrap();
    let (s, v) = discover(&app, &c, &csrf).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["added"], 1, "{v}");
    assert_eq!(catalog_rev(&app), rev);
    assert_eq!(app.store.scope().unwrap(), scope);
    let list = app.store.unsaved_suggestions().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0].suggestion.record_id,
        ud_core::suggestion::record_id_exact("demo-local", "dpkg", "demo-new-tool")
    );
    // Shown in Monitoring with its observed version.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("demo-new-tool") && html.contains("0.3.0"),
        "{html}"
    );
    // Running it again adds nothing.
    assert_eq!(discover(&app, &c, &csrf).await.1["added"], 0);
    // Unknown discovery templates are refused.
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-local/discover",
        json!({ "template": "custom_command" }),
    )
    .await;
    assert_eq!(s, 422);
    // DESIGN 15.3: a listing that runs a program is refused in system
    // context, with the reason, and adds nothing.
    for t in ["npm_global_list", "pip_list"] {
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-local/discover",
            json!({ "template": t }),
        )
        .await;
        assert_eq!(s, 422, "{t}: {v}");
        assert_eq!(
            v["error"],
            ud_core::templates::SYSTEM_CONTEXT_REFUSAL,
            "{t}: {v}"
        );
    }
    assert_eq!(app.store.unsaved_suggestions().unwrap().len(), 1);
}

#[tokio::test]
async fn accept_revalidates_and_creates_revision() {
    let (app, c, csrf) = owner().await;
    discover(&app, &c, &csrf).await;
    let id = app.store.unsaved_suggestions().unwrap()[0].id;
    let rev = catalog_rev(&app);
    let path = format!("/api/suggestions/{id}/accept");
    let (s, v) = api(&app, &c, &csrf, &path, json!({ "expected_rev": rev })).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(catalog_rev(&app), rev + 1);
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat
        .record(&ud_core::suggestion::record_id_exact(
            "demo-local",
            "dpkg",
            "demo-new-tool",
        ))
        .unwrap();
    assert!(r.update_plan.is_none());
    // A new record is not monitored until the owner saves scope.
    assert!(!app.store.scope().unwrap().in_scope(&r.id));
    assert_eq!(
        app.store.suggestion(id).unwrap().unwrap().status,
        "accepted"
    );
    // Single use.
    let (s, _) = api(&app, &c, &csrf, &path, json!({ "expected_rev": rev + 1 })).await;
    assert_eq!(s, 422);
}

#[tokio::test]
async fn accept_rejects_a_tampered_suggestion() {
    let (app, c, csrf) = owner().await;
    discover(&app, &c, &csrf).await;
    let id = app.store.unsaved_suggestions().unwrap()[0].id;
    // Something rewrote the stored suggestion into a raw command.
    let conn = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    conn.execute(
        "UPDATE suggestions SET installed = ?1 WHERE id = ?2",
        rusqlite::params![
            "template = \"custom_command\"\nargv = [\"sh\", \"-c\", \"id\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\n",
            id
        ],
    )
    .unwrap();
    let rev = catalog_rev(&app);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        &format!("/api/suggestions/{id}/accept"),
        json!({ "expected_rev": rev }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(catalog_rev(&app), rev);
}

#[tokio::test]
async fn dismiss_removes_from_list() {
    let (app, c, csrf) = owner().await;
    discover(&app, &c, &csrf).await;
    let id = app.store.unsaved_suggestions().unwrap()[0].id;
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        &format!("/api/suggestions/{id}/dismiss"),
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    assert!(app.store.unsaved_suggestions().unwrap().is_empty());
    let (s, _) = api(
        &app,
        &c,
        &csrf,
        &format!("/api/suggestions/{id}/accept"),
        json!({ "expected_rev": catalog_rev(&app) }),
    )
    .await;
    assert_eq!(s, 422);
}

#[tokio::test]
async fn accept_requires_owner_session_and_csrf() {
    let (app, c, csrf) = owner().await;
    discover(&app, &c, &csrf).await;
    let id = app.store.unsaved_suggestions().unwrap()[0].id;
    let url = format!("{}/api/suggestions/{id}/accept", app.base);
    let body = json!({ "expected_rev": catalog_rev(&app) }).to_string();
    // No CSRF token.
    let r = c
        .post(&url)
        .headers(same_origin(&app))
        .header("content-type", "application/json")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // No session at all, even with someone's token.
    let r = client()
        .post(&url)
        .headers(same_origin(&app))
        .header("x-ud-csrf", &csrf)
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(app.store.unsaved_suggestions().unwrap().len(), 1);
    // Discovery itself needs a session too.
    let r = client()
        .post(format!("{}/api/hosts/demo-local/discover", app.base))
        .headers(same_origin(&app))
        .header("content-type", "application/json")
        .body(r#"{"template":"npm_global_list"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}
