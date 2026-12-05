//! The owner's approval on a card through its route (PLAN Task 33 Batch 6;
//! DESIGN 15.2.3): an origin or a command check is approved only as the
//! desk shows it. The full path through the row and the click is in
//! `pi_dispatch.rs`. Synthetic data.

mod common;

use common::*;
use serde_json::{Value, json};

async fn owner() -> (App, reqwest::Client, String) {
    let app = start(Options {
        pi_updates: true,
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    (app, c, csrf_of(&html))
}

fn offer(record: &str, inputs: Value) -> Value {
    json!({
        "binding": {
            "record_id": record,
            "card_sha256": "e".repeat(64),
            "host_id": "demo-remote",
            "enrolment_rev": 1,
            "account": "alice",
        },
        "inputs": inputs,
    })
}

fn origin() -> Value {
    json!({
        "kind": "origin",
        "package": "demo-tool",
        "prefix": "/srv/demo/npm",
        "registry": "https://registry.example/",
    })
}

#[tokio::test]
async fn an_approval_is_refused_unless_it_matches_what_the_desk_shows() {
    let (app, c, csrf) = owner().await;
    let path = "/api/records/demo-tool/approvals";
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        path,
        json!({ "offer": offer("demo-tool", origin()) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Confirm"), "{v}");
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        path,
        json!({ "acknowledged": true, "offer": offer("other", origin()) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("another record"),
        "{v}"
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        path,
        json!({ "acknowledged": true, "offer": offer("demo-tool", json!({ "kind": "command", "argv": ["/bin/true"] })) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        !v["error"].as_str().unwrap().contains("not available yet"),
        "{v}"
    );
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        path,
        json!({ "acknowledged": true, "offer": offer("demo-tool", origin()) }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(
        !v["error"].as_str().unwrap().contains("not available yet"),
        "{v}"
    );
    assert!(app.store.approvals("demo-tool").unwrap().is_empty());
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-tool/approvals/withdraw",
        json!({ "kind": "origin" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["withdrawn"], false, "{v}");
}
