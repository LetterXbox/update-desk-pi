//! Shared fixtures: hand-built approved batches over synthetic tools.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::Transport;
use ud_core::clock::{Clock, TestClock};
use ud_core::plan::{
    Artifact, Destination, GuaranteeName, ObsRef, PlanItem, PlanStep, ProbeSpec, ProbeSpecs,
    RenderedPlan, StepEnv,
};
use ud_core::snapshot::{Executor, Gates, build_snapshot};
use ud_core::templates::{Parser, Stream};
use ud_exec::ExecContext;
use ud_store::{Store, new_batch_id, new_plan_id};

pub fn private_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

pub fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

/// The user this test runs as, as the identity probe will report it.
pub fn me() -> (String, i64) {
    let out = |a: &str| {
        String::from_utf8(
            std::process::Command::new("id")
                .arg(a)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned()
    };
    (out("-un"), out("-u").parse().unwrap())
}

/// A synthetic tool in `dir`: `tool` prints the version in `version-<name>`,
/// `install-<name> <v>` appends to `log-<name>` and writes the version.
pub struct Tool {
    pub dir: PathBuf,
    pub name: String,
}

impl Tool {
    pub fn new(dir: &Path, name: &str, version: &str, install_body: &str) -> Tool {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let d = dir.display();
        let write = |file: &str, body: String| {
            let p = bin.join(file);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write(
            &format!("tool-{name}"),
            format!("#!/bin/sh\ncat {d}/version-{name}\n"),
        );
        write(
            &format!("install-{name}"),
            format!(
                "#!/bin/sh\necho \"$1\" >> {d}/log-{name}\n{install_body}\necho \"$1\" > {d}/version-{name}\n"
            ),
        );
        std::fs::write(dir.join(format!("version-{name}")), format!("{version}\n")).unwrap();
        Tool {
            dir: dir.to_owned(),
            name: name.to_owned(),
        }
    }
    pub fn tool(&self) -> String {
        self.dir
            .join("bin")
            .join(format!("tool-{}", self.name))
            .to_string_lossy()
            .into_owned()
    }
    pub fn install(&self) -> String {
        self.dir
            .join("bin")
            .join(format!("install-{}", self.name))
            .to_string_lossy()
            .into_owned()
    }
    pub fn log_lines(&self) -> usize {
        std::fs::read_to_string(self.dir.join(format!("log-{}", self.name)))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
    pub fn version(&self) -> String {
        std::fs::read_to_string(self.dir.join(format!("version-{}", self.name)))
            .unwrap()
            .trim()
            .to_owned()
    }
}

pub fn env() -> StepEnv {
    StepEnv {
        path: "/usr/local/bin:/usr/bin:/bin".into(),
        lang: "C.UTF-8".into(),
        home: Some("/nonexistent-home".into()),
    }
}

pub fn probe(argv: Vec<String>) -> ProbeSpec {
    ProbeSpec::Argv {
        template: "registry_version@1".into(),
        argv,
        parser: Parser::FirstLine,
        stream: Stream::Stdout,
        env: env(),
    }
}

/// A plan item updating `tool` from `from` to `to` with `steps`.
pub fn item(record: &str, tool: &Tool, from: &str, to: &str, steps: Vec<Vec<String>>) -> PlanItem {
    let (user, uid) = me();
    let obs = |seq| {
        Some(ObsRef {
            seq,
            observed_at: t0(),
            observed_path: None,
        })
    };
    PlanItem {
        record_id: record.into(),
        name: record.into(),
        not_ready: None,
        destination: Destination {
            host_id: "demo-local".into(),
            transport: "local".into(),
            ssh_destination: None,
            ssh_user: None,
            ssh_host: None,
            ssh_port: None,
            host_key_fingerprint: None,
            identity_path: None,
            identity_fingerprint: None,
            effective_user: Some(user),
            effective_uid: Some(uid),
        },
        installed_version: Some(from.into()),
        installed_obs: obs(1),
        upstream_obs: obs(2),
        target_version: Some(to.into()),
        scheme: Some("semver".into()),
        channel: Some("latest".into()),
        guarantee: Some(GuaranteeName::EnforcedTopLevel),
        steps: steps
            .into_iter()
            .map(|argv| PlanStep {
                template: "npm_global_install@1".into(),
                resource: Some("demo-local/npm_global".into()),
                argv,
                env: env(),
            })
            .collect(),
        artifact: None,
        restart: Vec::new(),
        coordination_group: None,
        coordination_members: Vec::new(),
        parent: None,
        probes: ProbeSpecs {
            installed: Some(probe(vec![tool.tool()])),
            verify: Some(probe(vec![tool.tool()])),
        },
        probe_rev: Some(1),
        unpinned: None,
        engine: None,
        inherited: Vec::new(),
    }
}

pub fn with_artifact(mut i: PlanItem, path: &Path, bytes: &[u8]) -> PlanItem {
    use sha2::{Digest, Sha512};
    std::fs::write(path, bytes).unwrap();
    i.artifact = Some(Artifact {
        sha512: Sha512::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        path: path.to_string_lossy().into_owned(),
        size: bytes.len() as u64,
        metadata_url: "https://registry.test/x/1".into(),
        tarball_url: "https://registry.test/x/-/x-1.tgz".into(),
        integrity: "sha512-x".into(),
    });
    i
}

/// Saves a plan with `items` and approves all of them; returns the batch.
pub fn approve(store: &Store, items: Vec<PlanItem>, at: DateTime<Utc>, expiry_h: i64) -> String {
    approve_as(store, items, at, expiry_h, Executor::Desk)
}

/// [`approve`], run by `executor`.
pub fn approve_as(
    store: &Store,
    mut items: Vec<PlanItem>,
    at: DateTime<Utc>,
    expiry_h: i64,
    executor: Executor,
) -> String {
    // The evidence was observed at the approval time.
    for i in &mut items {
        for o in [&mut i.installed_obs, &mut i.upstream_obs]
            .into_iter()
            .flatten()
        {
            o.observed_at = at;
        }
    }
    let ids: Vec<String> = items.iter().map(|i| i.record_id.clone()).collect();
    let plan = RenderedPlan {
        plan_id: new_plan_id().unwrap(),
        catalog_rev: 1,
        scope_rev: 1,
        rendered_at: at,
        app_build: "0.1.0".into(),
        items,
    };
    store.save_plan(&plan).unwrap();
    let snap = build_snapshot(
        &plan,
        &ids,
        &Gates::default(),
        &new_batch_id(at).unwrap(),
        at,
        chrono::Duration::hours(expiry_h),
        executor,
    )
    .unwrap();
    store.approve(&plan.plan_id, &snap).unwrap()
}

pub fn identity(s: &str) -> String {
    s.to_owned()
}

/// A context over `transport` with fast polling and a test clock.
pub fn ctx<'a>(
    store: &'a Store,
    transport: &'a dyn Transport,
    fetch: &'a FixtureFetch,
    clock: &'a dyn Clock,
) -> ExecContext<'a> {
    ExecContext {
        store,
        transport,
        fetch,
        endpoints: Box::leak(Box::new(ud_adapters::upstream::Endpoints {
            npm: "https://registry.test".into(),
            ..Default::default()
        })),
        clock,
        redact: &identity,
        step_timeout: Duration::from_secs(60),
        probe_timeout: Duration::from_secs(10),
        lease: Duration::from_secs(30),
        poll: Duration::from_millis(10),
    }
}

pub fn clock_at(t: DateTime<Utc>) -> Arc<TestClock> {
    Arc::new(TestClock::new(t))
}

/// Opens the store, retrying briefly while another thread's fork still
/// holds an inherited copy of the instance-lock descriptor (it closes at
/// exec). Only tests reopen a store in one process.
pub fn reopen(state: &Path) -> Store {
    for _ in 0..100 {
        match Store::open(state) {
            Err(ud_store::StoreError::AlreadyRunning) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.unwrap(),
        }
    }
    panic!("the store stayed locked");
}

/// Dispatches a `ready` item's step at `t0()` under `claim`, as the
/// executor would (a single resource).
#[allow(dead_code)]
pub fn dispatch_at_t0(
    store: &Store,
    batch_id: &str,
    item_id: &str,
    claim: &str,
    resource: &str,
    step_id: &str,
) -> Result<(i64, DateTime<Utc>), ud_store::DispatchRefusal> {
    let sha = ud_core::canonical::hex(&store.load_snapshot(batch_id).unwrap().unwrap().1);
    let resources = [resource.to_owned()];
    store
        .begin_dispatch(
            &ud_store::DispatchRequest {
                batch_id,
                item_id,
                claim_id: claim,
                step_id,
                step_index: 0,
                resources: &resources,
                expected_sha: &sha,
            },
            &*clock_at(t0()),
        )
        .unwrap()
}
