// The run state machine's fake host and fixture (PLAN Task 28 Parts B
// and C): included with `include!` by `ud-exec/tests/run.rs` and
// `ud-assistant/tests/pi_update.rs`, each of which declares
// `store_common` and imports what this file names. Everything here is
// synthetic.

const KEY: [u8; 32] = [7; 32];
const RUN: &str = "0123456789abcdef0123456789abcdef";
const LOCK_REMOTE: &str = "demo-remote/machine";
/// A saved secret of the tests (synthetic).
const SECRET: &str = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";

// ---------------------------------------------------------------------------
// The fake host.

/// What the fake host is, and what it saw.
struct Model {
    /// What the card's reader reads.
    installed: Option<String>,
    /// The login each read of the installed version was given.
    installed_logins: Vec<HostSpec>,
    /// Each command's login account and argv, in order.
    sent_as: Vec<(String, Vec<String>)>,
    /// On the first command as this account whose argv holds this
    /// argument, the host's recorded machine id stops being current, as a
    /// probe's failed re-check leaves it (through `store_path`); the
    /// command's index in `sent_as` is kept in `invalidated_at`.
    invalidate_on: Option<(String, String)>,
    /// How many such commands pass first, the binding still current.
    invalidate_skip: usize,
    invalidated_at: Option<usize>,
    /// Once the machine id stopped being current that way, the first
    /// health fetch makes it current again.
    current_again_on_http: bool,
    passwd: std::collections::BTreeMap<String, u32>,
    npm_registry: String,
    /// The registry's version document; `None`: the requested version's
    /// own, with no `bin`.
    npm_document: Option<String>,
    /// Each version document's address asked for.
    npm_documents: Vec<String>,
    npm_document_code: i32,
    reported_uid: Option<u32>,
    /// What the host's `/etc/machine-id` holds; `None`: it cannot be read.
    machine_id: Option<String>,
    /// dpkg's packages and versions.
    debs: BTreeMap<String, String>,
    /// The health unit's active and sub state, and its TCP ports.
    unit: (String, String),
    /// The manager's job on the unit, as its status reports it (review
    /// P330-2); empty for none; `None`: the report leaves it out.
    unit_job: Option<String>,
    /// Every unit the manager has a job on, as a status reports it (review
    /// P331-1); `None`: the report leaves it out.
    manager_jobs: Option<Vec<String>>,
    /// The walked units a hung unit action recorded before it was
    /// submitted (review P331-1); empty: its target alone. `None`: it
    /// recorded none.
    hang_job_units: Option<Vec<String>>,
    listen: Vec<u16>,
    /// The `http` health URL's answer.
    http: Option<(u16, String)>,
    /// The URL answers a redirect once the item is no longer at the
    /// version before the run.
    redirect_when_changed: bool,
    http_calls: Vec<(String, u16, String)>,
    /// The run's backup on the host: its manifest, packages and paths.
    manifest: Option<String>,
    /// The item key the backup is kept under: a backup for another item
    /// starts that item's own (PLAN Task 28 Part C: two items of one host
    /// in a batch).
    manifest_key: Option<String>,
    covered: BTreeMap<String, serde_json::Value>,
    paths: Vec<String>,
    /// A `backup` naming one of these is refused with that code.
    refuse_backup: BTreeMap<String, &'static str>,
    /// A verb named here is refused in its unit with that code, changing
    /// nothing (PLAN Task 28 review P215-C4: a removal or reboot refusal).
    refuse_verbs: BTreeMap<String, &'static str>,
    /// `restore apt` and `restore path` refuse with these codes.
    restore_apt_refusal: Option<&'static str>,
    restore_path_refusal: Option<(&'static str, &'static str)>,
    /// `service start` fails.
    start_fails: bool,
    restart_refused: Option<(&'static str, &'static str, Option<&'static str>)>,
    /// `service restart` fails, and nothing else of `service` (review
    /// P318-C1).
    restart_fails: bool,
    /// `host-facts` cannot run `dpkg --audit` (review P320-C7).
    audit_fails: bool,
    /// So many `service status` reads are refused `unit_query_failed`
    /// first (review P320's verification retries).
    status_refusals: u32,
    /// The code and detail those refusals carry (review P321-C6).
    status_refusal: (&'static str, Option<&'static str>),
    /// Every wrapper verb, `name args…`, in order.
    verbs: Vec<String>,
    /// Review P328: each guarded verb sent, with the vector it carried.
    vectors: Vec<(String, ud_root_proto::message::Vector)>,
    /// Every installed package's; `None`, a wrapper that records none.
    architecture: Option<String>,
    /// Review P329-8: each `restore apt` sent, with its expected effect
    /// set's length (`None`: it carried none).
    restore_effects: Vec<Option<usize>>,
    /// Review P328: dpkg's status of the item's package as `deb-installed`
    /// reports it, instead of `ii ` (a half-configured package, say).
    status_override: Option<String>,
    /// Every account command, in order.
    host_commands: Vec<String>,
    requests: BTreeMap<String, (State, Option<serde_json::Value>, bool)>,
    /// Requests an `act` claimed and no `go` has started yet (review
    /// P229): the claimed `act` and its claim nonce.
    claims: BTreeMap<String, (ud_root_proto::Act, String)>,
    cmds: BTreeMap<String, (i32, String)>,
    /// Applied to each account command: its exit status and output (`-1`:
    /// it never ends, and stopping it does not stop it).
    on_host: Box<OnHost>,
    clock: Arc<TestClock>,
    /// The version the click saw, which a restore puts back.
    before: String,
    /// Files under root paths, by path, and their copies a `backup path`
    /// kept: a `restore path` replaces each covered path whole (review
    /// P205-C1).
    files: BTreeMap<String, String>,
    saved: BTreeMap<String, String>,
    /// Account commands the desk's stop reached (code `-2` runs until it
    /// does).
    stopped_cmds: BTreeSet<String>,
    /// A `backup` naming this package moves the desk's clock this far.
    slow_backup: Option<(String, Duration)>,
    /// A `backup` naming this package reports its commit unconfirmed; a
    /// `status` without output (the desk's reconciliation) confirms it.
    unconfirm_backup: Option<String>,
    unconfirmed_requests: BTreeSet<String>,
    /// Each `service status` moves the desk's clock this far.
    status_delay: Option<Duration>,
    /// Each health fetch moves the desk's clock this far.
    http_delay: Option<Duration>,
    /// `discard-replaced` refuses with this code, naming this path.
    discard_refusal: Option<(&'static str, &'static str)>,
    /// The store's file, through which the owner's Stop is written: on the
    /// first health fetch, or on the inventory read with this number.
    store_path: Option<std::path::PathBuf>,
    /// Each approved `command` check the account ran, bounded by
    /// `timeout`, and the exit it answers.
    command_checks: Vec<Vec<String>>,
    command_exit: i32,
    stop_on_http: bool,
    stop_on_inventory: Option<u32>,
    inventories: u32,
    inventory_hook: Option<Box<InventoryHook>>,
    /// Wrapper verbs that run until the desk's `cancel`: each `status`
    /// reads *running* and moves the desk's clock 2 minutes; `cancel`
    /// stops them (review P207-C1).
    hang_verbs: BTreeSet<String>,
    /// Polls of a hanging verb or account command (code `-2`) leave the
    /// clock alone, so it runs until the test moves the clock.
    hang_keeps_clock: bool,
    /// A user-level health unit's active and sub state (PLAN Task 28 Part
    /// B2), and every `systemctl --user` call, `args…`.
    user_unit: (String, String),
    user_systemctl: Vec<String>,
    /// How many `systemctl --user start` calls succeed before the rest
    /// fail; `None`: every one succeeds.
    user_starts_ok: Option<usize>,
    /// Audit A-M6: what `ss -Htlnp` answers as the account, each pid's
    /// `/proc/<pid>/cgroup`, and how many `ss` reads the desk made.
    user_ss: String,
    user_cgroups: BTreeMap<u32, String>,
    user_ss_reads: usize,
    /// Review P271-C1: the `/proc/<pid>/cgroup` reads asked, in order; and
    /// the owner's Stop stored (through `store_path`) while `ss` runs, or
    /// while the cgroup read with this number (from 1) runs.
    user_cgroup_reads: Vec<u32>,
    /// Review P272-C1: the exit status `ss` answers with (0 by default).
    user_ss_code: i32,
    stop_on_ss: bool,
    stop_on_cgroup_read: Option<usize>,
    /// The installed account helper's SHA-256, as its check reads it;
    /// `None`: not installed.
    helper_sha: Option<String>,
    /// The owner's Stop is stored while the helper's release is checked
    /// (review P219-C7), through `store_path`.
    stop_on_helper_check: bool,
    /// Answers a wrapper verb before the model does, when it gives an
    /// outcome (PLAN Task 28 Part B2c: a container host's compose verbs,
    /// `run_host/compose.rs`).
    verb_hook: Option<Box<VerbHook>>,
    /// What the transport has noted (P329's ruling (a), the follow-up),
    /// handed over when the desk asks.
    transport_events: Vec<ud_adapters::transport::TransportEvent>,
    /// The card's reader reads this file of `files` instead of `installed`
    /// (a `file_version` reader of a file the item's account can write:
    /// PLAN Task 28 review P225-C1).
    installed_file: Option<String>,
    /// Replaces the wrapper's sealed answer to a message on its way back,
    /// with an exit status, as a shell function in the dedicated account's
    /// login could (review P226-C1): given the message and the sealed
    /// line; `None` leaves it as it is.
    forge: Option<Box<Forge>>,
    /// What the account's reads of the installed version return instead
    /// of `installed`, as a shell function in its login could make them
    /// (review P226); the wrapper's `deb-installed` still reads the host
    /// as it is.
    forged_read: Option<Option<String>>,
    /// Review P238-C2: the account's reads of the installed version fail
    /// with this error instead (a reader denied its file, say).
    account_read_error: Option<String>,
    /// Sees each message before the wrapper does, as a function in the
    /// dedicated account's login can (review P228-C1): `Some` withholds
    /// it from the wrapper and answers with that exit status and output
    /// instead; `None` passes it on.
    intercept: Option<Box<Intercept>>,
    /// `path-read` refuses with this code, naming this path, as the
    /// wrapper refuses a mount inside the tree, a FIFO or a bound.
    read_refusal: Option<(&'static str, String)>,
    /// PLAN Task 28 Part B2d, second slice: `file-read` refuses with this
    /// code, naming this path, as the wrapper refuses a FUSE or network
    /// mount, a link or another account's file.
    file_read_refusal: Option<(&'static str, String)>,
    /// Review P235-C1: each finished request's unit exit status, as the
    /// wrapper's step leaves it (0 finished, 1 refused, as `performed`
    /// gives them), and a verb whose step exits with this status instead,
    /// after writing its outcome (its outcome's directory sync failing, say:
    /// the wrapper's `silent_status`).
    exits: BTreeMap<String, String>,
    abnormal_exit: Option<(String, String)>,
    /// Review P236: a verb whose request reads *interrupted* once it has
    /// run (its state reverted to *started* by a crash before
    /// `record-result`'s directory sync landed, its unit gone). The
    /// outcome its step wrote survives, as the real wrapper's can (review
    /// P237's note): `status` still serves it.
    interrupted_verb: Option<String>,
    /// Each `act` the wrapper got, its verb and the login it came through
    /// (its SSH user; none for a local host).
    wrapper_logins: Vec<(String, Option<String>)>,
}

type VerbHook = dyn Fn(&mut Model, &str, &[String]) -> Option<serde_json::Value> + Send + Sync;
type InventoryHook = dyn Fn(&mut Model, u32) -> Option<BTreeMap<String, String>> + Send + Sync;
type Forge =
    dyn Fn(&mut Model, &ud_root_proto::Message, &str) -> Option<(i32, String)> + Send + Sync;
type Intercept =
    dyn Fn(&mut Model, &ud_root_proto::Message, &[u8]) -> Option<(i32, String)> + Send + Sync;

/// The wrapper's sealed refusal of the message in `frame`.
fn sealed_refusal_line(frame: &[u8], code: ud_root_proto::Refusal) -> String {
    let a = Answer {
        wrapper: ud_root_proto::WrapperId {
            version: "1.0.0".into(),
            sha256: None,
        },
        test_hooks: false,
        accounts: None,
        separation: None,
        reply: None,
        refused: Some(ud_root_proto::Refused { code, detail: None }),
    };
    String::from_utf8(ud_root_proto::seal::seal_for(frame, &KEY, &a).unwrap()).unwrap()
}

/// The claim nonce the fake wrapper gives request `id` (review P229): 32
/// hex digits that are not the id.
fn claim_nonce(id: &str) -> String {
    id.chars()
        .rev()
        .map(|c| if c == 'e' { 'f' } else { 'e' })
        .collect()
}

/// `line`, a sealed answer, with its body changed by `change` and its
/// HMAC kept: what an account that cannot make a reply key can do.
fn rewritten(line: &str, change: impl FnOnce(&mut serde_json::Value)) -> String {
    let (head, body) = line.split_at(ud_root_proto::REPLY_PROTOCOL.len() + 66);
    let mut v: serde_json::Value = serde_json::from_str(body).unwrap();
    change(&mut v);
    let forged = format!("{head}{}", serde_json::to_string(&v).unwrap());
    assert_ne!(forged, line, "the forgery changed nothing");
    forged
}

/// The owner's Stop, stored on every running run, as the page will.
fn store_stop(path: &std::path::Path) {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute(
        "UPDATE item_runs SET stop_requested_at = '2026-10-22T10:00:30.000000Z'
         WHERE state = 'running' AND stop_requested_at IS NULL",
        [],
    )
    .unwrap();
}

fn machine_not_current(path: &std::path::Path) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE host_machine_current SET current = 0 WHERE host_id = 'demo-remote'",
            [],
        )
        .unwrap();
}

fn machine_current(path: &std::path::Path) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE host_machine_current SET current = 1 WHERE host_id = 'demo-remote'",
            [],
        )
        .unwrap();
}

type OnHost = dyn Fn(&mut Model, &str) -> (i32, String) + Send + Sync;
type Shared = Arc<Mutex<Model>>;

fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn out(code: i32, stdout: &str) -> Result<CmdOutput, TransportError> {
    Ok(CmdOutput {
        code: Some(code),
        stdout: stdout.into(),
        stderr: String::new(),
        program_path: None,
    })
}

fn refused(
    verb: &str,
    code: &str,
    package: Option<&str>,
    detail: Option<&str>,
) -> serde_json::Value {
    let mut o = json!({
        "verb": verb,
        "complete": true,
        "refused": { "code": code },
    });
    if let Some(d) = detail {
        o["refused"]["detail"] = json!(d);
    }
    if let Some(p) = package {
        o["package"] = json!(p);
    }
    o
}

fn restart_checked(
    unit: &str,
    refusal: Option<(&'static str, &'static str, Option<&'static str>)>,
) -> serde_json::Value {
    let verdict = if refusal.is_some() { "refused" } else { "allowed" };
    let mut o = json!({ "verb": "service", "complete": true,
        "restart": { "unit": unit, "verdict": verdict } });
    if let Some((code, unit, load)) = refusal {
        o["restart"]["refusal"] = json!({ "code": code, "unit": unit });
        if let Some(l) = load {
            o["restart"]["refusal"]["load"] = json!(l);
        }
    }
    o
}

impl Model {
    /// A package's state as the fake's dpkg holds it: the item's package as
    /// the fake installed it, a dependency as `debs` has it.
    fn deb_state(&self, p: &str) -> Option<String> {
        match self.debs.get(p) {
            Some(v)
                if p != "demo-agent" && (p.starts_with("libdemo-dep") || p.starts_with("sys-")) =>
            {
                Some(v.clone())
            }
            _ => self.installed.clone(),
        }
    }

    /// Review P328: a package's state for the comparison vector: the item's
    /// package as the fake installed it, any other as `debs` holds it (as
    /// the backup recorded it), absent if not there.
    fn vector_state(&self, p: &str) -> Option<String> {
        if p == "demo-agent" {
            self.installed.clone()
        } else {
            self.debs.get(p).cloned()
        }
    }

    fn act(
        &mut self,
        verb: &str,
        args: &[String],
        effects: Option<&[Effect]>,
        vector: Option<&ud_root_proto::message::Vector>,
    ) -> serde_json::Value {
        self.verbs.push(format!("{verb} {}", args.join(" ")));
        if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
            self.restore_effects.push(effects.map(<[Effect]>::len));
        }
        if let Some(code) = self.refuse_verbs.get(verb) {
            return refused(verb, code, args.first().map(String::as_str), None);
        }
        if let Some(hook) = self.verb_hook.take() {
            let o = hook(self, verb, args);
            self.verb_hook = Some(hook);
            if let Some(o) = o {
                return o;
            }
        }
        // Review P328: the comparison vector, as the wrapper checks it under
        // dpkg's frontend lock before the mutation: a package not at its
        // state is `host_changed`, nothing done.
        if let Some(v) = vector {
            self.vectors
                .push((format!("{verb} {}", args.join(" ")), v.clone()));
            if let Some(e) = v
                .all()
                .into_iter()
                .find(|e| {
                    self.vector_state(&e.package) != e.version
                        || e.architecture
                            .as_ref()
                            .is_some_and(|a| Some(a) != self.architecture.as_ref())
                })
            {
                return refused(verb, "host_changed", Some(&e.package), None);
            }
        }
        match verb {
            "backup" => {
                if self.manifest_key.as_deref() != Some(args[1].as_str()) {
                    if self.manifest_key.is_some() {
                        self.manifest = None;
                        self.covered.clear();
                        self.paths.clear();
                        self.saved.clear();
                    }
                    self.manifest_key = Some(args[1].clone());
                }
                let prev = (args[2] != "none").then(|| args[2].clone());
                if prev != self.manifest {
                    return refused("backup", "manifest_changed", None, None);
                }
                let names = &args[3..];
                for n in names {
                    if let Some(code) = self.refuse_backup.get(n) {
                        return if args[0] == "apt" {
                            refused("backup", code, Some(n), None)
                        } else {
                            refused("backup", code, None, Some(n))
                        };
                    }
                }
                for n in names {
                    if args[0] == "apt" {
                        let c = match self.debs.get(n) {
                            Some(v) => json!({
                                "package": n,
                                "version": v,
                                "deb": { "sha256": sha(&format!("{n}={v}")), "size": 100, "source": "cache",
                                         "architecture": self.architecture },
                            }),
                            None => json!({ "package": n }),
                        };
                        self.covered.insert(n.clone(), c);
                    } else {
                        self.paths.push(n.clone());
                        let kept: Vec<(String, String)> = self
                            .files
                            .iter()
                            .filter(|(k, _)| ud_core::machine::path_within(k, n))
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        self.saved.extend(kept);
                    }
                }
                if let Some((p, by)) = &self.slow_backup
                    && names.contains(p)
                {
                    self.clock.advance(*by);
                }
                self.paths.sort();
                let m = sha(&format!("{:?}{names:?}", self.manifest));
                self.manifest = Some(m.clone());
                let paths: Vec<serde_json::Value> = self
                    .paths
                    .iter()
                    .map(|p| json!({ "path": p, "kind": "directory", "entries": 2, "size": 10 }))
                    .collect();
                let mut report = json!({
                    "manifest_sha256": m,
                    "packages": self.covered.values().collect::<Vec<_>>(),
                });
                if !paths.is_empty() {
                    report["paths"] = json!(paths);
                }
                json!({ "verb": "backup", "complete": true, "backup": report })
            }
            "restore" if args[0] == "apt" => {
                if Some(&args[2]) != self.manifest.as_ref() {
                    return refused("restore", "manifest_changed", None, None);
                }
                if let Some(code) = self.restore_apt_refusal {
                    return refused("restore", code, None, None);
                }
                // Review P325-C2: an expected restore is checked against
                // the plan before anything changes, as the wrapper does.
                if let Some(expected) = effects {
                    let planned: Vec<Effect> = self
                        .covered
                        .iter()
                        .filter_map(|(p, c)| {
                            let before =
                                c.get("version").and_then(|v| v.as_str()).map(str::to_owned);
                            let now = self.debs.get(p).cloned();
                            (now != before).then(|| Effect {
                                package: p.clone(),
                                installed: now,
                                candidate: before,
                            })
                        })
                        .collect();
                    if planned != expected {
                        return refused("restore", "effect_set_changed", None, None);
                    }
                }
                let mut effects = Vec::new();
                for (p, c) in self.covered.clone() {
                    let before = c.get("version").and_then(|v| v.as_str()).map(str::to_owned);
                    let now = self.debs.get(&p).cloned();
                    if now == before {
                        continue;
                    }
                    effects.push(json!({ "package": p, "installed": now, "candidate": before }));
                    match before {
                        Some(v) => self.debs.insert(p, v),
                        None => self.debs.remove(&p),
                    };
                }
                self.installed = Some(self.before.clone());
                json!({
                    "verb": "restore",
                    "complete": true,
                    "changed": !effects.is_empty(),
                    "effect_set": effects,
                })
            }
            "restore" => {
                if Some(&args[2]) != self.manifest.as_ref() {
                    return refused("restore", "manifest_changed", None, None);
                }
                if let Some((code, path)) = self.restore_path_refusal {
                    return refused("restore", code, None, Some(path));
                }
                // Each covered path replaced whole: what the run added under
                // it removed, what it changed put back.
                for p in self.paths.clone() {
                    self.files
                        .retain(|k, _| !ud_core::machine::path_within(k, &p));
                    let back: Vec<(String, String)> = self
                        .saved
                        .iter()
                        .filter(|(k, _)| ud_core::machine::path_within(k, &p))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    self.files.extend(back);
                }
                json!({ "verb": "restore", "complete": true, "changed": true, "paths": self.paths })
            }
            "discard-replaced" if self.discard_refusal.is_some() => {
                let (code, path) = self.discard_refusal.unwrap_or_default();
                refused("discard-replaced", code, None, Some(path))
            }
            "discard-replaced" => {
                json!({ "verb": "discard-replaced", "complete": true, "changed": true, "paths": self.paths })
            }
            "service" => match args[0].as_str() {
                "status" if self.status_refusals > 0 => {
                    self.status_refusals -= 1;
                    let (code, detail) = self.status_refusal;
                    refused("service", code, None, detail)
                }
                "status" => {
                    if let Some(by) = self.status_delay {
                        self.clock.advance(by);
                    }
                    let mut o = json!({
                    "verb": "service",
                    "complete": true,
                    "service": {
                        "unit": args[1],
                        "active_state": self.unit.0,
                        "sub_state": self.unit.1,
                        "control_group": "/system.slice/demo-agent.service",
                        "listeners": self.listen.iter().map(|p| json!({
                            "protocol": "tcp", "address": "0.0.0.0", "port": p, "pid": 41,
                            "cgroup": "/system.slice/demo-agent.service",
                        })).collect::<Vec<_>>(),
                    },
                    });
                    if let Some(j) = &self.unit_job {
                        o["service"]["job"] = json!(j);
                    }
                    if let Some(j) = &self.manager_jobs {
                        o["service"]["active_jobs"] = json!(j);
                    }
                    o
                }
                "restart-check" => restart_checked(&args[1], self.restart_refused),
                "start" if self.start_fails => refused("service", "service_failed", None, None),
                // Review P331-1: an action's outcome records its walked
                // units, as the wrapper's does (`job_units`).
                "start" => {
                    self.unit = ("active".into(), "running".into());
                    json!({ "verb": "service", "complete": true, "changed": true,
                            "job_units": [args[1]] })
                }
                "stop" => {
                    self.unit = ("inactive".into(), "dead".into());
                    json!({ "verb": "service", "complete": true, "changed": true,
                            "job_units": [args[1]] })
                }
                // PLAN Task 33 Batch 1 (review P317-C5): the desk's driver
                // restarts the card's unit after the upgrade.
                "restart" if self.restart_fails => refused("service", "service_failed", None, None),
                "restart" => {
                    self.unit = ("active".into(), "running".into());
                    json!({ "verb": "service", "complete": true, "changed": true,
                            "job_units": [args[1]] })
                }
                _ => refused("service", "bad_argument", None, None),
            },
            // PLAN Task 28 Part B2d: each path read on the test's own file
            // system as the wrapper reads it ([`fake_root_read`]).
            "path-read" => {
                if let Some((code, path)) = self.read_refusal.clone() {
                    return refused(verb, code, None, Some(&path));
                }
                match args
                    .iter()
                    .map(|p| fake_root_read(p))
                    .collect::<Result<Vec<_>, _>>()
                {
                    Ok(reads) => json!({ "verb": verb, "complete": true, "reads": reads }),
                    Err((code, path)) => refused(verb, code, None, Some(&path)),
                }
            }
            // PLAN Task 28 Part B2d, second slice: the version reader's file,
            // read on the test's own file system as the wrapper returns it
            // (its links, mounts, owners and bounds are the root-ns tests').
            "file-read" => {
                if let Some((code, path)) = self.file_read_refusal.clone() {
                    return refused(verb, code, None, Some(&path));
                }
                match ud_root_proto::rootread::FileRead::parse(args) {
                    Some(ud_root_proto::rootread::FileRead::File { path, .. }) => {
                        let hex = std::fs::read(&path)
                            .ok()
                            .map(|b| ud_root_proto::message::hex_encode(&b));
                        json!({ "verb": verb, "complete": true,
                                "file": { "path": path, "hex": hex } })
                    }
                    // Review P246-C4: a `pip_metadata` venv's one `METADATA`
                    // header block, of the version installed on the host (the
                    // derivation, its holding to the denylist and its bounds
                    // are the root-ns tests').
                    Some(ud_root_proto::rootread::FileRead::DistInfo { venv, .. }) => {
                        let hex = self.installed.as_ref().map(|v| {
                            ud_root_proto::message::hex_encode(
                                format!("Metadata-Version: 2.1\nName: demo-tool\nVersion: {v}\n\n")
                                    .as_bytes(),
                            )
                        });
                        json!({ "verb": verb, "complete": true,
                                "file": { "path": venv, "hex": hex } })
                    }
                    _ => refused(verb, "unknown_verb", None, None),
                }
            }
            // Review P226: dpkg's record as root reads it. The desk asks
            // only for the item's package, which is what is installed (the
            // account's read, unless `forged_read` changes that read).
            "deb-installed" if args.is_empty() => {
                let mut names: Vec<&String> = self.debs.keys().collect();
                let agent = "demo-agent".to_owned();
                if !names.contains(&&agent) {
                    names.push(&agent);
                }
                names.sort();
                let installed: Vec<serde_json::Value> = names
                    .into_iter()
                    .filter_map(|p| {
                        self.vector_state(p)
                            .map(|v| json!({ "package": p, "status": "ii ", "version": v }))
                    })
                    .collect();
                json!({ "verb": verb, "complete": true, "installed": installed })
            }
            "deb-installed" => {
                let installed: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| {
                        // The item's package as the fake installed it; any
                        // other (a dependency) as dpkg's record holds it.
                        let v = self.deb_state(p);
                        match v {
                            Some(v) => {
                                let status = match (&self.status_override, p.as_str()) {
                                    (Some(st), "demo-agent") => st.clone(),
                                    _ => "ii ".to_owned(),
                                };
                                json!({ "package": p, "status": status, "version": v })
                            }
                            None => json!({ "package": p }),
                        }
                    })
                    .collect();
                json!({ "verb": verb, "complete": true, "installed": installed })
            }
            "apt-plan" | "apt-plan-install" | "apt-plan-system" => {
                let e: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| json!({ "package": p, "installed": self.debs.get(p), "candidate": "1.3.0" }))
                    .collect();
                // PLAN Task 33 Batch 1: `apt-plan` reports each candidate's
                // origin, here the fixture's synthetic established one.
                if verb == "apt-plan" || verb == "apt-plan-system" {
                    let mut o: Vec<serde_json::Value> = args
                        .iter()
                        .map(|p| {
                            serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap()
                        })
                        .collect();
                    o.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
                    return json!({ "verb": verb, "complete": true, "effect_set": e, "origins": o });
                }
                json!({ "verb": verb, "complete": true, "effect_set": e })
            }
            // PLAN Task 33 Batch 1: the desk's driver refreshes first; the
            // incident record reads the health unit's journal.
            "apt-refresh" => json!({ "verb": verb, "complete": true }),
            "journal-read" => json!({
                "verb": verb,
                "complete": true,
                "journal": {
                    "unit": args[0], "since": args[1].parse::<i64>().unwrap_or(1),
                    "text": "demo-agent[1]: synthetic journal line\n", "cut": false,
                },
            }),
            // PLAN Task 33 Batch 2: the incident record's host part.
            "host-facts" => {
                let audit_fails = self.audit_fails;
                json!({
                    "verb": verb,
                    "complete": true,
                    "host": {
                        "os_release": { "text": "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\n", "cut": false },
                        "kernel": "6.12.0-demo-amd64",
                        "boot_id": "00000000-0000-4000-8000-000000000001",
                        "root_free_bytes": 1_000_000_000u64,
                        "var_free_bytes": 1_000_000_000u64,
                        "dpkg_audit": if audit_fails { json!(null) } else { json!({ "text": "", "cut": false }) },
                        "failed": if audit_fails {
                            json!([{ "fact": "dpkg_audit", "reason": "dpkg --audit failed (exit status: 2)" }])
                        } else {
                            json!([])
                        },
                    },
                })
            }
            "apt-upgrade" | "apt-install" | "apt-upgrade-system" => {
                let e = effects.unwrap_or_default().to_vec();
                for x in &e {
                    if let Some(c) = &x.candidate {
                        self.debs.insert(x.package.clone(), c.clone());
                        if x.package == "demo-agent" {
                            self.installed = Some(c.clone());
                        }
                    }
                }
                json!({ "verb": verb, "complete": true, "changed": true, "effect_set": e })
            }
            // PLAN Task 33 Batch 3: the mark of the kept backup, and the
            // `process` check's read (one process found).
            "backup-keep" => json!({ "verb": verb, "complete": true }),
            "proc-read" => json!({
                "verb": verb,
                "complete": true,
                "process": { "path": args[0], "pids": [4242] },
            }),
            _ => refused(verb, "unknown_verb", None, None),
        }
    }
}

/// What the wrapper's `path-read` gives for `path` (PLAN Task 28 Part
/// B2d), read here as the test's own account from its own file system:
/// every entry's record, links not followed; a FIFO, socket or device, or a
/// file of more than one link, is `entry_unsupported`; an absent path is
/// absent. (Mounts and the bounds are the root-ns tests'.)
fn fake_root_read(
    path: &str,
) -> Result<ud_root_proto::rootread::PathDigest, (&'static str, String)> {
    use std::os::unix::fs::MetadataExt as _;
    use ud_root_proto::PathKind;
    struct R {
        rel: String,
        kind: PathKind,
        mode: u32,
        uid: u32,
        gid: u32,
        size: Option<u64>,
        sha: Option<String>,
        target: Option<String>,
    }
    fn walk(
        p: &std::path::Path,
        rel: &str,
        out: &mut Vec<R>,
    ) -> Result<(), (&'static str, String)> {
        let shown = p.to_string_lossy().into_owned();
        let m = match std::fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && rel.is_empty() => {
                return Ok(());
            }
            Err(_) => return Err(("io", shown)),
        };
        let mut r = R {
            rel: rel.to_owned(),
            kind: PathKind::Directory,
            mode: m.mode() & 0o7777,
            uid: m.uid(),
            gid: m.gid(),
            size: None,
            sha: None,
            target: None,
        };
        let ft = m.file_type();
        if ft.is_symlink() {
            r.kind = PathKind::Symlink;
            r.target = Some(
                std::fs::read_link(p)
                    .map_err(|_| ("io", shown.clone()))?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if ft.is_dir() {
            out.push(r);
            let mut names: Vec<String> = std::fs::read_dir(p)
                .map_err(|_| ("io", shown.clone()))?
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                let child = if rel.is_empty() {
                    n.clone()
                } else {
                    format!("{rel}/{n}")
                };
                walk(&p.join(&n), &child, out)?;
            }
            return Ok(());
        } else if ft.is_file() {
            if m.nlink() != 1 {
                return Err(("entry_unsupported", shown));
            }
            let b = std::fs::read(p).map_err(|_| ("io", shown.clone()))?;
            r.kind = PathKind::File;
            r.size = Some(b.len() as u64);
            r.sha = Some(
                Sha256::digest(&b)
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect(),
            );
        } else {
            return Err(("entry_unsupported", shown));
        }
        out.push(r);
        Ok(())
    }
    let mut recs = Vec::new();
    walk(std::path::Path::new(path), "", &mut recs)?;
    let entries: Vec<ud_root_proto::rootread::TreeEntry<'_>> = recs
        .iter()
        .map(|r| ud_root_proto::rootread::TreeEntry {
            rel: &r.rel,
            kind: r.kind,
            mode: r.mode,
            uid: r.uid,
            gid: r.gid,
            size: r.size,
            sha256: r.sha.as_deref(),
            target: r.target.as_deref(),
        })
        .collect();
    Ok(ud_root_proto::rootread::PathDigest::of(path, &entries))
}

fn reading(code: Option<i32>) -> String {
    match code {
        None => "LoadState=loaded\nActiveState=active\nSubState=running\n\
                 ControlGroup=/user.slice/app.slice/ud-cmd.service\nunit=ok\ndir=yes\noutput=yes\n\
                 end=1\n"
            .into(),
        Some(c) => format!(
            "LoadState=not-found\nActiveState=inactive\nSubState=dead\nControlGroup=\nunit=ok\n\
             dir=yes\noutput=yes\nresult_service={}\nresult_code=exited\nresult_status={c}\n\
             end=1\n",
            if c == 0 { "success" } else { "exit-code" }
        ),
    }
}

fn fake_host(model: Shared) -> FakeTransport {
    let noted = model.clone();
    let m = model.clone();
    FakeTransport::new(move |login, argv| {
        let mut s = m.lock().unwrap();
        let user = match &login.transport {
            ud_core::hosts::Transport::Ssh { user, .. } => user.as_str(),
            ud_core::hosts::Transport::Local => "update-desk",
        };
        s.sent_as.push((user.to_owned(), argv.to_vec()));
        if s.invalidated_at.is_none()
            && let Some((who, arg)) = &s.invalidate_on
            && who == user
            && argv.iter().any(|a| a == arg)
            && let Some(p) = s.store_path.clone()
        {
            if s.invalidate_skip > 0 {
                s.invalidate_skip -= 1;
            } else {
                machine_not_current(&p);
                s.invalidated_at = Some(s.sent_as.len() - 1);
            }
        }
        if argv == ["id", "-un"] {
            return out(0, &format!("{user}\n"));
        }
        if argv == ["id", "-u"] {
            let uid = s.reported_uid.or_else(|| s.passwd.get(user).copied());
            return match uid {
                Some(u) => out(0, &format!("{u}\n")),
                None => out(1, ""),
            };
        }
        if argv.iter().any(|a| a == ud_adapters::checker::NPM_CONFIG_GET) {
            return out(0, &s.npm_registry.clone());
        }
        if argv.iter().any(|a| a == ud_exec::driver::NPM_VERSION_DOCUMENT) {
            let url = argv[4].clone();
            s.npm_documents.push(url.clone());
            let doc = s.npm_document.clone().unwrap_or_else(|| {
                let mut parts = url.rsplit('/');
                let version = parts.next().unwrap_or_default();
                let name = parts.next().unwrap_or_default().replace("%2f", "/");
                json!({ "name": name, "version": version }).to_string()
            });
            return out(s.npm_document_code, &doc);
        }
        if argv == ["cat", "/etc/machine-id"] {
            return match &s.machine_id {
                Some(id) => out(0, &format!("{id}\n")),
                None => out(1, ""),
            };
        }
        if argv == ["getent", "passwd"] {
            let lines: String = s
                .passwd
                .iter()
                .map(|(n, u)| format!("{n}:x:{u}:{u}::/home/{n}:/bin/sh\n"))
                .collect();
            return out(0, &lines);
        }
        let script = argv.get(2).map(String::as_str).unwrap_or_default();
        let id = argv.get(4).cloned().unwrap_or_default();
        if script == LAUNCH_UNIT {
            let command = argv[5].clone();
            s.host_commands.push(command.clone());
            let f = std::mem::replace(&mut s.on_host, Box::new(|_, _| (0, String::new())));
            let r = f(&mut s, &command);
            s.on_host = f;
            s.cmds.insert(id, r);
            return out(0, "");
        }
        if script == commands::poll_unit_script() {
            let (code, _) = s.cmds.get(&id).cloned().expect("polled an unknown command");
            if code == -2 {
                if s.stopped_cmds.contains(&id) {
                    return out(0, &reading(Some(143)));
                }
                if !s.hang_keeps_clock {
                    s.clock.advance(Duration::from_secs(2 * 60));
                }
                return out(0, &reading(None));
            }
            if code < 0 {
                s.clock.advance(Duration::from_secs(16 * 60));
                return out(0, &reading(None));
            }
            return out(0, &reading(Some(code)));
        }
        if script == STOP_UNIT {
            s.stopped_cmds.insert(id);
            return out(0, "end=1\n");
        }
        if script == READ_OUTPUT {
            let (_, o) = s.cmds.get(&id).cloned().unwrap_or_default();
            return out(0, &o);
        }
        // The account helper's check and `systemctl --user`, as the item's
        // account (PLAN Task 28 Part B2).
        if script == ud_exec::account_copy::HELPER_CHECK {
            if s.stop_on_helper_check
                && let Some(p) = &s.store_path
            {
                store_stop(p);
            }
            return match &s.helper_sha {
                Some(sha) => out(0, &format!("sha256={sha}\n")),
                None => out(4, "missing=/usr/local/libexec/update-desk/ud-xfer\n"),
            };
        }
        if script == ud_exec::account_copy::USER_SYSTEMCTL {
            let args = argv[4..].to_vec();
            s.user_systemctl.push(args.join(" "));
            return match args.first().map(String::as_str) {
                Some("show") => {
                    let (a, b) = s.user_unit.clone();
                    out(0, &format!("ActiveState={a}\nSubState={b}\n"))
                }
                Some("stop") => {
                    s.user_unit = ("inactive".into(), "dead".into());
                    out(0, "")
                }
                Some("start") => {
                    if let Some(n) = s.user_starts_ok.as_mut() {
                        if *n == 0 {
                            return out(1, "");
                        }
                        *n -= 1;
                    }
                    s.user_unit = ("active".into(), "running".into());
                    out(0, "")
                }
                _ => out(1, ""),
            };
        }
        if argv.first().is_some_and(|a| a == "timeout") {
            s.command_checks.push(argv.to_vec());
            return out(s.command_exit, "the command's own output\n");
        }
        // Audit A-M6: a user-level health unit's listener, as the account.
        if argv == ["ss", "-Htlnp"] {
            s.user_ss_reads += 1;
            if s.stop_on_ss
                && let Some(p) = &s.store_path
            {
                store_stop(p);
            }
            return out(s.user_ss_code, &s.user_ss.clone());
        }
        if let [cat, dashes, path] = argv
            && cat == "cat"
            && dashes == "--"
        {
            if !path.starts_with("/proc/") {
                return match std::fs::read_to_string(path) {
                    Ok(text) => out(0, &text),
                    Err(_) => out(1, ""),
                };
            }
            let pid = path
                .strip_prefix("/proc/")
                .and_then(|r| r.strip_suffix("/cgroup"))
                .and_then(|p| p.parse::<u32>().ok());
            if let Some(p) = pid {
                s.user_cgroup_reads.push(p);
            }
            if s.stop_on_cgroup_read == Some(s.user_cgroup_reads.len())
                && let Some(p) = &s.store_path
            {
                store_stop(p);
            }
            return match pid.and_then(|p| s.user_cgroups.get(&p)) {
                Some(c) => out(0, &c.clone()),
                None => out(1, ""),
            };
        }
        Err(TransportError::Refused("unexpected".into()))
    })
    .with_input_handler(move |login, argv, input| {
        assert_eq!(argv, ud_adapters::root::sudo_argv());
        let msg = ud_root_proto::decode(input, &KEY).unwrap();
        let mut s = model.lock().unwrap();
        if let Some(act) = &msg.act {
            let user = match &login.transport {
                ud_core::hosts::Transport::Ssh { user, .. } => Some(user.clone()),
                ud_core::hosts::Transport::Local => None,
            };
            s.wrapper_logins.push((act.verb.clone(), user));
        }
        if let Some(i) = s.intercept.take() {
            let r = i(&mut s, &msg, input);
            s.intercept = Some(i);
            if let Some((code, text)) = r {
                return out(code, &text);
            }
        }
        // As the wrapper: an id is claimed once (`O_CREAT|O_EXCL`), so a
        // second `act` of it is `reused`; a `cancel` of an id never claimed
        // creates it *cancelled before start* (review P228-C1). Review
        // P229: an `act` only claims, answering *claimed* with a nonce; a
        // `go` naming the nonce starts it, once; a `cancel` of a claim
        // makes it *cancelled before start*, which a later `go` reports.
        let refuse = |code| out(2, &format!("{}\n", sealed_refusal_line(input, code)));
        // As the wrapper, on the host's clock (here the desk's): a frame
        // kept past its expiry is refused (review P229: what the adoption
        // window rests on).
        if s.clock.now_utc().timestamp() >= msg.expires_at {
            return refuse(ud_root_proto::Refusal::Expired);
        }
        let id = msg.request_id.clone();
        let mut nonce = None;
        let mut started: Option<ud_root_proto::Act> = None;
        match msg.kind {
            Kind::Act if s.requests.contains_key(&id) || s.claims.contains_key(&id) => {
                return refuse(ud_root_proto::Refusal::Reused);
            }
            Kind::Act => {
                let n = claim_nonce(&id);
                s.claims
                    .insert(id.clone(), (msg.act.clone().unwrap(), n.clone()));
                nonce = Some(n);
            }
            Kind::Go => match (s.claims.get(&id), s.requests.get(&id)) {
                (Some((_, n)), _) if msg.nonce.as_ref() != Some(n) => {
                    return refuse(ud_root_proto::Refusal::NonceMismatch);
                }
                (Some(_), _) => started = s.claims.remove(&id).map(|(a, _)| a),
                (None, Some((State::CancelledBeforeStart, _, _))) => {}
                (None, Some(_)) => return refuse(ud_root_proto::Refusal::BadState),
                (None, None) => return refuse(ud_root_proto::Refusal::NoSuchRequest),
            },
            Kind::Status => nonce = s.claims.get(&id).map(|(_, n)| n.clone()),
            Kind::Cancel => {
                if s.claims.remove(&id).is_some() || !s.requests.contains_key(&id) {
                    s.requests
                        .insert(id.clone(), (State::CancelledBeforeStart, None, false));
                }
            }
        }
        let running = s
            .requests
            .get(&msg.request_id)
            .is_some_and(|r| r.0 == State::Running);
        let (state, outcome) = match msg.kind {
            Kind::Act | Kind::Status if nonce.is_some() => (State::Claimed, None),
            Kind::Go
                if started.as_ref().is_some_and(|a| {
                    s.hang_verbs.contains(&a.verb)
                        || a.args
                            .first()
                            .is_some_and(|x| s.hang_verbs.contains(&format!("{} {x}", a.verb)))
                }) =>
            {
                let act = started.clone().unwrap();
                s.verbs.push(format!("{} {}", act.verb, act.args.join(" ")));
                // Review P331-1: a unit action records its walked units
                // before it is submitted, as the wrapper does.
                let provisional = (act.verb == "service"
                    && act.args.first().is_some_and(|a| a != "status"))
                .then(|| s.hang_job_units.clone())
                .flatten()
                .map(|u| {
                    let mut units = if u.is_empty() {
                        vec![act.args[1].clone()]
                    } else {
                        u
                    };
                    units.sort();
                    units.dedup();
                    json!({ "verb": "service", "changed": true, "complete": false, "job_units": units })
                });
                s.requests
                    .insert(msg.request_id.clone(), (State::Running, provisional, true));
                (State::Started, None)
            }
            Kind::Cancel if running => {
                let entry = s.requests.get_mut(&msg.request_id).unwrap();
                entry.0 = State::StoppedAfterStart;
                (State::StoppedAfterStart, entry.1.clone())
            }
            _ if running => {
                if !s.hang_keeps_clock {
                    s.clock.advance(Duration::from_secs(2 * 60));
                }
                (State::Running, None)
            }
            Kind::Go if started.is_some() => {
                let act = started.clone().unwrap();
                let mut o = s.act(
                    &act.verb,
                    &act.args,
                    act.effect_set.as_deref(),
                    act.vector.as_ref(),
                );
                // PLAN Task 33 Batch 1: the frozen origins an `apt-upgrade`
                // carries are the fixture's own, resolved again unchanged.
                if act.verb == "apt-upgrade"
                    && o.get("refused").is_none()
                    && let Some(origins) = &act.origins
                {
                    o["origins"] = json!(origins);
                }
                if act.verb == "backup"
                    && s.unconfirm_backup
                        .as_ref()
                        .is_some_and(|p| act.args.contains(p))
                    && o.get("backup").is_some()
                {
                    o["backup"]["unconfirmed"] = json!(true);
                    s.unconfirmed_requests.insert(msg.request_id.clone());
                }
                let exit = match &s.abnormal_exit {
                    Some((v, status)) if *v == act.verb => status.clone(),
                    _ if o.get("refused").is_some() => "1".into(),
                    _ => "0".into(),
                };
                s.exits.insert(msg.request_id.clone(), exit);
                let end = if s.interrupted_verb.as_deref() == Some(act.verb.as_str()) {
                    (State::Interrupted, Some(o), true)
                } else {
                    (State::Ended, Some(o), true)
                };
                s.requests.insert(msg.request_id.clone(), end);
                (State::Started, None)
            }
            // The desk's reconciliation asks `status` without output: the
            // commit is then confirmed.
            _ if msg.output_from.is_none() && s.unconfirmed_requests.remove(&msg.request_id) => {
                let entry = s.requests.get_mut(&msg.request_id).unwrap();
                if let Some(o) = entry.1.as_mut() {
                    o["backup"]["unconfirmed"] = json!(false);
                }
                (entry.0, entry.1.clone())
            }
            _ => match s.requests.get(&msg.request_id) {
                Some((st, o, _)) => (*st, o.clone()),
                None => (State::Unknown, None),
            },
        };
        let terminal = matches!(state, State::Ended | State::StoppedAfterStart);
        let output = msg
            .output_from
            .filter(|_| terminal)
            .map(|from| ud_root_proto::Output {
                from,
                bytes: ud_root_proto::message::hex_encode(&b"done\n"[(from as usize).min(5)..]),
                total: 5,
            });
        let a = Answer {
            wrapper: ud_root_proto::WrapperId {
                version: "1.0.0".into(),
                sha256: Some("ab".repeat(32)),
            },
            test_hooks: false,
            accounts: None,
            separation: None,
            reply: Some(Reply {
                request_id: msg.request_id.clone(),
                state,
                cancel_requested: false,
                submit_failed: false,
                result: match state {
                    State::Ended => {
                        let exit = s
                            .exits
                            .get(&msg.request_id)
                            .cloned()
                            .unwrap_or_else(|| "0".into());
                        Some(ResultRecord {
                            service_result: if exit == "0" {
                                "success".into()
                            } else {
                                "exit-code".into()
                            },
                            exit_code: Some("exited".into()),
                            exit_status: Some(exit),
                        })
                    }
                    State::StoppedAfterStart => Some(ResultRecord {
                        service_result: "signal".into(),
                        exit_code: Some("killed".into()),
                        exit_status: Some("TERM".into()),
                    }),
                    _ => None,
                },
                output,
                outcome: outcome.map(|o| serde_json::from_value::<Outcome>(o).unwrap()),
                nonce,
            }),
            refused: None,
        };
        // Sealed for the message, as the wrapper seals it (review P226-C1).
        let line = ud_root_proto::seal::seal_for(input, &KEY, &a).unwrap();
        let line = String::from_utf8(line).unwrap();
        if let Some(forge) = s.forge.take() {
            let forged = forge(&mut s, &msg, &line);
            s.forge = Some(forge);
            if let Some((code, forged)) = forged {
                return out(code, &format!("{forged}\n"));
            }
        }
        out(0, &format!("{line}\n"))
    })
    .with_events(move || std::mem::take(&mut noted.lock().unwrap().transport_events))
}

struct Reads(Shared);

#[async_trait::async_trait]
impl ItemReads for Reads {
    /// The fixture's model, not a reader: it sends no request, so it asks
    /// no admission (review P273-C1's tests read through the real readers).
    async fn installed(
        &self,
        login: &HostSpec,
        _admit: &ud_exec::run::Admit<'_>,
        _binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        let mut s = self.0.lock().unwrap();
        s.installed_logins.push(login.clone());
        if let Some(e) = &s.account_read_error {
            return Err(e.clone());
        }
        if let Some(v) = &s.forged_read {
            return Ok(v.clone());
        }
        if let Some(p) = &s.installed_file {
            return Ok(s.files.get(p).cloned());
        }
        Ok(s.installed.clone())
    }
    async fn packages(&self) -> Result<BTreeMap<String, String>, String> {
        let mut s = self.0.lock().unwrap();
        s.inventories += 1;
        if s.stop_on_inventory == Some(s.inventories)
            && let Some(p) = &s.store_path
        {
            store_stop(p);
        }
        if let Some(hook) = s.inventory_hook.take() {
            let n = s.inventories;
            let forged = hook(&mut s, n);
            s.inventory_hook = Some(hook);
            if let Some(m) = forged {
                return Ok(m);
            }
        }
        Ok(s.debs
            .iter()
            .map(|(k, v)| (k.clone(), format!("amd64 {v} ii")))
            .collect())
    }
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        let mut s = self.0.lock().unwrap();
        s.http_calls.push((address.into(), port, path.into()));
        if let Some(by) = s.http_delay {
            s.clock.advance(by);
        }
        if s.stop_on_http
            && let Some(p) = &s.store_path
        {
            store_stop(p);
        }
        if s.current_again_on_http
            && s.invalidated_at.is_some()
            && let Some(p) = s.store_path.clone()
        {
            s.current_again_on_http = false;
            machine_current(&p);
        }
        if s.redirect_when_changed && s.installed.as_deref() != Some(s.before.as_str()) {
            return Ok(HttpAnswer {
                status: 302,
                body: Vec::new(),
                truncated: false,
            });
        }
        s.http
            .clone()
            .map(|(status, body)| HttpAnswer {
                status,
                body: body.into_bytes(),
                truncated: false,
            })
            .ok_or_else(|| "connection refused".into())
    }
}

/// The application's run gate over the fixture's store, with a test key.
struct GateSigner<'a> {
    store: &'a Store,
    clock: Arc<TestClock>,
}

impl RunSigner for GateSigner<'_> {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError> {
        ud_adapters::root::under_current_run(self.store, scope, &msg, || {
            sign_run_message(&KeyBytes(KEY), &msg, scope, self.clock.now_utc())
        })
    }
}

struct ProbeKey;

impl ud_adapters::capability::ProbeSigner for ProbeKey {
    fn sign_probe(
        &self,
        host_id: &str,
        id: &ud_adapters::root::RequestId,
    ) -> Option<Result<Signed, SignError>> {
        Some(ud_adapters::root::sign_probe_status(
            &KeyBytes(KEY),
            id,
            host_id,
            chrono::Utc::now(),
        ))
    }
}

// ---------------------------------------------------------------------------
// The item.

struct Fx {
    f: ClickFixture,
    clock: Arc<TestClock>,
    items: Vec<ClickItem>,
    remote: HostSpec,
    env: FixedEnv,
    redactor: Arc<Redactor>,
    cap: HostCapability,
    homes: Vec<String>,
    account: ItemAccount,
    model: Shared,
    sections: MachineSections,
}

fn remote_card() -> HostSpec {
    HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        None,
    )
    .unwrap()
    .with_accounts(&[("alice", None)])
    .unwrap()
}

fn model(clock: Arc<TestClock>) -> Shared {
    Arc::new(Mutex::new(Model {
        installed: Some("1.2.0".into()),
        installed_logins: Vec::new(),
        sent_as: Vec::new(),
        invalidate_on: None,
        invalidate_skip: 0,
        invalidated_at: None,
        passwd: [("root", 0), ("update-desk", 990), ("update-desk-pi", 991), ("alice", 1001)]
            .into_iter()
            .map(|(n, u)| (n.to_owned(), u))
            .collect(),
        reported_uid: None,
        machine_id: Some(OTHER_MACHINE_ID.into()),
        npm_registry: "http://registry.example\n".into(),
        npm_document: None,
        npm_documents: Vec::new(),
        npm_document_code: 0,
        debs: [("demo-agent", "1.2.0"), ("libdemo", "2.0")]
            .into_iter()
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .collect(),
        unit: ("active".into(), "running".into()),
        unit_job: Some(String::new()),
        manager_jobs: Some(Vec::new()),
        hang_job_units: Some(Vec::new()),
        listen: vec![8080],
        http: Some((200, "ok".into())),
        redirect_when_changed: false,
        http_calls: Vec::new(),
        manifest: None,
        manifest_key: None,
        covered: BTreeMap::new(),
        paths: Vec::new(),
        refuse_backup: BTreeMap::new(),
        refuse_verbs: BTreeMap::new(),
        restore_apt_refusal: None,
        restore_path_refusal: None,
        start_fails: false,
        restart_refused: None,
        restart_fails: false,
        audit_fails: false,
        status_refusals: 0,
        status_refusal: ("unit_query_failed", None),
        verbs: Vec::new(),
        vectors: Vec::new(),
        architecture: Some("amd64".into()),
        restore_effects: Vec::new(),
        status_override: None,
        host_commands: Vec::new(),
        requests: BTreeMap::new(),
        claims: BTreeMap::new(),
        cmds: BTreeMap::new(),
        on_host: Box::new(|_, _| (0, "done\n".into())),
        clock,
        before: "1.2.0".into(),
        files: BTreeMap::new(),
        saved: BTreeMap::new(),
        stopped_cmds: BTreeSet::new(),
        slow_backup: None,
        unconfirm_backup: None,
        unconfirmed_requests: BTreeSet::new(),
        status_delay: None,
        http_delay: None,
        discard_refusal: None,
        store_path: None,
        command_checks: Vec::new(),
        command_exit: 0,
        stop_on_http: false,
        current_again_on_http: false,
        stop_on_inventory: None,
        inventories: 0,
        inventory_hook: None,
        hang_verbs: BTreeSet::new(),
        hang_keeps_clock: false,
        user_unit: ("active".into(), "running".into()),
        user_systemctl: Vec::new(),
        user_starts_ok: None,
        user_ss: String::new(),
        user_cgroups: BTreeMap::new(),
        user_ss_reads: 0,
        user_cgroup_reads: Vec::new(),
        user_ss_code: 0,
        stop_on_ss: false,
        stop_on_cgroup_read: None,
        helper_sha: None,
        stop_on_helper_check: false,
        verb_hook: None,
        transport_events: Vec::new(),
        installed_file: None,
        forge: None,
        forged_read: None,
        account_read_error: None,
        intercept: None,
        read_refusal: None,
        file_read_refusal: None,
        exits: BTreeMap::new(),
        abnormal_exit: None,
        interrupted_verb: None,
        wrapper_logins: Vec::new(),
    }))
}

fn fx_with(f: ClickFixture) -> Fx {
    f.store
        .set_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: CLICK_FP.into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(0),
            },
        )
        .unwrap();
    let items = f.items();
    let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
    redactor.add(SecretMatcher::new(SECRET));
    let cat = f.store.catalog_at(f.catalog_rev).unwrap();
    let sections = cat.record("demo-agent").unwrap().machine.clone().unwrap();
    let clock = Arc::new(TestClock::new(t(20)));
    Fx {
        model: model(clock.clone()),
        f,
        clock,
        items,
        remote: remote_card(),
        env: FixedEnv::standard(Some("/home/demo")),
        redactor,
        cap: click_remote_enrolment(0).capability,
        homes: vec!["/home/demo".into()],
        account: ItemAccount::Root("update-desk".into()),
        sections,
    }
}

/// Another machine's `/etc/machine-id`, and its SHA-256 as the desk records
/// it.
const OTHER_MACHINE_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_MACHINE: &str = "3eb1bd439947eb762998e566ccc2e099c791118b2f40579cc4f7da2b5061b7f9";

impl Fx {
    fn user_level(&mut self, account: &str) {
        self.user_level_on(account, Some(OTHER_MACHINE));
    }

    fn user_level_on(&mut self, account: &str, machine: Option<&str>) {
        self.account = ItemAccount::User(account.into());
        self.items[1].account = account.into();
        if let Some(m) = machine {
            self.f
                .store
                .record_host_machine("demo-remote", None, Some(m), t(0))
                .unwrap();
        }
    }
}

fn fx() -> Fx {
    fx_with(click_fixture())
}

impl Fx {
    fn store(&self) -> &Store {
        &self.f.store
    }

    fn cmd<'a>(&'a self, transport: &'a FakeTransport) -> CommandDeps<'a> {
        CommandDeps {
            store: &self.f.store,
            transport,
            env: &self.env,
            clock: &*self.clock,
            redactor: self.redactor.clone(),
            poll: Duration::from_millis(1),
            call_timeout: Duration::from_secs(5),
            limit: commands::COMMAND_LIMIT,
            settle_polls: 3,
            unreachable_grace: Duration::from_secs(300),
        }
    }

    /// Claims and starts item `i2` (`demo-agent` on `demo-remote`) of a
    /// click `pb-1`.
    fn start(&self) {
        self.store()
            .insert_click_snapshot(&ud_core::click::ClickSnapshot {
                batch_id: "pb-1".into(),
                click_id: "click-pb-1".into(),
                created_at: t(10),
                items: self.items.clone(),
            })
            .unwrap();
        assert_eq!(
            self.store()
                .claim_run("pb-1", "i2", RUN, &[], &*self.clock)
                .unwrap(),
            RunClaim::Claimed
        );
        assert!(matches!(
            self.store()
                .start_run(RUN, chrono::Duration::hours(1), &*self.clock)
                .unwrap(),
            RunStart::Started { .. }
        ));
    }

    fn verbs(&self) -> Vec<String> {
        self.model.lock().unwrap().verbs.clone()
    }

    fn verb_names(&self) -> Vec<String> {
        self.verbs()
            .iter()
            .map(|v| {
                let mut w = v.split(' ');
                let name = w.next().unwrap_or_default();
                match name {
                    "backup" | "restore" | "service" => {
                        format!("{name} {}", w.next().unwrap_or_default())
                    }
                    _ => name.to_owned(),
                }
            })
            .collect()
    }

    fn steps(&self) -> Vec<(String, serde_json::Value)> {
        self.store()
            .run_steps(RUN)
            .unwrap()
            .into_iter()
            .map(|s| (s.kind, serde_json::from_str(&s.detail_json).unwrap()))
            .collect()
    }
}

/// Runs item `i2` of `fx` through the state machine with `driver`.
async fn run_i2<D: UpdateDriver>(fx: &Fx, driver: &mut D) -> run::ItemRun {
    run_i2_polling(fx, driver, Duration::from_millis(1)).await
}

/// [`run_i2`], with `verify_poll` between verification samples.
async fn run_i2_polling<D: UpdateDriver>(
    fx: &Fx,
    driver: &mut D,
    verify_poll: Duration,
) -> run::ItemRun {
    try_run_i2(fx, driver, verify_poll).await.unwrap()
}

/// [`run_i2_polling`], its error returned.
async fn try_run_i2<D: UpdateDriver>(
    fx: &Fx,
    driver: &mut D,
    verify_poll: Duration,
) -> Result<run::ItemRun, StoreError> {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll,
        verify_rounds: 2,
        account_helper: None,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    run::run_item(&d, &plan, RUN, driver).await
}

/// The owner's Restore of item `i2`'s run, reopened for `recovery` (PLAN
/// Task 33 Batch 2), as [`try_run_i2`] runs the item.
async fn recover_i2(fx: &Fx, recovery: i64) -> run::ItemRun {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: None,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    run::recover_item(&d, &plan, RUN, recovery).await.unwrap()
}

fn upgrade_effects() -> Vec<Effect> {
    vec![Effect {
        package: "demo-agent".into(),
        installed: Some("1.2.0".into()),
        candidate: Some("1.3.0".into()),
    }]
}

/// Pi's usual update of `demo-agent`: plan, then upgrade.
fn upgrade_calls() -> Vec<Call> {
    vec![
        Call::root("p1", Verb::AptPlan(vec!["demo-agent".into()]), None),
        Call::root(
            "p2",
            Verb::AptUpgrade(vec!["demo-agent".into()]),
            Some(upgrade_effects()),
        ),
    ]
}

fn ended(r: &run::ItemRun) -> (&str, &str) {
    match &r.outcome {
        ItemOutcome::Ended { outcome, detail } => (outcome, detail),
        other => panic!("not ended: {other:?}"),
    }
}

fn holds(fx: &Fx) -> Vec<(String, String)> {
    fx.store()
        .active_holds()
        .unwrap()
        .into_iter()
        .map(|h| (h.resource, h.state))
        .collect()
}

fn with_health(fx: &mut Fx) {
    fx.sections.health.unit = Some("demo-agent.service".into());
    fx.sections.health.http = Some(HttpCheck {
        port: 8080,
        path: "/health".into(),
        expect: HttpExpect {
            statuses: vec![200],
            body_contains: Some("ok".into()),
        },
    });
}

/// A third card, `demo-tool` on `demo-remote`, beside the click fixture's
/// two.
fn three_items() -> ClickFixture {
    use ud_core::catalog::Catalog;
    use ud_core::templates::ProbeRegistry;
    let (dir, store) = open_with_catalog();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    for (id, host) in [
        ("demo-daemon", "demo-local"),
        ("demo-agent", "demo-remote"),
        ("demo-tool", "demo-remote"),
    ] {
        src.records.push(v2_card(id, host, id));
    }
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
    let mut obs = [(0, 0); 3];
    for (n, (rec, from, to)) in [
        ("demo-daemon", "3.4.0", "3.5.0"),
        ("demo-agent", "1.2.0", "1.3.0"),
        ("demo-tool", "1.2.0", "1.3.0"),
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
    let f = ClickFixture {
        dir,
        store,
        obs: [obs[0], obs[1]],
        catalog_rev,
    };
    TOOL_OBS.with(|c| c.set(obs[2]));
    f
}

thread_local! {
    static TOOL_OBS: std::cell::Cell<(i64, i64)> = const { std::cell::Cell::new((0, 0)) };
}

/// Item `i3`: `demo-tool` on `demo-remote`, as `i2` is clicked.
fn item_i3(fx: &Fx) -> ClickItem {
    let cat = fx.store().catalog_at(fx.f.catalog_rev).unwrap();
    let r = cat.record("demo-tool").unwrap();
    let (inst, up) = TOOL_OBS.with(std::cell::Cell::get);
    let mut i = fx.items[1].clone();
    i.item_id = "i3".into();
    i.record_id = "demo-tool".into();
    i.item_key = r.machine.as_ref().unwrap().identity(&r.host).key();
    i.card_sha256 = ud_core::click::card_sha256(r);
    i.installed.observation = inst;
    i.upstream.observation = up;
    i
}

/// Moves the test clock forward to `at` (never back).
fn move_to(clock: &TestClock, at: chrono::DateTime<chrono::Utc>) {
    let now = clock.now_utc();
    if at > now {
        clock.advance((at - now).to_std().unwrap());
    }
}

/// One item of a batch for [`batch`].
struct Entry<'a> {
    item: &'a ClickItem,
    host: &'a HostSpec,
    sections: &'a MachineSections,
    cap: &'a HostCapability,
    reads: &'a dyn ItemReads,
    locks: ItemLocks,
    wrapper: bool,
}

/// Runs `entries` of batch `batch_id` through `run_batch` over the fake
/// host, with `driver`.
async fn batch<D: UpdateDriver>(
    fx: &Fx,
    batch_id: &str,
    entries: &[Entry<'_>],
    driver: &mut D,
) -> Vec<(String, BatchEntry)> {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: None,
    };
    let pre = PreStartDeps {
        store: fx.store(),
        transport: &transport,
        env: &fx.env,
        clock: &*fx.clock,
        call_timeout: Duration::from_secs(5),
        budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
    };
    let items: Vec<BatchItem<'_>> = entries
        .iter()
        .map(|e| BatchItem {
            plan: ItemPlan {
                batch_id,
                item: e.item,
                host: e.host,
                systemd: true,
                sections: e.sections,
                account: &fx.account,
                capability: e.cap,
                account_homes: Some(&fx.homes),
                reads: e.reads,
            },
            locks: &e.locks,
            scheme: Scheme::Debian,
            probe: e
                .wrapper
                .then_some(&ProbeKey as &dyn ud_adapters::capability::ProbeSigner),
        })
        .collect();
    run::run_batch(&d, &pre, &items, driver).await.unwrap()
}

/// The click fixture's other host: `demo-daemon` on `demo-local`, which
/// has no wrapper, so its item ends *not started: backup failed* once it
/// is taken up: enough to show the batch went on to it.
struct LocalHost {
    card: HostSpec,
    sections: MachineSections,
    cap: HostCapability,
    reads: Reads,
}

fn local_host(fx: &Fx) -> LocalHost {
    let m = model(fx.clock.clone());
    {
        let mut x = m.lock().unwrap();
        x.installed = Some("3.4.0".into());
        x.before = "3.4.0".into();
    }
    let cat = fx.store().catalog_at(fx.f.catalog_rev).unwrap();
    LocalHost {
        card: HostSpec::local("demo-local", "demo-local").unwrap(),
        sections: cat.record("demo-daemon").unwrap().machine.clone().unwrap(),
        cap: click_local_enrolment(0).capability,
        reads: Reads(m),
    }
}

fn locks(host: &str) -> ItemLocks {
    ItemLocks {
        host: host.into(),
        account: "update-desk".into(),
        resources: Vec::new(),
    }
}

fn ran(e: &BatchEntry) -> &run::ItemRun {
    match e {
        BatchEntry::Ran(r) => r,
        other => panic!("not run: {other:?}"),
    }
}

fn steps_of(fx: &Fx, run_id: &str) -> Vec<(String, serde_json::Value)> {
    fx.store()
        .run_steps(run_id)
        .unwrap()
        .into_iter()
        .map(|s| (s.kind, serde_json::from_str(&s.detail_json).unwrap()))
        .collect()
}
