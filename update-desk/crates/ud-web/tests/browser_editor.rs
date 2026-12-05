//! web (browser): the record editor keeps a trusted custom command (Astra
//! P11-C4). Runs when `UD_PLAYWRIGHT_NODE` names a Node runtime with Playwright
//! available; otherwise it fails, unless the browser skip variable
//! (`skip::BROWSER`) is exactly `1`, when it says it was skipped
//! (`common::playwright_node_or_skip`).

mod common;

use std::path::Path;

use common::*;
use ud_core::catalog::Catalog;
use ud_core::clock::Clock;
use ud_core::templates::ProbeRegistry;
use ud_store::Actor;

#[tokio::test]
async fn edit_with_id_changed_and_restored_keeps_custom_command() {
    let Some(node) = playwright_node_or_skip() else {
        return;
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let app = start(Options::default()).await;
    // demo-node gets an owner-trusted custom command.
    let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
    let ctx = cat.trust_context("demo-local").unwrap();
    let mut src = cat.to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"demo-node\""))
        .unwrap();
    let mut t: toml::Table = src.records[i].parse().unwrap();
    t.insert(
        "installed".into(),
        toml::Value::Table(
            format!(
                "template = \"custom_command\"\nargv = [\"demo-tool\", \"--version\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
            )
            .parse()
            .unwrap(),
        ),
    );
    src.records[i] = toml::to_string(&t).unwrap();
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    app.store.save_catalog(&cat, Actor::Owner, rev).unwrap();

    // Editing needs a password (owner decision 52); the browser signs in.
    owner_client(&app).await;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/edit_keeps_custom.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.base)
        .arg(chromium)
        .arg(PASSWORD)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["status"], 200, "{r}");
    assert_eq!(r["noteLoaded"], true, "{r}");
    assert_eq!(r["noteChanged"], false, "{r}");
    assert_eq!(r["noteRestored"], true, "{r}");
    assert_eq!(r["sentInstalled"], "absent", "{r}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let rec = cat.record("demo-node").unwrap();
    assert!(
        rec.installed.as_ref().unwrap().is_custom(),
        "custom command kept"
    );
    assert_eq!(
        rec.about.as_ref().unwrap().summary.as_deref(),
        Some("Edited in the browser.")
    );
}

/// A long SSH identity path in the execution context wraps; Monitoring
/// keeps the viewport's width before Trust and before Attest (Astra
/// P13-C2).
#[tokio::test]
async fn long_execution_context_does_not_widen_the_page() {
    use std::collections::BTreeMap;
    use ud_core::suggestion::{CommandTrust, SuggestInput};
    let Some(node) = playwright_node_or_skip() else {
        return;
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let app = start(Options::default()).await;
    let reg = ProbeRegistry::builtin();
    // demo-remote gets a very long (synthetic) identity path.
    let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let long = format!("/synthetic/{}/id_ed25519", "k".repeat(1900));
    src.hosts = src
        .hosts
        .replace("/srv/update-desk/ssh/demo-remote_ed25519", &long);
    let cat = Catalog::from_sources(&src, &reg).unwrap();
    let ctx = cat.trust_context("demo-remote").unwrap();
    assert!(cat.execution_context("demo-remote").unwrap().len() > 1900);
    let suggestion = |name: &str| {
        let rid = ud_core::suggestion::record_id_for("demo-remote", name);
        let input: SuggestInput = serde_json::from_value(serde_json::json!({
            "host": "demo-remote",
            "name": name,
            "proposed": [
                { "id": "upd", "argv": ["demo-tool", "update"], "purpose": "update_step",
                  "parser": { "kind": "first_line" }, "effect": { "records": [rid] },
                  "source": { "channel": "stable" } },
                { "id": "cand", "argv": ["demo-tool", "outdated"], "purpose": "candidate",
                  "parser": { "kind": "version_regex", "pattern": "^(\\S+)$" }, "step": "upd" },
                { "id": "list", "argv": ["demo-tool", "list"], "purpose": "collateral_listing",
                  "parser": { "kind": "listing", "line_regex": "^(?P<name>\\S+) (?P<version>\\S+)$" },
                  "step": "upd", "scope": "demo tools" }
            ],
            "upstream": { "adapter": "npm_registry", "package": "demo-tool", "scheme": "semver", "channel": "latest" }
        }))
        .unwrap();
        input.into_suggestion(&ctx, &reg).unwrap()
    };
    // One record already accepted (Attest pending) …
    let accepted = suggestion("Demo tool");
    let trust: BTreeMap<_, _> = accepted
        .proposed
        .iter()
        .map(|p| {
            (
                p.spec.id.clone(),
                CommandTrust {
                    at: app.clock.now_utc(),
                    digest: p.spec.trust_digest(&ctx),
                },
            )
        })
        .collect();
    src.records
        .push(accepted.accepted_record(&trust, &ctx, None).unwrap());
    let cat = Catalog::from_sources(&src, &reg).unwrap();
    app.store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    // … and one suggestion waiting for Trust.
    app.store
        .add_suggestions(&[suggestion("Other tool")], app.clock.now_utc())
        .unwrap();

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/no_overflow.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.base)
        .arg(chromium)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let contexts = r["contexts"].as_array().unwrap();
    assert_eq!(contexts.len(), 2, "both contexts rendered: {r}");
    assert!(contexts.iter().all(|n| n.as_u64().unwrap() > 1900), "{r}");
    assert!(
        r["scrollWidth"].as_u64().unwrap() <= r["clientWidth"].as_u64().unwrap(),
        "the page is wider than the viewport: {r}"
    );
}
