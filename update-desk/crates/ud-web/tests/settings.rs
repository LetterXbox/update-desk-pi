//! web/sqlite: configuration revisions and Settings → Assistant (DESIGN
//! 6.1–6.6, 6.8; PLAN Task 14). Synthetic keys only; no provider is ever
//! contacted.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use reqwest::Method;
use serde_json::{Value, json};
use ud_secrets::memory::MemoryStore;
use ud_secrets::{ApiKey, SecretBackend, SecretStore, SlotId, StoreError, StoreId};

const KEY: &str = "sk-test-0123456789abcdefWXYZ";
const KEY2: &str = "sk-test-fedcba9876543210QRST";
/// A part of each key no response may contain.
const KEY_CORE: &str = "0123456789abcdef";
const KEY2_CORE: &str = "fedcba9876543210";

/// A memory store that can fail `put` after writing, or `delete`.
#[derive(Default)]
struct Faulty {
    inner: MemoryStore,
    write_then_fail: AtomicBool,
    fail_delete: AtomicBool,
    fail_get: AtomicBool,
}

impl SecretStore for Faulty {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        self.inner.put(slot, value)?;
        if self.write_then_fail.load(Ordering::SeqCst) {
            return Err(StoreError::Io);
        }
        Ok(())
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        if self.fail_get.load(Ordering::SeqCst) {
            return Err(StoreError::Io);
        }
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable);
        }
        self.inner.delete(slot)
    }
}

async fn owner(opts: Options) -> (App, reqwest::Client, String) {
    let app = start(opts).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/settings").await;
    let csrf = csrf_of(&html);
    (app, c, csrf)
}

fn settings(rev: i64, provider: &str, base_url: Option<&str>) -> Value {
    json!({
        "expected_rev": rev,
        "provider": provider,
        "model": "demo-model",
        "base_url": base_url,
    })
}

fn with_key(mut v: Value, key: &str) -> Value {
    v["api_key"] = json!(key);
    v
}

async fn get(app: &App, c: &reqwest::Client, csrf: &str) -> Value {
    call(
        app,
        c,
        csrf,
        Method::GET,
        "/api/settings/assistant",
        json!({}),
    )
    .await
    .1
}

/// Settings and `KEY` saved for a compatible endpoint at llm.example.
async fn configured(app: &App, c: &reqwest::Client, csrf: &str) -> Value {
    let (s, v, _) = call(
        app,
        c,
        csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    v
}

fn assert_no_key(text: &str) {
    for k in [KEY, KEY_CORE, KEY2, KEY2_CORE] {
        assert!(!text.contains(k), "a key leaked: {text}");
    }
}

#[tokio::test]
async fn configure_saves_settings_and_key_in_one_revision() {
    let (app, c, csrf) = owner(Options::default()).await;
    let v = configured(&app, &c, &csrf).await;
    assert_eq!(v["rev"], 1);
    assert_eq!(v["provider"], "openai-compatible");
    assert_eq!(v["base_url"], "https://llm.example/v1");
    assert_eq!(v["origin"], "https://llm.example");
    assert_eq!(v["key"]["state"], "configured");
    assert_eq!(v["key"]["text"], "Configured (…WXYZ)");
    assert_eq!(v["key"]["backend"], "the private key file");
    assert_eq!(v["key"]["bound_origin"], "https://llm.example");
    // The key is in the private file store, and redacted from now on.
    let cur = app.store.current_config().unwrap().unwrap();
    let slot = cur.credential.unwrap().slot;
    let file = app
        .dir
        .path()
        .join("state/secrets")
        .join(slot.slot.as_str());
    assert_eq!(std::fs::read_to_string(file).unwrap(), KEY);
    assert!(app.state.redactor().contains_secret(KEY));
}

/// The owner's model (REQUIREMENTS, *Model for real tests*): built-in
/// OpenAI takes a model ID Update Desk does not list, at OpenAI's own
/// address or at an overridden one.
#[tokio::test]
async fn openai_takes_a_free_text_model_id() {
    for (base_url, origin) in [
        (None, "https://api.openai.com"),
        (Some("https://proxy.example/v1"), "https://proxy.example"),
    ] {
        let (app, c, csrf) = owner(Options::default()).await;
        let mut b = with_key(settings(0, "openai", base_url), KEY);
        b["model"] = json!("gpt-5.4-mini");
        let (s, v, _) = call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/configure",
            b,
        )
        .await;
        assert_eq!(s, 200, "{v}");
        let v = get(&app, &c, &csrf).await;
        assert_eq!(v["provider"], "openai", "{v}");
        assert_eq!(v["model"], "gpt-5.4-mini", "{v}");
        assert_eq!(v["origin"], origin, "{v}");
        assert_eq!(v["key"]["state"], "configured", "{v}");
    }
}

/// Inject a failure after `put`: no revision references the slot, and the
/// slot is gone.
#[tokio::test]
async fn configure_is_atomic_settings_and_key() {
    let store = Arc::new(Faulty::default());
    store.write_then_fail.store(true, Ordering::SeqCst);
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let (s, v, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 503, "{v}");
    assert_no_key(&text);
    assert_eq!(app.store.current_config().unwrap(), None);
    assert!(app.store.credential_slots_in_use().unwrap().is_empty());
    let after = get(&app, &c, &csrf).await;
    assert_eq!(
        (after["rev"].clone(), after["key"]["state"].clone()),
        (json!(0), json!("not_configured"))
    );
    // Nothing is left in the store: the op gave itself up.
    store.write_then_fail.store(false, Ordering::SeqCst);
    let v = configured(&app, &c, &csrf).await;
    assert_eq!(v["rev"], 1);
}

#[tokio::test]
async fn concurrent_first_configure_one_wins_no_mixed_revision() {
    let store = Arc::new(MemoryStore::new());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let a = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://a.example/v1")),
            KEY,
        ),
    );
    let b = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(
                0,
                "openai-compatible-responses",
                Some("https://b.example/v1"),
            ),
            KEY2,
        ),
    );
    let (ra, rb) = tokio::join!(a, b);
    let mut codes = [ra.0, rb.0];
    codes.sort_unstable();
    assert_eq!(codes, [200, 409], "{} {}", ra.1, rb.1);
    let cur = app.store.current_config().unwrap().unwrap();
    assert_eq!(cur.rev, 1);
    let cred = cur.credential.clone().unwrap();
    // The winner's provider, address and key belong together.
    let (origin, hint) = if cur.provider_id == "openai-compatible" {
        ("https://a.example", "…WXYZ")
    } else {
        ("https://b.example", "…QRST")
    };
    assert_eq!(cur.origin, origin);
    assert_eq!(cred.bound_origin, origin);
    assert_eq!(cred.hint.as_deref(), Some(hint));
    // Only the winner's slot remains.
    assert!(store.contains(&cred.slot.slot));
    assert!(
        ud_secrets::ops::Journal::unfinished(&app.store.credential_journal())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn configure_requires_recent_auth() {
    let (app, c, csrf) = owner(Options::default()).await;
    app.clock.advance(std::time::Duration::from_secs(11 * 60));
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 403);
    assert!(text.starts_with("Enter your password again"), "{text}");
    assert_eq!(app.store.current_config().unwrap(), None);
    // Replace and delete need it too.
    for (m, path, body) in [
        (
            Method::PUT,
            "/api/settings/assistant/key",
            json!({ "expected_rev": 0, "api_key": KEY }),
        ),
        (
            Method::DELETE,
            "/api/settings/assistant/key",
            json!({ "expected_rev": 0 }),
        ),
    ] {
        assert_eq!(call(&app, &c, &csrf, m, path, body).await.0, 403);
    }
}

/// Every response type, with a known key in the store, and the page.
#[tokio::test]
async fn get_settings_never_contains_key() {
    let store = Arc::new(Faulty::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let mut seen = vec![configured(&app, &c, &csrf).await.to_string()];
    let mut add = |r: (u16, Value, String)| seen.push(r.2);
    add(call(
        &app,
        &c,
        &csrf,
        Method::GET,
        "/api/settings/assistant",
        json!({}),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(1, "openai-compatible", Some("https://llm.example/v2")),
    )
    .await);
    // Stale, invalid and refused requests carrying the key.
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY2,
        ),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(2, "openai", None),
            "test-without-sk-0123456789abcdef",
        ),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(2, "openai-compatible", Some("http://evil.example")),
            KEY2,
        ),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 2, "api_key": "short" }),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 2, "api_key": KEY2 }),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/check",
        json!({}),
    )
    .await);
    let rev = get(&app, &c, &csrf).await["rev"].as_i64().unwrap();
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/test",
        json!({ "expected_rev": rev, "acknowledge_billable": true }),
    )
    .await);
    store.fail_delete.store(true, Ordering::SeqCst);
    add(call(
        &app,
        &c,
        &csrf,
        Method::DELETE,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 3 }),
    )
    .await);
    add(call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/key/retry",
        json!({}),
    )
    .await);
    for path in ["/settings", "/", "/monitoring"] {
        seen.push(page(&app, &c, path).await.1);
    }
    for text in &seen {
        assert_no_key(text);
    }
}

#[tokio::test]
async fn concurrent_saves_one_409_no_mixed_pair() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let c2 = c.clone();
    let a = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        json!({ "expected_rev": 1, "provider": "openai-compatible", "model": "model-a", "base_url": "https://llm.example/a" }),
    );
    let b = call(
        &app,
        &c2,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        json!({ "expected_rev": 1, "provider": "openai-compatible", "model": "model-b", "base_url": "https://llm.example/b" }),
    );
    let (ra, rb) = tokio::join!(a, b);
    let mut codes = [ra.0, rb.0];
    codes.sort_unstable();
    assert_eq!(codes, [200, 409]);
    let loser = if ra.0 == 409 { &ra.1 } else { &rb.1 };
    assert_eq!(loser["error"], "Settings changed in another tab; reload");
    let cur = app.store.current_config().unwrap().unwrap();
    assert_eq!(cur.rev, 2);
    let pair = (cur.model.as_str(), cur.base_url.as_deref());
    assert!(
        pair == ("model-a", Some("https://llm.example/a"))
            || pair == ("model-b", Some("https://llm.example/b")),
        "{pair:?}"
    );
}

#[tokio::test]
async fn origin_change_requires_use_or_detach() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let moved = settings(1, "openai-compatible", Some("https://other.example/v1"));
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        moved.clone(),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["needs"], "key_on_destination_change");
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
    // Detach: the key stays bound to its old destination and is not used.
    let mut detach = moved.clone();
    detach["key_on_destination_change"] = json!("detach");
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        detach,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["key"]["state"], "key_not_set_for_destination");
    assert_eq!(v["key"]["bound_origin"], "https://llm.example");
    // Use: a new credential version bound to the new destination.
    let mut back = settings(2, "openai-compatible", Some("https://third.example/v1"));
    back["key_on_destination_change"] = json!("use");
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        back,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["key"]["state"], "configured");
    assert_eq!(v["key"]["bound_origin"], "https://third.example");
    let cred = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap();
    assert_eq!(cred.version, 2);
    // A same-destination save needs no answer, and refuses one.
    let mut same = settings(3, "openai-compatible", Some("https://third.example/v2"));
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/settings/assistant",
            same.clone()
        )
        .await
        .0,
        200
    );
    same["expected_rev"] = json!(4);
    same["key_on_destination_change"] = json!("use");
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/settings/assistant",
            same
        )
        .await
        .0,
        422
    );
}

#[tokio::test]
async fn use_on_new_origin_requires_recent_auth() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    app.clock.advance(std::time::Duration::from_secs(11 * 60));
    let mut moved = settings(1, "openai-compatible", Some("https://other.example/v1"));
    moved["key_on_destination_change"] = json!("use");
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        moved.clone(),
    )
    .await;
    assert_eq!(s, 403);
    assert!(text.starts_with("Enter your password again"));
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
    // Detaching needs no recent authentication.
    moved["key_on_destination_change"] = json!("detach");
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/settings/assistant",
            moved
        )
        .await
        .0,
        200
    );
}

/// The same address under another provider (another API mode) is another
/// destination.
#[tokio::test]
async fn provider_change_never_carries_key_silently() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let other = settings(
        1,
        "openai-compatible-responses",
        Some("https://llm.example/v1"),
    );
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        other,
    )
    .await;
    assert_eq!(
        (s, v["needs"].clone()),
        (422, json!("key_on_destination_change"))
    );
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
}

#[tokio::test]
async fn save_settings_does_not_touch_key() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let before = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap();
    let mut model = settings(1, "openai-compatible", Some("https://llm.example/v1"));
    model["model"] = json!("another-model");
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        model,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let cur = app.store.current_config().unwrap().unwrap();
    assert_eq!((cur.rev, cur.model.as_str()), (2, "another-model"));
    assert_eq!(cur.credential.unwrap(), before);
    let file = app
        .dir
        .path()
        .join("state/secrets")
        .join(before.slot.slot.as_str());
    assert_eq!(std::fs::read_to_string(file).unwrap(), KEY);
}

/// The next announced revision, or a failure after five seconds.
async fn next(events: &mut tokio::sync::broadcast::Receiver<i64>) -> i64 {
    tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .expect("no settings event")
        .unwrap()
}

#[tokio::test]
async fn new_revision_emits_session_stop() {
    let (app, c, csrf) = owner(Options::default()).await;
    let mut events = app.state.subscribe_settings();
    configured(&app, &c, &csrf).await;
    assert_eq!(next(&mut events).await, 1);
    call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(1, "openai-compatible", Some("https://llm.example/v2")),
    )
    .await;
    assert_eq!(next(&mut events).await, 2);
    call(
        &app,
        &c,
        &csrf,
        Method::DELETE,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 2 }),
    )
    .await;
    assert_eq!(next(&mut events).await, 3);
    // A refused save announces nothing.
    call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(1, "openai-compatible", None),
    )
    .await;
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn replace_and_delete_key() {
    let store = Arc::new(Faulty::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    configured(&app, &c, &csrf).await;
    let old = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap()
        .slot
        .slot;
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 1, "api_key": KEY2 }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["key"]["text"], "Configured (…QRST)");
    let new = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap()
        .slot
        .slot;
    assert!(!store.inner.contains(&old) && store.inner.contains(&new));
    assert!(app.state.redactor().contains_secret(KEY2));
    // A failing delete: the settings drop the key, the status says so.
    store.fail_delete.store(true, Ordering::SeqCst);
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::DELETE,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 2 }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["key"]["state"], "delete_incomplete");
    assert_eq!(v["key"]["retry"], true);
    assert_eq!(v["provider"], "openai-compatible", "settings stay");
    assert!(store.inner.contains(&new));
    // The key stays redacted while it may still be stored.
    assert!(app.state.redactor().contains_secret(KEY2));
    store.fail_delete.store(false, Ordering::SeqCst);
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/key/retry",
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["key"]["state"], "not_configured");
    assert!(!store.inner.contains(&new));
}

#[tokio::test]
async fn refusals() {
    let (app, c, csrf) = owner(Options::default()).await;
    let cases = [
        (
            with_key(
                settings(0, "openai", None),
                "test-without-sk-0123456789abcdef",
            ),
            422,
            "sk-",
        ),
        (
            with_key(
                settings(0, "anthropic-compatible", Some("https://llm.example")),
                KEY,
            ),
            422,
            "another address",
        ),
        (
            with_key(settings(0, "groq", None), KEY),
            422,
            "Not yet validated",
        ),
        (
            with_key(settings(0, "openai-compatible", None), KEY),
            422,
            "needs an API base URL",
        ),
        (
            with_key(
                settings(0, "openai-compatible", Some("http://localhost:8080/v1")),
                KEY,
            ),
            422,
            "https://",
        ),
        (
            with_key(settings(0, "no-such-provider", None), KEY),
            422,
            "provider",
        ),
        (
            with_key(
                settings(5, "openai-compatible", Some("https://llm.example")),
                KEY,
            ),
            409,
            "another tab",
        ),
    ];
    for (body, code, text) in cases {
        let (s, v, _) = call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/configure",
            body,
        )
        .await;
        assert_eq!(s, code, "{v}");
        assert!(v["error"].as_str().unwrap().contains(text), "{v}");
    }
    let mut bad_model = settings(0, "openai-compatible", Some("https://llm.example"));
    bad_model["model"] = json!("-rf");
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::PUT,
            "/api/settings/assistant",
            bad_model
        )
        .await
        .0,
        422
    );
    assert_eq!(app.store.current_config().unwrap(), None);
    // Built-in OpenAI with an sk- key, at its own address.
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(settings(0, "openai", None), KEY),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["origin"], "https://api.openai.com");
}

/// A `secrets/` directory this desk did not record is never adopted.
#[tokio::test]
async fn unrecorded_key_store_is_not_adopted() {
    let (app, c, csrf) = owner(Options::default()).await;
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(app.dir.path().join("state/secrets"))
        .unwrap();
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 503, "{v}");
    assert_eq!(app.store.current_config().unwrap(), None);
}

/// A restarted desk redacts the saved key before anything else runs.
#[tokio::test]
async fn saved_keys_join_the_redactor_at_start() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let state = ud_web::AppState::new(
        Arc::new(app.store.connection().unwrap()),
        app.clock.clone(),
        ud_web::WebConfig {
            origin: app.base.clone(),
            secure_cookies: false,
        },
        None,
    )
    .with_secrets(ud_web::SecretHome::Dir(
        app.dir.path().join("state/secrets"),
    ));
    assert!(!state.redactor().contains_secret(KEY));
    assert_eq!(state.load_saved_keys(), 0);
    assert!(state.redactor().contains_secret(KEY));
}

#[tokio::test]
async fn check_settings_unconfigured_says_no_key() {
    let (app, c, csrf) = owner(Options::default()).await;
    let (_, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/check",
        json!({}),
    )
    .await;
    assert_eq!(v["ok"], false);
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(0, "openai-compatible", Some("https://llm.example/v1")),
    )
    .await;
    assert_eq!(s, 200);
    let (_, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/check",
        json!({}),
    )
    .await;
    assert_eq!(v["ok"], false);
    let f = v["findings"].to_string();
    assert!(f.contains("No key saved"), "{f}");
    assert!(f.contains("The provider was not contacted"), "{f}");
}

#[tokio::test]
async fn check_settings_says_provider_not_contacted() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let (_, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/check",
        json!({}),
    )
    .await;
    // Pi was not found at start.
    assert_eq!(v["ok"], false, "{v}");
    let f = v["findings"].to_string();
    assert!(f.contains("Key present in the private key file"), "{f}");
    assert!(f.contains("The provider was not contacted"), "{f}");
    assert!(
        f.contains("Pi was not found when Update Desk started"),
        "{f}"
    );
    let (app, c, csrf) = owner(Options {
        assistant: Some(ud_web::AssistantLaunch::new(
            ud_assistant::launch::LaunchPaths {
                state_dir: "launch-state".into(),
                pi: "/usr/local/bin/pi".into(),
                node_dir: None,
                extension: Default::default(),
            },
        )),
        ..Options::default()
    })
    .await;
    configured(&app, &c, &csrf).await;
    let (_, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/check",
        json!({}),
    )
    .await;
    assert_eq!(v["ok"], true, "{v}");
    assert!(
        v["findings"]
            .to_string()
            .contains("Send test request starts it")
    );
}

#[tokio::test]
async fn settings_page_lists_providers_with_reasons() {
    let (app, c, _) = owner(Options::default()).await;
    let (s, html) = page(&app, &c, "/settings").await;
    assert_eq!(s, 200);
    assert!(html.contains(r#"value="openai-compatible""#));
    assert!(html.contains("Anthropic-compatible endpoint — Not supported with this Pi version"));
    assert!(html.contains("Groq — Not yet validated with this Pi version"));
    assert!(html.contains(r#"type="password""#));
    assert!(html.contains("Not configured"));
}

/// Review P31-C1: refused bodies never quote what was sent, value or field
/// name, on the settings and password routes.
#[tokio::test]
async fn refused_bodies_never_echo_secrets() {
    let (app, c, csrf) = owner(Options::default()).await;
    let secret = "syntheticUnsavedCredential42";
    let mut unknown = json!({ "expected_rev": 0, "api_key": secret });
    unknown[secret] = json!("x");
    let cases = [
        (
            Method::PUT,
            "/api/settings/assistant/key",
            json!({ "expected_rev": secret, "api_key": secret }),
        ),
        (Method::PUT, "/api/settings/assistant/key", unknown.clone()),
        (Method::POST, "/api/settings/assistant/configure", unknown),
        (Method::POST, "/api/reauth", json!({ "password": [secret] })),
        (
            Method::POST,
            "/api/reauth",
            json!({ "password": "x", secret: 1 }),
        ),
    ];
    for (m, path, body) in cases {
        let (s, _, text) = call(&app, &c, &csrf, m, path, body).await;
        assert!(s == 422 || s == 401, "{path}: {s} {text}");
        assert!(!text.contains(secret), "{path}: {text}");
    }
}

/// Review P31-C2: a saved key or the key being saved is refused in the
/// model and address, and is never shown from them.
#[tokio::test]
async fn settings_fields_refuse_keys() {
    let (app, c, csrf) = owner(Options::default()).await;
    // The key being saved, inside the model.
    let mut b = with_key(
        settings(0, "openai-compatible", Some("https://llm.example/v1")),
        KEY,
    );
    b["model"] = json!(KEY);
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        b,
    )
    .await;
    assert_eq!(s, 422, "{text}");
    assert_no_key(&text);
    configured(&app, &c, &csrf).await;
    // A saved key, in the model or the address.
    let mut model = settings(1, "openai-compatible", Some("https://llm.example/v1"));
    model["model"] = json!(KEY);
    let addr = settings(
        1,
        "openai-compatible",
        Some(&format!("https://llm.example/{KEY}")),
    );
    for b in [model, addr] {
        let (s, _, text) = call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b).await;
        assert_eq!(s, 422, "{text}");
        assert_no_key(&text);
    }
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
    assert_no_key(&page(&app, &c, "/settings").await.1);
}

/// Review P31-C3: a write that failed and could not be cleaned up stays
/// redacted until its slot is gone.
#[tokio::test]
async fn failed_write_stays_redacted_until_deleted() {
    let store = Arc::new(Faulty::default());
    store.write_then_fail.store(true, Ordering::SeqCst);
    store.fail_delete.store(true, Ordering::SeqCst);
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticPendingCredential42";
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            key,
        ),
    )
    .await;
    assert_eq!(s, 503);
    let slots = app.store.credential_slots_in_use().unwrap();
    assert_eq!(slots.len(), 1);
    assert!(store.inner.contains(&slots[0].slot));
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(app.state.redactor().contains_secret(key));
    // Once the slot is gone, the key retires.
    store.fail_delete.store(false, Ordering::SeqCst);
    store.write_then_fail.store(false, Ordering::SeqCst);
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/key/retry",
            json!({})
        )
        .await
        .0,
        200
    );
    assert!(!store.inner.contains(&slots[0].slot));
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(!app.state.redactor().contains_secret(key));
}

/// Review P31-C7: a delete finished by Retry retires the key.
#[tokio::test]
async fn retry_retires_deleted_key() {
    let store = Arc::new(Faulty::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    configured(&app, &c, &csrf).await;
    store.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::DELETE,
            "/api/settings/assistant/key",
            json!({ "expected_rev": 1 })
        )
        .await
        .0,
        200
    );
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(
        app.state.redactor().contains_secret(KEY),
        "kept while it may be stored"
    );
    store.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/key/retry",
            json!({})
        )
        .await
        .0,
        200
    );
    assert!(app.store.credential_slots_in_use().unwrap().is_empty());
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(!app.state.redactor().contains_secret(KEY));
}

/// Review P31-C4: a revision that committed is announced and its key kept
/// redacted even if finishing the op fails.
#[tokio::test]
async fn committed_revision_announced_when_finishing_fails() {
    let (app, c, csrf) = owner(Options::default()).await;
    let mut events = app.state.subscribe_settings();
    let db = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER test_fail_done BEFORE UPDATE ON credential_ops WHEN NEW.state = 'done'
         BEGIN SELECT RAISE(ABORT, 'synthetic done failure'); END;",
    )
    .unwrap();
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["rev"], 1);
    assert_eq!(next(&mut events).await, 1);
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(app.state.redactor().contains_secret(KEY));
}

/// Review P31-C5: a key unreadable at start and readable later joins the
/// redactor before its status says it is usable.
#[tokio::test]
async fn key_readable_after_start_joins_the_redactor() {
    use std::os::unix::fs::PermissionsExt;
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let slot = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap()
        .slot
        .slot;
    let path = app.dir.path().join("state/secrets").join(slot.as_str());
    let state = ud_web::AppState::new(
        app.store.clone(),
        app.clock.clone(),
        ud_web::WebConfig {
            origin: app.base.clone(),
            secure_cookies: false,
        },
        None,
    )
    .with_secrets(ud_web::SecretHome::Dir(
        app.dir.path().join("state/secrets"),
    ));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(state.load_saved_keys(), 1);
    assert!(!state.redactor().contains_secret(KEY));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    state.reconcile_keys().unwrap();
    assert!(state.redactor().contains_secret(KEY));
    // The same through the status a page shows, in another fresh process.
    let state = ud_web::AppState::new(
        app.store.clone(),
        app.clock.clone(),
        ud_web::WebConfig {
            origin: app.base.clone(),
            secure_cookies: false,
        },
        None,
    )
    .with_secrets(ud_web::SecretHome::Dir(
        app.dir.path().join("state/secrets"),
    ));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(state.load_saved_keys(), 1);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Requests name this listener's address (audit A-M1).
    let state = state.with_bind(addr);
    let router = ud_web::owner_router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let r = c
        .get(format!("http://{addr}/api/settings/assistant"))
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    server.abort();
    assert_eq!(v["key"]["state"], "configured");
    assert!(state.redactor().contains_secret(KEY));
}

/// Review P31-C6: a key cannot be moved to a provider whose key rules it
/// may not meet; it is typed again.
#[tokio::test]
async fn rebind_to_openai_needs_the_key_typed() {
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/configure",
            with_key(
                settings(0, "openai-compatible", Some("https://llm.example/v1")),
                "syntheticNonOpenAiToken42"
            )
        )
        .await
        .0,
        200
    );
    let mut b = settings(1, "openai", None);
    b["key_on_destination_change"] = json!("use");
    let (s, v, _) = call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b).await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("Save settings and key"),
        "{v}"
    );
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
}

/// Review P31-C8: a detached key can be attached to the current
/// destination, with recent authentication.
#[tokio::test]
async fn detached_key_attaches_to_current_destination() {
    let (app, c, csrf) = owner(Options::default()).await;
    configured(&app, &c, &csrf).await;
    let mut b = settings(1, "openai-compatible", Some("https://new.example/v1"));
    b["key_on_destination_change"] = json!("detach");
    assert_eq!(
        call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b)
            .await
            .0,
        200
    );
    // Saving the detached settings again needs no answer and keeps it detached.
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(2, "openai-compatible", Some("https://new.example/v2")),
    )
    .await;
    assert_eq!(
        (s, v["key"]["state"].clone()),
        (200, json!("key_not_set_for_destination")),
        "{v}"
    );
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains(r#"id="a-attach""#));
    let mut b = settings(3, "openai-compatible", Some("https://new.example/v2"));
    b["key_on_destination_change"] = json!("use");
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        b.clone(),
    )
    .await;
    assert_eq!(
        (s, v["key"]["state"].clone()),
        (200, json!("configured")),
        "{v}"
    );
    assert_eq!(v["key"]["bound_origin"], "https://new.example");
}

/// A store that records, at each `put`, whether the key was already
/// redacted.
struct Spy {
    inner: MemoryStore,
    redactor: std::sync::OnceLock<Arc<ud_core::redact::Redactor>>,
    seen: std::sync::Mutex<Vec<bool>>,
}

impl SecretStore for Spy {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, value: &ApiKey) -> Result<(), StoreError> {
        let known = self.redactor.get().is_some_and(|r| r.contains_secret(KEY));
        self.seen.lock().unwrap().push(known);
        self.inner.put(slot, value)
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        self.inner.delete(slot)
    }
}

/// The key is redacted before any store holds it.
#[tokio::test]
async fn key_is_redacted_before_it_is_stored() {
    let spy = Arc::new(Spy {
        inner: MemoryStore::new(),
        redactor: std::sync::OnceLock::new(),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let (app, c, csrf) = owner(Options {
        secret_store: Some(spy.clone()),
        ..Options::default()
    })
    .await;
    spy.redactor.set(app.state.redactor().clone()).ok().unwrap();
    configured(&app, &c, &csrf).await;
    assert_eq!(*spy.seen.lock().unwrap(), [true]);
}

/// Review P31-C3: when the left-over slot cannot even be read, the key
/// just typed keeps its generation for that slot.
#[tokio::test]
async fn unreadable_left_over_slot_keeps_the_typed_key() {
    let store = Arc::new(Faulty::default());
    for f in [&store.write_then_fail, &store.fail_delete, &store.fail_get] {
        f.store(true, Ordering::SeqCst);
    }
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticUnreadableCredential42";
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            key,
        ),
    )
    .await;
    assert_eq!(s, 503);
    assert_eq!(app.store.credential_slots_in_use().unwrap().len(), 1);
    app.clock.advance(std::time::Duration::from_secs(601));
    get(&app, &c, &csrf).await;
    assert!(app.state.redactor().contains_secret(key));
}

/// A memory store whose reads can fail and whose deletes succeed only for
/// listed slots.
#[derive(Default)]
struct Selective {
    inner: MemoryStore,
    fail_get: AtomicBool,
    write_then_fail: AtomicBool,
    allowed_delete: std::sync::Mutex<Vec<SlotId>>,
}

impl SecretStore for Selective {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, key: &ApiKey) -> Result<(), StoreError> {
        self.inner.put(slot, key)?;
        if self.write_then_fail.load(Ordering::SeqCst) {
            return Err(StoreError::Io);
        }
        Ok(())
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        if self.fail_get.load(Ordering::SeqCst) {
            return Err(StoreError::Denied);
        }
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        if self.allowed_delete.lock().unwrap().contains(slot) {
            self.inner.delete(slot)
        } else {
            Err(StoreError::Denied)
        }
    }
}

/// The same desk restarted: a new process state over the same database
/// and store, keys loaded as at start.
async fn restart(app: App, store: Arc<dyn SecretStore>) -> App {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = ud_web::AppState::new(
        app.store.clone(),
        app.clock.clone(),
        ud_web::WebConfig {
            origin: base.clone(),
            secure_cookies: false,
        },
        None,
    )
    .with_secrets(ud_web::SecretHome::Given(store));
    state.load_saved_keys();
    let router = ud_web::owner_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    App {
        origin: base.clone(),
        base,
        dir: app.dir,
        store: app.store,
        clock: app.clock,
        state,
        // The first server keeps running, unused.
        server: app.server,
        shutdown: app.shutdown,
    }
}

async fn save(app: &App, c: &reqwest::Client, csrf: &str, rev: i64, key: &str) -> u16 {
    call(
        app,
        c,
        csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(rev, "openai-compatible", Some("https://llm.example/v1")),
            key,
        ),
    )
    .await
    .0
}

/// Review P32-C1: a key's generation follows exactly the slot it was
/// written to; removing another slot does not retire it.
#[tokio::test]
async fn generation_follows_its_own_slot() {
    let store = Arc::new(Selective::default());
    store.write_then_fail.store(true, Ordering::SeqCst);
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let a_key = "syntheticAbandonedTokenAAA42";
    assert_eq!(save(&app, &c, &csrf, 0, a_key).await, 503);
    let a = app.store.credential_slots_in_use().unwrap()[0].slot.clone();
    let b_key = "syntheticUnreadableTokenBBB42";
    assert_eq!(save(&app, &c, &csrf, 0, b_key).await, 503);
    let b = app
        .store
        .credential_slots_in_use()
        .unwrap()
        .into_iter()
        .find(|r| r.slot != a)
        .unwrap()
        .slot;
    store.allowed_delete.lock().unwrap().push(a.clone());
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/key/retry",
            json!({})
        )
        .await
        .0,
        200
    );
    assert!(!store.inner.contains(&a) && store.inner.contains(&b));
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(app.state.redactor().contains_secret(b_key));
    assert!(!app.state.redactor().contains_secret(a_key));
    // After a restart that cannot read A, new settings wait for it.
    store.fail_get.store(true, Ordering::SeqCst);
    let app = restart(app, store.clone()).await;
    let reauth = json!({ "password": PASSWORD });
    assert_eq!(
        call(&app, &c, &csrf, Method::POST, "/api/reauth", reauth)
            .await
            .0,
        200
    );
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            "syntheticThirdTokenCCC42",
        ),
    )
    .await;
    assert_eq!(s, 503, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("cannot be read"),
        "{v}"
    );
}

/// Review P32-C1: a failed replacement does not take over the slot of the
/// key it was replacing; that key is recovered when it becomes readable.
#[tokio::test]
async fn failed_replacement_does_not_hide_the_old_key() {
    let store = Arc::new(Selective::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let old = "syntheticOriginalTokenCCC42";
    assert_eq!(save(&app, &c, &csrf, 0, old).await, 200);
    store.fail_get.store(true, Ordering::SeqCst);
    store.write_then_fail.store(true, Ordering::SeqCst);
    let app = restart(app, store.clone()).await;
    assert!(!app.state.redactor().contains_secret(old));
    assert_eq!(
        save(&app, &c, &csrf, 1, "syntheticReplacementTokenDDD42").await,
        503
    );
    store.fail_get.store(false, Ordering::SeqCst);
    assert_eq!(get(&app, &c, &csrf).await["key"]["state"], "configured");
    assert!(app.state.redactor().contains_secret(old));
}

/// A store whose writes leave only a temporary copy: the slot reads as
/// missing, and the copy cannot be removed.
#[derive(Default)]
struct TempOnly {
    temp: MemoryStore,
}

impl SecretStore for TempOnly {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.temp.store_id()
    }
    fn put(&self, slot: &SlotId, key: &ApiKey) -> Result<(), StoreError> {
        self.temp.put(slot, key)?;
        Err(StoreError::Io)
    }
    fn get(&self, _: &SlotId) -> Result<ApiKey, StoreError> {
        Err(StoreError::NotFound)
    }
    fn delete(&self, _: &SlotId) -> Result<(), StoreError> {
        Err(StoreError::Denied)
    }
}

/// Review P32-C2: a slot reading as missing is no proof the key is gone
/// while its op is unfinished.
#[tokio::test]
async fn missing_slot_of_an_unfinished_write_stays_redacted() {
    let store = Arc::new(TempOnly::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticTemporaryCopyTokenHHH42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 503);
    assert_eq!(app.store.credential_slots_in_use().unwrap().len(), 1);
    app.clock.advance(std::time::Duration::from_secs(601));
    get(&app, &c, &csrf).await;
    assert!(app.state.redactor().contains_secret(key));
}

/// Review P32-C3: fields are checked as they would be stored, after
/// normalization, and on replacement the provider too.
#[tokio::test]
async fn stored_fields_are_checked_after_normalization() {
    let (app, c, csrf) = owner(Options::default()).await;
    let key = "synthetichostcredential42";
    let b = with_key(
        settings(
            0,
            "openai-compatible",
            Some("https://SYNTHETICHOSTCREDENTIAL42.example/v1"),
        ),
        key,
    );
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        b,
    )
    .await;
    assert_eq!(s, 422, "{text}");
    assert!(!text.contains(key));
    assert_eq!(app.store.current_config().unwrap(), None);
    assert_eq!(save(&app, &c, &csrf, 0, KEY).await, 200);
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant/key",
        json!({ "expected_rev": 1, "api_key": "openai-compatible" }),
    )
    .await;
    assert_eq!(s, 422, "{text}");
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
}

/// Review P32-C4: a key that became readable is known before the fields
/// of the next save are checked.
#[tokio::test]
async fn recovered_key_is_known_before_fields_are_checked() {
    let store = Arc::new(Selective::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticRecoverableTokenEEE42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    store.fail_get.store(true, Ordering::SeqCst);
    let app = restart(app, store.clone()).await;
    store.fail_get.store(false, Ordering::SeqCst);
    let mut b = settings(1, "openai-compatible", Some("https://llm.example/v1"));
    b["model"] = json!(key);
    let (s, _, _) = call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b).await;
    assert_eq!(s, 422);
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
}

/// Review P32-C5: no owner route quotes a refused body or path parameter.
#[tokio::test]
async fn no_route_quotes_refused_input() {
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, KEY).await, 200);
    let cases = [
        (
            Method::POST,
            "/api/scope".to_owned(),
            json!({ "expected_rev": KEY, "records": {} }),
        ),
        (Method::POST, "/api/hosts".to_owned(), json!({ KEY: 1 })),
        (
            Method::POST,
            "/api/review".to_owned(),
            json!({ "records": KEY }),
        ),
        (
            Method::POST,
            format!("/api/holds/{KEY}/check"),
            json!({ "expected_rev": 0 }),
        ),
        (
            Method::POST,
            "/api/settings/assistant/test".to_owned(),
            json!({ "expected_rev": KEY, "acknowledge_billable": true }),
        ),
        (
            Method::POST,
            "/api/settings/assistant/test".to_owned(),
            json!({ "expected_rev": 1, KEY: true }),
        ),
    ];
    for (m, path, body) in cases {
        let (s, _, text) = call(&app, &c, &csrf, m, &path, body).await;
        assert!(s == 400 || s == 422, "{path}: {s} {text}");
        assert_no_key(&text);
    }
}

/// Review P32-C7: a generation survives a failed slot list and retires
/// once its slot is gone.
#[tokio::test]
async fn generation_survives_a_failed_slot_list() {
    struct JournalVanishes {
        inner: MemoryStore,
        db: std::sync::OnceLock<std::path::PathBuf>,
    }
    impl SecretStore for JournalVanishes {
        fn backend(&self) -> SecretBackend {
            SecretBackend::Memory
        }
        fn store_id(&self) -> StoreId {
            self.inner.store_id()
        }
        fn put(&self, slot: &SlotId, key: &ApiKey) -> Result<(), StoreError> {
            self.inner.put(slot, key)?;
            rusqlite::Connection::open(self.db.get().unwrap())
                .unwrap()
                .execute_batch("ALTER TABLE credential_ops RENAME TO hidden_credential_ops;")
                .unwrap();
            Err(StoreError::Io)
        }
        fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
            self.inner.get(slot)
        }
        fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
            self.inner.delete(slot)
        }
    }
    let store = Arc::new(JournalVanishes {
        inner: MemoryStore::new(),
        db: std::sync::OnceLock::new(),
    });
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    store.db.set(app.dir.path().join("state/desk.db")).unwrap();
    let key = "syntheticAlreadyRemovedTokenFFF42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 503);
    rusqlite::Connection::open(store.db.get().unwrap())
        .unwrap()
        .execute_batch("ALTER TABLE hidden_credential_ops RENAME TO credential_ops;")
        .unwrap();
    assert!(app.state.redactor().contains_secret(key));
    assert_eq!(
        call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/settings/assistant/key/retry",
            json!({})
        )
        .await
        .0,
        200
    );
    assert!(app.store.credential_slots_in_use().unwrap().is_empty());
    app.clock.advance(std::time::Duration::from_secs(601));
    assert!(!app.state.redactor().contains_secret(key));
}

/// Every string in a JSON value, decoded.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.iter().for_each(|(k, x)| {
            out.push(k.clone());
            strings(x, out)
        }),
        _ => {}
    }
}

/// HTML with the entities the templates produce decoded.
fn html_text(html: &str) -> String {
    html.replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Reviews P33-C1, P34-C1: errors built from input that parsed never show
/// a saved key, however it is quoted, and stay valid JSON. Keys with `"`,
/// `\` and `&` defeat raw-byte checks; the decoded strings are checked.
#[tokio::test]
async fn handler_errors_never_show_saved_keys() {
    for key in [
        "syntheticSavedHandlerSecretJJJ42",
        "synthetic\"QuoteSecret42",
        "synthetic\\SlashSecret42",
        "synthetic&HtmlSecret42",
        "synthetic\u{200b}ZeroWidthSecret42",
    ] {
        let (app, c, csrf) = owner(Options::default()).await;
        assert_eq!(save(&app, &c, &csrf, 0, key).await, 200, "{key}");
        let cases = [
            (
                "/api/scope".to_owned(),
                json!({ "expected_rev": 1, "records": { key: true } }),
            ),
            (
                "/api/review".to_owned(),
                json!({ "expected_rev": 1, "records": [key] }),
            ),
            (
                format!(
                    "/api/hosts/{}/delete",
                    key.replace('\\', "%5C")
                        .replace('"', "%22")
                        .replace('&', "%26")
                ),
                json!({ "expected_rev": 1 }),
            ),
            (
                "/api/records".to_owned(),
                json!({ "expected_rev": 1, "record": { key: "x" } }),
            ),
        ];
        for (path, b) in cases {
            let (s, _, text) = call(&app, &c, &csrf, Method::POST, &path, b).await;
            assert!(s == 422 || s == 400, "{key} {path}: {s} {text}");
            let v: Value =
                serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"));
            let mut all = Vec::new();
            strings(&v, &mut all);
            let debug = format!("{key:?}");
            let debug = &debug[1..debug.len() - 1];
            assert!(
                all.iter().all(|t| !t.contains(key) && !t.contains(debug)),
                "{key} {path}: {v}"
            );
            let _ = v;
        }
    }
}

/// Review P34-C1: catalog text (here a host's name) holding a saved key is
/// refused, so no page shows it.
#[tokio::test]
async fn catalog_text_refuses_saved_keys() {
    let key = "synthetic&HtmlSecret42";
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let rev = app.store.current_catalog().unwrap().unwrap().0;
    let body = json!({ "expected_rev": rev, "id": "demo-new", "name": format!("Host {key}"), "transport": "local" });
    let (s, v, _) = call(&app, &c, &csrf, Method::POST, "/api/hosts", body).await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(app.store.current_catalog().unwrap().unwrap().0, rev);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html_text(&html).contains(key));
    // Other edits still work.
    let body =
        json!({ "expected_rev": rev, "id": "demo-new", "name": "Host new", "transport": "local" });
    assert_eq!(
        call(&app, &c, &csrf, Method::POST, "/api/hosts", body)
            .await
            .0,
        200
    );
}

/// Review P34-C2: a saved key that is an ordinary word or number changes
/// nothing in pages or JSON structure.
#[tokio::test]
async fn common_word_keys_leave_structure_alone() {
    for key in ["password", "12345678", "internal"] {
        let (app, c, csrf) = owner(Options::default()).await;
        assert_eq!(save(&app, &c, &csrf, 0, key).await, 200, "{key}");
        let (_, login) = page(&app, &client(), "/login").await;
        assert!(login.contains(r#"type="password""#), "{key}: {login}");
        let (s, _, text) = call(
            &app,
            &c,
            &csrf,
            Method::POST,
            "/api/scope",
            json!({ "expected_rev": 12345678, "records": {} }),
        )
        .await;
        assert_eq!(s, 409, "{key}: {text}");
        let v: Value =
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("{key}: not JSON: {text}"));
        assert!(v.is_object());
    }
}

/// Review P33-C2: a saved key unreadable after a restart (the real file
/// store, refused for its mode) blocks new settings text until it can be
/// read, and changes nothing else.
#[tokio::test]
async fn unreadable_key_after_restart_blocks_new_text() {
    use std::os::unix::fs::PermissionsExt;
    let (app, c, csrf) = owner(Options::default()).await;
    let key = "syntheticRealFileRecoveryPPP42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let slot = app
        .store
        .current_config()
        .unwrap()
        .unwrap()
        .credential
        .unwrap()
        .slot
        .slot;
    let dir = app.dir.path().join("state/secrets");
    let path = dir.join(slot.as_str());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let app = restart(
        app,
        Arc::new(ud_secrets::file::FileStore::open(&dir).unwrap()),
    )
    .await;
    assert_eq!(app.state.load_saved_keys(), 1);
    let mut b = settings(1, "openai-compatible", Some("https://llm.example/v1"));
    b["model"] = json!(key);
    let (s, v, text) = call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b).await;
    assert_eq!(s, 503, "{v}");
    assert!(!text.contains(key));
    assert_eq!(app.store.current_config().unwrap().unwrap().rev, 1);
    // Unchanged text still saves (here: an attach answer is not needed).
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::PUT,
        "/api/settings/assistant",
        settings(1, "openai-compatible", Some("https://llm.example/v1")),
    )
    .await;
    assert_eq!(s, 200);
    // Readable again: the key is known and refused as text.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut b = settings(2, "openai-compatible", Some("https://llm.example/v1"));
    b["model"] = json!(key);
    let (s, _, _) = call(&app, &c, &csrf, Method::PUT, "/api/settings/assistant", b).await;
    assert_eq!(s, 422);
    assert!(app.state.redactor().contains_secret(key));
}

/// A store whose reads fail a set number of times.
#[derive(Default)]
struct TransientRead {
    inner: MemoryStore,
    fail: std::sync::atomic::AtomicUsize,
}

impl SecretStore for TransientRead {
    fn backend(&self) -> SecretBackend {
        SecretBackend::Memory
    }
    fn store_id(&self) -> StoreId {
        self.inner.store_id()
    }
    fn put(&self, slot: &SlotId, key: &ApiKey) -> Result<(), StoreError> {
        self.inner.put(slot, key)
    }
    fn get(&self, slot: &SlotId) -> Result<ApiKey, StoreError> {
        if self
            .fail
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(StoreError::Io);
        }
        self.inner.get(slot)
    }
    fn delete(&self, slot: &SlotId) -> Result<(), StoreError> {
        self.inner.delete(slot)
    }
}

/// Review P33-C2: a status read that succeeds registers the key it read.
#[tokio::test]
async fn status_read_registers_the_key() {
    let store = Arc::new(TransientRead::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticTransientReadQQQ42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    store.fail.store(2, Ordering::SeqCst);
    let app = restart(app, store.clone()).await;
    let v = get(&app, &c, &csrf).await;
    assert_eq!(v["key"]["state"], "configured");
    assert!(app.state.redactor().contains_secret(key));
}

/// Review P33-C2: an unfinished write's slot that reads as missing still
/// counts as unresolved after a restart.
#[tokio::test]
async fn temporary_copy_counts_as_unresolved_after_restart() {
    let store = Arc::new(TempOnly::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    assert_eq!(
        save(&app, &c, &csrf, 0, "syntheticRestartTempLLL42").await,
        503
    );
    let app = restart(app, store.clone()).await;
    assert_eq!(app.state.load_saved_keys(), 1);
    assert_eq!(app.state.reconcile_keys().unwrap(), 1);
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/settings/assistant/configure",
        with_key(
            settings(0, "openai-compatible", Some("https://llm.example/v1")),
            KEY,
        ),
    )
    .await;
    assert_eq!(s, 503);
}

/// Review P35-C1: a host ID Rust quotes with `\u{..}` escapes, from a key
/// with a zero-width space.
#[tokio::test]
async fn debug_escaped_host_id_is_not_shown() {
    let key = "synthetic\u{200b}ZeroWidthSecret42";
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let rev = app.store.current_catalog().unwrap().unwrap().0;
    let body = json!({ "expected_rev": rev, "id": key, "name": "Host", "transport": "local" });
    let (s, _, text) = call(&app, &c, &csrf, Method::POST, "/api/hosts", body).await;
    assert_eq!(s, 422, "{text}");
    let debug = format!("{key:?}");
    assert!(
        !text.contains(key) && !text.contains(&debug[1..debug.len() - 1]),
        "{text}"
    );
    assert!(!text.contains("ZeroWidthSecret42"), "{text}");
}

/// Review P35-C2: while a saved key is unreadable, catalog edits that add
/// text wait; once it is readable, it is known before the edit is checked.
#[tokio::test]
async fn catalog_edits_wait_for_unresolved_keys() {
    let store = Arc::new(Selective::default());
    let (app, c, csrf) = owner(Options {
        secret_store: Some(store.clone()),
        ..Options::default()
    })
    .await;
    let key = "syntheticCatalogTokenRRR42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    store.fail_get.store(true, Ordering::SeqCst);
    let app = restart(app, store.clone()).await;
    let rev = app.store.current_catalog().unwrap().unwrap().0;
    let host = |name: &str| json!({ "expected_rev": rev, "id": "demo-new", "name": name, "transport": "local" });
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        host(&format!("Host {key}")),
    )
    .await;
    assert_eq!(s, 503, "{text}");
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        host("Plain host"),
    )
    .await;
    assert_eq!(s, 503);
    assert_eq!(app.store.current_catalog().unwrap().unwrap().0, rev);
    // Readable again: the key is known and refused; other text is saved.
    store.fail_get.store(false, Ordering::SeqCst);
    let (s, _, text) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        host(&format!("Host {key}")),
    )
    .await;
    assert_eq!(s, 422, "{text}");
    let (s, _, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        host("Plain host"),
    )
    .await;
    assert_eq!(s, 200);
}

/// Review P35-C4: a key that is a schema word does not block catalog edits.
#[tokio::test]
async fn schema_word_key_does_not_block_catalog_edits() {
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, "transport").await, 200);
    let rev = app.store.current_catalog().unwrap().unwrap().0;
    let body = json!({ "expected_rev": rev, "id": "demo-new", "name": "Plain host", "transport": "local" });
    let (s, v, _) = call(&app, &c, &csrf, Method::POST, "/api/hosts", body).await;
    assert_eq!(s, 200, "{v}");
}

/// Review P36-C2: the stored, normalized form is checked (a URL's host is
/// lowercased when parsed).
#[tokio::test]
async fn normalized_catalog_text_is_checked() {
    let key = "syntheticnormalizedsecret42";
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let rev = catalog_rev(&app);
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/records",
        json!({ "expected_rev": rev, "record": { "id": "demo-node", "upstream": {
            "adapter": "http_json",
            "url": "https://SYNTHETICNORMALIZEDSECRET42.example/version",
            "pointer": "/version", "scheme": "semver", "channel": "stable" } } }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(catalog_rev(&app), rev);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains(key));
}

/// Review P36-C3: text a page builds from several values is checked.
#[tokio::test]
async fn composed_catalog_text_is_checked() {
    let key = "synthetic@split.example";
    let (app, c, csrf) = owner(Options::default()).await;
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let rev = catalog_rev(&app);
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        json!({ "expected_rev": rev, "id": "split-host", "name": "Split host",
                "transport": "ssh", "user": "synthetic", "host": "split.example", "port": 22 }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains(key));
    // Another destination is fine.
    let (s, v, _) = call(
        &app,
        &c,
        &csrf,
        Method::POST,
        "/api/hosts",
        json!({ "expected_rev": rev, "id": "split-host", "name": "Split host",
                "transport": "ssh", "user": "deploy", "host": "split.example", "port": 22 }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
}

/// Review P35-C3: `import-catalog` refuses a catalog adding a saved key.
#[tokio::test]
async fn catalog_import_refuses_saved_keys() {
    let (app, c, csrf) = owner(Options::default()).await;
    let key = "syntheticImportTokenSSS42";
    assert_eq!(save(&app, &c, &csrf, 0, key).await, 200);
    let secrets = app.dir.path().join("state/secrets");
    let clock: Arc<dyn ud_core::clock::Clock> = app.clock.clone();
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let registry = ud_core::templates::ProbeRegistry::builtin();
    // The same catalog again adds nothing and passes.
    let same = ud_core::catalog::Catalog::from_sources(&src, &registry).unwrap();
    ud_web::check_catalog_import(&app.store, &secrets, clock.clone(), &same).unwrap();
    src.hosts = src
        .hosts
        .replacen("name = \"", &format!("name = \"{key} "), 1);
    let bad = ud_core::catalog::Catalog::from_sources(&src, &registry).unwrap();
    let err = ud_web::check_catalog_import(&app.store, &secrets, clock, &bad).unwrap_err();
    assert!(err.contains("must not contain an API key"), "{err}");
    assert!(!err.contains(key));
}

/// DESIGN 5.7: the state directory's identity events are shown in
/// Settings; a fresh state directory has none to show.
#[tokio::test]
async fn settings_shows_state_directory_events() {
    let (app, c, _csrf) = owner(Options::default()).await;
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(!html.contains("State directory"));
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO state_events(kind, at, recorded, current)
         VALUES ('enrolled', '2026-10-29T10:00:00.000000Z', NULL, 'inode 1 on device 2')",
        [],
    )
    .unwrap();
    let (_, html) = page(&app, &c, "/settings").await;
    assert!(html.contains("State directory"), "{html}");
    assert!(html.contains("Identity enrolled"), "{html}");
}
