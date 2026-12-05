//! web: a host's root wrapper install bundle (DESIGN 14.4 *Installed
//! once*; PLAN Task 27 Part E): shown on the host's install page with
//! `--pi-updates` only, its request key made once, by a CSRF-checked
//! `POST` only (review P194-C3), and shown nowhere else; no bundle for a
//! record made under other host settings (review P194-C2); the release
//! wrapper refused when it is a test build; and the capability probe
//! recognising the installed wrapper through the fake `ssh`, trusting only
//! the desk's trusted release, which a restart without the file keeps
//! (review P194-C1). The release account helper is offered beside the
//! wrapper, a bundle needs it, and the desk trusts it the same way (PLAN
//! Task 28 Part B2b).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use reqwest::Method;
use serde_json::json;
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_root_proto::bundle::Bundle;
use ud_secrets::SecretStore;
use ud_secrets::memory::MemoryStore;

/// A synthetic release wrapper: the ELF magic and nothing of a real build.
fn wrapper_bytes() -> Vec<u8> {
    b"\x7fELF\x02\x01\x01 synthetic release wrapper".to_vec()
}

/// A synthetic release account helper (PLAN Task 28 Part B2b).
fn helper_bytes() -> Vec<u8> {
    b"\x7fELF\x02\x01\x01 synthetic release account helper".to_vec()
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// The plaintext of `key`, through its audited environment injection.
fn plain_of(key: &ud_secrets::ApiKey) -> String {
    let mut c = std::process::Command::new("true");
    key.inject_env(&mut c, &ud_secrets::EnvVarName::new("K").unwrap());
    c.get_envs()
        .find_map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .unwrap()
}

/// `html` with its character references decoded (named, decimal and
/// hexadecimal), as a browser shows it.
fn unescape(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                .ok()
                .and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Setup {
    app: App,
    mem: Arc<MemoryStore>,
}

/// The desk with `wrapper` and, beside it, the release account helper.
async fn setup(pi_updates: bool, wrapper: Option<Vec<u8>>) -> Setup {
    setup_with(pi_updates, wrapper, Some(helper_bytes())).await
}

async fn setup_with(pi_updates: bool, wrapper: Option<Vec<u8>>, helper: Option<Vec<u8>>) -> Setup {
    let mem = Arc::new(MemoryStore::new());
    let app = start(Options {
        pi_updates,
        root_wrapper: wrapper,
        account_helper: helper,
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    Setup { app, mem }
}

/// `demo-local`'s capability record under its host card: the dedicated
/// account and, as given, per-user accounts; `wrapper` as recorded,
/// trusted when it is the desk's trusted release.
fn record(app: &App, per_user: &[&str], wrapper: Option<WrapperInstall>) {
    let mut accounts = vec![EnrolledAccount {
        name: "update-desk".into(),
        dedicated: true,
        login_key_id: "local".into(),
        user_manager: true,
    }];
    for u in per_user {
        accounts.push(EnrolledAccount {
            name: (*u).into(),
            dedicated: false,
            login_key_id: "local".into(),
            user_manager: true,
        });
    }
    let e = HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts,
        exploration_roots: Vec::new(),
        account_homes: Some(Vec::new()),
        capability: HostCapability {
            systemd: true,
            wrapper,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t0(),
            separation: None,
            separation_result: None,
        },
    };
    record_for(app, e);
}

/// Records `e` under its host's card as it is now, trusting its wrapper
/// when it is the desk's trusted release.
fn record_for(app: &App, mut e: HostEnrolment) {
    let trusted = app
        .store
        .trusted_wrapper()
        .unwrap()
        .map(|t| t.release.sha256);
    e.capability.wrapper_trusted = e
        .capability
        .wrapper
        .as_ref()
        .is_some_and(|w| Some(&w.sha256) == trusted.as_ref());
    let host = host_card(app, &e.host_id);
    app.store.record_host_enrolment_for(&e, &host).unwrap();
}

fn host_card(app: &App, id: &str) -> ud_core::hosts::HostSpec {
    app.store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host(id)
        .unwrap()
        .clone()
}

/// The *Create install bundle* form, same-origin with the page's token.
async fn create(app: &App, c: &reqwest::Client, host: &str) -> (u16, String) {
    create_install_bundle(app, c, host, same_origin(app), None).await
}

async fn get(app: &App, c: &reqwest::Client, path: &str) -> (u16, Vec<u8>, String) {
    let r = c.get(format!("{}{path}", app.base)).send().await.unwrap();
    let status = r.status().as_u16();
    let disposition = r
        .headers()
        .get("content-disposition")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (status, r.bytes().await.unwrap().to_vec(), disposition)
}

fn the_key(s: &Setup) -> String {
    let slot = s.app.store.host_request_key("demo-local").unwrap().unwrap();
    plain_of(&s.mem.get(&slot.slot).unwrap())
}

#[tokio::test]
async fn no_bundle_without_the_switch_a_record_or_a_release_wrapper() {
    // Without `--pi-updates`.
    let s = setup(false, Some(wrapper_bytes())).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200);
    assert!(html.contains("need serve --pi-updates"), "{html}");
    for p in ["ud-root", "ud-xfer", "script"] {
        let (st, _, _) = get(&s.app, &c, &format!("/hosts/demo-local/install/{p}")).await;
        assert_eq!(st, 404, "{p}");
    }
    let (_, html) = page(&s.app, &c, "/monitoring").await;
    assert!(!html.contains("/install\""), "no link without the switch");
    // No release wrapper configured.
    let s = setup(true, None).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(html.contains("No release wrapper is configured"), "{html}");
    // Review P328 (DESIGN 15.2.8 *What detection means*): the host's page
    // states the lock boundary and what a comparison does not prove.
    for said in [
        "while it holds dpkg’s frontend lock",
        "a change there is found by the next comparison, not prevented",
        "Finding no difference does not prove that nothing else happened",
        "a reinstall at the same version",
    ] {
        assert!(html.contains(said), "{said}: {html}");
    }
    // A test build is refused.
    let mut hooked = wrapper_bytes();
    hooked.extend_from_slice(b"UD-ROOT-TEST-HOOKS-BUILT");
    let s2 = setup(true, Some(hooked)).await;
    record(&s2.app, &[], None);
    let c2 = owner_client(&s2.app).await;
    let (_, html) = page(&s2.app, &c2, "/hosts/demo-local/install").await;
    assert!(html.contains("The release wrapper was refused"), "{html}");
    assert!(html.contains("test hooks"), "{html}");
    let (st, _, _) = get(&s2.app, &c2, "/hosts/demo-local/install/ud-root").await;
    assert_eq!(st, 404);
    // No capability record yet.
    let s3 = setup(true, Some(wrapper_bytes())).await;
    let c3 = owner_client(&s3.app).await;
    let (_, html) = page(&s3.app, &c3, "/hosts/demo-local/install").await;
    assert!(html.contains("no capability record yet"), "{html}");
    // An unknown host.
    let (_, html) = page(&s3.app, &c3, "/hosts/demo-nowhere/install").await;
    assert!(html.contains("No such host."), "{html}");
    // Nor does the create form, in any of these (review P194-C3).
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 409);
    assert_eq!(create(&s2.app, &c2, "demo-local").await.0, 409);
    assert_eq!(create(&s3.app, &c3, "demo-local").await.0, 409);
    assert_eq!(create(&s3.app, &c3, "demo-nowhere").await.0, 409);
    // None of these made a key.
    for x in [&s, &s2, &s3] {
        assert!(x.app.store.host_request_keys().unwrap().is_empty());
    }
}

#[tokio::test]
async fn bundle_page_shows_the_exact_bundle_and_makes_the_key_once() {
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &["demo"], None);
    let c = owner_client(&s.app).await;
    let (_, html) = page(&s.app, &c, "/monitoring").await;
    assert!(
        html.contains("href=\"/hosts/demo-local/install\""),
        "{html}"
    );
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    // Without a key the page offers the form that makes one, and makes
    // none itself (review P194-C3).
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200, "{html}");
    assert!(
        html.contains(r#"<form method="post" action="/hosts/demo-local/install">"#),
        "{html}"
    );
    assert!(html.contains("Create install bundle"), "{html}");
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    let (st, location) = create(&s.app, &c, "demo-local").await;
    assert_eq!((st, location.as_str()), (303, "/hosts/demo-local/install"));
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200, "{html}");
    assert!(!html.contains("Create install bundle"), "{html}");
    let text = unescape(&html);
    let key = the_key(&s);
    let sha = sha256_hex(&wrapper_bytes());
    let xfer = sha256_hex(&helper_bytes());
    // The sudoers line, exactly as DESIGN 14.4 has it.
    assert!(
        text.contains(
            "update-desk ALL=(root) NOPASSWD: /usr/local/libexec/update-desk/ud-root \"\""
        ),
        "{text}"
    );
    assert!(text.contains(&sha), "{text}");
    assert!(text.contains(&xfer), "{text}");
    assert!(text.contains("/etc/update-desk/request-key"), "{text}");
    assert!(text.contains(&key), "the page shows the key");
    assert!(text.contains("sudo sh ./update-desk-install-demo-local.sh ./ud-root ./ud-xfer"));
    assert!(
        html.contains(r#"href="/hosts/demo-local/install/ud-xfer" download="ud-xfer""#),
        "{html}"
    );
    assert!(text.contains("enabled for: update-desk, demo"), "{text}");
    for p in [
        "/etc/update-desk/npm-user.npmrc",
        "/etc/update-desk/npm-global.npmrc",
        "/etc/update-desk/docker/config.json",
        r#"{"cliPluginsExtraDirs":["/usr/libexec/docker/cli-plugins"]}"#,
        "/etc/sudoers.d/update-desk",
        "/var/lib/update-desk/debs/",
        "/usr/bin/systemd-run",
        "/usr/local/libexec/update-desk/ud-xfer",
        "the release account helper (SHA-256",
        "holds no wrapper yet",
    ] {
        assert!(text.contains(p), "{p}: {text}");
    }
    // The script is the bundle's, with this key, the record's accounts
    // and the offered wrapper's SHA-256.
    let per_user = vec!["demo".to_owned()];
    let want = Bundle {
        host_id: "demo-local",
        dedicated: "update-desk",
        per_user: &per_user,
        wrapper_sha256: &sha,
        xfer_sha256: &xfer,
        request_key: &key,
        // A local host: the bundle does not separate the accounts (PLAN
        // Task 28b Part 1; decision 51's account is a later part).
        seal: None,
    }
    .script()
    .unwrap();
    assert!(
        text.contains("This bundle does not create Pi's account apart from update-desk"),
        "{text}"
    );
    let at = text.find("#!/bin/sh").expect("the script on the page");
    let shown = &text.as_bytes()[at..];
    let n = shown
        .iter()
        .zip(want.as_bytes())
        .take_while(|(a, b)| a == b)
        .count();
    assert!(
        n == want.len(),
        "the page shows the script; it differs at byte {n}: {:?} vs {:?}",
        String::from_utf8_lossy(&shown[n.saturating_sub(40)..(n + 60).min(shown.len())]),
        String::from_utf8_lossy(&want.as_bytes()[n.saturating_sub(40)..(n + 60).min(want.len())])
    );
    let link = script_link(&page(&s.app, &c, "/hosts/demo-local/install").await.1);
    let (st, body, disposition) = get(&s.app, &c, &link).await;
    assert_eq!(st, 200);
    assert_eq!(String::from_utf8(body).unwrap(), want);
    assert_eq!(
        disposition,
        "attachment; filename=\"update-desk-install-demo-local.sh\""
    );
    let (st, body, disposition) = get(&s.app, &c, "/hosts/demo-local/install/ud-root").await;
    assert_eq!(st, 200);
    assert_eq!(body, wrapper_bytes());
    assert_eq!(disposition, "attachment; filename=\"ud-root\"");
    let (st, body, disposition) = get(&s.app, &c, "/hosts/demo-local/install/ud-xfer").await;
    assert_eq!(st, 200);
    assert_eq!(body, helper_bytes());
    assert_eq!(disposition, "attachment; filename=\"ud-xfer\"");
    // The key is made once: created and shown again, it is the same.
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 303);
    let (_, again) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(unescape(&again).contains(&key));
    assert_eq!(s.app.store.host_request_keys().unwrap().len(), 1);
    assert_eq!(the_key(&s), key);
    assert!(s.app.state.redactor().contains_secret(&key));
    // The record's wrapper is compared with the offered one, which is the
    // desk's trusted release.
    record(
        &s.app,
        &["demo"],
        Some(WrapperInstall {
            version: "0.1.0".into(),
            sha256: sha.clone(),
        }),
    );
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(
        unescape(&html).contains("the desk's trusted release, with the offered release"),
        "{html}"
    );
    record(
        &s.app,
        &["demo"],
        Some(WrapperInstall {
            version: "0.0.9".into(),
            sha256: "ef".repeat(32),
        }),
    );
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    let text = unescape(&html);
    assert!(
        text.contains(
            "which is not the desk's current release, so its root-needing items are monitor only"
        ),
        "{text}"
    );
}

#[tokio::test]
async fn the_key_is_shown_nowhere_else() {
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 303);
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    let key = the_key(&s);
    assert!(html.contains(&key));
    for p in [
        "/",
        "/monitoring",
        "/settings",
        "/batches",
        "/api/status",
        "/api/discovery/hosts/demo-local",
        "/api/settings/assistant",
        "/api/assistant/transcript",
    ] {
        let (_, body, _) = get(&s.app, &c, p).await;
        let body = String::from_utf8_lossy(&body);
        assert!(!body.contains(&key), "{p} shows the key");
    }
    // The capability re-check's answer does not carry it either.
    let (_, html) = page(&s.app, &c, "/monitoring").await;
    let (_, v, text) = call(
        &s.app,
        &c,
        &csrf_of(&html),
        Method::POST,
        "/api/hosts/demo-local/capability",
        json!({}),
    )
    .await;
    assert!(!text.contains(&key), "{v}");
}

#[tokio::test]
async fn with_a_password_the_key_needs_it_entered_recently() {
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    s.app.clock.advance(Duration::from_secs(11 * 60));
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200);
    assert!(html.contains("data-reauth-reload"), "{html}");
    assert!(
        s.app.store.host_request_keys().unwrap().is_empty(),
        "no key is made before the password is entered"
    );
    let (st, body, _) = get(&s.app, &c, "/hosts/demo-local/install/script").await;
    assert_eq!(st, 403);
    assert!(String::from_utf8_lossy(&body).starts_with("Enter your password again"));
    // Creating the bundle needs it too (review P194-C3).
    let (st, _) = create(&s.app, &c, "demo-local").await;
    assert_eq!(st, 403);
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    // The wrapper holds no secret.
    let (st, _, _) = get(&s.app, &c, "/hosts/demo-local/install/ud-root").await;
    assert_eq!(st, 200);
    let (s2, _, _) = call(
        &s.app,
        &c,
        &csrf_of(&html),
        Method::POST,
        "/api/reauth",
        json!({ "password": PASSWORD }),
    )
    .await;
    assert_eq!(s2, 200);
    // Entered: still no key until the form is posted.
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(html.contains("Create install bundle"), "{html}");
    let (st, _, _) = get(&s.app, &c, "/hosts/demo-local/install/script").await;
    assert_eq!(st, 404);
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 303);
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(html.contains(&the_key(&s)), "{html}");
    let (st, _, _) = get(&s.app, &c, &script_link(&html)).await;
    assert_eq!(st, 200);
}

/// Owner decision 52 (audit A-M1 named this page): without a password
/// nothing counts as recent authentication, so a viewer never reads a
/// host's request key: the page shows neither the key nor the form, the
/// script download is refused, and so are making a key and the
/// network-storage setting.
#[tokio::test]
async fn without_a_password_the_install_page_shows_no_key() {
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 303);
    let key = the_key(&s);
    // `update-desk auth reset`: back to no password.
    s.app.store.reset_password().unwrap();
    let c = open_client(&s.app).await;
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200);
    let shown = unescape(&html);
    assert!(!shown.contains(&key), "the key is shown");
    assert!(shown.contains("for viewing only"), "{shown}");
    assert!(!html.contains("Create install bundle"), "{html}");
    let r = c
        .get(format!("{}/hosts/demo-local/install/script", s.app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(
        r.headers()
            .get(ud_web::REFUSAL_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some("password_required")
    );
    assert!(!r.text().await.unwrap().contains(&key));
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 403);
    let token = csrf_of(&html);
    let r = c
        .post(format!("{}/hosts/demo-local/user-storage", s.app.base))
        .headers(same_origin(&s.app))
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(format!("csrf={token}&network=on"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(!s.app.store.user_files_on_network("demo-local").unwrap());
    // The wrapper and the helper hold no secret.
    let (st, _, _) = get(&s.app, &c, "/hosts/demo-local/install/ud-root").await;
    assert_eq!(st, 200);
}

/// Review P194-C3: `GET` and `HEAD` only retrieve. Neither the page nor
/// the script download makes a key; the create form is a `POST` the CSRF
/// guard checks, so a cross-site one, one from no origin, or one without
/// the session's token makes nothing.
#[tokio::test]
async fn only_a_same_origin_post_with_the_token_makes_the_key() {
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    for p in ["", "/script", "/ud-root", "/ud-xfer"] {
        let url = format!("{}/hosts/demo-local/install{p}", s.app.base);
        let r = c.head(&url).send().await.unwrap();
        assert!(r.status().as_u16() < 500, "{p}");
        let (st, _, _) = get(&s.app, &c, &format!("/hosts/demo-local/install{p}")).await;
        let want = if p == "/script" { 404 } else { 200 };
        assert_eq!(st, want, "{p}");
    }
    assert!(
        s.app.store.host_request_keys().unwrap().is_empty(),
        "GET and HEAD made a key"
    );
    // Cross-site, as a navigation from another site would send it.
    let mut cross = reqwest::header::HeaderMap::new();
    cross.insert("origin", "https://attacker.example".parse().unwrap());
    cross.insert("sec-fetch-site", "cross-site".parse().unwrap());
    let (st, _) = create_install_bundle(&s.app, &c, "demo-local", cross, None).await;
    assert_eq!(st, 403);
    // The right origin but another site's fetch.
    let mut other = same_origin(&s.app);
    other.insert("sec-fetch-site", "cross-site".parse().unwrap());
    let (st, _) = create_install_bundle(&s.app, &c, "demo-local", other, None).await;
    assert_eq!(st, 403);
    // No origin at all.
    let (st, _) = create_install_bundle(
        &s.app,
        &c,
        "demo-local",
        reqwest::header::HeaderMap::new(),
        None,
    )
    .await;
    assert_eq!(st, 403);
    // Same origin, without the token or with another.
    for token in ["", "not-the-token"] {
        let (st, _) =
            create_install_bundle(&s.app, &c, "demo-local", same_origin(&s.app), Some(token)).await;
        assert_eq!(st, 403, "{token:?}");
    }
    // Another browser's session (no cookie): refused too.
    let (st, _) = create_install_bundle(
        &s.app,
        &client(),
        "demo-local",
        same_origin(&s.app),
        Some("x"),
    )
    .await;
    assert_eq!(st, 403);
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    // The page's own form makes it.
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 303);
    assert_eq!(s.app.store.host_request_keys().unwrap().len(), 1);
}

/// What a stale record's install page and downloads answer (review
/// P194-C2): the page's text.
async fn stale(app: &App, c: &reqwest::Client, what: &str) -> String {
    let (_, html) = page(app, c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("settings (its login, address or per-user accounts) changed"),
        "{what}: {text}"
    );
    assert!(!text.contains("Create install bundle"), "{what}");
    assert!(!text.contains("ALL=(root)"), "{what}");
    assert_eq!(create(app, c, "demo-remote").await.0, 409, "{what}");
    for p in ["script", "ud-root", "ud-xfer"] {
        let (st, _, _) = get(app, c, &format!("/hosts/demo-remote/install/{p}")).await;
        assert_eq!(st, 404, "{what}: {p}");
    }
    text
}

/// Review P194-C2: a capability record made under other host settings
/// than the host card's now (another dedicated login, destination or
/// per-user account) gives no bundle, and no key is made for it; once the
/// key exists, such a record does not show it.
#[tokio::test]
async fn a_record_under_other_host_settings_gives_no_bundle() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    let host = |user: &str, address: &str, per_user: &str| {
        json!({
            "expected_rev": catalog_rev(&s.app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": user, "host": address, "port": 22,
            "accounts": [{ "user": per_user }],
        })
    };
    let enrolment = |user: &str, address: &str, per_user: &str| HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: address.into(),
            port: 22,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: vec![
            EnrolledAccount {
                name: user.into(),
                dedicated: true,
                login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.into(),
                user_manager: true,
            },
            EnrolledAccount {
                name: per_user.into(),
                dedicated: false,
                login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.into(),
                user_manager: true,
            },
        ],
        exploration_roots: Vec::new(),
        account_homes: Some(Vec::new()),
        capability: HostCapability {
            systemd: true,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t0(),
            separation: None,
            separation_result: None,
        },
    };
    let (st, v) = api(
        &s.app,
        &c,
        &csrf,
        "/api/hosts",
        host("deploy", "demo-remote.example", "demo"),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    record_for(&s.app, enrolment("deploy", "demo-remote.example", "demo"));
    let (_, html) = page(&s.app, &c, "/hosts/demo-remote/install").await;
    assert!(html.contains("Create install bundle"), "{html}");
    // Another dedicated account.
    let (st, v) = api(
        &s.app,
        &c,
        &csrf,
        "/api/hosts",
        host("deploy2", "demo-remote.example", "demo"),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    stale(&s.app, &c, "dedicated account").await;
    assert!(
        s.app
            .store
            .host_request_key("demo-remote")
            .unwrap()
            .is_none()
    );
    // Another destination, after a record under the previous change.
    record_for(&s.app, enrolment("deploy2", "demo-remote.example", "demo"));
    let (st, v) = api(
        &s.app,
        &c,
        &csrf,
        "/api/hosts",
        host("deploy2", "demo-remote2.example", "demo"),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    stale(&s.app, &c, "destination").await;
    assert!(
        s.app
            .store
            .host_request_key("demo-remote")
            .unwrap()
            .is_none()
    );
    // Another per-user account.
    record_for(&s.app, enrolment("deploy2", "demo-remote2.example", "demo"));
    assert_eq!(
        create(&s.app, &c, "demo-remote").await.0,
        303,
        "current again"
    );
    let slot = s
        .app
        .store
        .host_request_key("demo-remote")
        .unwrap()
        .unwrap();
    let key = plain_of(&s.mem.get(&slot.slot).unwrap());
    let (_, html) = page(&s.app, &c, "/hosts/demo-remote/install").await;
    assert!(
        unescape(&html).contains("deploy2 ALL=(root) NOPASSWD"),
        "{html}"
    );
    assert!(
        unescape(&html).contains("enabled for: deploy2, demo"),
        "{html}"
    );
    let (st, v) = api(
        &s.app,
        &c,
        &csrf,
        "/api/hosts",
        host("deploy2", "demo-remote2.example", "other"),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    let text = stale(&s.app, &c, "per-user account").await;
    assert!(!text.contains(&key), "a stale record does not show the key");
}

/// Review P422 finding 1b (P423): enrolling a suspended host again, the
/// way out its suspension names, through the key it trusts and with the
/// machine id recorded for it, asks its wrapper with the host's key as a
/// Re-check does, so the record it writes observes the wrapper.
#[tokio::test]
async fn enrolling_a_suspended_host_again_asks_its_wrapper() {
    let mem = Arc::new(MemoryStore::new());
    let app = start(Options {
        fake_ssh: true,
        pi_updates: true,
        root_wrapper: Some(wrapper_bytes()),
        account_helper: Some(helper_bytes()),
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let deploy = login_identity(&app, "deploy_ed25519", KEY_C);
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": deploy,
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy"],
    );
    let p = fake_home(&app).join("probe");
    std::fs::write(p.join("systemd-version"), "systemd 257 (257.9-1)\n").unwrap();
    std::fs::write(p.join("machine-id"), "0123456789abcdef0123456789abcdef\n").unwrap();
    let enrol = async || {
        let (st, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
        assert_eq!(st, 200, "{v}");
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/enroll/confirm",
            json!({ "token": v["token"] }),
        )
        .await
    };
    assert_eq!(enrol().await.0, 200);
    assert_eq!(create(&app, &c, "demo-remote").await.0, 303);
    let slot = app.store.host_request_key("demo-remote").unwrap().unwrap();
    let key = plain_of(&mem.get(&slot.slot).unwrap());
    let _sealer = seal_wrapper_answers(&p, &key);
    let sha = sha256_hex(&wrapper_bytes());
    std::fs::write(
        p.join("wrapper-answer"),
        json!({
            "wrapper": {"version": "0.1.0", "sha256": sha},
            "reply": {"request_id": "@RID@", "state": "unknown"},
        })
        .to_string(),
    )
    .unwrap();
    let recheck = || {
        api(
            &app,
            &c,
            &csrf,
            "/api/hosts/demo-remote/capability",
            json!({}),
        )
    };
    let (st, v) = recheck().await;
    assert_eq!(
        (st, &v["capability"]["wrapper"]),
        (200, &json!("installed")),
        "{v}"
    );
    std::fs::remove_file(p.join("machine-id")).unwrap();
    assert_ne!(recheck().await.0, 200);
    assert!(app.store.machine_suspended("demo-remote").unwrap());
    std::fs::write(p.join("machine-id"), "0123456789abcdef0123456789abcdef\n").unwrap();
    let (st, v) = enrol().await;
    assert_eq!(
        (st, &v["capability"]["wrapper"], &v["machine"]),
        (200, &json!("installed"), &serde_json::Value::Null),
        "{v}"
    );
}

/// Through the fake `ssh` (PLAN Task 27 Part E): once the bundle made the
/// key, a re-check signs a `status`, sends it through `sudo -n` as the
/// dedicated login, and records the wrapper that answers, trusted when it
/// is the desk's trusted release; an older release is recorded but not
/// trusted (review P194-C1); a test build is not recorded.
#[tokio::test]
async fn recheck_records_the_wrapper_that_answers_with_the_key() {
    let mem = Arc::new(MemoryStore::new());
    let app = start(Options {
        fake_ssh: true,
        pi_updates: true,
        root_wrapper: Some(wrapper_bytes()),
        account_helper: Some(helper_bytes()),
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let deploy = login_identity(&app, "deploy_ed25519", KEY_C);
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": deploy,
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy"],
    );
    let p = fake_home(&app).join("probe");
    std::fs::write(p.join("systemd-version"), "systemd 257 (257.9-1)\n").unwrap();
    let (st, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    // No key yet: the wrapper is not asked.
    assert!(!p.join("last-frame").exists());
    assert!(
        v["capability"]["wrapper_note"]
            .as_str()
            .unwrap()
            .contains("no request key"),
        "{v}"
    );
    // The bundle makes the key; the owner installs it (here: the fake
    // wrapper answers), then re-checks.
    assert_eq!(create(&app, &c, "demo-remote").await.0, 303);
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    assert!(html.contains("deploy ALL=(root) NOPASSWD"), "{html}");
    let slot = app.store.host_request_key("demo-remote").unwrap().unwrap();
    let key = plain_of(&mem.get(&slot.slot).unwrap());
    // The fake wrapper seals its answers under the host's key (review
    // P226-C1).
    let _sealer = seal_wrapper_answers(&p, &key);
    let sha = sha256_hex(&wrapper_bytes());
    std::fs::write(
        p.join("wrapper-answer"),
        json!({
            "wrapper": {"version": "0.1.0", "sha256": sha},
            "reply": {"request_id": "@RID@", "state": "unknown"},
        })
        .to_string(),
    )
    .unwrap();
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "installed", "{v}");
    assert_eq!(v["capability"]["wrapper_sha256"], sha.as_str(), "{v}");
    assert_eq!(v["capability"]["wrapper_trusted"], true, "{v}");
    assert_eq!(v["new_revision"], true, "{v}");
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(
        e.enrolment.capability.actionable_wrapper(),
        Some(&WrapperInstall {
            version: "0.1.0".into(),
            sha256: sha.clone(),
        })
    );
    // What was sent is a `status` signed with the host's key.
    let frame = std::fs::read(p.join("last-frame")).unwrap();
    let k = ud_root_proto::message::parse_hex32(key.as_bytes()).unwrap();
    let m = ud_root_proto::decode(&frame, &k).unwrap();
    assert_eq!(m.kind, ud_root_proto::Kind::Status);
    assert_eq!(m.host_id, "demo-remote");
    assert!(probe_calls(&app).iter().any(|c| c.starts_with("deploy ")
        && c.ends_with("'sudo' '-n' '/usr/local/libexec/update-desk/ud-root'")),);
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    assert!(html.contains("with the offered release"), "{html}");
    // Review P194-C1: an older release answering the same protocol is
    // recorded as observed, but not trusted, so not actionable.
    let older = "ef".repeat(32);
    std::fs::write(
        p.join("wrapper-answer"),
        json!({
            "wrapper": {"version": "0.0.9", "sha256": older},
            "reply": {"request_id": "@RID@", "state": "unknown"},
        })
        .to_string(),
    )
    .unwrap();
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "not_current", "{v}");
    assert_eq!(v["capability"]["wrapper_trusted"], false, "{v}");
    assert_eq!(v["capability"]["wrapper_sha256"], older.as_str(), "{v}");
    assert!(
        v["capability"]["wrapper_note"]
            .as_str()
            .unwrap()
            .contains("not the desk's current release; run the install command again"),
        "{v}"
    );
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(
        e.enrolment
            .capability
            .wrapper
            .as_ref()
            .map(|w| (w.version.as_str(), w.sha256.as_str())),
        Some(("0.0.9", older.as_str())),
        "observed as it reported itself"
    );
    assert_eq!(e.enrolment.capability.actionable_wrapper(), None);
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    assert!(
        unescape(&html).contains("which is not the desk's current release"),
        "{html}"
    );
    // A test build answering is not recorded.
    std::fs::write(
        p.join("wrapper-answer"),
        json!({
            "wrapper": {"version": "0.1.0", "sha256": sha},
            "test_hooks": true,
            "reply": {"request_id": "@RID@", "state": "unknown"},
        })
        .to_string(),
    )
    .unwrap();
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_ne!(v["capability"]["wrapper"], "installed", "{v}");
    assert!(
        v["capability"]["wrapper_note"]
            .as_str()
            .unwrap()
            .contains("test build"),
        "{v}"
    );
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(e.enrolment.capability.wrapper, None);
    // Below systemd 240 the wrapper is not asked.
    std::fs::remove_file(p.join("last-frame")).unwrap();
    std::fs::write(p.join("systemd-version"), "systemd 239\n").unwrap();
    let (_, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/capability",
        json!({}),
    )
    .await;
    assert!(!p.join("last-frame").exists());
    assert!(
        v["capability"]["wrapper_note"]
            .as_str()
            .unwrap()
            .contains("older than 240"),
        "{v}"
    );
}

/// PLAN Task 28b Part 1, through the fake `ssh`: on an SSH host whose
/// login names its identity file, the bundle creates Pi's account and
/// seals the control account with that login's public key; the record
/// holds Pi's account only once the wrapper, asked as root, finds the
/// accounts separated with that key, and Pi's account answers through its
/// own login. A breach the wrapper reports, or a sealed key that is not
/// the login's, is no separation, with the reason.
#[tokio::test]
async fn recheck_records_pis_account_once_the_wrapper_finds_the_accounts_separated() {
    let mem = Arc::new(MemoryStore::new());
    let app = start(Options {
        fake_ssh: true,
        pi_updates: true,
        root_wrapper: Some(wrapper_bytes()),
        account_helper: Some(helper_bytes()),
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (deploy, deploy_key) = login_identity_generated(&app, "deploy_ed25519");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": deploy,
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy", "deploy-pi"],
    );
    let p = fake_home(&app).join("probe");
    std::fs::write(p.join("systemd-version"), "systemd 257 (257.9-1)\n").unwrap();
    let (st, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["capability"]["separation"],
        serde_json::Value::Null,
        "{v}"
    );
    assert!(
        v["capability"]["separation_note"]
            .as_str()
            .unwrap()
            .contains("Pi's account is not in place: it is confirmed only by the desk's trusted root wrapper"),
        "{v}"
    );
    // The bundle: Pi's account and the login's key, sealed with restrict.
    assert_eq!(create(&app, &c, "demo-remote").await.0, 303);
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    let body = deploy_key.split_whitespace().nth(1).unwrap();
    let sealed = format!("restrict ssh-ed25519 {body}\n");
    assert!(
        text.contains("deploy-pi (Pi's account; the script creates it)"),
        "{text}"
    );
    assert!(text.contains("The script also creates deploy-pi"), "{text}");
    assert!(text.contains("/etc/update-desk/accounts"), "{text}");
    assert!(text.contains("~deploy/.ssh/authorized_keys"), "{text}");
    assert!(
        text.contains(&format!("restrict ssh-ed25519 {body}")),
        "{text}"
    );
    let link = script_link(&page(&app, &c, "/hosts/demo-remote/install").await.1);
    let (st, script, _) = get(&app, &c, &link).await;
    assert_eq!(st, 200);
    let script = String::from_utf8(script).unwrap();
    assert!(script.contains("seal='yes'"), "{script}");
    assert!(script.contains("pi='deploy-pi'"), "{script}");
    assert!(script.contains(&format!("authorized_keys='restrict ssh-ed25519 {body}'")));
    let slot = app.store.host_request_key("demo-remote").unwrap().unwrap();
    let key = plain_of(&mem.get(&slot.slot).unwrap());
    let _sealer = seal_wrapper_answers(&p, &key);
    let sha = sha256_hex(&wrapper_bytes());
    let answer = |accounts: serde_json::Value| {
        std::fs::write(
            p.join("wrapper-answer"),
            json!({
                "wrapper": {"version": "0.1.0", "sha256": sha},
                "reply": {"request_id": "@RID@", "state": "unknown"},
                "accounts": accounts,
            })
            .to_string(),
        )
        .unwrap();
    };
    let names = json!({"control": "deploy", "pi": "deploy-pi"});
    // Separated: the record holds Pi's account, its login the dedicated
    // login's key, its user manager answering.
    answer(json!({
        "accounts": names,
        "authorized_keys_sha256": sha256_hex(sealed.as_bytes()),
    }));
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "installed", "{v}");
    assert_eq!(
        v["capability"]["separation"]["pi_account"], "deploy-pi",
        "{v}"
    );
    assert_eq!(v["capability"]["separation"]["user_manager"], true, "{v}");
    assert_eq!(
        v["capability"]["separation_note"],
        serde_json::Value::Null,
        "{v}"
    );
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    let sep = e.enrolment.capability.separation.clone().unwrap();
    assert_eq!(sep.login_key_id, e.enrolment.accounts[0].login_key_id);
    assert!(
        probe_calls(&app)
            .iter()
            .any(|c| c.starts_with("deploy-pi ") && c.contains("'id' '-un'")),
        "Pi's account is asked through its own login"
    );
    // Each way short of it records no separation, and says why.
    for (accounts, why) in [
        (
            json!({"breach": "not_sealed", "detail": "/home/deploy/.bashrc"}),
            "Pi's account is not in place: the control account's home is not sealed",
        ),
        (
            json!({"accounts": names, "authorized_keys_sha256": "ab".repeat(32)}),
            "authorized_keys is not the desk's login key alone",
        ),
        (
            json!({
                "accounts": {"control": "deploy", "pi": "deploy-pi", "users": ["alice"]},
                "authorized_keys_sha256": sha256_hex(sealed.as_bytes()),
            }),
            "the accounts installed on the host are not this host's",
        ),
        (
            json!({"breach": "no_accounts_file"}),
            "the host has no accounts file",
        ),
    ] {
        answer(accounts);
        let (st, v) = recheck(&app, &c, &csrf).await;
        assert_eq!(st, 200, "{v}");
        assert_eq!(
            v["capability"]["separation"],
            serde_json::Value::Null,
            "{why}: {v}"
        );
        assert!(
            v["capability"]["separation_note"]
                .as_str()
                .unwrap()
                .contains(why),
            "{why}: {v}"
        );
        let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
        assert_eq!(e.enrolment.capability.separation, None, "{why}");
    }
    // Review P260-C1: a new private key beside the old `.pub`: no seal is
    // offered, the page says why, and the separation is not recorded.
    let (spare, _) = login_identity_generated(&app, "spare_ed25519");
    let original = std::fs::read(&deploy).unwrap();
    let sealed_link = script_link(&page(&app, &c, "/hosts/demo-remote/install").await.1);
    std::fs::copy(&spare, &deploy).unwrap();
    // Review P417 item 3: the link of the page that showed the sealed
    // script names that script; once the script would read otherwise, it
    // is refused, visibly, with nothing to save.
    let (st, body, disposition) = get(&app, &c, &sealed_link).await;
    assert_eq!(st, 409, "{}", String::from_utf8_lossy(&body));
    assert!(disposition.is_empty(), "{disposition}");
    assert!(!String::from_utf8_lossy(&body).contains("seal="));
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("not the public half of its private key"),
        "{text}"
    );
    assert!(
        !text.contains("The script also creates deploy-pi"),
        "{text}"
    );
    let link = script_link(&page(&app, &c, "/hosts/demo-remote/install").await.1);
    let (_, script, _) = get(&app, &c, &link).await;
    assert!(String::from_utf8(script).unwrap().contains("seal='no'"));
    let (_, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(
        v["capability"]["separation"],
        serde_json::Value::Null,
        "{v}"
    );
    assert!(
        v["capability"]["separation_note"]
            .as_str()
            .unwrap()
            .contains("not the public half of its private key"),
        "{v}"
    );
    // Review P261-C1: the pair replaced after enrolment, both files: the
    // desk holds the new key, but the record was made with the old one, so
    // no seal until a re-check logs in with the new key.
    let original_pub = std::fs::read(format!("{deploy}.pub")).unwrap();
    std::fs::copy(format!("{spare}.pub"), format!("{deploy}.pub")).unwrap();
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("The login's key changed since the host's capability record was made"),
        "{text}"
    );
    let link = script_link(&page(&app, &c, "/hosts/demo-remote/install").await.1);
    let (_, script, _) = get(&app, &c, &link).await;
    assert!(String::from_utf8(script).unwrap().contains("seal='no'"));
    // Review P261-C1: the files as enrolled, but the private key damaged
    // (its header still names the key): the signature fails.
    std::fs::write(format!("{deploy}.pub"), &original_pub).unwrap();
    {
        let text = String::from_utf8(original.clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // An Ed25519 file's fourth base64 line lies in its private key
        // bytes; one character of it changed.
        let mut damaged: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
        let mut chars: Vec<char> = damaged[4].chars().collect();
        chars[35] = if chars[35] == 'A' { 'B' } else { 'A' };
        damaged[4] = chars.into_iter().collect();
        std::fs::write(&deploy, damaged.join("\n") + "\n").unwrap();
        std::fs::set_permissions(
            &deploy,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600),
        )
        .unwrap();
    }
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("could not sign with the login key's private key file"),
        "{text}"
    );
    assert!(
        !text.contains("The script also creates deploy-pi"),
        "{text}"
    );
    std::fs::write(&deploy, &original).unwrap();
    std::fs::set_permissions(
        &deploy,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600),
    )
    .unwrap();
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    assert!(
        unescape(&html).contains("The script also creates deploy-pi"),
        "restored"
    );
    // Pi's account not answering as itself through its login.
    answer(json!({
        "accounts": names,
        "authorized_keys_sha256": sha256_hex(sealed.as_bytes()),
    }));
    std::fs::write(p.join("as-deploy-pi"), "deploy\n").unwrap();
    let (_, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(
        v["capability"]["separation"],
        serde_json::Value::Null,
        "{v}"
    );
    assert!(
        v["capability"]["separation_note"]
            .as_str()
            .unwrap()
            .contains("did not answer as itself"),
        "{v}"
    );
}

async fn recheck(app: &App, c: &reqwest::Client, csrf: &str) -> (u16, serde_json::Value) {
    api(app, c, csrf, "/api/hosts/demo-remote/capability", json!({})).await
}

/// Review P194-C1: the trusted release is the desk's, kept in its store. A
/// restart without the release file keeps it, so a host that has it is
/// still recognised and actionable; a restart with another release
/// replaces it, withdraws the host's trust at once with a revision that
/// observes nothing new, and the install page says so.
#[tokio::test]
async fn the_trusted_release_outlives_its_file_and_a_new_one_withdraws_trust() {
    let mem = Arc::new(MemoryStore::new());
    let opts = |wrapper: Option<Vec<u8>>| Options {
        fake_ssh: true,
        pi_updates: true,
        root_wrapper: wrapper,
        account_helper: Some(helper_bytes()),
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    };
    let app = start(opts(Some(wrapper_bytes()))).await;
    let sha = sha256_hex(&wrapper_bytes());
    let t = app.store.trusted_wrapper().unwrap().unwrap();
    assert_eq!(
        (t.release.sha256.as_str(), t.previous),
        (sha.as_str(), None)
    );
    let c = owner_client(&app).await;
    let csrf = csrf_of(&page(&app, &c, "/monitoring").await.1);
    let deploy = login_identity(&app, "deploy_ed25519", KEY_C);
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": deploy,
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy"],
    );
    let p = fake_home(&app).join("probe");
    std::fs::write(p.join("systemd-version"), "systemd 257 (257.9-1)\n").unwrap();
    let (st, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(create(&app, &c, "demo-remote").await.0, 303);
    let slot = app.store.host_request_key("demo-remote").unwrap().unwrap();
    let _sealer = seal_wrapper_answers(&p, &plain_of(&mem.get(&slot.slot).unwrap()));
    std::fs::write(
        p.join("wrapper-answer"),
        json!({
            "wrapper": {"version": "0.1.0", "sha256": sha},
            "reply": {"request_id": "@RID@", "state": "unknown"},
        })
        .to_string(),
    )
    .unwrap();
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "installed", "{v}");
    let trusted_rev = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(
        trusted_rev
            .enrolment
            .capability
            .actionable_wrapper()
            .is_some()
    );
    // Restarted without the release file: no bundle to offer, but the
    // trusted release is kept, and a re-check still trusts the wrapper.
    let app = restart(app.stop().await, opts(None)).await;
    assert_eq!(
        app.store.trusted_wrapper().unwrap().unwrap().release.sha256,
        sha
    );
    let csrf = csrf_of(&page(&app, &c, "/monitoring").await.1);
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "installed", "{v}");
    assert_eq!(v["new_revision"], false, "{v}");
    let now = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(now.rev, trusted_rev.rev, "the revision did not move");
    assert_eq!(
        now.enrolment
            .capability
            .actionable_wrapper()
            .map(|w| w.sha256.as_str()),
        Some(sha.as_str())
    );
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(text.contains("No release wrapper is configured"), "{text}");
    assert!(
        text.contains(&format!(
            "The desk still trusts the release wrapper with SHA-256 {sha}"
        )),
        "{text}"
    );
    // Restarted with another release: trust is withdrawn from the host at
    // once, by the next revision, before any re-check.
    let mut newer = wrapper_bytes();
    newer.extend_from_slice(b" newer");
    let newer_sha = sha256_hex(&newer);
    let app = restart(app.stop().await, opts(Some(newer))).await;
    let t = app.store.trusted_wrapper().unwrap().unwrap();
    assert_eq!(t.release.sha256, newer_sha);
    assert_eq!(t.previous.map(|p| p.sha256), Some(sha.clone()));
    let withdrawn = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(withdrawn.rev, trusted_rev.rev + 1);
    assert_eq!(withdrawn.enrolment.capability.actionable_wrapper(), None);
    assert_eq!(
        withdrawn.enrolment.capability.wrapper,
        trusted_rev.enrolment.capability.wrapper
    );
    assert_eq!(
        app.store
            .host_enrolment_rev("demo-remote", trusted_rev.rev)
            .unwrap()
            .unwrap()
            .enrolment,
        now.enrolment,
        "the earlier revision is unchanged"
    );
    let (_, html) = page(&app, &c, "/hosts/demo-remote/install").await;
    let text = unescape(&html);
    assert!(
        text.contains(&format!("SHA-256 {newer_sha} replaced {sha}")),
        "{text}"
    );
    assert!(
        text.contains("which is not the desk's current release"),
        "{text}"
    );
    // The old wrapper answering again stays untrusted.
    let csrf = csrf_of(&page(&app, &c, "/monitoring").await.1);
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["capability"]["wrapper"], "not_current", "{v}");
}

/// PLAN Task 28 Part B2b: a bundle needs the release account helper beside
/// the wrapper. Without one, or with a test build of it (its own marker or
/// the wrapper's), there is no bundle, no download and no key, and the page
/// says why. The desk trusts the helper it read at start, keeps trusting it
/// across a start without the file (the page says so), and a start with
/// another helper replaces it, the page naming both.
#[tokio::test]
async fn a_bundle_needs_the_release_account_helper_which_the_desk_trusts() {
    // No helper configured.
    let s = setup_with(true, Some(wrapper_bytes()), None).await;
    record(&s.app, &[], None);
    let c = owner_client(&s.app).await;
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(
        html.contains("No release account helper is configured"),
        "{html}"
    );
    assert!(html.contains("--account-helper FILE"), "{html}");
    assert_eq!(create(&s.app, &c, "demo-local").await.0, 409);
    for p in ["ud-root", "ud-xfer", "script"] {
        let (st, _, _) = get(&s.app, &c, &format!("/hosts/demo-local/install/{p}")).await;
        assert_eq!(st, 404, "{p}");
    }
    assert!(s.app.store.host_request_keys().unwrap().is_empty());
    assert_eq!(s.app.store.trusted_xfer().unwrap(), None);
    // A test build of the helper, with its marker or the wrapper's.
    for marker in [
        &b"UD-XFER-TEST-HOOKS-BUILT"[..],
        b"UD-ROOT-TEST-HOOKS-BUILT",
    ] {
        let mut hooked = helper_bytes();
        hooked.extend_from_slice(marker);
        let s = setup_with(true, Some(wrapper_bytes()), Some(hooked)).await;
        record(&s.app, &[], None);
        let c = owner_client(&s.app).await;
        let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
        assert!(
            html.contains("The release account helper was refused"),
            "{html}"
        );
        assert!(html.contains("test hooks"), "{html}");
        assert_eq!(create(&s.app, &c, "demo-local").await.0, 409);
        let (st, _, _) = get(&s.app, &c, "/hosts/demo-local/install/ud-xfer").await;
        assert_eq!(st, 404);
        assert!(s.app.store.host_request_keys().unwrap().is_empty());
        assert_eq!(s.app.store.trusted_xfer().unwrap(), None, "not trusted");
    }
    // Trusted at start; kept by a start without the file.
    let mem = Arc::new(MemoryStore::new());
    let opts = |helper: Option<Vec<u8>>| Options {
        pi_updates: true,
        root_wrapper: Some(wrapper_bytes()),
        account_helper: helper,
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    };
    let app = start(opts(Some(helper_bytes()))).await;
    let sha = sha256_hex(&helper_bytes());
    let t = app.store.trusted_xfer().unwrap().unwrap();
    assert_eq!(
        (t.release.sha256.as_str(), t.previous),
        (sha.as_str(), None)
    );
    record(&app, &[], None);
    let c = owner_client(&app).await;
    assert_eq!(create(&app, &c, "demo-local").await.0, 303);
    let app = restart(app.stop().await, opts(None)).await;
    assert_eq!(
        app.store.trusted_xfer().unwrap().unwrap().release.sha256,
        sha
    );
    let (_, html) = page(&app, &c, "/hosts/demo-local/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("No release account helper is configured"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "The desk still trusts the account helper with SHA-256 {sha}"
        )),
        "{text}"
    );
    // Another helper replaces it; the page names both, and offers it.
    let mut newer = helper_bytes();
    newer.extend_from_slice(b" newer");
    let newer_sha = sha256_hex(&newer);
    let app = restart(app.stop().await, opts(Some(newer.clone()))).await;
    let t = app.store.trusted_xfer().unwrap().unwrap();
    assert_eq!(t.release.sha256, newer_sha);
    assert_eq!(t.previous.map(|p| p.sha256), Some(sha.clone()));
    let (_, html) = page(&app, &c, "/hosts/demo-local/install").await;
    let text = unescape(&html);
    assert!(
        text.contains("trusted account helper release changed on")
            && text.contains(&format!("SHA-256 {newer_sha} replaced {sha}")),
        "{text}"
    );
    assert!(text.contains(&newer_sha), "{text}");
    let (st, body, _) = get(&app, &c, "/hosts/demo-local/install/ud-xfer").await;
    assert_eq!((st, body), (200, newer));
}

/// Owner decision 50 (review P234): the host setting *user files are on
/// network storage* is off by default and shown on the host's page with
/// its form; only the owner changes it, with the session and the CSRF
/// guard: a `POST` without the form's token, from another origin, or
/// without a session is refused and changes nothing; with them it sets
/// and clears the setting.
#[tokio::test]
async fn only_the_owner_with_csrf_sets_the_network_storage_setting() {
    use reqwest::header::{CONTENT_TYPE, HeaderValue, ORIGIN};
    let s = setup(true, Some(wrapper_bytes())).await;
    record(&s.app, &["demo"], None);
    let c = owner_client(&s.app).await;
    let (st, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert_eq!(st, 200, "{html}");
    assert!(
        html.contains(r#"<form method="post" action="/hosts/demo-local/user-storage""#),
        "{html}"
    );
    assert!(html.contains("User files are on network storage"), "{html}");
    assert!(!html.contains(r#"name="network" checked"#), "{html}");
    assert!(!s.app.store.user_files_on_network("demo-local").unwrap());
    let token = csrf_of(&html);
    let at = destination_of(&html);
    let post = |c: &reqwest::Client, headers: reqwest::header::HeaderMap, body: String| {
        let req = c
            .post(format!("{}/hosts/demo-local/user-storage", s.app.base))
            .headers(headers)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body);
        async move { req.send().await.unwrap().status().as_u16() }
    };
    // Refused: no token, a wrong one, another origin, no session.
    let mut other = same_origin(&s.app);
    other.insert(ORIGIN, HeaderValue::from_static("http://elsewhere.example"));
    let fresh = client();
    for (who, status) in [
        (
            "no token",
            post(&c, same_origin(&s.app), "network=on".into()).await,
        ),
        (
            "wrong token",
            post(
                &c,
                same_origin(&s.app),
                format!("csrf={}x&network=on", token),
            )
            .await,
        ),
        (
            "other origin",
            post(&c, other, format!("csrf={token}&network=on")).await,
        ),
        (
            "no session",
            post(
                &fresh,
                same_origin(&s.app),
                format!("csrf={token}&network=on"),
            )
            .await,
        ),
    ] {
        assert_eq!(status, 403, "{who}");
        assert!(
            !s.app.store.user_files_on_network("demo-local").unwrap(),
            "{who}"
        );
    }
    // The owner, with the token: on, shown checked; then off again.
    assert_eq!(
        post(
            &c,
            same_origin(&s.app),
            format!("csrf={token}&destination={at}&network=on")
        )
        .await,
        303
    );
    assert!(s.app.store.user_files_on_network("demo-local").unwrap());
    let (_, html) = page(&s.app, &c, "/hosts/demo-local/install").await;
    assert!(html.contains(r#"name="network" checked"#), "{html}");
    assert_eq!(
        post(
            &c,
            same_origin(&s.app),
            format!("csrf={token}&destination={at}")
        )
        .await,
        303
    );
    assert!(!s.app.store.user_files_on_network("demo-local").unwrap());
    // An unknown host: refused, nothing stored.
    let r = c
        .post(format!("{}/hosts/demo-nowhere/user-storage", s.app.base))
        .headers(same_origin(&s.app))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!("csrf={token}&network=on"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 409);
    assert!(!s.app.store.user_files_on_network("demo-nowhere").unwrap());
}

/// `demo-remote`'s record for the separation tests (PLAN Task 28b Part 2
/// Batch 1.2): `deploy` dedicated and `alice` enrolled, the desk's trusted
/// release recorded when `wrapper`, Pi's account in place when `pi`, and
/// `result` bound to the host card as it is now and to this configuration.
fn seed_remote(
    app: &App,
    at: i64,
    wrapper: bool,
    pi: bool,
    result: Option<ud_core::enrolment::ResultOutcome>,
) -> Result<i64, ud_store::StoreError> {
    use ud_core::enrolment::{
        CheckedFacts, CheckedIdentity, EnrolledFacts, ProfileRef, ResultBinding, ResultOutcome,
        Separation, SeparationResult,
    };
    let account = |name: &str, dedicated| EnrolledAccount {
        name: name.into(),
        dedicated,
        login_key_id: "key-deploy".into(),
        user_manager: true,
    };
    let sha = sha256_hex(&wrapper_bytes());
    let mut e = HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: vec![account("alice", false), account("deploy", true)],
        exploration_roots: Vec::new(),
        account_homes: Some(Vec::new()),
        capability: HostCapability {
            systemd: true,
            wrapper: wrapper.then(|| WrapperInstall {
                version: "0.1.0".into(),
                sha256: sha.clone(),
            }),
            wrapper_trusted: wrapper,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t0() + chrono::Duration::seconds(at),
            separation: pi.then(|| Separation {
                pi_account: "deploy-pi".into(),
                login_key_id: "key-deploy".into(),
                user_manager: true,
            }),
            separation_result: None,
        },
    };
    let card = host_card(app, "demo-remote");
    if let Some(outcome) = result {
        let id = |name: &str, uid| CheckedIdentity {
            name: name.into(),
            uid,
            aliases: Vec::new(),
        };
        let passed = outcome == ResultOutcome::Passed;
        let r = SeparationResult {
            outcome,
            reasons: if passed {
                Vec::new()
            } else {
                vec![ud_core::separation::ROUTES_NOT_BUILT.into()]
            },
            profile: Some(ProfileRef {
                name: "debian13-stock".into(),
                version: 1,
                family: "cloud".into(),
            }),
            checked_at: Some(t0()),
            binding: ResultBinding {
                settings_sha256: ud_core::enrolment::settings_sha256(&card),
                configuration_sha256: e.configuration_sha256(),
                wrapper_sha256: sha,
            },
            facts: passed.then(|| CheckedFacts {
                control: id("deploy", 1001),
                pi: id("deploy-pi", 1002),
                enrolled: vec![EnrolledFacts {
                    name: "alice".into(),
                    uid: 1003,
                    aliases: Vec::new(),
                    admission: ud_core::admission::Admission::NoListedTrigger,
                }],
            }),
            system: passed.then(|| ud_core::enrolment::SystemFacts {
                transition_sha256: "cd".repeat(32),
                polkit: ud_root_proto::reply::PolkitFacts {
                    state: ud_root_proto::reply::PolkitState::NotInstalled,
                    process_start: None,
                    load_report: false,
                },
            }),
        };
        e.capability.separation_result = Some(r);
    }
    app.store.record_host_enrolment_for(&e, &card)
}

/// The Monitoring page's text, unescaped, after checking that neither it
/// nor the host's install page calls a host *separated* (the page scan,
/// PLAN Task 28b Part 2 Batch 1.2).
async fn scanned(app: &App, c: &reqwest::Client) -> String {
    let (st, html) = page(app, c, "/monitoring").await;
    assert_eq!(st, 200, "{html}");
    let (_, install) = page(app, c, "/hosts/demo-remote/install").await;
    let (_, local) = page(app, c, "/hosts/demo-local/install").await;
    for (what, h) in [
        ("monitoring", &html),
        ("install", &install),
        ("local", &local),
    ] {
        assert!(!says_separated(&unescape(h)), "{what}: {h}");
    }
    assert!(says_separated("the host is Separated"));
    assert!(!says_separated("a space-separated list"));
    unescape(&html)
}

/// Whether `text` calls something *separated* on its own: any
/// "separated" but the second half of a hyphenated compound (the install
/// script's "space-separated list"), case-insensitively.
fn says_separated(text: &str) -> bool {
    let t = text.to_lowercase();
    t.match_indices("separated")
        .any(|(i, _)| !t[..i].ends_with('-'))
}

/// DESIGN 15.6 (A9, Stage 1: hide), through the pages: whatever a host's
/// record holds (no wrapper, a Part 1 record alone, a refused result, the
/// desk's own machine), the Monitoring page shows the evidence label of its
/// readings where one applies (15.2.4's *Account evidence*) and no
/// separation wording, and no page calls the host *separated*. Each host's
/// page lists 15.1's limits of the desk's own updater.
#[tokio::test]
async fn a_host_row_shows_no_separation_wording() {
    use ud_core::enrolment::ResultOutcome;
    use ud_core::separation as sep;
    let s = setup(true, Some(wrapper_bytes())).await;
    let app = &s.app;
    let c = owner_client(app).await;
    let hidden = |text: &str| {
        for words in [
            "control separation",
            "watch-only",
            "Enrolled accounts:",
            "Unsupported or unknown",
            sep::PASSED_LABEL,
            sep::POLKIT_SCOPE,
            sep::LIMITS[0].text,
            sep::ROUTES_NOT_BUILT,
            "Part 2 gives it no result",
        ] {
            assert!(!text.contains(words), "{words}: {text}");
        }
    };
    seed_remote(app, 1, false, false, None).unwrap();
    let text = scanned(app, &c).await;
    assert!(text.contains(sep::TRANSPORT_EVIDENCE_LABEL), "{text}");
    hidden(&text);
    for host in ["demo-remote", "demo-local"] {
        let (_, install) = page(app, &c, &format!("/hosts/{host}/install")).await;
        let install = unescape(&install);
        for l in ud_core::update_row::UPDATER_LIMITS {
            assert!(install.contains(l), "{host}: {l}: {install}");
        }
        hidden(&install);
    }
    seed_remote(app, 2, true, true, None).unwrap();
    let text = scanned(app, &c).await;
    assert!(!text.contains(sep::TRANSPORT_EVIDENCE_LABEL), "{text}");
    hidden(&text);
    seed_remote(app, 3, true, true, Some(ResultOutcome::Refused)).unwrap();
    let text = scanned(app, &c).await;
    hidden(&text);
    let err = seed_remote(app, 4, true, true, Some(ResultOutcome::Passed)).unwrap_err();
    assert!(err.to_string().contains(sep::ROUTES_NOT_BUILT), "{err}");
    record(app, &["demo"], None);
    let text = scanned(app, &c).await;
    hidden(&text);
}

/// PLAN Task 28b Part 2 Batch 1's gate, through the re-check route with
/// the fake `ssh`: on a host whose accounts Part 1 put in place, a fully
/// valid separation check is recorded, and answered, as *refused: Part
/// 2's routes are not built yet*; an answer without one is *unknown*. The
/// API carries the state and its words, and never a pass.
#[tokio::test]
async fn recheck_records_a_valid_separation_check_as_refused_until_part_2s_routes() {
    let mem = Arc::new(MemoryStore::new());
    let app = start(Options {
        fake_ssh: true,
        pi_updates: true,
        root_wrapper: Some(wrapper_bytes()),
        account_helper: Some(helper_bytes()),
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (deploy, deploy_key) = login_identity_generated(&app, "deploy_ed25519");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote", "name": "Demo remote", "transport": "ssh",
            "user": "deploy", "host": "demo-remote.example", "port": 22,
            "identity": deploy,
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    fake_probe_host(
        &app,
        "deploy:x:1001:1001::/home/deploy:/bin/sh\n",
        &["deploy", "deploy-pi"],
    );
    let p = fake_home(&app).join("probe");
    std::fs::write(p.join("systemd-version"), "systemd 257 (257.9-1)\n").unwrap();
    let (st, v) = api(&app, &c, &csrf, "/api/hosts/demo-remote/enroll", json!({})).await;
    assert_eq!(st, 200, "{v}");
    let (st, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts/demo-remote/enroll/confirm",
        json!({ "token": v["token"] }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(create(&app, &c, "demo-remote").await.0, 303);
    let slot = app.store.host_request_key("demo-remote").unwrap().unwrap();
    let key = plain_of(&mem.get(&slot.slot).unwrap());
    let _sealer = seal_wrapper_answers(&p, &key);
    let sha = sha256_hex(&wrapper_bytes());
    let body = deploy_key.split_whitespace().nth(1).unwrap();
    let sealed = format!("restrict ssh-ed25519 {body}\n");
    let accounts = json!({
        "accounts": {"control": "deploy", "pi": "deploy-pi"},
        "authorized_keys_sha256": sha256_hex(sealed.as_bytes()),
    });
    let answer = |separation: Option<serde_json::Value>| {
        let mut a = json!({
            "wrapper": {"version": "0.1.0", "sha256": sha},
            "reply": {"request_id": "@RID@", "state": "unknown"},
            "accounts": accounts,
        });
        if let Some(s) = separation {
            a["separation"] = s;
        }
        std::fs::write(p.join("wrapper-answer"), a.to_string()).unwrap();
    };
    // A Part 1 answer alone: unknown.
    answer(None);
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["capability"]["separation"]["pi_account"], "deploy-pi",
        "{v}"
    );
    assert_eq!(
        v["capability"]["separation_result"],
        json!({ "evidence_labels": [] }),
        "{v}"
    );
    // A fully valid check: refused by the gate, in the record and the API.
    answer(Some(json!({
        "profile": "debian13-stock", "profile_version": 1, "family": "cloud",
        "host_id": "demo-remote", "wrapper_sha256": sha,
        "control": {"name": "deploy", "uid": 1001},
        "pi": {"name": "deploy-pi", "uid": 1002},
        "enrolled": [],
        "transition": {
            "state": "complete", "nonce": "0f".repeat(16), "profile_version": 1,
            "wrapper_release": sha, "digest": "cd".repeat(32),
        },
        "polkit": {"state": "not_installed"},
        "checked_at": t0().timestamp(),
        "refusals": [],
    })));
    let (st, v) = recheck(&app, &c, &csrf).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["capability"]["separation_result"],
        json!({ "evidence_labels": [] }),
        "{v}"
    );
    assert!(!v.to_string().contains("control separation"), "{v}");
    assert!(!says_separated(&v.to_string()), "{v}");
    let e = app.store.host_enrolment("demo-remote").unwrap().unwrap();
    let result = e.enrolment.capability.separation_result.unwrap();
    assert_eq!(result.outcome, ud_core::enrolment::ResultOutcome::Refused);
    assert_eq!(result.reasons, [ud_core::separation::ROUTES_NOT_BUILT]);
    assert_eq!(result.facts, None);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!unescape(&html).contains("checks did not pass"), "{html}");
    // The install page shows the script (with its "space-separated"
    // comment) and calls the host separated nowhere.
    let (_, install) = page(&app, &c, "/hosts/demo-remote/install").await;
    assert!(install.contains("space-separated"), "the script is shown");
    assert!(!says_separated(&unescape(&install)), "{install}");
}

#[tokio::test]
async fn the_wrapperless_setting_is_retired() {
    use reqwest::header::CONTENT_TYPE;
    let s = setup(true, Some(wrapper_bytes())).await;
    seed_remote(&s.app, 1, false, false, None).unwrap();
    let c = owner_client(&s.app).await;
    let (st, html) = page(&s.app, &c, "/hosts/demo-remote/install").await;
    assert_eq!(st, 200, "{html}");
    assert!(!html.contains("/wrapperless"), "{html}");
    assert!(
        !html.contains("Allow user-level work without an admission check"),
        "{html}"
    );
    let token = csrf_of(&html);
    let status = c
        .post(format!("{}/hosts/demo-remote/wrapperless", s.app.base))
        .headers(same_origin(&s.app))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!("csrf={token}&declare=on&allow=on"))
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    assert!(matches!(status, 404 | 405), "{status}");
}

fn third_enrolment(address: &str) -> HostEnrolment {
    HostEnrolment {
        host_id: "demo-third".into(),
        destination: Destination::Ssh {
            address: address.into(),
            port: 22,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: ["deploy", "demo"]
            .into_iter()
            .map(|name| EnrolledAccount {
                name: name.into(),
                dedicated: name == "deploy",
                login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.into(),
                user_manager: true,
            })
            .collect(),
        exploration_roots: Vec::new(),
        account_homes: Some(Vec::new()),
        capability: HostCapability {
            systemd: true,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t0(),
            separation: None,
            separation_result: None,
        },
    }
}

async fn save_third(s: &Setup, c: &reqwest::Client, csrf: &str, address: &str) {
    let (st, v) = api(
        &s.app,
        c,
        csrf,
        "/api/hosts",
        json!({
            "expected_rev": catalog_rev(&s.app),
            "id": "demo-third", "name": "Demo third", "transport": "ssh",
            "user": "deploy", "host": address, "port": 22,
            "accounts": [{ "user": "demo" }],
        }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
}

/// The bundle's key for `demo-third`, enrolled at `address`.
async fn third_key(s: &Setup, c: &reqwest::Client, address: &str) -> String {
    record_for(&s.app, third_enrolment(address));
    assert_eq!(create(&s.app, c, "demo-third").await.0, 303);
    let slot = s.app.store.host_request_key("demo-third").unwrap().unwrap();
    plain_of(&s.mem.get(&slot.slot).unwrap())
}

async fn third_storage_on(s: &Setup, c: &reqwest::Client) {
    use reqwest::header::CONTENT_TYPE;
    let (_, html) = page(&s.app, c, "/hosts/demo-third/install").await;
    let r = c
        .post(format!("{}/hosts/demo-third/user-storage", s.app.base))
        .headers(same_origin(&s.app))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!(
            "csrf={}&destination={}&network=on",
            csrf_of(&html),
            destination_of(&html)
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 303);
    assert!(s.app.store.user_files_on_network("demo-third").unwrap());
}

/// Review P409 Majors 1 and 2: a host whose destination the owner changes,
/// or that the owner deletes and saves again under its id, keeps neither
/// its request key nor its network-storage setting. Its next bundle holds
/// a fresh key, so an older installer holds no key the replacement uses.
#[tokio::test]
async fn a_moved_or_deleted_host_gets_a_fresh_key_and_loses_its_storage_setting() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    let first = third_key(&s, &c, "demo-third-a.example").await;
    third_storage_on(&s, &c).await;
    save_third(&s, &c, &csrf, "demo-third-b.example").await;
    assert!(
        s.app
            .store
            .host_request_key("demo-third")
            .unwrap()
            .is_none()
    );
    assert!(!s.app.store.user_files_on_network("demo-third").unwrap());
    let second = third_key(&s, &c, "demo-third-b.example").await;
    assert_ne!(first, second);
    third_storage_on(&s, &c).await;
    let (st, v) = api(
        &s.app,
        &c,
        &csrf,
        "/api/hosts/demo-third/delete",
        json!({ "expected_rev": catalog_rev(&s.app) }),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    save_third(&s, &c, &csrf, "demo-third-b.example").await;
    assert!(
        s.app
            .store
            .host_request_key("demo-third")
            .unwrap()
            .is_none()
    );
    assert!(!s.app.store.user_files_on_network("demo-third").unwrap());
    let third = third_key(&s, &c, "demo-third-b.example").await;
    assert_ne!(second, third);
    assert_ne!(first, third);
}

async fn post_form(s: &Setup, c: &reqwest::Client, path: &str, body: String) -> u16 {
    use reqwest::header::CONTENT_TYPE;
    c.post(format!("{}{path}", s.app.base))
        .headers(same_origin(&s.app))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// Review P410 Major 2: an install page's forms are bound to the
/// destination it showed. Left open while the host moves, neither its
/// network-storage setting nor its Create install bundle writes anything
/// for the new destination; the page shown again for it does.
#[tokio::test]
async fn a_stale_install_page_cannot_write_for_the_hosts_new_destination() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    record_for(&s.app, third_enrolment("demo-third-a.example"));
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let (token, at_a) = (csrf_of(&shown), destination_of(&shown));
    assert!(!at_a.is_empty(), "{shown}");
    save_third(&s, &c, &csrf, "demo-third-b.example").await;
    record_for(&s.app, third_enrolment("demo-third-b.example"));
    for (path, body) in [
        (
            "/hosts/demo-third/user-storage",
            format!("csrf={token}&destination={at_a}&network=on"),
        ),
        (
            "/hosts/demo-third/install",
            format!("csrf={token}&destination={at_a}"),
        ),
        (
            "/hosts/demo-third/user-storage",
            format!("csrf={token}&network=on"),
        ),
        ("/hosts/demo-third/install", format!("csrf={token}")),
    ] {
        assert_eq!(
            post_form(&s, &c, path, body.clone()).await,
            409,
            "{path} {body}"
        );
        assert!(!s.app.store.user_files_on_network("demo-third").unwrap());
        assert!(
            s.app
                .store
                .host_request_key("demo-third")
                .unwrap()
                .is_none()
        );
    }
    let (_, again) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let at_b = destination_of(&again);
    assert_ne!(at_a, at_b);
    assert_eq!(
        post_form(
            &s,
            &c,
            "/hosts/demo-third/user-storage",
            format!("csrf={token}&destination={at_b}&network=on"),
        )
        .await,
        303
    );
    assert!(s.app.store.user_files_on_network("demo-third").unwrap());
}

/// Review P410 (the redaction Major): a host's retired request key stays in
/// the secret store, and an older installer may still hold it, so it stays
/// redacted after a restart for as long as the key is stored. A retired
/// key the desk cannot read (its store no longer attached) is left out of
/// redaction without counting as unreadable, so it never blocks saves.
#[tokio::test]
async fn a_retired_request_key_stays_redacted_after_a_restart() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    let first = third_key(&s, &c, "demo-third-a.example").await;
    save_third(&s, &c, &csrf, "demo-third-b.example").await;
    assert!(
        s.app
            .store
            .host_request_key("demo-third")
            .unwrap()
            .is_none()
    );
    let raw = rusqlite::Connection::open(s.app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO host_request_key_retirements
             (host_id, slot, backend, store_id, created_at, retired_at)
         VALUES ('demo-gone', ?1, 'private_file', ?2, ?3, ?3)",
        rusqlite::params![
            format!("cred-{}", "0".repeat(32)),
            format!("store-{}", "0".repeat(32)),
            "2026-01-01T00:00:00.000000Z"
        ],
    )
    .unwrap();
    drop(raw);
    let mem = s.mem.clone();
    let app = restart(
        s.app.stop().await,
        Options {
            pi_updates: true,
            root_wrapper: Some(wrapper_bytes()),
            account_helper: Some(helper_bytes()),
            secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
            ..Options::default()
        },
    )
    .await;
    assert!(!app.state.redactor().contains_secret(&first));
    assert_eq!(app.state.load_saved_keys(), 0);
    assert!(app.state.redactor().contains_secret(&first));
    assert_eq!(
        app.state
            .redactor()
            .redact(&format!("an old installer: {first}"))
            .matches(&first)
            .count(),
        0
    );
}

/// `demo-third`'s card moved from address `from` to `to`, saved straight
/// to the store.
fn move_third(store: &ud_store::Store, from: &str, to: &str) {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    assert!(src.hosts.contains(from));
    src.hosts = src.hosts.replace(from, to);
    let moved = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&moved, ud_store::Actor::Owner, rev)
        .unwrap();
}

/// Review P412 item 1: the bundle's key is written only while the card
/// still has the destination the page showed, checked in the key's own
/// write. A move committed between the route's check and that write (a
/// second tab) leaves the host with no key, and the owner sees the
/// changed-page refusal.
#[tokio::test]
async fn a_move_between_the_digest_check_and_the_key_write_writes_no_key() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    record_for(&s.app, third_enrolment("demo-third-a.example"));
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let (token, at_a) = (csrf_of(&shown), destination_of(&shown));
    assert!(!at_a.is_empty(), "{shown}");
    let store = s.app.store.clone();
    s.app.store.set_destination_write_hook(Box::new(move || {
        move_third(&store, "demo-third-a.example", "demo-third-b.example")
    }));
    let status = post_form(
        &s,
        &c,
        "/hosts/demo-third/install",
        format!("csrf={token}&destination={at_a}"),
    )
    .await;
    assert_eq!(status, 409);
    assert_ne!(
        shown_destination(&s.app, "demo-third"),
        at_a,
        "the move committed"
    );
    assert!(
        s.app
            .store
            .host_request_key("demo-third")
            .unwrap()
            .is_none()
    );
}

/// Review P416 item 2: an install page's script link names the bundle it
/// showed. Followed after the id moved to another machine and that
/// machine's bundle was made, it is refused, visibly and with nothing to
/// save, and holds neither key; the page shown again links the new
/// bundle.
#[tokio::test]
async fn an_old_install_page_does_not_download_the_replacements_script() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    let first = third_key(&s, &c, "demo-third-a.example").await;
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let old = script_link(&shown);
    let (st, body, _) = get(&s.app, &c, &old).await;
    assert_eq!(st, 200);
    assert!(String::from_utf8_lossy(&body).contains(&first));
    save_third(&s, &c, &csrf, "demo-third-b.example").await;
    let second = third_key(&s, &c, "demo-third-b.example").await;
    assert_ne!(first, second);
    let (st, body, disposition) = get(&s.app, &c, &old).await;
    let body = String::from_utf8_lossy(&body);
    assert_eq!(st, 409, "{body}");
    assert!(disposition.is_empty(), "{disposition}");
    assert!(!body.contains(&second) && !body.contains(&first));
    let (_, again) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let (st, body, _) = get(&s.app, &c, &script_link(&again)).await;
    assert_eq!(st, 200);
    assert!(String::from_utf8_lossy(&body).contains(&second));
}

/// Review P416 (the destination token): a page shown before the host's
/// machine was replaced at the same address writes nothing after it,
/// though the card, and so its settings digest, did not change.
#[tokio::test]
async fn a_page_shown_before_a_machine_replacement_writes_nothing_after_it() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    record_for(&s.app, third_enrolment("demo-third-a.example"));
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let (token, at) = (csrf_of(&shown), destination_of(&shown));
    for fingerprint in ["SHA256:first-machine", "SHA256:second-machine"] {
        s.app
            .store
            .set_host_key(
                "demo-third",
                &ud_store::HostKey {
                    fingerprint: fingerprint.into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: ud_core::clock::Clock::now_utc(&*s.app.clock),
                },
            )
            .unwrap();
    }
    assert_eq!(
        post_form(
            &s,
            &c,
            "/hosts/demo-third/user-storage",
            format!("csrf={token}&destination={at}&network=on"),
        )
        .await,
        409
    );
    assert!(!s.app.store.user_files_on_network("demo-third").unwrap());
}

/// Review P417 item 2: the install page shows one snapshot: its
/// network-storage checkbox, its token and its bundle are read together.
/// A machine replaced while the page is being read (between the old
/// reads) shows either the old machine's settings with its token, which a
/// save then cannot use, or the new machine's: a save of what the page
/// showed never restores the old machine's exception on the new one.
#[tokio::test]
async fn the_install_page_shows_its_storage_setting_and_token_as_one_snapshot() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    record_for(&s.app, third_enrolment("demo-third-a.example"));
    third_storage_on(&s, &c).await;
    let key = |fingerprint: &str| ud_store::HostKey {
        fingerprint: fingerprint.into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: ud_core::clock::Clock::now_utc(&*s.app.clock),
    };
    s.app
        .store
        .set_host_key("demo-third", &key("SHA256:first-machine"))
        .unwrap();
    let store = s.app.store.clone();
    let second = key("SHA256:second-machine");
    s.app.store.set_read_hook(
        "settings",
        Box::new(move || store.set_host_key("demo-third", &second).unwrap()),
    );
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let checked = shown.contains(r#"name="network" checked"#);
    let body = format!(
        "csrf={}&destination={}{}",
        csrf_of(&shown),
        destination_of(&shown),
        if checked { "&network=on" } else { "" }
    );
    post_form(&s, &c, "/hosts/demo-third/user-storage", body).await;
    assert!(!s.app.store.user_files_on_network("demo-third").unwrap());
}

/// Review P417 item 2: the bundle the page shows (its accounts, its key
/// and its link) is one snapshot. A move and a new machine's enrolment and
/// key made while the page is being read never show the new key beside the
/// old machine's accounts.
#[tokio::test]
async fn the_install_page_shows_its_bundle_as_one_snapshot() {
    let s = setup(true, Some(wrapper_bytes())).await;
    let c = owner_client(&s.app).await;
    let csrf = csrf_of(&page(&s.app, &c, "/monitoring").await.1);
    save_third(&s, &c, &csrf, "demo-third-a.example").await;
    let first = third_key(&s, &c, "demo-third-a.example").await;
    let store = s.app.store.clone();
    let state = s.app.state.clone();
    s.app.store.set_read_hook(
        "bundle",
        Box::new(move || {
            move_third(&store, "demo-third-a.example", "demo-third-b.example");
            let mut e = third_enrolment("demo-third-b.example");
            e.accounts.retain(|a| a.dedicated);
            e.accounts.push(EnrolledAccount {
                name: "other".into(),
                dedicated: false,
                login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.into(),
                user_manager: true,
            });
            let spec = store
                .current_catalog()
                .unwrap()
                .unwrap()
                .1
                .host("demo-third")
                .cloned()
                .unwrap();
            store.record_host_enrolment_for(&e, &spec).unwrap();
            assert!(
                state
                    .ensure_request_key_shown(
                        "demo-third",
                        &store.destination_token("demo-third").unwrap().unwrap()
                    )
                    .unwrap()
            );
        }),
    );
    let (_, shown) = page(&s.app, &c, "/hosts/demo-third/install").await;
    let text = unescape(&shown);
    let second = {
        let slot = s.app.store.host_request_key("demo-third").unwrap().unwrap();
        plain_of(&s.mem.get(&slot.slot).unwrap())
    };
    assert_ne!(first, second);
    if text.contains(&second) {
        assert!(
            text.contains("other"),
            "the new key beside the old accounts: {text}"
        );
        assert!(!text.contains("deploy, demo"), "{text}");
    } else {
        assert!(text.contains(&first), "{text}");
    }
}
