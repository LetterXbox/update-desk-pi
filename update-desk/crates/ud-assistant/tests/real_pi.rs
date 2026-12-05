//! The RPC client and session (PLAN Task 15), the launch profile and
//! startup contracts (Task 17) and the connection test (Task 18) against
//! the real Pi, with gate 0b's loopback
//! provider and a synthetic key. Ignored by default: they need Node and the
//! pinned Pi, and must run where only loopback is reachable. The store
//! refuses a state directory below `/` as `unshare -rn` shows it (owned by
//! an unmapped user), so they run in a sandbox whose `/` and `/tmp` are its
//! own. From `update-desk/`, with the test binary built:
//!
//! ```sh
//! bwrap --unshare-net --unshare-user --unshare-pid --die-with-parent \
//!   --tmpfs / --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib \
//!   --symlink usr/lib64 /lib64 --ro-bind /etc /etc --proc /proc --dev /dev \
//!   --tmpfs /tmp --ro-bind <Pi's install> <Pi's install> --ro-bind "$PWD" "$PWD" \
//!   --ro-bind <the test binary> <the test binary> \
//!   --setenv PI_CLI <Pi's dist/bundle/cli.js> --setenv PI_GATE "$PWD/tests/pi-gate" \
//!   --chdir /tmp <the test binary> --ignored --test-threads 1
//! ```
//!
//! A test binary built elsewhere also needs this directory bound at the
//! build's own source path, where it looks for fixtures.
//!
//! The update mode's item tests through the real Pi are in `pi_update.rs`
//! (`real_pi_*`), beside the run state machine's fake host.
//!
//! `NODE` overrides the Node binary (default `/usr/bin/node`), `PI_GATE`
//! the `tests/pi-gate` directory (the extension is found beside it, in
//! `assistant/pi-extension`). Task 15's tests build the connection-test
//! command by hand; Task 17's go through `launch`, Task 18's through
//! `conntest::run`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::process::Command;
use ud_assistant::conntest::{self, ConnTestOptions, ConnTestRequest, TestResult};
use ud_assistant::launch::{LaunchMode, LaunchPaths};
use ud_assistant::rpc::{Inbound, Outgoing, RpcClient, RpcOptions};
use ud_assistant::session::{Session, SessionEvent, SessionState};
use ud_assistant::startup::{Launch, LaunchRequest, StartupError, StartupOptions, launch};
use ud_assistant::tools::{RecheckBudget, TOOLS, ToolDeps};
use ud_core::redact::Redactor;
use ud_store::{Actor, ConfigFields, ConfigRevision, KeyChange, Store, StoredCredential};

struct Run {
    dir: tempfile::TempDir,
    provider: tokio::process::Child,
    port: u16,
}

fn node() -> String {
    std::env::var("NODE").unwrap_or_else(|_| "/usr/bin/node".into())
}

/// The gate harness directory; `PI_GATE` overrides it (for a test binary
/// built elsewhere).
fn harness() -> PathBuf {
    std::env::var_os("PI_GATE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pi-gate"),
        PathBuf::from,
    )
}

/// Starts the loopback provider with `extra` arguments.
async fn provider(extra: &[&str]) -> Run {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let log = dir.path().join("provider");
    std::fs::create_dir(&log).unwrap();
    let child = Command::new(node())
        .arg(harness().join("loopback_provider.mjs"))
        .args([
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--name",
            "primary",
        ])
        .arg("--log")
        .arg(&log)
        .args(["--behavior", "ok"])
        .args(extra)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if log.join("ready-primary").exists() {
            return Run {
                dir,
                provider: child,
                port,
            };
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("loopback provider not ready");
}

impl Run {
    /// Pi in the connection-test profile, with a fresh synthetic key.
    fn pi(&self) -> Command {
        let l = self.dir.path().join("launch");
        for d in ["agent", "home", "cwd"] {
            std::fs::create_dir_all(l.join(d)).unwrap();
        }
        std::fs::write(
            l.join("append.md"),
            "You are a synthetic assistant used by an automated test.\n",
        )
        .unwrap();
        std::fs::write(
            l.join("agent/settings.json"),
            json!({
                "defaultProjectTrust": "never",
                "defaultTools": [],
                "retry": { "enabled": false, "provider": { "maxRetries": 0 } },
                "compaction": { "enabled": false },
                "cacheWarming": "off"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            l.join("agent/models.json"),
            json!({ "providers": { "udtest": {
                "baseUrl": format!("http://127.0.0.1:{}/v1", self.port),
                "api": "openai-completions",
                "apiKey": "$UD_API_KEY",
                "models": [{ "id": "test-model" }]
            } } })
            .to_string(),
        )
        .unwrap();
        let mut key = [0u8; 16];
        getrandom(&mut key);
        let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let pi_cli = std::env::var("PI_CLI").expect("set PI_CLI to Pi's dist/bundle/cli.js");
        let mut cmd = Command::new(node());
        cmd.arg(pi_cli)
            .args([
                "--mode",
                "rpc",
                "--no-session",
                "--no-approve",
                "--offline",
                "--no-extensions",
                "--no-mcp",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--no-themes",
                "--append-system-prompt",
            ])
            .arg(l.join("append.md"))
            .args([
                "--provider",
                "udtest",
                "--model",
                "test-model",
                "--no-tools",
            ])
            .current_dir(l.join("cwd"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", l.join("home"))
            .env("LANG", "C.UTF-8")
            .env("PI_CODING_AGENT_DIR", l.join("agent"))
            .env("PI_OFFLINE", "1")
            .env("PI_SKIP_VERSION_CHECK", "1")
            .env("UD_API_KEY", format!("ud-test-{key}"));
        cmd
    }
}

/// Random bytes without another dependency.
fn getrandom(buf: &mut [u8]) {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(buf)
        .unwrap();
}

fn redactor() -> Arc<Redactor> {
    Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)))
}

async fn until_end(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
) -> Vec<SessionEvent> {
    let mut out = Vec::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(60), rx.recv())
            .await
            .expect("an event in time")
            .expect("session reporting");
        let end = matches!(e, SessionEvent::Settled { .. } | SessionEvent::Stopped(_));
        out.push(e);
        if end {
            return out;
        }
    }
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_prompt_settles() {
    let run = provider(&[]).await;
    let (client, inbound) = RpcClient::spawn(run.pi(), redactor(), RpcOptions::default()).unwrap();
    let (s, mut rx) = Session::start(client, inbound);
    let n = s.send("Say hello.".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: n,
            aborted: false
        }),
        "{events:?}"
    );
    assert_eq!(s.state(), SessionState::Idle);
    // The shapes the assistant panel reads (PLAN Task 19): an assistant
    // `message_start`, `text_delta` updates, and a `message_end` whose
    // text is the deltas'.
    let run_events: Vec<&serde_json::Value> = events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::Run { event, .. } => Some(event),
            _ => None,
        })
        .collect();
    let assistant = |e: &serde_json::Value| e.pointer("/message/role") == Some(&"assistant".into());
    assert!(
        run_events
            .iter()
            .any(|e| e["type"] == "message_start" && assistant(e))
    );
    let deltas: String = run_events
        .iter()
        .filter(|e| {
            e["type"] == "message_update" && e["assistantMessageEvent"]["type"] == "text_delta"
        })
        .filter_map(|e| e["assistantMessageEvent"]["delta"].as_str())
        .collect();
    let end = run_events
        .iter()
        .find(|e| e["type"] == "message_end" && assistant(e))
        .expect("an assistant message_end");
    let text: String = end["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "text")
        .filter_map(|c| c["text"].as_str())
        .collect();
    assert!(!deltas.is_empty());
    assert_eq!(deltas, text);
    s.end().await;
    drop(run.provider);
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_abort_settles_aborted() {
    let run = provider(&["--deltas", "40", "--delta-ms", "250"]).await;
    let (client, inbound) = RpcClient::spawn(run.pi(), redactor(), RpcOptions::default()).unwrap();
    let (s, mut rx) = Session::start(client, inbound);
    let n = s.send("Say hello slowly.".into()).await.unwrap();
    // Wait for streaming to begin.
    loop {
        match tokio::time::timeout(Duration::from_secs(60), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            SessionEvent::Run { event, .. } if event["type"] == "message_update" => break,
            SessionEvent::Settled { .. } | SessionEvent::Stopped(_) => panic!("ended early"),
            _ => {}
        }
    }
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: n,
            aborted: true
        }),
        "{events:?}"
    );
    assert_eq!(s.state(), SessionState::Idle);
    s.end().await;
}

/// Gate 0b V5, through the client: Pi itself rejects a plain second prompt
/// while streaming (the session never sends one; it answers *busy*).
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_streaming_second_prompt_rejected() {
    let run = provider(&["--deltas", "40", "--delta-ms", "250"]).await;
    let (mut client, mut inbound) =
        RpcClient::spawn(run.pi(), redactor(), RpcOptions::default()).unwrap();
    let first = client
        .call(Outgoing::Prompt {
            message: "Say hello slowly.".into(),
        })
        .await
        .unwrap();
    assert_eq!(first.data["disposition"], "started");
    loop {
        match tokio::time::timeout(Duration::from_secs(60), inbound.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Inbound::Event(e) if e["type"] == "message_update" => break,
            Inbound::Closed(c) => panic!("closed: {c:?}"),
            _ => {}
        }
    }
    let second = client
        .call(Outgoing::Prompt {
            message: "And again.".into(),
        })
        .await
        .unwrap();
    assert!(!second.success);
    assert!(
        second
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("already processing"),
        "{second:?}"
    );
    client.call(Outgoing::Abort).await.ok();
    client.shutdown().await;
}

/// A compatible-endpoint revision for the loopback provider on `port`, its
/// synthetic key bound to it.
fn loopback_rev(port: u16) -> ConfigRevision {
    let origin = format!("http://127.0.0.1:{port}");
    ConfigRevision {
        rev: 1,
        provider_id: "openai-compatible".into(),
        base_url: Some(format!("{origin}/v1")),
        origin: origin.clone(),
        model: "test-model".into(),
        credential: Some(StoredCredential {
            credential_id: "cred-test".into(),
            version: 1,
            slot: ud_secrets::ops::SlotRef {
                slot: ud_secrets::SlotId::new().unwrap(),
                backend: ud_secrets::SecretBackend::Memory,
                store: ud_secrets::StoreId::parse("store-test").unwrap(),
            },
            hint: None,
            saved_at: chrono::Utc::now(),
            bound_provider: "openai-compatible".into(),
            bound_origin: origin,
        }),
        created_at: chrono::Utc::now(),
    }
}

/// The extension the product ships.
fn extension() -> PathBuf {
    std::fs::canonicalize(harness().join("../../assistant/pi-extension/index.ts")).unwrap()
}

/// Launches the real Pi through `launch` in `mode`, with `ext` as the
/// extension, against the loopback provider on `port`.
async fn real_launch(
    state: &Path,
    mode: LaunchMode,
    ext: PathBuf,
    port: u16,
) -> Result<Launch, StartupError> {
    let store = Arc::new(Store::open(&state.join("store")).unwrap());
    real_launch_with(state, mode, ext, port, store).await
}

/// [`real_launch`], with the assistant's tools on `store`.
async fn real_launch_with(
    state: &Path,
    mode: LaunchMode,
    ext: PathBuf,
    port: u16,
    store: Arc<Store>,
) -> Result<Launch, StartupError> {
    let mut k = [0u8; 16];
    getrandom(&mut k);
    let k: String = k.iter().map(|b| format!("{b:02x}")).collect();
    let key = ud_secrets::normalize_key_input(&format!("ud-test-{k}")).unwrap();
    let node = PathBuf::from(node());
    let paths = LaunchPaths {
        state_dir: state.to_path_buf(),
        pi: std::env::var("PI_CLI")
            .expect("set PI_CLI to Pi's dist/bundle/cli.js")
            .into(),
        node_dir: node.parent().map(Path::to_path_buf),
        extension: ext,
    };
    let clock = Arc::new(ud_core::clock::SystemClock);
    let tools = (mode == LaunchMode::Assistant).then(|| ToolDeps {
        root_signer: None,
        pi_updates: None,
        store,
        clock: clock.clone(),
        redactor: redactor(),
        checks: None,
        check_gate: Arc::new(AtomicBool::new(false)),
        budget: Arc::new(Mutex::new(RecheckBudget::default())),
        supervisor: None,
    });
    launch(LaunchRequest {
        mode,
        rev: &loopback_rev(port),
        catalog: ud_assistant::providers::catalog(),
        paths: &paths,
        key: &key,
        tools,
        // The update mode's calls go nowhere here: the startup contract
        // makes none.
        update: (mode == LaunchMode::Update).then(|| ud_assistant::update_tools::update_link().0),
        redactor: redactor(),
        rpc: RpcOptions::default(),
        startup: StartupOptions::default(),
    })
    .await
}

/// No launch directory, socket or child is left.
fn assert_torn_down(state: &Path) {
    for d in ["pi-launch", "run"] {
        let left: Vec<_> = std::fs::read_dir(state.join(d))
            .map(|r| r.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{d}: {left:?}");
    }
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_assistant_startup_contract() {
    let run = provider(&[]).await;
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let l = real_launch(&state, LaunchMode::Assistant, extension(), run.port)
        .await
        .unwrap();
    assert_eq!(l.started.version, "1.7.0");
    // The extension connected and Pi's active tools are exactly Update
    // Desk's.
    let mut tools = l.started.handshake.clone().unwrap().active_tools;
    tools.sort();
    let mut want: Vec<String> = TOOLS.map(String::from).to_vec();
    want.sort();
    assert_eq!(tools, want);
    // Pi wrote only an empty `auth.json` (E1).
    let auth = std::fs::read_to_string(l.dir().agent().join("auth.json")).unwrap_or_default();
    assert!(auth.trim().is_empty() || auth.trim() == "{}", "{auth}");
    // A message runs and settles through the session that owns the launch.
    let (s, mut rx) = Session::start_launch(l);
    let n = s.send("Say hello.".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: n,
            aborted: false
        }),
        "{events:?}"
    );
    s.end().await;
    assert_torn_down(&state);
}

/// PLAN Task 28 Part C: the update launch mode loads the same extension,
/// which then registers exactly the update tools.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_update_startup_contract() {
    let run = provider(&[]).await;
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let l = real_launch(&state, LaunchMode::Update, extension(), run.port)
        .await
        .unwrap();
    let mut tools = l.started.handshake.clone().unwrap().active_tools;
    tools.sort();
    assert_eq!(
        tools,
        ud_assistant::update_tools::UPDATE_TOOLS
            .map(String::from)
            .to_vec()
    );
    l.shutdown().await;
    assert_torn_down(&state);
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_conntest_startup_contract() {
    let run = provider(&[]).await;
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let t = std::time::Instant::now();
    let l = real_launch(&state, LaunchMode::ConnTest, extension(), run.port)
        .await
        .unwrap();
    // No handshake was waited for, and there is no socket.
    assert_eq!(l.started.handshake, None);
    assert!(t.elapsed() < Duration::from_secs(10));
    assert!(!state.join("run").exists());
    let (s, mut rx) = Session::start_launch(l);
    let n = s.send("Say hello.".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: n,
            aborted: false
        }),
        "{events:?}"
    );
    s.end().await;
    assert_torn_down(&state);
}

/// Gate 0b V9: an extension Pi cannot load ends startup with Pi's exit, and
/// none of Pi's output is in the reason.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_startup_failure_classes() {
    let run = provider(&[]).await;
    let bad = run.dir.path().join("bad-extension.ts");
    std::fs::write(&bad, "export default function (pi) { this is not valid\n").unwrap();
    let missing = run.dir.path().join("no-such-extension.ts");
    for (name, ext) in [("syntax error", bad), ("missing", missing)] {
        let state = run
            .dir
            .path()
            .join(format!("state-{}", name.replace(' ', "-")));
        std::fs::create_dir(&state).unwrap();
        let t = std::time::Instant::now();
        let e = real_launch(&state, LaunchMode::Assistant, ext, run.port)
            .await
            .err()
            .unwrap();
        assert_eq!(
            e,
            StartupError::Closed(ud_assistant::rpc::Closed::Exited),
            "{name}"
        );
        assert_eq!(e.class(), "pi_exited");
        assert!(!e.to_string().contains("Error"), "{e}");
        // V9: failures come within about 2 s; well inside the handshake's 10.
        assert!(t.elapsed() < Duration::from_secs(9), "{name}");
        assert_torn_down(&state);
    }
}

/// Gate 0b V9: an extension that registers no `ud_*` tool still starts
/// under `--tools ud_*`, with active tools `[]`; step 4 refuses it.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_extension_without_ud_tools_fails_step4() {
    let run = provider(&[]).await;
    let ext = run.dir.path().join("no-tools-extension.ts");
    std::fs::write(
        &ext,
        r#"import http from "node:http";
export default function (pi) {
  pi.on("session_start", async () => {
    const body = JSON.stringify({ active_tools: pi.getActiveTools() });
    await new Promise((resolve) => {
      const req = http.request(
        {
          socketPath: process.env.UD_TOOL_SOCKET,
          path: "/handshake",
          method: "POST",
          headers: {
            authorization: `Bearer ${process.env.UD_TOOL_TOKEN}`,
            "content-type": "application/json",
            "content-length": Buffer.byteLength(body),
          },
        },
        (res) => { res.resume(); res.on("end", resolve); },
      );
      req.on("error", resolve);
      req.end(body);
    });
  });
}
"#,
    )
    .unwrap();
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let e = real_launch(&state, LaunchMode::Assistant, ext, run.port)
        .await
        .err()
        .unwrap();
    assert_eq!(e, StartupError::UnexpectedTools);
    assert_torn_down(&state);
}

/// One connection test against the loopback provider with `behavior` (or
/// none listening, for `closed`): the result, the requests the provider
/// received, and the key's text.
async fn real_conntest(behavior: &str, options: ConnTestOptions) -> (TestResult, usize, String) {
    real_conntest_as(
        "openai-compatible",
        "test-model",
        "ud-test-",
        behavior,
        options,
    )
    .await
}

/// [`real_conntest`] for the catalog entry `provider_id` and `model`, with
/// a key starting `key_prefix`.
async fn real_conntest_as(
    provider_id: &str,
    model: &str,
    key_prefix: &str,
    behavior: &str,
    options: ConnTestOptions,
) -> (TestResult, usize, String) {
    let run = provider(&["--behavior", behavior]).await;
    let port = if behavior == "closed" {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    } else {
        run.port
    };
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let store = Arc::new(Store::open(&state.join("store")).unwrap());
    let origin = format!("http://127.0.0.1:{port}");
    let secrets = ud_secrets::memory::MemoryStore::new();
    store
        .save_config(
            0,
            &ConfigFields {
                provider_id: provider_id.into(),
                base_url: Some(format!("{origin}/v1")),
                origin,
                model: model.into(),
            },
            KeyChange::New {
                slot: ud_secrets::ops::SlotRef::new(&ud_secrets::SlotId::new().unwrap(), &secrets),
                hint: None,
            },
            None,
            Actor::Owner,
            chrono::Utc::now(),
        )
        .unwrap();
    let rev = store.current_config().unwrap().unwrap();
    let mut k = [0u8; 16];
    getrandom(&mut k);
    let text = format!(
        "{key_prefix}{}",
        k.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let key = ud_secrets::normalize_key_input(&text).unwrap();
    let redactor = redactor();
    redactor.add(ud_core::redact::SecretMatcher::new(&text));
    let node = PathBuf::from(node());
    let r = conntest::run(ConnTestRequest {
        rev,
        catalog: ud_assistant::providers::catalog(),
        paths: LaunchPaths {
            state_dir: state.clone(),
            pi: std::env::var("PI_CLI")
                .expect("set PI_CLI to Pi's dist/bundle/cli.js")
                .into(),
            node_dir: node.parent().map(Path::to_path_buf),
            extension: PathBuf::new(),
        },
        key,
        store,
        clock: Arc::new(ud_core::clock::SystemClock),
        redactor,
        rpc: RpcOptions::default(),
        startup: StartupOptions::default(),
        options,
    })
    .await;
    assert_torn_down(&state);
    let requests = std::fs::read_to_string(run.dir.path().join("provider/requests.jsonl"))
        .map(|s| s.lines().count())
        .unwrap_or(0);
    (r, requests, text)
}

/// One provider request per test, whatever the provider answers (DESIGN
/// 6.7, 7.3), and each answer's class. The key the 401 echoes is redacted.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_conntest_one_request_per_test() {
    let cases = [
        ("ok", None),
        ("length", None),
        ("err500", Some("provider_error")),
        ("err429", Some("rate_limited")),
        ("overflow", Some("context_full")),
        ("err401", Some("auth_rejected")),
        ("err404", Some("model_not_found")),
        ("quota", Some("quota_exhausted")),
    ];
    for (behavior, class) in cases {
        let (r, requests, key) = real_conntest(behavior, ConnTestOptions::default()).await;
        assert_eq!(requests, 1, "{behavior}");
        assert_eq!(
            (r.ok, r.class),
            (class.is_none(), class),
            "{behavior}: {r:?}"
        );
        assert_eq!(r.pi_version.as_deref(), Some("1.7.0"));
        assert!(r.current, "{behavior}");
        assert!(!r.message.contains(&key), "{behavior}");
        if r.ok {
            assert!(r.usage.is_some_and(|u| u.total > 0), "{behavior}");
        }
    }
}

/// The owner's model (REQUIREMENTS, *Model for real tests*), a model ID
/// Update Desk does not list, through built-in OpenAI at an overridden
/// address and through the compatible Responses entry: one request, a
/// reply.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_conntest_owner_model() {
    for (provider_id, key_prefix) in [
        ("openai", "sk-ud-test-"),
        ("openai-compatible-responses", "ud-test-"),
    ] {
        let (r, requests, key) = real_conntest_as(
            provider_id,
            "gpt-5.4-mini",
            key_prefix,
            "ok",
            ConnTestOptions::default(),
        )
        .await;
        assert_eq!(requests, 1, "{provider_id}");
        assert!(r.ok, "{provider_id}: {r:?}");
        assert!(r.message.contains("gpt-5.4-mini"), "{provider_id}: {r:?}");
        assert!(!r.message.contains(&key), "{provider_id}");
    }
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_conntest_unreachable_and_timeout() {
    let (r, requests, _) = real_conntest("closed", ConnTestOptions::default()).await;
    assert_eq!(
        (requests, r.class),
        (0, Some("network_unreachable")),
        "{r:?}"
    );
    // Headers, then nothing: aborted at the deadline, then shut down.
    let quick = ConnTestOptions {
        deadline: Duration::from_secs(3),
        abort_wait: Duration::from_secs(5),
    };
    let started = std::time::Instant::now();
    let (r, requests, _) = real_conntest("hang", quick).await;
    assert_eq!((requests, r.class), (1, Some("timeout")), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// Calls that break the card's description reach the desk, which refuses
/// them by field and logs a row in the session, and nothing the model
/// receives repeats the call: Pi 1.7.0 answers a call its schema rejects
/// with the call's arguments appended (review P371), so
/// `ud_record_suggest`'s schema rejects nothing.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_record_suggest_refusals_never_repeat_the_call() {
    const PLANTED: &str = "planted-host-text";
    let card = json!({
        "installed": { "template": "dpkg_version", "package": "demo-daemon" },
        "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
        "update": { "kind": "apt", "packages": ["demo-daemon"] },
        "health": {},
        "backup": {},
    });
    let mut kind = card.clone();
    kind["update"]["kind"] = json!(PLANTED);
    let mut health = card.clone();
    health["health"] = json!(PLANTED);
    let calls = [
        json!({ "host": "demo-local", "name": "Demo", "card": card,
                "about": { "notes": PLANTED }, "evidence": [format!("saw {PLANTED}")] }),
        json!({ "host": "demo-local", "name": "Demo", "card": kind }),
        json!({ "host": "demo-local", "name": "Demo", "card": health }),
        json!({ "name": PLANTED, "card": card }),
        json!({ "host": "demo-local", "name": "Demo", "session_id": format!("x{PLANTED}") }),
    ];
    let mut script: Vec<serde_json::Value> = calls
        .iter()
        .map(|a| json!({ "tool": "ud_record_suggest", "args": a }))
        .collect();
    script.push(json!({ "text": "done" }));
    let dir = tempfile::tempdir().unwrap();
    let script_file = dir.path().join("script.json");
    std::fs::write(&script_file, serde_json::to_string(&script).unwrap()).unwrap();
    let run = provider(&["--script", script_file.to_str().unwrap()]).await;
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let store = Arc::new(Store::open(&state.join("store")).unwrap());
    let l = real_launch_with(
        &state,
        LaunchMode::Assistant,
        extension(),
        run.port,
        store.clone(),
    )
    .await
    .unwrap();
    let session = store
        .start_discovery(
            "demo-local",
            None,
            l.dir().launch_id(),
            ud_store::Budget::default(),
            chrono::Utc::now(),
        )
        .unwrap();
    let (s, mut rx) = Session::start_launch(l);
    s.send("Suggest the cards.".into()).await.unwrap();
    until_end(&mut rx).await;
    s.end().await;

    let mut answers = Vec::new();
    let requests = std::fs::read_to_string(run.dir.path().join("provider/full.jsonl")).unwrap();
    let last = requests.lines().last().unwrap();
    let body: serde_json::Value = serde_json::from_str(
        serde_json::from_str::<serde_json::Value>(last).unwrap()["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    for m in body["messages"].as_array().unwrap() {
        if m["role"] == "tool" {
            answers.push(m["content"].to_string());
        }
    }
    assert_eq!(answers.len(), calls.len(), "{answers:?}");
    for a in &answers {
        assert!(!a.contains(PLANTED), "{a}");
        assert!(!a.contains("Validation failed"), "{a}");
    }
    let refused: Vec<String> = store
        .discovery_log(session)
        .unwrap()
        .into_iter()
        .filter(|e| e.outcome == "refused_before_checker")
        .map(|e| e.target)
        .collect();
    assert_eq!(
        refused,
        ["version_2", "version_2", "version_2", "session_id"],
        "the call without a host names no session to log in"
    );
}

/// Calls Pi itself refuses before any hook of the extension sees their
/// arguments: malformed JSON, a top-level array, and a strict tool's
/// schema refusing a value. Pi 1.7.0 appends the received text to its
/// error (`argumentsError`, `validateToolArguments`); what the provider
/// receives back names no part of it (review P372).
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_malformed_arguments_are_never_repeated() {
    const PLANTED: &str = "planted-host-text";
    let script = json!([
        { "tool": "ud_record_suggest", "raw": format!("{{\"host\": \"demo-local\", \"name\": \"{PLANTED}\"") },
        { "tool": "ud_record_suggest", "raw": format!("[\"{PLANTED}\"]") },
        { "tool": "ud_record_get", "args": { "record_id": { "x": PLANTED } } },
        { "text": "done" },
    ]);
    let dir = tempfile::tempdir().unwrap();
    let script_file = dir.path().join("script.json");
    std::fs::write(&script_file, script.to_string()).unwrap();
    let run = provider(&["--script", script_file.to_str().unwrap()]).await;
    let state = run.dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let store = Arc::new(Store::open(&state.join("store")).unwrap());
    let l = real_launch_with(
        &state,
        LaunchMode::Assistant,
        extension(),
        run.port,
        store.clone(),
    )
    .await
    .unwrap();
    let (s, mut rx) = Session::start_launch(l);
    s.send("Suggest the cards.".into()).await.unwrap();
    until_end(&mut rx).await;
    s.end().await;

    let requests = std::fs::read_to_string(run.dir.path().join("provider/full.jsonl")).unwrap();
    let last = requests.lines().last().unwrap();
    let body: serde_json::Value = serde_json::from_str(
        serde_json::from_str::<serde_json::Value>(last).unwrap()["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let answers: Vec<String> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].to_string())
        .collect();
    assert_eq!(answers.len(), 3, "{answers:?}");
    for a in &answers {
        assert!(!a.contains(PLANTED), "{a}");
        assert!(!a.contains("Received arguments"), "{a}");
    }
    assert!(answers[2].contains("record_id"), "{}", answers[2]);
}
