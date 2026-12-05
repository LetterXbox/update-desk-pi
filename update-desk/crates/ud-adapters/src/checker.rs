//! The card checker's acquisition (DESIGN 14.2; PLAN Task 25): the live
//! evidence `ud_core::checker` evaluates.
//!
//! [`acquire`] asks evaluation what it needs next ([`needs`]) and reads
//! only that: the registry executable's path facts before any reader
//! runs, the upstream before the installed version, the host facts last.
//! What it reads, and how:
//! - the upstream through [`crate::checker_fetch::CheckerHttp`] (the 7.8
//!   policy with the checker's redirects, timeout and caps); an
//!   `apt_candidate` from the host's `apt-cache policy`, which only reads;
//!   each body's SHA-256 is kept, not the body;
//! - the installed reader once: a `registry_version` program at the path
//!   the path facts vouched for, with stdin closed, a cleared environment,
//!   a 10-second timeout and a 64 KiB cap; a `file_version` file through
//!   the read contract; another built-in template as the check runs it;
//! - the host facts over the host's transport as its account, without
//!   root: `id -un`, `getent passwd`, `dpkg-query -W`, `-L` and `-S`,
//!   `systemctl show`, `dpkg --verify`, `apt-cache policy`, `ss -Htlnp`
//!   and `/proc/<pid>/cgroup` for the account's own processes, and path
//!   facts through the read contract;
//! - another enrolled account's user manager (its services, a user-level
//!   item's health unit) and its listening sockets through that account's
//!   own login from the host card (PLAN Task 27), once `id -un` through
//!   the login has answered with the account's name. Their unit files are
//!   still read as the transport account, through its read helper.
//!
//! Part D2c acquires wrapper evidence through `checker_root`: system-unit
//! sockets, Compose state and saved-deb inventory. Scheduled runs also
//! keep installed repository versions. Missing signing access leaves the
//! corresponding facts unavailable.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use ud_core::catalog::UpstreamAdapter;
use ud_core::checker::{
    self, AccountFact, AptRestoreFact, BodyHash, CheckInput, CheckResult, EnvFileRef, ExecCommand,
    ExecutableFacts, HostFacts, InputFile, InputKind, InstalledOutcome, InstalledRead,
    LaunchInputs, Listener, ListenerFacts, Need, PackageFact, PackageUnits, PathFact, PathKind,
    PathOwner, PidCgroup, ReadState, ServiceFacts, ServiceUnit, UnitFact, UnitFacts,
    UpstreamOutcome, UpstreamRead, Walk, walk,
};
use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::machine::{FileParser, InstalledReader, MachineSections, Update, UpstreamSource};
use ud_core::templates::{ProbeRegistry, Rendered, Template, render};
use ud_core::version::Release;
use ud_read::{Extract, Failure, Kind, Op, OpResult, Outcome};
use ud_root_proto::grammar::{show_list, show_path_ok};

use crate::checker_fetch::{CheckerHttp, HTTP_JSON_MAX_BYTES};
use crate::fetch::{FetchError, HttpFetch, HttpResponse};
use crate::helper::{StagedHelper, sha256_hex};
use crate::readers::Reader;
use crate::transport::{CmdOutput, FixedEnv, Transport};
use crate::upstream::{Endpoints, fetch_upstream};

mod account;

/// A `registry_version` read (DESIGN 14.2 step 2).
pub const REGISTRY_TIMEOUT: Duration = Duration::from_secs(10);
pub const REGISTRY_OUTPUT: usize = 64 * 1024;
/// The installed reader's output kept with the evidence.
pub const OUTPUT_KEPT: usize = 64 * 1024;
/// A `file_version` file is at most this large (**designer's call**).
pub const FILE_VERSION_CAP: u64 = 64 * 1024;
/// A host command's output cap.
const HOST_OUTPUT: usize = 4 * 1024 * 1024;
/// A registry manifest and a registry token (**designer's calls**).
pub const MANIFEST_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const TOKEN_MAX_BYTES: usize = 64 * 1024;

/// The parsers acquisition uses, with their versions (stored with the
/// input).
pub const PARSERS: [(&str, &str); 12] = [
    ("path-facts", "1"),
    ("dpkg-query-w", "1"),
    ("dpkg-query-l", "1"),
    ("dpkg-query-s", "1"),
    ("systemctl-show", "5"),
    ("systemctl-list", "1"),
    ("dpkg-verify", "1"),
    ("apt-cache-policy", "1"),
    ("ss", "1"),
    ("proc-cgroup", "1"),
    ("getent-passwd", "1"),
    ("registry-manifest", "1"),
];

/// What acquisition reads through.
pub struct CheckerDeps<'a> {
    pub transport: &'a dyn Transport,
    /// The upstream client (14.2 step 3).
    pub upstream: &'a CheckerHttp,
    /// For an installed `http_json_version` reader: the service's own
    /// endpoint, read as the check reads it.
    pub installed_fetch: &'a dyn HttpFetch,
    pub endpoints: &'a Endpoints,
    pub env: &'a FixedEnv,
    /// Each host command's timeout.
    pub timeout: Duration,
    /// Applied to reader output before it is kept.
    pub redact: &'a (dyn Fn(&str) -> String + Send + Sync),
    /// Where this acquisition counts what it did, for tests and
    /// diagnostics; `None` to count nothing.
    pub stats: Option<&'a AcquireStats>,
    pub wrapper: Option<crate::checker_root::WrapperAccess<'a>>,
    /// Runs a card's approved `command` check (DESIGN 15.2.3, 15.2.7);
    /// `None`: no command check runs, and step 8 says *Needs your
    /// approval*.
    pub command: Option<&'a dyn CommandChecks>,
}

/// Runs a card's `command` check once, as the item's enrolled account,
/// under the owner's live approval of exactly that argv (DESIGN 15.2.3,
/// 15.2.7, 15.2.9's table).
#[async_trait::async_trait]
pub trait CommandChecks: Send + Sync {
    /// `argv` through `login`, the account's own login on `host`, for the
    /// record as `seen` binds it. `None` when no live approval covers it:
    /// nothing is sent.
    async fn run(
        &self,
        host: &HostSpec,
        login: &HostSpec,
        seen: &ud_core::approval::Binding,
        argv: &[String],
    ) -> Option<checker::CommandFact>;
}

/// What one acquisition did, counted as it runs (never stored).
#[derive(Debug, Default)]
pub struct AcquireStats {
    /// Reads asked again alone after a batch refused them as too large
    /// (review P136-C6).
    pub single_read_retries: std::sync::atomic::AtomicUsize,
}

/// The host a card is checked on, its staged read helper, the per-user
/// accounts' own logins to it (PLAN Task 27), by account name, and the
/// read helper staged in each of those accounts' own cache (PLAN Task 33
/// Batch 6).
pub struct CheckTarget<'a> {
    pub host: &'a HostSpec,
    pub staged: Option<StagedHelper>,
    pub logins: Vec<(String, HostSpec)>,
    pub account_staged: Vec<AccountHelper>,
    /// Whether `host` is an enrolled per-user account's own login, where
    /// a program reader may run; otherwise it is system context (DESIGN
    /// 15.3's reader boundary).
    pub account_context: bool,
    /// The machine an account's read is admitted on: read again through
    /// the control login before any account login is used.
    pub account_machine: AccountMachine,
}

/// The read helper staged in an account's own cache, with the login key
/// it was staged under (DESIGN 15.2.4): used only while the host card's
/// login for the account still offers that key, on the machine the
/// target's [`AccountMachine`] names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountHelper {
    pub account: String,
    pub login_key_id: String,
    pub staged: StagedHelper,
}

/// The desk's own machine id and the host's current one, as SHA-256
/// (DESIGN 15.2.4); `None` where unknown, which refuses every account read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountMachine {
    pub desk: Option<String>,
    pub recorded: Option<String>,
}

impl<'a> CheckTarget<'a> {
    /// `host`, with the per-user logins its host card states.
    pub fn of(host: &'a HostSpec, staged: Option<StagedHelper>) -> CheckTarget<'a> {
        let logins = host
            .accounts
            .iter()
            .filter_map(|a| Some((a.user.clone(), host.login_as(&a.user)?)))
            .collect();
        CheckTarget {
            host,
            staged,
            logins,
            account_staged: Vec::new(),
            account_context: false,
            account_machine: AccountMachine::default(),
        }
    }

    /// With the read helpers staged in its accounts' own caches, used only
    /// on `machine`.
    pub fn with_accounts(
        mut self,
        staged: Vec<AccountHelper>,
        machine: AccountMachine,
    ) -> CheckTarget<'a> {
        self.account_staged = staged;
        self.account_machine = machine;
        self
    }

    fn login(&self, account: &str) -> Option<&HostSpec> {
        self.logins
            .iter()
            .find(|(a, _)| a == account)
            .map(|(_, s)| s)
    }
}

/// Acquires what evaluation needs, then evaluates. Each kind of evidence
/// is acquired at most once.
pub async fn acquire(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    input: CheckInput,
) -> (CheckInput, CheckResult) {
    acquire_mode(deps, target, input, false).await
}

/// As [`acquire`], for a scheduled check or not.
async fn acquire_mode(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    mut input: CheckInput,
    scheduled: bool,
) -> (CheckInput, CheckResult) {
    let reg = ProbeRegistry::builtin();
    let mut done: Vec<Need> = Vec::new();
    let mut route: Option<account::Route> = None;
    while let Some(need) = checker::needs(&input, &reg) {
        if done.contains(&need) {
            break;
        }
        done.push(need);
        let Ok(parsed) = checker::parse_card(&input, &reg) else {
            break;
        };
        let m = &parsed.machine;
        if route.is_none() && need != Need::Upstream {
            let e = parsed.enrolment.as_ref().map(|(_, e)| e);
            route = Some(account::settle(deps, target, m, e).await);
        }
        let settled = match &route {
            Some(account::Route::Account(a)) => Some(a.as_ref()),
            _ => None,
        };
        let refused = match &route {
            Some(account::Route::Refused(c)) => Some(*c),
            _ => None,
        };
        let account_target = settled.map(|a| a.target(target));
        let read_target = account_target.as_ref().unwrap_or(target);
        match need {
            Need::Executable => {
                input.parser("path-facts", "1");
                input.evidence.executable = Some(match refused {
                    Some(c) => ExecutableFacts {
                        search_path: Vec::new(),
                        paths: Vec::new(),
                        error: Some(c.to_owned()),
                    },
                    None => executable_facts(deps, read_target, m).await,
                });
            }
            Need::Upstream => {
                if matches!(m.upstream.source, UpstreamSource::AptCandidate { .. }) {
                    input.parser("apt-cache-policy", "1");
                }
                if matches!(m.upstream.source, UpstreamSource::ContainerRegistry { .. }) {
                    input.parser("registry-manifest", "1");
                }
                input.evidence.upstream = Some(upstream_read(deps, target, m).await);
            }
            Need::Installed => {
                let exe = input.evidence.executable.clone();
                let roots = parsed
                    .enrolment
                    .as_ref()
                    .map(|(_, e)| e.exploration_roots.clone())
                    .unwrap_or_default();
                let deny = reader_policy(input.authored_by, &input.denylist, &roots);
                input.evidence.installed = Some(match refused {
                    Some(c) => InstalledRead {
                        target: format!("{} {}", target.host.id, c),
                        program: None,
                        output: String::new(),
                        outcome: InstalledOutcome::Failed {
                            class: c.to_owned(),
                        },
                        source: ud_core::evidence::ReadingSource::Transport {
                            wrapperless_policy_rev: None,
                        },
                    },
                    None => {
                        let item = parsed.enrolment.as_ref().map(|(rev, enrolment)| {
                            crate::checker_root::WrapperItem {
                                record_id: &parsed.record.id,
                                rev: *rev,
                                enrolment,
                            }
                        });
                        installed_read(deps, read_target, m, exe.as_ref(), &reg, deny, item).await
                    }
                });
            }
            Need::HostFacts => {
                for (p, v) in PARSERS {
                    if !matches!(p, "registry-manifest") {
                        input.parser(p, v);
                    }
                }
                let account = parsed.enrolment.as_ref().map(|(_, e)| e.clone());
                let mut facts = host_facts(deps, target, m, account.as_ref(), settled).await;
                // Signed under the revision the check was prepared with
                // (review P196-C1).
                if let (Some(access), Some((rev, enrolment))) = (&deps.wrapper, &parsed.enrolment) {
                    crate::checker_root::acquire(
                        access,
                        deps.transport,
                        target.host,
                        &parsed.record.id,
                        m,
                        (*rev, enrolment),
                        scheduled,
                        &mut facts,
                    )
                    .await;
                    input.parser("wrapper-evidence", "1");
                }
                let identity_ok = matches!(facts.item_identity, Some(Ok(())));
                let item_account = parsed
                    .enrolment
                    .as_ref()
                    .and_then(|(_, e)| checker::item_account(m, &facts, e).ok());
                input.evidence.host = Some(facts);
                let seven = checker::evaluate(&input, &reg)
                    .steps
                    .get(6)
                    .is_some_and(|s| matches!(s.outcome, checker::StepOutcome::Pass));
                if let (Some(runner), Some(cmd), Some((rev, _))) =
                    (deps.command, &m.health.command, &parsed.enrolment)
                    && seven
                    && identity_ok
                    && let Some(checker::ItemAccount::User(name)) = item_account
                    && let Some(login) = target.login(&name)
                {
                    let seen = ud_core::approval::Binding {
                        record_id: parsed.record.id.clone(),
                        card_sha256: ud_core::click::card_sha256(&parsed.record),
                        host_id: target.host.id.clone(),
                        enrolment_rev: *rev,
                        account: name,
                    };
                    if let Some(fact) = runner.run(target.host, login, &seen, &cmd.argv).await
                        && let Some(f) = input.evidence.host.as_mut()
                    {
                        f.checks.get_or_insert_default().command = Some(fact);
                    }
                }
                if let (Some(h), Some((_, enrolment))) = (&m.health.http, &parsed.enrolment)
                    && seven
                {
                    let read = http_check(&enrolment.destination, h).await;
                    if let Some(f) = input.evidence.host.as_mut() {
                        f.checks.get_or_insert_default().http = Some(read);
                    }
                }
            }
        }
    }
    let result = checker::evaluate(&input, &reg);
    (input, result)
}

/// Step 8's `http` check (DESIGN 15.2.7): the desk's own fetch of the
/// card's URL at the enrolled destination, as the run's verification
/// fetches it (14.5 step 4); a local host's at the loopback. It is sent
/// only once steps 1 to 7 pass on the facts acquired, so the port is one
/// step 7 showed the item's unit listens on. No answer is unavailable,
/// never a failure of the check.
async fn http_check(
    destination: &ud_core::enrolment::Destination,
    h: &ud_core::machine::HttpCheck,
) -> checker::CheckRead {
    let address = match destination {
        ud_core::enrolment::Destination::Ssh { address, .. } => address.clone(),
        ud_core::enrolment::Destination::Local => "127.0.0.1".to_owned(),
    };
    match crate::health::http_get(&address, h.port, &h.path, crate::health::HTTP_TIMEOUT).await {
        Ok(a) => match crate::health::http_verdict(&a, &h.expect) {
            Ok(()) => checker::CheckRead::Pass,
            Err(reason) => checker::CheckRead::Fail { reason },
        },
        Err(e) => checker::CheckRead::Unavailable {
            reason: format!("the health URL did not answer: {e}"),
        },
    }
}

fn reader<'a>(deps: &'a CheckerDeps<'_>, target: &'a CheckTarget<'_>) -> Reader<'a> {
    Reader {
        transport: deps.transport,
        host: target.host,
        staged: target.staged.clone(),
        env: deps.env,
        timeout: deps.timeout,
        deny: None,
    }
}

/// The component a reader builds from the card's grammar-checked package
/// name, held to the owner's patterns only (review P246-C6): a Homebrew
/// formula's `Cellar/<formula>` and `opt/<formula>`, a cask's
/// `Caskroom/<cask>`, a venv's `<name>-<version>.dist-info`.
pub fn exempt_of(r: &InstalledReader) -> Vec<crate::readers::Exempt> {
    use crate::readers::Exempt;
    let after = |parent: &str, name: &str| Exempt::After {
        parent: parent.to_owned(),
        name: name.to_owned(),
    };
    match r {
        InstalledReader::Template(Template::BrewFormulaVersion { formula, .. }) => {
            vec![after("Cellar", formula), after("opt", formula)]
        }
        InstalledReader::Template(Template::BrewCaskVersion { cask, .. }) => {
            vec![after("Caskroom", cask)]
        }
        InstalledReader::PipMetadata { package, .. } => vec![Exempt::DistInfo {
            package: package.clone(),
        }],
        _ => Vec::new(),
    }
}

/// The policy an installed read is held to: for an assistant card, the
/// built-in patterns and the owner's (`owner`) for the host, over its
/// enrolled exploration `roots` (review P250-C2); `None` for an owner's
/// card (owner decision 53, review P244-C3). Patterns that do not parse
/// leave the built-in ones, never none.
pub fn reader_policy(
    author: checker::Author,
    owner: &[String],
    roots: &[String],
) -> Option<crate::readers::ReadPolicy> {
    use ud_core::denylist::Denylist;
    match author {
        checker::Author::Owner => None,
        checker::Author::Assistant => Some(crate::readers::ReadPolicy::new(
            Denylist::new(owner).unwrap_or_else(|_| Denylist::builtin()),
            roots,
        )),
    }
}

// ---------------------------------------------------------------------------
// Path facts

fn kind_of(k: Kind) -> PathKind {
    match k {
        Kind::File => PathKind::File,
        Kind::Dir => PathKind::Dir,
        Kind::Symlink => PathKind::Symlink,
        Kind::Other => PathKind::Other,
    }
}

/// Reads, through the read contract from `/`, every fact the walks of
/// `wanted` need ([`walk`]): `/`, each component, each link and its
/// target. A few rounds, each one request for the stats and one for the
/// links they found.
pub async fn path_facts(r: &Reader<'_>, wanted: &[String]) -> Result<Vec<PathFact>, String> {
    path_facts_from(r, wanted, Vec::new()).await
}

/// As [`path_facts`], adding to facts already read.
pub async fn path_facts_from(
    r: &Reader<'_>,
    wanted: &[String],
    facts: Vec<PathFact>,
) -> Result<Vec<PathFact>, String> {
    path_facts_sized(r, wanted, facts, &mut BTreeMap::new()).await
}

/// As [`path_facts_from`], also noting each regular file's size in
/// `sizes`, for acquisition only (never stored).
async fn path_facts_sized(
    r: &Reader<'_>,
    wanted: &[String],
    mut facts: Vec<PathFact>,
    sizes: &mut BTreeMap<String, u64>,
) -> Result<Vec<PathFact>, String> {
    for _ in 0..(checker::MAX_LINKS * 4 + 8) {
        let need: BTreeSet<String> = wanted
            .iter()
            .filter_map(|p| match walk(p, &facts) {
                Walk::NeedFact(x) => Some(x),
                _ => None,
            })
            .collect();
        if need.is_empty() {
            return Ok(facts);
        }
        let rel = |p: &str| p.trim_start_matches('/').to_owned();
        let ops: Vec<Op> = need.iter().map(|p| Op::Stat { path: rel(p) }).collect();
        let results = r.ask("/", ops).await.map_err(|e| {
            match e {
                crate::readers::ReadError::Helper(crate::helper::HelperError::Unstaged) => {
                    "reader_unavailable"
                }
                ref other => crate::readers::failure_class(other),
            }
            .to_owned()
        })?;
        let mut links = Vec::new();
        for (p, res) in need.iter().zip(results) {
            if let OpResult::Ok(Outcome::Entry(e)) = &res
                && e.kind == Kind::File
            {
                sizes.insert(p.clone(), e.size);
            }
            let fact = match res {
                OpResult::Ok(Outcome::Entry(e)) => PathFact {
                    path: p.clone(),
                    kind: kind_of(e.kind),
                    uid: e.uid,
                    mode: e.mode,
                    target: None,
                },
                OpResult::Err(Failure::NotFound) => PathFact {
                    path: p.clone(),
                    kind: PathKind::Missing,
                    uid: None,
                    mode: None,
                    target: None,
                },
                _ => PathFact {
                    path: p.clone(),
                    kind: PathKind::Unreadable,
                    uid: None,
                    mode: None,
                    target: None,
                },
            };
            if fact.kind == PathKind::Symlink {
                links.push(facts.len());
            }
            facts.push(fact);
        }
        if !links.is_empty() {
            let ops: Vec<Op> = links
                .iter()
                .map(|i| Op::Readlink {
                    path: rel(&facts[*i].path),
                })
                .collect();
            let results = r
                .ask("/", ops)
                .await
                .map_err(|e| crate::readers::failure_class(&e).to_owned())?;
            for (i, res) in links.into_iter().zip(results) {
                match res {
                    OpResult::Ok(Outcome::Link { target }) => facts[i].target = Some(target),
                    _ => facts[i].kind = PathKind::Unreadable,
                }
            }
        }
    }
    Err("too many path rounds".into())
}

async fn executable_facts(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
) -> ExecutableFacts {
    let Some(spec) = checker::program_spec(m) else {
        return ExecutableFacts {
            search_path: Vec::new(),
            paths: Vec::new(),
            error: Some("no program to search for".into()),
        };
    };
    let wanted: Vec<String> = spec
        .search
        .iter()
        .map(|d| format!("{d}/{}", spec.program))
        .collect();
    match path_facts(&reader(deps, target), &wanted).await {
        Ok(paths) => ExecutableFacts {
            search_path: spec.search,
            paths,
            error: None,
        },
        Err(e) => ExecutableFacts {
            search_path: spec.search,
            paths: Vec::new(),
            error: Some(e),
        },
    }
}

// ---------------------------------------------------------------------------
// The upstream read

/// Records every body it returns, by hash, and applies a cap.
struct Hashing<'a> {
    inner: &'a dyn HttpFetch,
    cap: Option<usize>,
    bodies: std::sync::Mutex<Vec<BodyHash>>,
}

impl Hashing<'_> {
    /// Records `r`'s body for `url`.
    fn keep(&self, url: &str, r: &HttpResponse) {
        self.bodies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(BodyHash {
                url: url.to_owned(),
                sha256: sha256_hex(&r.body),
                bytes: r.body.len() as u64,
            });
    }
}

#[async_trait::async_trait]
impl HttpFetch for Hashing<'_> {
    async fn get(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        let cap = self.cap.map_or(max_bytes, |c| c.min(max_bytes));
        let r = self.inner.get(url, accept, cap).await?;
        self.keep(url, &r);
        Ok(r)
    }

    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        let cap = self.cap.map_or(max_bytes, |c| c.min(max_bytes));
        let r = self.inner.get_admitted(url, accept, cap, admit).await?;
        self.keep(url, &r);
        Ok(r)
    }
}

/// Each adapter's body cap under the checker (DESIGN 14.2 step 3):
/// `http_json_version` 2 MiB; the others keep their own (npm 32 MiB).
pub fn upstream_cap(source: &UpstreamSource) -> Option<usize> {
    match source {
        UpstreamSource::HttpJsonVersion { .. } => Some(HTTP_JSON_MAX_BYTES),
        UpstreamSource::ContainerRegistry { .. } => Some(MANIFEST_MAX_BYTES),
        _ => None,
    }
}

/// The card's upstream read under the checker's policy (step 3).
/// The upstream read (14.2 step 3), with the source of the reader that
/// performed it (review P305-C1): a registry or web source is the desk's
/// own fetch; `apt_candidate` runs `apt-cache policy` through the host's
/// login (desk-side on the desk's own machine).
pub async fn upstream_read(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
) -> UpstreamRead {
    use ud_core::evidence::ReadingSource;
    let up = &m.upstream;
    let adapter = up.source.name().to_owned();
    let through_login = if target.host.transport == ud_core::hosts::Transport::Local {
        ReadingSource::Desk
    } else {
        ReadingSource::Transport {
            wrapperless_policy_rev: None,
        }
    };
    let failed =
        |source: ReadingSource, target: String, bodies: Vec<BodyHash>, class: &str| UpstreamRead {
            adapter: adapter.clone(),
            target,
            bodies,
            outcome: UpstreamOutcome::Failed {
                class: class.to_owned(),
            },
            source,
        };
    let fetched =
        |source: ReadingSource, target: String, bodies: Vec<BodyHash>, releases: Vec<Release>| {
            UpstreamRead {
                adapter: adapter.clone(),
                target,
                bodies,
                outcome: UpstreamOutcome::fetched(up, &releases),
                source,
            }
        };
    let desk = ReadingSource::Desk;
    let v1 = match &up.source {
        UpstreamSource::NpmRegistry { package } => Some(UpstreamAdapter::NpmRegistry {
            package: package.clone(),
        }),
        UpstreamSource::Pypi { package } => Some(UpstreamAdapter::Pypi {
            package: package.clone(),
        }),
        UpstreamSource::GithubReleases { owner, repo, .. } => {
            Some(UpstreamAdapter::GithubReleases {
                repo: format!("{owner}/{repo}"),
            })
        }
        UpstreamSource::HttpJsonVersion { url, pointer } => Some(UpstreamAdapter::HttpJson {
            url: url.clone(),
            pointer: pointer.clone(),
        }),
        UpstreamSource::AptCandidate { .. } | UpstreamSource::ContainerRegistry { .. } => None,
    };
    if let Some(a) = v1 {
        let h = Hashing {
            inner: deps.upstream,
            cap: upstream_cap(&up.source),
            bodies: std::sync::Mutex::new(Vec::new()),
        };
        let r = fetch_upstream(&a, &h, deps.endpoints).await;
        let bodies = h
            .bodies
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The desk's own fetch.
        if r.state != ObsState::Fetched {
            return failed(
                desk,
                r.target,
                bodies,
                r.error_class.as_deref().unwrap_or("fetch_failed"),
            );
        }
        let releases = match &up.source {
            UpstreamSource::GithubReleases {
                tag_pattern: Some(p),
                ..
            } => match github_tagged(&r.raw, p) {
                Some(rel) => rel,
                None => return failed(desk, r.target, bodies, "parse"),
            },
            _ => r.releases,
        };
        return fetched(desk, r.target, bodies, releases);
    }
    match &up.source {
        UpstreamSource::AptCandidate { package } => {
            let argv = argv(&["apt-cache", "policy", "--", package]);
            let target_s = format!("{} apt-cache policy {package}", target.host.id);
            match run(deps, target.host, &argv).await {
                Ok(out) if out.code == Some(0) => {
                    let bodies = vec![BodyHash {
                        url: format!("apt-cache policy {package}"),
                        sha256: sha256_hex(out.stdout.as_bytes()),
                        bytes: out.stdout.len() as u64,
                    }];
                    let policy = parse_apt_policy(&out.stdout);
                    let releases = policy
                        .get(package.as_str())
                        .and_then(|p| p.candidate.clone())
                        .map(|v| vec![Release::new(&v)])
                        .unwrap_or_default();
                    fetched(through_login, target_s, bodies, releases)
                }
                Ok(out) => failed(through_login, target_s, vec![], &exit_class(&out)),
                Err(class) => failed(through_login, target_s, vec![], &class),
            }
        }
        UpstreamSource::ContainerRegistry { image, tag } => {
            match registry_digest(deps.upstream, image, tag).await {
                Ok((url, digest, bodies)) => {
                    let mut r = Release::new(&digest);
                    r.tags = vec![tag.clone()];
                    let channel_ok = vec![r];
                    // The registry, fetched by the desk.
                    fetched(desk, url, bodies, channel_ok)
                }
                Err((url, bodies, class)) => failed(desk, url, bodies, &class),
            }
        }
        _ => unreachable!("v1 adapters are handled above"),
    }
}

/// Releases from GitHub's stored projection whose tag matches the card's
/// `tag_pattern`; the one group is the version.
fn github_tagged(projection: &[u8], pattern: &str) -> Option<Vec<Release>> {
    // Validated as one group of at most 200 bytes when the card parsed.
    let re = ud_core::templates::Parser::Regex {
        pattern: pattern.to_owned(),
    };
    let entries: Vec<serde_json::Value> = serde_json::from_slice(projection).ok()?;
    let mut out = Vec::new();
    for e in entries {
        if e.get("draft").and_then(serde_json::Value::as_bool) == Some(true) {
            continue;
        }
        let Some(tag) = e.get("tag_name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(v) = re.parse(tag) else {
            continue;
        };
        out.push(Release {
            version: v,
            tags: Vec::new(),
            prerelease: e.get("prerelease").and_then(serde_json::Value::as_bool) == Some(true),
            yanked: false,
        });
    }
    Some(out)
}

/// The registry host and repository of an image reference.
fn registry_of(image: &str) -> (String, String) {
    let canonical = checker::image_repository(image);
    let (reg, repo) = canonical
        .split_once('/')
        .unwrap_or(("docker.io", &canonical));
    let api = if reg == "docker.io" {
        "registry-1.docker.io".to_owned()
    } else {
        reg.to_owned()
    };
    (api, repo.to_owned())
}

/// `key="value"` parameters of a `WWW-Authenticate: Bearer` challenge.
fn bearer_params(h: &str) -> Option<BTreeMap<String, String>> {
    let rest = h
        .strip_prefix("Bearer ")
        .or_else(|| h.strip_prefix("bearer "))?;
    let mut out = BTreeMap::new();
    for part in rest.split(',') {
        let (k, v) = part.trim().split_once('=')?;
        out.insert(
            k.trim().to_ascii_lowercase(),
            v.trim().trim_matches('"').to_owned(),
        );
    }
    Some(out)
}

type RegistryResult = Result<(String, String, Vec<BodyHash>), (String, Vec<BodyHash>, String)>;

/// The tag's manifest digest from an OCI registry, with an anonymous
/// bearer token when the registry asks for one. The token goes only to
/// the registry's origin.
async fn registry_digest(http: &CheckerHttp, image: &str, tag: &str) -> RegistryResult {
    const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json, application/vnd.oci.image.manifest.v1+json";
    let (api, repo) = registry_of(image);
    let url = format!("https://{api}/v2/{repo}/manifests/{tag}");
    let hashed = |u: &str, r: &HttpResponse| BodyHash {
        url: u.to_owned(),
        sha256: sha256_hex(&r.body),
        bytes: r.body.len() as u64,
    };
    let mut bodies = Vec::new();
    let first = match http.request(&url, ACCEPT, &[], MANIFEST_MAX_BYTES).await {
        Ok(r) => r,
        Err(e) => return Err((url, Vec::new(), e.class().to_owned())),
    };
    bodies.push(hashed(&url, &first));
    let resp = if first.status == 401 {
        let Some(params) = first.header("www-authenticate").and_then(bearer_params) else {
            return Err((url, bodies, "http_401".into()));
        };
        let Some(realm) = params.get("realm") else {
            return Err((url, bodies, "http_401".into()));
        };
        let Ok(mut token_url) = url::Url::parse(realm) else {
            return Err((url, bodies, "token_realm".into()));
        };
        {
            let mut q = token_url.query_pairs_mut();
            for k in ["service", "scope"] {
                if let Some(v) = params.get(k) {
                    q.append_pair(k, v);
                }
            }
        }
        let t = match http
            .request(token_url.as_str(), "application/json", &[], TOKEN_MAX_BYTES)
            .await
        {
            Ok(t) if t.status == 200 => t,
            Ok(t) => return Err((url, bodies, format!("token_http_{}", t.status))),
            Err(e) => return Err((url, bodies, format!("token_{}", e.class()))),
        };
        let token = serde_json::from_slice::<serde_json::Value>(&t.body)
            .ok()
            .and_then(|v| {
                v.get("token")
                    .or_else(|| v.get("access_token"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            });
        let Some(token) = token else {
            return Err((url, bodies, "token_parse".into()));
        };
        let auth = format!("Bearer {token}");
        match http
            .request(
                &url,
                ACCEPT,
                &[("authorization", &auth)],
                MANIFEST_MAX_BYTES,
            )
            .await
        {
            Ok(r) => {
                bodies.push(hashed(&url, &r));
                r
            }
            Err(e) => return Err((url, bodies, e.class().to_owned())),
        }
    } else {
        first
    };
    if resp.status != 200 {
        return Err((url, bodies, format!("http_{}", resp.status)));
    }
    let header = resp
        .header("docker-content-digest")
        .filter(|d| ud_core::version::validate(ud_core::version::Scheme::DockerDigest, d).is_ok())
        .map(str::to_owned);
    let digest = header.unwrap_or_else(|| format!("sha256:{}", sha256_hex(&resp.body)));
    Ok((url, digest, bodies))
}

// ---------------------------------------------------------------------------
// The installed read

fn cap_text(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn from_probe(
    o: crate::probes::ProbeOutcome,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> ReaderOutput {
    let output = cap_text(&redact(&String::from_utf8_lossy(&o.raw)), OUTPUT_KEPT);
    let outcome = match (o.version, o.error_class) {
        (Some(v), _) => InstalledOutcome::Version { version: v },
        (None, Some(c)) if c == ud_core::templates::DPKG_NOT_INSTALLED => {
            InstalledOutcome::NotInstalled
        }
        (None, c) => InstalledOutcome::Failed {
            class: c.unwrap_or_else(|| "unknown".into()),
        },
    };
    ReaderOutput {
        target: redact(&o.target),
        program: None,
        output,
        outcome,
    }
}

/// The installed version, read now with the card's reader exactly as a
/// check reads it (its program found first, for a registry reader): what
/// the pre-start check of DESIGN 14.1 item 6 compares with the click
/// (PLAN Task 28 Part A).
/// `deny` is the policy as it stands now ([`reader_policy`]), checked
/// before each operation the reader sends (review P244-C5).
pub async fn installed_now(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    deny: Option<crate::readers::ReadPolicy>,
) -> InstalledRead {
    installed_now_for(deps, target, m, deny, None).await
}

/// [`installed_now`], with the record and enrolment a container item's
/// digest is read through the root wrapper for (`deps.wrapper`).
pub async fn installed_now_for(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    deny: Option<crate::readers::ReadPolicy>,
    item: Option<crate::checker_root::WrapperItem<'_>>,
) -> InstalledRead {
    let reg = ProbeRegistry::builtin();
    let exe = match &m.installed {
        InstalledReader::Template(Template::RegistryVersion { .. }) => {
            Some(executable_facts(deps, target, m).await)
        }
        _ => None,
    };
    installed_read(deps, target, m, exe.as_ref(), &reg, deny, item).await
}

/// [`installed_now`] for a run (review P273-C1): `admit`, the run's Stop
/// check, is asked immediately before each request the read sends, the
/// program search's included: each command through the transport (a
/// read helper's hash check and its request are two), each request
/// answered in the desk's own process, and the installed HTTP fetch
/// ([`crate::admission`]). After its first refusal nothing more is sent,
/// and the read's answer is not used: `None`. A read that is never
/// refused is exactly [`installed_now`]'s.
pub async fn installed_now_admitted(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    deny: Option<crate::readers::ReadPolicy>,
    admit: &crate::admission::Admit<'_>,
    wrapper: Option<(
        crate::checker_root::WrapperAccess<'_>,
        crate::checker_root::WrapperItem<'_>,
    )>,
) -> Option<InstalledRead> {
    use crate::admission::{AdmittedFetch, AdmittedTransport, Gate};
    let gate = Gate::new(admit);
    let transport = AdmittedTransport {
        inner: deps.transport,
        gate: &gate,
    };
    let fetch = AdmittedFetch {
        inner: deps.installed_fetch,
        gate: &gate,
    };
    let held = CheckerDeps {
        transport: &transport,
        upstream: deps.upstream,
        installed_fetch: &fetch,
        endpoints: deps.endpoints,
        env: deps.env,
        timeout: deps.timeout,
        redact: deps.redact,
        stats: deps.stats,
        command: None,
        wrapper: None,
    };
    let (access, item) = wrapper.unzip();
    let held = CheckerDeps {
        wrapper: access,
        ..held
    };
    let read = installed_now_for(&held, target, m, deny, item).await;
    (!gate.refused()).then_some(read)
}

/// What one installed reader produced, before its source is attached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderOutput {
    pub target: String,
    pub program: Option<String>,
    pub output: String,
    pub outcome: InstalledOutcome,
}

/// The channel the reader that ran used (review P304): the host's login
/// (the transport, its read helper or a per-user login), or the desk's own
/// fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Login,
    DeskFetch,
}

/// The installed read, its version passed through the redactor as every
/// other value the desk keeps is (review P246-C1): what an observation
/// records, and Pi may read, is never an unredacted secret. Its source is
/// the channel the reader that ran used (review P304): the desk's own fetch
/// or the desk's own machine are desk-side; otherwise the host's login.
async fn installed_read(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    exe: Option<&ExecutableFacts>,
    reg: &ProbeRegistry,
    deny: Option<crate::readers::ReadPolicy>,
    item: Option<crate::checker_root::WrapperItem<'_>>,
) -> InstalledRead {
    use ud_core::evidence::ReadingSource;
    let (mut r, channel) = installed_read_raw(deps, target, m, exe, reg, deny, item).await;
    if let InstalledOutcome::Version { version } = &mut r.outcome {
        *version = (deps.redact)(version);
    }
    let source = match channel {
        Channel::DeskFetch => ReadingSource::Desk,
        Channel::Login if target.host.transport == ud_core::hosts::Transport::Local => {
            ReadingSource::Desk
        }
        Channel::Login => ReadingSource::Transport {
            wrapperless_policy_rev: None,
        },
    };
    InstalledRead {
        target: r.target,
        program: r.program,
        output: r.output,
        outcome: r.outcome,
        source,
    }
}

async fn installed_read_raw(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    exe: Option<&ExecutableFacts>,
    reg: &ProbeRegistry,
    deny: Option<crate::readers::ReadPolicy>,
    item: Option<crate::checker_root::WrapperItem<'_>>,
) -> (ReaderOutput, Channel) {
    let host = target.host;
    let policy = deny.map(|mut p| {
        p.exempt = exempt_of(&m.installed);
        p
    });
    let held = || {
        let mut r = reader(deps, target);
        r.deny.clone_from(&policy);
        r
    };
    let failed = |t: &Template, class: &str| ReaderOutput {
        target: format!("{} {}", host.id, t.name()),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Failed {
            class: class.to_owned(),
        },
    };
    if let InstalledReader::Template(t @ Template::DockerImageDigest { image }) = &m.installed {
        let (Some(access), Some(item), Update::Container { .. }) = (&deps.wrapper, item, &m.update)
        else {
            return (
                failed(t, checker::class::IMAGE_DIGEST_SYSTEM_CONTEXT),
                Channel::Login,
            );
        };
        let read =
            crate::checker_root::image_digest(access, deps.transport, host, item, m, image).await;
        return (
            match read {
                Ok(digest) => ReaderOutput {
                    target: format!("{} {image}", host.id),
                    program: None,
                    output: String::new(),
                    outcome: InstalledOutcome::Version { version: digest },
                },
                Err(why) => ReaderOutput {
                    output: cap_text(&(deps.redact)(&why), OUTPUT_KEPT),
                    ..failed(t, "compose_read_failed")
                },
            },
            Channel::Login,
        );
    }
    if let InstalledReader::Template(t) = &m.installed
        && t.runs_program()
        && !target.account_context
    {
        return (
            failed(t, checker::class::PROGRAM_SYSTEM_CONTEXT),
            Channel::Login,
        );
    }
    match &m.installed {
        InstalledReader::FileVersion { root, path, parser } => (
            file_version(&held(), root, path, parser, deps.redact).await,
            Channel::Login,
        ),
        InstalledReader::Template(Template::RegistryVersion { program, .. }) => {
            let Some(path) = exe.and_then(|f| checker::bound_program(m, f)) else {
                // Its program was searched for through the login.
                return (
                    ReaderOutput {
                        target: format!("{} {program}", host.id),
                        program: None,
                        output: String::new(),
                        outcome: InstalledOutcome::Failed {
                            class: "registry_executable_not_found".into(),
                        },
                    },
                    Channel::Login,
                );
            };
            (
                run_registry_reader(deps.transport, host, program, &path, reg, deps.redact).await,
                Channel::Login,
            )
        }
        InstalledReader::PipMetadata { venv, package } => (
            pip_metadata(&held(), venv, package, deps.redact).await,
            Channel::Login,
        ),
        // The desk's own fetch: never through the host's login.
        InstalledReader::Template(Template::HttpJsonVersion { url, pointer }) => (
            from_probe(
                crate::probes::probe_http_json(deps.installed_fetch, url, pointer).await,
                deps.redact,
            ),
            Channel::DeskFetch,
        ),
        InstalledReader::Template(
            t @ (Template::BrewFormulaVersion { .. }
            | Template::BrewCaskVersion { .. }
            | Template::RuntimeStateVersion { .. }
            | Template::ReleaseLinkVersion { .. }),
        ) => (
            from_probe(
                crate::readers::probe_with(
                    host,
                    t,
                    target.staged.clone(),
                    deps.transport,
                    deps.env,
                    deps.timeout,
                    policy.clone(),
                )
                .await,
                deps.redact,
            ),
            Channel::Login,
        ),
        InstalledReader::Template(t) => (
            from_probe(
                crate::probes::probe_installed(
                    host,
                    t,
                    reg,
                    deps.transport,
                    deps.env,
                    deps.timeout,
                )
                .await,
                deps.redact,
            ),
            Channel::Login,
        ),
    }
}

/// Runs a registry program's exact version argv at `path` (DESIGN 14.2
/// step 2): as the transport's account, without sudo, stdin closed, the
/// environment cleared to `PATH` and `LANG`, [`REGISTRY_TIMEOUT`] and
/// [`REGISTRY_OUTPUT`].
pub async fn run_registry_reader(
    transport: &dyn Transport,
    host: &HostSpec,
    program: &str,
    path: &str,
    reg: &ProbeRegistry,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> ReaderOutput {
    let t = Template::RegistryVersion {
        program: program.to_owned(),
        path: Some(std::path::PathBuf::from(path)),
    };
    let target = format!("{} {path}", host.id);
    let fail = |class: &str, output: String| ReaderOutput {
        target: target.clone(),
        program: Some(path.to_owned()),
        output,
        outcome: InstalledOutcome::Failed {
            class: class.to_owned(),
        },
    };
    let Ok(Rendered::Argv {
        argv,
        parser,
        stream,
    }) = render(&t, reg)
    else {
        return fail("not_renderable", String::new());
    };
    let env = FixedEnv {
        path: FixedEnv::STANDARD_PATH.into(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let out = match transport
        .run(host, &argv, &env, REGISTRY_OUTPUT, REGISTRY_TIMEOUT)
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let o = crate::probes::transport_failure(&e, target.clone());
            return fail(
                o.error_class.as_deref().unwrap_or("transport"),
                String::new(),
            );
        }
    };
    let raw = format!("{}{}", out.stdout, out.stderr);
    let output = cap_text(&redact(&raw), OUTPUT_KEPT);
    if out.code != Some(0) {
        return fail(&exit_class(&out), output);
    }
    let text = match stream {
        ud_core::templates::Stream::Stdout => &out.stdout,
        ud_core::templates::Stream::Stderr => &out.stderr,
    };
    match parser.parse(text) {
        Some(v) => ReaderOutput {
            target,
            program: Some(path.to_owned()),
            output,
            outcome: InstalledOutcome::Version { version: v },
        },
        None => fail("unparsed", output),
    }
}

/// The most `.dist-info` and `lib/python3*` entries one venv read lists.
const VENV_ENTRIES: u32 = 20_000;

/// Whether a `.dist-info` directory name is `package`'s (shared with the
/// root wrapper's `dist-info` read, PLAN Task 28 Part B2d, second slice, so
/// the two find the same directory).
pub use ud_root_proto::rootread::dist_info_matches;

/// `pip_metadata { venv, package }` (review P133-C1): nothing runs. Through
/// the read contract, beneath the venv: list `lib/`, then each
/// `lib/python3*/site-packages/`, for exactly one `.dist-info` directory
/// of the package; read its `METADATA` and take the `Version:` header.
/// None, or more than one, is unknown.
pub async fn pip_metadata(
    r: &Reader<'_>,
    venv: &str,
    package: &str,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> ReaderOutput {
    let target = format!("{} {venv} {package}", r.host.id);
    let fail = |class: &str| ReaderOutput {
        target: target.clone(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Failed {
            class: class.to_owned(),
        },
    };
    let list = |path: String| Op::Enumerate {
        path,
        depth: 0,
        per_dir_cap: VENV_ENTRIES,
        total_cap: VENV_ENTRIES,
    };
    let names = |res: OpResult| -> Option<Vec<(String, Kind)>> {
        match res {
            OpResult::Ok(Outcome::Listing(l)) if l.complete() => Some(
                l.entries
                    .into_iter()
                    .map(|e| (e.path.rsplit('/').next().unwrap_or("").to_owned(), e.kind))
                    .collect(),
            ),
            _ => None,
        }
    };
    let lib = match r.ask(venv, vec![list("lib".into())]).await {
        Ok(mut v) if v.len() == 1 => names(v.remove(0)),
        Err(crate::readers::ReadError::Helper(crate::helper::HelperError::Unstaged)) => {
            return fail("reader_unavailable");
        }
        Err(crate::readers::ReadError::Denied) => return fail(crate::readers::READER_PATH_DENIED),
        // Review P250's note: a helper to stage again, or one that fails
        // its checks, says so.
        Err(e @ crate::readers::ReadError::Helper(_)) => {
            return fail(crate::readers::failure_class(&e));
        }
        _ => None,
    };
    let Some(lib) = lib else {
        return fail("venv_unreadable");
    };
    // Matched by name first: a `python3*` entry that is not a plain
    // directory makes the read unknown (review P134-C5).
    let named: Vec<(String, Kind)> = lib
        .into_iter()
        .filter(|(n, _)| n.starts_with("python3"))
        .collect();
    if named.iter().any(|(_, k)| *k != Kind::Dir) {
        return fail("dist_info_uninspectable");
    }
    let pythons: Vec<String> = named
        .into_iter()
        .map(|(n, _)| format!("lib/{n}/site-packages"))
        .collect();
    if pythons.is_empty() {
        return fail("venv_unreadable");
    }
    let results = match r
        .ask(venv, pythons.iter().cloned().map(list).collect())
        .await
    {
        Ok(v) => v,
        Err(crate::readers::ReadError::Denied) => return fail(crate::readers::READER_PATH_DENIED),
        Err(e @ crate::readers::ReadError::Helper(_)) => {
            return fail(crate::readers::failure_class(&e));
        }
        Err(_) => return fail("venv_unreadable"),
    };
    let mut found = Vec::new();
    for (dir, res) in pythons.iter().zip(results) {
        match names(res) {
            Some(entries) => {
                for (n, k) in entries {
                    if !dist_info_matches(&n, package) {
                        continue;
                    }
                    // A matching name that is a link or not a directory
                    // cannot be inspected: unknown, not skipped.
                    if k != Kind::Dir {
                        return fail("dist_info_uninspectable");
                    }
                    found.push(format!("{dir}/{n}"));
                }
            }
            // A site-packages that does not list completely is not "no
            // match".
            None => return fail("venv_unreadable"),
        }
    }
    let one = match found.as_slice() {
        [one] => one.clone(),
        [] => return fail("dist_info_not_found"),
        _ => return fail("dist_info_ambiguous"),
    };
    let res = match r
        .ask(
            venv,
            vec![Op::Read {
                path: format!("{one}/METADATA"),
                cap: ud_read::limits::READ_CAP,
                extract: Extract::Text,
            }],
        )
        .await
    {
        Ok(mut v) if v.len() == 1 => v.remove(0),
        Err(crate::readers::ReadError::Denied) => return fail(crate::readers::READER_PATH_DENIED),
        Err(e @ crate::readers::ReadError::Helper(_)) => {
            return fail(crate::readers::failure_class(&e));
        }
        _ => return fail("metadata_unreadable"),
    };
    let (outcome, output) = match res {
        // Review P246-C1: exactly the `Version` exploration's no-consent
        // read of this `METADATA` returns.
        OpResult::Ok(Outcome::Text { text }) => match crate::explore::no_consent_version(
            &format!("{venv}/{one}/METADATA"),
            text.as_bytes(),
            redact,
        ) {
            Some(v) => (
                InstalledOutcome::Version { version: v.clone() },
                format!("{one}/METADATA Version: {v}"),
            ),
            None => (
                InstalledOutcome::Failed {
                    class: "metadata_version".into(),
                },
                format!("{one}/METADATA: no single Version header"),
            ),
        },
        OpResult::Err(f) => (
            InstalledOutcome::Failed {
                class: format!("metadata_{}", f.as_str()),
            },
            String::new(),
        ),
        OpResult::Ok(_) => (
            InstalledOutcome::Failed {
                class: "unparsed".into(),
            },
            String::new(),
        ),
    };
    let output = cap_text(&redact(&output), OUTPUT_KEPT);
    ReaderOutput {
        target,
        program: None,
        output,
        outcome,
    }
}

/// The `Version:` of a `METADATA` file's header block (before the first
/// empty line): header names match in any case, and exactly one
/// `Version` header is required. A folded continuation line (one starting
/// with a blank) of the `Version` header makes it unknown; one of another
/// header is ignored (review P135-C8).
pub fn metadata_version(text: &str) -> Option<String> {
    let mut found = Vec::new();
    let mut in_version = false;
    let mut any = false;
    for line in text.lines() {
        // Only a truly empty line ends the header block; one of blanks
        // only is a continuation (review P136-C4).
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            // A continuation belongs to the header before it: one of
            // `Version` is unknown; another's (a long `License:`) is
            // ignored (review P135-C8).
            if in_version || !any {
                return None;
            }
            continue;
        }
        let (name, value) = line.split_once(':')?;
        any = true;
        in_version = name.trim().eq_ignore_ascii_case("version");
        if in_version {
            found.push(value.trim().to_owned());
        }
    }
    match found.as_slice() {
        [v] if !v.is_empty() && !v.contains(char::is_whitespace) => Some(v.clone()),
        _ => None,
    }
}

/// The extraction a `file_version` reader's parser asks of its file.
fn file_extract(parser: &FileParser) -> Extract {
    match parser {
        FileParser::JsonPointer { pointer } => Extract::JsonPointers {
            pointers: vec![pointer.clone()],
        },
        FileParser::FirstLine => Extract::FirstLine,
        FileParser::VersionRegex { pattern } => Extract::Capture {
            pattern: pattern.clone(),
        },
    }
}

/// What a `file_version` read's extraction gives: its value, trimmed and
/// not empty; *not installed* for a file that is not there; a failure
/// class otherwise. One rule for the account's read through the read
/// helper and the root wrapper's read (PLAN Task 28 Part B2d, second
/// slice), so where both read the same file they agree exactly.
///
/// Only the answer `extract` asks for counts (review P248-C1): a pointer's
/// `Fields`, holding exactly that pointer, or a first line's or capture's
/// `Text`. Any other successful answer, which a forged helper response
/// could give, is a failed read.
fn file_version_outcome(res: &OpResult, extract: &Extract) -> InstalledOutcome {
    let unexpected = || InstalledOutcome::Failed {
        class: "unexpected_answer".into(),
    };
    let version = match (res, extract) {
        (OpResult::Ok(Outcome::Fields { fields, .. }), Extract::JsonPointers { pointers }) => {
            match (fields.as_slice(), pointers.as_slice()) {
                ([f], [p]) if &f.pointer == p => f.value.as_str().map(|s| s.trim().to_owned()),
                _ => return unexpected(),
            }
        }
        (OpResult::Ok(Outcome::Text { text }), Extract::FirstLine | Extract::Capture { .. }) => {
            Some(text.trim().to_owned())
        }
        (OpResult::Ok(_), _) => return unexpected(),
        (OpResult::Err(Failure::NotFound), _) => return InstalledOutcome::NotInstalled,
        (OpResult::Err(f), _) => {
            return InstalledOutcome::Failed {
                class: f.as_str().to_owned(),
            };
        }
    };
    match version.filter(|v| !v.is_empty()) {
        Some(version) => InstalledOutcome::Version { version },
        None => InstalledOutcome::Failed {
            class: "unparsed".into(),
        },
    }
}

/// A `file_version` reader's version in `bytes`, the file as the root
/// wrapper read it (`file-read`, PLAN Task 28 Part B2d, second slice):
/// the card's parser applied to them exactly as the read helper applies it
/// to its own read ([`ud_read::extract_from`]), then
/// [`file_version_outcome`]. A file larger than the reader's cap fails as
/// the helper's read of it would.
pub fn file_version_of_bytes(bytes: &[u8], parser: &FileParser) -> InstalledOutcome {
    if bytes.len() as u64 > FILE_VERSION_CAP {
        return InstalledOutcome::Failed {
            class: Failure::TooLarge.as_str().to_owned(),
        };
    }
    let extract = file_extract(parser);
    let res = match ud_read::extract_from(bytes, &extract) {
        Ok(o) => OpResult::Ok(o),
        Err(f) => OpResult::Err(f),
    };
    file_version_outcome(&res, &extract)
}

/// Whether a `file_version` reader on `path` with `parser` is one whose
/// value is, by definition, what exploration's no-consent read returns of
/// that file: a `VERSION` file with `first_line`, or `package.json` or
/// `plugin.json` at `/version` (review P246-C1). Such a reader's value is
/// [`crate::explore::no_consent_version`] of the file's bytes, for every
/// card, so the account's read and the root wrapper's read agree.
pub fn provenance_reader(path: &str, parser: &FileParser) -> bool {
    use ud_core::denylist::MetadataFile as M;
    match (
        ud_core::denylist::metadata_file(std::path::Path::new(path)),
        parser,
    ) {
        (Some(M::Version), FileParser::FirstLine) => true,
        (Some(M::PackageJson | M::PluginJson), FileParser::JsonPointer { pointer }) => {
            pointer == "/version"
        }
        _ => false,
    }
}

/// A `file_version` reader's version in `bytes`, the file at `path`: for a
/// [`provenance_reader`], exactly the version field exploration's
/// no-consent read returns (redacted, bounded); otherwise the card's parser
/// ([`file_version_of_bytes`]).
pub fn file_version_value(
    path: &str,
    bytes: &[u8],
    parser: &FileParser,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> InstalledOutcome {
    if !provenance_reader(path, parser) {
        return file_version_of_bytes(bytes, parser);
    }
    if bytes.len() as u64 > FILE_VERSION_CAP {
        return InstalledOutcome::Failed {
            class: Failure::TooLarge.as_str().to_owned(),
        };
    }
    match crate::explore::no_consent_version(path, bytes, redact) {
        Some(version) => InstalledOutcome::Version { version },
        None => InstalledOutcome::Failed {
            class: "unparsed".into(),
        },
    }
}

/// A `pip_metadata` reader's version in `header`, the header block of the
/// one `METADATA` the root wrapper found (`file-read dist-info`, PLAN Task
/// 28 Part B2d, second slice): its `Version:` as [`metadata_version`]
/// reads the whole file's, which stops at that block's end.
pub fn pip_version_of_header(header: &[u8]) -> InstalledOutcome {
    match std::str::from_utf8(header).ok().and_then(metadata_version) {
        Some(version) => InstalledOutcome::Version { version },
        None => InstalledOutcome::Failed {
            class: "metadata_version".into(),
        },
    }
}

async fn file_version(
    r: &Reader<'_>,
    root: &str,
    path: &str,
    parser: &FileParser,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> ReaderOutput {
    let full = format!("{root}/{path}");
    // Review P246-C1: a provenance reader reads the file's text and takes
    // exactly what exploration's no-consent read would.
    let provenance = provenance_reader(&full, parser);
    let extract = if provenance {
        Extract::Text
    } else {
        file_extract(parser)
    };
    let target = format!("{} {root}/{path}", r.host.id);
    let fail = |class: &str| ReaderOutput {
        target: target.clone(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Failed {
            class: class.to_owned(),
        },
    };
    let res = match r
        .ask(
            root,
            vec![Op::Read {
                path: path.to_owned(),
                cap: FILE_VERSION_CAP,
                extract: extract.clone(),
            }],
        )
        .await
    {
        Ok(mut v) if v.len() == 1 => v.remove(0),
        Ok(_) => return fail("read_failed"),
        Err(crate::readers::ReadError::Helper(crate::helper::HelperError::Unstaged)) => {
            return fail("reader_unavailable");
        }
        Err(crate::readers::ReadError::Root(_, Failure::NotFound)) => {
            return ReaderOutput {
                target,
                program: None,
                output: String::new(),
                outcome: InstalledOutcome::NotInstalled,
            };
        }
        Err(e) => return fail(crate::readers::failure_class(&e)),
    };
    // Review P248-C1: only the answer asked for counts. A provenance
    // reader asked for the text; any other successful answer is a failed
    // read, never the owner parser's path.
    let outcome = match (&res, provenance) {
        (OpResult::Ok(Outcome::Text { text }), true) => {
            file_version_value(&full, text.as_bytes(), parser, redact)
        }
        (OpResult::Ok(_), true) => InstalledOutcome::Failed {
            class: "unexpected_answer".into(),
        },
        _ => file_version_outcome(&res, &extract),
    };
    // The file's text is never kept: a provenance reader keeps what it
    // extracted, as the other readers keep their extraction (3.7.0).
    let kept = if provenance {
        serde_json::to_string(&outcome).unwrap_or_default()
    } else {
        serde_json::to_string(&res).unwrap_or_default()
    };
    let output = cap_text(&redact(&kept), OUTPUT_KEPT);
    ReaderOutput {
        target,
        program: None,
        output,
        outcome,
    }
}

// ---------------------------------------------------------------------------
// Host facts

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn exit_class(o: &CmdOutput) -> String {
    match o.code {
        Some(c) => format!("exit_{c}"),
        None => "signal".into(),
    }
}

/// The account npm item's observed origin (DESIGN 15.2.2, 15.2.3) through
/// the account's login `spec`: the registry its configuration names for
/// the package, read under a fixed environment. It is established only by
/// the owner's approval of that registry, which the row judges.
pub async fn npm_origin(
    deps: &CheckerDeps<'_>,
    spec: &HostSpec,
    package: &str,
    prefix: &str,
) -> Result<ud_core::npm_origin::NpmOrigin, String> {
    let registry = npm_registry_read(
        deps.transport,
        deps.env,
        deps.timeout,
        spec,
        package,
        prefix,
    )
    .await?;
    match registry {
        Some(registry) => Ok(ud_core::npm_origin::NpmOrigin {
            package: package.to_owned(),
            registry,
            approval: None,
        }),
        None => Err(ud_core::npm_origin::unapproved(package, None)),
    }
}

/// The item's `account` under DESIGN 15.2.4's identity rule: the uid its
/// own login `spec` reports (`id -u`), judged against the host's accounts as
/// the control login `host` reads them (`getent passwd`, refused whole if it
/// is cut). The desk's own uid is judged at the run.
async fn item_identity(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    spec: &HostSpec,
    account: &str,
    control: &str,
) -> Result<(), String> {
    let reported = match run(deps, spec, &argv(&["id", "-u"])).await {
        Ok(o) if o.code == Some(0) => ud_core::identity::parse_uid(&o.stdout)
            .ok_or_else(|| "the account's login did not report a uid".to_owned())?,
        _ => return Err("the account's uid could not be read".into()),
    };
    let passwd = match deps
        .transport
        .run(
            host,
            &argv(&["getent", "passwd"]),
            deps.env,
            ud_core::identity::PASSWD_LIMIT,
            deps.timeout,
        )
        .await
    {
        Ok(o) if o.code == Some(0) => ud_core::identity::parse_passwd(&o.stdout)
            .ok_or_else(|| "the host's accounts could not be read whole".to_owned())?,
        _ => return Err("the host's accounts could not be read".into()),
    };
    match ud_core::identity::refusal(&ud_core::identity::Judged {
        account,
        reported,
        passwd: &passwd,
        control,
    }) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// The registry the account's npm configuration names for `package` in
/// `prefix`, as any caller with a transport reads it.
pub async fn npm_registry_read(
    transport: &dyn crate::transport::Transport,
    env: &crate::transport::FixedEnv,
    timeout: std::time::Duration,
    spec: &HostSpec,
    package: &str,
    prefix: &str,
) -> Result<Option<String>, String> {
    let key = ud_core::npm_origin::registry_key(package);
    let get = |k: &str| {
        argv(&[
            "env",
            "-i",
            "PATH=/usr/bin:/bin",
            "LC_ALL=C",
            "sh",
            "-c",
            NPM_CONFIG_GET,
            "sh",
            prefix,
            k,
        ])
    };
    use ud_core::npm_origin::RegistryAnswer;
    for k in [key.as_str(), "registry"] {
        let o = transport
            .run(spec, &get(k), env, 4096, timeout)
            .await
            .map_err(|e| format!("the account's npm configuration could not be read: {e}"))?;
        if o.code != Some(0) {
            return Err("the account's npm configuration could not be read".into());
        }
        match ud_core::npm_origin::registry_answer(&o.stdout) {
            RegistryAnswer::Registry(r) => return Ok(Some(r)),
            RegistryAnswer::Invalid => {
                return Err(format!(
                    "the account's npm configuration names a registry for {package} that is not \
                     an HTTP or HTTPS URL without credentials, query or fragment"
                ));
            }
            RegistryAnswer::Unset if k == "registry" => return Ok(None),
            RegistryAnswer::Unset => {}
        }
    }
    Ok(None)
}

/// `npm config get $2` for the prefix `$1`, with `HOME` the account's own,
/// writing nothing into that home: no debug log, no update check, and a
/// cache where nothing can be written, since npm 9 writes its update
/// check's stamp beside the cache even with the check turned off.
pub const NPM_CONFIG_GET: &str = r#"HOME=$(getent passwd "$(id -un)" | cut -d: -f6); export HOME; exec npm --prefix "$1" --logs-max=0 --no-update-notifier --cache=/dev/null/npm-cache config get "$2""#;

async fn run(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    argv: &[String],
) -> Result<CmdOutput, String> {
    deps.transport
        .run(host, argv, deps.env, HOST_OUTPUT, deps.timeout)
        .await
        .map_err(|e| {
            crate::probes::transport_failure(&e, String::new())
                .error_class
                .unwrap_or_else(|| "transport".into())
        })
}

/// The unit directories whose files a package ships as system units.
const UNIT_DIRS: [&str; 4] = [
    "/lib/systemd/system/",
    "/usr/lib/systemd/system/",
    "/etc/systemd/system/",
    "/usr/local/lib/systemd/system/",
];

const UNIT_SUFFIXES: [&str; 11] = [
    ".service",
    ".socket",
    ".target",
    ".timer",
    ".path",
    ".mount",
    ".automount",
    ".swap",
    ".slice",
    ".scope",
    ".device",
];

/// systemd's root units: the root file system's mount and the root slice,
/// which `local-fs.target`'s `Requires=`, `system.slice` and so every
/// ordinary service's dependency closure reach (regression fix, PLAN
/// Task 25). `-` is the escaped root path, of the file system or of the
/// slice tree: `systemd-escape --path /` prints `-`, while a leading dash anywhere else is escaped
/// (`systemd-escape -- -foo` and `systemd-escape --path -- /-foo` both
/// print `\x2dfoo`), so no other name systemd derives begins with `-`.
/// Only these two are accepted (**designer's call**): no root device,
/// automount or swap unit is part of a stock closure.
const ROOT_UNITS: [&str; 2] = ["-.mount", "-.slice"];

/// A unit name the checker reads. Any name starting with `-` other than
/// [`ROOT_UNITS`] is refused; every `systemctl` call puts `--` before its
/// unit names, so none can be read as an option.
fn unit_name_ok(n: &str) -> bool {
    UNIT_SUFFIXES.iter().any(|s| n.ends_with(s))
        && (!n.starts_with('-') || ROOT_UNITS.contains(&n))
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_.@\\-".contains(&b))
}

/// The unit files and drop-ins in a package's file list (`dpkg-query -L`):
/// `<dir>/<unit>` defines a unit, `<dir>/<unit>.d/<name>.conf` extends
/// one. Enablement links (`*.wants/`, `*.requires/`) are neither.
pub fn package_units(package: &str, list: &str) -> PackageUnits {
    let mut defines = BTreeSet::new();
    let mut extends = BTreeSet::new();
    let mut files = Vec::new();
    for line in list.lines() {
        let path = line.trim();
        let Some(rest) = UNIT_DIRS.iter().find_map(|d| path.strip_prefix(d)) else {
            continue;
        };
        match rest.split('/').collect::<Vec<_>>().as_slice() {
            [unit] if unit_name_ok(unit) => {
                defines.insert((*unit).to_owned());
                files.push(path.to_owned());
            }
            [dir, conf] if conf.ends_with(".conf") => {
                if let Some(unit) = dir.strip_suffix(".d")
                    && unit_name_ok(unit)
                {
                    extends.insert(unit.to_owned());
                    files.push(path.to_owned());
                }
            }
            _ => {}
        }
    }
    PackageUnits {
        package: package.to_owned(),
        defines: defines.into_iter().collect(),
        extends: extends.into_iter().collect(),
        files,
    }
}

/// `dpkg-query -W -f='${Package}\t${Status}\t${Version}\t${Architecture}\n'`.
pub fn parse_dpkg_status(out: &str) -> Vec<PackageFact> {
    let mut v: Vec<PackageFact> = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [name, status, version, arch] = f.as_slice() else {
            continue;
        };
        let installed = *status == "install ok installed";
        let fact = PackageFact {
            name: (*name).to_owned(),
            installed,
            version: (!version.is_empty()).then(|| (*version).to_owned()),
            architecture: (!arch.is_empty()).then(|| (*arch).to_owned()),
            status: (*status).to_owned(),
        };
        match v.iter_mut().find(|x| x.name == fact.name) {
            // Multi-arch: an installed instance wins.
            Some(x) if !x.installed && installed => *x = fact,
            Some(_) => {}
            None => v.push(fact),
        }
    }
    v
}

/// One package's `apt-cache policy` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AptPolicy {
    pub installed: Option<String>,
    pub candidate: Option<String>,
    /// Each version in the table, and whether a source other than the
    /// dpkg status file offers it.
    pub versions: Vec<(String, bool)>,
}

/// `apt-cache policy` for one or more packages.
pub fn parse_apt_policy(out: &str) -> BTreeMap<String, AptPolicy> {
    let mut map = BTreeMap::new();
    let mut cur: Option<String> = None;
    let mut in_table = false;
    for line in out.lines() {
        if !line.starts_with(' ') && line.ends_with(':') {
            let name = line.trim_end_matches(':');
            let name = name.split(':').next().unwrap_or(name).to_owned();
            map.insert(name.clone(), AptPolicy::default());
            cur = Some(name);
            in_table = false;
            continue;
        }
        let Some(p) = cur.as_ref().and_then(|c| map.get_mut(c)) else {
            continue;
        };
        let t = line.trim();
        let none = |v: &str| (v != "(none)" && !v.is_empty()).then(|| v.to_owned());
        if let Some(v) = t.strip_prefix("Installed:") {
            p.installed = none(v.trim());
        } else if let Some(v) = t.strip_prefix("Candidate:") {
            p.candidate = none(v.trim());
        } else if t.starts_with("Version table:") {
            in_table = true;
        } else if in_table {
            let indent = line.len() - line.trim_start().len();
            let body = t.strip_prefix("***").map_or(t, str::trim);
            let fields: Vec<&str> = body.split_whitespace().collect();
            // A version line (5 spaces, or ` *** `) has the version and a
            // priority; a source line (8 spaces) has a priority and a
            // source.
            if indent < 8 || t.starts_with("***") {
                if let Some(v) = fields.first() {
                    p.versions.push(((*v).to_owned(), false));
                }
            } else if let (Some(last), Some(src)) = (p.versions.last_mut(), fields.get(1))
                && *src != "/var/lib/dpkg/status"
            {
                last.1 = true;
            }
        }
    }
    map
}

/// Paths `dpkg --verify` reports, changed or missing: nine columns, a
/// space, the conffile mark, a space and the path, which may hold spaces.
/// A file it could not look at (`missing`, with the reason after the path)
/// is neither.
pub fn parse_dpkg_verify(out: &str) -> (Vec<String>, Vec<String>) {
    let mut changed = Vec::new();
    let mut missing = Vec::new();
    for line in out.lines() {
        let Some(path) = line
            .get(9..)
            .and_then(|l| l.strip_prefix("   ").or_else(|| l.strip_prefix(" c ")))
            .filter(|p| p.starts_with('/'))
        else {
            continue;
        };
        if line.starts_with("missing") {
            if path.ends_with(" (Permission denied)") {
                continue;
            }
            missing.push(path.to_owned());
        }
        changed.push(path.to_owned());
    }
    (changed, missing)
}

/// `dpkg-query -S` lines: `pkg1, pkg2: /path`. Diversion lines, a
/// package's (`diversion by …`) and a local one's (`local diversion …`),
/// are skipped.
pub fn parse_dpkg_search(out: &str) -> Vec<PathOwner> {
    let mut v: Vec<PathOwner> = Vec::new();
    for line in out.lines() {
        if line.starts_with("diversion ") || line.starts_with("local diversion ") {
            continue;
        }
        let Some((pkgs, path)) = line.split_once(": ") else {
            continue;
        };
        let packages = pkgs
            .split(',')
            .map(|p| p.trim().split(':').next().unwrap_or("").to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        v.push(PathOwner {
            path: path.trim().to_owned(),
            packages,
        });
    }
    v
}

/// The properties step 7 reads from `systemctl show`.
pub const SHOW_PROPERTIES: &str = "Id,Names,LoadState,ActiveState,SubState,FragmentPath,DropInPaths,SuccessAction,FailureAction,StartLimitAction,JobTimeoutAction,Requires,Wants,BindsTo,OnFailure,OnSuccess";

/// A `DropInPaths` value: its paths, decoded exactly by [`show_list`]
/// (systemd 257 quotes one with a space, `$`, a quote or an escaped unit
/// name), each absolute with no control character ([`show_path_ok`]).
/// `None` if malformed.
fn drop_in_list(v: &str) -> Option<Vec<String>> {
    show_list(v).filter(|paths| paths.iter().all(|p| show_path_ok(p)))
}

/// `systemctl show -p … u1 u2 …`: one block per unit, in order, separated
/// by blank lines. List properties are decoded exactly ([`show_list`],
/// [`drop_in_list`]): faithfully, within the domain the tokenizer
/// supports, which is no check of systemd's canonical spelling (review
/// P190). An escape systemd would not have needed (`"/etc/\141.conf"`
/// for `/etc/a.conf`), redundant quotes and older systemd's bare
/// punctuation decode too; every comparison and read uses the decoded
/// value, so no spelling is a second name. `None` if any unit's list is
/// malformed (review P188): output the tokenizer cannot decode is no
/// evidence, so the whole batch, the units before it included, gives no
/// unit facts (fail closed), as a short count does. A valid path, with
/// spaces, `$` or quotes, is never malformed. `Names` and the dependency
/// lists are decoded, not checked as unit names here: a dependency name
/// is checked by `unit_name_ok` when it is queued, and lookups compare
/// exact names.
pub fn parse_systemctl_show(asked: &[String], out: &str) -> Option<Vec<UnitFact>> {
    let blocks = show_blocks(out);
    asked
        .iter()
        .zip(blocks)
        .map(|(name, block)| {
            let mut u = UnitFact {
                name: name.clone(),
                ..UnitFact::default()
            };
            for line in block {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                match k {
                    "Names" => u.names = show_list(v)?,
                    "LoadState" => u.load_state = v.to_owned(),
                    "ActiveState" => u.active_state = v.to_owned(),
                    "SubState" => u.sub_state = Some(v.to_owned()),
                    "FragmentPath" if !v.is_empty() => u.fragment_path = Some(v.to_owned()),
                    "DropInPaths" => u.drop_in_paths = drop_in_list(v)?,
                    "SuccessAction" => u.success_action = v.to_owned(),
                    "FailureAction" => u.failure_action = v.to_owned(),
                    "StartLimitAction" => u.start_limit_action = v.to_owned(),
                    "JobTimeoutAction" => u.job_timeout_action = v.to_owned(),
                    "Requires" => u.requires = show_list(v)?,
                    "Wants" => u.wants = show_list(v)?,
                    "BindsTo" => u.binds_to = show_list(v)?,
                    "OnFailure" => u.on_failure = show_list(v)?,
                    "OnSuccess" => u.on_success = show_list(v)?,
                    _ => {}
                }
            }
            if u.names.is_empty() {
                u.names = vec![name.clone()];
            }
            Some(u)
        })
        .collect()
}

/// `ss -Htlnp`: listening TCP sockets and the processes holding them.
pub fn parse_ss(out: &str) -> Vec<Listener> {
    let mut v = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 || f[0] != "LISTEN" {
            continue;
        }
        let local = f[3];
        let Some((addr, port)) = local.rsplit_once(':') else {
            continue;
        };
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        let addr = addr.trim_start_matches('[').trim_end_matches(']');
        let addr = addr.split('%').next().unwrap_or(addr).to_owned();
        let pids = line
            .split("pid=")
            .skip(1)
            .filter_map(|s| {
                s.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .and_then(|n| n.parse().ok())
            })
            .collect();
        v.push(Listener {
            protocol: "tcp".into(),
            address: addr,
            port,
            pids,
        });
    }
    v
}

/// `/proc/<pid>/cgroup`: the unified hierarchy's path, or systemd's.
pub fn parse_proc_cgroup(out: &str) -> Option<String> {
    let mut named = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("0::") {
            return Some(p.to_owned());
        }
        if let Some((_, p)) = line.split_once(":name=systemd:") {
            named = Some(p.to_owned());
        }
    }
    named
}

/// `getent passwd` lines.
pub fn parse_passwd(out: &str) -> Vec<AccountFact> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            Some(AccountFact {
                name: (*f.first()?).to_owned(),
                uid: f.get(2)?.parse().ok()?,
            })
        })
        .collect()
}

/// Each account's home directory from `getent passwd` output.
pub fn parse_passwd_homes(out: &str) -> BTreeMap<String, String> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            Some(((*f.first()?).to_owned(), (*f.get(5)?).to_owned()))
        })
        .collect()
}

/// `systemctl <args>` for the system manager, or for the transport
/// account's own user manager.
pub(crate) fn systemctl_argv(user: bool, args: &[&str]) -> Vec<String> {
    let mut a = if user {
        argv(&[
            "sh",
            "-c",
            "XDG_RUNTIME_DIR=/run/user/$(id -u); export XDG_RUNTIME_DIR; exec systemctl --user \"$@\"",
            "sh",
        ])
    } else {
        argv(&["systemctl"])
    };
    a.extend(args.iter().map(|s| (*s).to_owned()));
    a
}

/// `systemctl show` output, one block per unit, in order.
fn show_blocks(out: &str) -> Vec<Vec<&str>> {
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    for line in out.lines() {
        if line.is_empty() {
            if !blocks.last().is_some_and(Vec::is_empty) {
                blocks.push(Vec::new());
            }
        } else if let Some(b) = blocks.last_mut() {
            b.push(line);
        }
    }
    blocks.retain(|b| !b.is_empty());
    blocks
}

/// Words of a `systemctl show` value: split on blanks, with `"…"` and
/// `'…'` kept whole and their quotes removed.
pub fn show_words(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for ch in v.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                started = true;
            }
            None if ch.is_whitespace() => {
                if started || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            None => cur.push(ch),
        }
    }
    if started || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `EnvironmentFiles=`: each path followed by `(ignore_errors=yes|no)`.
pub fn env_files(v: &str) -> Vec<EnvFileRef> {
    let mut out: Vec<EnvFileRef> = Vec::new();
    for w in v.split_whitespace() {
        if let Some(flag) = w.strip_prefix("(ignore_errors=") {
            if let Some(last) = out.last_mut() {
                last.optional = flag.starts_with("yes");
            }
        } else if w.starts_with('/') {
            out.push(EnvFileRef {
                path: w.to_owned(),
                optional: false,
            });
        }
    }
    out
}

/// The commands of an `ExecStart=` value: each `{ path=… ; argv[]=… ; … }`.
pub fn parse_exec(v: &str) -> Vec<ExecCommand> {
    let mut out = Vec::new();
    for group in v.split('{').skip(1) {
        let group = group.split('}').next().unwrap_or("");
        let mut cmd = ExecCommand::default();
        for field in group.split(" ; ") {
            let field = field.trim();
            if let Some(p) = field.strip_prefix("path=") {
                cmd.path = p.trim().to_owned();
            } else if let Some(a) = field.strip_prefix("argv[]=") {
                cmd.argv = show_words(a);
            }
        }
        if !cmd.path.is_empty() {
            out.push(cmd);
        }
    }
    out
}

/// The service properties step 7's membership reads: the unit's state
/// and account, and its launch inputs (review P135).
pub const SERVICE_PROPERTIES: &str = "Id,ActiveState,UnitFileState,User,ExecCondition,ExecStartPre,ExecStart,ExecStartPost,ExecReload,ExecStop,ExecStopPost,WorkingDirectory,Environment,FragmentPath,DropInPaths,EnvironmentFiles,RootDirectory,RootImage,BindPaths,BindReadOnlyPaths,MountImages,ExtensionImages";

/// `systemctl show -p` [`SERVICE_PROPERTIES`] of the units asked: each
/// unit as stored, and its launch inputs, which are never stored. `None`
/// if any unit's `DropInPaths` is malformed ([`drop_in_list`]), as in
/// [`parse_systemctl_show`]: a scope's inventory is whole or absent, since
/// a service left out would silently never be a member (review P188).
pub fn parse_services(asked: &[String], out: &str) -> Option<Vec<(ServiceUnit, LaunchInputs)>> {
    asked
        .iter()
        .zip(show_blocks(out))
        .map(|(name, block)| {
            let mut u = ServiceUnit {
                name: name.clone(),
                ..ServiceUnit::default()
            };
            let mut li = LaunchInputs::default();
            for line in block {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                match k {
                    "ActiveState" => u.active_state = v.to_owned(),
                    "UnitFileState" => u.unit_file_state = v.to_owned(),
                    "User" if !v.is_empty() => u.user = Some(v.to_owned()),
                    k if checker::EXEC_DIRECTIVES.contains(&k) => li.exec.extend(parse_exec(v)),
                    "WorkingDirectory" if !v.is_empty() => {
                        li.working_directory = Some(v.to_owned());
                    }
                    "Environment" => li.environment.extend(show_words(v)),
                    "FragmentPath" if !v.is_empty() => li.fragment_path = Some(v.to_owned()),
                    "DropInPaths" => li.drop_in_paths.extend(drop_in_list(v)?),
                    "EnvironmentFiles" => li.environment_files.extend(env_files(v)),
                    k if checker::MOUNT_DIRECTIVES.contains(&k) => {
                        li.mount_sources.extend(checker::mount_sources(v));
                    }
                    _ => {}
                }
            }
            Some((u, li))
        })
        .collect()
}

/// The first column of `systemctl list-units --plain --no-legend` or
/// `list-unit-files --no-legend`, with the second for unit files.
pub fn parse_unit_list(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let name = f.next()?;
            name.ends_with(".service")
                .then(|| (name.to_owned(), f.next().unwrap_or_default().to_owned()))
        })
        .collect()
}

/// Every service unit the manager has loaded (running or not, template
/// instances included) or set to start, with its state and `ExecStart`
/// (review P132-C3). Templates themselves are not shown; their instances
/// are.
async fn list_services(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    user: bool,
    scope: &str,
) -> Option<(ServiceFacts, Vec<LaunchInputs>)> {
    let loaded = run(
        deps,
        host,
        &systemctl_argv(
            user,
            &[
                "list-units",
                "--all",
                "--type=service",
                "--plain",
                "--no-legend",
                "--no-pager",
            ],
        ),
    )
    .await
    .ok()
    .filter(|o| o.code == Some(0))?;
    let files = run(
        deps,
        host,
        &systemctl_argv(
            user,
            &[
                "list-unit-files",
                "--type=service",
                "--no-legend",
                "--no-pager",
            ],
        ),
    )
    .await
    .ok()
    .filter(|o| o.code == Some(0))?;
    let enabled = [
        "enabled",
        "enabled-runtime",
        "linked",
        "linked-runtime",
        "indirect",
        "alias",
    ];
    let mut names: BTreeSet<String> = parse_unit_list(&loaded.stdout)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    names.extend(
        parse_unit_list(&files.stdout)
            .into_iter()
            .filter(|(_, state)| enabled.contains(&state.as_str()))
            .map(|(n, _)| n),
    );
    names.retain(|n| !n.ends_with("@.service") && unit_name_ok(n));
    let complete = names.len() <= checker::MAX_SERVICES;
    let names: Vec<String> = names.into_iter().take(checker::MAX_SERVICES).collect();
    let mut units = Vec::new();
    let mut inputs = Vec::new();
    for batch in names.chunks(128) {
        let mut args = vec!["show", "-p", SERVICE_PROPERTIES, "--"];
        args.extend(batch.iter().map(String::as_str));
        let o = run(deps, host, &systemctl_argv(user, &args)).await.ok()?;
        if o.code != Some(0) {
            return None;
        }
        let parsed = parse_services(batch, &o.stdout)?;
        if parsed.len() != batch.len() {
            return None;
        }
        for (u, li) in parsed {
            units.push(u);
            inputs.push(li);
        }
    }
    Some((
        ServiceFacts {
            scope: scope.to_owned(),
            inspected: true,
            units,
            complete,
        },
        inputs,
    ))
}

/// Each unit's `Names`, where every one of `asked` is answered by a block of
/// its own, in order, with its `Id` among them.
fn show_names(asked: &[String], out: &str) -> Option<Vec<Vec<String>>> {
    let blocks = show_blocks(out);
    if blocks.len() != asked.len() {
        return None;
    }
    asked
        .iter()
        .zip(blocks)
        .map(|(name, block)| {
            let one = |key: &str| {
                let mut values = block
                    .iter()
                    .filter_map(|l| l.split_once('='))
                    .filter(|(k, _)| *k == key)
                    .map(|(_, v)| v);
                values.next().filter(|_| values.next().is_none())
            };
            let id = one("Id")?;
            let names = show_list(one("Names")?)?;
            (names.iter().any(|n| n == id) && names.contains(name)).then_some(names)
        })
        .collect()
}

/// `list-units` prints only a unit's own name, never an alias.
async fn loaded_instances(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    templates: &BTreeSet<String>,
) -> Option<BTreeSet<String>> {
    let types: BTreeSet<&str> = templates
        .iter()
        .filter_map(|t| t.rsplit_once('.').map(|(_, s)| s))
        .collect();
    let asked = format!(
        "--type={}",
        types.iter().copied().collect::<Vec<_>>().join(",")
    );
    let types: Vec<String> = types.iter().map(|t| format!(".{t}")).collect();
    let args = [
        "list-units",
        "--all",
        &asked,
        "--plain",
        "--no-legend",
        "--no-pager",
        "--full",
    ];
    let listed = run(deps, host, &systemctl_argv(false, &args))
        .await
        .ok()
        .filter(|o| o.code == Some(0))?;
    let mut loaded: BTreeSet<String> = BTreeSet::new();
    for line in listed.stdout.lines() {
        let name = match line.split_whitespace().collect::<Vec<_>>()[..] {
            [name, _, _, _, ..] if types.iter().any(|t| name.ends_with(t)) => name,
            _ => return None,
        };
        if checker::template_of(name).is_some() {
            if !unit_name_ok(name) || checker::template_unit(name) {
                return None;
            }
            loaded.insert(name.to_owned());
        }
    }
    let loaded: Vec<String> = loaded.into_iter().collect();
    let mut found = BTreeSet::new();
    for batch in loaded.chunks(128) {
        let mut args = vec!["show", "-p", "Id,Names", "--"];
        args.extend(batch.iter().map(String::as_str));
        let o = run(deps, host, &systemctl_argv(false, &args))
            .await
            .ok()
            .filter(|o| o.code == Some(0))?;
        let named = show_names(batch, &o.stdout)?;
        found.extend(batch.iter().zip(named).filter_map(|(name, names)| {
            names
                .iter()
                .any(|n| checker::template_of(n).is_some_and(|t| templates.contains(&t)))
                .then(|| name.clone())
        }));
    }
    Some(found)
}

/// `systemctl show` of `start` and every unit they pull in. For a user
/// manager, `account` is its account's home and uid. Unit-file paths
/// outside systemd's standard unit directories are stored as
/// [`checker::OUTSIDE_UNIT_DIRS`] (review P136-C1). A dependency name
/// [`unit_name_ok`] refuses, or a template's, which makes `systemctl show`
/// fail for every unit asked with it, is never queried, and the walk is
/// then not complete, as when [`checker::MAX_UNITS`] is reached.
async fn show_units(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    user: bool,
    account: Option<(&str, u32)>,
    start: Vec<String>,
) -> Option<UnitFacts> {
    let mut facts: Vec<UnitFact> = Vec::new();
    let mut asked: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut refused = false;
    for u in start {
        if checker::template_unit(&u) {
            refused = true;
        } else if asked.insert(u.clone()) {
            queue.push_back(u);
        }
    }
    while !queue.is_empty() && facts.len() < checker::MAX_UNITS {
        let room = checker::MAX_UNITS - facts.len();
        let batch: Vec<String> = queue.drain(..queue.len().min(room).min(128)).collect();
        let mut args = vec!["show", "-p", SHOW_PROPERTIES, "--"];
        args.extend(batch.iter().map(String::as_str));
        let a = systemctl_argv(user, &args);
        let out = run(deps, host, &a).await.ok()?;
        if out.code != Some(0) {
            return None;
        }
        show_names(&batch, &out.stdout)?;
        for mut u in parse_systemctl_show(&batch, &out.stdout)? {
            let dirs = if user {
                Some(account.unwrap_or(("", u32::MAX)))
            } else {
                None
            };
            u.fragment_path = u.fragment_path.map(|f| checker::stored_unit_path(&f, dirs));
            for d in &mut u.drop_in_paths {
                *d = checker::stored_unit_path(d, dirs);
            }
            for d in u.dependencies() {
                if !unit_name_ok(d) || checker::template_unit(d) {
                    refused = true;
                } else if asked.insert(d.clone()) {
                    queue.push_back(d.clone());
                }
            }
            facts.push(u);
        }
    }
    Some(UnitFacts {
        scope: if user { "user" } else { "system" }.into(),
        account: None,
        units: facts,
        complete: queue.is_empty() && !refused,
    })
}

async fn host_facts(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    enrolment: Option<&ud_core::enrolment::HostEnrolment>,
    settled: Option<&account::Account>,
) -> HostFacts {
    let host = target.host;
    let account_target = settled.map(|a| a.target(target));
    let mut h = HostFacts {
        acquired: true,
        ..HostFacts::default()
    };
    let mut refused: Option<Option<&'static str>> = settled.map(|_| None);
    // Kept only as a valid account name holding no saved secret; anything
    // else the login printed is not stored (review P142-C3).
    if let Ok(o) = run(deps, host, &argv(&["id", "-un"])).await
        && o.code == Some(0)
        && let name = o.stdout.trim()
        && ud_core::hosts::validate_user(name).is_ok()
        && (deps.redact)(name) == name
    {
        h.transport_account = Some(name.to_owned());
    }
    // Each enrolled account's home, used only to tell its user unit
    // directories (review P136-C1); not stored.
    let mut homes: BTreeMap<String, String> = BTreeMap::new();
    if let Some(e) = enrolment {
        let mut a = argv(&["getent", "passwd"]);
        a.extend(e.accounts.iter().map(|x| x.name.clone()));
        if let Ok(o) = run(deps, host, &a).await
            && matches!(o.code, Some(0 | 2))
        {
            homes = parse_passwd_homes(&o.stdout);
            h.accounts = Some(parse_passwd(&o.stdout));
        }
    }
    // Each other enrolled account's own login (PLAN Task 27): whom it
    // reads the host as. Only a login that reads the host as its account
    // is used for that account's facts below.
    let mut own_logins: BTreeMap<String, HostSpec> = BTreeMap::new();
    if let (Some(e), Some(t)) = (enrolment, h.transport_account.clone()) {
        let mut facts = Vec::new();
        for a in e.accounts.iter().filter(|a| a.name != t) {
            use checker::LoginState;
            let login = target.login(&a.name).cloned();
            // Only a fixed status is kept: never what the login printed
            // (review P142-C3).
            let state = match &login {
                None => LoginState::NoLogin,
                Some(_) if account_refusal(deps, target, &mut refused).await.is_some() => {
                    LoginState::Unavailable
                }
                Some(spec) => match run(deps, spec, &argv(&["id", "-un"])).await {
                    Ok(o) if o.code == Some(0) => {
                        if o.stdout.trim() == a.name
                            && ud_core::hosts::validate_user(&a.name).is_ok()
                        {
                            LoginState::ReadsAsAccount
                        } else {
                            LoginState::Mismatch
                        }
                    }
                    _ => LoginState::Unavailable,
                },
            };
            if let Some(spec) = login
                && state == LoginState::ReadsAsAccount
            {
                own_logins.insert(a.name.clone(), spec);
            }
            facts.push(checker::LoginFact {
                account: a.name.clone(),
                state,
            });
        }
        h.logins = Some(facts);
    }
    // Path facts: the identity paths and dpkg-repack's directories. A
    // failed read leaves them unknown (review P132-C7).
    let mut wanted = checker::identity_paths(m);
    wanted.extend(
        checker::REPACK_PATH
            .iter()
            .map(|d| format!("{d}/dpkg-repack")),
    );
    let paths_target = account_target.as_ref().unwrap_or(target);
    if let Ok(paths) = path_facts(&reader(deps, paths_target), &wanted).await {
        h.paths = Some(paths);
    }
    // The item's own account, for a user-level health unit: the owner of
    // its install root, read as itself, through the transport login or
    // its own (PLAN Task 27).
    let root_uid =
        checker::install_root(m).and_then(|r| h.paths.as_ref()?.iter().find(|f| f.path == r)?.uid);
    let user_item = settled.is_some() || root_uid.is_some_and(|uid| uid != 0);
    let item_account: Option<(String, u32)> = match (&h.accounts, root_uid) {
        _ if settled.is_some() => settled.map(|a| (a.name.clone(), a.uid)),
        (Some(acc), Some(uid)) if user_item => acc
            .iter()
            .find(|a| a.uid == uid)
            .map(|a| (a.name.clone(), a.uid)),
        _ => None,
    };
    // The login the item account's facts are read through, and whether it
    // is another account's own (`None`: the transport login).
    let item_login: Option<(HostSpec, Option<String>)> =
        item_account.as_ref().and_then(|(n, _)| {
            if let Some(a) = settled {
                Some((a.login.clone(), Some(a.name.clone())))
            } else if h.transport_account.as_deref() == Some(n.as_str()) {
                Some((host.clone(), None))
            } else {
                own_logins.get(n).map(|s| (s.clone(), Some(n.clone())))
            }
        });
    // A system item's health unit is a subject of the system manager; a
    // user-level item's is read from its account's manager below.
    let mut subjects: BTreeSet<String> = if user_item {
        BTreeSet::new()
    } else {
        m.health.unit.iter().cloned().collect()
    };
    if let Update::Apt { packages } = &m.update {
        let mut a = argv(&[
            "dpkg-query",
            "-W",
            r"-f=${Package}\t${Status}\t${Version}\t${Architecture}\n",
            "--",
        ]);
        a.extend(packages.iter().cloned());
        if let Ok(o) = run(deps, host, &a).await
            && matches!(o.code, Some(0 | 1))
        {
            h.packages = Some(parse_dpkg_status(&o.stdout));
        }
        let mut pu = Vec::new();
        for p in packages {
            match run(deps, host, &argv(&["dpkg-query", "-L", "--", p])).await {
                Ok(o) if o.code == Some(0) => pu.push(package_units(p, &o.stdout)),
                Ok(o) if o.code == Some(1) => pu.push(package_units(p, "")),
                _ => {
                    pu.clear();
                    break;
                }
            }
        }
        if pu.len() == packages.len() {
            for x in &pu {
                subjects.extend(x.defines.iter().cloned());
                subjects.extend(x.extends.iter().cloned());
            }
            h.package_units = Some(pu);
        }
        h.apt_restore = apt_restore(deps, target, h.packages.as_deref()).await;
    }
    // The services that belong to the item (reviews P133-C2, C3, P135):
    // the system manager's, and the user managers' of the transport
    // account and of every enrolled account. Each unit's evidence is
    // derived here from its launch inputs, which are then dropped; the
    // path facts read for them stay out of the stored facts (review
    // P135-C7). Members join the reboot subjects.
    let systemd = enrolment.is_some_and(|e| e.capability.systemd);
    if let (true, Some(e)) = (systemd, enrolment) {
        let mut all = Vec::new();
        let mut inputs: Vec<Vec<LaunchInputs>> = Vec::new();
        let mut add = |found: Option<(ServiceFacts, Vec<LaunchInputs>)>| {
            if let Some((sf, li)) = found {
                all.push(sf);
                inputs.push(li);
            }
        };
        add(list_services(deps, host, false, "system").await);
        if let Some(t) = h.transport_account.clone() {
            add(list_services(deps, host, true, &format!("user:{t}")).await);
            for a in e.accounts.iter().filter(|a| a.name != t) {
                // Another account's manager answers only to that account:
                // read through its own login (PLAN Task 27), or not at all.
                let scope = format!("user:{}", a.name);
                let found = match own_logins.get(&a.name) {
                    Some(spec) => list_services(deps, spec, true, &scope).await,
                    None => None,
                };
                add(Some(found.unwrap_or_else(|| {
                    (
                        ServiceFacts {
                            scope,
                            inspected: false,
                            units: Vec::new(),
                            complete: false,
                        },
                        Vec::new(),
                    )
                })));
            }
        }
        let (dirs, _) = checker::item_dirs(m);
        if !dirs.is_empty() {
            let base = h.paths.clone().unwrap_or_default();
            let flat: Vec<&mut LaunchInputs> = inputs.iter_mut().flatten().collect();
            match launch_evidence_inputs(&reader(deps, paths_target), deps.stats, &dirs, flat, base)
                .await
            {
                Some(facts) => {
                    for (sf, li) in all.iter_mut().zip(&inputs) {
                        for (u, li) in sf.units.iter_mut().zip(li) {
                            u.evidence = Some(checker::unit_evidence(&dirs, li, &facts));
                        }
                    }
                }
                None => {
                    for sf in &mut all {
                        sf.complete = false;
                    }
                }
            }
        }
        drop(inputs);
        h.services = Some(all);
        if let Ok(ms) = checker::membership(m, &h, e) {
            subjects.extend(
                ms.all
                    .into_iter()
                    .filter(|x| x.scope == "system")
                    .map(|x| x.name),
            );
        }
    }
    let templates: BTreeSet<String> = subjects
        .extract_if(.., |u| checker::template_unit(u))
        .collect();
    if !templates.is_empty()
        && let Some(found) = loaded_instances(deps, host, &templates).await
    {
        subjects.extend(found.iter().cloned());
        h.template_instances = Some(found.into_iter().collect());
    }
    if !subjects.is_empty() && (templates.is_empty() || h.template_instances.is_some()) {
        h.units = show_units(deps, host, false, None, subjects.iter().cloned().collect()).await;
    }
    if let (Some((name, uid)), Some((spec, other)), Some(u)) =
        (&item_account, &item_login, &m.health.unit)
    {
        let home = homes.get(name).cloned().unwrap_or_default();
        h.user_units = show_units(
            deps,
            spec,
            true,
            Some((home.as_str(), *uid)),
            vec![u.clone()],
        )
        .await
        .map(|mut f| {
            f.account = other.clone();
            f
        });
    }
    if let (Update::Npm { package, prefix }, Some((spec, other)), Some((account, _))) =
        (&m.update, &item_login, &item_account)
    {
        let control = enrolment
            .and_then(|e| e.accounts.iter().find(|a| a.dedicated))
            .map(|a| a.name.as_str())
            .unwrap_or_default();
        let identity = match (settled, other) {
            (Some(_), _) => Ok(()),
            (None, Some(_)) => match account_refusal(deps, target, &mut refused).await {
                Some(why) => Err(why.to_owned()),
                None => item_identity(deps, host, spec, account, control).await,
            },
            (None, None) => item_identity(deps, host, spec, account, control).await,
        };
        if identity.is_ok() {
            h.npm_origin = Some(npm_origin(deps, spec, package, prefix).await);
        }
        h.item_identity = Some(identity);
    }
    if let (Update::Npm { .. }, None, Some((name, _)), Some(Some(why))) =
        (&m.update, &item_login, &item_account, refused)
        && target.login(name).is_some()
    {
        h.item_identity = Some(Err(why.to_owned()));
    }
    if let Some(units) = &h.units {
        // Owners of the fragments of the subjects (the health unit, and
        // each unit the packages ship).
        let mut paths: Vec<String> = Vec::new();
        for s in &subjects {
            if let Some(f) = units
                .units
                .iter()
                .find(|u| &u.name == s)
                .and_then(|u| u.fragment_path.clone())
                .filter(|f| f != checker::OUTSIDE_UNIT_DIRS)
            {
                if let Some(alt) = checker::usr_alias(&f) {
                    paths.push(alt);
                }
                paths.push(f);
            }
        }
        if !paths.is_empty() {
            h.unit_owners = dpkg_search(deps, host, paths).await;
        }
        let special = units
            .units
            .iter()
            .any(|u| subjects.contains(&u.name) && u.special());
        if special
            && let Ok(o) = run(deps, host, &argv(&["dpkg", "--verify", "--", "systemd"])).await
            && matches!(o.code, Some(0 | 1))
        {
            h.systemd_modified = Some(parse_dpkg_verify(&o.stdout).0);
        }
    }
    if let (Some(http), Some(unit), Some((spec, other))) =
        (&m.health.http, &m.health.unit, &item_login)
    {
        h.listeners = account_listeners(deps, spec, http.port, unit)
            .await
            .map(|mut l| {
                l.account = other.clone();
                l
            });
    }
    h
}

/// Why no account's own login may be used on `target` (DESIGN 15.2.4),
/// decided by [`account::fresh_machine`] at the first call and kept in
/// `refused` for the rest of the acquisition.
async fn account_refusal(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    refused: &mut Option<Option<&'static str>>,
) -> Option<&'static str> {
    if let Some(r) = *refused {
        return r;
    }
    let r = account::fresh_machine(deps, target).await;
    *refused = Some(r);
    r
}

/// The largest unit file and environment file read (**designer's
/// calls**); executed scripts are read up to [`checker::SCRIPT_CAP`].
const UNIT_FILE_CAP: u64 = 256 * 1024;
const ENV_FILE_CAP: u64 = 64 * 1024;

/// The most unit files, environment files, programs, interpreter scripts,
/// working directories and mount sources the services may name before
/// they count as not completely inspected (**designer's call**).
const MAX_SERVICE_PATHS: usize = 8000;

/// The most rounds of facts, reads and listings for the launch inputs.
const MAX_LAUNCH_ROUNDS: usize = 16;

/// The most entries listed from an `EnvironmentFile=` glob's directory.
const ENV_GLOB_ENTRIES: u32 = 256;

fn cap_of(kind: InputKind) -> u64 {
    match kind {
        InputKind::Fragment | InputKind::DropIn => UNIT_FILE_CAP,
        InputKind::Environment => ENV_FILE_CAP,
        InputKind::Script => checker::SCRIPT_CAP,
    }
}

/// The most bytes of read caps asked at once (**designer's call**).
const READ_BATCH_BYTES: u64 = 2 * 1024 * 1024;

/// Splits `caps` into consecutive batches whose caps sum to at most
/// [`READ_BATCH_BYTES`]; a file whose cap alone exceeds it is a batch of
/// its own.
pub fn read_batches(caps: &[u64]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < caps.len() {
        let mut j = i;
        let mut sum = 0;
        while j < caps.len() && (j == i || sum + caps[j] <= READ_BATCH_BYTES) {
            sum += caps[j];
            j += 1;
        }
        out.push(i..j);
        i = j;
    }
    out
}

/// One file to read: the path, its cap, what it is, and its size from the
/// path facts when known.
pub struct TextRead {
    pub path: String,
    pub cap: u64,
    pub kind: InputKind,
    pub size: Option<u64>,
}

/// Whether a file a batch of several refused as too large is asked again
/// alone (review P136-C6): the batch's response budget, not the file, may
/// be the reason unless the file is known to exceed its cap. Unit files
/// and environment files are always asked again.
pub fn retry_alone(t: &TextRead) -> bool {
    matches!(
        t.kind,
        InputKind::Fragment | InputKind::DropIn | InputKind::Environment
    ) || t.size.is_none_or(|n| n <= t.cap)
}

fn read_op(p: &str, cap: u64) -> Op {
    Op::Read {
        path: p.trim_start_matches('/').to_owned(),
        cap,
        extract: Extract::Text,
    }
}

/// Reads each file as whole text through the read contract from `/`, in
/// batches by [`read_batches`]. A file a batch refuses as too large is
/// asked again alone when [`retry_alone`] says so; too large alone is
/// final. The paths were resolved through links by the path facts, so
/// none passes a link. `None` when the reader itself failed: the desk's
/// failure, not the host's files.
async fn read_texts(
    r: &Reader<'_>,
    wanted: &[TextRead],
    stats: Option<&AcquireStats>,
) -> Option<BTreeMap<String, (ReadState, Option<String>)>> {
    let caps: Vec<u64> = wanted.iter().map(|t| t.cap).collect();
    let mut out = BTreeMap::new();
    for range in read_batches(&caps) {
        let batch = &wanted[range];
        let ops: Vec<Op> = batch.iter().map(|t| read_op(&t.path, t.cap)).collect();
        let mut results = r.ask("/", ops).await.ok()?;
        for (k, t) in batch.iter().enumerate() {
            if batch.len() > 1
                && matches!(results.get(k), Some(OpResult::Err(Failure::TooLarge)))
                && retry_alone(t)
            {
                if let Some(st) = stats {
                    st.single_read_retries
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(again) = r.ask("/", vec![read_op(&t.path, t.cap)]).await.ok()?.pop() {
                    results[k] = again;
                }
            }
        }
        for (k, t) in batch.iter().enumerate() {
            let got = match results.get(k) {
                Some(OpResult::Ok(Outcome::Text { text })) => (ReadState::Read, Some(text.clone())),
                Some(OpResult::Err(Failure::NotFound)) => (ReadState::Missing, None),
                Some(OpResult::Err(Failure::TooLarge)) => (ReadState::TooLarge, None),
                Some(OpResult::Err(Failure::Unparsable)) => (ReadState::NotText, None),
                _ => (ReadState::Unreadable, None),
            };
            out.insert(t.path.clone(), got);
        }
    }
    Some(out)
}

/// Gathers every unit's launch inputs (review P135): its unit files, its
/// environment files (a glob's directory listed), the executed scripts
/// outside the installation, and the path facts of everything they name,
/// in rounds driven by [`checker::launch_needs`]. Returns the path facts,
/// which are used for the evidence and never stored; `None` when there
/// were too many paths or rounds, or the facts could not be read.
async fn launch_evidence_inputs(
    r: &Reader<'_>,
    stats: Option<&AcquireStats>,
    dirs: &[String],
    mut units: Vec<&mut LaunchInputs>,
    mut facts: Vec<PathFact>,
) -> Option<Vec<PathFact>> {
    let mut asked: BTreeSet<String> = BTreeSet::new();
    let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
    for _ in 0..MAX_LAUNCH_ROUNDS {
        // Only unit files, environment files, programs, interpreter
        // scripts, working directories and mount sources count toward the
        // limit, whether or not their facts were already read for another
        // role (review P136-C7); arguments and script path words (capped
        // per script) do not.
        for li in &units {
            asked.extend(checker::counted_paths(li));
        }
        if asked.len() > MAX_SERVICE_PATHS {
            return None;
        }
        let needs: Vec<checker::LaunchNeeds> = units
            .iter()
            .map(|li| checker::launch_needs(dirs, li, &facts))
            .collect();
        if needs.iter().all(checker::LaunchNeeds::is_empty) {
            return Some(facts);
        }
        let wanted: BTreeSet<String> = needs
            .iter()
            .flat_map(|n| n.facts.iter().chain(&n.uncounted).cloned())
            .collect();
        if !wanted.is_empty() {
            let wanted: Vec<String> = wanted.into_iter().collect();
            facts = path_facts_sized(r, &wanted, facts, &mut sizes).await.ok()?;
        }
        // Reads, once per path whatever the units sharing it: the largest
        // cap, and a unit or environment file's kind before a script's.
        let mut to_read: BTreeMap<String, (u64, InputKind)> = BTreeMap::new();
        for n in &needs {
            for q in &n.reads {
                if let Some(at) = &q.at {
                    let e = to_read.entry(at.clone()).or_insert((0, q.kind));
                    e.0 = e.0.max(cap_of(q.kind));
                    if q.kind != InputKind::Script {
                        e.1 = q.kind;
                    }
                }
            }
        }
        let wanted: Vec<TextRead> = to_read
            .into_iter()
            .map(|(path, (cap, kind))| TextRead {
                size: sizes.get(&path).copied(),
                path,
                cap,
                kind,
            })
            .collect();
        let texts = read_texts(r, &wanted, stats).await?;
        // Listings.
        let mut listed: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
        for n in &needs {
            for (_, at) in &n.lists {
                let Some(at) = at else { continue };
                if listed.contains_key(at) {
                    continue;
                }
                let op = Op::Enumerate {
                    path: at.trim_start_matches('/').to_owned(),
                    depth: 0,
                    per_dir_cap: ENV_GLOB_ENTRIES,
                    total_cap: ENV_GLOB_ENTRIES,
                };
                let names = match r.ask("/", vec![op]).await.ok()?.pop() {
                    Some(OpResult::Ok(Outcome::Listing(l))) => Some(
                        l.entries
                            .iter()
                            .filter_map(|e| e.path.rsplit('/').next().map(str::to_owned))
                            .collect(),
                    ),
                    _ => None,
                };
                listed.insert(at.clone(), names);
            }
        }
        for (li, n) in units.iter_mut().zip(needs) {
            for q in n.reads {
                let (state, text) = match &q.at {
                    Some(at) => texts
                        .get(at)
                        .cloned()
                        .unwrap_or((ReadState::Unreadable, None)),
                    None => (q.state, (q.state == ReadState::Read).then(String::new)),
                };
                li.files.push(InputFile {
                    path: q.named,
                    kind: q.kind,
                    state,
                    text,
                });
            }
            for (dir, at) in n.lists {
                let names = at.and_then(|a| listed.get(&a).cloned().flatten());
                li.listings.push((dir, names));
            }
        }
    }
    None
}

/// `dpkg-query -S` of `paths`, in batches.
async fn dpkg_search(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    paths: Vec<String>,
) -> Option<Vec<PathOwner>> {
    let mut out = Vec::new();
    for chunk in paths.chunks(200) {
        let mut a = argv(&["dpkg-query", "-S", "--"]);
        a.extend(chunk.iter().cloned());
        let o = run(deps, host, &a).await.ok()?;
        if !matches!(o.code, Some(0 | 1)) {
            return None;
        }
        out.extend(parse_dpkg_search(&o.stdout));
    }
    Some(out)
}

/// The account's own listening sockets on `port` and their processes'
/// control groups: `ss -Htlnp` shows the process of a socket only to its
/// owner (or root), so this reads only the account's own units.
async fn account_listeners(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    port: u16,
    _unit: &str,
) -> Option<ListenerFacts> {
    // A check has no Stop: every command is admitted.
    let admit = || Ok::<(), std::convert::Infallible>(());
    let Ok(facts) =
        account_listener_facts(deps.transport, host, deps.env, deps.timeout, port, admit).await;
    facts
}

/// [`account_listeners`]' read through `transport` as `login`, each
/// command bounded by `timeout`: step 7's facts for a user-level health
/// unit, and the same read the run's verification makes of it (audit
/// A-M6), judged by `ud_core::checker::unit_listens` on both sides.
/// `Ok(None)` when `ss` does not answer.
///
/// `admit` is asked immediately before each command is started, `ss` and
/// every `/proc/<pid>/cgroup` read alike (review P271-C1): its `Err` ends
/// the read there, with nothing more sent, and is returned as it is. The
/// run passes its Stop check, so a Stop the owner gives while a command is
/// pending stops the read before the next one and comes back as the run's
/// stopped outcome; a check admits every command.
pub async fn account_listener_facts<E>(
    transport: &dyn Transport,
    login: &HostSpec,
    env: &FixedEnv,
    timeout: Duration,
    port: u16,
    admit: impl Fn() -> Result<(), E>,
) -> Result<Option<ListenerFacts>, E> {
    let run = |a: Vec<String>| async move {
        transport
            .run(login, &a, env, HOST_OUTPUT, timeout)
            .await
            .ok()
    };
    admit()?;
    let Some(o) = run(argv(&["ss", "-Htlnp"])).await else {
        return Ok(None);
    };
    if o.code != Some(0) {
        return Ok(None);
    }
    let listeners = parse_ss(&o.stdout);
    let mut cgroups = Vec::new();
    let pids: BTreeSet<u32> = listeners
        .iter()
        .filter(|l| l.port == port)
        .flat_map(|l| l.pids.iter().copied())
        .collect();
    for pid in pids.into_iter().take(32) {
        let path = format!("/proc/{pid}/cgroup");
        admit()?;
        if let Some(c) = run(argv(&["cat", "--", &path])).await
            && c.code == Some(0)
            && let Some(cg) = parse_proc_cgroup(&c.stdout)
        {
            cgroups.push(PidCgroup { pid, cgroup: cg });
        }
    }
    Ok(Some(ListenerFacts {
        source: "account".into(),
        account: None,
        listeners,
        cgroups,
    }))
}

async fn apt_restore(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    packages: Option<&[PackageFact]>,
) -> Option<Vec<AptRestoreFact>> {
    let host = target.host;
    let installed: Vec<&PackageFact> = packages?.iter().filter(|p| p.installed).collect();
    if installed.is_empty() {
        return Some(Vec::new());
    }
    let mut a = argv(&["apt-cache", "policy", "--"]);
    a.extend(installed.iter().map(|p| p.name.clone()));
    let o = run(deps, host, &a).await.ok()?;
    if o.code != Some(0) {
        return None;
    }
    let policy = parse_apt_policy(&o.stdout);
    let cache: BTreeSet<String> = match reader(deps, target)
        .ask(
            "/var/cache/apt/archives",
            vec![Op::Enumerate {
                path: String::new(),
                depth: 0,
                per_dir_cap: 100_000,
                total_cap: 100_000,
            }],
        )
        .await
    {
        Ok(mut r) if r.len() == 1 => match r.remove(0) {
            OpResult::Ok(Outcome::Listing(l)) => l
                .entries
                .into_iter()
                .filter(|e| e.kind == Kind::File)
                .map(|e| e.path)
                .collect(),
            _ => BTreeSet::new(),
        },
        _ => BTreeSet::new(),
    };
    let mut out = Vec::new();
    for p in installed {
        let version = p.version.clone().unwrap_or_default();
        let arch = p.architecture.clone().unwrap_or_default();
        let in_cache = cache.contains(&checker::deb_cache_name(&p.name, &version, &arch));
        let in_repository = policy.get(&p.name).is_some_and(|x| {
            x.versions
                .iter()
                .any(|(v, offered)| *v == version && *offered)
        });
        let missing_files = if in_cache || in_repository {
            None
        } else {
            match run(deps, host, &argv(&["dpkg", "--verify", "--", &p.name])).await {
                Ok(v) if matches!(v.code, Some(0 | 1)) => Some(parse_dpkg_verify(&v.stdout).1),
                _ => None,
            }
        };
        out.push(AptRestoreFact {
            package: p.name.clone(),
            version,
            in_cache,
            in_repository,
            missing_files,
        });
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Recorded runs

/// A claimed run, ready to acquire.
pub struct Prepared {
    pub id: i64,
    pub input: CheckInput,
    pub staged: Option<StagedHelper>,
    pub account_staged: Vec<AccountHelper>,
    pub account_machine: AccountMachine,
    pub scheduled: bool,
}

/// The failpoint [`prepare`] reaches once it has read the host's account
/// binding.
pub const PREPARED_BINDING: &str = "checker.prepare.binding_read";

/// The URLs the host's deterministic evidence or the owner supplied
/// (DESIGN 14.2 step 4): documentation resources of the host's discovery
/// sessions from structured extraction or from the owner. Upstream
/// metadata the desk fetched itself is not host evidence.
pub fn linked_urls(
    store: &ud_store::Store,
    host: &str,
) -> Result<Vec<String>, ud_store::StoreError> {
    let mut v = BTreeSet::new();
    for s in store.discovery_sessions(host, 50)? {
        for r in store.discovery_resources(s.id)? {
            if matches!(r.source.as_str(), "extracted" | "owner") {
                v.insert(r.url);
            }
        }
    }
    Ok(v.into_iter().collect())
}

/// Claims a run of the checker on `card` for `host` and builds its input:
/// the host's enrolment revision, who wrote the card and the linked URLs.
/// `Ok(Err(_))` is a refused claim (the item's attempts are used).
pub fn prepare(
    store: &ud_store::Store,
    host: &HostSpec,
    card: &str,
    origin: ud_store::CardCheckOrigin,
    authored_by: checker::Author,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Result<Prepared, ud_store::ClaimRefusal>, ud_store::StoreError> {
    let binding = store.account_binding(host)?;
    ud_store::faults::failpoint(PREPARED_BINDING);
    if binding.withdrawn {
        return Ok(Err(ud_store::ClaimRefusal::HostSettingsChanged));
    }
    let account_staged = binding
        .helpers
        .iter()
        .filter_map(|h| {
            Some(AccountHelper {
                account: h.account.clone(),
                login_key_id: h.login_key_id.clone(),
                staged: StagedHelper::from_row(&h.helper)?,
            })
        })
        .collect();
    let account_machine = AccountMachine {
        desk: ud_store::desk_machine_id(),
        recorded: binding.machine,
    };
    let enrolment = binding.enrolment;
    // A host whose transport or trust settings changed since it was
    // enrolled is not checked (review P134-C4).
    let settings = ud_core::enrolment::settings_sha256(host);
    if let Some(e) = &enrolment
        && e.settings_sha256.as_deref() != Some(settings.as_str())
    {
        return Ok(Err(ud_store::ClaimRefusal::HostSettingsChanged));
    }
    let staged = store
        .read_helper(&host.id)?
        .as_ref()
        .and_then(StagedHelper::from_row);
    let linked = match authored_by {
        checker::Author::Owner => Vec::new(),
        checker::Author::Assistant => linked_urls(store, &host.id)?,
    };
    let record_id = card
        .parse::<toml::Table>()
        .ok()
        .and_then(|t| t.get("id").and_then(toml::Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    let key = checker::attempt_key(&host.id, card);
    let sha = checker::card_sha256(card);
    // The host's denylist as the run is checked under it; the stored input
    // keeps it, and the answer holds only while it is unchanged (review
    // P244-C5).
    let owner_patterns = store
        .discovery_host(&host.id)?
        .map(|h| h.denylist)
        .unwrap_or_default();
    let scheduled = origin == ud_store::CardCheckOrigin::Scheduled;
    let claim = ud_store::Claim {
        host_id: &host.id,
        record_id: &record_id,
        item_key: &key,
        card_sha256: &sha,
        card,
        enrolment_rev: enrolment.as_ref().map(|e| e.rev),
        settings_sha256: &settings,
        origin,
        authored_by,
    };
    let id = match store.claim_card_check(&claim, now)? {
        Ok(id) => id,
        Err(r) => return Ok(Err(r)),
    };
    let mut input = CheckInput::new(
        card,
        &host.id,
        enrolment.as_ref().map(|e| (e.rev, &e.enrolment)),
        authored_by,
        linked,
    );
    // The owner's own exploration denylist for the host, which an
    // assistant card's reader must also stay outside (owner decision 53).
    input.denylist = owner_patterns;
    Ok(Ok(Prepared {
        id,
        input,
        staged,
        account_staged,
        account_machine,
        scheduled,
    }))
}

/// Acquires and evaluates a prepared run (not yet recorded).
pub async fn run_prepared(
    deps: &CheckerDeps<'_>,
    host: &HostSpec,
    p: Prepared,
) -> (i64, CheckInput, CheckResult) {
    let target = CheckTarget::of(host, p.staged).with_accounts(p.account_staged, p.account_machine);
    // Review P304: the installed read's source comes from the reader that
    // ran it.
    let (input, result) = acquire_mode(deps, &target, p.input, p.scheduled).await;
    (p.id, input, result)
}

/// The stored form of an input.
pub fn input_json(input: &CheckInput) -> String {
    serde_json::to_string(input).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-request server on the loopback answering `status`; its port.
    async fn answering(status: u16) -> u16 {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf).await;
            let _ = c
                .write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                    )
                    .as_bytes(),
                )
                .await;
        });
        port
    }

    /// DESIGN 15.2.7: step 8's `http` check is the desk's own fetch at the
    /// enrolled destination (a local host's loopback), judged as the run's
    /// verification judges it: an expected status passes, another fails
    /// the card, and no answer is unavailable.
    #[tokio::test]
    async fn the_http_check_is_the_desks_own_fetch() {
        let check = |port: u16| ud_core::machine::HttpCheck {
            port,
            path: "/healthz".into(),
            expect: ud_core::machine::HttpExpect {
                statuses: vec![200],
                body_contains: None,
            },
        };
        let local = ud_core::enrolment::Destination::Local;
        let port = answering(200).await;
        assert_eq!(
            http_check(&local, &check(port)).await,
            checker::CheckRead::Pass
        );
        let port = answering(503).await;
        match http_check(&local, &check(port)).await {
            checker::CheckRead::Fail { reason } => assert!(reason.contains("503"), "{reason}"),
            other => panic!("{other:?}"),
        }
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(matches!(
            http_check(&local, &check(closed)).await,
            checker::CheckRead::Unavailable { .. }
        ));
    }

    fn asked(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    const UNIT: &str = "Id=demo.service\nNames=demo.service\nLoadState=loaded\nActiveState=active\nFragmentPath=/usr/lib/systemd/system/demo.service\nDropInPaths=\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\nRequires=\nWants=\nBindsTo=\nOnFailure=\nOnSuccess=\n";

    /// Regression fix (PLAN Task 25): systemd's root units `-.mount` and
    /// `-.slice` are read; no other name starting with `-` is.
    #[test]
    fn root_units_are_the_only_leading_dash_names() {
        for ok in [
            "-.mount",
            "-.slice",
            "demo.service",
            "systemd-growfs@-.service",
            "dev-disk-by\\x2duuid-0000.device",
        ] {
            assert!(unit_name_ok(ok), "{ok:?}");
        }
        for bad in [
            "-x.service",
            "--help",
            "--help.service",
            "-.service",
            "-.device",
            "-.automount",
            "-.swap",
            "-x.mount",
            "--.mount",
            "-.mount.d",
            "-",
            "demo",
        ] {
            assert!(!unit_name_ok(bad), "{bad:?}");
        }
        // A synthetic file list (review P191-C1: Debian 13's systemd
        // package ships no `-.slice`; systemd loads it with no fragment).
        // When a package ships `-.slice` it defines it, and a drop-in for
        // it extends it. A leading-dash name outside the root units is
        // neither.
        let list = "/.\n/usr/lib/systemd/system/-.slice\n/usr/lib/systemd/system/-.slice.d/50-x.conf\n/usr/lib/systemd/system/-x.service\n/usr/lib/systemd/system/-x.service.d/50-x.conf\n/usr/lib/systemd/system/demo.service\n";
        let pu = package_units("systemd", list);
        assert_eq!(pu.defines, ["-.slice", "demo.service"]);
        assert_eq!(pu.extends, ["-.slice"]);
        assert_eq!(
            pu.files,
            [
                "/usr/lib/systemd/system/-.slice",
                "/usr/lib/systemd/system/-.slice.d/50-x.conf",
                "/usr/lib/systemd/system/demo.service",
            ]
        );
    }

    #[test]
    fn dpkg_search_1_22_owners_and_diversions() {
        let out = "local diversion from: /usr/bin/aa\nlocal diversion to: /usr/bin/aa.local\naa: /usr/bin/aa\nlocal diversion from: /usr/bin/aa\nlocal diversion to: /usr/bin/aa.local\ndiversion by lib from: /usr/share/old/a\ndiversion by lib to: /usr/share/old/a.distrib\nold: /usr/share/old/a\nlib:i386: /usr/lib/i386-linux-gnu/lib.so\nrel, old: /usr/share\n";
        let own = |path: &str, packages: &[&str]| PathOwner {
            path: path.into(),
            packages: packages.iter().map(|p| (*p).to_owned()).collect(),
        };
        assert_eq!(
            parse_dpkg_search(out),
            [
                own("/usr/bin/aa", &["aa"]),
                own("/usr/share/old/a", &["old"]),
                own("/usr/lib/i386-linux-gnu/lib.so", &["lib"]),
                own("/usr/share", &["rel", "old"]),
            ]
        );
    }

    #[test]
    fn dpkg_verify_1_22_paths_with_spaces_and_unreadable_files() {
        let out = "??5?????? c /etc/aa.conf\n??5??????   /usr/share/sp dir/a file\nmissing     /usr/share/rel/a\nmissing   c /etc/gone dir/x.conf\nmissing     /usr/share/deny/f (Permission denied)\n?????????   /usr/share/deny/g\n";
        let (changed, missing) = parse_dpkg_verify(out);
        assert_eq!(
            changed,
            [
                "/etc/aa.conf",
                "/usr/share/sp dir/a file",
                "/usr/share/rel/a",
                "/etc/gone dir/x.conf",
                "/usr/share/deny/g",
            ]
        );
        assert_eq!(missing, ["/usr/share/rel/a", "/etc/gone dir/x.conf"]);
    }

    #[test]
    fn apt_cache_policy_3_0_with_two_versions_and_a_missing_package() {
        let out = "openssl:\n  Installed: 3.5.9-1~deb13u1\n  Candidate: 3.5.9-1~deb13u1\n  Version table:\n *** 3.5.9-1~deb13u1 500\n        500 mirror+file:/etc/apt/mirrors/debian.list trixie/main amd64 Packages\n        100 /var/lib/dpkg/status\n     3.5.7-1~deb13u3 500\n        500 mirror+file:/etc/apt/mirrors/debian-security.list trixie-security/main amd64 Packages\nlocal-only:\n  Installed: 1.0\n  Candidate: 1.0\n  Version table:\n *** 1.0 100\n        100 /var/lib/dpkg/status\nnot-here:\n  Installed: (none)\n  Candidate: (none)\n  Version table:\n";
        let p = parse_apt_policy(out);
        assert_eq!(
            p["openssl"].versions,
            [
                ("3.5.9-1~deb13u1".to_owned(), true),
                ("3.5.7-1~deb13u3".to_owned(), true)
            ]
        );
        assert_eq!(p["local-only"].versions, [("1.0".to_owned(), false)]);
        assert_eq!(p["not-here"], AptPolicy::default());
    }

    #[test]
    fn ss_of_iproute2_on_debian_13() {
        let out = "LISTEN 0      4096   127.0.0.53%lo:53   0.0.0.0:* users:((\"systemd-resolve\",pid=354,fd=19))\nLISTEN 0      4096         0.0.0.0:5355 0.0.0.0:*                                              \nLISTEN 0      20             [::1]:25      [::]:* users:((\"exim4\",pid=2635,fd=6))          \nLISTEN 0      128          0.0.0.0:22   0.0.0.0:* users:((\"sshd\",pid=700,fd=6),(\"sshd\",pid=702,fd=6))\n";
        let l = |address: &str, port, pids: &[u32]| Listener {
            protocol: "tcp".into(),
            address: address.into(),
            port,
            pids: pids.to_vec(),
        };
        assert_eq!(
            parse_ss(out),
            [
                l("127.0.0.53", 53, &[354]),
                l("0.0.0.0", 5355, &[]),
                l("::1", 25, &[2635]),
                l("0.0.0.0", 22, &[700, 702]),
            ]
        );
    }

    #[test]
    fn systemctl_257_show_of_debian_13_units() {
        let out = "Id=ssh.service\nNames=ssh.service sshd.service\nRequires=sysinit.target -.mount system.slice\nWants=sshd-keygen.service\nBindsTo=\nOnSuccess=\nOnFailure=\nLoadState=loaded\nFragmentPath=/usr/lib/systemd/system/ssh.service\nDropInPaths=\n\nId=system-getty.slice\nNames=system-getty.slice\nRequires=system.slice\nWants=\nBindsTo=\nOnSuccess=\nOnFailure=\nLoadState=loaded\nFragmentPath=\nDropInPaths=\n";
        let v = parse_systemctl_show(&asked(&["sshd.service", "system-getty.slice"]), out).unwrap();
        assert_eq!(v[0].names, ["ssh.service", "sshd.service"]);
        assert_eq!(v[0].requires, ["sysinit.target", "-.mount", "system.slice"]);
        assert_eq!(v[1].fragment_path, None);
        assert!(v[1].wants.is_empty());
        let units = "auditd.service                                                                                not-found inactive dead    auditd.service\ndocker.service                                                                                loaded    active   running Docker Application Container Engine\n";
        assert_eq!(
            parse_unit_list(units),
            [
                ("auditd.service".to_owned(), "not-found".to_owned()),
                ("docker.service".to_owned(), "loaded".to_owned()),
            ]
        );
    }

    #[test]
    fn systemctl_show_lists_unquote_escaped_names_strictly() {
        // systemctl prints (systemd 257):
        //   Requires="systemd-fsck@dev-disk-by\\x2duuid-0000.service" -.mount
        //   Names="demo\\x2dx.service"
        //   DropInPaths="/run/systemd/generator/demo\\x2dx.service.d/50-x.conf"
        let quoted = UNIT
            .replace(
                "Requires=\n",
                "Requires=\"systemd-fsck@dev-disk-by\\\\x2duuid-0000.service\" -.mount\n",
            )
            .replace("Names=demo.service", "Names=\"demo\\\\x2dx.service\"")
            .replace(
                "DropInPaths=\n",
                "DropInPaths=\"/run/systemd/generator/demo\\\\x2dx.service.d/50-x.conf\"\n",
            );
        let v = parse_systemctl_show(&asked(&["demo\\x2dx.service"]), &quoted).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(
            v[0].requires,
            ["systemd-fsck@dev-disk-by\\x2duuid-0000.service", "-.mount"]
        );
        assert_eq!(v[0].names, ["demo\\x2dx.service"]);
        assert_eq!(
            v[0].drop_in_paths,
            ["/run/systemd/generator/demo\\x2dx.service.d/50-x.conf"]
        );
        // The bare spelling (older systemd) reads the same.
        let bare = quoted.replace('"', "").replace("\\\\", "\\");
        assert_eq!(
            parse_systemctl_show(&asked(&["demo\\x2dx.service"]), &bare).unwrap(),
            v
        );
        // Malformed quoting in any list, in the first unit or after a
        // valid one, gives no unit facts at all: the valid prefix is
        // discarded too (review P188).
        for bad in [
            "\"a\\x2db.service\"",
            "\"a\\\"b.service",
            "\"a$b.service\"",
            "\"a.service",
            "a\"b.service",
        ] {
            for k in [
                "Names",
                "DropInPaths",
                "Requires",
                "Wants",
                "BindsTo",
                "OnFailure",
                "OnSuccess",
            ] {
                let block = UNIT.replace(&format!("\n{k}="), &format!("\n{k}={bad} "));
                let both = asked(&["demo.service", "demo.service"]);
                assert!(
                    parse_systemctl_show(&both, &format!("{block}\n{UNIT}")).is_none(),
                    "{k}={bad}"
                );
                assert!(
                    parse_systemctl_show(&both, &format!("{UNIT}\n{block}")).is_none(),
                    "{k}={bad} after a valid unit"
                );
            }
            let svc = format!("Id=demo.service\nActiveState=active\nDropInPaths={bad}\n");
            assert!(
                parse_services(&asked(&["demo.service"]), &svc).is_none(),
                "{bad}"
            );
        }
        // parse_services: DropInPaths unquoted likewise.
        let svc = "Id=demo.service\nActiveState=active\nDropInPaths=\"/etc/systemd/system/a\\\\x2db.service.d/x.conf\" /etc/y.conf\n";
        let v = parse_services(&asked(&["demo.service"]), svc).unwrap();
        assert_eq!(
            v[0].1.drop_in_paths,
            [
                "/etc/systemd/system/a\\x2db.service.d/x.conf",
                "/etc/y.conf"
            ]
        );
    }

    /// Review P188: a drop-in whose file name holds a space, `$`, `` ` ``
    /// or a quote is a valid path, decoded exactly; only output systemd
    /// does not print, or a control character (**designer's call**), is
    /// malformed, and then the whole batch is.
    #[test]
    fn drop_in_paths_decode_spaces_dollars_and_quotes() {
        // DropInPaths="/etc/systemd/system/demo.service.d/50-\$local x.conf" "/etc/systemd/system/demo.service.d/a\`b\".conf" /etc/y.conf
        let printed = "\"/etc/systemd/system/demo.service.d/50-\\$local x.conf\" \"/etc/systemd/system/demo.service.d/a\\`b\\\".conf\" /etc/y.conf";
        let want = [
            "/etc/systemd/system/demo.service.d/50-$local x.conf",
            "/etc/systemd/system/demo.service.d/a`b\".conf",
            "/etc/y.conf",
        ];
        let unit = UNIT.replace("DropInPaths=\n", &format!("DropInPaths={printed}\n"));
        let both = asked(&["demo.service", "other.service"]);
        let v = parse_systemctl_show(&both, &format!("{UNIT}\n{unit}")).unwrap();
        assert_eq!(v[1].drop_in_paths, want);
        let svc = |dropins: &str| {
            format!(
                "Id=demo.service\nActiveState=active\nDropInPaths=\n\nId=other.service\nActiveState=active\nDropInPaths={dropins}\n"
            )
        };
        let v = parse_services(&both, &svc(printed)).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].1.drop_in_paths, want);
        // A control character, a relative path, an unescaped `$` or a
        // quoted space split across words: the batch, valid unit first
        // included, has no facts.
        for bad in [
            "\"/etc/a\\nb.conf\"",
            "\"/etc/a\\001b.conf\"",
            "\"x.conf\"",
            "\"/etc/a$b.conf\"",
            "\"/etc/a b.conf",
        ] {
            let unit = UNIT.replace("DropInPaths=\n", &format!("DropInPaths={bad}\n"));
            assert!(
                parse_systemctl_show(&both, &format!("{UNIT}\n{unit}")).is_none(),
                "{bad}"
            );
            assert!(parse_services(&both, &svc(bad)).is_none(), "{bad}");
        }
    }
}
