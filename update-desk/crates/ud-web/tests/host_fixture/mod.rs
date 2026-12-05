//! A fake host for Review, approval and Batches end to end (PLAN Tasks
//! 12, 20): it answers probes and npm installs, artifacts come from a
//! fixture registry, and `npm` on the fixed PATH is a placeholder file.
#![allow(dead_code)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde_json::json;
use sha2::{Digest, Sha512};
use ud_adapters::fetch::{FixtureFetch, HttpResponse};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState};
use ud_core::templates::ProbeRegistry;
use ud_core::version::Release;
use ud_store::{Actor, CheckScope, HostIdentity, ScopeSet};

use crate::common::*;

pub const REG: &str = "https://registry.invalid";

pub fn record(id: &str, program: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"Tool {id}\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"registry_version\"\nprogram = \"{program}\"\n\n[upstream]\nadapter = \"npm_registry\"\npackage = \"tool-{id}\"\nscheme = \"semver\"\nchannel = \"latest\"\n\n[update_plan]\nrestart = []\nsteps = [{{ template = \"npm_global_install\", package = \"tool-{id}\" }}]\n"
    )
}

/// How the fake host answers an install of a given artifact.
#[derive(Clone, Copy)]
pub enum Install {
    /// Exit 0 and the program reports the new version.
    Works,
    /// Exit 0 but nothing changes.
    NoChange,
    /// The connection drops; the outcome is unknown.
    Lost,
}

pub struct Host {
    /// program -> version it reports
    pub versions: Mutex<HashMap<String, String>>,
    /// artifact sha512 -> (program, new version, behaviour)
    pub installs: Mutex<HashMap<String, (String, String, Install)>>,
    pub pgrep_exit: Mutex<i32>,
}

pub struct Fixture {
    pub app: App,
    pub c: reqwest::Client,
    pub csrf: String,
    pub host: Arc<Host>,
    pub _bin: tempfile::TempDir,
}

pub fn tarball(id: &str) -> Vec<u8> {
    format!("tarball of tool-{id}").into_bytes()
}

pub fn sha512_hex(b: &[u8]) -> String {
    Sha512::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

pub async fn fixture(behaviour: &[(&str, &str, Install)]) -> Fixture {
    fixture_with(behaviour, None).await
}

/// [`fixture`], with Pi launched as `assistant`.
pub async fn fixture_with(
    behaviour: &[(&str, &str, Install)],
    assistant: Option<ud_web::AssistantLaunch>,
) -> Fixture {
    let bin = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let npm = bin.path().join("npm");
    std::fs::write(&npm, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let host = Arc::new(Host {
        versions: Mutex::new(HashMap::new()),
        installs: Mutex::new(HashMap::new()),
        pgrep_exit: Mutex::new(1),
    });
    let mut fetch = FixtureFetch::new();
    for (id, program, how) in behaviour {
        host.versions
            .lock()
            .unwrap()
            .insert((*program).into(), "1.0.0".into());
        let bytes = tarball(id);
        host.installs.lock().unwrap().insert(
            sha512_hex(&bytes),
            ((*program).into(), "1.1.0".into(), *how),
        );
        let url = format!("{REG}/tool-{id}/-/tool-{id}-1.1.0.tgz");
        let doc = json!({
            "name": format!("tool-{id}"),
            "version": "1.1.0",
            "dist": {
                "tarball": url,
                "integrity": format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&bytes))),
            }
        });
        fetch = fetch
            .with(&format!("{REG}/tool-{id}/1.1.0"), 200, &doc.to_string())
            .with_response(
                &url,
                HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: bytes,
                },
            );
    }
    let h = host.clone();
    let transport = FakeTransport::new(move |_, argv| {
        let ok = |s: &str, code: i32| {
            Ok(CmdOutput {
                code: Some(code),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        match argv[0].as_str() {
            "id" if argv[1] == "-un" => ok("deploy\n", 0),
            "id" => ok("1000\n", 0),
            "pgrep" => ok("", *h.pgrep_exit.lock().unwrap()),
            p if p.ends_with("/npm") && argv[1] == "install" => {
                let path = &argv[3];
                let sha = std::path::Path::new(path)
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let (program, version, how) = h.installs.lock().unwrap()[&sha].clone();
                match how {
                    Install::Works => {
                        h.versions.lock().unwrap().insert(program, version);
                        ok("added 1 package\n", 0)
                    }
                    Install::NoChange => ok("up to date\n", 0),
                    Install::Lost => Err(TransportError::Connect("connection lost".into())),
                }
            }
            program => match h.versions.lock().unwrap().get(program) {
                // Each program's own version output.
                Some(v) if program == "git" => ok(&format!("git version {v}\n"), 0),
                Some(v) => ok(&format!("v{v}\n"), 0),
                None => Err(TransportError::NotFound),
            },
        }
    });
    let app = start(Options {
        catalog: false,
        transport: Some(Arc::new(transport)),
        fetch: Some(Arc::new(fetch)),
        env: Some(FixedEnv {
            path: bin.path().to_string_lossy().into_owned(),
            lang: "C.UTF-8".into(),
            home: Some("/home/deploy".into()),
        }),
        assistant,
        ..Options::default()
    })
    .await;
    // Catalog, scope, identity and fresh published evidence.
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
            records: behaviour.iter().map(|(id, p, _)| record(id, p)).collect(),
        },
        &ProbeRegistry::builtin(),
    )
    .unwrap();
    let s = &app.store;
    s.save_catalog(&cat, Actor::Owner, 0).unwrap();
    s.save_scope(&ScopeSet::draft_from(&cat), Actor::Owner, 0)
        .unwrap();
    s.set_host_identity(
        "demo-local",
        &HostIdentity {
            user_name: "deploy".into(),
            uid: 1000,
            quoting_ok: true,
            observed_at: t0(),
        },
    )
    .unwrap();
    let h = s
        .begin_check(CheckScope::All, CheckOrigin::Owner, t0())
        .unwrap();
    for (id, _, _) in behaviour {
        let mut i = NewObservation::new(id, Axis::Installed, ObsState::Verified, t0());
        i.parsed_version = Some("1.0.0".into());
        s.append_observation(&h, i, ud_core::evidence::ReadingSource::Desk)
            .unwrap();
        let mut u = NewObservation::new(id, Axis::Upstream, ObsState::Fetched, t0());
        u.releases = ["1.0.0", "1.1.0"]
            .iter()
            .map(|v| {
                let mut r = Release::new(v);
                if *v == "1.1.0" {
                    r.tags.push("latest".into());
                }
                r
            })
            .collect();
        s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
            .unwrap();
    }
    s.finish_check(&h, t0()).unwrap();
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let csrf = csrf_of(&html);
    Fixture {
        app,
        c,
        csrf,
        host,
        _bin: bin,
    }
}

pub async fn review(f: &Fixture, records: &[&str]) -> String {
    let (s, v) = api(
        &f.app,
        &f.c,
        &f.csrf,
        "/api/review",
        json!({ "records": records, "expected_rev": catalog_rev(&f.app) }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    v["plan_id"].as_str().unwrap().to_owned()
}

/// A plan for `record` as render made it before version-1 npm updates
/// stopped being approvable: ready, with its one
/// `npm_global_install` step, saved under a new id.
#[allow(dead_code)]
pub async fn plan_rendered_before(f: &Fixture, record: &str) -> ud_core::plan::RenderedPlan {
    let rendered = review(f, &[record]).await;
    let mut plan = f.app.store.plan(&rendered).unwrap().unwrap().plan;
    plan.plan_id = ud_store::new_plan_id().unwrap();
    let it = &mut plan.items[0];
    it.not_ready = None;
    it.steps = vec![ud_core::plan::PlanStep {
        template: "npm_global_install@1".into(),
        resource: Some("demo-local/npm_global".into()),
        argv: vec![
            "/usr/bin/npm".into(),
            "install".into(),
            "--global".into(),
            "/var/lib/update-desk/artifacts/demo.tgz".into(),
        ],
        env: ud_core::plan::StepEnv {
            path: "/usr/bin:/bin".into(),
            lang: "C.UTF-8".into(),
            home: Some("/home/deploy".into()),
        },
    }];
    f.app.store.save_plan(&plan).unwrap();
    plan
}

/// A batch of `record` approved before version-1 npm updates stopped
/// being approvable: [`plan_rendered_before`] approved in the store, run by
/// `executor`.
#[allow(dead_code)]
pub async fn approved_before(
    f: &Fixture,
    record: &str,
    executor: ud_core::snapshot::Executor,
) -> String {
    use ud_core::clock::Clock;
    let plan = plan_rendered_before(f, record).await;
    let now = f.app.clock.now_utc();
    let batch_id = ud_store::new_batch_id(now).unwrap();
    let snap = ud_core::snapshot::build_snapshot(
        &plan,
        &[record.to_owned()],
        &ud_core::snapshot::Gates::default(),
        &batch_id,
        now,
        chrono::Duration::hours(24),
        executor,
    )
    .unwrap();
    f.app.store.approve(&plan.plan_id, &snap).unwrap()
}

pub async fn approve(f: &Fixture, plan: &str, selected: &[&str]) -> (u16, serde_json::Value) {
    api(
        &f.app,
        &f.c,
        &f.csrf,
        &format!("/api/review/{plan}/approve"),
        json!({ "selected": selected, "expiry_hours": 24 }),
    )
    .await
}

pub async fn wait_batch(f: &Fixture, batch: &str) -> String {
    for _ in 0..300 {
        let s = f.app.store.batch_state(batch).unwrap().unwrap();
        if !matches!(s.as_str(), "approved" | "running") {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("batch {batch} did not finish");
}
