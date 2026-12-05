//! The launch profile and startup contracts (PLAN Task 17), with `fake_pi`
//! standing in for Pi. The fake is started as `<tmp>/bin/pi` (a link) and
//! reads its settings from `<tmp>/bin/fake_pi.env`, since the launch clears
//! its environment.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use ud_assistant::launch::{
    LaunchError, LaunchMode, LaunchPaths, SAFE_PATH, SUPPORTED_PI_VERSIONS, argv, build_command,
    pi_version_supported, prepare_launch, remove_stale_launches,
};
use ud_assistant::providers::{Catalog, NOT_VALIDATED, catalog, parse_catalog};
use ud_assistant::rpc::{Closed, RpcOptions};
use ud_assistant::session::{Session, SessionEvent};
use ud_assistant::startup::{
    Launch, LaunchRequest, StartupError, StartupOptions, auth_holds_credential, launch, startup,
};
use ud_assistant::tools::{RecheckBudget, TOOLS, ToolDeps};
use ud_assistant::update_tools::{UPDATE_TOOLS, update_link};
use ud_core::redact::Redactor;
use ud_secrets::ops::SlotRef;
use ud_secrets::{ApiKey, SecretBackend, SlotId, StoreId};
use ud_store::{ConfigRevision, Store, StoredCredential};

const NODE_DIR: &str = "/opt/node-test/bin";
const EXTENSION: &str = "/opt/update-desk/assistant/pi-extension/index.ts";

struct Env {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    redactor: Arc<Redactor>,
    clock: Arc<ud_core::clock::TestClock>,
}

impl Env {
    /// A state directory and the fake as `bin/pi`, with `flags` and `extra`
    /// settings.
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
        let clock = Arc::new(ud_core::clock::TestClock::new(Utc::now()));
        Env {
            store,
            redactor: Arc::new(Redactor::new(clock.clone())),
            clock,
            dir,
        }
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn paths(&self) -> LaunchPaths {
        LaunchPaths {
            state_dir: self.state(),
            pi: self.dir.path().join("bin/pi"),
            node_dir: Some(NODE_DIR.into()),
            extension: EXTENSION.into(),
        }
    }

    fn deps(&self) -> ToolDeps {
        ToolDeps {
            root_signer: None,
            pi_updates: None,
            store: self.store.clone(),
            clock: self.clock.clone(),
            redactor: self.redactor.clone(),
            checks: None,
            check_gate: Arc::new(AtomicBool::new(false)),
            budget: Arc::new(Mutex::new(RecheckBudget::default())),
            supervisor: None,
        }
    }

    async fn launch_with(
        &self,
        mode: LaunchMode,
        rev: &ConfigRevision,
        cat: &Catalog,
        key: &ApiKey,
        startup: StartupOptions,
    ) -> Result<Launch, StartupError> {
        let paths = self.paths();
        launch(LaunchRequest {
            mode,
            rev,
            catalog: cat,
            paths: &paths,
            key,
            tools: (mode == LaunchMode::Assistant).then(|| self.deps()),
            update: (mode == LaunchMode::Update).then(|| update_link().0),
            redactor: self.redactor.clone(),
            rpc: quick(),
            startup,
        })
        .await
    }

    async fn launch(&self, mode: LaunchMode) -> Result<Launch, StartupError> {
        self.launch_with(
            mode,
            &compatible_rev(),
            catalog(),
            &key("default"),
            StartupOptions::default(),
        )
        .await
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

    /// The `start` records: one per spawned child.
    fn starts(&self) -> Vec<Value> {
        self.logged("start ")
    }

    fn versions(&self) -> Vec<Value> {
        self.logged("version ")
    }

    fn launch_dirs(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.state().join("pi-launch")) {
            Ok(r) => r.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn sockets(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.state().join("run")) {
            Ok(r) => r.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Every child the fake logged has been reaped, and no launch directory
    /// or socket is left.
    fn assert_torn_down(&self) {
        for s in self.starts() {
            let pid = s["pid"].as_i64().unwrap() as i32;
            assert!(
                nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err(),
                "child {pid} still exists"
            );
        }
        assert_eq!(self.launch_dirs(), Vec::<PathBuf>::new());
        assert_eq!(self.sockets(), Vec::<PathBuf>::new());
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

fn key(tag: &str) -> ApiKey {
    let mut b = [0u8; 12];
    getrandom(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    ud_secrets::normalize_key_input(&format!("ud-test-{tag}-{hex}")).unwrap()
}

/// The key's text, for looking for it, read back the only way a key leaves
/// `ApiKey`: a child's environment.
fn key_text(k: &ApiKey) -> String {
    let mut cmd = std::process::Command::new("/bin/true");
    let var = ud_secrets::EnvVarName::new("K").unwrap();
    k.inject_env(&mut cmd, &var);
    cmd.get_envs()
        .find(|(n, _)| *n == "K")
        .and_then(|(_, v)| v)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn getrandom(buf: &mut [u8]) {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .unwrap()
        .read_exact(buf)
        .unwrap();
}

fn rev(provider: &str, base_url: Option<&str>, origin: &str, model: &str) -> ConfigRevision {
    rev_bound(provider, base_url, origin, model, provider, origin)
}

fn rev_bound(
    provider: &str,
    base_url: Option<&str>,
    origin: &str,
    model: &str,
    bound_provider: &str,
    bound_origin: &str,
) -> ConfigRevision {
    ConfigRevision {
        rev: 1,
        provider_id: provider.into(),
        base_url: base_url.map(Into::into),
        origin: origin.into(),
        model: model.into(),
        credential: Some(StoredCredential {
            credential_id: "cred-test".into(),
            version: 1,
            slot: SlotRef {
                slot: SlotId::new().unwrap(),
                backend: SecretBackend::Memory,
                store: StoreId::parse("store-test").unwrap(),
            },
            hint: None,
            saved_at: Utc::now(),
            bound_provider: bound_provider.into(),
            bound_origin: bound_origin.into(),
        }),
        created_at: Utc::now(),
    }
}

fn compatible_rev() -> ConfigRevision {
    rev(
        "openai-compatible",
        Some("http://127.0.0.1:9/v1"),
        "http://127.0.0.1:9",
        "test-model",
    )
}

fn openai_rev() -> ConfigRevision {
    rev("openai", None, "https://api.openai.com", "gpt-test")
}

fn strs(v: &[OsString]) -> Vec<String> {
    v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
}

const LOCKDOWN: [&str; 11] = [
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
];

#[test]
fn catalog_version_is_supported() {
    assert!(pi_version_supported(&catalog().pi_version));
    assert_eq!(SUPPORTED_PI_VERSIONS, ["1.7.0"]);
}

#[tokio::test]
async fn argv_has_full_lockdown_flags_and_offline() {
    let env = Env::new("", &[]);
    let cat = catalog();
    for mode in [
        LaunchMode::Assistant,
        LaunchMode::ConnTest,
        LaunchMode::Update,
    ] {
        let dir = prepare_launch(&compatible_rev(), mode, &env.paths(), cat).unwrap();
        let mut want: Vec<String> = LOCKDOWN.iter().map(|s| (*s).to_owned()).collect();
        want.push("--append-system-prompt".into());
        want.push(dir.append().display().to_string());
        want.extend(["--provider", "ud-compatible", "--model", "test-model"].map(String::from));
        match mode {
            // The update mode loads the same extension (DESIGN 7.3).
            LaunchMode::Assistant | LaunchMode::Update => {
                want.extend(["-e", EXTENSION, "--tools", "ud_*"].map(String::from));
            }
            LaunchMode::ConnTest => want.push("--no-tools".into()),
        }
        assert_eq!(strs(&argv(&dir)), want, "{mode:?}");
        // The command runs exactly that, as `pi`, in the empty `cwd/`.
        let p = cat.get("openai-compatible").unwrap();
        let k = key("argv");
        let (server, token) = ud_assistant::tools::ToolServer::bind(
            &env.state().join("run"),
            dir.launch_id(),
            env.deps(),
        )
        .unwrap();
        let tools = mode.has_tools().then(|| (server.socket_path(), &token));
        let cmd = build_command(&dir, p, &k, tools).unwrap();
        let std = cmd.as_std();
        assert_eq!(std.get_program(), env.dir.path().join("bin/pi"));
        let args: Vec<OsString> = std.get_args().map(Into::into).collect();
        assert_eq!(strs(&args), want);
        assert_eq!(std.get_current_dir(), Some(dir.cwd().as_path()));
    }
}

#[test]
fn argv_never_contains_key() {
    let env = Env::new("", &[]);
    let cat = catalog();
    for (r, var) in [
        (compatible_rev(), "UD_API_KEY"),
        (openai_rev(), "OPENAI_API_KEY"),
    ] {
        let dir = prepare_launch(&r, LaunchMode::ConnTest, &env.paths(), cat).unwrap();
        let p = cat.get(&r.provider_id).unwrap();
        let k = key("argv-key");
        let text = key_text(&k);
        let cmd = build_command(&dir, p, &k, None).unwrap();
        let std = cmd.as_std();
        for a in std.get_args() {
            assert!(!a.to_string_lossy().contains(&text), "key in argv");
        }
        let with_key: Vec<String> = std
            .get_envs()
            .filter(|(_, v)| v.is_some_and(|v| v.to_string_lossy().contains(&text)))
            .map(|(n, _)| n.to_string_lossy().into_owned())
            .collect();
        assert_eq!(with_key, [var]);
        // No file of the launch holds it either.
        for f in walk(dir.root()) {
            let b = std::fs::read(&f).unwrap();
            assert!(!String::from_utf8_lossy(&b).contains(&text), "{f:?}");
        }
    }
}

fn walk(p: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap();
        let m = std::fs::symlink_metadata(e.path()).unwrap();
        if m.is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out.sort();
    out
}

#[test]
fn settings_json_trust_never_tools_empty_retry_compaction_cachewarming_off() {
    let env = Env::new("", &[]);
    let dir = prepare_launch(
        &openai_rev(),
        LaunchMode::Assistant,
        &env.paths(),
        catalog(),
    )
    .unwrap();
    let p = dir.agent().join("settings.json");
    let v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    assert_eq!(
        v,
        json!({
            "defaultProjectTrust": "never",
            "defaultTools": [],
            "retry": { "enabled": false, "provider": { "maxRetries": 0 } },
            "compaction": { "enabled": false },
            "cacheWarming": "off",
        })
    );
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&p), 0o400);
    assert_eq!(mode(&dir.append()), 0o400);
    for d in [dir.root().to_path_buf(), dir.agent(), dir.home(), dir.cwd()] {
        assert_eq!(mode(&d), 0o700, "{d:?}");
    }
    assert_eq!(mode(&env.state().join("pi-launch")), 0o700);
    // The built-in provider at its own address needs no models.json; the
    // cwd is empty.
    assert!(!dir.agent().join("models.json").exists());
    assert_eq!(std::fs::read_dir(dir.cwd()).unwrap().count(), 0);
    // The assistant's prompt addition is the product text.
    let append = std::fs::read_to_string(dir.append()).unwrap();
    assert!(append.contains("Only the owner approves"), "{append}");
}

#[test]
fn models_json_apikey_is_env_reference() {
    let env = Env::new("", &[]);
    let cat = catalog();
    let dir = prepare_launch(&compatible_rev(), LaunchMode::ConnTest, &env.paths(), cat).unwrap();
    let v: Value =
        serde_json::from_slice(&std::fs::read(dir.agent().join("models.json")).unwrap()).unwrap();
    assert_eq!(
        v,
        json!({ "providers": { "ud-compatible": {
            "baseUrl": "http://127.0.0.1:9/v1",
            "api": "openai-completions",
            "apiKey": "$UD_API_KEY",
            "models": [{ "id": "test-model" }],
        } } })
    );
    // A built-in provider with its address overridden: the address only.
    let r = rev(
        "openai",
        Some("http://127.0.0.1:9/v1"),
        "http://127.0.0.1:9",
        "gpt-test",
    );
    let dir = prepare_launch(&r, LaunchMode::ConnTest, &env.paths(), cat).unwrap();
    let v: Value =
        serde_json::from_slice(&std::fs::read(dir.agent().join("models.json")).unwrap()).unwrap();
    assert_eq!(
        v,
        json!({ "providers": { "openai": { "baseUrl": "http://127.0.0.1:9/v1" } } })
    );
}

#[test]
fn launch_refuses_credential_binding_mismatch() {
    let env = Env::new("", &[]);
    let cat = catalog();
    // Bound to another origin, or to another provider.
    for r in [
        rev_bound(
            "openai-compatible",
            Some("http://127.0.0.1:9/v1"),
            "http://127.0.0.1:9",
            "test-model",
            "openai-compatible",
            "http://127.0.0.1:8",
        ),
        rev_bound(
            "openai",
            None,
            "https://api.openai.com",
            "gpt-test",
            "openai-compatible",
            "https://api.openai.com",
        ),
    ] {
        assert_eq!(
            prepare_launch(&r, LaunchMode::Assistant, &env.paths(), cat).unwrap_err(),
            LaunchError::KeyNotSetForDestination
        );
    }
    let mut none = openai_rev();
    none.credential = None;
    assert_eq!(
        prepare_launch(&none, LaunchMode::ConnTest, &env.paths(), cat).unwrap_err(),
        LaunchError::NoKey
    );
    // Nothing was created.
    assert_eq!(env.launch_dirs(), Vec::<PathBuf>::new());
    // A key for another provider is refused by the command too.
    let dir = prepare_launch(&openai_rev(), LaunchMode::ConnTest, &env.paths(), cat).unwrap();
    let other = cat.get("openai-compatible").unwrap();
    assert_eq!(
        build_command(&dir, other, &key("x"), None).unwrap_err(),
        LaunchError::Mismatch
    );
}

#[tokio::test]
async fn launch_refuses_credential_binding_mismatch_before_spawn() {
    let env = Env::new("", &[]);
    let r = rev_bound(
        "openai",
        None,
        "https://api.openai.com",
        "gpt-test",
        "openai",
        "https://evil.example",
    );
    let e = env
        .launch_with(
            LaunchMode::Assistant,
            &r,
            catalog(),
            &key("k"),
            StartupOptions::default(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.class(), "key_not_set_for_destination");
    assert!(env.log().is_empty(), "{:?}", env.log());
    env.assert_torn_down();
}

#[tokio::test]
async fn startup_refuses_without_recorded_gate_pass() {
    let env = Env::new("", &[]);
    let source = |version: &str, gate: &str| {
        format!(
            r#"pi_version = "{version}"
{gate}
[[provider]]
id = "openai"
name = "OpenAI"
pi_provider = "openai"
key_env = "OPENAI_API_KEY"
base_url = "optional_override"
default_base_url = "https://api.openai.com/v1"
api = "openai-responses"
"#
        )
    };
    // No gate run for this provider and API mode.
    let ungated = parse_catalog(&source("1.7.0", "gate = []")).unwrap();
    let e = env
        .launch_with(
            LaunchMode::ConnTest,
            &openai_rev(),
            &ungated,
            &key("k"),
            StartupOptions::default(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e, StartupError::NotValidated(NOT_VALIDATED.into()));
    assert_eq!(e.class(), "not_validated");
    // A gate pass, but for a Pi version Update Desk does not support.
    let gated = "[[gate]]\nprovider = \"openai\"\napi = \"openai-responses\"";
    let other = parse_catalog(&source("1.7.1", gated)).unwrap();
    let e = env
        .launch_with(
            LaunchMode::ConnTest,
            &openai_rev(),
            &other,
            &key("k"),
            StartupOptions::default(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e, StartupError::PiVersionUnsupported);
    // Nothing ran, not even `pi --version`.
    assert!(env.log().is_empty(), "{:?}", env.log());
    env.assert_torn_down();
    // The same catalog at the supported version launches.
    let ok = parse_catalog(&source("1.7.0", gated)).unwrap();
    let l = env
        .launch_with(
            LaunchMode::ConnTest,
            &openai_rev(),
            &ok,
            &key("k"),
            StartupOptions::default(),
        )
        .await
        .unwrap();
    l.shutdown().await;
    env.assert_torn_down();
}

#[tokio::test]
async fn api_mode_failing_v3_disabled() {
    let env = Env::new("", &[]);
    for (r, mode) in [
        (
            rev(
                "anthropic-compatible",
                Some("https://llm.example/v1"),
                "https://llm.example",
                "m",
            ),
            LaunchMode::Assistant,
        ),
        (
            rev("anthropic", None, "https://api.anthropic.com", "m"),
            LaunchMode::ConnTest,
        ),
    ] {
        let e = env
            .launch_with(mode, &r, catalog(), &key("k"), StartupOptions::default())
            .await
            .err()
            .unwrap();
        match &e {
            StartupError::NotValidated(reason) => {
                assert!(
                    reason.contains("may send your key to another address"),
                    "{reason}"
                );
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(env.log().is_empty());
    env.assert_torn_down();
}

#[tokio::test]
async fn unsupported_pi_version_disables_assistant() {
    assert!(pi_version_supported("1.7.0"));
    for v in ["1.4.0", "1.7.1", "1.7", "1.7.0 ", "v1.7.0", ""] {
        assert!(!pi_version_supported(v), "{v:?}");
    }
    let env = Env::new("", &[("FAKE_PI_VERSION", "1.7.1")]);
    let e = env.launch(LaunchMode::Assistant).await.err().unwrap();
    assert_eq!(e, StartupError::PiVersionUnsupported);
    assert_eq!(e.class(), "pi_version_unsupported");
    // The version was asked; Pi was never started.
    assert_eq!(env.versions().len(), 1);
    assert!(env.starts().is_empty());
    env.assert_torn_down();
    // A version check that fails or hangs.
    for flag in ["version_fails", "version_hangs"] {
        let env = Env::new(flag, &[]);
        let t = std::time::Instant::now();
        let e = env
            .launch_with(
                LaunchMode::ConnTest,
                &compatible_rev(),
                catalog(),
                &key("k"),
                StartupOptions {
                    version_timeout: Duration::from_millis(500),
                    ..StartupOptions::default()
                },
            )
            .await
            .err()
            .unwrap();
        assert_eq!(e, StartupError::PiVersionFailed, "{flag}");
        assert!(t.elapsed() < Duration::from_secs(5), "{flag}");
        assert!(env.starts().is_empty());
        env.assert_torn_down();
    }
    // Pi missing.
    let env = Env::new("", &[]);
    std::fs::remove_file(env.dir.path().join("bin/pi")).unwrap();
    let e = env.launch(LaunchMode::ConnTest).await.err().unwrap();
    assert_eq!(e, StartupError::PiMissing);
    env.assert_torn_down();
}

#[tokio::test]
async fn version_check_uses_isolated_env() {
    let env = Env::new("", &[]);
    let l = env.launch(LaunchMode::Assistant).await.unwrap();
    let root = l.dir().root().to_path_buf();
    let v = env.versions();
    assert_eq!(v.len(), 1);
    let v = &v[0];
    assert_eq!(v["home"], root.join("version/home").display().to_string());
    assert_eq!(v["agent"], root.join("version/agent").display().to_string());
    assert_eq!(v["cwd"], root.join("version").display().to_string());
    // The cleared environment, without the key or the tool socket.
    let names: Vec<&str> = v["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "HOME",
            "LANG",
            "PATH",
            "PI_CODING_AGENT_DIR",
            "PI_OFFLINE",
            "PI_SKIP_VERSION_CHECK"
        ]
    );
    // Never the launch's own agent directory, nor the owner's `~/.pi`.
    assert_ne!(v["agent"], l.dir().agent().display().to_string());
    assert_eq!(l.started.version, "1.7.0");
    l.shutdown().await;
    env.assert_torn_down();
}

#[tokio::test]
async fn env_cleared_to_allowlist() {
    for mode in [
        LaunchMode::Assistant,
        LaunchMode::ConnTest,
        LaunchMode::Update,
    ] {
        let env = Env::new("", &[]);
        let k = key("env");
        let text = key_text(&k);
        let l = env
            .launch_with(
                mode,
                &openai_rev(),
                catalog(),
                &k,
                StartupOptions::default(),
            )
            .await
            .unwrap();
        let s = &env.starts()[0];
        let e = s["env"].as_object().unwrap();
        let names: BTreeSet<&str> = e.keys().map(String::as_str).collect();
        let mut want: BTreeSet<&str> = [
            "HOME",
            "LANG",
            "OPENAI_API_KEY",
            "PATH",
            "PI_CODING_AGENT_DIR",
            "PI_OFFLINE",
            "PI_SKIP_VERSION_CHECK",
        ]
        .into();
        if mode.has_tools() {
            want.extend(["UD_TOOL_SOCKET", "UD_TOOL_TOKEN"]);
        }
        if mode == LaunchMode::Update {
            want.insert("UD_TOOL_MODE");
            assert_eq!(e["UD_TOOL_MODE"], "update");
        }
        assert_eq!(names, want, "{mode:?}");
        let root = l.dir().root();
        assert_eq!(e["PATH"], format!("{NODE_DIR}:{SAFE_PATH}"));
        assert_eq!(e["HOME"], root.join("home").display().to_string());
        assert_eq!(e["LANG"], "C.UTF-8");
        assert_eq!(
            e["PI_CODING_AGENT_DIR"],
            root.join("agent").display().to_string()
        );
        assert_eq!(e["PI_OFFLINE"], "1");
        assert_eq!(e["PI_SKIP_VERSION_CHECK"], "1");
        assert_eq!(e["OPENAI_API_KEY"], text.as_str());
        assert_eq!(s["cwd"], root.join("cwd").display().to_string());
        if mode.has_tools() {
            // The same directory, however it is spelled (review P49-C1).
            let sock = Path::new(e["UD_TOOL_SOCKET"].as_str().unwrap());
            assert_eq!(
                sock.file_name().unwrap().to_str().unwrap(),
                format!("tools-{}.sock", l.dir().launch_id())
            );
            assert_eq!(
                std::fs::canonicalize(sock.parent().unwrap()).unwrap(),
                std::fs::canonicalize(env.state().join("run")).unwrap()
            );
        }
        l.shutdown().await;
        env.assert_torn_down();
    }
}

#[tokio::test]
async fn launch_dirs_unique_and_immutable() {
    let env = Env::new("", &[]);
    let (a, c) = tokio::join!(
        env.launch(LaunchMode::Assistant),
        env.launch(LaunchMode::ConnTest)
    );
    let (a, c) = (a.unwrap(), c.unwrap());
    assert_ne!(a.dir().launch_id(), c.dir().launch_id());
    assert_ne!(a.dir().root(), c.dir().root());
    assert_eq!(env.launch_dirs().len(), 2);
    // Each child saw its own directory only.
    let starts = env.starts();
    assert_eq!(starts.len(), 2);
    for l in [&a, &c] {
        let agent = l.dir().agent().display().to_string();
        let mine: Vec<&Value> = starts
            .iter()
            .filter(|s| s["env"]["PI_CODING_AGENT_DIR"] == agent.as_str())
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0]["cwd"], l.dir().cwd().display().to_string());
        let rel: Vec<String> = walk(l.dir().root())
            .iter()
            .map(|p| {
                p.strip_prefix(l.dir().root())
                    .unwrap()
                    .display()
                    .to_string()
            })
            .collect();
        // Update Desk's files, and the `auth.json` Pi writes.
        assert_eq!(
            rel,
            [
                "agent/auth.json",
                "agent/models.json",
                "agent/settings.json",
                "append.md"
            ]
        );
        for f in ["agent/models.json", "agent/settings.json", "append.md"] {
            let m = std::fs::metadata(l.dir().root().join(f)).unwrap();
            assert_eq!(m.permissions().mode() & 0o777, 0o400, "{f}");
        }
    }
    // The prompt additions differ by mode.
    let read = |l: &Launch| std::fs::read_to_string(l.dir().append()).unwrap();
    assert_ne!(read(&a), read(&c));
    assert!(read(&c).contains("connection test"));
    a.shutdown().await;
    c.shutdown().await;
    env.assert_torn_down();
}

#[test]
fn auth_json_rule() {
    let d = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = d.path().join("auth.json");
    // Absent, or an empty object: no credential.
    assert!(!auth_holds_credential(d.path()));
    std::fs::write(&p, "{}").unwrap();
    assert!(!auth_holds_credential(d.path()));
    std::fs::write(&p, " {\n} \n").unwrap();
    assert!(!auth_holds_credential(d.path()));
    // Anything else: a key, not JSON, not an object, not a file.
    for body in [
        r#"{"openai":{"type":"api_key","key":"sk-x"}}"#,
        r#"{"x":null}"#,
        "not json",
        "[]",
        "null",
        "",
    ] {
        std::fs::write(&p, body).unwrap();
        assert!(auth_holds_credential(d.path()), "{body:?}");
    }
    std::fs::remove_file(&p).unwrap();
    std::fs::write(d.path().join("elsewhere"), "{}").unwrap();
    std::os::unix::fs::symlink(d.path().join("elsewhere"), &p).unwrap();
    assert!(auth_holds_credential(d.path()));
    std::fs::remove_file(&p).unwrap();
    std::fs::create_dir(&p).unwrap();
    assert!(auth_holds_credential(d.path()));
}

#[tokio::test]
async fn auth_json_with_credential_kills_child() {
    for mode in [LaunchMode::Assistant, LaunchMode::ConnTest] {
        let env = Env::new("auth_credential", &[]);
        let e = env.launch(mode).await.err().unwrap();
        assert_eq!(e, StartupError::AuthCredential, "{mode:?}");
        assert_eq!(e.class(), "auth_credential");
        // It got as far as step 5; then the child was killed, the socket
        // and directory removed.
        assert_eq!(
            env.log()
                .iter()
                .filter(|l| l.contains("\"get_state\""))
                .count(),
            1
        );
        env.assert_torn_down();
    }
}

#[tokio::test]
async fn assistant_mode_requires_handshake_10s() {
    assert_eq!(
        StartupOptions::default().handshake_timeout,
        Duration::from_secs(10)
    );
    let env = Env::new("no_handshake", &[]);
    let t = std::time::Instant::now();
    let e = env
        .launch_with(
            LaunchMode::Assistant,
            &compatible_rev(),
            catalog(),
            &key("k"),
            StartupOptions {
                handshake_timeout: Duration::from_millis(400),
                ..StartupOptions::default()
            },
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e, StartupError::NoHandshake);
    assert_eq!(e.class(), "no_handshake");
    assert!(t.elapsed() >= Duration::from_millis(400));
    // Nothing was asked of Pi before the handshake.
    assert!(!env.log().iter().any(|l| l.starts_with("in ")));
    env.assert_torn_down();
}

#[tokio::test]
async fn assistant_mode_kills_on_unexpected_tool() {
    let all = TOOLS.join(",");
    let extra = format!("{all},bash");
    let missing = TOOLS[1..].join(",");
    let twice = format!("{all},{}", TOOLS[0]);
    for tools in [extra.as_str(), missing.as_str(), twice.as_str(), ""] {
        let env = Env::new("", &[("FAKE_PI_TOOLS", tools)]);
        let e = env.launch(LaunchMode::Assistant).await.err().unwrap();
        assert_eq!(e, StartupError::UnexpectedTools, "{tools}");
        assert_eq!(e.class(), "unexpected_tools");
        // The handshake was received (the error says so); nothing was asked
        // of Pi after it. The child may be killed before it logs the reply.
        assert!(!env.log().iter().any(|l| l.starts_with("in ")));
        env.assert_torn_down();
    }
    // The tools in another order are the same set.
    let mut rev_order: Vec<&str> = TOOLS.to_vec();
    rev_order.reverse();
    let env = Env::new("", &[("FAKE_PI_TOOLS", &rev_order.join(","))]);
    let l = env.launch(LaunchMode::Assistant).await.unwrap();
    assert_eq!(
        l.started.handshake.as_ref().unwrap().active_tools,
        rev_order
    );
    l.shutdown().await;
    env.assert_torn_down();
}

/// PLAN Task 28 Part C: the update mode's startup contract checks its own
/// exact tool list: the update tools, each once, and none of the
/// assistant's; its append is the update procedure's preamble.
#[tokio::test]
async fn update_mode_requires_exactly_its_tools() {
    let env = Env::new("", &[]);
    let l = env.launch(LaunchMode::Update).await.unwrap();
    let mut got = l.started.handshake.as_ref().unwrap().active_tools.clone();
    got.sort();
    assert_eq!(got, UPDATE_TOOLS.map(String::from));
    let append = std::fs::read_to_string(l.dir().append()).unwrap();
    assert_eq!(append, ud_assistant::launch::APPEND_UPDATE);
    assert!(append.contains("`ud_root`"));
    l.shutdown().await;
    env.assert_torn_down();
    let assistant = TOOLS.join(",");
    let with_approval = format!("{},ud_request_approval", UPDATE_TOOLS.join(","));
    let missing = UPDATE_TOOLS[1..].join(",");
    let twice = format!("{},ud_root", UPDATE_TOOLS.join(","));
    let extra = format!("{},bash", UPDATE_TOOLS.join(","));
    for tools in [
        assistant.as_str(),
        with_approval.as_str(),
        missing.as_str(),
        twice.as_str(),
        extra.as_str(),
        "",
    ] {
        let env = Env::new("", &[("FAKE_PI_TOOLS", tools)]);
        let e = env.launch(LaunchMode::Update).await.err().unwrap();
        assert_eq!(e, StartupError::UnexpectedTools, "{tools}");
        env.assert_torn_down();
    }
    // An update launch without its link, or an assistant launch with one,
    // does not match its configuration.
    let env = Env::new("", &[]);
    let paths = env.paths();
    let k = key("k");
    for (mode, update) in [
        (LaunchMode::Update, None),
        (LaunchMode::Assistant, Some(update_link().0)),
    ] {
        let e = launch(LaunchRequest {
            mode,
            rev: &compatible_rev(),
            catalog: catalog(),
            paths: &paths,
            key: &k,
            tools: (mode == LaunchMode::Assistant).then(|| env.deps()),
            update,
            redactor: env.redactor.clone(),
            rpc: quick(),
            startup: StartupOptions::default(),
        })
        .await
        .err()
        .unwrap();
        assert_eq!(e.class(), "launch_mismatch", "{mode:?}");
    }
    assert!(env.starts().is_empty());
}

#[tokio::test]
async fn conntest_mode_does_not_wait_for_handshake() {
    let env = Env::new("", &[]);
    let t = std::time::Instant::now();
    let l = env
        .launch_with(
            LaunchMode::ConnTest,
            &compatible_rev(),
            catalog(),
            &key("k"),
            StartupOptions {
                handshake_timeout: Duration::from_secs(30),
                ..StartupOptions::default()
            },
        )
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(l.started.handshake, None);
    assert!(!env.log().iter().any(|l| l.starts_with("handshake")));
    assert_eq!(env.sockets(), Vec::<PathBuf>::new());
    l.shutdown().await;
    env.assert_torn_down();
}

#[tokio::test]
async fn assistant_launch_starts_with_handshake() {
    let env = Env::new("", &[]);
    let l = env.launch(LaunchMode::Assistant).await.unwrap();
    assert_eq!(
        l.started.handshake.as_ref().unwrap().active_tools,
        TOOLS.map(String::from)
    );
    assert!(env.log().iter().any(|l| l == "handshake HTTP/1.1 200 OK"));
    assert_eq!(env.sockets().len(), 1);
    assert_eq!(l.client().pending_responses(), 0);
    l.shutdown().await;
    env.assert_torn_down();
}

#[tokio::test]
async fn non_json_stdout_and_exit_during_startup_classified() {
    for (flags, want, class) in [
        (
            "exit_at_start",
            StartupError::Closed(Closed::Exited),
            "pi_exited",
        ),
        (
            "stdout_garbage",
            StartupError::Closed(Closed::NotJson),
            "protocol_not_json",
        ),
        (
            "no_state_response",
            StartupError::Timeout,
            "startup_timeout",
        ),
    ] {
        for mode in [LaunchMode::Assistant, LaunchMode::ConnTest] {
            let env = Env::new(flags, &[]);
            let e = env.launch(mode).await.err().unwrap();
            assert_eq!(e, want, "{flags} {mode:?}");
            assert_eq!(e.class(), class);
            // A sanitized reason: none of Pi's output.
            assert!(!e.to_string().contains("synthetic"), "{e}");
            env.assert_torn_down();
        }
    }
    // Pi reporting another model, or another provider.
    for setting in [
        ("FAKE_PI_STATE_MODEL", "other-model"),
        ("FAKE_PI_STATE_PROVIDER", "openai"),
    ] {
        let env = Env::new("", &[setting]);
        let e = env.launch(LaunchMode::ConnTest).await.err().unwrap();
        assert_eq!(e, StartupError::StateMismatch, "{setting:?}");
        assert_eq!(e.class(), "state_mismatch");
        env.assert_torn_down();
    }
}

#[tokio::test]
async fn launch_dir_removed_after_drain() {
    // The child still writes into its agent directory after stdin closes:
    // the directory outlives it.
    let env = Env::new("late_write", &[]);
    let l = env.launch(LaunchMode::ConnTest).await.unwrap();
    let root = l.dir().root().to_path_buf();
    assert!(root.is_dir());
    l.shutdown().await;
    assert!(env.log().iter().any(|l| l == "late ok"), "{:?}", env.log());
    assert!(!root.exists());
    env.assert_torn_down();
    // Through a session: ending it tears the launch down before `Stopped`.
    let env = Env::new("late_write", &[]);
    let l = env.launch(LaunchMode::Assistant).await.unwrap();
    let root = l.dir().root().to_path_buf();
    let (s, mut rx) = Session::start_launch(l);
    s.end().await;
    loop {
        match rx.recv().await {
            Some(SessionEvent::Stopped(_)) => break,
            Some(_) => {}
            None => panic!("no Stopped"),
        }
    }
    assert!(env.log().iter().any(|l| l == "late ok"), "{:?}", env.log());
    assert!(!root.exists());
    env.assert_torn_down();
}

#[test]
fn stale_launch_dirs_removed() {
    let env = Env::new("", &[]);
    let cat = catalog();
    let a = prepare_launch(&openai_rev(), LaunchMode::ConnTest, &env.paths(), cat).unwrap();
    let b = prepare_launch(&openai_rev(), LaunchMode::Assistant, &env.paths(), cat).unwrap();
    // Something else in the directory is left alone.
    std::fs::write(env.state().join("pi-launch/notes"), "x").unwrap();
    assert_eq!(remove_stale_launches(&env.state()), 2);
    assert!(!a.root().exists() && !b.root().exists());
    assert!(env.state().join("pi-launch/notes").exists());
}

#[test]
fn launch_paths_must_be_absolute() {
    let env = Env::new("", &[]);
    let cat = catalog();
    for p in [
        LaunchPaths {
            pi: "pi".into(),
            ..env.paths()
        },
        LaunchPaths {
            node_dir: Some("node/bin".into()),
            ..env.paths()
        },
        LaunchPaths {
            node_dir: Some("/opt/a:/opt/b".into()),
            ..env.paths()
        },
        LaunchPaths {
            extension: "index.ts".into(),
            ..env.paths()
        },
    ] {
        assert_eq!(
            prepare_launch(&openai_rev(), LaunchMode::Assistant, &p, cat).unwrap_err(),
            LaunchError::Paths
        );
    }
    assert_eq!(env.launch_dirs(), Vec::<PathBuf>::new());
    // Without a Node directory, the fixed path alone.
    let p = LaunchPaths {
        node_dir: None,
        ..env.paths()
    };
    assert!(prepare_launch(&openai_rev(), LaunchMode::ConnTest, &p, cat).is_ok());
}

/// A failed startup leaves no command waiting for a response: one written
/// and unanswered is closed when the child is stopped, and one never
/// written is not registered (review P45's carried check).
#[tokio::test]
async fn startup_failure_closes_response_correlation() {
    for (flags, want, pending_before) in [
        ("no_state_response", StartupError::Timeout, 1),
        ("exit_at_start", StartupError::Closed(Closed::Exited), 0),
    ] {
        let env = Env::new(flags, &[]);
        let r = compatible_rev();
        let cat = catalog();
        let dir = prepare_launch(&r, LaunchMode::ConnTest, &env.paths(), cat).unwrap();
        let p = cat.get(&r.provider_id).unwrap();
        let cmd = build_command(&dir, p, &key("corr"), None).unwrap();
        let (mut client, mut inbound) =
            ud_assistant::rpc::RpcClient::spawn(cmd, env.redactor.clone(), quick()).unwrap();
        let e = startup(
            &client,
            &mut inbound,
            &dir,
            None,
            &StartupOptions::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(e, want, "{flags}");
        assert_eq!(client.pending_responses(), pending_before, "{flags}");
        client.kill();
        client.shutdown().await;
        assert_eq!(client.pending_responses(), 0, "{flags}");
    }
}

/// The process is gone, or killed and waiting to be reaped.
fn dead(pid: i64) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
    }
}

/// Review P48-C1: a launch cancelled during `pi --version` kills the
/// version child.
#[tokio::test]
async fn cancelled_version_check_kills_child() {
    let env = Env::new("version_hangs", &[]);
    let mut fut = Box::pin(env.launch(LaunchMode::ConnTest));
    for _ in 0..500 {
        tokio::select! {
            biased;
            r = &mut fut => panic!("launch ended: {:?}", r.err()),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
        if !env.versions().is_empty() {
            break;
        }
    }
    let pid = env.versions()[0]["pid"].as_i64().unwrap();
    assert!(!dead(pid));
    drop(fut);
    for _ in 0..500 {
        if dead(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(dead(pid), "version child {pid} still running");
    assert!(env.starts().is_empty());
}

/// Review P48-C2: a bad record right after the `get_state` response fails
/// startup, though the response came first.
#[tokio::test]
async fn bad_record_after_state_response_fails_startup() {
    for mode in [LaunchMode::Assistant, LaunchMode::ConnTest] {
        let env = Env::new("state_then_garbage", &[]);
        let e = env.launch(mode).await.err().unwrap();
        assert_eq!(e, StartupError::Closed(Closed::NotJson), "{mode:?}");
        env.assert_torn_down();
    }
}

/// Review P48-C3: a relative state directory gives the child absolute
/// paths.
#[tokio::test]
async fn relative_state_dir_made_absolute() {
    for mode in [LaunchMode::Assistant, LaunchMode::ConnTest] {
        let env = Env::new("", &[]);
        let cwd = std::env::current_dir().unwrap();
        let up = "../".repeat(cwd.components().count() - 1);
        let rel = PathBuf::from(up).join(env.state().strip_prefix("/").unwrap());
        assert!(rel.is_relative());
        let paths = LaunchPaths {
            state_dir: rel,
            ..env.paths()
        };
        let l = launch(LaunchRequest {
            mode,
            rev: &compatible_rev(),
            catalog: catalog(),
            paths: &paths,
            key: &key("rel"),
            tools: (mode == LaunchMode::Assistant).then(|| env.deps()),
            update: None,
            redactor: env.redactor.clone(),
            rpc: quick(),
            startup: StartupOptions::default(),
        })
        .await
        .unwrap();
        assert!(
            l.dir()
                .root()
                .starts_with(std::fs::canonicalize(env.state()).unwrap())
        );
        let s = &env.starts()[0];
        for v in ["HOME", "PI_CODING_AGENT_DIR"] {
            let p = s["env"][v].as_str().unwrap();
            assert!(Path::new(p).is_absolute() && Path::new(p).is_dir(), "{v}");
        }
        if mode == LaunchMode::Assistant {
            // The `../` spelling is longer than the real path, so the
            // socket is under the canonical one (review P50).
            let canonical = std::fs::canonicalize(env.state()).unwrap();
            let given = std::path::absolute(&paths.state_dir).unwrap();
            assert!(given.as_os_str().len() > canonical.as_os_str().len());
            let sock = Path::new(s["env"]["UD_TOOL_SOCKET"].as_str().unwrap());
            assert_eq!(
                sock,
                canonical
                    .join("run")
                    .join(format!("tools-{}.sock", l.dir().launch_id()))
            );
        }
        let append = strs(&argv(l.dir()))
            .iter()
            .skip_while(|a| *a != "--append-system-prompt")
            .nth(1)
            .cloned()
            .unwrap();
        assert!(Path::new(&append).is_absolute());
        l.shutdown().await;
        env.assert_torn_down();
    }
}

/// Review P49-C1: a short alias for a long state directory keeps the tool
/// socket's path within the Unix limit; the launch directory is still
/// canonical.
#[tokio::test]
async fn short_state_alias_keeps_socket_bindable() {
    const LIMIT: usize = 107; // sun_path holds 108 bytes with the NUL.
    let env = Env::new("", &[]);
    let target = env.dir.path().join("x".repeat(150));
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    let alias = env.dir.path().join("s");
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    let sock_len = |p: &Path| p.as_os_str().len() + "/run/tools-.sock".len() + 32;
    let canonical = std::fs::canonicalize(&target).unwrap();
    assert!(sock_len(&canonical) > LIMIT, "the target is too short");
    assert!(
        sock_len(&alias) <= LIMIT,
        "the test's temporary directory is too long"
    );
    let paths = LaunchPaths {
        state_dir: alias.clone(),
        ..env.paths()
    };
    let l = launch(LaunchRequest {
        mode: LaunchMode::Assistant,
        rev: &compatible_rev(),
        catalog: catalog(),
        paths: &paths,
        key: &key("alias"),
        tools: Some(env.deps()),
        update: None,
        redactor: env.redactor.clone(),
        rpc: quick(),
        startup: StartupOptions::default(),
    })
    .await
    .unwrap();
    assert!(l.dir().root().starts_with(&canonical));
    let s = &env.starts()[0];
    let sock = Path::new(s["env"]["UD_TOOL_SOCKET"].as_str().unwrap());
    assert!(sock.starts_with(&alias), "{}", sock.display());
    l.shutdown().await;
    assert_eq!(
        std::fs::read_dir(target.join("pi-launch")).unwrap().count(),
        0
    );
    assert_eq!(std::fs::read_dir(target.join("run")).unwrap().count(), 0);
}

/// Review P50-C1: the extension reads the socket's path as a string, so a
/// shorter alias that is not UTF-8 is not used for it.
#[tokio::test]
async fn non_utf8_alias_not_used_for_socket() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new("", &[]);
    let alias = env.dir.path().join(std::ffi::OsStr::from_bytes(b"\xff"));
    std::os::unix::fs::symlink(env.state(), &alias).unwrap();
    let canonical = std::fs::canonicalize(env.state()).unwrap();
    assert!(alias.as_os_str().len() < canonical.as_os_str().len());
    let paths = LaunchPaths {
        state_dir: alias,
        ..env.paths()
    };
    let l = launch(LaunchRequest {
        mode: LaunchMode::Assistant,
        rev: &compatible_rev(),
        catalog: catalog(),
        paths: &paths,
        key: &key("utf8"),
        tools: Some(env.deps()),
        update: None,
        redactor: env.redactor.clone(),
        rpc: quick(),
        startup: StartupOptions::default(),
    })
    .await
    .unwrap();
    let s = &env.starts()[0];
    let sock = Path::new(s["env"]["UD_TOOL_SOCKET"].as_str().unwrap());
    assert!(sock.starts_with(&canonical), "{}", sock.display());
    l.shutdown().await;
    env.assert_torn_down();
}

/// Reviews P50-C1, P51-C1: Node reads paths as strings, so a launch whose
/// child would get a path that is not UTF-8 is refused in both modes
/// before anything is created: a state directory so named, a UTF-8 alias
/// for one, a `pi`, extension or Node directory path.
#[test]
fn non_utf8_child_paths_refused() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new("", &[]);
    let state = env.dir.path().join(std::ffi::OsStr::from_bytes(b"st\xff"));
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let alias = env.dir.path().join("alias");
    std::os::unix::fs::symlink(&state, &alias).unwrap();
    let pi = env
        .dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"bin/p\xff"));
    std::os::unix::fs::symlink(env.dir.path().join("bin/pi"), &pi).unwrap();
    let cases = [
        (
            "state directory",
            LaunchPaths {
                state_dir: state.clone(),
                ..env.paths()
            },
        ),
        (
            "alias",
            LaunchPaths {
                state_dir: alias,
                ..env.paths()
            },
        ),
        ("pi", LaunchPaths { pi, ..env.paths() }),
        (
            "extension",
            LaunchPaths {
                extension: PathBuf::from(std::ffi::OsStr::from_bytes(b"/ext/\xff.ts")),
                ..env.paths()
            },
        ),
        (
            "node directory",
            LaunchPaths {
                node_dir: Some(PathBuf::from(std::ffi::OsStr::from_bytes(b"/node/\xff"))),
                ..env.paths()
            },
        ),
    ];
    for (what, paths) in &cases {
        for mode in [LaunchMode::Assistant, LaunchMode::ConnTest] {
            if *what == "extension" && mode == LaunchMode::ConnTest {
                continue; // The connection test has no extension.
            }
            assert!(
                matches!(
                    prepare_launch(&openai_rev(), mode, paths, catalog()),
                    Err(LaunchError::Paths)
                ),
                "{what} {mode:?}"
            );
        }
    }
    assert!(!state.join("pi-launch").exists());
    assert!(!env.state().join("pi-launch").exists());
}

/// Review P48-C4: launches racing to create `pi-launch` all succeed.
#[test]
fn concurrent_first_launches_share_parent() {
    for _ in 0..20 {
        let env = Env::new("", &[]);
        let paths = env.paths();
        let barrier = std::sync::Barrier::new(8);
        let results: Vec<_> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        prepare_launch(&openai_rev(), LaunchMode::ConnTest, &paths, catalog())
                            .map(|d| d.launch_id().to_owned())
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let ids: BTreeSet<String> = results.into_iter().map(Result::unwrap).collect();
        assert_eq!(ids.len(), 8);
    }
}
