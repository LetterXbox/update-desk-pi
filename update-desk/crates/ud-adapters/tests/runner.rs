//! sqlite + fake transport + fixture fetch.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::runner::{CheckContext, run_check, run_started_check};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_adapters::upstream::Endpoints;
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::clock::{Clock, TestClock};
use ud_core::evidence::{Axis, CheckOrigin, ObsState};
use ud_core::templates::{ProbeRegistry, Template};
use ud_store::{Actor, CheckScope, Store};

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-22T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn shipped_examples() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"))
        .unwrap()
}

/// The shipped examples with each program reader replaced by `dpkg_version`
/// of the record's own id, a reader the runner may send through the host's
/// login (DESIGN 15.3's reader boundary).
fn examples() -> Catalog {
    let cat = shipped_examples();
    let mut src = cat.to_sources();
    src.records = cat
        .records()
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if r.installed.as_ref().is_some_and(Template::runs_program) {
                r.installed = Some(Template::DpkgVersion {
                    package: r.id.clone(),
                });
                if let Some(u) = r
                    .upstream
                    .as_mut()
                    .filter(|u| u.scheme != ud_core::version::Scheme::Debian)
                {
                    u.installed_part = Some(ud_core::catalog::InstalledPart::DebianUpstream);
                }
            }
            r.to_toml()
        })
        .collect();
    Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap()
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/upstream")
            .join(name),
    )
    .unwrap()
}

fn store_with(cat: &Catalog) -> (tempfile::TempDir, Store) {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Store::open(&dir.path().join("state")).unwrap();
    store.save_catalog(cat, Actor::Owner, 0).unwrap();
    let draft = store.scope().unwrap();
    store.save_scope(&draft.set, Actor::Owner, 0).unwrap();
    (dir, store)
}

const ENDPOINTS: &str = "https://registry.invalid";

fn endpoints() -> Endpoints {
    Endpoints {
        npm: ENDPOINTS.into(),
        pypi: ENDPOINTS.into(),
        github: ENDPOINTS.into(),
    }
}

fn fetch() -> FixtureFetch {
    FixtureFetch::new()
        .with(
            &format!("{ENDPOINTS}/@example%2Fcli"),
            200,
            &fixture("npm-example-cli.json"),
        )
        .with(&format!("{ENDPOINTS}/@example%2Fcli-plugin"), 404, "")
        .with(
            &format!("{ENDPOINTS}/pypi/example-tool/json"),
            200,
            &fixture("pypi-example-tool.json"),
        )
        .with(
            &format!("{ENDPOINTS}/repos/example/cli/releases?per_page=100"),
            200,
            &fixture("github-example-cli.json"),
        )
        .with(
            "https://releases.example/node/latest.json",
            200,
            "{\"version\":\"22.20.0\"}",
        )
}

fn ok(stdout: &str) -> Result<CmdOutput, TransportError> {
    Ok(CmdOutput {
        code: Some(0),
        stdout: stdout.into(),
        stderr: String::new(),
        program_path: None,
    })
}

/// Local host answers; the SSH host is offline.
fn default_handler(
    host: &ud_core::hosts::HostSpec,
    argv: &[String],
) -> Result<CmdOutput, TransportError> {
    if host.id == "demo-remote" {
        return Err(TransportError::Connect("connection refused".into()));
    }
    let last = argv.last().unwrap().as_str();
    match (argv[0].as_str(), last) {
        ("dpkg-query", "example-cli") => ok("ii \t3.4.1\n"),
        ("dpkg-query", "demo-node") => ok("ii \t22.19.0\n"),
        ("dpkg-query", _) => Ok(CmdOutput {
            code: Some(1),
            stdout: String::new(),
            stderr: format!("dpkg-query: no packages found matching {last}\n"),
            program_path: None,
        }),
        (other, _) => panic!("unexpected program {other}"),
    }
}

fn ctx<'a>(
    store: &'a Store,
    transport: &'a FakeTransport,
    fetch: &'a FixtureFetch,
    endpoints: &'a Endpoints,
    redact: &'a (dyn Fn(&str) -> String + Send + Sync),
    clock: &'a TestClock,
) -> CheckContext<'a> {
    CheckContext {
        store,
        transport,
        fetch,
        endpoints,
        redact,
        clock,
        env: FixedEnv::standard(None),
        probe_timeout: Duration::from_secs(5),
    }
}

fn no_redact(s: &str) -> String {
    s.to_owned()
}

#[tokio::test]
async fn runner_isolates_failures() {
    let (_d, store) = store_with(&examples());
    let transport = FakeTransport::new(default_handler);
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert!(s.refused.is_empty());
    let p = |id: &str, axis| store.published(id, axis).unwrap();
    let cli = p("example-cli", Axis::Installed).unwrap();
    assert_eq!(cli.obs.state, ObsState::MetadataOnly);
    assert_eq!(cli.obs.parsed_version.as_deref(), Some("3.4.1"));
    let up = p("example-cli", Axis::Upstream).unwrap();
    assert_eq!(up.obs.state, ObsState::Fetched);
    assert_eq!(up.obs.releases.len(), 4);
    assert_eq!(
        p("example-cli", Axis::Notes).unwrap().obs.state,
        ObsState::Fetched
    );
    let node = p("demo-node", Axis::Installed).unwrap();
    assert_eq!(node.obs.state, ObsState::MetadataOnly);
    assert_eq!(node.obs.parsed_version.as_deref(), Some("22.19.0"));
    assert_eq!(
        p("demo-node", Axis::Upstream).unwrap().obs.releases[0].version,
        "22.20.0"
    );
    // The SSH host failure affects only its own row's installed axis.
    let tool = p("example-tool", Axis::Installed).unwrap();
    assert_eq!(tool.obs.state, ObsState::Offline);
    assert_eq!(tool.obs.error_class.as_deref(), Some("connect"));
    assert_eq!(
        p("example-tool", Axis::Upstream).unwrap().obs.state,
        ObsState::Fetched
    );
    // The plugin is not installed (npm exit 1) and has no upstream package.
    assert_eq!(
        p("example-cli-plugin", Axis::Installed).unwrap().obs.state,
        ObsState::Unknown
    );
    assert_eq!(
        p("example-cli-plugin", Axis::Upstream).unwrap().obs.state,
        ObsState::NoSource
    );
    // Excluded entries are never probed; the OS entry has no probe yet.
    assert!(
        store
            .history("demo-legacy-alias", Axis::Installed)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .history("demo-remote-os", Axis::Installed)
            .unwrap()
            .is_empty()
    );
    // One SSH call (example-tool) and four local probes.
    assert_eq!(transport.calls().len(), 4);
}

#[tokio::test]
async fn catalog_edit_during_check_publishes_nothing_stale() {
    let (_d, store) = store_with(&examples());
    let editor = store.connection().unwrap();
    let edited = std::sync::atomic::AtomicBool::new(false);
    let transport = FakeTransport::new(move |h, argv| {
        if argv.last().map(String::as_str) == Some("example-cli")
            && !edited.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            // The owner edits the probe while the check is running.
            let (rev, cat) = editor.current_catalog().unwrap().unwrap();
            let mut src: CatalogSources = cat.to_sources();
            let i = cat
                .records()
                .iter()
                .position(|r| r.id == "example-cli")
                .unwrap();
            src.records[i] = src.records[i].replacen(
                "package = \"example-cli\"\n",
                "package = \"example-cli-ng\"\n",
                1,
            );
            let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
            editor.save_catalog(&cat, Actor::Owner, rev).unwrap();
        }
        default_handler(h, argv)
    });
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert!(
        store
            .published("example-cli", Axis::Installed)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.history("example-cli", Axis::Installed).unwrap().len(),
        1
    );
    // Records whose probes did not change are still published.
    assert!(
        store
            .published("demo-node", Axis::Installed)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn probe_output_redacted_before_storage() {
    let (dir, store) = store_with(&examples());
    let transport = FakeTransport::new(|h, argv| {
        if argv.last().map(String::as_str) == Some("demo-node") {
            return ok("ii \t22.19.0\nDEMO_TOKEN=ud-test-SECRET-0123456789\n");
        }
        default_handler(h, argv)
    });
    let redact = |s: &str| s.replace("ud-test-SECRET-0123456789", "[REDACTED]");
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    let node = store
        .published("demo-node", Axis::Installed)
        .unwrap()
        .unwrap();
    let sha = node.obs.raw_sha256.clone().unwrap();
    let raw = String::from_utf8(store.evidence(&sha).unwrap()).unwrap();
    assert!(
        raw.contains("[REDACTED]") && !raw.contains("SECRET"),
        "{raw}"
    );
    // Nothing under the state directory contains the secret.
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                let bytes = std::fs::read(e.path()).unwrap();
                assert!(
                    !bytes.windows(9).any(|w| w == b"SECRET-01"),
                    "secret in {}",
                    e.path().display()
                );
            }
        }
    }
}

fn catalog_with_custom() -> Catalog {
    let mut src = examples().to_sources();
    let ctx = examples().trust_context("demo-local").unwrap();
    src.records.push(format!(
        "id = \"demo-custom\"\nname = \"Demo custom\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\", \"--version\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    ));
    Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap()
}

#[tokio::test]
async fn custom_commands_never_run_through_the_control_login() {
    let (_d, store) = store_with(&catalog_with_custom());
    let transport = FakeTransport::new(|h, argv| {
        assert_ne!(argv[0], "demo-tool", "custom command ran for the assistant");
        default_handler(h, argv)
    });
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-custom".into(), "demo-node".into()]),
        CheckOrigin::Assistant,
    )
    .await
    .unwrap();
    assert_eq!(s.refused.len(), 1);
    assert_eq!(s.refused[0].0, "demo-custom");
    assert!(
        store
            .history("demo-custom", Axis::Installed)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .published("demo-node", Axis::Installed)
            .unwrap()
            .is_some()
    );
    // The owner's own check refuses it too: a custom command runs only as
    // an item's enrolled account, once approved (DESIGN 15.2.9's table),
    // never through the control login.
    let transport = FakeTransport::new(|h, argv| {
        assert_ne!(
            argv[0], "demo-tool",
            "custom command ran through the control login"
        );
        default_handler(h, argv)
    });
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-custom".into()]),
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert_eq!(
        s.refused,
        [(
            "demo-custom".to_owned(),
            ud_core::templates::CUSTOM_REFUSAL.to_owned()
        )]
    );
    let o = store
        .published("demo-custom", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(o.obs.state, ObsState::Unknown);
    assert_eq!(
        o.obs.error_class.as_deref(),
        Some(ud_core::checker::class::CUSTOM_SYSTEM_CONTEXT)
    );
}

#[tokio::test]
async fn out_of_scope_records_not_probed() {
    let (_d, store) = store_with(&examples());
    let scope = store.scope().unwrap();
    let mut set = scope.set.clone();
    set.set("demo-node", false);
    store.save_scope(&set, Actor::Owner, scope.rev).unwrap();
    let transport = FakeTransport::new(default_handler);
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert!(
        !transport
            .calls()
            .iter()
            .any(|(_, a)| a.last().map(String::as_str) == Some("demo-node"))
    );
    assert!(
        store
            .history("demo-node", Axis::Installed)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn host_scope_limits_records() {
    let (_d, store) = store_with(&examples());
    let transport = FakeTransport::new(default_handler);
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Host("demo-remote".into()),
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert!(transport.calls().iter().all(|(h, _)| h == "demo-remote"));
    assert!(
        store
            .history("example-cli", Axis::Installed)
            .unwrap()
            .is_empty()
    );
    assert!(
        !store
            .history("example-tool", Axis::Installed)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn parallelism_bounded_per_host() {
    let mut src = examples().to_sources();
    for i in 0..12 {
        src.records.push(format!(
            "id = \"demo-node-{i}\"\nname = \"Node {i}\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-node-{i}\"\n"
        ));
    }
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(default_handler).with_delay(Duration::from_millis(50));
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    let max = transport.max_in_flight("demo-local");
    assert!(max <= 4, "max in flight {max}");
    assert!(max >= 2, "probes did not overlap ({max})");
}

#[tokio::test]
async fn check_times_come_from_the_clock() {
    let (_d, store) = store_with(&examples());
    let clock = Arc::new(TestClock::new(t0()));
    let c2 = clock.clone();
    let transport = FakeTransport::new(move |h, argv| {
        c2.advance(Duration::from_secs(3));
        default_handler(h, argv)
    });
    let (f, e) = (fetch(), endpoints());
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-node".into()]),
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    let node = store
        .published("demo-node", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(node.started_at, t0());
    assert_eq!(node.obs.finished_at, t0() + chrono::Duration::seconds(3));
    assert_eq!(node.started_seq, s.started_seq);
}

// --- Astra M1-A finding 1: parsed fields are redacted too ---

#[tokio::test]
async fn parsed_fields_redacted_before_storage() {
    const SECRET: &str = "ud-test-SECRET-0123456789";
    let (dir, store) = store_with(&examples());
    let transport = FakeTransport::new(|h, argv| {
        if argv.last().map(String::as_str) == Some("example-cli") {
            return ok(&format!("ii \t3.4.1+{SECRET}\n"));
        }
        default_handler(h, argv)
    });
    let npm = format!(
        r#"{{"dist-tags":{{"latest":"3.5.0","{SECRET}":"3.5.0"}},"versions":{{"3.5.0":{{}},"9.9.9-{SECRET}":{{}}}}}}"#
    );
    let f = fetch().with(&format!("{ENDPOINTS}/@example%2Fcli"), 200, &npm);
    let redact = |s: &str| s.replace(SECRET, "[REDACTED]");
    let (e, clock) = (endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    let inst = store
        .published("example-cli", Axis::Installed)
        .unwrap()
        .unwrap();
    // A version that needed redaction is not evidence of anything.
    assert_eq!(inst.obs.parsed_version, None);
    assert_eq!(inst.obs.state, ObsState::Unknown);
    assert_eq!(inst.obs.error_class.as_deref(), Some("redacted_version"));
    let up = store
        .published("example-cli", Axis::Upstream)
        .unwrap()
        .unwrap();
    // Upstream data that lost releases or tags to redaction is incomplete:
    // it must not support any comparison.
    assert_eq!(up.obs.state, ObsState::FetchFailed);
    assert_eq!(up.obs.error_class.as_deref(), Some("redacted_release"));
    assert!(up.obs.releases.is_empty());
    drop(store);
    // Nothing under the state directory, the database included, holds it.
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                let bytes = std::fs::read(e.path()).unwrap();
                assert!(
                    !bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()),
                    "secret in {}",
                    e.path().display()
                );
            }
        }
    }
}

// --- Minor 2: the runner uses the scope revision the check started under ---

#[tokio::test]
async fn scope_saved_after_begin_check_does_not_change_its_records() {
    let (_d, store) = store_with(&examples());
    let transport = FakeTransport::new(default_handler);
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let c = ctx(&store, &transport, &f, &e, &no_redact, &clock);
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, clock.now_utc())
        .unwrap();
    // The owner narrows the scope after the check started but before it
    // selects records.
    let s = store.scope().unwrap();
    let mut set = s.set.clone();
    for id in ["demo-node", "example-cli", "example-cli-plugin"] {
        set.set(id, false);
    }
    store.save_scope(&set, Actor::Owner, s.rev).unwrap();
    run_started_check(&c, &h).await.unwrap();
    // All four probes ran: the scope revision fixed at begin_check decides.
    assert_eq!(transport.calls().len(), 4);
}

// --- M1-A2 Important 1: redaction never yields a definitive status ---

#[test]
fn redacted_upstream_cannot_say_no_newer() {
    use ud_core::status::{Decision, DisplayStatus, Freshness, derive};
    const SECRET: &str = "syntheticSECRET";
    // A verified installed probe and a multi-release source: removing only
    // the newer, secret-bearing release would leave 3.4.1 as "latest".
    let mut src = examples().to_sources();
    src.records.push(
        "id = \"demo-node-gh\"\nname = \"Node via GitHub\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"http_json_version\"\nurl = \"https://node.example/version\"\npointer = \"/version\"\n\n[upstream]\nadapter = \"github_releases\"\nrepo = \"example/node\"\nscheme = \"semver\"\nchannel = \"stable\"\n"
            .into(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(default_handler);
    let releases = format!(
        r#"[{{"tag_name":"v3.9.0+{SECRET}","prerelease":false,"draft":false}},{{"tag_name":"v3.4.1","prerelease":false,"draft":false}}]"#
    );
    let f = fetch()
        .with(
            &format!("{ENDPOINTS}/repos/example/node/releases?per_page=100"),
            200,
            &releases,
        )
        .with(
            "https://node.example/version",
            200,
            r#"{"version":"3.4.1"}"#,
        );
    let redact = |s: &str| s.replace(SECRET, "[REDACTED]");
    let (e, clock) = (endpoints(), TestClock::new(t0()));
    rt.block_on(run_check(
        &ctx(&store, &transport, &f, &e, &redact, &clock),
        CheckScope::Records(vec!["demo-node-gh".into()]),
        CheckOrigin::Owner,
    ))
    .unwrap();
    let inst = store.published("demo-node-gh", Axis::Installed).unwrap();
    assert_eq!(inst.as_ref().unwrap().obs.state, ObsState::Verified);
    let up = store.published("demo-node-gh", Axis::Upstream).unwrap();
    let row = derive(
        cat.record("demo-node-gh").unwrap(),
        inst.as_ref(),
        up.as_ref(),
        &Decision {
            now: t0(),
            in_scope: true,
            fresh: Freshness::product_default(),
        },
    );
    assert!(
        matches!(row.display, DisplayStatus::CantVerify(_)),
        "{:?}",
        row.display
    );
}

// --- Astra M1-B finding 2: trust applies only to its execution context ---

#[tokio::test]
async fn custom_command_with_stale_trust_context_is_not_run() {
    // Trusted for demo-local, but the record now points at demo-remote.
    let mut src = examples().to_sources();
    src.records.push(
        "id = \"demo-custom\"\nname = \"Demo custom\"\nkind = \"app\"\nhost = \"demo-remote\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\", \"--version\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\ncustom_command_trusted_for = \"demo-local local\"\n"
            .into(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(|h, argv| {
        assert_ne!(argv[0], "demo-tool", "custom command ran with stale trust");
        default_handler(h, argv)
    });
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-custom".into()]),
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    let o = store
        .published("demo-custom", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(o.obs.state, ObsState::Unknown);
    assert_eq!(o.obs.error_class.as_deref(), Some("custom_trust_stale"));
}

/// A check through GitHub keeps each release's text, redacted, for the
/// assistant's `ud_release_notes_get` (PLAN Task 20).
#[test]
fn github_check_fills_release_notes() {
    const SECRET: &str = "syntheticSECRET";
    let mut src = examples().to_sources();
    src.records.push(
        "id = \"demo-node-gh\"\nname = \"Node via GitHub\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-node-gh\"\n\n[upstream]\nadapter = \"github_releases\"\nrepo = \"example/node\"\nscheme = \"semver\"\nchannel = \"stable\"\ninstalled_part = \"debian_upstream\"\n"
            .into(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(default_handler);
    let releases = format!(
        r#"[{{"tag_name":"v3.5.0","draft":false,"html_url":"https://github.com/example/node/releases/tag/v3.5.0","body":"New: faster. Token {SECRET} rotated."}},{{"tag_name":"v3.4.1","draft":false}}]"#
    );
    let f = fetch().with(
        &format!("{ENDPOINTS}/repos/example/node/releases?per_page=100"),
        200,
        &releases,
    );
    let redact = |s: &str| s.replace(SECRET, "[REDACTED]");
    let (e, clock) = (endpoints(), TestClock::new(t0()));
    rt.block_on(run_check(
        &ctx(&store, &transport, &f, &e, &redact, &clock),
        CheckScope::Records(vec!["demo-node-gh".into()]),
        CheckOrigin::Owner,
    ))
    .unwrap();
    let notes = store.release_notes("demo-node-gh").unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].version, "3.5.0");
    assert_eq!(notes[0].body, "New: faster. Token [REDACTED] rotated.");
    assert_eq!(
        notes[0].url,
        "https://github.com/example/node/releases/tag/v3.5.0"
    );
    assert_eq!(notes[0].fetched_at, t0());
}

/// The `demo-node-gh` record through GitHub `repo`, with `releases` as the
/// release list, checked once with `redact`.
fn check_gh(
    store: &Store,
    repo: &str,
    releases: (u16, &str),
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) {
    let mut src = examples().to_sources();
    src.records.push(format!(
        "id = \"demo-node-gh\"\nname = \"Node via GitHub\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-node-gh\"\n\n[upstream]\nadapter = \"github_releases\"\nrepo = \"{repo}\"\nscheme = \"semver\"\nchannel = \"stable\"\ninstalled_part = \"debian_upstream\"\n"
    ));
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let rev = store.current_catalog().unwrap().map_or(0, |(r, _)| r);
    store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let scope = store.scope().unwrap();
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            scope.rev,
        )
        .unwrap();
    let transport = FakeTransport::new(default_handler);
    let f = fetch().with(
        &format!("{ENDPOINTS}/repos/{repo}/releases?per_page=100"),
        releases.0,
        releases.1,
    );
    let (e, clock) = (endpoints(), TestClock::new(t0()));
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run_check(
            &ctx(store, &transport, &f, &e, redact, &clock),
            CheckScope::Records(vec!["demo-node-gh".into()]),
            CheckOrigin::Owner,
        ))
        .unwrap();
}

/// A key across the 64 KiB cut is redacted, written as is or
/// percent-encoded: the text is redacted whole, then cut (review P61-C1).
#[test]
fn release_text_redacted_before_it_is_cut() {
    const KEY: &str = "sk-cut-0123456789abcdefWXYZ";
    let r = std::sync::Arc::new(ud_core::redact::Redactor::new(std::sync::Arc::new(
        TestClock::new(t0()),
    )));
    r.add(ud_core::redact::SecretMatcher::new(KEY));
    let redact = move |s: &str| r.redact(s);
    let encoded: String = KEY.bytes().map(|b| format!("%{b:02X}")).collect();
    for form in [KEY.to_owned(), encoded] {
        let (_d, store) = store_with(&examples());
        // The form starts 10 bytes before the cut.
        let body = format!("{}{form} tail", "x".repeat(64 * 1024 - 10));
        let releases =
            serde_json::json!([{ "tag_name": "v3.5.0", "draft": false, "body": body }]).to_string();
        check_gh(&store, "example/node", (200, &releases), &redact);
        let notes = store.release_notes("demo-node-gh").unwrap();
        assert_eq!(notes.len(), 1);
        let stored = &notes[0].body;
        assert!(stored.len() <= 64 * 1024);
        // No piece of the key, in either form, before the cut.
        assert!(
            !stored.contains(&KEY[..8]),
            "{}",
            &stored[stored.len() - 20..]
        );
        assert!(
            !stored.contains("%73%6B"),
            "{}",
            &stored[stored.len() - 20..]
        );
    }
}

/// Notes are kept per source: a record that moves to another repository
/// loses the old one's, a release whose text was removed loses its note,
/// and a failed fetch changes nothing (review P61-C2).
#[test]
fn release_notes_follow_their_source() {
    let (_d, store) = store_with(&examples());
    let same = |s: &str| s.to_owned();
    let page = |items: &[(&str, &str)]| {
        serde_json::Value::from(
            items
                .iter()
                .map(|(v, b)| serde_json::json!({ "tag_name": v, "draft": false, "body": b }))
                .collect::<Vec<_>>(),
        )
        .to_string()
    };
    check_gh(
        &store,
        "example/a",
        (200, &page(&[("v2.0.0", "a two"), ("v1.0.0", "a one")])),
        &same,
    );
    let bodies = |store: &Store| -> Vec<String> {
        store
            .release_notes("demo-node-gh")
            .unwrap()
            .into_iter()
            .map(|n| format!("{} {}", n.source, n.body))
            .collect()
    };
    assert_eq!(bodies(&store).len(), 2);
    // 2.0.0's text removed upstream.
    check_gh(
        &store,
        "example/a",
        (200, &page(&[("v2.0.0", ""), ("v1.0.0", "a one")])),
        &same,
    );
    assert_eq!(bodies(&store), ["github:example/a a one"]);
    // A failed fetch keeps what there was.
    check_gh(&store, "example/a", (500, "oops"), &same);
    assert_eq!(bodies(&store), ["github:example/a a one"]);
    // The record now reads another repository: the old notes go.
    check_gh(
        &store,
        "example/b",
        (200, &page(&[("v1.0.0", "b one")])),
        &same,
    );
    assert_eq!(bodies(&store), ["github:example/b b one"]);
}

/// PLAN Task 21d: Homebrew records are read from the Cellar and Caskroom
/// by the check, with `metadata_only` evidence and no program run; a
/// remote host without a staged helper reads `reader_unavailable`.
#[tokio::test]
async fn brew_records_read_by_the_check() {
    let tree = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let prefix = tree.path().join("homebrew");
    let keg = prefix.join("Cellar/wget/1.24.5_1");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(
        keg.join("INSTALL_RECEIPT.json"),
        r#"{"source":{"spec":"stable","versions":{"stable":"1.24.5"}}}"#,
    )
    .unwrap();
    let casks = prefix.join("Caskroom/example-app/.metadata/2.0/20261001120000.000/Casks");
    std::fs::create_dir_all(&casks).unwrap();
    std::fs::write(casks.join("example-app.json"), "{}").unwrap();
    let p = prefix.to_str().unwrap();
    let record = |id: &str, host: &str, installed: &str| {
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nkind = \"app\"\nhost = \"{host}\"\n\n[installed]\n{installed}\n"
        )
    };
    let src = CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n\n\
                [[host]]\nid = \"demo-mac\"\nname = \"Demo Mac\"\ntransport = \"ssh\"\nuser = \"owner\"\nhost = \"mac.example.test\"\n"
            .into(),
        records: vec![
            record("wget", "demo-local", &format!("template = \"brew_formula_version\"\nformula = \"wget\"\nprefix = \"{p}\"")),
            record("example-app", "demo-local", &format!("template = \"brew_cask_version\"\ncask = \"example-app\"\nprefix = \"{p}\"")),
            record("absent", "demo-local", &format!("template = \"brew_formula_version\"\nformula = \"absent\"\nprefix = \"{p}\"")),
            record("remote-wget", "demo-mac", "template = \"brew_formula_version\"\nformula = \"wget\"\nprefix = \"/opt/homebrew\""),
        ],
    };
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::All,
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert!(transport.calls().is_empty());
    let got = |id: &str| store.published(id, Axis::Installed).unwrap().unwrap().obs;
    let wget = got("wget");
    assert_eq!(wget.state, ObsState::MetadataOnly);
    assert_eq!(wget.parsed_version.as_deref(), Some("1.24.5"));
    let app = got("example-app");
    assert_eq!(app.state, ObsState::MetadataOnly);
    assert_eq!(app.parsed_version.as_deref(), Some("2.0"));
    assert_eq!(got("absent").error_class.as_deref(), Some("not_installed"));
    let remote = got("remote-wget");
    assert_eq!(remote.state, ObsState::Unknown);
    assert_eq!(remote.error_class.as_deref(), Some("reader_unavailable"));
}

/// PLAN Task 21c: an `os_packages` row's evidence, gathered over
/// synthetic trees (a record reads only APT's own, review P102-C1), is
/// kept with its observation and read back with it; the row shows the
/// found updates and is never approval-ready.
#[tokio::test]
async fn os_row_evidence_kept_and_shown() {
    use ud_core::evidence::{NewObservation, OsClaim};
    use ud_core::status::{Decision, DisplayStatus, Freshness, derive};
    let tree = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    for d in [
        "etc-apt/apt.conf.d",
        "lists/partial",
        "periodic",
        "keyrings",
    ] {
        std::fs::create_dir_all(tree.path().join(d)).unwrap();
    }
    std::fs::write(tree.path().join("lists/lock"), "").unwrap();
    let p = |d: &str| tree.path().join(d).to_str().unwrap().to_owned();
    let roots = ud_adapters::apt::AptRoots {
        etc_apt: p("etc-apt"),
        lists: p("lists"),
        periodic: p("periodic"),
        link_roots: vec![p("keyrings")],
    };
    let src = CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n".into(),
        records: vec![
            "id = \"demo-local-os\"\nname = \"OS packages\"\nkind = \"os_packages\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"apt_updates\"\n".into(),
        ],
    };
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(|_, argv| match argv[0].as_str() {
        "apt-config" => ok("APT::Update::Error-Mode \"any\";\n"),
        "env" => ok("The following packages have been kept back:\n  held-one\n\
Inst libexample1 [2.0-1] (2.0-2 Example:12/stable [amd64])\n\
1 upgraded, 0 newly installed, 0 to remove and 1 not upgraded.\n"),
        other => panic!("ran {other}"),
    });
    let clock = TestClock::new(t0());
    let host = cat.host("demo-local").unwrap().clone();
    let outcome = ud_adapters::apt::probe_at(
        &host,
        &roots,
        None,
        &transport,
        &FixedEnv::standard(None),
        Duration::from_secs(5),
        clock.now_utc(),
    )
    .await;
    assert_eq!(outcome.state, ObsState::MetadataOnly);
    // As the check stores it.
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, clock.now_utc())
        .unwrap();
    let mut o = NewObservation::new(
        "demo-local-os",
        Axis::Installed,
        outcome.state,
        clock.now_utc(),
    );
    o.adapter = "apt_updates".into();
    o.target = outcome.target;
    o.os = outcome.os;
    store
        .append_observation(&h, o, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    store.finish_check(&h, clock.now_utc()).unwrap();
    let obs = store
        .published("demo-local-os", Axis::Installed)
        .unwrap()
        .unwrap();
    assert_eq!(
        obs.obs.os,
        Some(OsClaim::Updates {
            count: 2,
            held: 1,
            refreshed: None
        })
    );
    let row = derive(
        cat.record("demo-local-os").unwrap(),
        Some(&obs),
        None,
        &Decision {
            now: clock.now_utc(),
            in_scope: true,
            fresh: Freshness::product_default(),
        },
    );
    assert_eq!(
        row.display,
        DisplayStatus::PackageUpdates {
            count: 2,
            held: 1,
            refreshed: None
        }
    );
    assert!(
        row.display
            .describe()
            .contains("2 package updates (1 held back)")
    );
    // Even with the best guarantee: metadata only, no upstream (owner
    // choice Q1 decides OS rows' approvability).
    assert!(
        ud_core::status::approval_ready(
            &row,
            Some(ud_core::templates::Guarantee::EnforcedTopLevel),
            true
        )
        .is_err()
    );
}

/// Review P298-C7: a record the owner bound to an enrolled account is not
/// read until Part 2's routes move (Batch 4): the runner refuses it with
/// the reason and runs nothing for it, never through the host's own login.
#[tokio::test]
async fn an_account_bound_record_is_not_read_through_the_hosts_login() {
    let mut src = examples().to_sources();
    src.hosts = "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n\n[[host]]\nid = \"demo-remote\"\nname = \"Demo remote\"\ntransport = \"ssh\"\nuser = \"deploy\"\nhost = \"demo-remote.example\"\nport = 22\nidentity = \"/srv/update-desk/ssh/demo-remote_ed25519\"\n\n[[host.account]]\nuser = \"alice\"\n"
        .into();
    src.records.push(
        "id = \"demo-bound\"\nname = \"Demo bound\"\nkind = \"app\"\nhost = \"demo-remote\"\naccount = \"alice\"\n\n[installed]\ntemplate = \"npm_global_version\"\npackage = \"@example/bound\"\n"
            .into(),
    );
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert_eq!(
        cat.record("demo-bound").unwrap().account.as_deref(),
        Some("alice")
    );
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(|h, argv| {
        assert!(
            !argv.iter().any(|a| a.contains("@example/bound")),
            "the bound record was read"
        );
        default_handler(h, argv)
    });
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-bound".into()]),
        CheckOrigin::Owner,
    )
    .await
    .unwrap();
    assert_eq!(s.refused.len(), 1, "{:?}", s.refused);
    assert_eq!(s.refused[0].0, "demo-bound");
    assert!(
        s.refused[0]
            .1
            .contains("bound to the enrolled account alice")
    );
    assert!(
        store
            .history("demo-bound", Axis::Installed)
            .unwrap()
            .is_empty()
    );
}

/// DESIGN 15.3's reader boundary: a record's
/// `docker_image_digest` reader never runs the docker CLI through the
/// host's login. A record has no compose file for the root wrapper's read,
/// so the runner refuses it with the fixed reason, sends nothing, and
/// records the read as unknown.
#[tokio::test]
async fn an_image_digest_reader_is_refused_in_system_context() {
    let cat = examples();
    let mut src = cat.to_sources();
    src.records = cat
        .records()
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if r.id == "demo-node" {
                r.installed = Some(Template::DockerImageDigest {
                    image: "demo/web".into(),
                });
                if let Some(u) = r.upstream.as_mut() {
                    u.installed_part = None;
                }
            }
            r.to_toml()
        })
        .collect();
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let (_d, store) = store_with(&cat);
    let transport = FakeTransport::new(|_, argv| panic!("{argv:?} ran in system context"));
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(vec!["demo-node".into()]),
        CheckOrigin::Scheduled,
    )
    .await
    .unwrap();
    assert!(transport.calls().is_empty(), "{:?}", transport.calls());
    assert_eq!(
        s.refused,
        [(
            "demo-node".to_owned(),
            ud_core::templates::IMAGE_DIGEST_REFUSAL.to_owned()
        )]
    );
    let h = store.history("demo-node", Axis::Installed).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].obs.state, ObsState::Unknown);
    assert_eq!(
        h[0].obs.error_class.as_deref(),
        Some(ud_core::checker::class::IMAGE_DIGEST_SYSTEM_CONTEXT)
    );
    assert_eq!(
        ud_core::templates::detail_text(ud_core::checker::class::IMAGE_DIGEST_SYSTEM_CONTEXT),
        ud_core::templates::IMAGE_DIGEST_REFUSAL
    );
}

/// DESIGN 15.3's reader boundary: a record's program reader is never run
/// through the host's login or as the desk's own account. The runner refuses
/// it with the fixed reason, sends nothing, and records the read as unknown.
#[tokio::test]
async fn a_program_reader_is_refused_in_system_context() {
    let (_d, store) = store_with(&shipped_examples());
    let transport = FakeTransport::new(|_, argv| panic!("{argv:?} ran in system context"));
    let (f, e, clock) = (fetch(), endpoints(), TestClock::new(t0()));
    let ids = ["demo-node", "example-tool", "example-cli"];
    let s = run_check(
        &ctx(&store, &transport, &f, &e, &no_redact, &clock),
        CheckScope::Records(ids.iter().map(|i| (*i).into()).collect()),
        CheckOrigin::Scheduled,
    )
    .await
    .unwrap();
    assert!(transport.calls().is_empty(), "{:?}", transport.calls());
    let mut refused: Vec<&str> = s.refused.iter().map(|(id, _)| id.as_str()).collect();
    refused.sort_unstable();
    assert_eq!(refused, ["demo-node", "example-cli", "example-tool"]);
    for (_, why) in &s.refused {
        assert_eq!(why, ud_core::templates::SYSTEM_CONTEXT_REFUSAL);
    }
    for id in ids {
        let h = store.history(id, Axis::Installed).unwrap();
        assert_eq!(h.len(), 1, "{id}");
        assert_eq!(h[0].obs.state, ObsState::Unknown, "{id}");
        assert_eq!(
            h[0].obs.error_class.as_deref(),
            Some(ud_core::checker::class::PROGRAM_SYSTEM_CONTEXT),
            "{id}"
        );
    }
    assert_eq!(
        ud_core::templates::detail_text(ud_core::checker::class::PROGRAM_SYSTEM_CONTEXT),
        ud_core::templates::SYSTEM_CONTEXT_REFUSAL
    );
}
