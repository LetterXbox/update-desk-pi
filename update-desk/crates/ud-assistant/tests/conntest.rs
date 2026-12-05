//! The billable connection test (DESIGN 6.7; PLAN Task 18) with `fake_pi`
//! standing in for Pi. The fake is started as `<tmp>/bin/pi` and reads its
//! settings from `<tmp>/bin/fake_pi.env`, as in `tests/launch.rs`. The
//! request counts against a real Pi and a loopback provider are in
//! `tests/real_pi.rs`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use ud_assistant::conntest::{
    ConnTestOptions, ConnTestRequest, PROMPT, Refusal, TestResult, admit, run, run_with_deadline_at,
};
use ud_assistant::launch::LaunchPaths;
use ud_assistant::providers::catalog;
use ud_assistant::rpc::RpcOptions;
use ud_assistant::session::SessionState;
use ud_assistant::startup::StartupOptions;
use ud_core::clock::{Clock, TestClock};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_secrets::memory::MemoryStore;
use ud_secrets::ops::SlotRef;
use ud_secrets::{ApiKey, SlotId, normalize_key_input};
use ud_store::{Actor, ConfigFields, ConfigRevision, KeyChange, Store};

const NODE_DIR: &str = "/usr/bin";

struct Env {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    clock: Arc<TestClock>,
    redactor: Arc<Redactor>,
    secrets: MemoryStore,
}

impl Env {
    fn new(flags: &str, extra: &[(&str, &str)]) -> Env {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let mut conf = format!(
            "FAKE_PI_LOG={}\nFAKE_PI_FLAGS={flags}\n",
            dir.path().join("fake.log").display()
        );
        for (k, v) in extra {
            conf.push_str(&format!("{k}={v}\n"));
        }
        std::fs::write(bin.join("fake_pi.env"), conf).unwrap();
        std::fs::create_dir(dir.path().join("state")).unwrap();
        let store = Arc::new(Store::open(&dir.path().join("store")).unwrap());
        let clock = Arc::new(TestClock::new(Utc::now()));
        Env {
            store,
            redactor: Arc::new(Redactor::new(clock.clone())),
            clock,
            dir,
            secrets: MemoryStore::new(),
        }
    }

    fn paths(&self) -> LaunchPaths {
        LaunchPaths {
            state_dir: self.dir.path().join("state"),
            pi: self.dir.path().join("bin/pi"),
            node_dir: Some(NODE_DIR.into()),
            extension: PathBuf::new(),
        }
    }

    /// Saves a new current revision with a new key; returns it.
    fn save(&self) -> ConfigRevision {
        let cur = self.store.current_config().unwrap().map_or(0, |c| c.rev);
        let fields = ConfigFields {
            provider_id: "openai-compatible".into(),
            base_url: Some("http://127.0.0.1:9/v1".into()),
            origin: "http://127.0.0.1:9".into(),
            model: "test-model".into(),
        };
        let slot = SlotRef::new(&SlotId::new().unwrap(), &self.secrets);
        self.store
            .save_config(
                cur,
                &fields,
                KeyChange::New { slot, hint: None },
                None,
                Actor::Owner,
                Utc::now(),
            )
            .unwrap();
        self.store.current_config().unwrap().unwrap()
    }

    fn request(&self, rev: ConfigRevision, key: ApiKey) -> ConnTestRequest {
        self.request_with(rev, key, ConnTestOptions::default(), quick())
    }

    fn request_with(
        &self,
        rev: ConfigRevision,
        key: ApiKey,
        options: ConnTestOptions,
        rpc: RpcOptions,
    ) -> ConnTestRequest {
        ConnTestRequest {
            rev,
            catalog: catalog(),
            paths: self.paths(),
            key,
            store: self.store.clone(),
            clock: self.clock.clone(),
            redactor: self.redactor.clone(),
            rpc,
            startup: StartupOptions::default(),
            options,
        }
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("fake.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn logged(&self, prefix: &str) -> Vec<Value> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix(prefix))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// Every child gone and every launch directory removed.
    fn assert_torn_down(&self) {
        for s in self.logged("start ") {
            let pid = s["pid"].as_i64().unwrap() as i32;
            assert!(
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err(),
                "child {pid} still exists"
            );
        }
        let launches = self.dir.path().join("state/pi-launch");
        if launches.exists() {
            assert_eq!(std::fs::read_dir(launches).unwrap().count(), 0);
        }
    }
}

fn quick() -> RpcOptions {
    RpcOptions {
        response_timeout: Duration::from_millis(800),
        term_after: Duration::from_millis(400),
        kill_after: Duration::from_millis(400),
        ..RpcOptions::default()
    }
}

fn short() -> ConnTestOptions {
    ConnTestOptions {
        deadline: Duration::from_millis(400),
        abort_wait: Duration::from_millis(400),
    }
}

/// A key with known text, for looking for it.
fn key() -> (ApiKey, String) {
    let mut b = [0u8; 12];
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut b)
        .unwrap();
    let text = format!(
        "ud-test-{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    );
    (normalize_key_input(&text).unwrap(), text)
}

fn reply(stop: &str, text: &str, total: u64) -> String {
    json!({
        "role": "assistant",
        "content": if text.is_empty() { json!([]) } else { json!([{ "type": "text", "text": text }]) },
        "stopReason": stop,
        "usage": { "input": total.saturating_sub(1), "output": 1, "totalTokens": total },
    })
    .to_string()
}

fn error_reply(message: &str) -> String {
    json!({
        "role": "assistant",
        "content": [],
        "stopReason": "error",
        "errorMessage": message,
        "usage": { "input": 0, "output": 0, "totalTokens": 0 },
    })
    .to_string()
}

async fn run_with(flags: &str, extra: &[(&str, &str)]) -> (Env, TestResult) {
    let env = Env::new(flags, extra);
    let rev = env.save();
    let (k, _) = key();
    let r = run(env.request(rev, k)).await;
    (env, r)
}

#[test]
fn requires_acknowledgement() {
    let env = Env::new("", &[]);
    assert_eq!(
        admit(false, 0, &env.store, catalog()),
        Err(Refusal::NotAcknowledged)
    );
    assert_eq!(
        admit(true, 0, &env.store, catalog()),
        Err(Refusal::NotConfigured)
    );
    let rev = env.save();
    // Acknowledgement is checked first, even for the current revision.
    assert_eq!(
        admit(false, rev.rev, &env.store, catalog()),
        Err(Refusal::NotAcknowledged)
    );
    assert_eq!(
        admit(true, rev.rev - 1, &env.store, catalog()),
        Err(Refusal::Stale { current: rev.rev })
    );
    assert_eq!(admit(true, rev.rev, &env.store, catalog()), Ok(rev));
    assert!(env.log().is_empty(), "nothing launched");
}

#[tokio::test]
async fn success_requires_final_text_message() {
    let (env, r) = run_with("", &[("FAKE_PI_MESSAGE", &reply("stop", "OK", 13))]).await;
    assert!(r.ok, "{r:?}");
    assert_eq!(r.class, None);
    assert_eq!(r.pi_version.as_deref(), Some("1.7.0"));
    assert!(r.current);
    assert_eq!(r.usage.map(|u| u.total), Some(13));
    assert_eq!(
        r.message,
        format!(
            "Provider responded at {} UTC through Pi 1.7.0 (model test-model, 13 tokens, configuration rev {}).",
            env.clock.now_utc().format("%H:%M:%S"),
            r.rev
        )
    );
    // The one prompt the test sends.
    let prompts = env
        .log()
        .iter()
        .filter(|l| l.starts_with("in ") && l.contains(PROMPT))
        .count();
    assert_eq!(prompts, 1);
    env.assert_torn_down();

    // Pi exiting right after a normal settlement does not undo it.
    let (env, r) = run_with(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("stop", "OK", 4)),
            ("FAKE_PI_EXIT_AFTER_SETTLE", "1"),
        ],
    )
    .await;
    assert!(r.ok, "{r:?}");
    env.assert_torn_down();

    // A `length` stop with text is a reply.
    let (env, r) = run_with("", &[("FAKE_PI_MESSAGE", &reply("length", "OK", 5))]).await;
    assert!(r.ok, "{r:?}");
    env.assert_torn_down();

    // No text, or no assistant message at all, is not.
    let (env, r) = run_with("", &[("FAKE_PI_MESSAGE", &reply("stop", "", 5))]).await;
    assert_eq!((r.ok, r.class), (false, Some("provider_error")));
    assert_eq!(r.message, "The provider's reply had no text");
    env.assert_torn_down();
    let (env, r) = run_with("", &[]).await;
    assert_eq!((r.ok, r.class), (false, Some("provider_error")));
    assert_eq!(r.message, "Pi reported no reply from the provider");
    env.assert_torn_down();
}

#[tokio::test]
async fn error_stop_reason_is_failure() {
    let cases = [
        (
            r#"500: {"message":"The server had an internal error","type":"server_error","code":null}"#,
            "provider_error",
        ),
        (
            r#"udtest API error (429): {"message":"Rate limit reached","type":"rate_limit_error","code":null}"#,
            "rate_limited",
        ),
        (
            r#"429: {"message":"You exceeded your current quota.","type":"rate_limit_error","code":"insufficient_quota"}"#,
            "quota_exhausted",
        ),
        (
            r#"400: {"message":"Too long.","type":"invalid_request_error","code":"context_length_exceeded"}"#,
            "context_full",
        ),
        (
            r#"404: {"message":"The model does not exist.","type":"invalid_request_error","code":"model_not_found"}"#,
            "model_not_found",
        ),
        ("Connection error.", "network_unreachable"),
        (
            "Connection error.: connect ECONNREFUSED 127.0.0.1:43513",
            "network_unreachable",
        ),
    ];
    for (message, class) in cases {
        let (env, r) = run_with("", &[("FAKE_PI_MESSAGE", &error_reply(message))]).await;
        assert_eq!((r.ok, r.class), (false, Some(class)), "{message}");
        assert!(r.usage.is_none());
        env.assert_torn_down();
    }
}

#[tokio::test]
async fn auth_401_is_auth_rejected_redacted() {
    let env = Env::new(
        "",
        &[(
            "FAKE_PI_MESSAGE",
            &error_reply(
                r#"401: {"message":"Incorrect API key provided: {KEY}. See https://user:pw@platform.example.com/account/api-keys?k={KEY}.","type":"invalid_request_error","code":"invalid_api_key"}"#,
            ),
        )],
    );
    let rev = env.save();
    let (k, text) = key();
    env.redactor.add(SecretMatcher::new(&text));
    let r = run(env.request(rev, k)).await;
    assert_eq!((r.ok, r.class), (false, Some("auth_rejected")));
    assert!(!r.message.contains(&text), "{}", r.message);
    assert!(!r.message.contains("ud-test-"), "{}", r.message);
    assert!(
        r.message
            .starts_with("HTTP 401: Incorrect API key provided: ")
    );
    // URLs reduced to scheme and host.
    assert!(
        r.message.ends_with(". See https://platform.example.com"),
        "{}",
        r.message
    );
    assert!(!r.message.contains("api-keys") && !r.message.contains("user:pw"));
    assert!(r.message.chars().count() <= 200);
    let body = serde_json::to_string(&r).unwrap();
    assert!(!body.contains(&text));
    env.assert_torn_down();
}

#[tokio::test]
async fn long_messages_cut_after_redaction() {
    let (k, text) = key();
    // The limit falls inside the key.
    let message = format!("500: {}{text}{}", "x".repeat(180), "y".repeat(50));
    let env = Env::new("", &[("FAKE_PI_MESSAGE", &error_reply(&message))]);
    env.redactor.add(SecretMatcher::new(&text));
    let rev = env.save();
    let r = run(env.request(rev, k)).await;
    assert_eq!(r.message.chars().count(), 200);
    assert!(r.message.ends_with('…'));
    // No prefix of the key survives the cut.
    assert!(!r.message.contains(&text[..12]), "{}", r.message);
    env.assert_torn_down();
}

#[tokio::test]
async fn timeout_aborts_then_shuts_down() {
    for flags in ["hold", "hold,ignore_abort"] {
        let env = Env::new(flags, &[]);
        let rev = env.save();
        let (k, _) = key();
        let started = std::time::Instant::now();
        let r = run(env.request_with(rev, k, short(), quick())).await;
        assert_eq!((r.ok, r.class), (false, Some("timeout")), "{flags}");
        assert_eq!(r.message, "No reply within 400 ms; the test was stopped");
        // 400 ms to the deadline, at most 400 ms more to settle, then the
        // shutdown ladder.
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            env.log()
                .iter()
                .any(|l| l.starts_with("in ") && l.contains("\"abort\"")),
            "{flags}: abort sent"
        );
        env.assert_torn_down();
    }
}

/// The deadline is checked before events, so a child that keeps sending
/// them cannot hold it off.
#[tokio::test]
async fn deadline_not_held_off_by_events() {
    let env = Env::new("hold,event_stream", &[]);
    let rev = env.save();
    let (k, _) = key();
    let started = std::time::Instant::now();
    let r = run(env.request_with(rev, k, short(), quick())).await;
    assert_eq!(r.class, Some("timeout"));
    // Well before the 3 s stream would have ended.
    assert!(started.elapsed() < Duration::from_millis(2500));
    env.assert_torn_down();
}

#[tokio::test]
async fn no_prompt_response_is_uncertain() {
    let (env, r) = run_with("no_prompt_response", &[]).await;
    assert_eq!((r.ok, r.class), (false, Some("uncertain")));
    assert!(r.message.contains("may have been billed"), "{}", r.message);
    env.assert_torn_down();

    // So is reaching the deadline before the prompt's response, with a
    // response timeout longer than the deadline.
    let env = Env::new("no_prompt_response", &[]);
    let rev = env.save();
    let (k, _) = key();
    let rpc = RpcOptions {
        response_timeout: Duration::from_secs(30),
        ..quick()
    };
    let r = run(env.request_with(rev, k, short(), rpc)).await;
    assert_eq!(r.class, Some("uncertain"));
    assert!(
        r.message.contains("not acknowledged in time"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // The deadline falls while the session is already giving up on the
    // prompt's response (review P54-C1).
    let env = Env::new("no_prompt_response,ignore_abort", &[]);
    let rev = env.save();
    let (k, _) = key();
    let rpc = RpcOptions {
        response_timeout: Duration::from_millis(300),
        ..quick()
    };
    let r = run(env.request_with(rev, k, short(), rpc)).await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    assert!(
        r.message.contains("not acknowledged in time"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // A run Pi reports without ever answering the prompt is not a
    // success, nor a provider error (review P53-C2).
    for extra in [vec![("FAKE_PI_MESSAGE", reply("stop", "OK", 3))], vec![]] {
        let extra: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let (env, r) = run_with("settle_without_response", &extra).await;
        assert_eq!((r.ok, r.class), (false, Some("uncertain")), "{r:?}");
        assert!(
            r.message.contains("not acknowledged in time"),
            "{}",
            r.message
        );
        env.assert_torn_down();
    }
    // Events before a response that does come are the run's.
    let (env, r) = run_with(
        "settled_before_response",
        &[("FAKE_PI_MESSAGE", &reply("stop", "OK", 3))],
    )
    .await;
    assert!(r.ok, "{r:?}");
    env.assert_torn_down();

    // So is Pi exiting once the prompt was accepted.
    let (env, r) = run_with("exit_on_prompt", &[]).await;
    assert_eq!(r.class, Some("uncertain"));
    env.assert_torn_down();
}

#[tokio::test]
async fn refused_prompt_is_pi_start_failed() {
    let (env, r) = run_with("refuse_prompt", &[]).await;
    assert_eq!(r.class, Some("pi_start_failed"), "{r:?}");
    assert!(r.message.contains("nothing was sent"), "{}", r.message);
    env.assert_torn_down();
}

/// The deadline is seen only once the session is in `state`, and has
/// passed by then: the order a slow scheduler could produce.
async fn at_deadline(
    flags: &str,
    extra: &[(&str, &str)],
    rpc: RpcOptions,
    state: SessionState,
) -> (Env, TestResult) {
    let env = Env::new(flags, extra);
    let rev = env.save();
    let (k, _) = key();
    let req = env.request_with(rev, k, ConnTestOptions::default(), rpc);
    let r = tokio::time::timeout(Duration::from_secs(20), run_with_deadline_at(req, state))
        .await
        .expect("the session reached the state");
    (env, r)
}

/// When the deadline is seen after the session has stopped by itself,
/// the outcome is what the session reported, as if the deadline had not
/// come; before that, it is `timeout` only for a prompt Pi had answered
/// (review P55-C1).
#[tokio::test]
async fn deadline_after_the_session_stopped() {
    // Pi exits without answering the prompt.
    let (env, r) = at_deadline("exit_unanswered", &[], quick(), SessionState::Stopped).await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    assert!(
        r.message
            .contains("Pi stopped after the test message was sent"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // Pi exits during a run it accepted.
    let (env, r) = at_deadline("exit_on_prompt", &[], quick(), SessionState::Stopped).await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    env.assert_torn_down();

    // The session gave up on the response after Pi reported a settled run.
    let (env, r) = at_deadline(
        "settle_without_response",
        &[("FAKE_PI_MESSAGE", &reply("stop", "OK", 3))],
        quick(),
        SessionState::Stopped,
    )
    .await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    assert!(
        r.message.contains("not acknowledged in time"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // A run that settled, and then Pi exited, is judged.
    let (env, r) = at_deadline(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("stop", "OK", 4)),
            ("FAKE_PI_EXIT_AFTER_SETTLE", "1"),
        ],
        quick(),
        SessionState::Stopped,
    )
    .await;
    assert!(r.ok, "{r:?}");
    env.assert_torn_down();
}

#[tokio::test]
async fn deadline_before_the_session_stopped() {
    // Giving up on the response (review P54-C1).
    let (env, r) = at_deadline(
        "no_prompt_response,ignore_abort",
        &[],
        quick(),
        SessionState::Uncertain,
    )
    .await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    assert!(
        r.message.contains("not acknowledged in time"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // Still waiting for the response.
    let rpc = RpcOptions {
        response_timeout: Duration::from_secs(30),
        ..quick()
    };
    let (env, r) = at_deadline("no_prompt_response", &[], rpc, SessionState::Sending).await;
    assert_eq!(r.class, Some("uncertain"), "{r:?}");
    assert!(
        r.message.contains("not acknowledged in time"),
        "{}",
        r.message
    );
    env.assert_torn_down();

    // A run Pi accepted: `timeout`.
    let (env, r) = at_deadline("hold", &[], quick(), SessionState::Running).await;
    assert_eq!(r.class, Some("timeout"), "{r:?}");
    env.assert_torn_down();
}

#[tokio::test]
async fn stale_test_completion_labelled_earlier_configuration() {
    let env = Env::new(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("stop", "OK", 7)),
            ("FAKE_PI_RUN_MS", "1500"),
        ],
    );
    let rev = env.save();
    let (k, _) = key();
    let test = tokio::spawn(run(env.request(rev.clone(), k)));
    // The key is replaced while the test is running.
    while !env.log().iter().any(|l| l.starts_with("start ")) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let newer = env.save();
    assert_eq!(newer.rev, rev.rev + 1);
    let r = test.await.unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(r.rev, rev.rev);
    assert!(!r.current);
    assert!(
        r.message
            .contains(&format!("configuration rev {}", rev.rev))
    );
    env.assert_torn_down();
}

#[tokio::test]
async fn pi_missing_reports_pi_missing() {
    let env = Env::new("", &[]);
    let rev = env.save();
    let (k, _) = key();
    let mut req = env.request(rev, k);
    req.paths.pi = env.dir.path().join("bin/absent");
    let r = run(req).await;
    assert_eq!((r.ok, r.class), (false, Some("pi_missing")));
    assert_eq!(r.pi_version, None);
    env.assert_torn_down();

    let (env, r) = run_with("", &[("FAKE_PI_VERSION", "1.3.9")]).await;
    assert_eq!(r.class, Some("pi_unsupported_version"));
    env.assert_torn_down();

    let (env, r) = run_with("exit_at_start", &[]).await;
    assert_eq!(r.class, Some("pi_start_failed"));
    assert!(r.message.contains("nothing was sent"), "{}", r.message);
    env.assert_torn_down();
}
