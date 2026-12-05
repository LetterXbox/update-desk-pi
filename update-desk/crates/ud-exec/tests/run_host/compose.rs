// A container item's host for the run state machine's tests (PLAN Task 28
// Part B2c): the root wrapper's compose verbs as Part D2b answers them
// (`compose-status`, `compose-pull`, `compose-up`, `backup compose`,
// `restore compose`, their outcomes in the shapes `Outcome::valid`
// admits), over a synthetic compose project, through the fake host's verb
// hook. Included by `ud-exec/tests/run_compose.rs` after `fixture.rs`.
// Everything here is synthetic.

const COMPOSE_FILE: &str = "/srv/stack/compose.yaml";
/// The env inputs `compose-status` names: the sibling `.env` (absent) and
/// the service's `env_file`.
const ENV_FILES: [&str; 2] = ["/srv/stack/.env", "/srv/stack/web.env"];
/// The backed-up configuration's hash, as `backup compose` reports it;
/// `compose-pull` and `compose-up` under another are refused.
const CONFIG_SHA: &str = "cf0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd";

/// The registry digest of `demo/web:1` the click saw installed, and the
/// newer one it targets (review P225-C1: real digest shapes, distinct from
/// the image ids, as a registry's manifest digest is from Docker's image
/// id).
const BEFORE: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const TARGET: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

/// An image id of one repeated hex digit.
fn image(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

/// The repository digest Docker records for an image pulled under `digest`.
fn repo_digest(digest: &str) -> String {
    format!("docker.io/demo/web@{digest}")
}

/// One container, as `docker inspect` reads it.
#[derive(Debug, Clone)]
struct Ctr {
    id: String,
    state: String,
    started_at: String,
    restarts: u32,
    image_id: String,
    healthcheck: bool,
    health: Option<String>,
    /// Published TCP bindings: host address and port.
    ports: Vec<(String, u16)>,
}

/// One service of the project.
#[derive(Debug, Clone)]
struct Svc {
    name: String,
    reference: String,
    /// The image its reference names on the host now.
    image_id: Option<String>,
    replicas: u32,
    containers: Vec<Ctr>,
}

struct ComposeHost {
    services: Vec<Svc>,
    /// The image a `compose-pull` makes each reference name.
    pulled: String,
    /// The effective health check, and the health, of a container a
    /// `compose-up` makes (a restore's report *healthy* where they have
    /// one).
    up_healthcheck: bool,
    up_health: Option<String>,
    /// What `backup compose` kept: each service's reference and image.
    kept: BTreeMap<String, (String, String)>,
    /// `compose-status` calls so far.
    statuses: u32,
    /// Applied before the `compose-status` with this number (from 1) is
    /// read: the backup's is 1, then each verification's samples.
    on_status: BTreeMap<u32, fn(&mut ComposeHost)>,
    /// Containers made so far.
    made: u32,
    /// `backup compose` refuses with this code, naming the file.
    refuse_backup: Option<&'static str>,
    /// `restore compose` refuses with this code, changing nothing.
    refuse_restore: Option<&'static str>,
    /// The repository digests Docker records, by image id: image `a`
    /// under [`BEFORE`], image `b` (what a pull brings) under [`TARGET`].
    digests: BTreeMap<String, Vec<String>>,
    /// The card's reader reads Docker (`docker_image_digest`): after a pull
    /// or a restore it reads the digest of the image the reference names.
    reader_reads_docker: bool,
}

impl ComposeHost {
    /// The project before the run: the service `web`, `replicas`
    /// containers on image `a`, running, each with an effective health
    /// check reporting *healthy* and TCP port 8080 published on the
    /// wildcard.
    fn new(replicas: u32) -> ComposeHost {
        let mut h = ComposeHost {
            services: vec![Svc {
                name: "web".into(),
                reference: "demo/web:1".into(),
                image_id: Some(image('a')),
                replicas,
                containers: Vec::new(),
            }],
            pulled: image('b'),
            up_healthcheck: true,
            up_health: Some("healthy".into()),
            kept: BTreeMap::new(),
            statuses: 0,
            on_status: BTreeMap::new(),
            made: 0,
            refuse_backup: None,
            refuse_restore: None,
            digests: [(image('a'), BEFORE), (image('b'), TARGET)]
                .into_iter()
                .map(|(i, d)| (i, vec![repo_digest(d)]))
                .collect(),
            reader_reads_docker: true,
        };
        let made: Vec<Ctr> = (0..replicas)
            .map(|_| h.container(&image('a'), true, Some("healthy".into())))
            .collect();
        h.services[0].containers = made;
        h
    }

    /// A new container on `image_id`, running, never restarted.
    fn container(&mut self, image_id: &str, healthcheck: bool, health: Option<String>) -> Ctr {
        self.made += 1;
        let n = self.made;
        Ctr {
            id: format!("{n:02x}{}", "c".repeat(62)),
            state: "running".into(),
            started_at: format!("2026-11-01T00:00:{n:02}Z"),
            restarts: 0,
            image_id: image_id.into(),
            healthcheck,
            health: if healthcheck { health } else { None },
            ports: vec![("0.0.0.0".into(), 8080)],
        }
    }

    fn web(&mut self) -> &mut Svc {
        &mut self.services[0]
    }

    /// What a `docker_image_digest` reader reads now: the digest of the
    /// image `web`'s reference names, if the reader reads Docker.
    fn read_by_docker(&self, m: &mut Model) {
        if !self.reader_reads_docker {
            return;
        }
        let read = self.services[0]
            .image_id
            .as_ref()
            .and_then(|i| self.digests.get(i))
            .and_then(|d| d.first())
            .and_then(|d| d.rsplit_once('@'))
            .map(|(_, d)| d.to_owned());
        m.installed = read;
    }

    /// `up -d --no-deps` for `names`: a service whose containers do not
    /// all run the image its reference names, or not all run, or are not
    /// as many as configured, gets new ones, with `health`.
    fn up(&mut self, names: &[String], healthcheck: bool, health: Option<String>) {
        for i in 0..self.services.len() {
            if !names.contains(&self.services[i].name) {
                continue;
            }
            let Some(want) = self.services[i].image_id.clone() else {
                continue;
            };
            let s = &self.services[i];
            let fresh = s.containers.len() as u32 == s.replicas
                && s
                    .containers
                    .iter()
                    .all(|c| c.image_id == want && c.state == "running");
            if fresh {
                continue;
            }
            let made: Vec<Ctr> = (0..self.services[i].replicas)
                .map(|_| self.container(&want, healthcheck, health.clone()))
                .collect();
            self.services[i].containers = made;
        }
    }

    /// `compose-status`'s outcome.
    fn status(&mut self) -> serde_json::Value {
        self.statuses += 1;
        if let Some(f) = self.on_status.get(&self.statuses).copied() {
            f(self);
        }
        let mut services: Vec<serde_json::Value> = Vec::new();
        let mut sorted = self.services.clone();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        for s in sorted {
            let mut cs = s.containers.clone();
            cs.sort_by(|a, b| a.id.cmp(&b.id));
            let containers: Vec<serde_json::Value> = cs
                .iter()
                .map(|c| {
                    let mut v = json!({
                        "id": c.id,
                        "state": c.state,
                        "started_at": c.started_at,
                        "restart_count": c.restarts,
                        "image_id": c.image_id,
                        "bindings": c.ports.iter().map(|(ip, port)| json!({
                            "host_ip": ip, "host_port": port, "protocol": "tcp",
                        })).collect::<Vec<_>>(),
                    });
                    if c.healthcheck {
                        v["healthcheck"] = json!(true);
                    }
                    if let Some(h) = &c.health {
                        v["health"] = json!(h);
                    }
                    v
                })
                .collect();
            let mut v = json!({
                "name": s.name,
                "image": s.reference,
                "deploy_replicas": s.replicas,
                "containers": containers,
            });
            if let Some(id) = &s.image_id {
                v["image_id"] = json!(id);
                if let Some(d) = self.digests.get(id) {
                    v["repo_digests"] = json!(d);
                }
            }
            services.push(v);
        }
        json!({
            "verb": "compose-status",
            "complete": true,
            "compose": { "version": "2.33.1", "services": services, "env_files": ENV_FILES },
        })
    }

    /// `backup compose <key> <prev> <file> <svc>…`: the model's manifest
    /// extended with the compose kind (the paths as the model's `backup
    /// path` reported them, unchanged), each service's image kept.
    fn backup(&mut self, m: &mut Model, args: &[String]) -> serde_json::Value {
        let prev = (args[2] != "none").then(|| args[2].clone());
        if prev != m.manifest {
            return refused("backup", "manifest_changed", None, None);
        }
        if let Some(code) = self.refuse_backup {
            return refused("backup", code, None, Some(&args[3]));
        }
        let names = &args[4..];
        let mut images = Vec::new();
        for s in self.services.iter().filter(|s| names.contains(&s.name)) {
            let id = s.containers[0].image_id.clone();
            self.kept
                .insert(s.name.clone(), (s.reference.clone(), id.clone()));
            images.push(json!({ "service": s.name, "reference": s.reference, "image_id": id }));
        }
        let manifest = sha(&format!("{:?}compose", m.manifest));
        m.manifest = Some(manifest.clone());
        let paths: Vec<serde_json::Value> = m
            .paths
            .iter()
            .map(|p| json!({ "path": p, "kind": "directory", "entries": 2, "size": 10 }))
            .collect();
        json!({
            "verb": "backup",
            "complete": true,
            "backup": {
                "manifest_sha256": manifest,
                "packages": m.covered.values().collect::<Vec<_>>(),
                "paths": paths,
                "compose": {
                    "file": args[3],
                    "config_sha256": CONFIG_SHA,
                    "env_files": ENV_FILES,
                    "images": images,
                },
            },
        })
    }

    /// `restore compose <key> <manifest>`: each kept image back under its
    /// reference, the kept services up on it, the version before the run
    /// read again.
    fn restore(&mut self, m: &mut Model, args: &[String]) -> serde_json::Value {
        if Some(&args[2]) != m.manifest.as_ref() {
            return refused("restore", "manifest_changed", None, None);
        }
        if let Some(code) = self.refuse_restore {
            return refused("restore", code, None, None);
        }
        let names: Vec<String> = self.kept.keys().cloned().collect();
        for (name, (_, id)) in self.kept.clone() {
            if let Some(s) = self.services.iter_mut().find(|s| s.name == name) {
                s.image_id = Some(id);
            }
        }
        let hc = self.up_healthcheck;
        self.up(&names, hc, Some("healthy".into()));
        self.read_by_docker(m);
        json!({ "verb": "restore", "complete": true, "changed": true, "services": names })
    }
}

/// The fake host's verb hook for `host`'s compose verbs.
fn compose_hook(host: Arc<Mutex<ComposeHost>>) -> Box<VerbHook> {
    Box::new(move |m: &mut Model, verb: &str, args: &[String]| {
        let mut h = host.lock().unwrap();
        match verb {
            "compose-status" => Some(h.status()),
            "compose-pull" | "compose-up" => {
                if args[1] != CONFIG_SHA {
                    return Some(refused(verb, "compose_config_changed", None, None));
                }
                let names = args[2..].to_vec();
                if verb == "compose-pull" {
                    let pulled = h.pulled.clone();
                    for s in h.services.iter_mut().filter(|s| names.contains(&s.name)) {
                        s.image_id = Some(pulled.clone());
                    }
                    h.read_by_docker(m);
                } else {
                    let (hc, health) = (h.up_healthcheck, h.up_health.clone());
                    h.up(&names, hc, health);
                }
                Some(json!({ "verb": verb, "complete": true, "changed": true }))
            }
            "backup" if args.first().is_some_and(|a| a == "compose") => Some(h.backup(m, args)),
            "restore" if args.first().is_some_and(|a| a == "compose") => Some(h.restore(m, args)),
            _ => None,
        }
    })
}

/// A version-2 container card for `demo/web:1`'s service `web` of
/// [`COMPOSE_FILE`] on `demo-remote`, as the checker accepts one
/// (`container_registry` under `docker_digest`, a `docker_image_digest`
/// reader), under record id `demo-agent`.
fn container_card() -> String {
    let sections: serde_json::Map<String, serde_json::Value> = serde_json::from_value(json!({
        "installed": { "template": "docker_image_digest", "image": "demo/web" },
        "upstream": {
            "adapter": "container_registry", "image": "demo/web", "tag": "1",
            "scheme": "docker_digest", "channel": "stable",
        },
        "update": { "kind": "container", "compose_file": COMPOSE_FILE, "services": ["web"] },
        "health": {},
        "backup": {},
    }))
    .unwrap();
    ud_core::checker::assistant_card("demo-agent", "demo-web", "demo-remote", &sections, None, &[], t(0))
        .unwrap()
}

/// The click fixture with `demo-agent` a container item: its installed and
/// upstream observations the registry digests [`BEFORE`] and [`TARGET`].
fn container_click_fixture() -> ClickFixture {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (dir, store) = open_with_catalog();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.records
        .push(v2_card("demo-daemon", "demo-local", "demo-daemon"));
    src.records.push(container_card());
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let catalog_rev = store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            scope_rev,
        )
        .unwrap();
    store.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
    store
        .record_host_enrolment(&click_local_enrolment(0))
        .unwrap();
    store
        .record_host_enrolment(&click_remote_enrolment(0))
        .unwrap();
    let mut obs = [(0, 0); 2];
    for (n, (rec, from, to)) in [
        ("demo-daemon", "3.4.0", "3.5.0"),
        ("demo-agent", BEFORE, TARGET),
    ]
    .into_iter()
    .enumerate()
    {
        let run = card_run(
            &store,
            rec,
            Some(1),
            read(from),
            fetched(to),
            ud_core::checker::Verdict::Accepted,
            t(2),
        );
        let run = store.card_check(run).unwrap().unwrap();
        obs[n] = (run.installed_obs.unwrap(), run.upstream_obs.unwrap());
    }
    ClickFixture {
        dir,
        store,
        obs,
        catalog_rev,
    }
}

/// Item `i2` a container item: the card's service `web`, `replicas`
/// containers, no unit and no `http` check, clicked from [`BEFORE`] to
/// [`TARGET`], on a host whose wrapper answers the compose verbs.
fn container_fx(replicas: u32) -> (Fx, Arc<Mutex<ComposeHost>>) {
    let mut fx = fx_with(container_click_fixture());
    assert!(matches!(fx.sections.update, Update::Container { .. }));
    let i2 = &mut fx.items[1];
    i2.installed.version = BEFORE.into();
    i2.upstream.version = TARGET.into();
    i2.target_version = TARGET.into();
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some(BEFORE.into());
        m.before = BEFORE.into();
    }
    let host = Arc::new(Mutex::new(ComposeHost::new(replicas)));
    fx.model.lock().unwrap().verb_hook = Some(compose_hook(host.clone()));
    (fx, host)
}

/// Clicks both items of [`container_fx`] as batch `pb-1`, then claims and
/// starts `i2`, as [`Fx::start`] does for the apt fixture.
fn start_container(fx: &Fx) {
    let s = ud_core::click::ClickSnapshot {
        batch_id: "pb-1".into(),
        click_id: "click-pb-1".into(),
        created_at: t(10),
        items: fx.items.clone(),
    };
    fx.store().insert_click_snapshot(&s).unwrap();
    assert_eq!(
        fx.store()
            .claim_run("pb-1", "i2", RUN, &[], &*fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        fx.store()
            .start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
}

/// Pi's update of a container item: `compose-pull` and, unless `pull_only`,
/// `compose-up`, both naming the configuration hash the desk gave it in the
/// step's brief. Its fix attempts change nothing.
#[derive(Default)]
struct ComposeDriver {
    pull_only: bool,
    /// Instead of the compose verbs, one account command that writes the
    /// target digest into the file the card's reader reads, Docker left
    /// as it was (review P225-C1).
    forge: Option<String>,
    /// The hash each step's brief gave.
    briefs: Vec<Option<String>>,
    answers: Vec<ToolAnswer>,
}

#[async_trait::async_trait]
impl UpdateDriver for ComposeDriver {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        self.briefs.push(brief.compose_config.map(str::to_owned));
        if let Some(path) = &self.forge {
            let a = tools
                .host_run("f1", &format!("printf '%s\\n' {TARGET} > {path}"))
                .await?;
            self.answers.push(a);
            return Ok(DriverReport {
                outcome: "updated".into(),
                summary: "the version file names the target".into(),
            });
        }
        let hash = brief.compose_config.unwrap_or_default().to_owned();
        let services = vec!["web".to_owned()];
        let a = tools
            .root(
                "c1",
                Verb::ComposePull {
                    file: COMPOSE_FILE.into(),
                    config_sha256: hash.clone(),
                    services: services.clone(),
                },
                None,
            )
            .await?;
        self.answers.push(a);
        if !self.pull_only {
            let a = tools
                .root(
                    "c2",
                    Verb::ComposeUp {
                        file: COMPOSE_FILE.into(),
                        config_sha256: hash,
                        services,
                    },
                    None,
                )
                .await?;
            self.answers.push(a);
        }
        Ok(DriverReport {
            outcome: "updated".into(),
            summary: "pulled and recreated web".into(),
        })
    }

    async fn fix(
        &mut self,
        _tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        _failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        self.briefs.push(brief.compose_config.map(str::to_owned));
        Ok(DriverReport::default())
    }
}

/// The verification records of the run: whether each passed, and its
/// failures.
fn verifications(fx: &Fx) -> Vec<(bool, Vec<String>)> {
    fx.steps()
        .into_iter()
        .filter(|(k, _)| k == "verify")
        .map(|(_, v)| {
            (
                v["passed"].as_bool().unwrap(),
                v["failures"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f.as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect()
}
