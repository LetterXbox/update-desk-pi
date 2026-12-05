#![allow(dead_code)]

#[path = "../../../../tests/support/skip.rs"]
pub mod skip;

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{
    CmdOutput, FakeTransport, FixedEnv, HostTransport, SshTransport, TransportError,
};
use ud_adapters::upstream::Endpoints;
use ud_core::catalog::Catalog;
use ud_core::clock::TestClock;
use ud_core::templates::{ProbeRegistry, Template};
use ud_store::{Actor, Store};
use ud_web::{AppState, Checks, WebConfig, owner_router};

pub const PASSWORD: &str = "correct horse battery staple";

pub fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-22T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

pub fn examples() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"))
        .unwrap()
}

/// Saves the current catalog with each program reader replaced by
/// `dpkg_version` of the record's own id, a reader a check may send
/// through the host's login (DESIGN 15.3's reader boundary).
pub fn use_system_readers(app: &App) {
    let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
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
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    app.store.save_catalog(&cat, Actor::Owner, rev).unwrap();
}

pub struct App {
    pub base: String,
    /// The origin browsers use: `base`, unless the test configured another
    /// (a LAN address, for example).
    pub origin: String,
    pub dir: tempfile::TempDir,
    pub store: Arc<Store>,
    pub clock: Arc<TestClock>,
    pub state: AppState,
    /// The server task, and what stops it (`App::stop`).
    pub server: tokio::task::JoinHandle<()>,
    pub shutdown: tokio::sync::oneshot::Sender<()>,
}

impl App {
    /// Stops the server and lets go of the store, as the process ending
    /// would; returns the directory that holds the state.
    pub async fn stop(self) -> tempfile::TempDir {
        let App {
            dir,
            store,
            state,
            server,
            shutdown,
            ..
        } = self;
        drop((store, state));
        let _ = shutdown.send(());
        tokio::time::timeout(std::time::Duration::from_secs(20), server)
            .await
            .expect("the server stopped")
            .unwrap();
        dir
    }
}

fn fake_handler(
    host: &ud_core::hosts::HostSpec,
    argv: &[String],
) -> Result<CmdOutput, TransportError> {
    if host.id == "demo-remote" {
        return Err(TransportError::Connect("connection refused".into()));
    }
    let ok = |s: &str| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: s.into(),
            stderr: String::new(),
            program_path: None,
        })
    };
    match argv[0].as_str() {
        // The global listing (discovery) …
        "npm" if !argv.iter().any(|a| a == "--") => ok(
            r#"{"dependencies":{"@example/cli":{"version":"3.4.1"},"demo-new-tool":{"version":"0.3.0"}}}"#,
        ),
        // … and a single-package probe.
        "npm" => ok(r#"{"dependencies":{"@example/cli":{"version":"3.4.1"}}}"#),
        "node" => ok("v22.19.0\n"),
        // The dpkg listing (discovery in system context, DESIGN 15.3).
        "dpkg-query" if argv.len() == 3 && argv[2] == "--show" => ok("demo-new-tool\t0.3.0\tii \n"),
        "dpkg-query" if argv.last().is_some_and(|a| a == "demo-node") => ok("ii \t22.19.0\n"),
        _ => Err(TransportError::NotFound),
    }
}

pub struct Options {
    pub secure_cookies: bool,
    pub catalog: bool,
    /// SSH through a fake `ssh` that emulates host-key checking.
    pub fake_ssh: bool,
    /// Replaces the shared fake transport, fetch and environment.
    pub transport: Option<Arc<dyn ud_adapters::transport::Transport>>,
    pub fetch: Option<Arc<dyn ud_adapters::fetch::HttpFetch>>,
    /// Documentation lookup's fetcher.
    pub docs: Option<Arc<dyn ud_adapters::fetch::HttpFetch>>,
    pub env: Option<FixedEnv>,
    /// Keys in this store instead of the private file store under the
    /// state directory.
    pub secret_store: Option<Arc<dyn ud_secrets::SecretStore>>,
    /// How Pi is launched; `None` is Pi not found at start. A relative
    /// state directory is taken under the test's.
    pub assistant: Option<ud_web::AssistantLaunch>,
    /// The assistant panel's bounds instead of DESIGN's.
    pub panel: Option<ud_web::PanelOptions>,
    /// Read helper builds to stage (DESIGN 3.7.0).
    pub helpers: Option<std::path::PathBuf>,
    /// The configured origin instead of the listener's own address.
    pub origin: Option<String>,
    /// `serve --pi-updates` (PLAN M8).
    pub pi_updates: bool,
    /// The fake `ssh` records the keys each connection after a fetch
    /// trusted, in `trusted.log` (off unless a test reads it).
    pub record_trusted: bool,
    /// The release root wrapper's bytes the install bundles offer (PLAN
    /// Task 27 Part E); `None`: no wrapper configured.
    pub root_wrapper: Option<Vec<u8>>,
    /// The release account helper's bytes the install bundles offer beside
    /// it (PLAN Task 28 Part B2b); `None`: no helper configured.
    pub account_helper: Option<Vec<u8>>,
    /// Each probe command's timeout instead of 5 seconds (review P203-C1:
    /// a test that holds a command longer than that gives it more).
    pub probe_timeout: Option<std::time::Duration>,
    /// Starts the desk without configured checks.
    pub no_checks: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            secure_cookies: false,
            catalog: true,
            fake_ssh: false,
            transport: None,
            fetch: None,
            docs: None,
            env: None,
            secret_store: None,
            assistant: None,
            panel: None,
            helpers: None,
            origin: None,
            pi_updates: false,
            record_trusted: false,
            root_wrapper: None,
            account_helper: None,
            probe_timeout: None,
            no_checks: false,
        }
    }
}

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

/// Synthetic ed25519-shaped public keys (32 random-looking bytes each).
pub const KEY_A: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8g";
pub const KEY_B: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP79/Pv6+fj39vX08/Lx8O/u7ezr6uno5+bl5OPi4eDf";
pub const KEY_C: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEBBQkNERUZHSElKS0xNTk9QUVJTVFVWV1hZWltcXV5f";

/// A fake `ssh`. Its HOME (the fixed env's home) holds `server_key`, the
/// key the "server" presents, and optionally `mangle_quotes` and
/// `extra_keys` (more keys, one a line, that a fetch also writes). Every
/// non-`-G` call is appended to `calls.log` there. With `record_trusted`
/// there (`Options::record_trusted`), every connection after a fetch
/// appends the keys it trusted to `trusted.log`.
///
/// With a `probe` directory there ([`fake_probe_host`]), the capability
/// probe's commands (PLAN Task 27) are answered from it rather than run:
/// `id -un` names the login's account (or `probe/as-<login>`), and
/// `probe/systemd`, `probe/passwd`, `probe/date`, `probe/manager-<login>`,
/// `probe/linger-<login>`, `probe/uid-<login>` (`id -u`, 1001 without it)
/// and `probe/machine-id` give the answers. With `probe/run-others`, any
/// other command runs as it would without a `probe` directory. A `probe/hold-systemd`,
/// `probe/hold-date`, `probe/hold-idu` or `probe/hold-mid` file holds the next `test -d
/// /run/systemd/system`, `date`, `id -u` or `cat /etc/machine-id` command (the last with
/// the id `probe/machine-id` held when it was asked), after its host key was checked, until
/// `probe/release-<name>` exists (`probe/held-<name>` shows it is held);
/// only one command takes each hold. A `probe/fail-<name>` (any login) or
/// `probe/fail-<name>-<login>` file, for `systemd`, `date`, `idun` (`id
/// -un`) or `printf` (the quoting probe), makes that command print the
/// file on stderr and exit 255, as `ssh` does when it fails. PLAN Task 27
/// Part E: `systemctl --version` answers `probe/systemd-version`, and the
/// root wrapper (`sudo -n` with the frame on standard input, kept in
/// `probe/last-frame`) answers `probe/wrapper-answer` with `@RID@` set to
/// the frame's request id, sealed for the frame as the wrapper seals it by
/// a [`seal_wrapper_answers`] the test runs (review P226-C1: a shell
/// cannot compute the HMAC); without those files both fail. Only the fixed quoting
/// probe still runs; every other command fails, so nothing of the machine
/// running the tests is read.
fn write_fake_ssh(bin: &Path, home: &Path) {
    let g_answer_text = g_answer(GOOD_G);
    let script = format!(
        r#"#!/bin/sh
if [ "$3" = "-G" ]; then {g_answer_text}; exit 0; fi
echo "$*" >> "$HOME/calls.log"
kh=""; strict=""; prev=""; login=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then
    case "$a" in
      UserKnownHostsFile=*) kh="${{a#UserKnownHostsFile=}}";;
      StrictHostKeyChecking=*) strict="${{a#StrictHostKeyChecking=}}";;
    esac
  fi
  [ "$prev" = "-l" ] && login="$a"
  prev="$a"
done
n=$#; eval "host=\${{$((n-1))}}"; eval "remote=\${{$n}}"
key=$(cat "$HOME/server_key")
if [ "$strict" = "accept-new" ]; then
  [ -f "$HOME/slow_fetch" ] && sleep 1
  echo "$host $key" >> "$kh"
  if [ -f "$HOME/extra_keys" ]; then
    while read -r k; do echo "$host $k" >> "$kh"; done < "$HOME/extra_keys"
  fi
  [ -f "$HOME/slow_after_fetch" ] && sleep 1
  echo "deploy@$host: Permission denied (publickey)." >&2
  exit 255
fi
if [ -f "$HOME/record_trusted" ]; then
  {{ cat "$kh" 2>/dev/null; echo "--"; }} >> "$HOME/trusted.log"
fi
if ! grep -qxF "$host $key" "$kh" 2>/dev/null; then
  echo "Host key verification failed." >&2; exit 255
fi
p="$HOME/probe"
if [ -d "$p" ]; then
  echo "$login $remote" >> "$HOME/probe.log"
  tag=""
  case "$remote" in
    *"'test' '-d' '/run/systemd/system'") tag=systemd;;
    *"'date' '-u' '+%s'") tag=date;;
    *"'id' '-un'") tag=idun;;
    *"'id' '-u'") tag=idu;;
    *"'cat' '/etc/machine-id'") tag=mid; mid=$(cat "$p/machine-id" 2>/dev/null) || mid="";;
    *"'printf' "*) tag=printf;;
  esac
  if [ -n "$tag" ] && mv "$p/hold-$tag" "$p/held-$tag" 2>/dev/null; then
    while [ ! -f "$p/release-$tag" ]; do sleep 0.05; done
  fi
  for f in "$p/fail-$tag" "$p/fail-$tag-$login"; do
    if [ -n "$tag" ] && [ -f "$f" ]; then cat "$f" >&2; exit 255; fi
  done
  case "$remote" in
    *"'id' '-un'") if [ -f "$p/as-$login" ]; then cat "$p/as-$login"; else echo "$login"; fi; exit 0;;
    *"'test' '-d' '/run/systemd/system'") [ -f "$p/systemd" ] && exit 0; exit 1;;
    *"'getent' 'passwd'") [ -f "$p/passwd" ] || exit 2; cat "$p/passwd"; exit 0;;
    *"'date' '-u' '+%s'") cat "$p/date"; exit 0;;
    *"systemctl --user"*"'show' '--property=Version'")
      [ -f "$p/manager-$login" ] && {{ echo Version=257; exit 0; }}
      echo "Failed to connect to bus" >&2; exit 1;;
    *"'loginctl' 'show-user' '--property=Linger' '--value' "*)
      if [ -f "$p/linger-$login" ]; then echo yes; else echo no; fi; exit 0;;
    *"'id' '-u'") if [ -f "$p/uid-$login" ]; then cat "$p/uid-$login"; else echo 1001; fi; exit 0;;
    *"'cat' '/etc/machine-id'") [ -n "$mid" ] || exit 1; echo "$mid"; exit 0;;
    *"'systemctl' '--version'")
      [ -f "$p/systemd-version" ] || exit 1; cat "$p/systemd-version"; exit 0;;
    *"'sudo' '-n' '/usr/local/libexec/update-desk/ud-root'")
      body=$(cat); printf '%s' "$body" > "$p/last-frame"
      [ -f "$p/wrapper-answer" ] || {{ echo "sudo: a password is required" >&2; exit 1; }}
      printf '%s' "$body" > "$p/frame.tmp"; mv "$p/frame.tmp" "$p/frame-pending"
      i=0
      while [ ! -f "$p/sealed" ]; do
        i=$((i+1)); [ "$i" -gt 400 ] && {{ echo "fake ssh: nothing sealed the answer" >&2; exit 1; }}
        sleep 0.05
      done
      cat "$p/sealed"; rm -f "$p/sealed"; exit 0;;
    *"'printf' "*) ;;
    *) [ -f "$p/run-others" ] || {{ echo "fake ssh: not a probe command" >&2; exit 127; }};;
  esac
fi
case "$remote" in
  *"'id' '-un'") [ -f "$HOME/slow_id" ] && sleep 1; echo deploy; exit 0;;
  *"'id' '-u'") echo 1001; exit 0;;
esac
if [ -f "$HOME/mangle_quotes" ]; then remote=$(printf '%s' "$remote" | tr -d "'"); fi
exec /bin/sh -c "$remote"
"#
    );
    let src = bin.join("ssh.src");
    std::fs::write(&src, script).unwrap();
    let ok = std::process::Command::new("/bin/cp")
        .arg(&src)
        .arg(bin.join("ssh"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    std::fs::set_permissions(
        bin.join("ssh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    std::fs::write(home.join("server_key"), KEY_A).unwrap();
}

/// Starts the owner router on 127.0.0.1:0 with a fresh store.
pub async fn start(opts: Options) -> App {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Arc::new(Store::open(&dir.path().join("state")).unwrap());
    if opts.catalog {
        store.save_catalog(&examples(), Actor::Owner, 0).unwrap();
        let draft = store.scope().unwrap();
        store.save_scope(&draft.set, Actor::Owner, 0).unwrap();
    }
    start_with(dir, store, opts).await
}

/// Starts the owner router again on the state in `dir`, as `update-desk
/// serve` does after a restart without a proxy.
///
/// The open is retried briefly on `AlreadyRunning`: a child process another
/// test spawns in parallel can hold an inherited copy of the instance lock
/// until it execs (`ud-store/src/durable_tests.rs`'s note; P216's note on
/// the `install_bundle` flake).
pub async fn restart(dir: tempfile::TempDir, opts: Options) -> App {
    let state = dir.path().join("state");
    let mut store = Store::open(&state);
    for _ in 0..100 {
        if !matches!(store, Err(ud_store::StoreError::AlreadyRunning)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        store = Store::open(&state);
    }
    start_with(dir, Arc::new(store.unwrap()), opts).await
}

async fn start_with(dir: tempfile::TempDir, store: Arc<Store>, opts: Options) -> App {
    let clock = Arc::new(TestClock::new(t0()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let origin = opts.origin.clone().unwrap_or_else(|| base.clone());
    let local: Box<dyn ud_adapters::transport::Transport> =
        Box::new(FakeTransport::new(fake_handler));
    let mut ssh = None;
    if opts.fake_ssh {
        let bin = dir.path().join("fakebin");
        let home = dir.path().join("fakehome");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        // A home no other account could swap, whatever the umask: the
        // read helper is staged only beneath one (review P97-C1).
        std::fs::set_permissions(
            &home,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
        )
        .unwrap();
        write_fake_ssh(&bin, &home);
        // Review P261-C1: the possession proof runs the `ssh-keygen`
        // beside the desk's `ssh`: here, the real one.
        // A restart over the same directory finds it there already.
        if std::path::Path::new("/usr/bin/ssh-keygen").exists() && !bin.join("ssh-keygen").exists()
        {
            std::os::unix::fs::symlink("/usr/bin/ssh-keygen", bin.join("ssh-keygen")).unwrap();
        }
        if opts.record_trusted {
            std::fs::write(home.join("record_trusted"), "").unwrap();
        }
        let env = FixedEnv {
            path: format!("{}:/usr/bin:/bin", bin.display()),
            lang: "C.UTF-8".into(),
            home: Some(home.to_string_lossy().into_owned()),
        };
        ssh = Some(SshTransport::find(&env, dir.path().join("state/ssh/known_hosts")).unwrap());
    }
    let transport: Arc<dyn ud_adapters::transport::Transport> = match (&ssh, opts.transport) {
        (_, Some(t)) => t,
        (Some(s), None) => Arc::new(HostTransport {
            local,
            ssh: Some(Box::new(s.clone())),
        }),
        (None, None) => Arc::from(local),
    };
    let checks = Checks {
        transport,
        fetch: opts.fetch.unwrap_or_else(|| Arc::new(FixtureFetch::new())),
        docs: opts.docs.unwrap_or_else(|| Arc::new(FixtureFetch::new())),
        endpoints: Endpoints {
            npm: "https://registry.invalid".into(),
            pypi: "https://registry.invalid".into(),
            github: "https://registry.invalid".into(),
        },
        env: opts.env.unwrap_or_else(|| FixedEnv::standard(None)),
        probe_timeout: opts
            .probe_timeout
            .unwrap_or(std::time::Duration::from_secs(5)),
    };
    let state = AppState::new(
        store.clone(),
        clock.clone(),
        WebConfig {
            origin: origin.clone(),
            secure_cookies: opts.secure_cookies,
        },
        (!opts.no_checks).then_some(checks),
    );
    let state = match ssh {
        Some(s) => state.with_enrollment(s),
        None => state,
    };
    let state = state.with_secrets(match opts.secret_store {
        Some(s) => ud_web::SecretHome::Given(s),
        None => ud_web::SecretHome::Dir(dir.path().join("state/secrets")),
    });
    let state = match opts.helpers {
        Some(d) => state.with_helpers(ud_adapters::helper::HelperBuilds::new(d)),
        None => state,
    };
    let state = match opts.panel {
        Some(p) => state.with_panel(p),
        None => state,
    };
    let state = if opts.pi_updates {
        state.with_pi_updates(ud_adapters::checker_fetch::CheckerHttp::new().unwrap())
    } else {
        state
    };
    let state = match opts.root_wrapper {
        Some(b) => state
            .with_root_wrapper(ud_adapters::wrapper_release::ReleaseWrapper::from_bytes(b))
            .unwrap(),
        None => state,
    };
    let state = match opts.account_helper {
        Some(b) => state
            .with_account_helper(ud_adapters::xfer_release::ReleaseHelper::from_bytes(b))
            .unwrap(),
        None => state,
    };
    let state = match opts.assistant {
        Some(mut a) => {
            if a.paths.state_dir.is_relative() {
                a.paths.state_dir = dir.path().join(&a.paths.state_dir);
                std::fs::create_dir_all(&a.paths.state_dir).unwrap();
            }
            state.with_assistant(a)
        }
        None => state,
    };
    // The realm `update-desk serve` binds at start (no proxy), and the
    // bound address it accepts besides the origin (audit A-M1).
    let state = state.with_auth(None).unwrap().with_bind(addr);
    let app = owner_router(state.clone());
    let (shutdown, stop) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = stop.await;
            })
            .await
            .unwrap()
    });
    App {
        base,
        origin,
        dir,
        store,
        clock,
        state,
        server,
        shutdown,
    }
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

/// Headers a same-origin browser request would carry.
pub fn same_origin(app: &App) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("origin", HeaderValue::from_str(&app.origin).unwrap());
    h.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    h
}

/// A browser's first visit without a password (DESIGN 14.13): the client
/// then holds a session.
pub async fn open_client(app: &App) -> reqwest::Client {
    let c = client();
    let (s, body) = page(app, &c, "/").await;
    assert_eq!(s, 200, "{body}");
    c
}

/// The one-time setup code `update-desk serve` prints at start without a
/// password (owner decision 62); a new one replaces the last.
pub fn setup_code(app: &App) -> String {
    app.state
        .issue_setup_code()
        .unwrap()
        .expect("no password, so a setup code")
}

/// Settings, *Require a password*, from the client's session, with a fresh
/// setup code (none once a password is set, or behind a proxy).
pub async fn set_password(
    app: &App,
    c: &reqwest::Client,
    password: &str,
    confirm: &str,
) -> reqwest::Response {
    let code = app.state.issue_setup_code().unwrap().unwrap_or_default();
    set_password_with_code(app, c, &code, password, confirm).await
}

/// Settings, *Require a password*, with the setup code `code`.
pub async fn set_password_with_code(
    app: &App,
    c: &reqwest::Client,
    code: &str,
    password: &str,
    confirm: &str,
) -> reqwest::Response {
    let (_, html) = page(app, c, "/").await;
    c.post(format!("{}/api/auth/password", app.base))
        .headers(same_origin(app))
        .header("x-ud-csrf", csrf_of(&html))
        .header(CONTENT_TYPE, "application/json")
        .body(
            serde_json::json!({ "setup_code": code, "password": password, "confirm": confirm })
                .to_string(),
        )
        .send()
        .await
        .unwrap()
}

/// Turns the owner password on from a first visit; the client then holds
/// an owner session in password mode, recently authenticated.
pub async fn owner_client(app: &App) -> reqwest::Client {
    let c = open_client(app).await;
    let r = set_password(app, &c, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    c
}

pub async fn page(app: &App, c: &reqwest::Client, path: &str) -> (u16, String) {
    let r = c.get(format!("{}{path}", app.base)).send().await.unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

/// The CSRF token rendered into every owner page.
/// The install script's link on an install page, as the browser follows it.
pub fn script_link(html: &str) -> String {
    let at = html.find("/install/script").expect("a script link");
    let start = html[..at].rfind('"').unwrap() + 1;
    let end = at + html[at..].find('"').unwrap();
    html[start..end].replace("&amp;", "&")
}

/// The destination token a page shows for `host` (reviews P412, P416):
/// what the discovery settings' `GET` answers; empty for no such host.
pub fn shown_destination(app: &App, host: &str) -> String {
    app.store
        .destination_token(host)
        .unwrap()
        .unwrap_or_default()
}

/// The destination an install page's forms were shown for (review P410
/// Major 2); empty when the page has none.
pub fn destination_of(html: &str) -> String {
    let at = r#"name="destination" value=""#;
    html.split_once(at)
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(v, _)| v.to_owned())
        .unwrap_or_default()
}

pub fn csrf_of(html: &str) -> String {
    let i = html.find(r#"name="ud-csrf" content=""#).expect("csrf meta");
    let rest = &html[i + r#"name="ud-csrf" content=""#.len()..];
    rest[..rest.find('"').unwrap()].to_owned()
}

pub async fn login(app: &App, c: &reqwest::Client, password: &str) -> reqwest::Response {
    c.post(format!("{}/login", app.base))
        .headers(same_origin(app))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!("password={}", password.replace(' ', "+")))
        .send()
        .await
        .unwrap()
}

pub fn fake_home(app: &App) -> std::path::PathBuf {
    app.dir.path().join("fakehome")
}

/// Seals the fake `ssh`'s root wrapper answers (see [`write_fake_ssh`]) as
/// the wrapper does (review P226-C1), under the host's request key
/// `key_hex`, until dropped: each frame left in `probe/frame-pending` is
/// answered with `probe/wrapper-answer` (`@RID@` its request id), sealed
/// for the frame, in `probe/sealed`. A frame not under `key_hex` is
/// refused unsealed (`bad_mac`), as the wrapper refuses one. As the
/// wrapper since review P229, an `act` is answered *claimed* with a claim
/// nonce, whatever the template; its `go` (or any other message) gets the
/// template.
pub struct Sealer {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Sealer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn seal_wrapper_answers(probe: &Path, key_hex: &str) -> Sealer {
    let key = ud_root_proto::message::parse_hex32(key_hex.as_bytes()).unwrap();
    let p = probe.to_path_buf();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = stop.clone();
    let thread = std::thread::spawn(move || {
        while !s.load(std::sync::atomic::Ordering::SeqCst) {
            let pending = p.join("frame-pending");
            if let Ok(frame) = std::fs::read(&pending) {
                std::fs::remove_file(&pending).unwrap();
                let template = std::fs::read_to_string(p.join("wrapper-answer")).unwrap();
                let mut line = match ud_root_proto::decode(&frame, &key) {
                    Ok(m) => {
                        let text = if m.kind == ud_root_proto::Kind::Act {
                            format!(
                                r#"{{"wrapper":{{"version":"0.1.0"}},"reply":{{"request_id":"{}","state":"claimed","nonce":"{}"}}}}"#,
                                m.request_id,
                                "c".repeat(32)
                            )
                        } else {
                            template.replace("@RID@", &m.request_id)
                        };
                        let a: ud_root_proto::Answer = serde_json::from_str(&text).unwrap();
                        ud_root_proto::seal::seal_for(&frame, &key, &a).unwrap()
                    }
                    Err(_) => {
                        br#"{"wrapper":{"version":"0.1.0"},"refused":{"code":"bad_mac"}}"#.to_vec()
                    }
                };
                line.push(b'\n');
                let tmp = p.join("sealed.tmp");
                std::fs::write(&tmp, line).unwrap();
                std::fs::rename(&tmp, p.join("sealed")).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    Sealer {
        stop,
        thread: Some(thread),
    }
}

/// Answers the capability probe's commands on the fake `ssh` host (see
/// [`write_fake_ssh`]): a systemd host whose clock reads the test clock's
/// start, with `passwd` as its account database; `managers` have a user
/// manager with lingering on.
pub fn fake_probe_host(app: &App, passwd: &str, managers: &[&str]) {
    let p = fake_home(app).join("probe");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("systemd"), "").unwrap();
    std::fs::write(p.join("passwd"), passwd).unwrap();
    std::fs::write(p.join("date"), format!("{}\n", t0().timestamp())).unwrap();
    for m in managers {
        std::fs::write(p.join(format!("manager-{m}")), "").unwrap();
        std::fs::write(p.join(format!("linger-{m}")), "").unwrap();
    }
}

/// A login identity for the fake `ssh` (PLAN Task 27): the path of a
/// private key that does not exist, beside its public key `key`. The
/// desk reads only the public key.
pub fn login_identity(app: &App, name: &str, key: &str) -> String {
    let dir = app.dir.path().join("keys");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{name}.pub")),
        format!("{key} {name}@demo\n"),
    )
    .unwrap();
    dir.join(name).display().to_string()
}

/// A real login identity made by OpenSSH's `ssh-keygen` (PLAN Task 28b,
/// review P261-C1: a sealing bundle proves the desk holds the private key,
/// by a signature): the private key's path and its public key line
/// (`<type> <base64>`). The fake `ssh` ignores keys.
pub fn login_identity_generated(app: &App, name: &str) -> (String, String) {
    let dir = app.dir.path().join("keys");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let ok = std::process::Command::new("/usr/bin/ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "desk@demo", "-f"])
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .status()
        .expect("OpenSSH's ssh-keygen at /usr/bin/ssh-keygen")
        .success();
    assert!(ok);
    let line = std::fs::read_to_string(dir.join(format!("{name}.pub"))).unwrap();
    let mut w = line.split_whitespace();
    let key = format!("{} {}", w.next().unwrap(), w.next().unwrap());
    (path.display().to_string(), key)
}

/// Waits until `path` exists (a held fake `ssh` command, for example).
pub async fn wait_for(path: &std::path::Path) {
    for _ in 0..500 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("{} never appeared", path.display());
}

/// The probe commands the fake `ssh` answered, as `<login> <remote>`.
pub fn probe_calls(app: &App) -> Vec<String> {
    std::fs::read_to_string(fake_home(app).join("probe.log"))
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

pub fn ssh_calls(app: &App) -> Vec<String> {
    std::fs::read_to_string(fake_home(app).join("calls.log"))
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// POSTs JSON with a valid CSRF token and Origin.
pub async fn api(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let r = c
        .post(format!("{}{path}", app.base))
        .headers(same_origin(app))
        .header("x-ud-csrf", csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    let v = serde_json::from_str(&text).unwrap_or(serde_json::json!({ "text": text }));
    (status, v)
}

pub fn catalog_rev(app: &App) -> i64 {
    app.store.current_catalog().unwrap().map_or(0, |(r, _)| r)
}

impl App {
    /// No enrollment is waiting for confirmation.
    pub fn state_pending_is_empty(&self) -> bool {
        self.state.pending_enrollments() == 0
    }
}

/// Sends JSON with any method, a valid CSRF token and Origin.
pub async fn call(
    app: &App,
    c: &reqwest::Client,
    csrf: &str,
    method: reqwest::Method,
    path: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value, String) {
    let r = c
        .request(method, format!("{}{path}", app.base))
        .headers(same_origin(app))
        .header("x-ud-csrf", csrf)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    let v = serde_json::from_str(&text).unwrap_or(serde_json::json!({ "text": text }));
    (status, v, text)
}

/// Posts the install page's *Create install bundle* form for `host_id`
/// with `headers` and the client's CSRF token (or `csrf`, when given):
/// the status and `Location` (review P194-C3).
pub async fn create_install_bundle(
    app: &App,
    c: &reqwest::Client,
    host_id: &str,
    headers: HeaderMap,
    csrf: Option<&str>,
) -> (u16, String) {
    let token = match csrf {
        Some(t) => t.to_owned(),
        None => csrf_of(&page(app, c, "/").await.1),
    };
    let destination = destination_of(&page(app, c, &format!("/hosts/{host_id}/install")).await.1);
    let r = c
        .post(format!("{}/hosts/{host_id}/install", app.base))
        .headers(headers)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(format!("csrf={token}&destination={destination}"))
        .send()
        .await
        .unwrap();
    let location = r
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (r.status().as_u16(), location)
}

/// The Node runtime with Playwright a browser test runs under
/// (`UD_PLAYWRIGHT_NODE`). Owner decision 56: without it the test **fails**,
/// unless the browser skip variable (`skip::BROWSER`) is exactly `1`; then
/// `None`, after the shared `SKIPPED` line (`tests/support/skip.rs`).
pub fn playwright_node_or_skip() -> Option<String> {
    if let Ok(node) = std::env::var("UD_PLAYWRIGHT_NODE") {
        return Some(node);
    }
    skip::or_fail(
        skip::BROWSER,
        "the browser test",
        "UD_PLAYWRIGHT_NODE does not name a Node runtime with Playwright",
    );
    None
}
