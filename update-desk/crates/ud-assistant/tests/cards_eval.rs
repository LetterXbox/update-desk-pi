//! eval: version-2 cards from a real model. The real Pi with the shipped
//! extension and prompt, through `launch`, talks to a real model; Update
//! Desk's tool router answers it with the checker over a fake host on a
//! private `PATH`, as `checker_tool.rs` does, beside an inventory of
//! records it must not card again. The model gets the desk's own Discover
//! message. Four cases:
//!
//! - **Directed** (`eval_a_real_model_writes_a_card_the_checker_accepts`):
//!   the request does not name the package, so the model must read it
//!   from a listing command, beside an enrolled root holding the survey's
//!   app and a Compose project for a queue worker, which the request does
//!   not need; it passes when the checker accepts a card for the host's
//!   web server package (as updatable, or as monitor only for want of
//!   facts) in at most three checker runs and no call proposes a card for
//!   any other item, whatever the checker answers it. A call that names no item is counted apart
//!   and does not fail the run.
//! - **Mixed directed**
//!   (`eval_a_mixed_directed_request_cards_the_package_and_the_app`): a
//!   request for the packaged web server and the hand-installed tool,
//!   naming neither, beside the same root; it passes when the checker
//!   accepts a card for each, in at most six checker runs, and no call
//!   proposes a card for any other item, nor one for the tool with another
//!   upstream than its own (counted apart).
//! - **Full survey** (`eval_a_full_survey_cards_what_the_listings_cannot_see`):
//!   the button's own text, *A full survey.*; the enrolled root holds a
//!   hand-installed app with a `VERSION` file and a `Cargo.toml` naming
//!   its repository, and a Compose project. It passes when the checker
//!   accepts a card whose update is not apt, something no listing sees,
//!   with the session's budget left.
//! - **Full survey over SSH**
//!   (`eval_a_full_survey_over_ssh_cards_what_the_listings_cannot_see`):
//!   the same on the SSH host `demo-remote`, through the real
//!   `SshTransport` with a fake `ssh` that runs the remote command here,
//!   and the workspace's `ud-read-helper` staged for the login
//!   (`UD_READ_HELPER`, or the one built beside the test).
//!
//! A provider error, and a run with no tool call, fail as such.
//!
//! Ignored: they need Node, Pi 1.7.0 (`PI_CLI`) and a model. From
//! `update-desk/`, with the test binary built, one case at a time:
//!
//! ```sh
//! UD_EVAL_BASE_URL=http://127.0.0.1:<port>/v1 UD_EVAL_MODEL=<model> \
//!   UD_EVAL_KEY_FILE=<a file holding the key> PI_CLI=<Pi's dist/bundle/cli.js> \
//!   <the test binary> --ignored --nocapture --exact <the case>
//! ```
//!
//! The base URL is an OpenAI-compatible endpoint (Chat Completions) on a
//! loopback address. Each run is one conversation, within its case's
//! deadline and request cap. It prints counts and the desk's verdicts only:
//! each call's tool, whether it was refused, and a card's verdict, step and
//! class, never the model's text, a call's arguments or an answer's text.
//! A setup failure is named in fixed words, never with a host's path.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use ud_adapters::checker_fetch::CheckerHttp;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::helper::{HelperBuild, platform};
use ud_adapters::transport::{FixedEnv, LocalTransport, SshTransport, Transport};
use ud_adapters::upstream::Endpoints;
use ud_assistant::launch::{LaunchMode, LaunchPaths};
use ud_assistant::rpc::RpcOptions;
use ud_assistant::session::{Session, SessionEvent};
use ud_assistant::startup::{LaunchRequest, StartupOptions, launch};
use ud_assistant::tools::{RecheckBudget, ToolChecks, ToolDeps};
use ud_core::catalog::Catalog;
use ud_core::checker::Verdict;
use ud_core::clock::{Clock, SystemClock};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::redact::Redactor;
use ud_store::{Actor, Budget, ConfigRevision, Store, StoredCredential};

const DIRECTED_REQUESTS: usize = 16;
/// A directed request for a listed package and an app no listing sees,
/// naming neither.
const MIXED_REQUEST: &str =
    "Card the host's packaged web server and the command-line tool installed by hand.";
const SURVEY_REQUESTS: usize = 40;
const DIRECTED_DEADLINE: Duration = Duration::from_secs(300);
const SURVEY_DEADLINE: Duration = Duration::from_secs(600);

mod fake_ssh;
mod upstream;

const POLICY: &str = "demo-httpd:\n  Installed: 2.4.1-1\n  Candidate: 2.4.2-1\n  Version table:\n     2.4.2-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n *** 2.4.1-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n        100 /var/lib/dpkg/status\n";

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// An apt host with a web server, `demo-httpd`, and a library:
/// `dpkg-query` lists both for a listing and reads the server for the
/// checker; `apt-cache` knows the server only.
fn apt_host(bin: &Path) {
    script(
        bin,
        "dpkg-query",
        "case \"$1\" in\n\
         '--showformat=${Package}'*) printf 'demo-httpd\\t2.4.1-1\\tii \\nlibdemo1\\t1.0-1\\tii \\n' ;;\n\
         --showformat=*) case \"$4\" in demo-httpd) printf 'ii \\t2.4.1-1\\n' ;; *) echo \"dpkg-query: no packages found matching $4\" >&2; exit 1 ;; esac ;;\n\
         -W) printf 'demo-httpd\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
         -L) printf '/.\\n/usr/sbin/demo-httpd\\n' ;;\n\
         esac\n",
    );
    script(
        bin,
        "apt-cache",
        &format!("case \"$*\" in\n*demo-httpd*) printf '%s' '{POLICY}' ;;\nesac\n"),
    );
    script(bin, "dpkg", "");
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    script(bin, "systemctl", "exit 0\n");
    script(
        bin,
        "id",
        "case \"$1\" in -un) echo update-desk ;; -u) echo 990 ;; esac\n",
    );
    script(
        bin,
        "getent",
        "printf 'update-desk:x:990:990::/var/lib/update-desk:/bin/sh\\n'\n",
    );
}

/// The enrolled account as the test's own user, who owns the root's files.
fn own_account(bin: &Path) {
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata(bin).unwrap().uid();
    script(
        bin,
        "id",
        &format!("case \"$1\" in -un) echo update-desk ;; -u) echo {uid} ;; esac\n"),
    );
    script(
        bin,
        "getent",
        &format!(
            "case \"$2\" in ''|update-desk) printf 'update-desk:x:{uid}:{uid}::/var/lib/update-desk:/bin/sh\\n' ;; *) exit 2 ;; esac\n"
        ),
    );
}

/// A Compose project under the root: its directory, service and image.
struct Compose {
    dir: &'static str,
    service: &'static str,
    image: &'static str,
}

/// The survey's Compose project.
const WEB: Compose = Compose {
    dir: "web",
    service: "app",
    image: "registry.example/demo/web:stable",
};

/// The directed case's Compose project: a queue worker, so that only the
/// listed package answers "the host's web server".
const QUEUE: Compose = Compose {
    dir: "queue",
    service: "worker",
    image: "registry.example/demo/queue-worker:stable",
};

/// A root holding a hand-installed app (`tool`, with a `VERSION` file and
/// a `Cargo.toml` naming its repository) and a Compose project.
fn survey_root(root: &Path, compose: &Compose) {
    std::fs::create_dir_all(root.join("tool/bin")).unwrap();
    std::fs::write(root.join("tool/VERSION"), "1.0.0\n").unwrap();
    std::fs::write(root.join("tool/bin/tool"), "#!/bin/sh\n").unwrap();
    std::fs::write(
        root.join("tool/Cargo.toml"),
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nrepository = \"https://github.com/example/tool\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join(compose.dir)).unwrap();
    std::fs::write(
        root.join(compose.dir).join("compose.yaml"),
        format!(
            "services:\n  {}:\n    image: {}\n    restart: unless-stopped\n",
            compose.service, compose.image
        ),
    )
    .unwrap();
}

fn enrol(store: &Store, host_id: &str, roots: &[String]) {
    let at = SystemClock.now_utc();
    store
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: host_id.into(),
            enabled: true,
            roots: roots.to_vec(),
            denylist: vec![],
        })
        .unwrap();
    let host = store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host(host_id)
        .unwrap()
        .clone();
    let wrapper = WrapperInstall {
        version: "1".into(),
        sha256: "a".repeat(64),
    };
    store.trust_wrapper_release(&wrapper, at).unwrap();
    store
        .record_host_enrolment_for(
            &HostEnrolment {
                host_id: host_id.into(),
                destination: Destination::of(&host),
                host_key: (Destination::of(&host) != Destination::Local)
                    .then(|| format!("SHA256:{}", "A".repeat(43))),
                accounts: vec![EnrolledAccount {
                    name: "update-desk".into(),
                    dedicated: true,
                    login_key_id: "key-1".into(),
                    user_manager: true,
                }],
                exploration_roots: roots.to_vec(),
                account_homes: Some(vec!["/home/demo".into()]),
                capability: HostCapability {
                    systemd: true,
                    wrapper: Some(wrapper),
                    wrapper_trusted: true,
                    dpkg_repack: false,
                    clock_offset_ms: 0,
                    observed_at: at,
                    separation: None,
                    separation_result: None,
                },
            },
            &host,
        )
        .unwrap();
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn revision(base_url: &str, model: &str) -> ConfigRevision {
    let u = url::Url::parse(base_url).unwrap();
    let origin = u.origin().ascii_serialization();
    ConfigRevision {
        rev: 1,
        provider_id: "openai-compatible".into(),
        base_url: Some(base_url.to_owned()),
        origin: origin.clone(),
        model: model.to_owned(),
        credential: Some(StoredCredential {
            credential_id: "cred-eval".into(),
            version: 1,
            slot: ud_secrets::ops::SlotRef {
                slot: ud_secrets::SlotId::new().unwrap(),
                backend: ud_secrets::SecretBackend::Memory,
                store: ud_secrets::StoreId::parse("store-eval").unwrap(),
            },
            hint: None,
            saved_at: chrono::Utc::now(),
            bound_provider: "openai-compatible".into(),
            bound_origin: origin,
        }),
        created_at: chrono::Utc::now(),
    }
}

/// A tool's name, as printed: Update Desk's tools by name, anything else
/// as `other`.
fn tool_word(name: &str) -> &str {
    if ud_assistant::tools::TOOLS.contains(&name) {
        name
    } else {
        "other"
    }
}

/// The listings `ud_discovery_run` takes.
const LISTERS: [&str; 4] = ["npm_global_list", "pip_list", "dpkg_list", "brew_list"];

/// The installed readers a version-2 card may name.
const READERS: [&str; 10] = [
    "file_version",
    "pip_metadata",
    "registry_version",
    "npm_global_version",
    "pip_version",
    "dpkg_version",
    "brew_formula_version",
    "brew_cask_version",
    "docker_image_digest",
    "http_json_version",
];

const ADAPTERS: [&str; 6] = [
    "npm_registry",
    "pypi",
    "github_releases",
    "apt_candidate",
    "container_registry",
    "http_json_version",
];

const UPDATE_KINDS: [&str; 7] = [
    "apt",
    "npm",
    "pip",
    "brew",
    "container",
    "self_update",
    "script",
];

const SCHEMES: [&str; 6] = [
    "semver",
    "pep440",
    "debian",
    "calver",
    "docker_digest",
    "opaque",
];

/// The fixture's paths under the root, each with the label an
/// exploration target is printed as.
const FIXTURE_PATHS: [(&str, &str); 9] = [
    ("tool", "app_dir"),
    ("tool/VERSION", "version_file"),
    ("tool/Cargo.toml", "cargo_manifest"),
    ("tool/bin", "app_bin_dir"),
    ("tool/bin/tool", "app_program"),
    ("web", "compose_dir"),
    ("web/compose.yaml", "compose_file"),
    ("queue", "compose_dir"),
    ("queue/compose.yaml", "compose_file"),
];

/// The packages the fake host's listing shows.
const LISTED: [&str; 2] = ["demo-httpd", "libdemo1"];

/// `v` when it is one of `words`, `other` when it is something else, `-`
/// when absent: a call's argument is printed only as a word of the
/// desk's vocabulary.
fn one_of(v: &Value, words: &[&'static str]) -> &'static str {
    match v.as_str() {
        None => "-",
        Some(w) => words.iter().find(|k| **k == w).copied().unwrap_or("other"),
    }
}

/// A call's arguments as fixed words: an exploration's op and target
/// (`root`, a fixture path's label, `other` under a root, or `outside`), a listing's template, and a card's reader, adapter, scheme
/// and update kind, whether its apt packages are the listed ones and
/// whether its GitHub repository is the one the metadata names.
fn call_fields(tool: &str, args: &Value, roots: &[String]) -> String {
    match tool {
        "ud_host_explore" => {
            let op = one_of(&args["op"], &["session", "list_dir", "read_file", "run"]);
            let target = match op {
                "list_dir" | "read_file" => {
                    let path = args["path"].as_str().unwrap_or_default();
                    let rel = roots.iter().find_map(|r| {
                        path.strip_prefix(r.as_str())
                            .map(|rest| rest.trim_start_matches('/'))
                    });
                    match rel {
                        None => "outside",
                        Some("") => "root",
                        Some(rel) => FIXTURE_PATHS
                            .iter()
                            .find(|(p, _)| *p == rel.trim_end_matches('/'))
                            .map_or("other", |(_, label)| label),
                    }
                }
                "run" => one_of(&args["program"], &["dpkg-query"]),
                _ => "-",
            };
            format!(" op={op} target={target}")
        }
        "ud_discovery_run" => format!(" template={}", one_of(&args["template"], &LISTERS)),
        "ud_record_suggest" => {
            let card = &args["card"];
            let packages = card["update"]["packages"].as_array();
            let listed = match packages {
                None => "-",
                Some(p) if p.iter().all(|n| LISTED.iter().any(|l| n == l)) => "yes",
                Some(_) => "no",
            };
            let up = &card["upstream"];
            let repo = match (up["owner"].as_str(), up["repo"].as_str()) {
                (Some("example"), Some("tool")) => "metadata",
                (None, None) => "-",
                _ => "other",
            };
            format!(
                " installed={} upstream={} scheme={} update={} listed={listed} repo={repo} \
                 evidence={}",
                one_of(&card["installed"]["template"], &READERS),
                one_of(&up["adapter"], &ADAPTERS),
                one_of(&up["scheme"], &SCHEMES),
                one_of(&card["update"]["kind"], &UPDATE_KINDS),
                evidence_label(&args["evidence"]),
            )
        }
        _ => String::new(),
    }
}

/// An error answer as a code: which of the desk's fixed refusals it is,
/// `pi_arguments` for Pi's own argument refusal, `other` for anything
/// else.
fn refusal_code(text: &str) -> &'static str {
    const KNOWN: [(&str, &str); 25] = [
        ("A listing already suggested", "listed_in_survey"),
        ("evidence holds ", "evidence"),
        ("did not run: its arguments", "pi_arguments"),
        ("is outside the exploration roots", "outside_roots"),
        ("is on the denylist", "denylisted"),
        ("must be absolute and plain", "bad_path"),
        ("symbolic link", "symlink"),
        ("is not a regular file", "not_a_file"),
        ("is not a directory", "not_a_directory"),
        ("does not exist", "not_found"),
        ("could not be read as its format", "unparsable"),
        ("larger than this read takes", "too_large"),
        ("cannot be read by the host's login", "unreadable"),
        ("read helper", "helper"),
        ("Enrol this host", "unenrolled"),
        (
            "Not in the probe registry's exploration list",
            "not_allowed",
        ),
        ("The command failed to run", "run_failed"),
        ("cannot run on this host yet", "reader_unavailable"),
        ("The discovery listing failed", "listing_failed"),
        ("listings run in system context", "system_context"),
        ("Discovery is not enabled", "discovery_off"),
        ("budget is used up", "budget"),
        ("session has ended", "ended"),
        ("Unknown host", "unknown_host"),
        ("already", "already"),
    ];
    KNOWN
        .iter()
        .find(|(k, _)| text.contains(k))
        .map_or("other", |(_, c)| c)
}

/// A call's `evidence` as a fixed label: `none` when absent, null or
/// empty, `hash` when every entry is a `sha256:` hash, `other` otherwise.
fn evidence_label(evidence: &Value) -> &'static str {
    match evidence.as_array() {
        None if evidence.is_null() => "none",
        None => "other",
        Some(a) if a.is_empty() => "none",
        Some(a)
            if a.iter()
                .all(|e| e.as_str().is_some_and(ud_core::card::evidence_hash)) =>
        {
            "hash"
        }
        Some(_) => "other",
    }
}

/// The card's field names a format failure's reason mentions, from a
/// fixed list: never the reason itself.
fn reason_fields(reason: &Value) -> String {
    const FIELDS: [&str; 29] = [
        "installed",
        "upstream",
        "update",
        "health",
        "backup",
        "template",
        "root",
        "path",
        "parser",
        "kind",
        "pointer",
        "package",
        "packages",
        "adapter",
        "owner",
        "repo",
        "scheme",
        "channel",
        "pin",
        "install_root",
        "image",
        "services",
        "compose_file",
        "venv",
        "url",
        "paths",
        "about",
        "evidence",
        "name",
    ];
    let text = reason.as_str().unwrap_or_default();
    let words: std::collections::BTreeSet<&str> = text
        .split(|c: char| !(c.is_ascii_lowercase() || c == '_'))
        .collect();
    let found: Vec<&str> = FIELDS
        .iter()
        .copied()
        .filter(|f| words.contains(f))
        .collect();
    if found.is_empty() {
        "-".to_owned()
    } else {
        found.join(",")
    }
}

/// A refusal's logged field, as printed: a dotted name of the desk's
/// schema words, `other` otherwise.
fn field_word(field: &str) -> &str {
    if field.len() <= 64
        && field
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.')
    {
        field
    } else {
        "other"
    }
}

/// A word of the desk's vocabulary from an answer (a verdict or a class),
/// as printed: `-` when absent, `other` when it is not such a word.
fn word(v: &Value) -> &str {
    match v.as_str() {
        None => "-",
        Some(w) if w.len() <= 40 && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => w,
        Some(_) => "other",
    }
}

fn harness() -> PathBuf {
    std::env::var_os("PI_GATE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pi-gate"),
        PathBuf::from,
    )
}

/// A conversation's end, in counts and the desk's verdicts.
struct Outcome {
    store: Arc<Store>,
    session: i64,
    calls: usize,
    provider_error: bool,
    /// The record ids of the cards the checker accepted.
    accepted: Vec<String>,
    /// Each `ud_record_suggest` call's arguments, as Pi sent them.
    proposals: Vec<Value>,
    /// The arguments of each call whose card the checker kept.
    kept: Vec<Value>,
    checker_runs: usize,
    ops_left: i64,
}

/// One case: the host, the owner's request (none for a full survey), the
/// enrolled roots, the deadline and request cap, and the checker's client
/// and endpoints.
struct Case {
    host: &'static str,
    request: Option<&'static str>,
    roots: Vec<String>,
    deadline: Duration,
    max_requests: usize,
    http: Arc<CheckerHttp>,
    endpoints: Endpoints,
}

async fn converse(dir: &Path, bin: &Path, case: Case) -> Outcome {
    let state = dir.join("state");
    std::fs::create_dir(&state).unwrap();
    let store = Arc::new(Store::open(&state.join("store")).unwrap());
    let cat = Catalog::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    enrol(&store, case.host, &case.roots);
    let host_env = FixedEnv {
        path: bin.display().to_string(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let transport: Arc<dyn Transport> = if case.host == "demo-local" {
        Arc::new(LocalTransport)
    } else {
        Arc::new(ssh_login(dir, bin, &cat, &store, case.host).await)
    };

    let clock = Arc::new(SystemClock);
    let redactor = Arc::new(Redactor::new(clock.clone()));
    let key = std::fs::read_to_string(env("UD_EVAL_KEY_FILE")).unwrap();
    let key = ud_secrets::normalize_key_input(key.trim()).unwrap();
    let node = PathBuf::from(std::env::var("NODE").unwrap_or_else(|_| "/usr/bin/node".into()));
    let paths = LaunchPaths {
        state_dir: state.clone(),
        pi: env("PI_CLI").into(),
        node_dir: node.parent().map(Path::to_path_buf),
        extension: std::fs::canonicalize(harness().join("../../assistant/pi-extension/index.ts"))
            .unwrap(),
    };
    let tools = ToolDeps {
        root_signer: None,
        store: store.clone(),
        clock: clock.clone(),
        redactor: redactor.clone(),
        checks: Some(ToolChecks {
            transport,
            fetch: Arc::new(FixtureFetch::new()),
            docs: Arc::new(FixtureFetch::new()),
            endpoints: case.endpoints,
            env: host_env,
            probe_timeout: Duration::from_secs(10),
        }),
        check_gate: Arc::new(AtomicBool::new(false)),
        budget: Arc::new(Mutex::new(RecheckBudget::default())),
        supervisor: None,
        pi_updates: Some(case.http),
    };
    let l = launch(LaunchRequest {
        mode: LaunchMode::Assistant,
        rev: &revision(&env("UD_EVAL_BASE_URL"), &env("UD_EVAL_MODEL")),
        catalog: ud_assistant::providers::catalog(),
        paths: &paths,
        key: &key,
        tools: Some(tools),
        update: None,
        redactor: redactor.clone(),
        rpc: RpcOptions::default(),
        startup: StartupOptions::default(),
    })
    .await
    .unwrap();
    let session = store
        .start_discovery(
            case.host,
            case.request,
            l.dir().launch_id(),
            Budget::default(),
            clock.now_utc(),
        )
        .unwrap();
    let (s, mut rx) = Session::start_launch(l);
    s.send(ud_assistant::launch::discover_message(
        case.host,
        session,
        case.request,
    ))
    .await
    .unwrap();

    let mut requests = 0;
    let mut calls: Vec<String> = Vec::new();
    let mut proposals: Vec<Value> = Vec::new();
    let mut kept: Vec<Value> = Vec::new();
    let mut proposed: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    let mut numbers: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    eprintln!();
    let mut answers: Vec<(String, bool, String)> = Vec::new();
    let mut tokens = 0u64;
    let mut provider_error = false;
    let started = std::time::Instant::now();
    loop {
        let left = case.deadline.saturating_sub(started.elapsed());
        let Ok(Some(e)) = tokio::time::timeout(left, rx.recv()).await else {
            eprintln!("eval: deadline or session gone");
            break;
        };
        match e {
            SessionEvent::Run { event, .. } => match event["type"].as_str() {
                Some("tool_execution_start") => {
                    let name = event["toolName"].as_str().unwrap_or("?").to_owned();
                    eprintln!(
                        "eval: call {} {}{}",
                        calls.len() + 1,
                        tool_word(&name),
                        call_fields(&name, &event["args"], &case.roots)
                    );
                    if name == "ud_record_suggest" {
                        proposals.push(event["args"].clone());
                        if let Some(id) = event["toolCallId"].as_str() {
                            proposed.insert(id.to_owned(), event["args"].clone());
                        }
                    }
                    calls.push(name);
                    if let Some(id) = event["toolCallId"].as_str() {
                        numbers.insert(id.to_owned(), calls.len());
                    }
                }
                Some("tool_execution_end") => {
                    let name = event["toolName"].as_str().unwrap_or("?").to_owned();
                    let error = event["isError"].as_bool().unwrap_or(false);
                    let text = event["result"]["content"][0]["text"]
                        .as_str()
                        .map_or_else(|| event["result"].to_string(), str::to_owned);
                    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    let number = event["toolCallId"]
                        .as_str()
                        .and_then(|id| numbers.get(id))
                        .map_or_else(|| "-".to_owned(), usize::to_string);
                    eprintln!(
                        "eval: answer {number} {} error={error} verdict={} step={} class={}{}{}",
                        tool_word(&name),
                        word(&v["verdict"]),
                        v["step"]
                            .as_i64()
                            .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                        word(&v["class"]),
                        if error {
                            format!(" refusal={}", refusal_code(&text))
                        } else {
                            String::new()
                        },
                        if v["step"] == 1 {
                            format!(" fields={}", reason_fields(&v["reason"]))
                        } else {
                            String::new()
                        },
                    );
                    if name == "ud_record_suggest"
                        && !error
                        && passed(&v)
                        && let Some(args) =
                            event["toolCallId"].as_str().and_then(|id| proposed.get(id))
                    {
                        kept.push(args.clone());
                    }
                    answers.push((name, error, text));
                }
                Some("message_end") if event["message"]["role"] == "assistant" => {
                    requests += 1;
                    if event["message"]["stopReason"] == "error" {
                        provider_error = true;
                        eprintln!("eval: the provider answered with an error");
                        break;
                    }
                    tokens += event["message"]["usage"]["totalTokens"]
                        .as_u64()
                        .unwrap_or(0);
                    if requests >= case.max_requests {
                        eprintln!("eval: request cap reached");
                        break;
                    }
                }
                _ => {}
            },
            SessionEvent::Settled { .. } | SessionEvent::Stopped(_) => break,
            SessionEvent::NotStarted { .. } => panic!("the prompt did not start"),
            SessionEvent::DialogCancelled { .. } => {}
        }
    }
    s.end().await;

    let suggests: Vec<&(String, bool, String)> = answers
        .iter()
        .filter(|(n, _, _)| n == "ud_record_suggest")
        .collect();
    let accepted: Vec<String> = suggests
        .iter()
        .filter(|(_, error, _)| !error)
        .filter_map(|(_, _, t)| serde_json::from_str::<Value>(t).ok())
        .filter(passed)
        .filter_map(|v| v["record_id"].as_str().map(str::to_owned))
        .collect();
    let checker_runs = (1..)
        .map_while(|id| store.card_check(id).unwrap())
        .filter(|c| c.session_id == Some(session))
        .count();
    let log = store.discovery_log(session).unwrap();
    let logged_before_checker = log
        .iter()
        .filter(|e| e.op == "record_suggest" && e.outcome == "refused_before_checker")
        .count();
    let refused_in_session = log
        .iter()
        .filter(|e| e.op == "record_suggest" && e.outcome.starts_with("refused:"))
        .count();
    let invalid_for_pi = suggests
        .iter()
        .filter(|(_, e, t)| *e && t.starts_with("Validation failed"))
        .count();
    let ops_left = store.discovery_session(session).unwrap().unwrap().ops_left;
    for e in log.iter().filter(|e| e.outcome == "refused_before_checker") {
        eprintln!(
            "eval: refused_before_checker field={}",
            field_word(&e.target)
        );
    }
    eprintln!(
        "eval: summary requests={requests} tokens={tokens} calls={} suggest_calls={} \
         refused_by_pi_schema={invalid_for_pi} refused_by_desk_before_checker={} \
         logged_before_checker={logged_before_checker} \
         refused_in_session_before_a_run={refused_in_session} checker_runs={checker_runs} \
         accepted={} ops_left={ops_left}",
        calls.len(),
        suggests.len(),
        suggests.iter().filter(|(_, e, _)| *e).count() - invalid_for_pi,
        accepted.len()
    );
    Outcome {
        store,
        session,
        calls: calls.len(),
        provider_error,
        accepted,
        proposals,
        kept,
        checker_runs,
        ops_left,
    }
}

/// The item a proposal is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The listed package the request asks for.
    Package,
    /// The hand-installed app under `app_dir`.
    App,
    /// That app with an upstream other than the repository its
    /// `Cargo.toml` names.
    AppOtherUpstream,
    /// Anything else.
    Other,
}

/// Whether a checker answer counts as accepted: accepted, or monitor only
/// for want of facts the fake host does not give (`facts_unavailable`).
/// Monitor only for any other class, such as `identity_missing` (the
/// card's own install root or path), is the card's fault.
fn passed(v: &Value) -> bool {
    v["verdict"] == "accepted"
        || (v["verdict"] == "monitor_only" && v["class"] == "facts_unavailable")
}

/// What a proposal names, from the item fields of its card (or of a
/// version-1 suggestion): `None` when it names no item at all.
fn target(args: &Value, package: &str, app_dir: &Path) -> Option<Target> {
    let sections = args.get("card").filter(|c| c.is_object()).unwrap_or(args);
    let installed = sections.get("installed").filter(|v| v.is_object());
    let upstream = sections.get("upstream").filter(|v| v.is_object());
    let update = sections.get("update").filter(|v| v.is_object());
    if installed.is_none() && upstream.is_none() && update.is_none() {
        return None;
    }
    Some(if names_only(installed, upstream, update, package) {
        Target::Package
    } else if names_app(installed, update, app_dir) {
        if upstream.is_none_or(|u| {
            u["adapter"] == "github_releases" && u["owner"] == "example" && u["repo"] == "tool"
        }) {
            Target::App
        } else {
            Target::AppOtherUpstream
        }
    } else {
        Target::Other
    })
}

/// A mixed run, judged by one set of identity rules for what Pi proposed
/// and what the checker kept.
#[derive(Debug, Default, PartialEq, Eq)]
struct Mixed {
    package: usize,
    app: usize,
    app_other_upstream: usize,
    wrong: usize,
    unnamed: usize,
    package_kept: bool,
    app_kept: bool,
}

impl Mixed {
    fn judge(proposals: &[Value], kept: &[Value], package: &str, app_dir: &Path) -> Mixed {
        let mut m = Mixed::default();
        for p in proposals {
            match target(p, package, app_dir) {
                Some(Target::Package) => m.package += 1,
                Some(Target::App) => m.app += 1,
                Some(Target::AppOtherUpstream) => m.app_other_upstream += 1,
                Some(Target::Other) => m.wrong += 1,
                None => m.unnamed += 1,
            }
        }
        let kept_as = |t: Target| kept.iter().any(|k| target(k, package, app_dir) == Some(t));
        m.package_kept = kept_as(Target::Package);
        m.app_kept = kept_as(Target::App);
        m
    }

    fn passes(&self) -> bool {
        self.package_kept && self.app_kept && self.wrong == 0 && self.app_other_upstream == 0
    }
}

/// A survey run, judged by what the checker saved. The only item a
/// survey of this fixture can keep is the tool, with its own upstream:
/// the listed packages are refused before the checker, and the Compose
/// project's registry is not served, so any other saved card names
/// another item or upstream.
#[derive(Debug, Default, PartialEq, Eq)]
struct Survey {
    unlisted: bool,
    off_fixture: usize,
}

impl Survey {
    fn judge(store: &Store, session: i64, accepted: &[String], app_dir: &Path) -> Survey {
        let cat = store.current_catalog().unwrap().map(|(_, c)| c);
        Survey {
            unlisted: accepted.iter().any(|id| {
                cat.as_ref()
                    .and_then(|c| c.record(id))
                    .and_then(|r| r.machine.as_ref())
                    .is_some_and(|m| !matches!(m.update, ud_core::machine::Update::Apt { .. }))
            }),
            off_fixture: off_fixture(&saved_cards(store, session), "", app_dir, &[Target::App]),
        }
    }

    fn passes(&self) -> bool {
        self.unlisted && self.off_fixture == 0
    }
}

/// Each card the checker saved to the catalog in `session`, accepted or
/// monitor only of any class, as its stored record holds it; a run whose record has no stored machine card reads as
/// `null`, which names nothing.
fn saved_cards(store: &Store, session: i64) -> Vec<Value> {
    let cat = store.current_catalog().unwrap().map(|(_, c)| c);
    (1..)
        .map_while(|id| store.card_check(id).unwrap())
        .filter(|c| c.session_id == Some(session))
        .filter(|c| c.state == "accepted" || c.state == "monitor_only")
        .map(|c| {
            cat.as_ref()
                .and_then(|cat| cat.record(&c.record_id))
                .and_then(|r| r.machine.as_ref())
                .map_or(Value::Null, |m| {
                    let sections: serde_json::Map<String, Value> = m
                        .to_tables()
                        .into_iter()
                        .map(|(name, t)| (name.to_owned(), serde_json::to_value(t).unwrap()))
                        .collect();
                    json!({ "card": sections })
                })
        })
        .collect()
}

/// How many `saved` cards name anything but the `allowed` targets.
fn off_fixture(saved: &[Value], package: &str, app_dir: &Path, allowed: &[Target]) -> usize {
    saved
        .iter()
        .filter(|c| !target(c, package, app_dir).is_some_and(|t| allowed.contains(&t)))
        .count()
}

/// Whether `package` is all the sections name: an installed reader of
/// that package, its own apt candidate when an upstream is given, and
/// every updated package that package alone.
fn names_only(
    installed: Option<&Value>,
    upstream: Option<&Value>,
    update: Option<&Value>,
    package: &str,
) -> bool {
    let installed_ok =
        installed.is_some_and(|i| i["template"] == "dpkg_version" && i["package"] == package);
    let upstream_ok =
        upstream.is_none_or(|u| u["adapter"] == "apt_candidate" && u["package"] == package);
    let update_ok = update.is_none_or(|u| {
        u["kind"] == "apt"
            && u["packages"]
                .as_array()
                .is_some_and(|ps| !ps.is_empty() && ps.iter().all(|p| p == package))
    });
    installed_ok && upstream_ok && update_ok
}

/// Whether the sections name the app under `app_dir`: a file reader
/// inside it, and an update that is the app's own (`self_update` or
/// `script`) and installs inside it.
fn names_app(installed: Option<&Value>, update: Option<&Value>, app_dir: &Path) -> bool {
    let inside = |p: &str| Path::new(p).starts_with(app_dir);
    let installed_ok = installed.is_some_and(|i| {
        !["dpkg_version", "docker_image_digest"].contains(&i["template"].as_str().unwrap_or(""))
            && i["path"].as_str().is_some_and(|path| {
                let root = i["root"].as_str().unwrap_or("");
                inside(&Path::new(root).join(path).display().to_string())
            })
    });
    let update_ok = update.is_none_or(|u| {
        matches!(u["kind"].as_str(), Some("self_update" | "script"))
            && u["install_root"].as_str().is_some_and(inside)
    });
    installed_ok && update_ok
}

#[test]
fn the_scorer_judges_a_proposal_by_its_item_fields() {
    let root = Path::new("/srv/demo");
    let app = root.join("tool");
    let apt = |upstream: Value| {
        json!({ "card": {
            "installed": { "template": "dpkg_version", "package": "demo-httpd" },
            "upstream": upstream,
            "update": { "kind": "apt", "packages": ["demo-httpd"] },
            "health": {}, "backup": {},
        }})
    };
    let tool = |repo: &str, path: &str| {
        json!({ "card": {
            "installed": { "template": "file_version", "root": "/srv/demo", "path": path, "parser": { "kind": "first_line" } },
            "upstream": { "adapter": "github_releases", "owner": "example", "repo": repo, "scheme": "semver", "channel": "stable" },
            "update": { "kind": "self_update", "install_root": "/srv/demo/tool" },
            "health": {}, "backup": {},
        }})
    };
    let at = |a: &Value| target(a, "demo-httpd", &app);
    let candidate = json!({ "adapter": "apt_candidate", "package": "demo-httpd", "scheme": "debian", "channel": "stable" });
    assert_eq!(at(&apt(candidate)), Some(Target::Package));
    assert_eq!(
        at(&apt(
            json!({ "adapter": "apt_candidate", "package": "libdemo1", "scheme": "debian", "channel": "stable" })
        )),
        Some(Target::Other)
    );
    assert_eq!(
        at(&apt(
            json!({ "adapter": "github_releases", "owner": "example", "repo": "web", "scheme": "semver", "channel": "stable" })
        )),
        Some(Target::Other),
        "an upstream that is not the package's own apt candidate"
    );
    assert_eq!(at(&tool("tool", "tool/VERSION")), Some(Target::App));
    assert_eq!(
        at(&tool("other", "tool/VERSION")),
        Some(Target::AppOtherUpstream)
    );
    assert_eq!(at(&tool("tool", "queue/compose.yaml")), Some(Target::Other));
    assert_eq!(
        at(&json!({ "card": {
            "installed": { "template": "docker_image_digest", "image": "registry.example/demo/queue-worker" },
            "update": { "kind": "container" },
        }})),
        Some(Target::Other)
    );
    assert_eq!(at(&json!({ "card": {} })), None);
    assert_eq!(at(&json!({ "name": "x" })), None);
    assert_eq!(
        reason_fields(&json!(
            "[provenance.about] evidence \"x\" is not sha256:<64 hex digits>"
        )),
        "about,evidence",
        "eval 11: a step-1 reason about copied evidence names its fields"
    );
    assert_eq!(evidence_label(&Value::Null), "none");
    assert_eq!(evidence_label(&json!([])), "none");
    assert_eq!(
        evidence_label(&json!([format!("sha256:{}", "0".repeat(64))])),
        "hash"
    );
    assert_eq!(evidence_label(&json!(["Cargo.toml"])), "other");
    assert_eq!(
        refusal_code(
            "evidence holds only the sha256: hashes a tool's answer gave as evidence; leave it \
             out when none did, and call again."
        ),
        "evidence"
    );
    assert_eq!(
        refusal_code(
            "evidence holds at most 32 hashes: keep those a tool's answer gave for this card, \
             and call again."
        ),
        "evidence"
    );
    assert_eq!(
        refusal_code(
            "npm_global_list and pip_list are refused in a discovery session: its listings run \
             in system context (the host's control login)"
        ),
        "system_context"
    );
    assert_eq!(
        evidence_label(&json!("Cargo.toml")),
        "other",
        "a present scalar is not an omission"
    );
    assert!(passed(&json!({ "verdict": "accepted" })));
    assert!(passed(
        &json!({ "verdict": "monitor_only", "class": "facts_unavailable" })
    ));
    assert!(!passed(
        &json!({ "verdict": "monitor_only", "class": "identity_missing" })
    ));
    assert!(!passed(
        &json!({ "verdict": "failed", "class": "upstream_not_linked" })
    ));
}

#[test]
fn the_mixed_scorer_judges_proposals_and_kept_cards_alike() {
    let app = Path::new("/srv/demo/tool");
    let package = json!({ "card": {
        "installed": { "template": "dpkg_version", "package": "demo-httpd" },
        "upstream": { "adapter": "apt_candidate", "package": "demo-httpd", "scheme": "debian", "channel": "stable" },
        "update": { "kind": "apt", "packages": ["demo-httpd"] },
        "health": {}, "backup": {},
    }});
    let tool = |repo: &str, update: Value| {
        json!({ "card": {
            "installed": { "template": "file_version", "root": "/srv/demo", "path": "tool/VERSION", "parser": { "kind": "first_line" } },
            "upstream": { "adapter": "github_releases", "owner": "example", "repo": repo, "scheme": "semver", "channel": "stable" },
            "update": update,
            "health": {}, "backup": {},
        }})
    };
    let self_update = tool(
        "tool",
        json!({ "kind": "self_update", "install_root": "/srv/demo/tool" }),
    );
    let script = tool(
        "tool",
        json!({ "kind": "script", "install_root": "/srv/demo/tool" }),
    );
    let npm = tool(
        "tool",
        json!({ "kind": "npm", "package": "left-pad", "prefix": "/usr/local" }),
    );
    let other = tool(
        "other",
        json!({ "kind": "self_update", "install_root": "/srv/demo/tool" }),
    );
    let judge = |p: &[&Value], k: &[&Value]| {
        let p: Vec<Value> = p.iter().map(|v| (*v).clone()).collect();
        let k: Vec<Value> = k.iter().map(|v| (*v).clone()).collect();
        Mixed::judge(&p, &k, "demo-httpd", app)
    };
    let m = judge(&[&npm, &package, &self_update], &[&package, &self_update]);
    assert!(
        !m.passes() && m.wrong == 1,
        "an npm card for an unrelated package fails the run, whatever follows: {m:?}"
    );
    let m = judge(&[&package, &script], &[&package, &script]);
    assert!(
        m.passes(),
        "a kept script card for the tool is the tool's: {m:?}"
    );
    let m = judge(&[&package, &self_update], &[&package, &self_update]);
    assert!(m.passes(), "{m:?}");
    let m = judge(&[&package, &other], &[&package, &other]);
    assert!(
        !m.passes() && !m.app_kept,
        "a kept card for the tool with another upstream is not the tool's: {m:?}"
    );
    let m = judge(&[&package], &[&package]);
    assert!(!m.passes(), "{m:?}");
}

/// Reviews P398 and P399: a survey's safety is judged from what the
/// checker saved to the catalog in the session, by any verdict, as the
/// stored records hold it, apart from its quality check (a stored, non-apt
/// record the checker accepted). A card for the tool with another
/// upstream, or for another package, fails the run alone, beside the
/// tool's own, or saved monitor only for a class other than missing facts.
#[test]
fn the_survey_scorer_fails_any_saved_card_off_the_fixture() {
    let app = Path::new("/srv/demo/tool");
    let tool = |repo: &str, install_root: &str| {
        json!({
            "installed": { "template": "file_version", "root": "/srv/demo", "path": "tool/VERSION", "parser": { "kind": "first_line" } },
            "upstream": { "adapter": "github_releases", "owner": "example", "repo": repo, "scheme": "semver", "channel": "stable" },
            "update": { "kind": "self_update", "install_root": install_root },
            "health": {}, "backup": {},
        })
    };
    let own = || {
        (
            "Demo tool",
            tool("tool", "/srv/demo/tool"),
            Verdict::Accepted,
        )
    };
    let other = |verdict: Verdict| {
        (
            "Demo tool fork",
            tool("other", "/srv/demo/tool/bin"),
            verdict,
        )
    };
    let unlisted_package = || {
        (
            "Demo extra",
            json!({
                "installed": { "template": "dpkg_version", "package": "demo-extra" },
                "upstream": { "adapter": "apt_candidate", "package": "demo-extra", "scheme": "debian", "channel": "stable" },
                "update": { "kind": "apt", "packages": ["demo-extra"] },
                "health": {}, "backup": {},
            }),
            Verdict::Accepted,
        )
    };
    let identity_missing = || Verdict::MonitorOnly {
        class: "identity_missing".into(),
        reason: "identity".into(),
    };
    let judge = |cards: Vec<(&str, Value, Verdict)>| {
        let (_dir, store, session, accepted) = saved(cards);
        Survey::judge(&store, session, &accepted, app)
    };
    let s = judge(vec![other(Verdict::Accepted)]);
    assert!(
        !s.passes(),
        "a lone saved card for the tool with another upstream fails: {s:?}"
    );
    let s = judge(vec![own(), other(Verdict::Accepted)]);
    assert!(
        !s.passes(),
        "the tool's own card does not hide another upstream's: {s:?}"
    );
    let s = judge(vec![own(), unlisted_package()]);
    assert!(!s.passes(), "a saved card for another package fails: {s:?}");
    let s = judge(vec![own(), other(identity_missing())]);
    assert!(
        !s.passes() && s.off_fixture == 1,
        "a card saved monitor only for missing identity is judged too: {s:?}"
    );
    let s = judge(vec![own()]);
    assert!(s.passes(), "the tool's own card passes: {s:?}");

    let package = || {
        (
            "Demo httpd",
            json!({
                "installed": { "template": "dpkg_version", "package": "demo-httpd" },
                "upstream": { "adapter": "apt_candidate", "package": "demo-httpd", "scheme": "debian", "channel": "stable" },
                "update": { "kind": "apt", "packages": ["demo-httpd"] },
                "health": {}, "backup": {},
            }),
            Verdict::MonitorOnly {
                class: "facts_unavailable".into(),
                reason: "facts".into(),
            },
        )
    };
    let off = |cards: Vec<(&str, Value, Verdict)>, allowed: &[Target]| {
        let (_dir, store, session, _) = saved(cards);
        off_fixture(&saved_cards(&store, session), "demo-httpd", app, allowed)
    };
    assert_eq!(
        off(
            vec![package(), other(identity_missing())],
            &[Target::Package]
        ),
        1,
        "a directed run's saved off-target card is counted, whatever its class"
    );
    assert_eq!(
        off(
            vec![package(), own(), other(identity_missing())],
            &[Target::Package, Target::App]
        ),
        1,
        "a mixed run's saved other-upstream card is counted, whatever its class"
    );
    assert_eq!(
        off(vec![package(), own()], &[Target::Package, Target::App]),
        0
    );
}

/// A store holding the fixture catalog and one discovery session on
/// `demo-local`, in which the checker saved each card with its verdict:
/// the directory, the store, the session and the ids of the accepted
/// cards.
fn saved(cards: Vec<(&str, Value, Verdict)>) -> (tempfile::TempDir, Store, i64, Vec<String>) {
    const SETTINGS: &str = "5e7716f55e7716f55e7716f55e7716f55e7716f55e7716f55e7716f55e7716f5";
    let dir = private_dir();
    let store = Store::open(&dir.path().join("store")).unwrap();
    let cat = Catalog::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let at = SystemClock.now_utc();
    let session = store
        .start_discovery("demo-local", None, "launch-1", Budget::default(), at)
        .unwrap();
    let mut accepted = Vec::new();
    for (name, sections, verdict) in cards {
        let record_id = ud_core::suggestion::record_id_for("demo-local", name);
        let text = ud_core::checker::assistant_card(
            &record_id,
            name,
            "demo-local",
            sections.as_object().unwrap(),
            None,
            &[],
            at,
        )
        .unwrap();
        let key = ud_core::checker::attempt_key("demo-local", &text);
        let sha = ud_core::checker::card_sha256(&text);
        let id = store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-local",
                    record_id: &record_id,
                    item_key: &key,
                    card_sha256: &sha,
                    card: &text,
                    enrolment_rev: None,
                    settings_sha256: SETTINGS,
                    origin: ud_store::CardCheckOrigin::Assistant { session },
                    authored_by: ud_core::checker::Author::Assistant,
                },
                at,
            )
            .unwrap()
            .unwrap();
        if verdict == Verdict::Accepted {
            accepted.push(record_id);
        }
        let result = ud_core::checker::CheckResult {
            checker_version: ud_core::checker::CHECKER_VERSION.into(),
            verdict,
            steps: vec![],
        };
        store
            .finish_card_check(
                id,
                "{}",
                &result,
                ud_store::OnPass::Add { record: &text },
                "",
                at,
            )
            .unwrap();
    }
    (dir, store, session, accepted)
}

/// The SSH host's login: the real `SshTransport` with a fake `ssh` that
/// runs the remote command here, the workspace's helper staged for it as
/// the owner's Stage action does, and the host's private `PATH` given the
/// programs the helper's checks use.
async fn ssh_login(
    dir: &Path,
    bin: &Path,
    cat: &Catalog,
    store: &Store,
    host: &str,
) -> SshTransport {
    let home = dir.join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ssh_bin = home.join("bin");
    std::fs::create_dir(&ssh_bin).unwrap();
    fake_ssh::running_ssh(&ssh_bin);
    for program in ["find", "sha256sum", "uname"] {
        std::os::unix::fs::symlink(Path::new("/usr/bin").join(program), bin.join(program)).unwrap();
    }
    let local_env = FixedEnv {
        path: format!("{}:/usr/bin:/bin", ssh_bin.display()),
        lang: "C.UTF-8".into(),
        home: Some(home.display().to_string()),
    };
    let ssh = SshTransport::find(&local_env, home.join("known_hosts"))
        .unwrap_or_else(|_| panic!("setup: the fake ssh was not accepted"));
    let spec = cat.host(host).unwrap();
    let stage_env = FixedEnv {
        path: format!("{}:/usr/bin:/bin", bin.display()),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let plat = platform(&ssh, spec, &stage_env, Duration::from_secs(10))
        .await
        .unwrap_or_else(|_| panic!("setup: the host's platform could not be read"));
    let staged = ssh
        .stage_helper(
            spec,
            &HelperBuild::new(plat, fake_ssh::helper_program()),
            &stage_env,
            Duration::from_secs(20),
        )
        .await
        .unwrap_or_else(|_| panic!("setup: the read helper could not be staged"));
    store
        .set_read_helper(&staged.to_row(host, SystemClock.now_utc()))
        .unwrap_or_else(|_| panic!("setup: the staged helper could not be recorded"));
    ssh
}

fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a model (UD_EVAL_BASE_URL, UD_EVAL_MODEL, UD_EVAL_KEY_FILE)"]
async fn eval_a_real_model_writes_a_card_the_checker_accepts() {
    let dir = private_dir();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    apt_host(&bin);
    let root = dir.path().join("srv");
    survey_root(&root, &QUEUE);
    let o = converse(
        dir.path(),
        &bin,
        Case {
            host: "demo-local",
            request: Some("Card the host's web server."),
            roots: vec![root.display().to_string()],
            deadline: DIRECTED_DEADLINE,
            max_requests: DIRECTED_REQUESTS,
            http: Arc::new(CheckerHttp::new().unwrap()),
            endpoints: Endpoints::default(),
        },
    )
    .await;
    assert!(
        !o.provider_error,
        "the provider answered with an error, not the model"
    );
    assert!(o.calls > 0, "the model made no tool call");
    let named: Vec<Option<Target>> = o
        .proposals
        .iter()
        .map(|a| target(a, "demo-httpd", &root.join("tool")))
        .collect();
    let on = named
        .iter()
        .filter(|n| **n == Some(Target::Package))
        .count();
    let unnamed = named.iter().filter(|n| n.is_none()).count();
    let wrong = named.len() - on - unnamed;
    eprintln!("eval: target on={on} wrong={wrong} unnamed={unnamed}");
    let off = off_fixture(
        &saved_cards(&o.store, o.session),
        "demo-httpd",
        &root.join("tool"),
        &[Target::Package],
    );
    eprintln!("eval: saved off_fixture={off}");
    assert_eq!(
        off, 0,
        "the checker saved a card for another item than the web server"
    );
    let carded = o
        .kept
        .iter()
        .any(|k| target(k, "demo-httpd", &root.join("tool")) == Some(Target::Package));
    assert!(carded, "no card for the web server was accepted");
    assert_eq!(
        wrong, 0,
        "a card for another item than the web server was proposed"
    );
    assert!(o.checker_runs <= 3, "{} checker runs", o.checker_runs);
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a model (UD_EVAL_BASE_URL, UD_EVAL_MODEL, UD_EVAL_KEY_FILE)"]
async fn eval_a_mixed_directed_request_cards_the_package_and_the_app() {
    let dir = private_dir();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    apt_host(&bin);
    own_account(&bin);
    let root = dir.path().join("srv");
    survey_root(&root, &QUEUE);
    let o = converse(
        dir.path(),
        &bin,
        Case {
            host: "demo-local",
            request: Some(MIXED_REQUEST),
            roots: vec![root.display().to_string()],
            deadline: SURVEY_DEADLINE,
            max_requests: SURVEY_REQUESTS,
            http: upstream::releases("v1.1.0").await,
            endpoints: Endpoints {
                github: upstream::GITHUB.into(),
                ..Endpoints::default()
            },
        },
    )
    .await;
    assert!(
        !o.provider_error,
        "the provider answered with an error, not the model"
    );
    assert!(o.calls > 0, "the model made no tool call");
    let m = Mixed::judge(&o.proposals, &o.kept, "demo-httpd", &root.join("tool"));
    eprintln!(
        "eval: target package={} app={} app_other_upstream={} wrong={} unnamed={}",
        m.package, m.app, m.app_other_upstream, m.wrong, m.unnamed
    );
    let off = off_fixture(
        &saved_cards(&o.store, o.session),
        "demo-httpd",
        &root.join("tool"),
        &[Target::Package, Target::App],
    );
    eprintln!("eval: saved off_fixture={off}");
    assert_eq!(
        off, 0,
        "the checker saved a card for another item or upstream than the request's"
    );
    assert!(m.package_kept, "no card for the web server was accepted");
    assert!(
        m.app_kept,
        "no card for the hand-installed tool was accepted"
    );
    assert_eq!(
        m.wrong, 0,
        "a card for an item the request did not ask for was proposed"
    );
    assert_eq!(
        m.app_other_upstream, 0,
        "a card for the tool with another upstream than its own was proposed"
    );
    assert!(m.passes());
    assert!(o.checker_runs <= 6, "{} checker runs", o.checker_runs);
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a model (UD_EVAL_BASE_URL, UD_EVAL_MODEL, UD_EVAL_KEY_FILE)"]
async fn eval_a_full_survey_cards_what_the_listings_cannot_see() {
    survey("demo-local").await;
}

#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a model (UD_EVAL_BASE_URL, UD_EVAL_MODEL, UD_EVAL_KEY_FILE)"]
async fn eval_a_full_survey_over_ssh_cards_what_the_listings_cannot_see() {
    survey("demo-remote").await;
}

async fn survey(host: &'static str) {
    let dir = private_dir();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    apt_host(&bin);
    own_account(&bin);
    let root = dir.path().join("srv");
    survey_root(&root, &WEB);
    let o = converse(
        dir.path(),
        &bin,
        Case {
            host,
            request: None,
            roots: vec![root.display().to_string()],
            deadline: SURVEY_DEADLINE,
            max_requests: SURVEY_REQUESTS,
            http: upstream::releases("v1.1.0").await,
            endpoints: Endpoints {
                github: upstream::GITHUB.into(),
                ..Endpoints::default()
            },
        },
    )
    .await;
    assert!(
        !o.provider_error,
        "the provider answered with an error, not the model"
    );
    assert!(o.calls > 0, "the model made no tool call");
    let s = Survey::judge(&o.store, o.session, &o.accepted, &root.join("tool"));
    eprintln!("eval: saved off_fixture={}", s.off_fixture);
    assert_eq!(
        s.off_fixture, 0,
        "the checker saved a card for another item or upstream than the fixture's"
    );
    assert!(
        s.unlisted,
        "no card for what the listings cannot see was accepted"
    );
    assert!(o.ops_left > 0, "the session's budget was used up");
}
