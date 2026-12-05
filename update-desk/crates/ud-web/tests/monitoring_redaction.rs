//! web: what monitoring checks bring back from a host goes through the
//! shared redactor (DESIGN 9.4; review P26-C2, C3). Fake transports only.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use ud_adapters::transport::{CmdOutput, FakeTransport, TransportError};
use ud_core::redact::SecretMatcher;

const KEY: &str = "synthetic-private-secret";

async fn owner_with_key(t: FakeTransport) -> (App, reqwest::Client, String) {
    let app = start(Options {
        transport: Some(Arc::new(t)),
        ..Options::default()
    })
    .await;
    app.state.redactor().add(SecretMatcher::new(KEY));
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    (app, c, csrf)
}

fn failing() -> FakeTransport {
    FakeTransport::new(|_, _| Err(TransportError::Connect(format!("bad key {KEY}"))))
}

/// A `dpkg_list` answer: one installed package per `(name, version)`. The
/// listing reads only dpkg's records, so it runs in system context (DESIGN
/// 15.3).
fn listing(packages: &[(&str, &str)]) -> FakeTransport {
    let stdout: String = packages
        .iter()
        .map(|(n, v)| format!("{n}\t{v}\tii \n"))
        .collect();
    FakeTransport::new(move |_, _| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: stdout.clone(),
            stderr: String::new(),
            program_path: None,
        })
    })
}

#[tokio::test]
async fn discovery_and_identity_errors_are_redacted() {
    for path in ["discover", "identity"] {
        let (app, c, csrf) = owner_with_key(failing()).await;
        let (status, v) = api(
            &app,
            &c,
            &csrf,
            &format!("/api/hosts/demo-local/{path}"),
            json!({ "template": "dpkg_list" }),
        )
        .await;
        assert_eq!(status, 502, "{v}");
        assert!(!v.to_string().contains(KEY), "{path}: {v}");
        if path == "identity" {
            // A login probe's failure has a fixed message (review P143-C1).
            assert_eq!(v["error"], "Could not connect to the host.", "{v}");
            assert!(!v.to_string().contains("bad key"), "{v}");
        } else {
            assert!(v["error"].as_str().unwrap().contains("[REDACTED]"), "{v}");
        }
    }
}

#[tokio::test]
async fn tainted_discovered_version_is_dropped() {
    let version = format!("1.2.3+{KEY}");
    let (app, c, csrf) = owner_with_key(listing(&[("demo-new-tool", &version)])).await;
    let (status, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-local/discover",
        json!({ "template": "dpkg_list" }),
    )
    .await;
    assert_eq!((status, &v["added"]), (200, &json!(1)), "{v}");
    let stored = app.store.unsaved_suggestions().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].suggestion.name, "demo-new-tool");
    assert_eq!(stored[0].suggestion.observed_version, None);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains(KEY));
}

#[tokio::test]
async fn tainted_discovered_name_is_withheld() {
    let (app, c, csrf) = owner_with_key(listing(&[(KEY, "1.0.0"), ("demo-other", "2.0.0")])).await;
    let (status, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-local/discover",
        json!({ "template": "dpkg_list" }),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!((&v["added"], &v["withheld"]), (&json!(1), &json!(1)), "{v}");
    let stored = app.store.unsaved_suggestions().unwrap();
    assert!(!format!("{stored:?}").contains(KEY));
}

#[tokio::test]
async fn tainted_identity_is_refused_not_stored() {
    let t = FakeTransport::new(|_, argv| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: match argv[0].as_str() {
                "printf" => "a b\n'\n".into(),
                "id" if argv[1] == "-un" => KEY.into(),
                _ => "1000".into(),
            },
            stderr: String::new(),
            program_path: None,
        })
    });
    let (app, c, csrf) = owner_with_key(t).await;
    let (status, v) = api(&app, &c, &csrf, "/api/hosts/demo-local/identity", json!({})).await;
    assert_eq!(status, 502, "{v}");
    assert!(!v.to_string().contains(KEY), "{v}");
    assert_eq!(app.store.host_identity("demo-local").unwrap(), None);
}

/// The same probe without a saved key in it is recorded: the refusal above
/// is the secret's doing.
#[tokio::test]
async fn clean_identity_is_recorded() {
    let t = FakeTransport::new(|_, argv| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: match argv[0].as_str() {
                "printf" => "a b\n'\n".into(),
                "id" if argv[1] == "-un" => "demo".into(),
                _ => "1000".into(),
            },
            stderr: String::new(),
            program_path: None,
        })
    });
    let (app, c, csrf) = owner_with_key(t).await;
    let (status, v) = api(&app, &c, &csrf, "/api/hosts/demo-local/identity", json!({})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["user"], "demo");
    assert!(app.store.host_identity("demo-local").unwrap().is_some());
}
