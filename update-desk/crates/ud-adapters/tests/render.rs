//! sqlite + fixture fetch + local filesystem: rendered plans and npm
//! artifacts (DESIGN 4.1, 4.2; PLAN Task 9).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha512};
use ud_adapters::fetch::{FixtureFetch, HttpResponse};
use ud_adapters::render::{RenderContext, RenderError, render_plan};
use ud_adapters::transport::FixedEnv;
use ud_adapters::upstream::Endpoints;
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::clock::TestClock;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState};
use ud_core::plan::{ProbeSpec, RenderedPlan};
use ud_core::templates::ProbeRegistry;
use ud_core::version::Release;
use ud_store::{Actor, CheckScope, HostIdentity, HostKey, ScopeSet, Store};

const REG: &str = "https://registry.test";

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

const HOSTS: &str = r#"
[[host]]
id = "demo-local"
name = "Demo local"
transport = "local"

[[host]]
id = "demo-remote"
name = "Demo remote"
transport = "ssh"
user = "deploy"
host = "demo-remote.example"
port = 22
"#;

/// A record whose installed probe executes the program (`verified`), so
/// approval depends only on the update step.
fn record(id: &str, host: &str, upstream: &str, plan: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nkind = \"app\"\nhost = \"{host}\"\n\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n\n[upstream]\n{upstream}\n\n[update_plan]\nrestart = []\n{plan}\n"
    )
}

const NPM_UP: &str = "adapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"";
const NPM_PLAN: &str =
    "[[update_plan.steps]]\ntemplate = \"npm_global_install\"\npackage = \"demo-tool\"";

fn custom_step(ctx: &str, extra: &str) -> String {
    let trust = format!(
        "custom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T09:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    );
    format!(
        "[[update_plan.custom_steps]]\nid = \"upd\"\nargv = [\"demo-tool\", \"plugins\", \"update\"]\n{trust}{extra}"
    )
}

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    clock: TestClock,
    env: FixedEnv,
    bin: PathBuf,
    rev: i64,
}

fn local_ctx(cat: &Catalog) -> String {
    cat.trust_context("demo-local").unwrap()
}

fn setup() -> Env {
    setup_with(true)
}

fn setup_with(observed_identity: bool) -> Env {
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let reg = ProbeRegistry::builtin();
    let base = Catalog::from_sources(
        &CatalogSources {
            hosts: HOSTS.into(),
            records: Vec::new(),
        },
        &reg,
    )
    .unwrap();
    let ctx = local_ctx(&base);
    let remote_ctx = base.trust_context("demo-remote").unwrap();
    let full_pair = |effect: bool| {
        let t = format!(
            "custom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T09:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
        );
        let mut s = format!(
            "[update_plan.custom_steps.candidate]\nargv = [\"demo-tool\", \"plugins\", \"outdated\"]\nversion_regex = '^(\\S+)$'\n{t}\n[update_plan.custom_steps.collateral]\nargv = [\"demo-tool\", \"plugins\", \"list\"]\nline_regex = '^(?P<name>\\S+) (?P<version>\\S+)$'\nscope = \"demo plugins\"\n{t}\n[update_plan.custom_steps.source]\nchannel = \"stable\"\n"
        );
        if effect {
            s.push_str("[update_plan.custom_steps.effect]\nrecords = [\"custom-full\"]\nlisting_names = { \"custom-full\" = \"demo-plugin\" }\n");
        }
        s
    };
    let records = vec![
        record("cli", "demo-local", NPM_UP, NPM_PLAN),
        record("cli-remote", "demo-remote", NPM_UP, NPM_PLAN),
        record(
            "pytool",
            "demo-local",
            "adapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
            "[[update_plan.steps]]\ntemplate = \"pip_install\"\npackage = \"demo-tool\"",
        ),
        record(
            "debpkg",
            "demo-local",
            NPM_UP,
            "[[update_plan.steps]]\ntemplate = \"apt_install_exact\"\npackages = [\"demo-tool=1.1.0\"]",
        ),
        record(
            "custom-nocand",
            "demo-local",
            NPM_UP,
            &custom_step(&ctx, ""),
        ),
        record(
            "custom-noeffect",
            "demo-local",
            NPM_UP,
            &custom_step(&ctx, &full_pair(false)),
        ),
        record(
            "custom-full",
            "demo-local",
            NPM_UP,
            &custom_step(&ctx, &full_pair(true)),
        ),
        record(
            "custom-wide",
            "demo-local",
            NPM_UP,
            &custom_step(
                &ctx,
                &full_pair(true)
                    .replace("custom-full", "custom-wide")
                    .replace(
                        "records = [\"custom-wide\"]",
                        "records = [\"custom-wide\", \"cli\"]",
                    ),
            ),
        ),
        record(
            "custom-unnamed",
            "demo-local",
            NPM_UP,
            &custom_step(
                &ctx,
                &full_pair(true)
                    .replace("custom-full", "custom-unnamed")
                    .replace(
                        "listing_names = { \"custom-unnamed\" = \"demo-plugin\" }\n",
                        "",
                    ),
            ),
        ),
        record(
            "custom-remote",
            "demo-remote",
            NPM_UP,
            &custom_step(
                &remote_ctx,
                &full_pair(true)
                    .replace("custom-full", "custom-remote")
                    .replace(&ctx, &remote_ctx),
            ),
        ),
        record(
            "pipby",
            "demo-local",
            "adapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
            "[[update_plan.steps]]\ntemplate = \"pip_install\"\npackage = \"Demo_Tool\"",
        ),
    ];
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: HOSTS.into(),
            records,
        },
        &reg,
    )
    .unwrap();
    // The owner attests both full pairs.
    let mut src = cat.to_sources();
    for (id, c) in [
        ("custom-full", &ctx),
        ("custom-remote", &remote_ctx),
        ("custom-wide", &ctx),
        ("custom-unnamed", &ctx),
    ] {
        let i = src
            .records
            .iter()
            .position(|r| r.contains(&format!("id = \"{id}\"")))
            .unwrap();
        let mut step = cat
            .record(id)
            .unwrap()
            .update_plan
            .as_ref()
            .unwrap()
            .custom_steps[0]
            .clone();
        step.attest(c, t0()).unwrap();
        let mut t: toml::Table = src.records[i].parse().unwrap();
        t["update_plan"]["custom_steps"].as_array_mut().unwrap()[0] = step.to_table().into();
        src.records[i] = toml::to_string(&t).unwrap();
    }
    let cat = Catalog::from_sources(&src, &reg).unwrap();
    let store = Store::open(&dir.path().join("state")).unwrap();
    let rev = store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let mut set = ScopeSet::draft_from(&cat);
    for r in cat.records() {
        set.set(&r.id, true);
    }
    store.save_scope(&set, Actor::Owner, 0).unwrap();
    for h in ["demo-local", "demo-remote"]
        .into_iter()
        .filter(|h| observed_identity || *h != "demo-local")
    {
        store
            .set_host_identity(
                h,
                &HostIdentity {
                    user_name: "deploy".into(),
                    uid: 1000,
                    quoting_ok: true,
                    observed_at: t0(),
                },
            )
            .unwrap();
    }
    store
        .set_host_key(
            "demo-remote",
            &HostKey {
                fingerprint: "SHA256:synthetic".into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t0(),
            },
        )
        .unwrap();
    // Published evidence: 1.0.0 installed (verified), 1.1.0 tagged latest.
    let h = store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t0())
        .unwrap();
    for r in cat.records() {
        let mut i = NewObservation::new(&r.id, Axis::Installed, ObsState::Verified, t0());
        i.parsed_version = Some("1.0.0".into());
        store
            .append_observation(&h, i, ud_core::evidence::ReadingSource::Desk)
            .unwrap();
        let mut u = NewObservation::new(&r.id, Axis::Upstream, ObsState::Fetched, t0());
        u.releases = ["1.0.0", "1.1.0"]
            .iter()
            .map(|v| {
                let mut rel = Release::new(v);
                if *v == "1.1.0" {
                    rel.tags.push("latest".into());
                }
                rel
            })
            .collect();
        store
            .append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
            .unwrap();
    }
    store.finish_check(&h, t0()).unwrap();
    // A host PATH with an `npm` executable in it.
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for exe in ["npm", "python3", "demo-tool"] {
        std::fs::write(bin.join(exe), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(bin.join(exe), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = FixedEnv {
        path: format!("relative/bin:{}:/nonexistent", bin.display()),
        lang: "C.UTF-8".into(),
        home: Some("/home/deploy".into()),
    };
    Env {
        _dir: dir,
        store,
        clock: TestClock::new(t0() + Duration::minutes(10)),
        env,
        bin,
        rev,
    }
}

const TARBALL: &str = "https://registry.test/demo-tool/-/demo-tool-1.1.0.tgz";

fn integrity(bytes: &[u8]) -> String {
    format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes))
    )
}

/// The registry serves `bytes` as the tarball and `integrity` in the
/// version document.
fn registry(bytes: &[u8], integrity: &str, tarball: &str) -> FixtureFetch {
    let doc = serde_json::json!({
        "name": "demo-tool",
        "version": "1.1.0",
        "dist": { "tarball": tarball, "integrity": integrity, "shasum": "0" }
    });
    FixtureFetch::new()
        .with(&format!("{REG}/demo-tool/1.1.0"), 200, &doc.to_string())
        .with_response(
            tarball,
            HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: bytes.to_vec(),
            },
        )
}

async fn render(e: &Env, fetch: &FixtureFetch, basket: &[&str]) -> RenderedPlan {
    let endpoints = Endpoints {
        npm: REG.into(),
        ..Endpoints::default()
    };
    let ctx = RenderContext {
        store: &e.store,
        fetch,
        endpoints: &endpoints,
        clock: &e.clock,
        env: &e.env,
        transport: &ud_adapters::transport::LocalTransport,
    };
    let basket: Vec<String> = basket.iter().map(|s| (*s).to_owned()).collect();
    render_plan(&ctx, &basket, e.rev).await.unwrap()
}

fn artifact_files(e: &Env) -> Vec<String> {
    std::fs::read_dir(e.store.artifacts_dir())
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect()
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn npm_ready_row_downloads_checks_and_renders_local_install() {
    let e = setup();
    let bytes = b"tarball A".to_vec();
    let plan = render(&e, &registry(&bytes, &integrity(&bytes), TARBALL), &["cli"]).await;
    let item = &plan.items[0];
    assert_eq!(item.not_ready, None, "{item:?}");
    assert_eq!(item.target_version.as_deref(), Some("1.1.0"));
    let a = item.artifact.as_ref().unwrap();
    let sha = hex(&Sha512::digest(&bytes));
    assert_eq!(a.sha512, sha);
    assert!(a.path.ends_with(&format!("artifacts/{sha}.tgz")));
    assert_eq!(std::fs::read(&a.path).unwrap(), bytes);
    let mode = std::fs::metadata(&a.path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        item.steps[0].argv,
        [
            e.bin.join("npm").to_string_lossy().into_owned(),
            "install".into(),
            "--global".into(),
            a.path.clone()
        ]
    );
    assert_eq!(item.steps[0].template, "npm_global_install@1");
    assert_eq!(item.steps[0].env.path, e.env.path);
    assert_eq!(item.steps[0].env.home.as_deref(), Some("/home/deploy"));
    assert_eq!(item.destination.effective_user.as_deref(), Some("deploy"));
    assert!(plan.all_ready());
    // What the snapshot freezes later.
    assert_eq!(
        item.steps[0].resource.as_deref(),
        Some("demo-local/npm_global")
    );
    assert_eq!(item.channel.as_deref(), Some("latest"));
    assert_eq!(item.scheme.as_deref(), Some("semver"));
    let inst = item.installed_obs.as_ref().unwrap();
    assert_eq!(inst.observed_at, t0());
    assert!(item.upstream_obs.as_ref().unwrap().seq > 0);
    assert_eq!(plan.scope_rev, 1);
    assert!(item.coordination_members.is_empty());
}

/// The version-1 `npm_global_install` would run npm
/// as the desk's own account, so its row is never ready: render downloads
/// nothing, renders no step, and says why.
#[tokio::test]
async fn a_version1_npm_row_is_never_ready() {
    let e = setup();
    let plan = render(&e, &FixtureFetch::new(), &["cli"]).await;
    let item = &plan.items[0];
    assert!(
        item.not_ready
            .as_deref()
            .is_some_and(|r| r.contains(ud_core::readiness::NPM_V1_REFUSAL)),
        "{item:?}"
    );
    assert!(item.steps.is_empty() && item.artifact.is_none(), "{item:?}");
    assert!(!plan.all_ready());
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn npm_tarball_integrity_mismatch_refuses() {
    let e = setup();
    let plan = render(
        &e,
        &registry(b"served bytes", &integrity(b"other bytes"), TARBALL),
        &["cli"],
    )
    .await;
    let item = &plan.items[0];
    assert!(
        item.not_ready
            .as_deref()
            .unwrap()
            .contains("does not match the registry's integrity"),
        "{item:?}"
    );
    assert!(item.artifact.is_none() && item.steps.is_empty());
    assert!(artifact_files(&e).is_empty(), "nothing stored");
    // No SHA-512 at all (only a legacy sha1) is refused too.
    let plan = render(&e, &registry(b"x", "sha1-AAAA", TARBALL), &["cli"]).await;
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("no SHA-512")
    );
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn tarball_must_come_from_the_registry() {
    let e = setup();
    for elsewhere in [
        "https://cdn.elsewhere.test/demo-tool-1.1.0.tgz",
        "http://registry.test/demo-tool/-/demo-tool-1.1.0.tgz",
        "https://registry.test:8443/demo-tool/-/demo-tool-1.1.0.tgz",
        "https://user:pw@registry.test/demo-tool/-/demo-tool-1.1.0.tgz",
    ] {
        let bytes = b"tarball".to_vec();
        let plan = render(
            &e,
            &registry(&bytes, &integrity(&bytes), elsewhere),
            &["cli"],
        )
        .await;
        assert!(
            plan.items[0]
                .not_ready
                .as_deref()
                .unwrap()
                .contains("not on the npm registry"),
            "{elsewhere}"
        );
    }
    assert!(artifact_files(&e).is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn same_version_changed_bytes_detected() {
    let e = setup();
    let a = b"tarball A".to_vec();
    let first = render(&e, &registry(&a, &integrity(&a), TARBALL), &["cli"]).await;
    let sha_a = first.items[0].artifact.as_ref().unwrap().sha512.clone();
    // The server now serves other bytes for the same version, while the
    // registry still lists the old integrity: refused.
    let b = b"tarball B".to_vec();
    let second = render(&e, &registry(&b, &integrity(&a), TARBALL), &["cli"]).await;
    assert!(second.items[0].not_ready.is_some());
    // Both changed: a new artifact hash, and the first plan is no longer
    // current.
    let third = render(&e, &registry(&b, &integrity(&b), TARBALL), &["cli"]).await;
    let sha_b = &third.items[0].artifact.as_ref().unwrap().sha512;
    assert_ne!(&sha_a, sha_b);
    assert!(!e.store.plan_is_current(&first.plan_id).unwrap());
    assert!(e.store.plan_is_current(&third.plan_id).unwrap());
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn argv0_resolved_absolute() {
    let e = setup();
    let bytes = b"t".to_vec();
    let plan = render(&e, &registry(&bytes, &integrity(&bytes), TARBALL), &["cli"]).await;
    let argv0 = &plan.items[0].steps[0].argv[0];
    assert!(Path::new(argv0).is_absolute(), "{argv0}");
    assert_eq!(Path::new(argv0), e.bin.join("npm"));
    // Without npm on the fixed PATH the row is not ready; the Update Desk
    // process's own PATH is never consulted.
    let e2 = setup();
    let mut e2 = e2;
    e2.env.path = "/nonexistent".into();
    let plan = render(
        &e2,
        &registry(&bytes, &integrity(&bytes), TARBALL),
        &["cli"],
    )
    .await;
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("npm was not found")
    );
    // A relative or non-executable candidate is never chosen.
    let cwd = std::env::current_dir().unwrap();
    let up = "../".repeat(cwd.components().count() - 1);
    let relative = format!("{up}{}", e.bin.strip_prefix("/").unwrap().display());
    assert!(
        Path::new(&relative).join("npm").exists(),
        "the relative entry names the real file"
    );
    assert_eq!(ud_adapters::render::resolve_program("npm", &relative), None);
    std::fs::set_permissions(e.bin.join("npm"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        ud_adapters::render::resolve_program("npm", &e.bin.to_string_lossy()),
        None
    );
}

#[tokio::test]
async fn plan_contains_full_probe_specs_not_refs() {
    let e = setup();
    let bytes = b"t".to_vec();
    let plan = render(&e, &registry(&bytes, &integrity(&bytes), TARBALL), &["cli"]).await;
    let item = &plan.items[0];
    for p in [&item.probes.installed, &item.probes.verify] {
        match p.as_ref().unwrap() {
            ProbeSpec::Argv {
                template,
                argv,
                env,
                ..
            } => {
                assert_eq!(template, "registry_version@1");
                assert_eq!(argv, &["node".to_owned(), "--version".to_owned()]);
                assert_eq!(env.path, e.env.path);
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(item.probe_rev.is_some());
    // Stored whole: a catalog edit afterwards does not change it.
    let (rev, cat) = e.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    for r in &mut src.records {
        *r = r.replace("program = \"node\"", "program = \"git\"");
    }
    let cat2 = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    e.store.save_catalog(&cat2, Actor::Owner, rev).unwrap();
    let stored = e.store.plan(&plan.plan_id).unwrap().unwrap();
    assert_eq!(stored.plan, plan);
    let json = serde_json::to_string(&stored.plan).unwrap();
    assert!(json.contains("\"node\"") && !json.contains("\"git\""));
}

#[tokio::test]
async fn pip_template_version_only_not_ready_without_unpinned_safeguards() {
    // `pip_install` cannot freeze its artifact (version_only), and the
    // unpinned safeguards cannot be met yet: the installed reader is not
    // bound to the interpreter pip would use (review P16-C3).
    let e = setup();
    let plan = render(&e, &FixtureFetch::new(), &["pytool"]).await;
    let item = &plan.items[0];
    assert_eq!(
        item.guarantee,
        Some(ud_core::plan::GuaranteeName::VersionOnly)
    );
    assert!(
        item.not_ready
            .as_deref()
            .unwrap()
            .contains("pip updates are not approvable yet")
    );
    assert!(item.unpinned.is_none() && item.steps.is_empty());
}

#[tokio::test]
async fn apt_index_checked_not_ready_without_unpinned_safeguards() {
    let e = setup();
    let plan = render(&e, &FixtureFetch::new(), &["debpkg"]).await;
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("package bytes can change")
    );
}

#[tokio::test]
async fn npm_on_ssh_host_not_ready() {
    let e = setup();
    // Nothing is fetched for a row that cannot be approved.
    let plan = render(&e, &FixtureFetch::new(), &["cli-remote"]).await;
    let item = &plan.items[0];
    assert!(
        item.not_ready
            .as_deref()
            .unwrap()
            .contains("remote artifact staging not available yet")
    );
    assert!(item.artifact.is_none());
    assert_eq!(
        item.destination.ssh_destination.as_deref(),
        Some("deploy@demo-remote.example:22")
    );
    assert_eq!(
        item.destination.host_key_fingerprint.as_deref(),
        Some("SHA256:synthetic")
    );
    assert!(artifact_files(&e).is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn rerender_changes_plan_id() {
    let e = setup();
    let bytes = b"t".to_vec();
    let f = registry(&bytes, &integrity(&bytes), TARBALL);
    let a = render(&e, &f, &["cli", "pytool"]).await;
    let b = render(&e, &f, &["cli", "pytool"]).await;
    assert_ne!(a.plan_id, b.plan_id);
    assert!(a.plan_id.starts_with("plan-") && a.plan_id.len() == 37);
    assert!(!e.store.plan_is_current(&a.plan_id).unwrap());
    assert!(e.store.plan_is_current(&b.plan_id).unwrap());
    assert!(
        e.store
            .plan(&a.plan_id)
            .unwrap()
            .unwrap()
            .superseded_at
            .is_some()
    );
    // The same bytes are stored once.
    assert_eq!(artifact_files(&e).len(), 1);
}

#[tokio::test]
async fn stale_catalog_or_unknown_record_refused() {
    let e = setup();
    let endpoints = Endpoints::default();
    let fetch = FixtureFetch::new();
    let ctx = RenderContext {
        store: &e.store,
        fetch: &fetch,
        endpoints: &endpoints,
        clock: &e.clock,
        env: &e.env,
        transport: &ud_adapters::transport::LocalTransport,
    };
    assert!(matches!(
        render_plan(&ctx, &["cli".into()], e.rev + 1).await,
        Err(RenderError::Stale { .. })
    ));
    assert!(matches!(
        render_plan(&ctx, &["nope".into()], e.rev).await,
        Err(RenderError::UnknownRecord(_))
    ));
    assert!(matches!(
        render_plan(&ctx, &[], e.rev).await,
        Err(RenderError::EmptyBasket)
    ));
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn unobserved_identity_not_ready() {
    let e = setup_with(false);
    let bytes = b"t".to_vec();
    let plan = render(&e, &registry(&bytes, &integrity(&bytes), TARBALL), &["cli"]).await;
    let item = &plan.items[0];
    assert!(
        item.not_ready
            .as_deref()
            .unwrap()
            .contains("effective user was not observed"),
        "{item:?}"
    );
    assert_eq!(item.destination.effective_user, None);
    assert!(artifact_files(&e).is_empty(), "nothing fetched");
}

// --- Task 10 part 2: unpinned steps with their safeguards ---

/// DESIGN 15.2.9: a custom pair is never selectable, attested and complete
/// or not, on this host or another, so render gives it no step and no
/// safeguards, and fetches nothing.
#[tokio::test]
async fn no_custom_pair_is_selectable() {
    let e = setup();
    for id in [
        "custom-full",
        "custom-nocand",
        "custom-noeffect",
        "custom-remote",
        "custom-wide",
        "custom-unnamed",
    ] {
        let plan = render(&e, &FixtureFetch::new(), &[id]).await;
        let item = &plan.items[0];
        assert!(
            item.not_ready
                .as_deref()
                .is_some_and(|r| r.contains(ud_core::readiness::CUSTOM_STEP_REFUSAL)),
            "{id}: {item:?}"
        );
        assert!(item.steps.is_empty() && item.unpinned.is_none(), "{id}");
    }
    assert!(artifact_files(&e).is_empty(), "nothing downloaded");
}

#[tokio::test]
async fn pip_not_ready() {
    // Review P16-C3: pip's installed reader is not bound to the interpreter
    // pip would use.
    let e = setup();
    let plan = render(&e, &FixtureFetch::new(), &["pipby"]).await;
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap_or("")
            .contains("pip updates are not approvable yet"),
        "{:?}",
        plan.items[0].not_ready
    );
    assert!(plan.items[0].unpinned.is_none() && plan.items[0].steps.is_empty());
}

// --- Astra P15 ---

use std::sync::Mutex;

use ud_adapters::fetch::{FetchError, HttpFetch};

/// Records every request (URL and body cap) and runs `hook` before
/// answering a URL ending in `.tgz`.
struct Recording<'a> {
    inner: FixtureFetch,
    log: Mutex<Vec<(String, usize)>>,
    hook: Box<dyn Fn() + Send + Sync + 'a>,
}

impl<'a> Recording<'a> {
    fn new(inner: FixtureFetch, hook: impl Fn() + Send + Sync + 'a) -> Self {
        Recording {
            inner,
            log: Mutex::new(Vec::new()),
            hook: Box::new(hook),
        }
    }
    fn requests(&self) -> Vec<(String, usize)> {
        self.log.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl HttpFetch for Recording<'_> {
    async fn get(&self, url: &str, accept: &str, max: usize) -> Result<HttpResponse, FetchError> {
        self.log.lock().unwrap().push((url.to_owned(), max));
        if url.ends_with(".tgz") {
            (self.hook)();
        }
        self.inner.get(url, accept, max).await
    }
    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max: usize,
        admit: &ud_adapters::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        self.log.lock().unwrap().push((url.to_owned(), max));
        if url.ends_with(".tgz") {
            (self.hook)();
        }
        self.inner.get_admitted(url, accept, max, admit).await
    }
}

async fn try_render(
    e: &Env,
    fetch: &dyn HttpFetch,
    basket: &[&str],
) -> Result<RenderedPlan, RenderError> {
    let endpoints = Endpoints {
        npm: REG.into(),
        ..Endpoints::default()
    };
    let ctx = RenderContext {
        store: &e.store,
        fetch,
        endpoints: &endpoints,
        clock: &e.clock,
        env: &e.env,
        transport: &ud_adapters::transport::LocalTransport,
    };
    let basket: Vec<String> = basket.iter().map(|s| (*s).to_owned()).collect();
    render_plan(&ctx, &basket, e.rev).await
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn inputs_changed_during_download_refuse_the_plan() {
    let bytes = b"t".to_vec();
    // New evidence published while the tarball downloads.
    let e = setup();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {
        let h = e
            .store
            .begin_check(
                CheckScope::All,
                CheckOrigin::Owner,
                t0() + Duration::minutes(5),
            )
            .unwrap();
        let mut i = NewObservation::new(
            "cli",
            Axis::Installed,
            ObsState::Verified,
            t0() + Duration::minutes(5),
        );
        i.parsed_version = Some("1.0.1".into());
        e.store
            .append_observation(&h, i, ud_core::evidence::ReadingSource::Desk)
            .unwrap();
        e.store
            .finish_check(&h, t0() + Duration::minutes(5))
            .unwrap();
    });
    assert!(matches!(
        try_render(&e, &f, &["cli"]).await,
        Err(RenderError::InputsChanged)
    ));
    // A catalog edit meanwhile (the installed probe changes).
    let e = setup();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {
        let (rev, cat) = e.store.current_catalog().unwrap().unwrap();
        let mut src = cat.to_sources();
        for r in &mut src.records {
            *r = r.replace("program = \"node\"", "program = \"git\"");
        }
        let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
        e.store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    });
    assert!(matches!(
        try_render(&e, &f, &["cli"]).await,
        Err(RenderError::InputsChanged)
    ));
    // The scope changes meanwhile.
    let e = setup();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {
        let (_, cat) = e.store.current_catalog().unwrap().unwrap();
        let mut set = ScopeSet::draft_from(&cat);
        set.set("cli", false);
        let rev = e.store.scope().unwrap().rev;
        e.store.save_scope(&set, Actor::Owner, rev).unwrap();
    });
    assert!(matches!(
        try_render(&e, &f, &["cli"]).await,
        Err(RenderError::InputsChanged)
    ));
    // Nothing became current.
    assert!(e.store.plan("plan-none").unwrap().is_none());
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn evidence_aging_during_download_is_not_ready() {
    let bytes = b"t".to_vec();
    let e = setup();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {
        e.clock.advance(std::time::Duration::from_secs(25 * 3600));
    });
    let plan = try_render(&e, &f, &["cli"]).await.unwrap();
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("aged past the approval window"),
        "{:?}",
        plan.items[0].not_ready
    );
}

#[tokio::test]
async fn nothing_is_fetched_for_a_row_known_not_ready() {
    let bytes = b"t".to_vec();
    // npm missing from the fixed PATH.
    let mut e = setup();
    e.env.path = "/nonexistent".into();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {});
    let plan = try_render(&e, &f, &["cli"]).await.unwrap();
    assert!(plan.items[0].not_ready.is_some());
    assert!(f.requests().is_empty(), "{:?}", f.requests());
}

#[tokio::test]
async fn two_artifact_steps_are_not_ready_and_fetch_nothing() {
    let e = setup();
    let (rev, cat) = e.store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"cli\""))
        .unwrap();
    let mut t: toml::Table = src.records[i].parse().unwrap();
    let steps = t["update_plan"]["steps"].as_array_mut().unwrap();
    steps.push(steps[0].clone());
    src.records[i] = toml::to_string(&t).unwrap();
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let rev = e.store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let e = Env { rev, ..e };
    let bytes = b"t".to_vec();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {});
    let plan = try_render(&e, &f, &["cli"]).await.unwrap();
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("more than one update step")
    );
    assert!(f.requests().is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn downloads_use_their_documented_caps() {
    let bytes = b"t".to_vec();
    let e = setup();
    let f = Recording::new(registry(&bytes, &integrity(&bytes), TARBALL), || {});
    try_render(&e, &f, &["cli"]).await.unwrap();
    assert_eq!(
        f.requests(),
        [
            (
                format!("{REG}/demo-tool/1.1.0"),
                ud_adapters::fetch::DEFAULT_MAX_BYTES
            ),
            (TARBALL.to_owned(), ud_adapters::render::TARBALL_MAX_BYTES),
        ]
    );
    assert_eq!(ud_adapters::render::TARBALL_MAX_BYTES, 128 * 1024 * 1024);
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn version_document_must_name_the_package_and_version() {
    let e = setup();
    let bytes = b"t".to_vec();
    for (name, version) in [("other-tool", "1.1.0"), ("demo-tool", "1.1.1")] {
        let doc = serde_json::json!({
            "name": name,
            "version": version,
            "dist": { "tarball": TARBALL, "integrity": integrity(&bytes) }
        });
        let f = FixtureFetch::new()
            .with(&format!("{REG}/demo-tool/1.1.0"), 200, &doc.to_string())
            .with_response(
                TARBALL,
                HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: bytes.clone(),
                },
            );
        let plan = render(&e, &f, &["cli"]).await;
        assert!(
            plan.items[0]
                .not_ready
                .as_deref()
                .unwrap()
                .contains("names another package or version"),
            "{name}@{version}"
        );
    }
    assert!(artifact_files(&e).is_empty());
}

#[test]
fn executable_means_executable_by_this_user() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = dir.path().join("npm");
    std::fs::write(&p, "#!/bin/sh\n").unwrap();
    // Others may execute, the owner (this user) may not.
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o601)).unwrap();
    // The file was created by this process, so its owner is our user.
    let is_root = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&p).unwrap()) == 0;
    if !is_root {
        assert_eq!(
            ud_adapters::render::resolve_program("npm", &dir.path().to_string_lossy()),
            None
        );
    }
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ud_adapters::render::resolve_program("npm", &dir.path().to_string_lossy()).is_some());
}

/// The registry's version document also declares `engines`.
fn registry_with_engines(bytes: &[u8], engines: serde_json::Value) -> FixtureFetch {
    let doc = serde_json::json!({
        "name": "demo-tool",
        "version": "1.1.0",
        "dist": { "tarball": TARBALL, "integrity": integrity(bytes), "shasum": "0" },
        "engines": engines,
    });
    FixtureFetch::new()
        .with(&format!("{REG}/demo-tool/1.1.0"), 200, &doc.to_string())
        .with_response(
            TARBALL,
            HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: bytes.to_vec(),
            },
        )
}

/// `npm` becomes a script run by `env node`, and `node` reports `version`.
/// The fixed PATH loses its relative entry, which an engine check refuses.
fn node_host(e: &mut Env, version: &str) {
    e.env.path = format!("{}:/nonexistent", e.bin.display());
    let exe = |name: &str, body: &str| {
        std::fs::write(e.bin.join(name), body).unwrap();
        std::fs::set_permissions(e.bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    exe("npm", "#!/usr/bin/env node\n// npm\n");
    exe("node", &format!("#!/bin/sh\necho v{version}\n"));
}

fn artifacts(e: &Env) -> usize {
    std::fs::read_dir(e.store.artifacts_dir())
        .map(|d| d.count())
        .unwrap_or(0)
}

/// Owner decision 16: the target's Node engine is checked against the Node
/// npm runs on, before anything is downloaded.
#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn node_engine_not_satisfied_is_not_ready_and_downloads_nothing() {
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let bytes = b"tarball".to_vec();
    let fetch = registry_with_engines(
        &bytes,
        serde_json::json!({ "node": "^22.22.2 || ^24.15.0 || >=26.0.0" }),
    );
    let plan = render(&e, &fetch, &["cli"]).await;
    let it = &plan.items[0];
    let node = e.bin.join("node");
    assert_eq!(
        it.not_ready.as_deref(),
        Some(
            format!(
                "Not selectable: demo-tool@1.1.0 requires Node ^22.22.2 || ^24.15.0 || >=26.0.0; npm runs on Node 20.19.2 at {}",
                node.display()
            )
            .as_str()
        )
    );
    assert!(it.engine.is_none() && it.artifact.is_none() && it.steps.is_empty());
    assert_eq!(artifacts(&e), 0, "nothing downloaded");
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn node_engine_satisfied_is_frozen() {
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let bytes = b"tarball".to_vec();
    let fetch = registry_with_engines(
        &bytes,
        serde_json::json!({ "node": "^20.17.0 || >=22.9.0" }),
    );
    let plan = render(&e, &fetch, &["cli"]).await;
    let it = &plan.items[0];
    assert_eq!(it.not_ready, None);
    let engine = it.engine.as_ref().expect("engine frozen");
    let node = e.bin.join("node").to_string_lossy().into_owned();
    assert_eq!(engine.requirement, "^20.17.0 || >=22.9.0");
    assert_eq!(engine.node_path, node);
    assert_eq!(engine.node_version, "20.19.2");
    match &engine.probe {
        ProbeSpec::Argv { argv, .. } => assert_eq!(argv, &[node, "--version".to_owned()]),
        other => panic!("{other:?}"),
    }
    assert_eq!(artifacts(&e), 1);
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn node_engine_unreadable_or_unknown_node_is_not_ready() {
    // An unreadable requirement.
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let fetch = registry_with_engines(b"t", serde_json::json!({ "node": "lts" }));
    let plan = render(&e, &fetch, &["cli"]).await;
    let why = plan.items[0].not_ready.clone().unwrap();
    assert!(why.contains("can't confirm its Node engine"), "{why}");
    // npm that is not a script naming node (the default fixture is `sh`).
    let mut e = setup();
    e.env.path = format!("{}:/nonexistent", e.bin.display());
    let fetch = registry_with_engines(b"t", serde_json::json!({ "node": ">=14" }));
    let plan = render(&e, &fetch, &["cli"]).await;
    let why = plan.items[0].not_ready.clone().unwrap();
    assert!(why.contains("which is not the registry's node"), "{why}");
    // A non-text engines.node.
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let fetch = registry_with_engines(b"t", serde_json::json!({ "node": 20 }));
    let plan = render(&e, &fetch, &["cli"]).await;
    let why = plan.items[0].not_ready.clone().unwrap();
    assert!(why.contains("engines.node is not text"), "{why}");
    assert_eq!(artifacts(&e), 0);
}

#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn no_node_engine_needs_no_node() {
    let e = setup();
    let bytes = b"tarball".to_vec();
    let fetch = registry_with_engines(&bytes, serde_json::json!({ "npm": ">=9" }));
    let plan = render(&e, &fetch, &["cli"]).await;
    assert_eq!(plan.items[0].not_ready, None);
    assert!(plan.items[0].engine.is_none());
    // Its encoding has no `engine` key.
    let v = serde_json::to_value(&plan.items[0]).unwrap();
    assert!(v.get("engine").is_none());
}

/// Review P21-C3: only plainly readable `#!` forms name the Node.
#[test]
fn script_interpreter_reads_only_plain_forms() {
    use ud_adapters::render::script_interpreter;
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let node = bin.join("node");
    std::fs::write(&node, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let node = node.to_string_lossy().into_owned();
    // Programs named as a CRLF line or `env -S` would not read them, so
    // these lines could resolve if they were read literally.
    for odd in [
        "node\r",
        "${HOME}",
        "node\x0bextra",
        "node\x0cextra",
        "no\\de",
    ] {
        std::fs::write(bin.join(odd), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(bin.join(odd), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:/nonexistent", bin.display());
    let read = |head: &str| {
        let f = dir.path().join("npm");
        std::fs::write(&f, head).unwrap();
        script_interpreter(&f.to_string_lossy(), &path)
    };
    for ok in [
        "#!/usr/bin/env node\n// npm",
        "#!/usr/bin/env -S node\n",
        "#! /usr/bin/env node\n",
        "#!/usr/bin/env node",
        &format!("#!{node}\n"),
    ] {
        assert_eq!(read(ok), Ok(node.clone()), "{ok:?}");
    }
    for bad in [
        "#!/usr/bin/env -S -u node /synthetic/other/node\n",
        "#!/usr/bin/env -u node\n",
        "#!/usr/bin/env -i node\n",
        "#!/usr/bin/env NODE_OPTIONS=--x node\n",
        "#!/usr/bin/env -S node --flag\n",
        "#!/usr/bin/env node\r\n",
        "#!/usr/bin/env\tnode\n",
        "#!/usr/bin/env node other\n",
        &format!("#!{node} --flag\n"),
        "#!env node\n",
        "#!/usr/bin/env\n",
        "#!/usr/bin/env -S ${HOME}\n",
        "#!/usr/bin/env -S node\x0bextra\n",
        "#!/usr/bin/env node\x0cextra\n",
        "#!/usr/bin/env -S no\\de\n",
        "// not a script\n",
        &format!("#!/usr/bin/env node{}\n", " ".repeat(300)),
    ] {
        assert!(read(bad).is_err(), "{bad:?} was read");
    }
}

/// Review P21-C4: a row refused for its Node engine asks for the version
/// document only, never the tarball.
#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn node_engine_refusal_fetches_metadata_only() {
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let f = Recording::new(
        registry_with_engines(b"tarball", serde_json::json!({ "node": ">=22" })),
        || {},
    );
    let plan = try_render(&e, &f, &["cli"]).await.unwrap();
    assert!(
        plan.items[0]
            .not_ready
            .as_deref()
            .unwrap()
            .contains("requires Node >=22")
    );
    let urls: Vec<String> = f.requests().into_iter().map(|(u, _)| u).collect();
    assert_eq!(urls, [format!("{REG}/demo-tool/1.1.0")]);
}

/// Review P22-C2: `env` also searches relative and empty PATH entries,
/// which resolution skips, so an engine check refuses such a PATH.
#[tokio::test]
#[ignore = "version-1 npm rows are never ready (DESIGN 15.2.4, 15.2.9), so nothing renders; kept until decision 57 removes the version-1 executor"]
async fn node_engine_needs_an_absolute_path() {
    let mut e = setup();
    node_host(&mut e, "20.19.2");
    let fetch = registry_with_engines(b"t", serde_json::json!({ "node": ">=20" }));
    for path in [
        format!("relative/bin:{}", e.bin.display()),
        format!("{}::/usr/bin", e.bin.display()),
    ] {
        e.env.path = path;
        let plan = render(&e, &fetch, &["cli"]).await;
        let why = plan.items[0].not_ready.clone().unwrap();
        assert!(why.contains("relative or empty entry"), "{why}");
    }
    assert_eq!(artifacts(&e), 0);
}
