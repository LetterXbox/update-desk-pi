//! The verbs of DESIGN 14.4 §2 and the grammar of their arguments.
//!
//! This is shared by the wrapper and the desk's signer, so both read a
//! verb the same way. [`Verb::parse`] is the only way from a message's
//! `verb` and `args` to a verb; [`Verb::name`] and [`Verb::args`] give them
//! back, and the two round-trip.
//!
//! Part B of Task 27 parsed these verbs and performed none of them. Part
//! C2a performs `apt-refresh`, `apt-plan` and `apt-upgrade`; Part C2b
//! `apt-plan-install`, `apt-install`, `apt-plan-repair`, `apt-repair` and
//! `apt-keep`; Part D1 the apt kind of `backup` and `restore`; Part D2a
//! their path kind and `discard-replaced`; Part D2b `npm-global`, the
//! compose verbs and the compose kind of `backup` and `restore`.
//! Part D2c performs `service` and adds the read-only `deb-inventory`.
//! The approved `reboot`, `apt-remove` and `exec` (Task 29) are not parsed
//! yet, so they read as unknown verbs.

use crate::grammar::{
    backup_path_ok, compose_service_ok, deb_package_ok, deb_version_ok, item_key_ok,
    npm_package_ok, npm_version_ok, sha256_ok,
};
use crate::paths::within;

/// At most this many package or service arguments.
pub const MAX_LIST: usize = 64;

/// At most this many packages in one `backup apt`: the message's
/// [`crate::message::MAX_ARGS`] less its three leading arguments (PLAN Task
/// 27 Part D1). A larger set is covered by several requests in turn.
pub const MAX_BACKUP_PACKAGES: usize = crate::message::MAX_ARGS - 3;

/// At most this many paths in one `backup path` (PLAN Task 27 Part D2a),
/// for the same reason.
pub const MAX_BACKUP_PATHS: usize = crate::message::MAX_ARGS - 3;

/// The latest `since` a `journal-read` takes (**designer's call**: far
/// beyond any clock, so a parse never overflows).
pub const MAX_SINCE: i64 = 99_999_999_999;

/// What a `backup` names in the `prev` place when the run has no manifest
/// yet.
pub const NO_MANIFEST: &str = "none";

/// `service <action> <unit>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Restart,
    Start,
    Stop,
    Status,
    /// Judges a restart of the unit on the current unit graph and changes
    /// nothing ([`crate::RestartJudgment`]).
    RestartCheck,
}

impl ServiceAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ServiceAction::Restart => "restart",
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Status => "status",
            ServiceAction::RestartCheck => "restart-check",
        }
    }
}

/// A verb with arguments that match their grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    AptRefresh,
    AptPlan(Vec<String>),
    /// `apt-install`'s plan (PLAN Task 27 Part C2b): `apt-get -s install
    /// --no-remove <pkg>…`.
    AptPlanInstall(Vec<String>),
    /// `apt-repair`'s plan: dpkg's pending packages and `apt-get -s -f
    /// install --no-remove`.
    AptPlanRepair,
    AptUpgrade(Vec<String>),
    /// `apt-plan-system [<pkg>...]`: with no package, the host's vector:
    /// every installed package whose candidate is a newer version, with its
    /// origin. With packages (a selected set), the plan of them as
    /// `apt-plan`'s, or, when apt cannot plan it without a removal, what it
    /// would remove and hold back. Only reads.
    AptPlanSystem(Vec<String>),
    /// `apt-upgrade-system <pkg>...`: the upgrade of a selected set, as
    /// `apt-upgrade`'s: the signed effect set, the frozen origins,
    /// simulated again, stopped on any difference.
    AptUpgradeSystem(Vec<String>),
    /// The pending packages the plan found, `(package, dpkg's version)`,
    /// `<pkg>=<ver>` on the wire, none to 64 of them; the `-f install`
    /// effect set is the message's.
    AptRepair(Vec<(String, String)>),
    AptInstall(Vec<String>),
    /// `(package, version)` pairs, `<pkg>=<ver>` on the wire.
    AptKeep(Vec<(String, String)>),
    /// Read verified saved copies for these item packages.
    DebInventory(Vec<String>),
    /// dpkg's installed version and status of these item packages, read as
    /// root (review P226: the evidence of an apt item's version, sealed,
    /// which the account's own `dpkg-query` cannot be). With no package:
    /// every package dpkg records, in one read, whole or refused.
    DebInstalled(Vec<String>),
    /// `path-read <path>…` (PLAN Task 28 Part B2d): each of a user-level
    /// item's paths read as root, every entry's record digested
    /// ([`crate::rootread::PathDigest`]). Only reads.
    PathRead(Vec<String>),
    /// `file-read file <install-root> <path>` or `file-read dist-info
    /// <install-root> <venv> <package>` (PLAN Task 28 Part B2d, second
    /// slice): the file a user-level item's version reader reads, read as
    /// root and returned, bounded ([`crate::rootread::FileRead`]). Only
    /// reads.
    FileRead(crate::rootread::FileRead),
    /// `<pkg>@<version>` on the wire.
    NpmGlobal {
        package: String,
        version: String,
    },
    /// `compose-status <file> <svc>…` (PLAN Task 27 Part D2b,
    /// **designer's call**: the compose file travels as the first argument,
    /// since the message names nothing else the wrapper could find it by):
    /// the item's root-owned compose file and 1 to 63 of the card's
    /// services.
    ComposeStatus {
        file: String,
        services: Vec<String>,
    },
    /// `compose-pull <file> <config-sha256> <svc>…`.
    ComposePull {
        file: String,
        config_sha256: String,
        services: Vec<String>,
    },
    /// `compose-up <file> <config-sha256> <svc>…`.
    ComposeUp {
        file: String,
        config_sha256: String,
        services: Vec<String>,
    },
    Service {
        action: ServiceAction,
        unit: String,
    },
    /// `journal-read <unit> <since>` (PLAN Task 33 Batch 1; DESIGN 15.2.8
    /// step 5): the system journal of one service unit since `since` (Unix
    /// seconds, from 1 to [`MAX_SINCE`]), bounded
    /// ([`crate::reply::MAX_JOURNAL_BYTES`]). Only reads.
    JournalRead {
        unit: String,
        since: i64,
    },
    /// `proc-read <path>` (PLAN Task 33 Batch 3; DESIGN 15.2.7, the
    /// `process { exe }` check): whether a process of the host's own root
    /// runs the executable `path` (an absolute path), or one under the
    /// directory `path` (written with a final `/`, the install root),
    /// read from `/proc` ([`crate::reply::ProcessReport`]). Only reads.
    ProcRead(String),
    /// `backup-keep <item-key> <run>` (PLAN Task 33 Batch 3; DESIGN 15.2.8
    /// *Backups kept*): marks run `run`'s committed backup of the item as
    /// the backup of its last successful update, which the last-3-runs rule
    /// never removes until another run is marked so. Only in a run: the
    /// run's own (after its verified update), or (review P324-C4) the
    /// item's last successful run whose mark failed, before anything of the
    /// current run is backed up.
    BackupKeep {
        key: String,
        run: String,
    },
    /// `host-facts` (PLAN Task 33 Batch 2; DESIGN 15.2.8 step 5, the
    /// incident record's host part): the OS release, the kernel, the boot
    /// id, the free space of `/` and `/var`, and `dpkg --audit`, each
    /// bounded ([`crate::reply::HostFacts`]). Only reads.
    HostFacts,
    /// `backup apt <item-key> <prev> <pkg>…` (PLAN Task 27 Part D1; DESIGN
    /// 14.5 *Backups*): adds each package to the run's own backup, its
    /// version before the run with a kept `.deb`, or *absent*. `key` is the
    /// item's stable key ([`item_key_ok`]), under which the wrapper keeps
    /// the item's runs; `prev` the SHA-256 of the run's manifest as the
    /// desk last saw it, `None` (`none` on the wire) before the first.
    BackupApt {
        key: String,
        prev: Option<String>,
        packages: Vec<String>,
    },
    /// `restore apt <item-key> <manifest>`: restores the run's own apt
    /// backup, whose manifest's SHA-256 is `manifest`.
    RestoreApt {
        key: String,
        manifest: String,
    },
    /// `backup path <item-key> <prev> <path>…` (PLAN Task 27 Part D2a;
    /// DESIGN 14.5 *Backups*, the path kinds of *Restore material, by
    /// kind*): adds each path to the run's own backup, whole, or as
    /// *absent* if it does not exist. 1 to [`MAX_BACKUP_PATHS`] distinct
    /// paths ([`backup_path_ok`]), none within another.
    BackupPath {
        key: String,
        prev: Option<String>,
        paths: Vec<String>,
    },
    /// `restore path <item-key> <manifest>`: puts back every path of the
    /// run's own backup (DESIGN 14.5 *Replacing a path*).
    RestorePath {
        key: String,
        manifest: String,
    },
    /// `backup compose <item-key> <prev> <file> <svc>…` (PLAN Task 27 Part
    /// D2b; DESIGN 14.5's `container` row): keeps each service's image,
    /// tagged `update-desk-backup/<item>/<service>:<run>`, with its
    /// reference and image id, in the run's own backup.
    BackupCompose {
        key: String,
        prev: Option<String>,
        file: String,
        services: Vec<String>,
    },
    /// `restore compose <item-key> <manifest>`: the kept images back under
    /// their references, `up -d --no-deps --pull never` for the kept
    /// services, and the kept-image check.
    RestoreCompose {
        key: String,
        manifest: String,
    },
    /// `discard-replaced <item-key> <manifest>` (**designer's call**): when
    /// the item ends, removes the entries the run's path restore kept aside
    /// as `<name>.ud-replaced-<run>`, and only those it recorded.
    DiscardReplaced {
        key: String,
        manifest: String,
    },
}

/// The sizes of a verb's arguments as a message carries them
/// ([`Verb::arg_sizes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArgSizes {
    /// How many there are.
    pub count: usize,
    /// Their bytes together.
    pub total: usize,
    /// The longest one's bytes.
    pub longest: usize,
}

/// Why a verb was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbError {
    /// Not a verb this protocol knows.
    Unknown,
    /// An argument is missing, extra, repeated or does not match its
    /// grammar.
    BadArgument,
}

/// 1 to [`MAX_LIST`] distinct values, each accepted by `ok`.
fn list(args: &[String], ok: fn(&str) -> bool) -> Result<Vec<String>, VerbError> {
    if args.is_empty() || args.len() > MAX_LIST || !args.iter().all(|a| ok(a)) {
        return Err(VerbError::BadArgument);
    }
    let mut seen = std::collections::BTreeSet::new();
    if !args.iter().all(|a| seen.insert(a.as_str())) {
        return Err(VerbError::BadArgument);
    }
    Ok(args.to_vec())
}

/// 0 (if `empty`) or 1 to [`MAX_LIST`] distinct `<pkg>=<ver>` pairs.
fn pairs(args: &[String], empty: bool) -> Result<Vec<(String, String)>, VerbError> {
    if args.is_empty() {
        return if empty {
            Ok(Vec::new())
        } else {
            Err(VerbError::BadArgument)
        };
    }
    let checked = list(args, |a| {
        a.split_once('=')
            .is_some_and(|(p, v)| deb_package_ok(p) && deb_version_ok(v))
    })?;
    Ok(checked
        .iter()
        .filter_map(|a| a.split_once('='))
        .map(|(p, v)| (p.to_owned(), v.to_owned()))
        .collect())
}

/// `<file> <svc>…`: the compose file ([`backup_path_ok`]), then 1 to
/// [`MAX_LIST`] distinct services.
fn compose(args: &[String]) -> Result<(String, Vec<String>), VerbError> {
    let [file, services @ ..] = args else {
        return Err(VerbError::BadArgument);
    };
    if !backup_path_ok(file) {
        return Err(VerbError::BadArgument);
    }
    Ok((file.clone(), list(services, compose_service_ok)?))
}

fn none(args: &[String]) -> Result<(), VerbError> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(VerbError::BadArgument)
    }
}

impl Verb {
    /// The verb `name` with `args`, every argument checked.
    pub fn parse(name: &str, args: &[String]) -> Result<Verb, VerbError> {
        Ok(match name {
            "apt-refresh" => {
                none(args)?;
                Verb::AptRefresh
            }
            "apt-plan" => Verb::AptPlan(list(args, deb_package_ok)?),
            "apt-plan-install" => Verb::AptPlanInstall(list(args, deb_package_ok)?),
            "apt-plan-repair" => {
                none(args)?;
                Verb::AptPlanRepair
            }
            "apt-upgrade" => Verb::AptUpgrade(list(args, deb_package_ok)?),
            "apt-plan-system" if args.is_empty() => Verb::AptPlanSystem(Vec::new()),
            "apt-plan-system" => Verb::AptPlanSystem(list(args, deb_package_ok)?),
            "apt-upgrade-system" => Verb::AptUpgradeSystem(list(args, deb_package_ok)?),
            "apt-repair" => {
                let p = pairs(args, true)?;
                // One version per package.
                if p.windows(2).any(|w| w[0].0 >= w[1].0) {
                    return Err(VerbError::BadArgument);
                }
                Verb::AptRepair(p)
            }
            "apt-install" => Verb::AptInstall(list(args, deb_package_ok)?),
            "apt-keep" => Verb::AptKeep(pairs(args, false)?),
            "deb-inventory" => Verb::DebInventory(list(args, deb_package_ok)?),
            "deb-installed" if args.is_empty() => Verb::DebInstalled(Vec::new()),
            "deb-installed" => Verb::DebInstalled(list(args, deb_package_ok)?),
            "path-read" => {
                if !crate::rootread::read_paths_ok(args) {
                    return Err(VerbError::BadArgument);
                }
                Verb::PathRead(args.to_vec())
            }
            "file-read" => Verb::FileRead(
                crate::rootread::FileRead::parse(args).ok_or(VerbError::BadArgument)?,
            ),
            "npm-global" => {
                let [arg] = args else {
                    return Err(VerbError::BadArgument);
                };
                // The last `@`: a scoped name starts with one of its own.
                let (package, version) = arg
                    .rsplit_once('@')
                    .filter(|(p, v)| npm_package_ok(p) && npm_version_ok(v))
                    .ok_or(VerbError::BadArgument)?;
                Verb::NpmGlobal {
                    package: package.to_owned(),
                    version: version.to_owned(),
                }
            }
            "backup" => {
                let [kind, key, prev, items @ ..] = args else {
                    return Err(VerbError::BadArgument);
                };
                if !item_key_ok(key) || items.len() > MAX_BACKUP_PACKAGES.min(MAX_BACKUP_PATHS) {
                    return Err(VerbError::BadArgument);
                }
                let prev = match prev.as_str() {
                    NO_MANIFEST => None,
                    p if sha256_ok(p) => Some(p.to_owned()),
                    _ => return Err(VerbError::BadArgument),
                };
                match kind.as_str() {
                    "apt" => Verb::BackupApt {
                        key: key.clone(),
                        prev,
                        packages: list(items, deb_package_ok)?,
                    },
                    "compose" => {
                        let (file, services) = compose(items)?;
                        Verb::BackupCompose {
                            key: key.clone(),
                            prev,
                            file,
                            services,
                        }
                    }
                    "path" => {
                        let paths = list(items, backup_path_ok)?;
                        // None within another: each is replaced whole.
                        if paths
                            .iter()
                            .any(|a| paths.iter().any(|b| a != b && within(b, a)))
                        {
                            return Err(VerbError::BadArgument);
                        }
                        Verb::BackupPath {
                            key: key.clone(),
                            prev,
                            paths,
                        }
                    }
                    _ => return Err(VerbError::BadArgument),
                }
            }
            "restore" => {
                let [kind, key, manifest] = args else {
                    return Err(VerbError::BadArgument);
                };
                if !item_key_ok(key) || !sha256_ok(manifest) {
                    return Err(VerbError::BadArgument);
                }
                let (key, manifest) = (key.clone(), manifest.clone());
                match kind.as_str() {
                    "apt" => Verb::RestoreApt { key, manifest },
                    "path" => Verb::RestorePath { key, manifest },
                    "compose" => Verb::RestoreCompose { key, manifest },
                    _ => return Err(VerbError::BadArgument),
                }
            }
            "discard-replaced" => {
                let [key, manifest] = args else {
                    return Err(VerbError::BadArgument);
                };
                if !item_key_ok(key) || !sha256_ok(manifest) {
                    return Err(VerbError::BadArgument);
                }
                Verb::DiscardReplaced {
                    key: key.clone(),
                    manifest: manifest.clone(),
                }
            }
            "compose-status" => {
                let (file, services) = compose(args)?;
                Verb::ComposeStatus { file, services }
            }
            "compose-pull" | "compose-up" => {
                let [file, hash, services @ ..] = args else {
                    return Err(VerbError::BadArgument);
                };
                if !backup_path_ok(file) || !sha256_ok(hash) || services.len() > MAX_LIST - 2 {
                    return Err(VerbError::BadArgument);
                }
                let services = list(services, compose_service_ok)?;
                if name == "compose-pull" {
                    Verb::ComposePull {
                        file: file.clone(),
                        config_sha256: hash.clone(),
                        services,
                    }
                } else {
                    Verb::ComposeUp {
                        file: file.clone(),
                        config_sha256: hash.clone(),
                        services,
                    }
                }
            }
            "proc-read" => {
                let [path] = args else {
                    return Err(VerbError::BadArgument);
                };
                let dir = path.strip_suffix('/');
                if !backup_path_ok(dir.unwrap_or(path)) || dir == Some("") {
                    return Err(VerbError::BadArgument);
                }
                Verb::ProcRead(path.clone())
            }
            "backup-keep" => {
                let [key, run] = args else {
                    return Err(VerbError::BadArgument);
                };
                if !item_key_ok(key) || !crate::grammar::path_id_ok(run) {
                    return Err(VerbError::BadArgument);
                }
                Verb::BackupKeep {
                    key: key.clone(),
                    run: run.clone(),
                }
            }
            "host-facts" => {
                if !args.is_empty() {
                    return Err(VerbError::BadArgument);
                }
                Verb::HostFacts
            }
            "journal-read" => {
                let [unit, since] = args else {
                    return Err(VerbError::BadArgument);
                };
                let since = (!since.is_empty()
                    && since.len() <= 11
                    && since.bytes().all(|b| b.is_ascii_digit())
                    && !since.starts_with('0'))
                .then(|| since.parse::<i64>().ok())
                .flatten()
                .filter(|s| (1..=MAX_SINCE).contains(s))
                .ok_or(VerbError::BadArgument)?;
                if !crate::grammar::service_unit_ok(unit) {
                    return Err(VerbError::BadArgument);
                }
                Verb::JournalRead {
                    unit: unit.clone(),
                    since,
                }
            }
            "service" => {
                let [action, unit] = args else {
                    return Err(VerbError::BadArgument);
                };
                let action = match action.as_str() {
                    "restart" => ServiceAction::Restart,
                    "start" => ServiceAction::Start,
                    "stop" => ServiceAction::Stop,
                    "status" => ServiceAction::Status,
                    "restart-check" => ServiceAction::RestartCheck,
                    _ => return Err(VerbError::BadArgument),
                };
                if !crate::grammar::service_unit_ok(unit)
                    || crate::SYSTEMD_SPECIAL_UNITS.contains(&unit.as_str())
                {
                    return Err(VerbError::BadArgument);
                }
                Verb::Service {
                    action,
                    unit: unit.clone(),
                }
            }
            _ => return Err(VerbError::Unknown),
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Verb::AptRefresh => "apt-refresh",
            Verb::AptPlan(_) => "apt-plan",
            Verb::AptPlanInstall(_) => "apt-plan-install",
            Verb::AptPlanRepair => "apt-plan-repair",
            Verb::AptUpgrade(_) => "apt-upgrade",
            Verb::AptPlanSystem(_) => "apt-plan-system",
            Verb::AptUpgradeSystem(_) => "apt-upgrade-system",
            Verb::AptRepair(_) => "apt-repair",
            Verb::AptInstall(_) => "apt-install",
            Verb::AptKeep(_) => "apt-keep",
            Verb::DebInventory(_) => "deb-inventory",
            Verb::DebInstalled(_) => "deb-installed",
            Verb::PathRead(_) => "path-read",
            Verb::FileRead(_) => "file-read",
            Verb::NpmGlobal { .. } => "npm-global",
            Verb::ComposeStatus { .. } => "compose-status",
            Verb::ComposePull { .. } => "compose-pull",
            Verb::ComposeUp { .. } => "compose-up",
            Verb::Service { .. } => "service",
            Verb::JournalRead { .. } => "journal-read",
            Verb::HostFacts => "host-facts",
            Verb::ProcRead(_) => "proc-read",
            Verb::BackupKeep { .. } => "backup-keep",
            Verb::BackupApt { .. } | Verb::BackupPath { .. } | Verb::BackupCompose { .. } => {
                "backup"
            }
            Verb::RestoreApt { .. } | Verb::RestorePath { .. } | Verb::RestoreCompose { .. } => {
                "restore"
            }
            Verb::DiscardReplaced { .. } => "discard-replaced",
        }
    }

    /// The arguments as a message carries them.
    pub fn args(&self) -> Vec<String> {
        match self {
            Verb::AptRefresh | Verb::AptPlanRepair => Vec::new(),
            Verb::AptPlan(v)
            | Verb::AptPlanInstall(v)
            | Verb::AptUpgrade(v)
            | Verb::AptPlanSystem(v)
            | Verb::AptUpgradeSystem(v)
            | Verb::AptInstall(v) => v.clone(),
            Verb::ComposeStatus { file, services } => {
                let mut v = vec![file.clone()];
                v.extend(services.iter().cloned());
                v
            }
            Verb::ComposePull {
                file,
                config_sha256,
                services,
            }
            | Verb::ComposeUp {
                file,
                config_sha256,
                services,
            } => {
                let mut v = vec![file.clone(), config_sha256.clone()];
                v.extend(services.iter().cloned());
                v
            }
            Verb::AptKeep(pairs) | Verb::AptRepair(pairs) => {
                pairs.iter().map(|(p, v)| format!("{p}={v}")).collect()
            }
            Verb::NpmGlobal { package, version } => vec![format!("{package}@{version}")],
            Verb::DebInventory(p) | Verb::DebInstalled(p) | Verb::PathRead(p) => p.clone(),
            Verb::FileRead(f) => f.args(),
            Verb::Service { action, unit } => vec![action.as_str().to_owned(), unit.clone()],
            Verb::JournalRead { unit, since } => vec![unit.clone(), since.to_string()],
            Verb::HostFacts => Vec::new(),
            Verb::ProcRead(p) => vec![p.clone()],
            Verb::BackupKeep { key, run } => vec![key.clone(), run.clone()],
            Verb::BackupApt {
                key,
                prev,
                packages,
            } => {
                let mut v = vec![
                    "apt".to_owned(),
                    key.clone(),
                    prev.clone().unwrap_or_else(|| NO_MANIFEST.to_owned()),
                ];
                v.extend(packages.iter().cloned());
                v
            }
            Verb::RestoreApt { key, manifest } => {
                vec!["apt".to_owned(), key.clone(), manifest.clone()]
            }
            Verb::BackupPath { key, prev, paths } => {
                let mut v = vec![
                    "path".to_owned(),
                    key.clone(),
                    prev.clone().unwrap_or_else(|| NO_MANIFEST.to_owned()),
                ];
                v.extend(paths.iter().cloned());
                v
            }
            Verb::RestorePath { key, manifest } => {
                vec!["path".to_owned(), key.clone(), manifest.clone()]
            }
            Verb::BackupCompose {
                key,
                prev,
                file,
                services,
            } => {
                let mut v = vec![
                    "compose".to_owned(),
                    key.clone(),
                    prev.clone().unwrap_or_else(|| NO_MANIFEST.to_owned()),
                    file.clone(),
                ];
                v.extend(services.iter().cloned());
                v
            }
            Verb::RestoreCompose { key, manifest } => {
                vec!["compose".to_owned(), key.clone(), manifest.clone()]
            }
            Verb::DiscardReplaced { key, manifest } => vec![key.clone(), manifest.clone()],
        }
    }

    /// How many arguments [`Verb::args`] gives, read without building
    /// them: in constant time, nothing cloned or allocated (review
    /// P211-C2). A caller bounding a verb it did not build (the variants
    /// are public, so a verb need not have come from [`Verb::parse`])
    /// checks this against [`crate::message::MAX_ARGS`] before anything
    /// that walks the arguments.
    pub fn arg_count(&self) -> usize {
        match self {
            Verb::AptRefresh | Verb::AptPlanRepair => 0,
            Verb::AptPlan(v)
            | Verb::AptPlanInstall(v)
            | Verb::AptUpgrade(v)
            | Verb::AptPlanSystem(v)
            | Verb::AptUpgradeSystem(v)
            | Verb::AptInstall(v)
            | Verb::DebInventory(v)
            | Verb::DebInstalled(v)
            | Verb::PathRead(v) => v.len(),
            Verb::AptKeep(p) | Verb::AptRepair(p) => p.len(),
            Verb::NpmGlobal { .. } => 1,
            Verb::FileRead(crate::rootread::FileRead::File { .. }) => 4,
            Verb::FileRead(crate::rootread::FileRead::DistInfo { held, .. }) => {
                5usize.saturating_add(held.as_ref().map_or(0, Vec::len))
            }
            Verb::ComposeStatus { services, .. } => services.len().saturating_add(1),
            Verb::ComposePull { services, .. } | Verb::ComposeUp { services, .. } => {
                services.len().saturating_add(2)
            }
            Verb::Service { .. } | Verb::DiscardReplaced { .. } | Verb::JournalRead { .. } => 2,
            Verb::HostFacts => 0,
            Verb::ProcRead(_) => 1,
            Verb::BackupKeep { .. } => 2,
            Verb::BackupApt { packages: v, .. } | Verb::BackupPath { paths: v, .. } => {
                v.len().saturating_add(3)
            }
            Verb::BackupCompose { services, .. } => services.len().saturating_add(4),
            Verb::RestoreApt { .. } | Verb::RestorePath { .. } | Verb::RestoreCompose { .. } => 3,
        }
    }

    /// The sizes of [`Verb::args`], read by reference (review P211-C2):
    /// each argument's length as the message would carry it, nothing
    /// cloned or allocated. It walks every argument, so a caller bounding
    /// a verb it did not build checks [`Verb::arg_count`] first.
    pub fn arg_sizes(&self) -> ArgSizes {
        let mut s = ArgSizes::default();
        self.each_arg_len(|n| {
            s.count += 1;
            s.total = s.total.saturating_add(n);
            s.longest = s.longest.max(n);
        });
        s
    }

    /// Calls `f` with the length of each argument [`Verb::args`] gives, in
    /// order, without building any.
    fn each_arg_len(&self, mut f: impl FnMut(usize)) {
        let prev = |p: &Option<String>| p.as_deref().map_or(NO_MANIFEST.len(), str::len);
        let pair = |a: &str, b: &str| a.len().saturating_add(1).saturating_add(b.len());
        match self {
            Verb::AptRefresh | Verb::AptPlanRepair => {}
            Verb::AptPlan(v)
            | Verb::AptPlanInstall(v)
            | Verb::AptUpgrade(v)
            | Verb::AptPlanSystem(v)
            | Verb::AptUpgradeSystem(v)
            | Verb::AptInstall(v)
            | Verb::DebInventory(v)
            | Verb::DebInstalled(v)
            | Verb::PathRead(v) => v.iter().for_each(|a| f(a.len())),
            Verb::AptKeep(p) | Verb::AptRepair(p) => p.iter().for_each(|(a, b)| f(pair(a, b))),
            Verb::NpmGlobal { package, version } => f(pair(package, version)),
            Verb::FileRead(crate::rootread::FileRead::File {
                account,
                owner,
                path,
            }) => {
                f("file".len());
                f(account.len());
                f(owner.len());
                f(path.len());
            }
            Verb::FileRead(crate::rootread::FileRead::DistInfo {
                account,
                owner,
                venv,
                package,
                held,
            }) => {
                f(if held.is_some() {
                    "dist-info-held".len()
                } else {
                    "dist-info".len()
                });
                f(account.len());
                f(owner.len());
                f(venv.len());
                f(package.len());
                held.iter().flatten().for_each(|p| f(p.len()));
            }
            Verb::ComposeStatus { file, services } => {
                f(file.len());
                services.iter().for_each(|a| f(a.len()));
            }
            Verb::ComposePull {
                file,
                config_sha256,
                services,
            }
            | Verb::ComposeUp {
                file,
                config_sha256,
                services,
            } => {
                f(file.len());
                f(config_sha256.len());
                services.iter().for_each(|a| f(a.len()));
            }
            Verb::Service { action, unit } => {
                f(action.as_str().len());
                f(unit.len());
            }
            Verb::JournalRead { unit, since } => {
                f(unit.len());
                f(since.to_string().len());
            }
            Verb::HostFacts => {}
            Verb::ProcRead(p) => f(p.len()),
            Verb::BackupKeep { key, run } => {
                f(key.len());
                f(run.len());
            }
            Verb::BackupApt {
                key,
                prev: p,
                packages: v,
            } => {
                f("apt".len());
                f(key.len());
                f(prev(p));
                v.iter().for_each(|a| f(a.len()));
            }
            Verb::BackupPath {
                key,
                prev: p,
                paths: v,
            } => {
                f("path".len());
                f(key.len());
                f(prev(p));
                v.iter().for_each(|a| f(a.len()));
            }
            Verb::BackupCompose {
                key,
                prev: p,
                file,
                services,
            } => {
                f("compose".len());
                f(key.len());
                f(prev(p));
                f(file.len());
                services.iter().for_each(|a| f(a.len()));
            }
            Verb::RestoreApt { key, manifest } => {
                f("apt".len());
                f(key.len());
                f(manifest.len());
            }
            Verb::RestorePath { key, manifest } => {
                f("path".len());
                f(key.len());
                f(manifest.len());
            }
            Verb::RestoreCompose { key, manifest } => {
                f("compose".len());
                f(key.len());
                f(manifest.len());
            }
            Verb::DiscardReplaced { key, manifest } => {
                f(key.len());
                f(manifest.len());
            }
        }
    }

    /// Whether a message for this verb carries an expected effect set
    /// (DESIGN 14.4: `apt-upgrade`, `apt-install` and `apt-repair` are
    /// checked against one). Every other verb's message must carry none.
    pub fn takes_effect_set(&self) -> bool {
        matches!(
            self,
            Verb::AptUpgrade(_)
                | Verb::AptUpgradeSystem(_)
                | Verb::AptInstall(_)
                | Verb::AptRepair(_)
        )
    }

    /// Whether a message for this verb may carry one: those that take one,
    /// and (review P325-C2) `restore apt`, whose effect set is then the
    /// restore the desk expects, from the host's state after the run's
    /// update to the backup: the wrapper refuses any other, before
    /// anything changes, and its hook holds the transaction to it under
    /// apt's lock.
    pub fn may_take_effect_set(&self) -> bool {
        self.takes_effect_set() || matches!(self, Verb::RestoreApt { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    fn key() -> String {
        format!("item1-sha256:{}", "0c".repeat(32))
    }

    /// `backup apt` takes at most [`MAX_BACKUP_PACKAGES`] packages, so its
    /// message stays within [`crate::message::MAX_ARGS`].
    #[test]
    fn backup_package_cap() {
        let names: Vec<String> = (0..=MAX_BACKUP_PACKAGES)
            .map(|i| format!("demo-{i:03}"))
            .collect();
        let mut args = s(&["apt", &key(), "none"]);
        args.extend(names[..MAX_BACKUP_PACKAGES].iter().cloned());
        assert_eq!(args.len(), crate::message::MAX_ARGS);
        assert!(Verb::parse("backup", &args).is_ok());
        args.push(names[MAX_BACKUP_PACKAGES].clone());
        assert_eq!(Verb::parse("backup", &args), Err(VerbError::BadArgument));
        // PLAN Task 27 Part D2a: as many paths, each of the longest.
        let paths: Vec<String> = (0..=MAX_BACKUP_PATHS)
            .map(|i| format!("/{i:03}{}", "a".repeat(251)))
            .collect();
        let mut args = s(&["path", &key(), "none"]);
        args.extend(paths[..MAX_BACKUP_PATHS].iter().cloned());
        assert!(Verb::parse("backup", &args).is_ok());
        args.push(paths[MAX_BACKUP_PATHS].clone());
        assert_eq!(Verb::parse("backup", &args), Err(VerbError::BadArgument));
    }

    /// PLAN Task 33 Batch 1: `journal-read <unit> <since>`.
    #[test]
    fn journal_read_grammar() {
        let ok = Verb::parse("journal-read", &s(&["demo.service", "1800000000"])).unwrap();
        assert_eq!(
            ok,
            Verb::JournalRead {
                unit: "demo.service".into(),
                since: 1_800_000_000
            }
        );
        assert_eq!(ok.args(), s(&["demo.service", "1800000000"]));
        for bad in [
            s(&["demo.service"]),
            s(&["demo.service", "0"]),
            s(&["demo.service", "01"]),
            s(&["demo.service", "-5"]),
            s(&["demo.service", "999999999999"]),
            s(&["demo.timer", "5"]),
            s(&["-demo.service", "5"]),
        ] {
            assert_eq!(
                Verb::parse("journal-read", &bad),
                Err(VerbError::BadArgument),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn round_trips() {
        for (name, args) in [
            ("apt-refresh", s(&[])),
            ("apt-plan", s(&["demo-tool", "libdemo1"])),
            ("apt-keep", s(&["demo-tool=1.2-1", "libdemo1=1:0.9"])),
            ("apt-plan-install", s(&["demo-new"])),
            ("apt-plan-repair", s(&[])),
            ("apt-repair", s(&[])),
            ("apt-repair", s(&["demo-tool=1.2-1", "libdemo1=1:0.9"])),
            ("npm-global", s(&["@demo/cli@2.0.1"])),
            (
                "compose-up",
                s(&["/srv/stack/compose.yaml", &"ab".repeat(32), "web", "db"]),
            ),
            // PLAN Task 27 Part D2b.
            ("compose-status", s(&["/srv/stack/compose.yaml", "web"])),
            (
                "compose-pull",
                s(&["/srv/stack/compose.yaml", &"ab".repeat(32), "Web_1"]),
            ),
            (
                "backup",
                s(&["compose", &key(), "none", "/srv/stack/compose.yaml", "web"]),
            ),
            (
                "backup",
                s(&[
                    "compose",
                    &key(),
                    &"ab".repeat(32),
                    "/srv/stack/compose.yaml",
                    "web",
                    "db",
                ]),
            ),
            ("restore", s(&["compose", &key(), &"ab".repeat(32)])),
            ("service", s(&["restart", "demo.service"])),
            ("service", s(&["restart-check", "demo.service"])),
            (
                "backup",
                s(&["apt", &key(), "none", "demo-tool", "libdemo1"]),
            ),
            ("backup", s(&["apt", &key(), &"ab".repeat(32), "demo-new"])),
            ("restore", s(&["apt", &key(), &"ab".repeat(32)])),
            // PLAN Task 27 Part D2a.
            (
                "backup",
                s(&["path", &key(), "none", "/opt/demo", "/srv/stack/.env"]),
            ),
            ("backup", s(&["path", &key(), &"ab".repeat(32), "/opt/x"])),
            ("restore", s(&["path", &key(), &"ab".repeat(32)])),
            ("discard-replaced", s(&[&key(), &"ab".repeat(32)])),
            // PLAN Task 33 Batch 3.
            ("proc-read", s(&["/usr/bin/demo-agent"])),
            ("proc-read", s(&["/opt/demo/"])),
            (
                "backup-keep",
                s(&[&key(), "0123456789abcdef0123456789abcdef"]),
            ),
            // PLAN Task 28 Part B2d.
            ("path-read", s(&["/home/demo/app", "/home/demo/cfg"])),
            // PLAN Task 28 Part B2d, second slice.
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "/home/demo/app/VERSION"]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo_tool.x-1",
                ]),
            ),
        ] {
            let v = Verb::parse(name, &args).unwrap();
            assert_eq!((v.name(), v.args()), (name, args));
        }
    }

    /// Review P211-C2: [`Verb::arg_count`] and [`Verb::arg_sizes`] read
    /// what [`Verb::args`] builds, for every variant, without building it;
    /// a verb made directly, not parsed, included.
    #[test]
    fn arg_sizes_match_the_built_arguments() {
        let sha = "ab".repeat(32);
        let pkgs = s(&["demo-tool", "libdemo1"]);
        let pairs = vec![
            ("demo-tool".to_owned(), "1.2-1".to_owned()),
            ("libdemo1".to_owned(), "1:0.9".to_owned()),
        ];
        let all = vec![
            Verb::AptRefresh,
            Verb::AptPlan(pkgs.clone()),
            Verb::AptPlanInstall(pkgs.clone()),
            Verb::AptPlanRepair,
            Verb::AptUpgrade(pkgs.clone()),
            Verb::AptPlanSystem(Vec::new()),
            Verb::AptPlanSystem(pkgs.clone()),
            Verb::AptUpgradeSystem(pkgs.clone()),
            Verb::AptRepair(pairs.clone()),
            Verb::AptInstall(pkgs.clone()),
            Verb::AptKeep(pairs),
            Verb::DebInventory(pkgs.clone()),
            Verb::DebInstalled(Vec::new()),
            Verb::DebInstalled(pkgs.clone()),
            Verb::PathRead(s(&["/home/demo/app"])),
            Verb::FileRead(crate::rootread::FileRead::File {
                account: "demo".into(),
                owner: "/home/demo/app".into(),
                path: "/home/demo/app/VERSION".into(),
            }),
            Verb::FileRead(crate::rootread::FileRead::DistInfo {
                account: "demo".into(),
                owner: "/home/demo/venv".into(),
                venv: "/home/demo/venv".into(),
                package: "demo-tool".into(),
                held: None,
            }),
            Verb::FileRead(crate::rootread::FileRead::DistInfo {
                account: "demo".into(),
                owner: "/home/demo/venv".into(),
                venv: "/home/demo/venv".into(),
                package: "demo-tool".into(),
                held: Some(s(&["demo-1.3.0.dist-info", "private"])),
            }),
            Verb::NpmGlobal {
                package: "@demo/cli".into(),
                version: "2.0.1".into(),
            },
            Verb::ComposeStatus {
                file: "/srv/stack/compose.yaml".into(),
                services: s(&["web", "db"]),
            },
            Verb::ComposePull {
                file: "/srv/stack/compose.yaml".into(),
                config_sha256: sha.clone(),
                services: s(&["web"]),
            },
            Verb::ComposeUp {
                file: "/srv/stack/compose.yaml".into(),
                config_sha256: sha.clone(),
                services: s(&["web", "db", "cache"]),
            },
            Verb::Service {
                action: ServiceAction::Restart,
                unit: "demo.service".into(),
            },
            Verb::JournalRead {
                unit: "demo.service".into(),
                since: 1_800_000_000,
            },
            Verb::HostFacts,
            Verb::ProcRead("/usr/bin/demo-agent".into()),
            Verb::ProcRead("/opt/demo/".into()),
            Verb::BackupKeep {
                key: key(),
                run: "0123456789abcdef0123456789abcdef".into(),
            },
            Verb::BackupApt {
                key: key(),
                prev: None,
                packages: pkgs.clone(),
            },
            Verb::BackupApt {
                key: key(),
                prev: Some(sha.clone()),
                packages: pkgs,
            },
            Verb::RestoreApt {
                key: key(),
                manifest: sha.clone(),
            },
            Verb::BackupPath {
                key: key(),
                prev: None,
                paths: s(&["/opt/demo"]),
            },
            Verb::RestorePath {
                key: key(),
                manifest: sha.clone(),
            },
            Verb::BackupCompose {
                key: key(),
                prev: Some(sha.clone()),
                file: "/srv/stack/compose.yaml".into(),
                services: s(&["web"]),
            },
            Verb::RestoreCompose {
                key: key(),
                manifest: sha.clone(),
            },
            Verb::DiscardReplaced {
                key: key(),
                manifest: sha,
            },
            // Not a verb `parse` gives: empty and repeated arguments.
            Verb::AptUpgrade(vec![String::new(); 70]),
        ];
        for v in &all {
            // A new variant must be added here and to the list above.
            match v {
                Verb::AptRefresh
                | Verb::AptPlan(_)
                | Verb::AptPlanInstall(_)
                | Verb::AptPlanRepair
                | Verb::AptUpgrade(_)
                | Verb::AptPlanSystem(_)
                | Verb::AptUpgradeSystem(_)
                | Verb::AptRepair(_)
                | Verb::AptInstall(_)
                | Verb::AptKeep(_)
                | Verb::DebInventory(_)
                | Verb::DebInstalled(_)
                | Verb::PathRead(_)
                | Verb::FileRead(_)
                | Verb::NpmGlobal { .. }
                | Verb::ComposeStatus { .. }
                | Verb::ComposePull { .. }
                | Verb::ComposeUp { .. }
                | Verb::Service { .. }
                | Verb::JournalRead { .. }
                | Verb::HostFacts
                | Verb::ProcRead(_)
                | Verb::BackupKeep { .. }
                | Verb::BackupApt { .. }
                | Verb::RestoreApt { .. }
                | Verb::BackupPath { .. }
                | Verb::RestorePath { .. }
                | Verb::BackupCompose { .. }
                | Verb::RestoreCompose { .. }
                | Verb::DiscardReplaced { .. } => {}
            }
            let built = v.args();
            assert_eq!(v.arg_count(), built.len(), "{v:?}");
            assert_eq!(
                v.arg_sizes(),
                ArgSizes {
                    count: built.len(),
                    total: built.iter().map(String::len).sum(),
                    longest: built.iter().map(String::len).max().unwrap_or(0),
                },
                "{v:?}"
            );
        }
    }

    #[test]
    fn unknown_verbs() {
        // Owner decision 50: `path-mounts` is gone.
        for name in [
            "",
            "apt",
            "APT-PLAN",
            "reboot",
            "exec",
            "test-echo",
            "path-mounts",
        ] {
            assert_eq!(Verb::parse(name, &[]), Err(VerbError::Unknown), "{name:?}");
        }
    }

    /// Options, `=`-smuggling and repeated or missing arguments.
    #[test]
    fn injection_refused() {
        for (name, args) in [
            ("apt-plan", s(&["-oAPT::Update::Pre-Invoke::=sh"])),
            ("apt-plan", s(&["--allow-downgrades"])),
            ("apt-plan", s(&["demo-tool=1.0"])),
            ("apt-plan", s(&["demo-tool", "-y"])),
            ("apt-plan", s(&["demo-tool", "demo-tool"])),
            ("apt-plan", s(&[])),
            ("apt-refresh", s(&["-o"])),
            ("apt-keep", s(&["demo-tool"])),
            ("apt-keep", s(&["demo-tool=1.0=2"])),
            ("apt-keep", s(&["-o=1.0"])),
            ("apt-keep", s(&[])),
            ("apt-plan-repair", s(&["demo-tool"])),
            ("apt-plan-install", s(&[])),
            ("apt-repair", s(&["demo-tool"])),
            ("apt-repair", s(&["libdemo1=1.0", "demo-tool=1.0"])),
            ("apt-repair", s(&["demo-tool=1.0", "demo-tool=1.1"])),
            ("npm-global", s(&["left-pad"])),
            ("npm-global", s(&["left-pad@^1.0.0"])),
            ("npm-global", s(&["--prefix=/tmp@1.0.0"])),
            ("npm-global", s(&["left-pad@1.0.0", "x@1.0.0"])),
            ("service", s(&["reload", "demo.service"])),
            ("service", s(&["restart", "-.mount"])),
            ("service", s(&["restart", "--now"])),
            ("compose-up", s(&["--build"])),
            (
                "compose-up",
                s(&["/srv/stack/compose.yaml", &"AB".repeat(32), "web"]),
            ),
            (
                "compose-up",
                s(&["/srv/stack/compose.yaml", &"ab".repeat(32), "--build"]),
            ),
            (
                "compose-pull",
                s(&["/srv/stack/compose.yaml", &"ab".repeat(32), "web", "web"]),
            ),
            (
                "compose-up",
                s(&["/srv/stack/compose.yaml", &"ab".repeat(32)]),
            ),
            // P177: mutations require the backup config hash before services.
            ("compose-up", s(&["/srv/stack/compose.yaml", "--build"])),
            ("compose-up", s(&["/srv/stack/compose.yaml"])),
            ("compose-up", s(&["web", "db"])),
            ("compose-status", s(&["compose.yaml", "web"])),
            ("compose-status", s(&["/srv/../etc/compose.yaml", "web"])),
            (
                "compose-pull",
                s(&["/srv/stack/compose.yaml", "web", "web"]),
            ),
            ("compose-pull", s(&["-f", "/srv/stack/compose.yaml", "web"])),
            (
                "backup",
                s(&["compose", &key(), "none", "/srv/stack/compose.yaml"]),
            ),
            ("backup", s(&["compose", &key(), "none", "web"])),
            (
                "backup",
                s(&["compose", &key(), "none", "/srv/c.yaml", "-d"]),
            ),
            ("restore", s(&["compose", &key()])),
            ("restore", s(&["compose", &key(), "none"])),
            // PLAN Task 27 Part D1: the kind, the key, the manifest, the
            // packages.
            ("backup", s(&[])),
            ("backup", s(&["apt", &key(), "none"])),
            ("backup", s(&["path", &key(), "none", "demo-tool"])),
            ("backup", s(&["apt", "apt:demo-tool", "none", "demo-tool"])),
            ("backup", s(&["apt", &key(), "None", "demo-tool"])),
            ("backup", s(&["apt", &key(), &"AB".repeat(32), "demo-tool"])),
            (
                "backup",
                s(&["apt", &key(), "none", "demo-tool", "demo-tool"]),
            ),
            ("backup", s(&["apt", &key(), "none", "-o"])),
            ("restore", s(&["apt", &key()])),
            ("restore", s(&["apt", &key(), "none"])),
            (
                "restore",
                s(&["apt", &key(), &"ab".repeat(32), "demo-tool"]),
            ),
            ("restore", s(&["npm", &key(), &"ab".repeat(32)])),
            // PLAN Task 27 Part D2a: the path kind and `discard-replaced`.
            ("backup", s(&["path", &key(), "none"])),
            ("backup", s(&["path", &key(), "none", "opt/demo"])),
            ("backup", s(&["path", &key(), "none", "/opt/demo/"])),
            ("backup", s(&["path", &key(), "none", "/opt/../etc"])),
            ("backup", s(&["path", &key(), "none", "-o"])),
            ("backup", s(&["path", &key(), "none", "/opt/a", "/opt/a"])),
            ("backup", s(&["path", &key(), "none", "/opt/a", "/opt/a/b"])),
            ("backup", s(&["path", &key(), "none", "/opt/a/b", "/opt/a"])),
            ("backup", s(&["apt", &key(), "none", "/opt/a"])),
            ("backup", s(&["npm", &key(), "none", "/opt/a"])),
            ("restore", s(&["path", &key()])),
            ("restore", s(&["path", &key(), "none"])),
            ("discard-replaced", s(&[&key()])),
            ("discard-replaced", s(&["path", &key(), &"ab".repeat(32)])),
            // PLAN Task 33 Batch 3.
            ("proc-read", s(&[])),
            ("proc-read", s(&["bin/demo"])),
            ("proc-read", s(&["/"])),
            ("proc-read", s(&["/opt/../etc"])),
            ("proc-read", s(&["/a", "/b"])),
            ("backup-keep", s(&[])),
            ("backup-keep", s(&["not a key"])),
            ("backup-keep", s(&[&key()])),
            ("backup-keep", s(&[&key(), "not/a run"])),
            ("discard-replaced", s(&[&key(), "none"])),
            // PLAN Task 28 Part B2d: paths only, sorted, distinct, none
            // within another, none refused.
            ("path-read", s(&[])),
            ("path-read", s(&["-o"])),
            ("path-read", s(&["home/demo/app"])),
            ("path-read", s(&["/home/demo/b", "/home/demo/a"])),
            ("path-read", s(&["/home/demo/a", "/home/demo/a/b"])),
            ("path-read", s(&["/home/demo"])),
            ("path-read", s(&["/home/demo/.ssh"])),
            ("path-read", s(&["/etc/update-desk/request-key"])),
            ("path-read", s(&["/home/demo/../x"])),
            // PLAN Task 28 Part B2d, second slice: a form, then readable
            // paths and a project name.
            ("file-read", s(&[])),
            (
                "file-read",
                s(&["/home/demo/app", "/home/demo/app/VERSION"]),
            ),
            ("file-read", s(&["file", "demo", "/home/demo/app"])),
            (
                "file-read",
                s(&[
                    "file",
                    "demo",
                    "/home/demo/app",
                    "/home/demo/app/VERSION",
                    "x",
                ]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "/etc/shadow"]),
            ),
            (
                "file-read",
                s(&[
                    "file",
                    "demo",
                    "/home/demo/app",
                    "/etc/update-desk/request-key",
                ]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "/home/demo/.ssh/id"]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "/proc/self/environ"]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "home/demo/x"]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/home/demo/app", "/home/demo/../x"]),
            ),
            (
                "file-read",
                s(&["file", "demo", "/root", "/home/demo/app/VERSION"]),
            ),
            (
                "file-read",
                s(&["dist-info", "demo", "/home/demo/venv", "/home/demo/venv"]),
            ),
            // Review P246-C4: the held form's patterns are canonical,
            // sorted and each once.
            (
                "file-read",
                s(&[
                    "dist-info-held",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo-tool",
                    "private",
                    "demo-1.3.0.dist-info",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info-held",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo-tool",
                    "private",
                    "private",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info-held",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo-tool",
                    "Private",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info-held",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo-tool",
                    "/private/",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info-held",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "demo-tool",
                    "a/../b",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "-x",
                ]),
            ),
            (
                "file-read",
                s(&[
                    "dist-info",
                    "demo",
                    "/home/demo/venv",
                    "/home/demo/venv",
                    "a/b",
                ]),
            ),
            (
                "file-read",
                s(&["other", "/home/demo/app", "/home/demo/app/VERSION"]),
            ),
            // Review P238: an account name, as an enrolment takes one.
            (
                "file-read",
                s(&["file", "Demo", "/home/demo/app", "/home/demo/app/VERSION"]),
            ),
            (
                "file-read",
                s(&["file", "", "/home/demo/app", "/home/demo/app/VERSION"]),
            ),
            (
                "file-read",
                s(&["file", "../x", "/home/demo/app", "/home/demo/app/VERSION"]),
            ),
        ] {
            assert_eq!(
                Verb::parse(name, &args),
                Err(VerbError::BadArgument),
                "{name} {args:?}"
            );
        }
    }
}
