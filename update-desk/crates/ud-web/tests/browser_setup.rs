//! web (browser): turning a password on in Settings with the one-time setup
//! code (owner decision 62), then signing out with a real HTML form. Runs when
//! `UD_PLAYWRIGHT_NODE` names a Node runtime with Playwright available;
//! otherwise it fails, unless the browser skip variable (`skip::BROWSER`) is
//! exactly `1`, when it says it was skipped
//! (`common::playwright_node_or_skip`).

mod common;

use std::path::Path;

use common::*;

#[tokio::test]
async fn html_form_post_passes_origin_check() {
    let Some(node) = playwright_node_or_skip() else {
        return;
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let app = start(Options::default()).await;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/form_post.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.base)
        .arg(chromium)
        .arg(setup_code(&app))
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // The password took effect from the page.
    assert_eq!(r["passwordShown"], true, "{r}");
    assert!(app.store.owner_exists().unwrap());
    // A redirect to /login, not "Request rejected".
    assert_eq!(r["logoutStatus"], 303, "{r}");
    assert_eq!(r["finalPath"], "/login", "{r}");
}
