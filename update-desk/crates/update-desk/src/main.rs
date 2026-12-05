//! `update-desk`: one binary for the web server, the check runner and (in
//! later milestones) the scheduler, executor and assistant supervisor.
//!
//! ```text
//! update-desk [serve] [--state DIR] [--bind ADDR] [--origin URL]
//!                     [--tls-cert FILE --tls-key FILE] [--trusted-proxy IP]...
//!                     [--auth proxy --owner NAME --proxy-secret-file FILE
//!                      --proxy-secret-header NAME [--identity-header NAME]
//!                      [--expected-origin URL]]
//!                     [--helpers DIR] [--updates] [--root-wrapper FILE]
//!                     [--account-helper FILE]
//! update-desk import-catalog DIR [--state DIR]
//! update-desk state backup FILE [--state DIR]
//! update-desk state adopt [--restored] [--yes] [--state DIR]
//! update-desk state migration-62-preview [FILE] [--state DIR]
//! update-desk state migration-63-preview [FILE] [--state DIR]
//! update-desk auth reset [--state DIR]
//! update-desk --version
//! ```
//!
//! The desk has no password until the owner turns one on in Settings
//! (DESIGN 14.13); until then it is for viewing only (owner decision 52).
//! Turning one on needs the one-time setup code `serve` prints at start
//! while no password is set (owner decision 62); `auth reset` removes the
//! password again.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use ud_adapters::fetch::ReqwestFetch;
use ud_adapters::ssh_compat::SshCompatError;
use ud_adapters::transport::{FixedEnv, HostTransport, LocalTransport, SshTransport};
use ud_adapters::upstream::Endpoints;
use ud_core::catalog::Catalog;
use ud_core::clock::{Clock, SystemClock};
use ud_core::redact::Redactor;
use ud_store::{Actor, Store};
use ud_web::{AppState, Checks, SecretHome, Tls, TrustedProxy};

/// The process's redactor: every log line and every exit the web serves
/// pass through it (DESIGN 9.4).
static REDACTOR: std::sync::LazyLock<Arc<Redactor>> =
    std::sync::LazyLock::new(|| Arc::new(Redactor::new(Arc::new(SystemClock))));

/// A log writer that redacts each formatted event before it reaches
/// stderr (review P24-C4).
struct RedactingStderr(Vec<u8>);

impl std::io::Write for RedactingStderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.0.is_empty() {
            let text = String::from_utf8_lossy(&self.0).into_owned();
            zeroize::Zeroize::zeroize(&mut self.0);
            self.0.clear();
            std::io::Write::write_all(&mut std::io::stderr(), REDACTOR.redact(&text).as_bytes())?;
        }
        Ok(())
    }
}

impl Drop for RedactingStderr {
    fn drop(&mut self) {
        let _ = std::io::Write::flush(self);
    }
}

const DEFAULT_BIND: &str = "127.0.0.1:7465";

struct Args {
    command: String,
    positional: Vec<String>,
    state: Option<PathBuf>,
    bind: SocketAddr,
    origin: Option<String>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    trusted_proxy: Vec<std::net::IpAddr>,
    /// `--auth proxy` (DESIGN 9.5); otherwise no password, or the one
    /// turned on in Settings (DESIGN 14.13).
    auth_proxy: bool,
    owner: Option<String>,
    proxy_secret_file: Option<PathBuf>,
    proxy_secret_header: Option<String>,
    identity_header: Option<String>,
    expected_origin: Option<String>,
    /// `state adopt --restored`.
    restored: bool,
    /// `state adopt --yes`: confirmed without asking.
    yes: bool,
    pi: Option<PathBuf>,
    node_dir: Option<PathBuf>,
    pi_extension: Option<PathBuf>,
    /// The read helper builds (DESIGN 3.7.0).
    helpers: Option<PathBuf>,
    /// `serve --pi-updates` (PLAN M8): checker-accepted cards. Off by
    /// default until Task 31 removes the switch.
    pi_updates: bool,
    /// The release root wrapper the install bundles offer (PLAN Task 27
    /// Part E): `--root-wrapper`, or `ud-root` beside this program.
    root_wrapper: Option<PathBuf>,
    /// The release account helper the install bundles offer beside it
    /// (PLAN Task 28 Part B2b): `--account-helper`, or `ud-xfer` beside
    /// this program.
    account_helper: Option<PathBuf>,
}

fn usage() -> &'static str {
    "usage:\n  update-desk [serve] [--state DIR] [--bind ADDR] [--origin URL]\n                      [--tls-cert FILE --tls-key FILE] [--trusted-proxy IP]...\n                      [--auth proxy --owner NAME --proxy-secret-file FILE\n                       --proxy-secret-header NAME [--identity-header NAME]\n                       [--expected-origin URL]]\n                      [--helpers DIR] [--updates] [--root-wrapper FILE]\n                      [--account-helper FILE]\n                      [--pi FILE] [--node-dir DIR] [--pi-extension FILE]\n  update-desk import-catalog DIR [--state DIR]\n  update-desk state backup FILE [--state DIR]\n  update-desk state adopt [--restored] [--yes] [--state DIR]\n  update-desk state migration-62-preview [FILE] [--state DIR]\n  update-desk state migration-63-preview [FILE] [--state DIR]\n  update-desk auth reset [--state DIR]\n  update-desk --version"
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        command: "serve".into(),
        positional: Vec::new(),
        state: None,
        bind: DEFAULT_BIND.parse().expect("valid default"),
        origin: None,
        tls_cert: None,
        tls_key: None,
        trusted_proxy: Vec::new(),
        auth_proxy: false,
        owner: None,
        proxy_secret_file: None,
        proxy_secret_header: None,
        identity_header: None,
        expected_origin: None,
        restored: false,
        yes: false,
        pi: None,
        node_dir: None,
        pi_extension: None,
        helpers: None,
        pi_updates: false,
        root_wrapper: None,
        account_helper: None,
    };
    let mut first = true;
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--state" => a.state = Some(PathBuf::from(value("--state")?)),
            "--bind" => {
                a.bind = value("--bind")?
                    .parse()
                    .map_err(|_| "--bind needs ADDRESS:PORT".to_owned())?;
            }
            "--origin" => a.origin = Some(value("--origin")?),
            "--tls-cert" => a.tls_cert = Some(PathBuf::from(value("--tls-cert")?)),
            "--tls-key" => a.tls_key = Some(PathBuf::from(value("--tls-key")?)),
            "--trusted-proxy" => {
                a.trusted_proxy.push(
                    value("--trusted-proxy")?
                        .parse()
                        .map_err(|_| "--trusted-proxy needs an IP address".to_owned())?,
                );
            }
            "--auth" => match value("--auth")?.as_str() {
                "proxy" => a.auth_proxy = true,
                "password" => {
                    return Err(
                        "the password is set in Settings (Require a password); --auth takes only proxy"
                            .into(),
                    );
                }
                _ => return Err("--auth takes only proxy".into()),
            },
            "--owner" => a.owner = Some(value("--owner")?),
            "--proxy-secret-file" => {
                a.proxy_secret_file = Some(PathBuf::from(value("--proxy-secret-file")?));
            }
            "--proxy-secret-header" => {
                a.proxy_secret_header = Some(value("--proxy-secret-header")?)
            }
            "--identity-header" => a.identity_header = Some(value("--identity-header")?),
            "--expected-origin" => a.expected_origin = Some(value("--expected-origin")?),
            "--restored" => a.restored = true,
            "--yes" => a.yes = true,
            "--pi" => a.pi = Some(PathBuf::from(value("--pi")?)),
            "--node-dir" => a.node_dir = Some(PathBuf::from(value("--node-dir")?)),
            "--pi-extension" => a.pi_extension = Some(PathBuf::from(value("--pi-extension")?)),
            "--helpers" => a.helpers = Some(PathBuf::from(value("--helpers")?)),
            // PLAN Task 33 Batch 1: the desk performs updates itself;
            // `--pi-updates` stays as the switch's old name.
            "--updates" | "--pi-updates" => a.pi_updates = true,
            "--root-wrapper" => a.root_wrapper = Some(PathBuf::from(value("--root-wrapper")?)),
            "--account-helper" => {
                a.account_helper = Some(PathBuf::from(value("--account-helper")?));
            }
            "--version" | "-V" => a.command = "version".into(),
            "--help" | "-h" => a.command = "help".into(),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if first => a.command = s.to_owned(),
            s => a.positional.push(s.to_owned()),
        }
        first = false;
    }
    Ok(a)
}

/// `$XDG_STATE_HOME/update-desk`, or `~/.local/state/update-desk`.
fn default_state_dir() -> Result<PathBuf, String> {
    if let Some(x) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(x).join("update-desk"));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set; use --state")?;
    Ok(PathBuf::from(home).join(".local/state/update-desk"))
}

/// The state directory, resolved once to the one absolute path every part
/// of the desk then uses (review P218-C1): the store, its secrets, and each
/// file the desk gives `ssh` (its own `known_hosts`, enrolment's temporary
/// file, the capability probe's trust file, a run's pinned file), which
/// `ssh` reads with `/` as its working directory. `given` (`--state`, else
/// [`default_state_dir`]) is taken against `cwd` when relative and made
/// absolute (`.` and repeated separators dropped), as `Store::open` makes
/// it, whether or not it exists yet; nothing is created here.
/// **Designer's call:** symlinks are not resolved (no canonicalizing),
/// since the store refuses a state directory reached through a symlink in
/// any component, and resolving it here would turn that refusal into
/// acceptance.
fn resolve_state_dir(given: Option<&Path>, cwd: &Path) -> Result<PathBuf, String> {
    let base = match given {
        Some(d) => d.to_path_buf(),
        None => default_state_dir()?,
    };
    let joined = if base.is_absolute() {
        base
    } else {
        cwd.join(base)
    };
    std::path::absolute(&joined).map_err(|e| format!("{}: {e}", joined.display()))
}

/// [`resolve_state_dir`] for `a`, against this process's working directory.
fn state_dir(a: &Args) -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("the working directory: {e}"))?;
    resolve_state_dir(a.state.as_deref(), &cwd)
}

fn open_store_at(dir: &Path) -> Result<Store, String> {
    Store::open(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn open_store(a: &Args) -> Result<Store, String> {
    open_store_at(&state_dir(a)?)
}

/// The desk's own `known_hosts`, in state directory `state_dir`.
fn desk_known_hosts(state_dir: &Path) -> PathBuf {
    state_dir.join("ssh/known_hosts")
}

/// The desk's checked `ssh`, trusting the desk's own `known_hosts` in the
/// resolved state directory (review P218-C1): every other file the desk
/// gives `ssh` is made in that file's directory.
fn desk_ssh(env: &FixedEnv, state_dir: &Path) -> Result<SshTransport, SshCompatError> {
    SshTransport::find(env, desk_known_hosts(state_dir))
}

fn import_catalog(a: &Args) -> Result<(), String> {
    let [dir] = a.positional.as_slice() else {
        return Err("import-catalog needs one directory".into());
    };
    let mut cat = Catalog::load(std::path::Path::new(dir)).map_err(|e| e.to_string())?;
    // Trusting a custom command needs the owner's confirmation with recent
    // authentication in the web interface; an imported file cannot carry it.
    if cat.has_custom_commands() {
        return Err(
            "the catalog contains a custom command; import it without custom commands and set them in Monitoring, where you trust each one".into(),
        );
    }
    let state_dir = state_dir(a)?;
    let store = open_store_at(&state_dir)?;
    let previous = store.current_catalog().map_err(|e| e.to_string())?;
    // Sections the file does not attribute keep the provenance they have if
    // unchanged, and are labelled as imported otherwise.
    if let Some((_, old)) = &previous {
        cat.carry_provenance(old);
    }
    cat.stamp_missing_provenance(ud_core::card::Source::Import, SystemClock.now_utc());
    // The catalog as it will be saved may not show a saved API key anywhere
    // it did not before (reviews P35-C3, P37).
    ud_web::check_catalog_import(
        &store,
        &state_dir.join("secrets"),
        Arc::new(SystemClock),
        &cat,
    )?;
    let current = previous.as_ref().map_or(0, |(r, _)| *r);
    // Saving clears stored enrollment of changed or removed hosts.
    let rev = store
        .save_catalog(&cat, Actor::Owner, current)
        .map_err(|e| e.to_string())?;
    // Remove known_hosts entries no host in the new catalog uses.
    if let Some((_, old)) = previous {
        use ud_adapters::enroll::{known_hosts_pattern, remove_host_keys};
        let kh = desk_known_hosts(&state_dir);
        let in_use: Vec<String> = cat
            .hosts()
            .iter()
            .filter_map(|h| known_hosts_pattern(h).ok())
            .collect();
        for h in old.hosts() {
            if let Ok(p) = known_hosts_pattern(h)
                && !in_use.contains(&p)
                && kh.exists()
            {
                remove_host_keys(&kh, &p).map_err(|e| e.to_string())?;
            }
        }
    }
    println!(
        "Saved catalog revision {rev}: {} hosts, {} records. Review and save the scope in Monitoring before checks run.",
        cat.hosts().len(),
        cat.records().len()
    );
    Ok(())
}

/// A migration's preview: the schema version, and its plan per host.
type Preview = fn(&Path) -> Result<(i64, Vec<ud_store::BindingPlan>), ud_store::StoreError>;

/// `state migration-62-preview [FILE]` (review P411) and `state
/// migration-63-preview [FILE]` (review P416): what that migration will
/// keep or retire, per host, read from the state directory's `desk.db` or
/// from FILE, a copy of one, opened read-only and never migrated. One line
/// per host in fixed words, then a summary.
fn migration_preview(db: &Path, preview: Preview) -> Result<(), String> {
    let (schema, plan) = preview(db).map_err(|e| format!("{}: {e}", db.display()))?;
    println!("schema {schema}");
    let word = |present: bool, kept: bool, gone: &str| match (present, kept) {
        (false, _) => "none".to_owned(),
        (true, true) => "kept".to_owned(),
        (true, false) => gone.to_owned(),
    };
    for p in &plan {
        let kept = p.kept();
        let sessions = if p.open_sessions == 0 {
            "none".to_owned()
        } else {
            format!(
                "{}/{}",
                p.open_sessions,
                if kept { "kept" } else { "ended" }
            )
        };
        println!(
            "host {} {} history={} request-key={} open-sessions={} network-storage={} discovery={}",
            p.host_id,
            if kept { "keep" } else { "retire" },
            p.history.as_str(),
            word(p.request_key, kept, "retired"),
            sessions,
            word(p.network_storage, kept, "reset"),
            word(p.discovery, kept, "reset"),
        );
    }
    let kept = plan.iter().filter(|p| p.kept()).count();
    println!("summary keep {kept} retire {}", plan.len() - kept);
    Ok(())
}

/// `update-desk state backup|adopt` (DESIGN 5.7). Both run offline: they
/// take the state directory's lock, so a running desk refuses them.
fn state_command(a: &Args) -> Result<(), String> {
    let dir = state_dir(a)?;
    match a.positional.as_slice() {
        [cmd] if cmd == "migration-62-preview" => {
            migration_preview(&dir.join("desk.db"), ud_store::preview_binding_retirements)
        }
        [cmd, file] if cmd == "migration-62-preview" => {
            migration_preview(Path::new(file), ud_store::preview_binding_retirements)
        }
        [cmd] if cmd == "migration-63-preview" => {
            migration_preview(&dir.join("desk.db"), ud_store::preview_machine_replacements)
        }
        [cmd, file] if cmd == "migration-63-preview" => {
            migration_preview(Path::new(file), ud_store::preview_machine_replacements)
        }
        [cmd, file] if cmd == "backup" => {
            let store = Store::open(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let r = store
                .backup(std::path::Path::new(file))
                .map_err(|e| e.to_string())?;
            for l in &r.leftovers {
                println!(
                    "Note: {l} is left from an unfinished backup; it is not a backup and was not removed."
                );
            }
            println!(
                "Backup written to {}. Restoring it needs `update-desk state adopt --restored`.",
                r.path.display()
            );
            Ok(())
        }
        [cmd] if cmd == "adopt" => {
            let store =
                Store::open_for_adoption(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let plan = store.adoption_plan().map_err(|e| e.to_string())?;
            println!(
                "State directory {}\n  recorded: {}\n  current:  {}{}",
                dir.display(),
                plan.recorded.as_deref().unwrap_or("(none)"),
                plan.current,
                if plan.needs_adoption {
                    "\n  This database is a product backup."
                } else {
                    ""
                }
            );
            println!("Batches that will be stopped ({}):", plan.batches.len());
            for (b, s) in &plan.batches {
                println!("  {b} ({s})");
            }
            println!(
                "Clicked items not yet started that will end not started, never run from this \
                 state ({}):",
                plan.click_items.len()
            );
            for (b, i) in &plan.click_items {
                println!("  {b} {i}");
            }
            println!(
                "Resources that will be quarantined until you check the host and lift them ({}):",
                plan.resources.len()
            );
            for r in &plan.resources {
                println!("  {r}");
            }
            println!(
                "Earlier checks will no longer count: every update needs a new check and a new approval."
            );
            if !a.yes {
                println!(
                    "Make sure no step of the old installation is still running. Type adopt to continue:"
                );
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .map_err(|e| e.to_string())?;
                if line.trim() != "adopt" {
                    return Err("not adopted".into());
                }
            }
            store
                .adopt(a.restored, SystemClock.now_utc())
                .map_err(|e| e.to_string())?;
            println!("Adopted. Start Update Desk as usual.");
            Ok(())
        }
        _ => Err("state needs `backup FILE`, `adopt [--restored]`, `migration-62-preview [FILE]` or `migration-63-preview [FILE]`".into()),
    }
}

/// `update-desk auth reset` (DESIGN 14.13): lockout recovery. Like the
/// `state` commands it takes the state directory's lock, so a running desk
/// refuses it.
fn auth_command(a: &Args) -> Result<(), String> {
    match a.positional.as_slice() {
        [cmd] if cmd == "reset" => {
            let store = open_store(a)?;
            store.reset_password().map_err(|e| e.to_string())?;
            println!(
                "Password removed. Update Desk now runs without a password; set one again in Settings."
            );
            Ok(())
        }
        _ => Err("auth needs `reset`".into()),
    }
}

/// Refuses a state directory whose path OpenSSH would misread (review
/// P216-C4; **designer's call (coordinator)**): every `known_hosts` the
/// desk gives `ssh` (its own, enrolment's temporary file, the capability
/// probe's trust file, a run's pinned file) lies under it, and OpenSSH
/// reads `UserKnownHostsFile` as a white-space separated list, expanding
/// `%`, `${…}` and `~`. Checked with or without `--pi-updates`, since
/// monitoring connects through the same files, on exactly the resolved
/// path the desk then uses (review P218-C1: [`resolve_state_dir`]).
fn check_state_path(state_dir: &Path) -> Result<(), String> {
    ud_adapters::transport::known_hosts_option(&desk_known_hosts(state_dir)).map_err(|_| {
        format!(
            "the state directory {} holds white space, a quote, a backslash, %, $ or ~, which \
             ssh would misread in its known_hosts option; use a plain path for --state",
            state_dir.display()
        )
    })?;
    Ok(())
}

async fn serve(a: Args) -> Result<(), String> {
    // Resolved once; everything below uses this path (review P218-C1).
    let state_dir = state_dir(&a)?;
    check_state_path(&state_dir)?;
    let tls = match (&a.tls_cert, &a.tls_key) {
        (Some(c), Some(k)) => Tls::Files {
            cert: c.clone(),
            key: k.clone(),
        },
        (None, None) => Tls::None,
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
    let proxy_flags = a.owner.is_some()
        || a.proxy_secret_file.is_some()
        || a.proxy_secret_header.is_some()
        || a.identity_header.is_some()
        || a.expected_origin.is_some();
    if proxy_flags && !a.auth_proxy {
        return Err("--owner and the proxy header flags need --auth proxy".into());
    }
    let proxy = if a.auth_proxy {
        // The proxy itself defaults to loopback (DESIGN 9.5).
        Some(TrustedProxy {
            peers: if a.trusted_proxy.is_empty() {
                vec![
                    std::net::Ipv4Addr::LOCALHOST.into(),
                    std::net::Ipv6Addr::LOCALHOST.into(),
                ]
            } else {
                a.trusted_proxy.clone()
            },
        })
    } else if a.trusted_proxy.is_empty() {
        None
    } else {
        Some(TrustedProxy {
            peers: a.trusted_proxy.clone(),
        })
    };
    let config = ud_web::public_config(a.bind, &tls, proxy.as_ref(), a.origin.as_deref())
        .map_err(|e| e.to_string())?;
    let proxy_auth = if a.auth_proxy {
        let (Some(owner), Some(file)) = (a.owner.as_deref(), a.proxy_secret_file.as_deref()) else {
            return Err("--auth proxy needs --owner and --proxy-secret-file".into());
        };
        // Never printed: errors name the rule, not the value.
        let secret = ud_web::load_secret(file).map_err(|e| e.to_string())?;
        Some(
            ud_web::ProxyAuth::new(
                ud_web::ProxyAuthConfig {
                    peers: proxy.as_ref().map(|p| p.peers.clone()).unwrap_or_default(),
                    owner,
                    secret,
                    secret_header: a.proxy_secret_header.as_deref(),
                    identity_header: a.identity_header.as_deref(),
                    expected_origin: a.expected_origin.as_deref(),
                },
                &config,
                a.bind,
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let origin = config.origin.clone();
    let store = Arc::new(open_store_at(&state_dir)?);
    // PLAN Task 33 Batch 2 (DESIGN 15.2.5): the host-lock records a stopped
    // desk left (its apt maintenance, its reads, its drains) end here; none
    // can still be running, as the state directory's lock shows.
    store
        .clear_host_lock_transients()
        .map_err(|e| format!("the host locks: {e}"))?;
    let home = std::env::var("HOME").ok();
    let env = FixedEnv::standard(home.as_deref());
    let ssh = match desk_ssh(&env, &state_dir) {
        Ok(t) => {
            // Review P330-9 and P331-6: before any run is admitted, every
            // master a desk that died left behind, opened or opening, is
            // ended and shown gone, and its socket removed. If that cannot
            // be shown, no SSH run is admitted.
            match t.sweep_leftover_masters() {
                Ok(done) => {
                    if !done.is_empty() {
                        tracing::info!(ended = ?done, "ended what a previous desk's SSH left");
                    }
                    Some(t)
                }
                Err(why) => {
                    tracing::error!(
                        %why,
                        "an earlier SSH master is not shown gone; SSH hosts are unavailable"
                    );
                    None
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "SSH transport unavailable; SSH hosts will show Can't verify");
            None
        }
    };
    let checks = Checks {
        transport: Arc::new(HostTransport {
            local: Box::new(LocalTransport),
            ssh: ssh
                .clone()
                .map(|s| Box::new(s) as Box<dyn ud_adapters::transport::Transport>),
        }),
        fetch: Arc::new(ReqwestFetch::new().map_err(|e| e.to_string())?),
        docs: Arc::new(ReqwestFetch::for_docs().map_err(|e| e.to_string())?),
        endpoints: Endpoints::default(),
        env,
        probe_timeout: Duration::from_secs(30),
    };
    let (transport, fetch, endpoints, probe_timeout) = (
        checks.transport.clone(),
        checks.fetch.clone(),
        checks.endpoints.clone(),
        checks.probe_timeout,
    );
    let state = AppState::new(store.clone(), Arc::new(SystemClock), config, Some(checks))
        .with_redactor(REDACTOR.clone())
        .with_secrets(SecretHome::Dir(state_dir.join("secrets")));
    // Checker-accepted cards (PLAN M8, Task 25): everything new is behind
    // this switch until Task 31.
    let state = if a.pi_updates {
        state.with_pi_updates(
            ud_adapters::checker_fetch::CheckerHttp::new().map_err(|e| e.to_string())?,
        )
    } else {
        state
    };
    // The release root wrapper each host's install bundle offers (PLAN
    // Task 27 Part E), read once: one named with `--root-wrapper` must be
    // usable; `ud-root` beside this program is offered if it is.
    if a.root_wrapper.is_some() && !a.pi_updates {
        return Err("--root-wrapper needs --updates".into());
    }
    let state = if a.pi_updates {
        use ud_adapters::wrapper_release::ReleaseWrapper;
        // A usable one becomes the trusted release (review P194-C1); none
        // keeps the one trusted before.
        let trust = |e: ud_store::StoreError| format!("the trusted root wrapper release: {e}");
        match &a.root_wrapper {
            Some(p) => state
                .with_root_wrapper(Ok(
                    ReleaseWrapper::load(p).map_err(|e| format!("--root-wrapper: {e}"))?
                ))
                .map_err(trust)?,
            None => match ReleaseWrapper::beside_exe() {
                Some(p) if std::fs::symlink_metadata(&p).is_ok() => {
                    let w = ReleaseWrapper::load(&p);
                    if let Err(e) = &w {
                        tracing::warn!(error = %e, "the root wrapper beside update-desk is not offered");
                    }
                    state.with_root_wrapper(w).map_err(trust)?
                }
                _ => state,
            },
        }
    } else {
        state
    };
    // The release account helper offered beside it (PLAN Task 28 Part
    // B2b), read the same way, and trusted the same way: before the runs'
    // hosts are made below, which read the trusted release.
    if a.account_helper.is_some() && !a.pi_updates {
        return Err("--account-helper needs --updates".into());
    }
    let state = if a.pi_updates {
        use ud_adapters::xfer_release::ReleaseHelper;
        let trust = |e: ud_store::StoreError| format!("the trusted account helper release: {e}");
        match &a.account_helper {
            Some(p) => state
                .with_account_helper(Ok(
                    ReleaseHelper::load(p).map_err(|e| format!("--account-helper: {e}"))?
                ))
                .map_err(trust)?,
            None => match ReleaseHelper::beside_exe() {
                Some(p) if std::fs::symlink_metadata(&p).is_ok() => {
                    let h = ReleaseHelper::load(&p);
                    if let Err(e) = &h {
                        tracing::warn!(error = %e, "the account helper beside update-desk is not offered");
                    }
                    state.with_account_helper(h).map_err(trust)?
                }
                _ => state,
            },
        }
    } else {
        state
    };
    // Sessions belong to how the owner signs in (DESIGN 9.5, 14.13).
    let state = state
        .with_auth(proxy_auth)
        .map_err(|e| e.to_string())?
        // Requests must name the desk itself (audit A-M1).
        .with_bind(a.bind);
    let state = match ssh {
        Some(s) => state.with_enrollment(s),
        None => state,
    };
    // The read helper builds to stage on hosts (DESIGN 3.7.0): `--helpers`,
    // or `helpers/` beside this program.
    let state = match a
        .helpers
        .clone()
        .map(ud_adapters::helper::HelperBuilds::new)
        .or_else(ud_adapters::helper::HelperBuilds::beside_exe)
    {
        Some(b) => state.with_helpers(b),
        None => state,
    };
    // Pi for connection tests and the assistant (DESIGN 7.3, 6.7); without
    // it a test says Pi was not found. Launch directories a previous run
    // left go first, and its conversations end, revoking any delegation
    // to its launches (DESIGN 5.3).
    let removed = ud_web::remove_stale_launches(&state_dir);
    if removed > 0 {
        tracing::info!(removed, "removed launch directories a previous run left");
    }
    match store.end_open_conversations(
        "restarted",
        "Update Desk restarted; the assistant session ended",
        SystemClock.now_utc(),
    ) {
        Ok(0) => {}
        Ok(n) => tracing::info!(n, "ended assistant sessions a previous run left"),
        Err(e) => return Err(format!("could not end earlier assistant sessions: {e}")),
    }
    let path = std::env::var_os("PATH");
    let state = match ud_web::AssistantLaunch::find(
        a.pi.clone(),
        a.node_dir.clone(),
        a.pi_extension.clone(),
        path.as_deref(),
        &state_dir,
    ) {
        Ok(l) => state.with_assistant(l),
        Err(e) => {
            tracing::warn!(error = %e, "Pi not found; the connection test reports pi_missing");
            state
        }
    };
    // Clicked items run with Pi through the desk (PLAN Task 28 Part C2),
    // their SSH hosts reached through a transport pinned to the click
    // snapshot's host key. Only with `--pi-updates`.
    let state = state.with_desk_pi_runs();
    // Saved keys are redacted before anything else can print one; then
    // credential operations a previous run left unfinished are finished
    // (DESIGN 6.5, 9.4).
    let unreadable = state.load_saved_keys();
    if unreadable > 0 {
        tracing::warn!(
            unreadable,
            "saved API keys could not be read; Settings shows why"
        );
    }
    match state.reconcile_keys() {
        Ok(0) => {}
        Ok(pending) => tracing::warn!(
            pending,
            "credential operations are still pending; Settings shows them"
        ),
        Err(e) => tracing::warn!(error = %e, "credential operations could not be reconciled"),
    }
    // Before serving: items a previous run left mid-way become owner
    // decisions; nothing is re-dispatched (DESIGN 5.2).
    {
        let redact = |s: &str| REDACTOR.redact(s);
        let ctx = ud_web::exec_context(
            &store,
            &*transport,
            &*fetch,
            &endpoints,
            &SystemClock,
            &redact,
            probe_timeout,
        );
        let recovered = ud_exec::recover(&ctx).await.map_err(|e| e.to_string())?;
        for (batch, item, state) in recovered {
            tracing::warn!(%batch, %item, %state, "interrupted item recovered; it needs the owner's decision");
        }
    }
    // Clicked items (PLAN Task 28 Part C2): before any dispatch, a run the
    // desk was running becomes an owner decision (5.7), each command left
    // running gets its follower back from its stored bound, and only then
    // does the dispatch start (with `--pi-updates`; without it nothing
    // dispatches and a command left running is uncertain).
    ud_web::start_pi_runs(&state).await?;
    // Supervised batches: items lapsed between steps settle every minute,
    // after recovery and whatever the assistant does (DESIGN 5.3).
    state.spawn_supervision_sweep();
    // The daily scheduler: checks only, never updates.
    {
        let store = store.clone();
        let starter = ud_web::ScheduledChecks(state.clone());
        tokio::spawn(async move {
            let clock = SystemClock;
            ud_sched::Scheduler::new(&store, &starter, &clock)
                .run()
                .await;
        });
    }
    // Owner decision 62: without a password, the one-time setup code that
    // Settings needs to turn one on, printed here and nowhere else.
    match state.issue_setup_code() {
        Ok(Some(code)) => {
            println!(
                "No password is set, so the desk is for viewing only. To turn one on, enter this \
                 one-time setup code in Settings within {} minutes: {code}",
                ud_web::auth::SETUP_CODE_MINUTES
            );
            // Audit A-M2: a trusted proxy without `--auth proxy` signs no
            // one in; its visitors only view.
            if !a.trusted_proxy.is_empty() {
                println!(
                    "Everyone --trusted-proxy forwards can view the desk until a password is set."
                );
            }
        }
        Ok(None) => {}
        Err(e) => return Err(format!("could not issue the setup code: {e}")),
    }
    println!("Update Desk listening on {origin}");
    ud_web::serve(state, a.bind, tls, proxy)
        .await
        .map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(|| RedactingStderr(Vec::new()))
        .with_max_level(tracing::Level::INFO)
        .init();
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{}", usage());
            return ExitCode::from(2);
        }
    };
    let result = match a.command.as_str() {
        "version" => {
            println!("update-desk {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "help" => {
            println!("{}", usage());
            Ok(())
        }
        "import-catalog" => import_catalog(&a),
        "state" => state_command(&a),
        "auth" => auth_command(&a),
        "serve" => match tokio::runtime::Runtime::new() {
            Ok(rt) => rt.block_on(serve(a)),
            Err(e) => Err(e.to_string()),
        },
        other => Err(format!("unknown command {other}\n{}", usage())),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("update-desk: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use ud_adapters::transport::{FixedEnv, Transport};
    use ud_core::hosts::HostSpec;

    use super::{check_state_path, desk_ssh, resolve_state_dir};

    /// The fake `ssh -G` answer for `g` (OpenSSH 10.0's output for the fixed
    /// options), with the control options the argv gives: the plain argv's,
    /// the run's master's or a run's command's (P329's ruling (a)).
    fn g_answer(g: &str) -> String {
        format!(
            "cm=false; cp=; pc=; ex=; for a in \"$@\"; do case \"$a\" in ControlMaster=yes) cm=true;; \
             ControlPath=none) ;; ControlPath=*) cp=\"${{a#ControlPath=}}\";; \
             ProxyCommand=none) ;; ProxyCommand=*) pc=\"${{a#ProxyCommand=}}\";; \
             ControlPersist=*|ServerAliveInterval=*|ServerAliveCountMax=*) ex=\"$ex $a\";; esac; done; \
             printf '%s' '{g}' | sed \"s/^controlmaster false$/controlmaster $cm/\"; \
             [ -n \"$cp\" ] && echo \"controlpath $cp\"; \
             [ -n \"$pc\" ] && echo \"proxycommand $pc\"; \
             for e in $ex; do echo \"$(echo \"${{e%%=*}}\" | tr A-Z a-z) ${{e#*=}}\"; done; true"
        )
    }

    /// `ssh -G` output from OpenSSH 10.0 for the fixed options.
    const GOOD_G: &str = "user probe\nhostname probe.invalid\nport 22\nbatchmode yes\ncontrolmaster false\nclearallforwardings yes\nidentitiesonly yes\npermitlocalcommand no\nstricthostkeychecking true\nidentityagent none\nglobalknownhostsfile none\nuserknownhostsfile /nonexistent/update-desk-compat/known_hosts\nforwardagent no\nconnecttimeout 8\nidentityfile /nonexistent/update-desk-compat/identity\n";

    fn private_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    /// A fake `ssh` in `bin` that passes the compatibility check and
    /// records every other call's argv, one argument per line, in
    /// `bin/ssh.log`. Written by copying, so this process never holds a
    /// write handle to the executable (ETXTBSY in a forked test child).
    fn fake_ssh(bin: &Path) -> PathBuf {
        let g_answer_text = g_answer(GOOD_G);
        let log = bin.join("ssh.log");
        let src = bin.join("ssh.src");
        std::fs::write(
            &src,
            format!(
                "#!/bin/sh\nif [ \"$3\" = \"-G\" ]; then {g_answer_text}; exit 0; fi\n\
                 for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho ok\n",
                log.display()
            ),
        )
        .unwrap();
        let ssh = bin.join("ssh");
        assert!(
            std::process::Command::new("/bin/cp")
                .arg(&src)
                .arg(&ssh)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        log
    }

    /// A relative `--state` is taken against the working directory and
    /// made absolute, before and after the directory exists; an absolute
    /// one is kept; a symlink is not resolved, so the store's refusal of a
    /// state directory reached through one still applies (review P218-C1).
    #[test]
    fn a_relative_state_resolves_against_the_working_directory() {
        let d = private_tempdir();
        let root = d.path().to_path_buf();
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        // An ancestor the store trusts, whatever the umask.
        std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o700)).unwrap();
        let r = resolve_state_dir(Some(Path::new("state")), &work).unwrap();
        assert_eq!(r.as_os_str(), work.join("state").as_os_str());
        assert!(r.is_absolute());
        assert!(!r.exists(), "nothing is created");
        // The store makes it, as `serve` would.
        drop(ud_store::Store::open(&r).expect("the state directory opens"));
        for given in ["state", "./state", ".//state"] {
            let got = resolve_state_dir(Some(Path::new(given)), &work).unwrap();
            assert_eq!(got.as_os_str(), work.join("state").as_os_str(), "{given}");
        }
        let abs = root.join("elsewhere");
        assert_eq!(resolve_state_dir(Some(&abs), &work).unwrap(), abs);
        std::os::unix::fs::symlink(&r, work.join("link")).unwrap();
        assert_eq!(
            resolve_state_dir(Some(Path::new("link")), &work).unwrap(),
            work.join("link")
        );
        assert!(
            matches!(
                ud_store::Store::open(&work.join("link")),
                Err(ud_store::StoreError::InsecureStateDir(_))
            ),
            "the store still refuses a state directory through a symlink"
        );
    }

    /// Review P218-C1: started with a plain relative `--state` from a
    /// working directory other than `/`, the path the desk checks is the
    /// one its `ssh` is given: `ssh` (run with `/` as its working
    /// directory) receives an absolute `UserKnownHostsFile` inside the
    /// state directory, and the directory every other file the desk gives
    /// `ssh` is made in (enrolment's temporary file, the probe's trust
    /// file, a run's pinned file) is the state directory's `ssh/`.
    #[tokio::test]
    async fn a_relative_state_gives_ssh_absolute_paths_inside_it() {
        let d = private_tempdir();
        let root = d.path().to_path_buf();
        let (work, bin) = (root.join("work"), root.join("bin"));
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(&bin).unwrap();
        let log = fake_ssh(&bin);
        let state = resolve_state_dir(Some(Path::new("state")), &work).unwrap();
        check_state_path(&state).unwrap();
        let env = FixedEnv {
            path: format!("{}:/usr/bin:/bin", bin.display()),
            lang: "C.UTF-8".into(),
            home: None,
        };
        let ssh = desk_ssh(&env, &state).expect("compatible fake ssh");
        let kh = work.join("state/ssh/known_hosts");
        assert_eq!(ssh.known_hosts(), kh);
        assert_eq!(
            ssh.known_hosts().parent(),
            Some(work.join("state/ssh").as_path())
        );
        let dest = HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            "deploy",
            "demo-remote.example",
            None,
            None,
        )
        .unwrap();
        let out = ssh
            .run(
                &dest,
                &["true".to_owned()],
                &FixedEnv::standard(None),
                4096,
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert_eq!(out.code, Some(0), "{out:?}");
        let argv = std::fs::read_to_string(&log).unwrap();
        let given: Vec<&str> = argv
            .lines()
            .filter_map(|l| l.strip_prefix("UserKnownHostsFile="))
            .collect();
        assert_eq!(given, vec![kh.to_str().unwrap()], "{argv}");
        let given = Path::new(given[0]);
        assert!(given.is_absolute() && given.starts_with(&state), "{argv}");
    }
}
