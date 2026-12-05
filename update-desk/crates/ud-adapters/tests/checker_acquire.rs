//! The card checker's acquisition (DESIGN 14.2; PLAN Task 25), as `proc`
//! tests: real child processes, with shell scripts standing in for the
//! host's programs on a private temporary `PATH`.

#[path = "../../../tests/support/reopen.rs"]
mod reopen;

use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use ud_adapters::checker::{CheckTarget, CheckerDeps, acquire, run_registry_reader};
use ud_adapters::checker_fetch::CheckerHttp;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FixedEnv, LocalTransport, Transport, TransportError};
use ud_adapters::upstream::Endpoints;
use ud_core::checker::{
    Author, CheckInput, InstalledOutcome, InstalledRead, UpstreamOutcome, UpstreamRead, Verdict,
    class,
};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::hosts::HostSpec;
use ud_core::templates::ProbeRegistry;

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// Writes an executable shell script. A short-lived child writes the
/// file, so this multi-threaded test process never holds a writable
/// descriptor to it: a child that another test forks meanwhile would
/// inherit one until its own `exec`, and running the script while any
/// process has it open for writing fails with `ETXTBSY`, which the
/// transport reports as `io` (review P199-C2's probable cause of an early
/// `io`).
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::io::Write;
    let p = dir.join(name);
    let mut w = std::process::Command::new("/bin/sh")
        .args(["-c", "exec /bin/cat > \"$1\"", "sh"])
        .arg(&p)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = w.stdin.take().unwrap();
    stdin
        .write_all(format!("#!/bin/sh\n{body}").as_bytes())
        .unwrap();
    drop(stdin);
    assert!(w.wait().unwrap().success(), "writing {}", p.display());
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// A transport that records each error the one it wraps returns, so a
/// test that fails can name the underlying transport error behind a
/// class such as `io` (review P199-C2). Test-only diagnostics: the
/// result is passed through unchanged.
struct Recording<'a> {
    inner: &'a dyn Transport,
    errors: std::sync::Mutex<Vec<String>>,
}

impl<'a> Recording<'a> {
    fn new(inner: &'a dyn Transport) -> Self {
        Recording {
            inner,
            errors: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn keep(&self, r: Result<CmdOutput, TransportError>) -> Result<CmdOutput, TransportError> {
        if let Err(e) = &r {
            self.errors
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(format!("{e:?}: {e}"));
        }
        r
    }

    fn errors(&self) -> Vec<String> {
        std::mem::take(
            &mut self
                .errors
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

#[async_trait::async_trait]
impl Transport for Recording<'_> {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.keep(self.inner.run(dest, argv, env, limit, timeout).await)
    }

    async fn run_with_input(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.keep(
            self.inner
                .run_with_input(dest, argv, env, input, limit, timeout)
                .await,
        )
    }
}

/// Every fake program appends `name args` to the log, using only shell
/// builtins (the `PATH` holds nothing else).
fn logged(log: &Path, body: &str) -> String {
    format!(
        "printf '%s\\n' \"${{0##*/}} $*\" >> '{}'\n{body}",
        log.display()
    )
}

fn host() -> HostSpec {
    HostSpec::local("demo-local", "Demo").unwrap()
}

fn enrolment(roots: Vec<String>, user: Option<&str>) -> HostEnrolment {
    let mut accounts = vec![EnrolledAccount {
        name: "update-desk".into(),
        dedicated: true,
        login_key_id: "key-1".into(),
        user_manager: true,
    }];
    if let Some(u) = user {
        accounts.push(EnrolledAccount {
            name: u.into(),
            dedicated: false,
            login_key_id: "key-2".into(),
            user_manager: true,
        });
    }
    HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts,
        exploration_roots: roots,
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            }),
            wrapper_trusted: true,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap(),
            separation: None,
            separation_result: None,
        },
    }
}

struct Deps {
    transport: LocalTransport,
    http: CheckerHttp,
    installed: FixtureFetch,
    endpoints: Endpoints,
    env: FixedEnv,
}

impl Deps {
    fn new(path: &Path) -> Deps {
        Deps {
            transport: LocalTransport,
            http: CheckerHttp::new().unwrap(),
            installed: FixtureFetch::new(),
            endpoints: Endpoints::default(),
            env: FixedEnv {
                path: path.display().to_string(),
                lang: "C.UTF-8".into(),
                home: None,
            },
        }
    }
}

fn redact(s: &str) -> String {
    s.to_owned()
}

async fn run_checker(d: &Deps, input: CheckInput) -> (CheckInput, ud_core::checker::CheckResult) {
    let deps = CheckerDeps {
        transport: &d.transport,
        upstream: &d.http,
        installed_fetch: &d.installed,
        endpoints: &d.endpoints,
        env: &d.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let h = host();
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    acquire(&deps, &target, input).await
}

const APT_CARD: &str = "card_version = 2\nid = \"demo-local-demo-daemon\"\nname = \"Demo daemon\"\nkind = \"app\"\nhost = \"demo-local\"\n\
[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-daemon\"\n\
[upstream]\nadapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"debian\"\nchannel = \"stable\"\n\
[update]\nkind = \"apt\"\npackages = [\"demo-daemon\"]\n\
[health]\nunit = { name = \"demo-daemon.service\" }\n\
[backup]\n";

const POLICY: &str = "demo-daemon:\n  Installed: 2.4.1-1\n  Candidate: 2.4.2-1\n  Version table:\n     2.4.2-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n *** 2.4.1-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n        100 /var/lib/dpkg/status\n";

/// A fake apt host: `dpkg-query`, `apt-cache`, `systemctl`, `dpkg`, `id`
/// and `getent`, each logging its call.
fn apt_host(bin: &Path, log: &Path) {
    // The transport account's user manager is reached through `sh`.
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    script(
        bin,
        "dpkg-query",
        &logged(
            log,
            "case \"$1\" in\n\
             --showformat=*) printf 'ii \\t2.4.1-1\\n' ;;\n\
             -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
             -L) printf '/.\\n/lib/systemd/system/demo-daemon.service\\n/usr/sbin/demo-daemon\\n' ;;\n\
             -S) printf 'demo-daemon: /lib/systemd/system/demo-daemon.service\\n' ;;\n\
             esac\n",
        ),
    );
    script(
        bin,
        "apt-cache",
        &logged(log, &format!("printf '%s' '{POLICY}'\n")),
    );
    script(
        bin,
        "systemctl",
        &logged(
            log,
            "seen=0\nfor a in \"$@\"; do\n\
             if [ \"$seen\" = 1 ]; then\n\
             printf 'Id=%s\\nNames=%s\\nLoadState=loaded\\nActiveState=active\\nSubState=running\\n' \"$a\" \"$a\"\n\
             if [ \"$a\" = demo-daemon.service ]; then printf 'FragmentPath=/lib/systemd/system/demo-daemon.service\\nRequires=sysinit.target\\n'; fi\n\
             printf 'SuccessAction=none\\nFailureAction=none\\nStartLimitAction=none\\nJobTimeoutAction=none\\n\\n'\n\
             fi\n\
             [ \"$a\" = -- ] && seen=1\n\
             done\n\
             exit 0\n",
        ),
    );
    script(bin, "dpkg", &logged(log, ""));
    script(
        bin,
        "id",
        &logged(
            log,
            "case \"$1\" in -un) echo update-desk ;; -u) echo 990 ;; esac\n",
        ),
    );
    script(
        bin,
        "getent",
        &logged(
            log,
            "printf 'update-desk:x:990:990::/var/lib/update-desk:/bin/sh\\n'\n",
        ),
    );
}

#[tokio::test]
async fn installed_reader_runs_once_on_fake_host() {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let deps = Deps::new(&bin);
    let e = enrolment(vec!["/srv/demo".into()], None);
    let input = CheckInput::new(
        APT_CARD,
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    let (input, result) = run_checker(&deps, input).await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    let calls = std::fs::read_to_string(&log).unwrap();
    let reader_runs = calls
        .lines()
        .filter(|l| l.starts_with("dpkg-query --showformat="))
        .count();
    assert_eq!(reader_runs, 1, "{calls}");
    // The upstream is the host's apt-cache, hashed, not kept.
    let up = input.evidence.upstream.as_ref().unwrap();
    assert!(
        matches!(&up.outcome, UpstreamOutcome::Fetched { version: Some(v), .. } if v == "2.4.2-1")
    );
    assert_eq!(up.bodies.len(), 1);
    assert!(
        !serde_json::to_string(&input)
            .unwrap()
            .contains("deb.example")
    );
    // Every host fact consulted is stored, with the parsers' versions.
    let h = input.evidence.host.as_ref().unwrap();
    assert_eq!(h.transport_account.as_deref(), Some("update-desk"));
    assert!(h.packages.as_ref().unwrap()[0].installed);
    assert_eq!(
        h.package_units.as_ref().unwrap()[0].defines,
        ["demo-daemon.service"]
    );
    assert_eq!(h.units.as_ref().unwrap().units.len(), 2);
    assert!(h.apt_restore.as_ref().unwrap()[0].in_repository);
    assert!(input.parsers.contains_key("systemctl-show"));
    // Nothing was run as root, and nothing ran outside the fake PATH.
    assert!(!calls.contains("sudo"));
    // The stored input evaluates to the same result.
    let replay = ud_core::checker::evaluate(&input, &ProbeRegistry::builtin());
    assert_eq!(replay, result);
}

/// PLAN Task 28 Part A: the pre-start check's re-read uses the card's
/// reader alone, as a check does: one `dpkg-query`, nothing else.
#[tokio::test]
async fn installed_now_reads_with_the_cards_reader_alone() {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let deps = Deps::new(&bin);
    let input = CheckInput::new(APT_CARD, "demo-local", None, Author::Assistant, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let cd = CheckerDeps {
        transport: &deps.transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let h = host();
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let read = ud_adapters::checker::installed_now(&cd, &target, &parsed.machine, None).await;
    assert!(
        matches!(&read.outcome, InstalledOutcome::Version { version } if version == "2.4.1-1"),
        "{read:?}"
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.starts_with("dpkg-query --showformat="), "{calls}");
}

/// The apt host of [`apt_host`] whose system manager also has the
/// unrelated services `listed`, each answering the service query with
/// `DropInPaths=<its value>` (review P188).
async fn apt_check_with_services(
    listed: &[(&str, &str)],
) -> (CheckInput, ud_core::checker::CheckResult) {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let units: String = listed
        .iter()
        .map(|(n, _)| format!("printf '%s\\n' '{n} loaded active running Other'\n"))
        .collect();
    // Each value is printed verbatim inside single quotes.
    let blocks: String = listed
        .iter()
        .map(|(n, dropins)| {
            format!(
                "printf '%s\\n' 'Id={n}' 'ActiveState=active' 'UnitFileState=static' 'FragmentPath=/usr/lib/systemd/system/{n}' 'DropInPaths={dropins}' ''\n"
            )
        })
        .collect();
    let apt_systemctl = std::fs::read_to_string(bin.join("systemctl")).unwrap();
    let body = apt_systemctl.strip_prefix("#!/bin/sh\n").unwrap();
    script(
        &bin,
        "systemctl",
        &format!(
            "case \"$1 $3\" in\n\
             'list-units '*) {units}exit 0 ;;\n\
             'show '*EnvironmentFiles*) {blocks}exit 0 ;;\n\
             esac\n{body}"
        ),
    );
    let deps = Deps::new(&bin);
    let e = enrolment(vec!["/srv/demo".into()], None);
    let input = CheckInput::new(
        APT_CARD,
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    run_checker(&deps, input).await
}

/// `systemctl show` of Debian 13's `openssh-server` 1:10.0p1-7+deb13u4
/// (systemd 257.13), as it printed them.
const SSH_SHOWN: [(&str, &str); 2] = [
    (
        "ssh.service",
        "Id=ssh.service\nNames=ssh.service sshd.service\nRequires=-.mount sysinit.target system.slice\nWants=sshd-keygen.service\nBindsTo=\nOnSuccess=\nOnFailure=\nLoadState=loaded\nActiveState=active\nSubState=running\nFragmentPath=/usr/lib/systemd/system/ssh.service\nDropInPaths=\nJobTimeoutAction=none\nStartLimitAction=none\nFailureAction=none\nSuccessAction=none\n",
    ),
    (
        "sshd@sshd-keygen.service",
        "Id=sshd@sshd-keygen.service\nNames=sshd@sshd-keygen.service sshd-unix-local@sshd-keygen.service\nRequires=sysinit.target system-sshd.slice -.mount\nWants=sshd-keygen.service\nBindsTo=\nOnSuccess=\nOnFailure=\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nFragmentPath=/usr/lib/systemd/system/sshd@.service\nDropInPaths=\nJobTimeoutAction=none\nStartLimitAction=none\nFailureAction=none\nSuccessAction=none\n",
    ),
];

const SSH_LISTED: &str = "getty@tty1.service                                                                            loaded    active   running Getty on tty1\npostfix@-.service                                                                             loaded    inactive dead    Postfix Mail Transport Agent (instance -, /etc/postfix-/)\nssh.service                                                                                   loaded    active   running OpenBSD Secure Shell server\nsshd@sshd-keygen.service                                                                      loaded    inactive dead    OpenBSD Secure Shell server per-connection daemon\n";

const SSH_FILES: &str = "/usr/lib/systemd/system/rescue-ssh.target\n/usr/lib/systemd/system/ssh.service\n/usr/lib/systemd/system/ssh.socket\n/usr/lib/systemd/system/sshd-keygen.service\n/usr/lib/systemd/system/sshd@.service\n";

async fn ssh_check(
    files: &str,
    listed: Option<&str>,
    shown: &[(&str, &str)],
    names: &[(&str, &str)],
) -> (
    CheckInput,
    ud_core::checker::CheckResult,
    BTreeSet<String>,
    bool,
) {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    script(
        &bin,
        "dpkg-query",
        &logged(
            &log,
            &format!(
                "case \"$1\" in\n\
                 --showformat=*) printf 'ii \\t2.4.1-1\\n' ;;\n\
                 -W) printf 'openssh-server\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
                 -L) printf '%s' '{files}' ;;\n\
                 -S) printf 'openssh-server: /usr/lib/systemd/system/ssh.service\\n' ;;\n\
                 esac\n"
            ),
        ),
    );
    script(
        &bin,
        "apt-cache",
        &logged(
            &log,
            &format!(
                "printf '%s' '{}'\n",
                POLICY.replace("demo-daemon", "openssh-server")
            ),
        ),
    );
    let arm = |of: &str, n: &str, b: &str| format!("{of}:{n}) printf '%s\\n' '{b}' ;;\n");
    let arms: String = names
        .iter()
        .map(|(n, b)| arm("Id,Names", n, b))
        .chain(shown.iter().chain(&SSH_SHOWN).map(|(n, b)| arm("*", n, b)))
        .collect();
    let instances = match listed {
        Some(l) => format!("printf '%s' '{l}'; exit 0"),
        None => "exit 1".to_owned(),
    };
    script(
        &bin,
        "systemctl",
        &logged(
            &log,
            &format!(
                "case \"$*\" in\n\
                 --user*) exit 0 ;;\n\
                 'list-units '*--full*) {instances} ;;\n\
                 list-unit*) exit 0 ;;\n\
                 esac\n\
                 p=\"$3\"; shift 4\n\
                 for a in \"$@\"; do\n\
                 case \"$p:$a\" in\n\
                 *@.*) printf 'Failed to get properties: Unit name %s is neither a valid invocation ID nor unit name.\\n' \"$a\" >&2; exit 1 ;;\n\
                 {arms}\
                 *) printf 'Id=%s\\nNames=%s\\nLoadState=loaded\\nActiveState=inactive\\nSubState=dead\\nFragmentPath=/usr/lib/systemd/system/%s\\nSuccessAction=none\\nFailureAction=none\\nStartLimitAction=none\\nJobTimeoutAction=none\\n\\n' \"$a\" \"$a\" \"$a\" ;;\n\
                 esac\n\
                 done\n\
                 exit 0\n"
            ),
        ),
    );
    let deps = Deps::new(&bin);
    let e = enrolment(vec!["/srv/demo".into()], None);
    let card = APT_CARD
        .replace("\"demo-daemon.service\"", "\"ssh.service\"")
        .replace("\"demo-daemon\"", "\"openssh-server\"");
    let input = CheckInput::new(
        &card,
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    let (input, result) = run_checker(&deps, input).await;
    let calls = std::fs::read_to_string(&log).unwrap();
    let asked = calls
        .lines()
        .filter_map(|l| l.strip_prefix("systemctl show -p ")?.split_once(" -- "))
        .flat_map(|(_, u)| u.split(' '))
        .map(str::to_owned)
        .collect();
    let listing = calls
        .lines()
        .any(|l| l.starts_with("systemctl list-units") && l.contains("--full"));
    (input, result, asked, listing)
}

#[tokio::test]
async fn a_package_with_a_template_unit_gets_its_units_facts() {
    let fact = |i: &CheckInput, n: &str| {
        i.evidence
            .host
            .as_ref()
            .unwrap()
            .units
            .as_ref()
            .and_then(|u| u.units.iter().find(|u| u.name == n))
            .cloned()
    };
    let plain = SSH_FILES.replace("/usr/lib/systemd/system/sshd@.service\n", "");
    let (without, result, _, listing) = ssh_check(&plain, Some(SSH_LISTED), &[], &[]).await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    assert!(!listing, "no template, nothing more is asked");
    let (with, result, asked, listing) = ssh_check(SSH_FILES, Some(SSH_LISTED), &[], &[]).await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    assert!(listing);
    assert!(
        !asked.iter().any(|u| u.contains("@.")),
        "no template is asked of systemctl show: {asked:?}"
    );
    let ssh = fact(&with, "ssh.service").unwrap();
    assert_eq!(Some(&ssh), fact(&without, "ssh.service").as_ref());
    assert_eq!(ssh.names, ["ssh.service", "sshd.service"]);
    assert_eq!(
        (ssh.load_state.as_str(), ssh.active_state.as_str()),
        ("loaded", "active")
    );
    assert_eq!(
        ssh.fragment_path.as_deref(),
        Some("/usr/lib/systemd/system/ssh.service")
    );
    let instance = fact(&with, "sshd@sshd-keygen.service").unwrap();
    assert_eq!(
        instance.fragment_path.as_deref(),
        Some("/usr/lib/systemd/system/sshd@.service")
    );
    for other in ["getty@tty1.service", "postfix@-.service", "sshd@.service"] {
        assert_eq!(fact(&with, other), None, "{other}");
    }
    assert!(
        with.evidence
            .host
            .as_ref()
            .unwrap()
            .units
            .as_ref()
            .unwrap()
            .complete
    );
    let u = |i: &CheckInput| {
        let mut v: Vec<_> = i
            .evidence
            .host
            .as_ref()
            .unwrap()
            .units
            .clone()
            .unwrap()
            .units;
        v.retain(|u| {
            !matches!(
                u.name.as_str(),
                "sshd@sshd-keygen.service" | "system-sshd.slice"
            )
        });
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    };
    assert_eq!(u(&with), u(&without), "the other units' facts are the same");
    assert_eq!(
        ud_core::checker::evaluate(&with, &ProbeRegistry::builtin()),
        result
    );
}

#[tokio::test]
async fn a_template_stands_for_its_loaded_instances_by_any_name() {
    let reason = |r: &ud_core::checker::CheckResult| match &r.verdict {
        Verdict::MonitorOnly { reason, .. } => reason.clone(),
        v => panic!("{v:?}"),
    };
    let reboots = |b: &str| b.replace("FailureAction=none", "FailureAction=reboot");
    let own = reboots(SSH_SHOWN[1].1);
    let (_, result, _, _) = ssh_check(
        SSH_FILES,
        Some(SSH_LISTED),
        &[("sshd@sshd-keygen.service", &own)],
        &[],
    )
    .await;
    assert!(
        reason(&result).contains("sshd@sshd-keygen.service has FailureAction=reboot"),
        "{}",
        reason(&result)
    );
    let listed = SSH_LISTED.replace("sshd@sshd-keygen.service", "other@sshd-keygen.service");
    let alias = reboots(SSH_SHOWN[1].1)
        .replace(
            "Id=sshd@sshd-keygen.service",
            "Id=other@sshd-keygen.service",
        )
        .replace("Names=sshd@", "Names=other@sshd-keygen.service sshd@");
    let (_, result, _, _) = ssh_check(
        SSH_FILES,
        Some(&listed),
        &[("other@sshd-keygen.service", &alias)],
        &[],
    )
    .await;
    assert!(
        reason(&result).contains("other@sshd-keygen.service has FailureAction=reboot"),
        "{}",
        reason(&result)
    );
    let none = SSH_LISTED.replace("sshd@sshd-keygen.service", "ssh-other.service       ");
    let (_, result, _, _) = ssh_check(SSH_FILES, Some(&none), &[], &[]).await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    let odd = |line: &str| format!("{SSH_LISTED}{line}\n");
    let odd = [
        odd("sshd@a|b.service loaded active running Odd"),
        odd("sshd@.service loaded active running Odd"),
        odd("sshd@a.service"),
        odd("other.target loaded active active Odd"),
        odd(""),
    ];
    for (listed, shown) in odd.iter().map(|l| (Some(l.as_str()), &[][..])).chain([
        (None, &[][..]),
        (
            Some(SSH_LISTED),
            &[("getty@tty1.service", "Names=\"getty@tty1.service\n")][..],
        ),
    ]) {
        let (input, result, _, _) = ssh_check(SSH_FILES, listed, shown, &[]).await;
        assert_eq!(input.evidence.host.as_ref().unwrap().units, None);
        assert!(
            reason(&result).contains("facts not available"),
            "{}",
            reason(&result)
        );
    }
}

const REBOOTS: &str = "Id=NAME\nNames=NAME\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nFragmentPath=/usr/lib/systemd/system/zz-many@.timer\nSuccessAction=none\nFailureAction=reboot\nStartLimitAction=none\nJobTimeoutAction=none\n";

/// `openssh-server` with a timer template and `count` loaded instances of
/// it, the last of which, if `last`, reboots the host when it fails.
async fn many_timers(count: usize, last: bool) -> (CheckInput, Verdict) {
    use std::fmt::Write as _;
    let files = format!("{SSH_FILES}/usr/lib/systemd/system/zz-many@.timer\n");
    let mut listed = SSH_LISTED.to_owned();
    for n in 0..count {
        writeln!(
            listed,
            "zz-many@{n:04}.timer loaded inactive dead Demo timer"
        )
        .unwrap();
    }
    let name = format!("zz-many@{:04}.timer", count - 1);
    let block = REBOOTS.replace("NAME", &name);
    let shown = [(name.as_str(), block.as_str())];
    let (input, result, _, _) =
        ssh_check(&files, Some(&listed), if last { &shown } else { &[] }, &[]).await;
    (input, result.verdict)
}

fn unit_count(i: &CheckInput) -> usize {
    let h = i.evidence.host.as_ref().unwrap();
    h.units.as_ref().unwrap().units.len()
}

#[tokio::test]
async fn every_listed_instance_is_read_whatever_batch_it_falls_in() {
    let (input, verdict) = many_timers(1, false).await;
    assert_eq!(verdict, Verdict::Accepted);
    let others = unit_count(&input) - 1;
    let subjects = 5;
    for count in [
        1,
        128 - subjects - 1,
        128 - subjects,
        128 - subjects + 1,
        127,
        128,
        129,
        256 - subjects,
        257,
        ud_core::checker::MAX_UNITS - others - 1,
        ud_core::checker::MAX_UNITS - others,
    ] {
        let (input, verdict) = many_timers(count, true).await;
        let name = format!("zz-many@{:04}.timer", count - 1);
        assert!(
            matches!(
                &verdict,
                Verdict::MonitorOnly { class: c, reason }
                    if c == ud_core::checker::class::REBOOT && reason.contains(&name)
            ),
            "{count}: {verdict:?}"
        );
        let h = input.evidence.host.as_ref().unwrap();
        let listed = h.template_instances.as_ref().unwrap();
        assert_eq!(listed.len(), count + 1, "with the ssh instance");
        for n in listed {
            assert!(
                h.units.as_ref().unwrap().units.iter().any(|u| u.name == *n),
                "{count}: {n} has no fact"
            );
        }
        let (input, verdict) = many_timers(count, false).await;
        assert_eq!(verdict, Verdict::Accepted, "{count}");
        assert_eq!(unit_count(&input), others + count);
    }
    for count in [
        ud_core::checker::MAX_UNITS - others + 1,
        ud_core::checker::MAX_UNITS,
        ud_core::checker::MAX_UNITS + 1,
    ] {
        for last in [false, true] {
            let (_, verdict) = many_timers(count, last).await;
            assert!(
                matches!(
                    &verdict,
                    Verdict::MonitorOnly { class: c, reason }
                        if c == ud_core::checker::class::FACTS_UNAVAILABLE
                            && reason.contains("closure incomplete")
                ),
                "{count} {last}: {verdict:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_alias_is_looked_for_only_in_a_whole_identity_answer() {
    let listed = SSH_LISTED.replace("sshd@sshd-keygen.service", "other@sshd-keygen.service");
    let own = "other@sshd-keygen.service";
    let unsafe_block = SSH_SHOWN[1]
        .1
        .replace(
            "Id=sshd@sshd-keygen.service",
            "Id=other@sshd-keygen.service",
        )
        .replace("Names=sshd@", "Names=other@sshd-keygen.service sshd@")
        .replace("FailureAction=none", "FailureAction=reboot");
    let identity = format!("Id={own}\nNames={own} sshd@sshd-keygen.service\n");
    let reason = |v: &Verdict| match v {
        Verdict::MonitorOnly { reason, .. } => reason.clone(),
        v => panic!("{v:?}"),
    };
    let (_, result, _, _) = ssh_check(
        SSH_FILES,
        Some(&listed),
        &[(own, &unsafe_block)],
        &[(own, &identity)],
    )
    .await;
    assert!(
        reason(&result.verdict).contains("has FailureAction=reboot"),
        "{:?}",
        result.verdict
    );
    for partial in [
        format!("Id={own}\n"),
        format!("Id={own}\nNames=\n"),
        format!("Names={own}\n"),
        format!("Id=\nNames={own}\n"),
        "Id=ssh.service\nNames=ssh.service\n".to_owned(),
        format!("Id=third@a.service\nNames={own}\n"),
        "Id=third@a.service\nNames=third@a.service\n".to_owned(),
        format!("Id={own}\nNames={own}\nNames={own} sshd@a.service\n"),
        format!("Id={own}\nNames=\"{own}\n"),
        String::new(),
        format!("Id={own}\nNames={own}\n\nId={own}\nNames={own}\n"),
    ] {
        let (input, result, _, _) = ssh_check(
            SSH_FILES,
            Some(&listed),
            &[(own, &unsafe_block)],
            &[(own, &partial)],
        )
        .await;
        let h = input.evidence.host.as_ref().unwrap();
        assert_eq!(h.template_instances, None, "{partial:?}");
        assert!(
            reason(&result.verdict).contains("facts not available"),
            "{partial:?}: {:?}",
            result.verdict
        );
    }
    for partial in [
        "Id=ssh.service\n",
        "Names=ssh.service\n",
        "Id=x.service\nNames=x.service\n",
    ] {
        let (input, result, _, _) = ssh_check(
            SSH_FILES,
            Some(SSH_LISTED),
            &[("ssh.service", partial)],
            &[],
        )
        .await;
        assert_eq!(input.evidence.host.as_ref().unwrap().units, None);
        assert!(
            reason(&result.verdict).contains("facts not available"),
            "{partial:?}"
        );
    }
}

/// Review P188: an unrelated service whose drop-in's file name holds a
/// `$` and a space, which systemd 257 prints as one quoted word, is a
/// valid service; step 7 for the apt item still has its services. Output
/// systemd does not print, even after a valid unit, leaves the scope
/// without facts, so step 7 is monitor only.
#[tokio::test]
async fn unrelated_service_with_a_quoted_drop_in_keeps_step_7() {
    // DropInPaths="/etc/systemd/system/demo-other.service.d/50-\$local x.conf" /etc/y.conf
    let printed = "\"/etc/systemd/system/demo-other.service.d/50-\\$local x.conf\" /etc/y.conf";
    let (input, result) =
        apt_check_with_services(&[("demo-a.service", ""), ("demo-other.service", printed)]).await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    let h = input.evidence.host.as_ref().unwrap();
    let system = h
        .services
        .as_ref()
        .unwrap()
        .iter()
        .find(|s| s.scope == "system")
        .unwrap();
    assert!(system.inspected && system.complete);
    let names: Vec<&str> = system.units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["demo-a.service", "demo-other.service"]);
    // A malformed record after a valid one: the valid prefix is discarded
    // with it, and the scope is not inspected.
    for bad in [
        "\"/etc/systemd/system/demo-other.service.d/50-\\x2d.conf\"",
        "\"/etc/systemd/system/demo-other.service.d/50-$local.conf\"",
        "\"/etc/systemd/system/demo-other.service.d/50 x.conf",
    ] {
        let (input, result) =
            apt_check_with_services(&[("demo-a.service", ""), ("demo-other.service", bad)]).await;
        let h = input.evidence.host.as_ref().unwrap();
        assert!(
            !h.services
                .as_ref()
                .unwrap()
                .iter()
                .any(|s| s.scope == "system"),
            "{bad}"
        );
        assert_eq!(
            monitor_reason(&result),
            (
                class::FACTS_UNAVAILABLE.to_owned(),
                "monitor only: the services of system cannot be inspected".to_owned()
            ),
            "{bad}"
        );
    }
}

/// The apt host of [`apt_host`] whose health unit has stock Debian 13
/// default dependencies: `Requires=sysinit.target system.slice` and
/// `Slice=system.slice`; `sysinit.target` wants `local-fs.target`, which
/// requires the root mount `-.mount` and has `OnFailure=emergency.target`;
/// `system.slice` and `-.mount` require the root slice `-.slice`. `unsafe_unit`,
/// if any, has `FailureAction=reboot-force`; `extra` is added to
/// `local-fs.target`'s `Requires=`. Returns the result and the call log.
async fn stock_chain_check(
    unsafe_unit: Option<&str>,
    extra: &str,
) -> (CheckInput, ud_core::checker::CheckResult, String) {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let failure = unsafe_unit.unwrap_or("");
    script(
        &bin,
        "systemctl",
        &logged(
            &log,
            &format!(
                "seen=0\nfor a in \"$@\"; do\n\
                 if [ \"$seen\" = 1 ]; then\n\
                 printf 'Id=%s\\nNames=%s\\nLoadState=loaded\\nActiveState=active\\nSubState=running\\n' \"$a\" \"$a\"\n\
                 case \"$a\" in\n\
                 demo-daemon.service) printf 'FragmentPath=/lib/systemd/system/demo-daemon.service\\nSlice=system.slice\\nRequires=sysinit.target system.slice\\n' ;;\n\
                 sysinit.target) printf 'Wants=local-fs.target\\n' ;;\n\
                 local-fs.target) printf 'Requires=-.mount{extra}\\nOnFailure=emergency.target\\n' ;;\n\
                 system.slice) printf 'Slice=-.slice\\nRequires=-.slice\\n' ;;\n\
                 '-.mount') printf 'Slice=-.slice\\nRequires=-.slice\\n' ;;\n\
                 esac\n\
                 action=none\n\
                 [ \"$a\" = '{failure}' ] && action=reboot-force\n\
                 printf 'SuccessAction=none\\nFailureAction=%s\\nStartLimitAction=none\\nJobTimeoutAction=none\\n\\n' \"$action\"\n\
                 fi\n\
                 [ \"$a\" = -- ] && seen=1\n\
                 done\n\
                 exit 0\n"
            ),
        ),
    );
    let deps = Deps::new(&bin);
    let e = enrolment(vec!["/srv/demo".into()], None);
    let input = CheckInput::new(
        APT_CARD,
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    let (input, result) = run_checker(&deps, input).await;
    (input, result, std::fs::read_to_string(&log).unwrap())
}

/// Regression fix (PLAN Task 25): an ordinary service's default
/// dependencies reach systemd's root units `-.mount` and `-.slice`. Both
/// are read, after `--`, so step 7 passes for a safe service, and a reboot
/// action anywhere on the chain, the root units included, still makes the
/// card monitor only.
#[tokio::test]
async fn stock_default_dependencies_reach_the_root_units() {
    let (input, result, calls) = stock_chain_check(None, "").await;
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    let units = input
        .evidence
        .host
        .as_ref()
        .unwrap()
        .units
        .as_ref()
        .unwrap();
    assert!(units.complete);
    let mut names: Vec<&str> = units.units.iter().map(|u| u.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "-.mount",
            "-.slice",
            "demo-daemon.service",
            "emergency.target",
            "local-fs.target",
            "sysinit.target",
            "system.slice",
        ]
    );
    // Every query names its units after `--`, so `-.mount` and `-.slice`
    // are never options.
    let shows: Vec<&str> = calls
        .lines()
        .filter(|l| l.starts_with("systemctl show"))
        .collect();
    assert!(!shows.is_empty(), "{calls}");
    for l in &shows {
        assert!(l.contains(" -- "), "{l}");
        for root in ["-.mount", "-.slice"] {
            if let Some(at) = l.find(&format!(" {root}")) {
                assert!(l.find(" -- ").unwrap() < at, "{l}");
            }
        }
    }
    assert!(shows.iter().any(|l| l.contains(" -.mount")), "{calls}");
    assert!(shows.iter().any(|l| l.contains(" -.slice")), "{calls}");

    for unsafe_unit in ["local-fs.target", "-.mount", "-.slice"] {
        let (_, result, _) = stock_chain_check(Some(unsafe_unit), "").await;
        assert_eq!(
            monitor_reason(&result),
            (
                class::REBOOT.to_owned(),
                format!(
                    "monitor only: a service of this item can reboot the host (a dependency, \
                     {unsafe_unit} has FailureAction=reboot-force)"
                )
            ),
            "{unsafe_unit}"
        );
    }
}

/// Any other dependency name starting with `-` is never queried: step 7
/// has no facts for it and the card is monitor only, as before the
/// regression fix. The walk that skipped it is not complete (review
/// P191-C2), so the reason names the incomplete closure.
#[tokio::test]
async fn other_leading_dash_dependencies_are_never_queried() {
    for bad in ["-x.service", "--help", "-.service"] {
        let (input, result, calls) = stock_chain_check(None, &format!(" {bad}")).await;
        assert_eq!(
            monitor_reason(&result),
            (
                class::FACTS_UNAVAILABLE.to_owned(),
                "monitor only: unit (closure incomplete) facts not available".to_owned()
            ),
            "{bad}"
        );
        let units = input
            .evidence
            .host
            .as_ref()
            .unwrap()
            .units
            .as_ref()
            .unwrap();
        assert!(!units.complete, "{bad}");
        assert!(
            units.units.iter().all(|u| u.name != bad),
            "{bad}: {units:?}"
        );
        // The dependency is retained, so step 7 follows it and refuses.
        assert!(
            units
                .units
                .iter()
                .any(|u| u.name == "local-fs.target" && u.requires.iter().any(|r| r == bad)),
            "{bad}: {units:?}"
        );
        assert!(
            !calls
                .lines()
                .any(|l| l.starts_with("systemctl") && l.split(' ').any(|w| w == bad)),
            "{bad}: {calls}"
        );
        // The root units were still read.
        assert!(calls.contains(" -.mount"), "{calls}");
    }
}

#[tokio::test]
async fn card_failing_format_runs_nothing() {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let deps = Deps::new(&bin);
    let e = enrolment(vec!["/srv/demo".into()], None);
    let card = APT_CARD.replace("[backup]\n", "");
    let input = CheckInput::new(
        &card,
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    let (_, result) = run_checker(&deps, input).await;
    assert!(matches!(result.verdict, Verdict::Failed { step: 1, .. }));
    assert!(
        !log.exists(),
        "a program ran for a card that does not parse"
    );
}

#[tokio::test]
async fn registry_reader_has_cleared_env_and_timeout() {
    let d = tmp();
    let reg = ProbeRegistry::builtin();
    let h = host();
    let env_file = d.path().join("env.txt");
    let node = script(
        d.path(),
        "node",
        &format!(
            "export -p > '{}'\n\
             if read -r line; then echo 'stdin was open'; exit 6; fi\n\
             [ \"$1\" = --version ] && [ $# = 1 ] || exit 4\n\
             echo v22.1.0\n",
            env_file.display()
        ),
    );
    let recording = Recording::new(&LocalTransport);
    let r = run_registry_reader(
        &recording,
        &h,
        "node",
        node.to_str().unwrap(),
        &reg,
        &redact,
    )
    .await;
    assert_eq!(
        r.outcome,
        InstalledOutcome::Version {
            version: "22.1.0".into()
        },
        "transport errors: {:?}; {r:?}",
        recording.errors()
    );
    let env = std::fs::read_to_string(&env_file).unwrap();
    let names: Vec<&str> = env
        .lines()
        .filter_map(|l| l.strip_prefix("export "))
        .map(|kv| kv.split('=').next().unwrap())
        .collect();
    for n in &names {
        assert!(
            ["PATH", "LANG", "PWD", "OLDPWD", "SHLVL", "_"].contains(n),
            "{n} reached the reader: {env}"
        );
    }
    assert!(names.contains(&"PATH") && !names.contains(&"HOME"), "{env}");
    assert!(env.contains("/usr/local/bin:/usr/bin:/bin"), "{env}");

    // The 10-second timeout. On failure the message names the underlying
    // transport error (review P199-C2); the assertion stays strict.
    let slow = script(d.path(), "slow-node", "exec /bin/sleep 60\n");
    let recording = Recording::new(&LocalTransport);
    let started = Instant::now();
    let r = run_registry_reader(
        &recording,
        &h,
        "node",
        slow.to_str().unwrap(),
        &reg,
        &redact,
    )
    .await;
    let took = started.elapsed();
    let errors = recording.errors();
    assert_eq!(
        r.outcome,
        InstalledOutcome::Failed {
            class: "timeout".into()
        },
        "after {took:?}; transport errors: {errors:?}; {r:?}"
    );
    assert_eq!(errors, ["Timeout: timed out"], "after {took:?}");
    assert!(
        took >= Duration::from_secs(9) && took < Duration::from_secs(20),
        "{took:?}; transport errors: {errors:?}"
    );
    // The 64 KiB output cap.
    let loud = script(
        d.path(),
        "loud-node",
        "i=0\nwhile [ $i -lt 2000 ]; do printf 'v22.1.0 %0100d\\n' 0; i=$((i+1)); done\n",
    );
    let recording = Recording::new(&LocalTransport);
    let r = run_registry_reader(
        &recording,
        &h,
        "node",
        loud.to_str().unwrap(),
        &reg,
        &redact,
    )
    .await;
    assert_eq!(
        r.outcome,
        InstalledOutcome::Failed {
            class: "output_too_large".into()
        },
        "transport errors: {:?}; {r:?}",
        recording.errors()
    );
}

fn user_host(bin: &Path, log: &Path, uid: u32, root: &Path, cgroup_unit: &str) {
    std::fs::write(
        root.join("demo-app.service"),
        format!(
            "[Service]\nExecStart={}/app/bin/demo-app --serve\n",
            root.display()
        ),
    )
    .unwrap();
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    script(
        bin,
        "id",
        &logged(
            log,
            &format!("case \"$1\" in -un) echo demo ;; -u) echo {uid} ;; esac\n"),
        ),
    );
    script(
        bin,
        "getent",
        &logged(
            log,
            &format!(
                "printf 'update-desk:x:990:990::/var/lib/update-desk:/bin/sh\\ndemo:x:{uid}:{uid}::/srv:/bin/sh\\n'\n"
            ),
        ),
    );
    script(
        bin,
        "systemctl",
        &logged(
            log,
            &format!(
                "[ \"$1\" = --user ] || exit 0\n\
                 [ -n \"$XDG_RUNTIME_DIR\" ] || exit 8\n\
                 case \"$2\" in\n\
                 list-units) printf 'demo-app.service loaded active running Demo app\\n'; exit 0 ;;\n\
                 list-unit-files) printf 'demo-app.service enabled enabled\\n'; exit 0 ;;\n\
                 esac\n\
                 printf 'Id=demo-app.service\\nNames=demo-app.service\\nLoadState=loaded\\nActiveState=active\\nSubState=running\\nUnitFileState=enabled\\nFragmentPath={root}/demo-app.service\\nExecStart={{ path={root}/app/bin/demo-app ; argv[]={root}/app/bin/demo-app --serve ; ignore_errors=no }}\\nSuccessAction=none\\nFailureAction=none\\nStartLimitAction=none\\nJobTimeoutAction=none\\n\\n'\n",
                root = root.display()
            ),
        ),
    );
    script(
        bin,
        "ss",
        &logged(
            log,
            &format!(
                "printf 'LISTEN 0 4096 0.0.0.0:{port} 0.0.0.0:* users:((\"demo-app\",pid=4242,fd=3))\\nLISTEN 0 4096 127.0.0.1:9000 0.0.0.0:* users:((\"other\",pid=5151,fd=3))\\n'\n",
                port = health_port()
            ),
        ),
    );
    script(
        bin,
        "cat",
        &logged(
            log,
            &format!(
                "[ \"$2\" = /proc/4242/cgroup ] && printf '0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{cgroup_unit}\\n'\n"
            ),
        ),
    );
}

fn user_card(root: &Path, path: &str) -> String {
    format!(
        "card_version = 2\nid = \"demo-local-demo-app\"\nname = \"Demo app\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\ntemplate = \"pip_version\"\npackage = \"demo-app\"\n\
         [upstream]\nadapter = \"github_releases\"\nowner = \"example\"\nrepo = \"app\"\nscheme = \"semver\"\nchannel = \"stable\"\n\
         [update]\nkind = \"script\"\ninstall_root = \"{}/app\"\n\
         [health]\nunit = {{ name = \"demo-app.service\" }}\nhttp = {{ port = {port}, path = \"{path}\", expect = {{ statuses = [200] }} }}\n\
         [backup]\n",
        root.display(),
        port = health_port()
    )
}

/// The paths this test process's health server was asked for.
static HEALTH_ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The port of this test process's one health server on the loopback,
/// which answers every request `200` and records its path
/// ([`HEALTH_ASKED`]): a local card's `http` check is the desk's own fetch
/// there (DESIGN 15.2.7).
fn health_port() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        use std::io::{Read as _, Write as _};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                if let Some(path) = String::from_utf8_lossy(&buf[..n]).split(' ').nth(1) {
                    HEALTH_ASKED.lock().unwrap().push(path.to_owned());
                }
                let _ = c.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        port
    })
}

async fn user_check(cgroup_unit: &str) -> (CheckInput, ud_core::checker::CheckResult, String) {
    let d = tmp();
    let bin = d.path().join("bin");
    let root = d.path().join("srv");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir_all(root.join("app/bin")).unwrap();
    let uid = std::fs::metadata(&root).unwrap().uid();
    let log = d.path().join("calls.log");
    user_host(&bin, &log, uid, &root, cgroup_unit);
    let deps = Deps::new(&bin);
    // `demo` is the host's only enrolled account, so its manager is the
    // one user manager the desk must inspect (review P133-C3).
    let mut e = enrolment(vec![root.display().to_string()], None);
    e.accounts[0].name = "demo".into();
    // The owner wrote the card, so its GitHub link is the owner's; the
    // upstream and installed reads are given, and only host facts are
    // acquired.
    let mut input = CheckInput::new(
        &user_card(&root, &format!("/healthz/{cgroup_unit}")),
        "demo-local",
        Some((1, &e)),
        Author::Owner,
        vec![],
    );
    input.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "github_releases".into(),
        target: "given".into(),
        bodies: vec![],
        outcome: UpstreamOutcome::Fetched {
            version: Some("1.1.0".into()),
            eligible: Some("1.1.0".into()),
            releases: 1,
            unparsed: 0,
        },
    });
    input.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: "given".into(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Version {
            version: "1.0.0".into(),
        },
    });
    let (input, result) = run_checker(&deps, input).await;
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    (input, result, calls)
}

#[tokio::test]
async fn http_health_port_must_belong_to_unit() {
    let (input, result, calls) = user_check("demo-app.service").await;
    assert_eq!(
        result.verdict,
        Verdict::Accepted,
        "{:#?}\n{calls}",
        result.steps
    );
    let l = input
        .evidence
        .host
        .as_ref()
        .unwrap()
        .listeners
        .as_ref()
        .unwrap();
    assert_eq!(l.source, "account");
    assert!(calls.contains("cat -- /proc/4242/cgroup"), "{calls}");
    // Only the processes on the health port were looked at.
    assert!(!calls.contains("/proc/5151/"), "{calls}");
    // The account's user manager answered, as the account.
    assert!(calls.contains("systemctl --user show"), "{calls}");
    let asked = |path: &str| {
        HEALTH_ASKED
            .lock()
            .unwrap()
            .iter()
            .filter(|p| *p == path)
            .count()
    };
    assert_eq!(asked("/healthz/demo-app.service"), 1);

    // Another unit's process holds the port: step 7 refuses the card, and
    // the desk fetches nothing from that port (DESIGN 15.2.7).
    let (_, result, calls) = user_check("demo-other.service").await;
    assert_eq!(asked("/healthz/demo-other.service"), 0);
    match result.verdict {
        Verdict::MonitorOnly { class: c, reason } => {
            assert_eq!(c, class::PORT, "{reason}\n{calls}");
            assert!(
                reason.contains(&format!("TCP port {}", health_port())),
                "{reason}"
            );
        }
        v => panic!("{v:?}\n{calls}"),
    }
}

fn venv(root: &Path, name: &str, dist: &[(&str, &str)]) -> PathBuf {
    let v = root.join(name);
    let sp = v.join("lib/python3.12/site-packages");
    std::fs::create_dir_all(&sp).unwrap();
    for (dir, version) in dist {
        let d = sp.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("METADATA"),
            format!("Metadata-Version: 2.1\nName: demo-tool\nVersion: {version}\n\nVersion: 9.9.9 in the description\n"),
        )
        .unwrap();
    }
    v
}

/// Review P133-C1: the pip reader reads metadata only; two installations
/// of the same package at different versions; several dist-info
/// directories are refused.
#[tokio::test]
async fn pip_metadata_reads_its_own_venv_only() {
    let d = tmp();
    let h = host();
    let env = FixedEnv::standard(None);
    let r = ud_adapters::readers::Reader {
        transport: &LocalTransport,
        host: &h,
        staged: None,
        env: &env,
        timeout: Duration::from_secs(5),
        deny: None,
    };
    let a = venv(
        d.path(),
        "venv-a",
        &[("demo_tool-1.0.0.dist-info", "1.0.0")],
    );
    let b = venv(
        d.path(),
        "venv-b",
        &[("Demo.Tool-2.0.0.dist-info", "2.0.0")],
    );
    let read = |v: &PathBuf| v.to_str().unwrap().to_owned();
    let ra = ud_adapters::checker::pip_metadata(&r, &read(&a), "demo-tool", &redact).await;
    let rb = ud_adapters::checker::pip_metadata(&r, &read(&b), "demo-tool", &redact).await;
    assert_eq!(
        ra.outcome,
        InstalledOutcome::Version {
            version: "1.0.0".into()
        }
    );
    assert_eq!(
        rb.outcome,
        InstalledOutcome::Version {
            version: "2.0.0".into()
        }
    );
    // Two dist-info directories of the package: unknown, not a guess.
    let c = venv(
        d.path(),
        "venv-c",
        &[
            ("demo_tool-1.0.0.dist-info", "1.0.0"),
            ("demo_tool-2.0.0.dist-info", "2.0.0"),
        ],
    );
    let rc = ud_adapters::checker::pip_metadata(&r, &read(&c), "demo-tool", &redact).await;
    assert_eq!(
        rc.outcome,
        InstalledOutcome::Failed {
            class: "dist_info_ambiguous".into()
        }
    );
    // None of it: unknown too.
    let e = venv(d.path(), "venv-e", &[("other-1.0.dist-info", "1.0")]);
    let re = ud_adapters::checker::pip_metadata(&r, &read(&e), "demo-tool", &redact).await;
    assert_eq!(
        re.outcome,
        InstalledOutcome::Failed {
            class: "dist_info_not_found".into()
        }
    );
    // A matching name that is a link is not skipped (review P134-C5).
    let f = venv(d.path(), "venv-f", &[("demo_tool-1.0.dist-info", "1.0")]);
    let elsewhere = venv(d.path(), "venv-g", &[("demo_tool-2.0.dist-info", "2.0")]);
    std::os::unix::fs::symlink(
        elsewhere.join("lib/python3.12/site-packages/demo_tool-2.0.dist-info"),
        f.join("lib/python3.12/site-packages/demo_tool-2.0.dist-info"),
    )
    .unwrap();
    let rf = ud_adapters::checker::pip_metadata(&r, &read(&f), "demo-tool", &redact).await;
    assert_eq!(
        rf.outcome,
        InstalledOutcome::Failed {
            class: "dist_info_uninspectable".into()
        }
    );
    // A python3* entry that is a link, likewise.
    let l = venv(d.path(), "venv-l", &[("demo_tool-1.0.dist-info", "1.0")]);
    std::os::unix::fs::symlink(l.join("lib/python3.12"), l.join("lib/python3.13")).unwrap();
    let rl = ud_adapters::checker::pip_metadata(&r, &read(&l), "demo-tool", &redact).await;
    assert_eq!(
        rl.outcome,
        InstalledOutcome::Failed {
            class: "dist_info_uninspectable".into()
        }
    );
    // The header block only, and exactly one Version.
    assert_eq!(
        ud_adapters::checker::metadata_version("Name: x\nVersion: 1.2\n\nVersion: 9\n").as_deref(),
        Some("1.2")
    );
    assert_eq!(
        ud_adapters::checker::metadata_version("Name: x\n\nVersion: 9\n"),
        None
    );
    assert_eq!(
        ud_adapters::checker::metadata_version("Version: 1\nVersion: 2\n"),
        None
    );
    // Header names in any case (review P135-C8): one is read, a mixed-case
    // duplicate is two, and a folded continuation line is unknown.
    assert_eq!(
        ud_adapters::checker::metadata_version("name: x\nversion: 1.3\n").as_deref(),
        Some("1.3")
    );
    assert_eq!(
        ud_adapters::checker::metadata_version("Name: x\nVersion: 1.2\nVERSION: 9\n"),
        None
    );
    // A folded `License:` is ignored; a folded `Version:` is unknown.
    assert_eq!(
        ud_adapters::checker::metadata_version(
            "Name: x\nLicense: Line one\n        line two\n\tline three\nVersion: 1.2\n"
        )
        .as_deref(),
        Some("1.2")
    );
    assert_eq!(
        ud_adapters::checker::metadata_version("Name: x\nVersion: 1.2\n  .post1\nSummary: a\n"),
        None
    );
    // Only an empty line ends the block (review P136-C4): a line of
    // spaces or a tab under `Version` is a fold of it, and a fold under
    // another header does not hide a later duplicate.
    for fold in ["   ", "\t"] {
        assert_eq!(
            ud_adapters::checker::metadata_version(&format!(
                "Name: x\nVersion: 1.2\n{fold}\nSummary: a\n"
            )),
            None,
            "{fold:?}"
        );
    }
    assert_eq!(
        ud_adapters::checker::metadata_version(
            "Name: x\nVersion: 1.2\nLicense: a\n \nversion: 9\n"
        ),
        None
    );
    assert!(ud_adapters::checker::dist_info_matches(
        "demo_tool-1.0.0.dist-info",
        "Demo-Tool"
    ));
    assert!(!ud_adapters::checker::dist_info_matches(
        "demo_toolkit-1.0.0.dist-info",
        "demo-tool"
    ));
}

/// A user-level pip host: `id`, `getent`, an empty system manager and an
/// empty user manager for `demo`.
fn pip_host(bin: &Path, log: &Path, uid: u32) {
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    script(
        bin,
        "id",
        &logged(
            log,
            &format!("case \"$1\" in -un) echo demo ;; -u) echo {uid} ;; esac\n"),
        ),
    );
    script(
        bin,
        "getent",
        &logged(
            log,
            &format!("printf 'demo:x:{uid}:{uid}::/srv:/bin/sh\\n'\n"),
        ),
    );
    script(bin, "systemctl", &logged(log, "exit 0\n"));
}

fn pip_card(venv: &str) -> String {
    format!(
        "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\ntemplate = \"pip_metadata\"\nvenv = \"{venv}\"\npackage = \"demo_tool\"\n\
         [upstream]\nadapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"\n\
         [update]\nkind = \"pip\"\npackage = \"demo-tool\"\nvenv = \"{venv}\"\n\
         [health]\n[backup]\n"
    )
}

/// Review P133-C1: a script masquerading as the venv's `bin/python3` is
/// never run; a venv outside the enrolled roots is refused before
/// anything of it is read.
#[tokio::test]
async fn venv_programs_never_run() {
    let d = tmp();
    let bin = d.path().join("bin");
    let root = d.path().join("srv");
    std::fs::create_dir_all(&bin).unwrap();
    let v = venv(&root, "venv", &[("demo_tool-1.4.0.dist-info", "1.4.0")]);
    std::fs::create_dir_all(v.join("bin")).unwrap();
    let marker = d.path().join("ran");
    script(
        &v.join("bin"),
        "python3",
        &format!("touch '{}'\necho 'Version: 6.6.6'\n", marker.display()),
    );
    let uid = std::fs::metadata(&root).unwrap().uid();
    let log = d.path().join("calls.log");
    pip_host(&bin, &log, uid);
    let deps = Deps::new(&bin);
    let mut e = enrolment(vec![root.display().to_string()], None);
    e.accounts[0].name = "demo".into();
    let given = |input: &mut CheckInput| {
        input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "pypi".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.5.0".into()),
                eligible: Some("1.5.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
    };
    let mut input = CheckInput::new(
        &pip_card(v.to_str().unwrap()),
        "demo-local",
        Some((1, &e)),
        Author::Assistant,
        vec![],
    );
    given(&mut input);
    let (input, result) = run_checker(&deps, input).await;
    assert_eq!(
        input.evidence.installed.as_ref().unwrap().outcome,
        InstalledOutcome::Version {
            version: "1.4.0".into()
        }
    );
    assert_eq!(result.verdict, Verdict::Accepted, "{:#?}", result.steps);
    assert!(!marker.exists(), "a program in the venv ran");
    // Outside the enrolled roots: refused at step 2, nothing read.
    let mut e2 = e.clone();
    e2.exploration_roots = vec!["/srv/elsewhere".into()];
    let mut input = CheckInput::new(
        &pip_card(v.to_str().unwrap()),
        "demo-local",
        Some((1, &e2)),
        Author::Assistant,
        vec![],
    );
    given(&mut input);
    let (input, result) = run_checker(&deps, input).await;
    assert!(
        matches!(result.verdict, Verdict::Failed { step: 2, .. }),
        "{:?}",
        result.verdict
    );
    assert!(input.evidence.installed.is_none());
    assert!(input.evidence.host.is_none());
    assert!(!marker.exists());
}

/// What a fake host's `systemctl show -p` prints for one service, in the
/// form systemd prints it: the program it resolved, its unit files and
/// environment files, and anything else in `extra`.
fn show_block(name: &str, program: &str, fragment: &str, extra: &str) -> String {
    format!(
        "Id={name}\nActiveState=active\nUnitFileState=enabled\nFragmentPath={fragment}\nExecStart={{ path={program} ; argv[]={program} ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }}\n{extra}\n"
    )
}

/// One fixture: a unit's files written under `root`, what systemd reports
/// for it, and what the item's card must become.
struct Fixture {
    case: &'static str,
    program: String,
    unit: String,
    extra: String,
    expect: &'static str,
}

fn fx(
    case: &'static str,
    program: &str,
    unit: String,
    extra: &str,
    expect: &'static str,
) -> Fixture {
    Fixture {
        case,
        program: program.to_owned(),
        unit,
        extra: extra.to_owned(),
        expect,
    }
}

/// Runs a `self_update` card for `<root>/tool` against one unit, reported by
/// a fake `systemctl` through the fake transport; the unit files and the
/// tree are real and read through the read contract. A case named
/// "through a link" reports its fragment through `<root>/units-link`.
async fn launch_case(root: &Path, f: &Fixture, accounts: &[&str]) -> Run {
    let r = root.display().to_string();
    let units = root.join("units");
    std::fs::create_dir_all(&units).unwrap();
    let name = format!("{}.service", f.case.replace([' ', ':', ','], "-"));
    std::fs::write(units.join(&name), &f.unit).unwrap();
    let reported = if f.case.contains("through a link") {
        root.join("units-link").join(&name)
    } else {
        units.join(&name)
    };
    let reboot_block = format!(
        "Id=t.service\nNames=t.service\nLoadState=loaded\nActiveState=active\nSubState=running\nFragmentPath={}\nDropInPaths={r}/private/hunter-violet-42.conf {r}/units/zq-synthetic-7f3a.conf\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\nRequires=\nWants=\nBindsTo=\nOnFailure=\nOnSuccess=\n\n",
        reported.display()
    );
    let block = show_block(
        "t.service",
        &f.program,
        reported.to_str().unwrap(),
        &f.extra,
    );
    run_units(
        root,
        vec![("t.service".into(), block)],
        reboot_block,
        accounts,
    )
    .await
}

/// What one acquisition of the launch fixtures gave, and how many reads it
/// asked again alone.
struct Run {
    input: CheckInput,
    result: ud_core::checker::CheckResult,
    retries: usize,
}

/// Runs a `self_update` card for `<root>/tool` against `units` (each name
/// and its `systemctl show` block), reported by a fake `systemctl`
/// through the fake transport; `reboot_block` answers the reboot rule's
/// query.
async fn run_units(
    root: &Path,
    units: Vec<(String, String)>,
    reboot_block: String,
    accounts: &[&str],
) -> Run {
    let r = root.display().to_string();
    let uid = std::fs::metadata(root).unwrap().uid();
    let listed: String = units
        .iter()
        .map(|(n, _)| format!("{n} loaded active running Tool\n"))
        .collect();
    let transport = ud_adapters::transport::FakeTransport::new(move |_, argv| {
        let out = |s: &str| {
            Ok(ud_adapters::transport::CmdOutput {
                code: Some(0),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["id", "-un"] => out("demo\n"),
            ["getent", ..] => out(&format!(
                "demo:x:{uid}:{uid}::/srv:/bin/sh\nalice:x:2001:2001::/srv:/bin/sh\n"
            )),
            ["systemctl", "list-units", ..] => out(&listed),
            ["systemctl", "show", "-p", p, "--", asked @ ..] if p.contains("EnvironmentFiles") => {
                let blocks: String = asked
                    .iter()
                    .filter_map(|a| units.iter().find(|(n, _)| n == a))
                    .map(|(_, b)| b.clone())
                    .collect();
                out(&blocks)
            }
            // The reboot rule's properties: realistic facts, its unit
            // files outside systemd's standard directories.
            ["systemctl", "show", "-p", p, "--", ..] if p.contains("SuccessAction") => {
                out(&reboot_block)
            }
            // The transport account's user manager: empty.
            _ => out(""),
        }
    });
    let http = CheckerHttp::new().unwrap();
    let installed = FixtureFetch::new();
    let endpoints = Endpoints::default();
    let env = FixedEnv::standard(None);
    let stats = ud_adapters::checker::AcquireStats::default();
    let deps = CheckerDeps {
        transport: &transport,
        upstream: &http,
        installed_fetch: &installed,
        endpoints: &endpoints,
        env: &env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: Some(&stats),
        command: None,
        wrapper: None,
    };
    let mut e = enrolment(vec![r.clone()], None);
    e.accounts[0].name = "demo".into();
    for a in accounts {
        e.accounts.push(EnrolledAccount {
            name: (*a).into(),
            dedicated: false,
            login_key_id: "key-3".into(),
            user_manager: true,
        });
    }
    let card = format!(
        "card_version = 2\nid = \"demo-local-tool\"\nname = \"Tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-tool\"\n\
         [upstream]\nadapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"debian\"\nchannel = \"stable\"\n\
         [update]\nkind = \"self_update\"\ninstall_root = \"{r}/tool\"\n\
         [health]\n[backup]\n"
    );
    let mut input = CheckInput::new(&card, "demo-local", Some((1, &e)), Author::Owner, vec![]);
    input.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "github_releases".into(),
        target: "given".into(),
        bodies: vec![],
        outcome: UpstreamOutcome::Fetched {
            version: Some("1.1-1".into()),
            eligible: Some("1.1-1".into()),
            releases: 1,
            unparsed: 0,
        },
    });
    input.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: "given".into(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Version {
            version: "1.0-1".into(),
        },
    });
    let h = host();
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let (input, result) = acquire(&deps, &target, input).await;
    Run {
        input,
        result,
        retries: stats
            .single_read_retries
            .load(std::sync::atomic::Ordering::Relaxed),
    }
}

/// The shared tree of the launch fixtures, under `<tmp>/srv`: the
/// installation `tool`, links and scripts outside it, a private directory
/// the reading account cannot search while a case runs, unit files.
fn launch_tree(root: &Path) {
    let tool = root.join("tool");
    std::fs::create_dir_all(tool.join("bin")).unwrap();
    std::fs::write(tool.join("bin/tool"), "#!/bin/sh\n").unwrap();
    std::fs::write(tool.join("server.js"), "").unwrap();
    std::fs::create_dir_all(root.join("ext")).unwrap();
    std::os::unix::fs::symlink("../tool/server.js", root.join("ext/runner.py")).unwrap();
    std::os::unix::fs::symlink("../tool/bin/tool", root.join("ext/run-link")).unwrap();
    std::fs::create_dir_all(root.join("private")).unwrap();
    std::os::unix::fs::symlink("../tool/bin/tool", root.join("private/run")).unwrap();
    std::fs::write(root.join("private/secret.env"), "X=1\n").unwrap();
    let r = root.display().to_string();
    std::fs::write(
        root.join("ext/start.sh"),
        format!("#!/bin/bash\nexec {r}/tool/bin/tool \"$@\"\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("ext/quoted.sh"),
        format!("#!/bin/sh\nexec {r}/\"tool\"/bin/tool\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("pkg.env"),
        format!("# runner\nRUNNER={r}/tool/bin/tool\n"),
    )
    .unwrap();
    std::fs::create_dir_all(root.join("etc-tool")).unwrap();
    std::fs::write(root.join("etc-tool/a.env"), format!("DATA={r}/tool/data\n")).unwrap();
    // Executed scripts naming more path words than the per-script cap,
    // past the path limit too: a link into the installation after the
    // first 256 words, or among them.
    let words: Vec<String> = (0..8100).map(|i| format!("/p{i}")).collect();
    std::fs::write(
        root.join("ext/many-late.sh"),
        format!("#!/bin/sh\n: {}\nexec {r}/ext/run-link\n", words.join(" ")),
    )
    .unwrap();
    std::fs::write(
        root.join("ext/many-early.sh"),
        format!("#!/bin/sh\nexec {r}/ext/run-link\n: {}\n", words.join(" ")),
    )
    .unwrap();
    // A script larger than its 64 KiB cap that names the installation,
    // and a small one: read together, the large one is not asked again.
    std::fs::write(
        root.join("ext/big.sh"),
        format!(
            "#!/bin/sh\nexec {r}/tool/bin/tool\n# {}\n",
            "pad ".repeat(18 * 1024)
        ),
    )
    .unwrap();
    std::fs::write(root.join("ext/small.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    std::os::unix::fs::symlink(&r, root.join("ext/root-link")).unwrap();
    std::os::unix::fs::symlink("../tool/bin/tool", root.join("ext/my tool")).unwrap();
    std::os::unix::fs::symlink(format!("{r}/tool/root-link"), root.join("ext/root-chain")).unwrap();
    std::os::unix::fs::symlink("/var/lib/udpi-test-other-root", root.join("tool/root-link"))
        .unwrap();
    std::os::unix::fs::symlink("/", root.join("ext/root-all")).unwrap();
    // Escape-heavy environment files, each within its 64 KiB cap, whose
    // texts together serialize past the read contract's 4 MiB response;
    // only the last names the installation.
    std::fs::create_dir_all(root.join("esc")).unwrap();
    for i in 0..12 {
        let mut text = "\u{1}".repeat(60 * 1024);
        if i == 11 {
            text.push_str(&format!("\nDATA={r}/tool/data\n"));
        }
        std::fs::write(root.join(format!("esc/e{i:02}.env")), text).unwrap();
    }
    std::fs::create_dir_all(root.join("units/t.service.d")).unwrap();
    std::os::unix::fs::symlink("units", root.join("units-link")).unwrap();
    std::fs::write(
        root.join("units/t.service.d/run.conf"),
        format!("[Service]\nExecStart=\nExecStart={r}/tool/bin/tool --serve\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("units/t.service.d/env.conf"),
        format!("[Service]\nEnvironmentFile={r}/pkg.env\n"),
    )
    .unwrap();
}

/// Runs `f`, the private directory locked when the case names it.
async fn locked_case(root: &Path, f: &Fixture) -> Run {
    let private = root.join("private");
    let locked = f.case.contains("private");
    // A directory the reading account cannot search: the same EACCES a
    // root-only directory gives (the guard opens it again if the case
    // fails).
    let _open = locked.then(|| reopen::Reopen::close(&private, 0o000, 0o755));
    let out = launch_case(root, f, &[]).await;
    if locked {
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    out
}

fn exec_line(directive: &str, program: &str) -> String {
    format!(
        "{directive}={{ path={program} ; argv[]={program} ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }}"
    )
}

/// Review P135: positive evidence from the unit's own files and what
/// systemd reports, against a real tree, read through the read contract.
#[tokio::test]
async fn launches_resolved_from_unit_files() {
    let d = tmp();
    let root = d.path().join("srv");
    launch_tree(&root);
    let r = root.display().to_string();
    let svc = |exec: &str| format!("[Unit]\nDescription=demo\n\n[Service]\nExecStart={exec}\n");
    let link = format!("{r}/ext/run-link");
    let cases = vec![
        fx(
            "unrelated",
            "/usr/bin/true",
            svc("/usr/bin/true"),
            "",
            "unrelated",
        ),
        fx(
            "separator in quotes",
            "/bin/sh",
            svc(&format!("/bin/sh -c 'true ; exec {r}/tool/bin/tool'")),
            "",
            "member",
        ),
        fx(
            "env sh -c",
            "/usr/bin/env",
            svc(&format!(
                "/usr/bin/env /bin/sh -c \"exec {r}/tool/bin/tool\""
            )),
            "",
            "member",
        ),
        fx(
            "bare script linked in",
            "/usr/bin/python3",
            svc("/usr/bin/python3 runner.py"),
            &format!("WorkingDirectory={r}/ext"),
            "member",
        ),
        // A relative PATH component is skipped: no evidence.
        fx(
            "relative PATH",
            "/usr/bin/env",
            svc("/usr/bin/env demo-tool"),
            "Environment=PATH=bin:/usr/bin",
            "unrelated",
        ),
        fx(
            "drop-in replaces",
            &format!("{r}/tool/bin/tool"),
            svc("/usr/bin/true"),
            &format!("DropInPaths={r}/units/t.service.d/run.conf"),
            "member",
        ),
        fx(
            "environment file via drop-in",
            "/bin/sh",
            svc("/bin/sh -c 'exec \"$$RUNNER\"'"),
            &format!(
                "DropInPaths={r}/units/t.service.d/env.conf\nEnvironmentFiles={r}/pkg.env (ignore_errors=no)"
            ),
            "member",
        ),
        fx(
            "ExecStartPre link",
            "/usr/bin/true",
            format!("[Service]\nExecStartPre={link}\nExecStart=/usr/bin/true\n"),
            &exec_line("ExecStartPre", &link),
            "member",
        ),
        fx(
            "ExecReload link",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nExecReload={link} --reload\n"),
            &exec_line("ExecReload", &link),
            "member",
        ),
        fx(
            "RootDirectory contains",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nRootDirectory={r}\n"),
            &format!("RootDirectory={r}"),
            "member",
        ),
        fx(
            "shebang script outside",
            &format!("{r}/ext/start.sh"),
            svc(&format!("{r}/ext/start.sh --serve")),
            "",
            "member",
        ),
        fx(
            "wrapper script outside",
            "/bin/bash",
            svc(&format!("/bin/bash {r}/ext/start.sh")),
            "",
            "member",
        ),
        fx(
            "honest limit: quoted spelling",
            &format!("{r}/ext/quoted.sh"),
            svc(&format!("{r}/ext/quoted.sh")),
            "",
            "unrelated",
        ),
        fx(
            "honest limit: glob",
            "/bin/sh",
            svc(&format!("/bin/sh -c 'exec {r}/*/bin/tool'")),
            "",
            "unrelated",
        ),
        fx(
            "private environment file",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nEnvironmentFile={r}/private/secret.env\n"),
            &format!("EnvironmentFiles={r}/private/secret.env (ignore_errors=no)"),
            "unrelated",
        ),
        fx(
            "private link",
            &format!("{r}/private/run"),
            svc(&format!("{r}/private/run")),
            "",
            "unresolved",
        ),
        fx(
            "environment file glob",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nEnvironmentFile=-{r}/etc-tool/*.env\n"),
            &format!("EnvironmentFiles={r}/etc-tool/*.env (ignore_errors=yes)"),
            "member",
        ),
        fx(
            "fragment through a link",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nEnvironment=DATA={r}/tool/data\n"),
            "",
            "member",
        ),
        // More than 256 path words in a script: the rest are not walked,
        // and they do not make the host's services incomplete.
        fx(
            "script past the word cap",
            &format!("{r}/ext/many-late.sh"),
            svc(&format!("{r}/ext/many-late.sh")),
            "",
            "unrelated",
        ),
        fx(
            "script within the word cap",
            &format!("{r}/ext/many-early.sh"),
            svc(&format!("{r}/ext/many-early.sh")),
            "",
            "member",
        ),
        // Mount sources after link resolution (review P136-C2).
        fx(
            "RootDirectory via a link",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nRootDirectory={r}/ext/root-link\n"),
            &format!("RootDirectory={r}/ext/root-link"),
            "member",
        ),
        fx(
            "RootDirectory linked to the root",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nRootDirectory={r}/ext/root-all\n"),
            &format!("RootDirectory={r}/ext/root-all"),
            "unrelated",
        ),
        // A shell's arguments after its script (review P136-C3).
        fx(
            "sh -c with a positional argument",
            "/bin/sh",
            svc(&format!("/bin/sh -c 'exec \"$$1\"' -- {r}/ext/run-link")),
            "",
            "member",
        ),
        // Every escape-heavy environment file is read, through the retry
        // (review P136-C6).
        fx(
            "escape-heavy environment files",
            "/usr/bin/true",
            format!(
                "[Service]\nExecStart=/usr/bin/true\n{}",
                (0..12)
                    .map(|i| format!("EnvironmentFile={r}/esc/e{i:02}.env\n"))
                    .collect::<String>()
            ),
            &format!(
                "EnvironmentFiles={}",
                (0..12)
                    .map(|i| format!("{r}/esc/e{i:02}.env (ignore_errors=no)"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            "member",
        ),
        fx(
            "script over its cap",
            &format!("{r}/ext/small.sh"),
            format!("[Service]\nExecStartPre={r}/ext/big.sh\nExecStart={r}/ext/small.sh\n"),
            &exec_line("ExecStartPre", &format!("{r}/ext/big.sh")),
            "unrelated",
        ),
        // A shell's `-c` after its script is the script's (review
        // P137-C1).
        fx(
            "sh script then -c",
            "/bin/sh",
            svc(&format!(
                "/bin/sh {r}/ext/small.sh -c --data={r}/ext/run-link"
            )),
            "",
            "member",
        ),
        fx(
            "spaced argument",
            "/usr/bin/true",
            svc(&format!("/usr/bin/true \"{r}/ext/my tool\"")),
            "",
            "member",
        ),
        // A mount source whose links pass through the installation
        // (review P137-C2).
        fx(
            "RootDirectory chain via the installation",
            "/usr/bin/true",
            format!("[Service]\nExecStart=/usr/bin/true\nRootDirectory={r}/ext/root-chain\n"),
            &format!("RootDirectory={r}/ext/root-chain"),
            "member",
        ),
        fx(
            "oneshot, several ExecStart",
            "/usr/bin/true",
            format!("[Service]\nType=oneshot\nExecStart=/usr/bin/true\nExecStart={link}\n"),
            &exec_line("ExecStart", &link),
            "member",
        ),
        fx(
            "simple, several ExecStart",
            "/usr/bin/true",
            format!("[Service]\nType=simple\nExecStart=/usr/bin/true\nExecStart={link}\n"),
            &exec_line("ExecStart", &link),
            "member",
        ),
    ];
    for f in &cases {
        let run = locked_case(&root, f).await;
        // The escape-heavy files overflow one response and are read again
        // alone; the script over its cap is not (review P136-C6).
        match f.case {
            "escape-heavy environment files" => assert!(run.retries > 0, "{}", f.case),
            "script over its cap" => assert_eq!(run.retries, 0, "{}", f.case),
            _ => {}
        }
        let v = run.result.verdict;
        match (f.expect, &v) {
            ("unrelated", Verdict::Accepted) => {}
            ("member", Verdict::MonitorOnly { class: c, .. })
                if c == class::SERVICE_NEEDS_HEALTH => {}
            ("unresolved", Verdict::MonitorOnly { class: c, .. })
                if c == class::SERVICE_UNRESOLVED => {}
            _ => panic!("{}: expected {}, got {v:?}", f.case, f.expect),
        }
    }
    // Another enrolled account's user manager cannot be inspected: monitor
    // only, through acquisition (review P133-C3).
    let v = launch_case(&root, &cases[0], &["alice"])
        .await
        .result
        .verdict;
    match v {
        Verdict::MonitorOnly { class: c, reason } => {
            assert_eq!(c, class::FACTS_UNAVAILABLE, "{reason}");
            assert!(reason.contains("user:alice"), "{reason}");
        }
        v => panic!("{v:?}"),
    }
}

/// Review P135-C7: launch inputs are never stored or returned. Synthetic
/// secrets in inline `Environment=`, an environment file, fragment text
/// and an executed script appear in no stored input, no result or reason,
/// and no stored row; nor do the paths outside the installation.
#[tokio::test]
async fn launch_inputs_never_stored() {
    let d = tmp();
    let root = d.path().join("srv");
    launch_tree(&root);
    let r = root.display().to_string();
    let secrets = ["zq-synthetic-7f3a", "hunter-violet-42"];
    std::fs::write(
        root.join("ext/secret.env"),
        "API_KEY=zq-synthetic-7f3a\nPASS=hunter-violet-42\n",
    )
    .unwrap();
    std::fs::write(
        root.join("ext/secret.sh"),
        format!("#!/bin/sh\n# hunter-violet-42 zq-synthetic-7f3a\nexec {r}/tool/bin/tool\n"),
    )
    .unwrap();
    let unit = format!(
        "[Service]\nEnvironment=SECRET_TOKEN=zq-synthetic-7f3a\nEnvironmentFile={r}/ext/secret.env\nExecStart={r}/ext/secret.sh --password hunter-violet-42\n"
    );
    let program = format!("{r}/ext/secret.sh");
    let extra = |more: &str| {
        format!(
            "Environment=SECRET_TOKEN=zq-synthetic-7f3a OTHER=hunter-violet-42\nEnvironmentFiles={r}/ext/secret.env (ignore_errors=no)\n{more}"
        )
    };
    // A member (its script names the installation), and an unresolved
    // unit (a drop-in the account cannot read).
    let cases = [
        fx(
            "secret member",
            &program,
            unit.clone(),
            &extra(""),
            "member",
        ),
        fx(
            "secret private drop-in",
            "/usr/bin/true",
            format!(
                "[Service]\nEnvironment=SECRET_TOKEN=zq-synthetic-7f3a\nEnvironmentFile={r}/ext/secret.env\nExecStart=/usr/bin/true --password hunter-violet-42\n"
            ),
            &extra(&format!("DropInPaths={r}/private/x.conf")),
            "unresolved",
        ),
    ];
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = ud_store::Store::open(&dir.path().join("state")).unwrap();
    for f in &cases {
        let Run { input, result, .. } = locked_case(&root, f).await;
        let class = match &result.verdict {
            Verdict::MonitorOnly { class, .. } => class.clone(),
            v => panic!("{}: {v:?}", f.case),
        };
        assert_eq!(
            class,
            if f.expect == "member" {
                class::SERVICE_NEEDS_HEALTH
            } else {
                class::SERVICE_UNRESOLVED
            },
            "{}",
            f.case
        );
        let stored = ud_adapters::checker::input_json(&input);
        let returned = serde_json::to_string(&result).unwrap();
        let sha = ud_core::checker::card_sha256(&input.card);
        let id = store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-local",
                    record_id: "demo-local-tool",
                    item_key: f.case,
                    card_sha256: &sha,
                    card: &input.card,
                    enrolment_rev: Some(1),
                    settings_sha256: &"a".repeat(64),
                    origin: ud_store::CardCheckOrigin::Owner,
                    authored_by: Author::Owner,
                },
                Utc::now(),
            )
            .unwrap()
            .unwrap();
        store
            .finish_card_check(
                id,
                &stored,
                &result,
                ud_store::OnPass::Nothing,
                &input.card,
                Utc::now(),
            )
            .unwrap();
        let row = store.card_check(id).unwrap().unwrap();
        let row_text = format!(
            "{} {} {}",
            row.input_json.unwrap_or_default(),
            row.result_json.unwrap_or_default(),
            row.reason.unwrap_or_default()
        );
        for text in [&stored, &returned, &row_text] {
            for s in secrets.iter().map(|s| (*s).to_owned()).chain([
                format!("{r}/ext"),
                format!("{r}/private"),
                format!("{r}/units"),
            ]) {
                assert!(!text.contains(&s), "{}: {s} in {text}", f.case);
            }
        }
        assert!(returned.contains("t.service"), "{returned}");
        // The member's reboot facts were read, its unit files stored only
        // as the marker (review P136-C1).
        if f.expect == "member" {
            assert!(
                stored.contains(ud_core::checker::OUTSIDE_UNIT_DIRS),
                "{stored}"
            );
        }
    }
}

/// Review P136-C6: read batches are packed by their caps, and a file a
/// batch refuses as too large is asked again alone unless it is known to
/// exceed its cap.
#[test]
fn read_batches_and_retries() {
    use ud_adapters::checker::{TextRead, read_batches, retry_alone};
    use ud_core::checker::InputKind;
    let caps = vec![256 * 1024; 5]
        .into_iter()
        .chain(vec![64 * 1024; 40])
        .collect::<Vec<u64>>();
    let batches = read_batches(&caps);
    let mut seen = 0;
    for b in &batches {
        assert_eq!(b.start, seen);
        seen = b.end;
        assert!(
            caps[b.clone()].iter().sum::<u64>() <= 2 * 1024 * 1024,
            "{b:?}"
        );
    }
    assert_eq!(seen, caps.len());
    assert!(batches.len() < 4, "{batches:?}");
    let t = |kind, size| TextRead {
        path: "/x".into(),
        cap: 64 * 1024,
        kind,
        size,
    };
    assert!(retry_alone(&t(InputKind::Script, None)));
    assert!(retry_alone(&t(InputKind::Script, Some(1000))));
    assert!(!retry_alone(&t(InputKind::Script, Some(1 << 20))));
    assert!(retry_alone(&t(InputKind::Fragment, Some(1 << 20))));
    assert!(retry_alone(&t(InputKind::Environment, Some(1 << 20))));
}

/// Review P136-C7: the 8000-path limit counts paths by role, whether or
/// not their facts were read earlier for another. One unit names `k`
/// paths as arguments; another, whose environment-file glob delays its
/// launch by rounds, runs the same paths as programs. With its two unit
/// files, `/usr/bin/true` and the glob's directory, 7996 such paths make
/// 8000 and are inspected; 7997 make 8001 and are not.
#[tokio::test]
async fn path_limit_counts_roles_not_fetches() {
    let d = tmp();
    let root = d.path().join("srv");
    launch_tree(&root);
    let r = root.display().to_string();
    std::fs::create_dir_all(root.join("envdir")).unwrap();
    for (k, expect) in [(7996, true), (7997, false)] {
        let paths: Vec<String> = (0..k).map(|i| format!("/q/p{i}")).collect();
        let a = root.join(format!("units/args-{k}.service"));
        let b = root.join(format!("units/progs-{k}.service"));
        std::fs::write(
            &a,
            format!("[Service]\nExecStart=/usr/bin/true {}\n", paths.join(" ")),
        )
        .unwrap();
        std::fs::write(
            &b,
            format!(
                "[Service]\nEnvironmentFile=-{r}/envdir/*.env\nExecStart=/usr/bin/true\n{}",
                paths
                    .iter()
                    .map(|p| format!("ExecStartPre={p}\n"))
                    .collect::<String>()
            ),
        )
        .unwrap();
        let units = vec![
            (
                "a.service".to_owned(),
                show_block("a.service", "/usr/bin/true", a.to_str().unwrap(), ""),
            ),
            (
                "b.service".to_owned(),
                show_block(
                    "b.service",
                    "/usr/bin/true",
                    b.to_str().unwrap(),
                    &format!("EnvironmentFiles={r}/envdir/*.env (ignore_errors=yes)"),
                ),
            ),
        ];
        let run = run_units(&root, units, String::new(), &[]).await;
        match (expect, &run.result.verdict) {
            (true, Verdict::Accepted) => {}
            (false, Verdict::MonitorOnly { class: c, .. }) if c == class::FACTS_UNAVAILABLE => {}
            (_, v) => panic!("{k}: {v:?}"),
        }
    }
}

/// How the per-user account `demo` logs in, for [`login_check`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum DemoLogin {
    /// Its own login, reading the host as `demo`.
    Own,
    /// The host card has no login for it.
    Missing,
    /// A login that reads the host as another account.
    Misrouted,
    /// Its own login, but its user manager does not answer.
    ManagerDown,
    /// A login whose `id -un` prints a banner holding a synthetic secret.
    Noisy,
}

/// A host whose transport account is `update-desk`, with the per-user
/// account `demo` enrolled beside it (PLAN Task 27). A fake transport
/// answers as whoever logs in: the local host as `update-desk`, the SSH
/// login as its user. The `script` item at `<tmp>/srv/app`, with a health
/// unit and an `http` check, belongs to `owner` (the install root's uid
/// maps to it). Its user manager runs `demo-app.service`, listening on
/// 8080; the other account's manager runs nothing. Every call is logged
/// as `<account> <argv>`.
async fn login_check(
    owner: &str,
    login: DemoLogin,
) -> (CheckInput, ud_core::checker::CheckResult, Vec<String>) {
    login_check_on(owner, login, MachineRead::Recorded).await
}

/// What the fake host's `/etc/machine-id` reads in [`login_check_on`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum MachineRead {
    /// The machine id the desk recorded for the host.
    Recorded,
    Changed,
    /// The desk's own.
    Desk,
    Unread,
}

/// The recorded machine id [`login_check_on`]'s host answers with, and
/// the desk's own.
const RECORDED_ID: &str = "0123456789abcdef0123456789abcdef";
const DESK_ID: &str = "ffffffffffffffffffffffffffffffff";

/// [`login_check`] on a host whose machine id reads `machine`.
async fn login_check_on(
    owner: &str,
    login: DemoLogin,
    machine: MachineRead,
) -> (CheckInput, ud_core::checker::CheckResult, Vec<String>) {
    let d = tmp();
    let root = d.path().join("srv");
    std::fs::create_dir_all(root.join("app/bin")).unwrap();
    std::fs::write(
        root.join("demo-app.service"),
        format!(
            "[Service]\nExecStart={}/app/bin/demo-app --serve\n",
            root.display()
        ),
    )
    .unwrap();
    let uid = std::fs::metadata(&root).unwrap().uid();
    let other_uid = uid.wrapping_add(1);
    let (desk_uid, demo_uid) = if owner == "demo" {
        (other_uid, uid)
    } else {
        (uid, other_uid)
    };
    let r = root.display().to_string();
    let owner = owner.to_owned();
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = calls.clone();
    let transport = ud_adapters::transport::FakeTransport::new(move |spec: &HostSpec, argv| {
        let who = match &spec.transport {
            ud_core::hosts::Transport::Local => "update-desk".to_owned(),
            ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
        };
        log.lock()
            .unwrap()
            .push(format!("{who} {}", argv.join(" ")));
        let out = |s: String, code: i32| {
            Ok(ud_adapters::transport::CmdOutput {
                code: Some(code),
                stdout: s,
                stderr: String::new(),
                program_path: None,
            })
        };
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        let runs_app = who == owner;
        let demo_down = who == "demo" && login == DemoLogin::ManagerDown;
        let block = format!(
            "Id=demo-app.service\nNames=demo-app.service\nLoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nFragmentPath={r}/demo-app.service\nExecStart={{ path={r}/app/bin/demo-app ; argv[]={r}/app/bin/demo-app --serve ; ignore_errors=no }}\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\n\n"
        );
        match a.as_slice() {
            ["id", "-un"] if who == "demo" && login == DemoLogin::Misrouted => {
                out("update-desk\n".into(), 0)
            }
            ["id", "-un"] if who == "demo" && login == DemoLogin::Noisy => out(
                "Welcome to demo-local\nsession token=SyntheticLoginSecret42\ndemo\n".into(),
                0,
            ),
            ["id", "-un"] => out(format!("{who}\n"), 0),
            ["cat", "/etc/machine-id"] => match machine {
                MachineRead::Recorded => out(format!("{RECORDED_ID}\n"), 0),
                MachineRead::Changed => out(format!("{}\n", "e".repeat(32)), 0),
                MachineRead::Desk => out(format!("{DESK_ID}\n"), 0),
                MachineRead::Unread => out(String::new(), 1),
            },
            ["getent", "passwd", ..] => out(
                format!(
                    "update-desk:x:{desk_uid}:{desk_uid}::/var/lib/update-desk:/bin/sh\n\
                     demo:x:{demo_uid}:{demo_uid}::/srv/demo-home:/bin/sh\n"
                ),
                0,
            ),
            // The system manager: no services.
            ["systemctl", ..] => out(String::new(), 0),
            // A user manager, reached through `sh -c` as the login.
            ["sh", "-c", _, "sh", rest @ ..] => {
                if demo_down {
                    return out(String::new(), 1);
                }
                match rest.first() {
                    Some(&"list-units") if runs_app => out(
                        "demo-app.service loaded active running Demo app\n".into(),
                        0,
                    ),
                    Some(&"list-unit-files") if runs_app => {
                        out("demo-app.service enabled enabled\n".into(), 0)
                    }
                    Some(&"show") if runs_app => out(block, 0),
                    _ => out(String::new(), 0),
                }
            }
            ["ss", "-Htlnp"] if runs_app => out(
                format!(
                    "LISTEN 0 4096 0.0.0.0:{} 0.0.0.0:* users:((\"demo-app\",pid=4242,fd=3))\n",
                    health_port()
                ),
                0,
            ),
            ["ss", "-Htlnp"] => out(String::new(), 0),
            ["cat", "--", "/proc/4242/cgroup"] if runs_app => out(
                format!(
                    "0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/demo-app.service\n"
                ),
                0,
            ),
            _ => Err(ud_adapters::transport::TransportError::NotFound),
        }
    });
    let http = CheckerHttp::new().unwrap();
    let installed = FixtureFetch::new();
    let endpoints = Endpoints::default();
    let env = FixedEnv::standard(None);
    let deps = CheckerDeps {
        transport: &transport,
        upstream: &http,
        installed_fetch: &installed,
        endpoints: &endpoints,
        env: &env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let e = enrolment(vec![root.display().to_string()], Some("demo"));
    let mut input = CheckInput::new(
        &user_card(&root, "/healthz/login"),
        "demo-local",
        Some((1, &e)),
        Author::Owner,
        vec![],
    );
    input.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "github_releases".into(),
        target: "given".into(),
        bodies: vec![],
        outcome: UpstreamOutcome::Fetched {
            version: Some("1.1.0".into()),
            eligible: Some("1.1.0".into()),
            releases: 1,
            unparsed: 0,
        },
    });
    input.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: "given".into(),
        program: None,
        output: String::new(),
        outcome: InstalledOutcome::Version {
            version: "1.0.0".into(),
        },
    });
    // The host is read in process; `demo` reaches it through its own SSH
    // login on a synthetic address.
    let h = host();
    let demo = HostSpec::ssh("demo-local", "Demo", "demo", "192.0.2.10", None, None).unwrap();
    let logins = if login == DemoLogin::Missing {
        Vec::new()
    } else {
        vec![("demo".to_owned(), demo)]
    };
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins,
        account_staged: Vec::new(),
        account_context: false,
        account_machine: ud_adapters::checker::AccountMachine {
            desk: ud_core::identity::machine_id_sha256(DESK_ID),
            recorded: ud_core::identity::machine_id_sha256(RECORDED_ID),
        },
    };
    let (input, result) = acquire(&deps, &target, input).await;
    let calls = calls.lock().unwrap().clone();
    (input, result, calls)
}

/// An account's own login is used only once a
/// fresh read of the host's machine id through the control login decides
/// *another machine*, the one recorded: whom the login reads the host as
/// (`id -un`), its user manager's services and its listeners. On a host
/// whose machine id now reads another id, the desk's own, or nothing, no
/// command goes through `demo`'s login, and its facts say so.
#[tokio::test]
async fn an_accounts_own_login_waits_for_a_fresh_machine_decision() {
    for machine in [
        MachineRead::Changed,
        MachineRead::Desk,
        MachineRead::Unread,
        MachineRead::Recorded,
    ] {
        let (input, _, calls) = login_check_on("demo", DemoLogin::Own, machine).await;
        let through_demo: Vec<&String> = calls.iter().filter(|c| c.starts_with("demo ")).collect();
        if machine == MachineRead::Recorded {
            assert!(!through_demo.is_empty(), "{calls:#?}");
            continue;
        }
        assert!(through_demo.is_empty(), "{machine:?}: {through_demo:#?}");
        let facts = input.evidence.host.as_ref().unwrap();
        let demo = facts
            .logins
            .iter()
            .flatten()
            .find(|l| l.account == "demo")
            .unwrap();
        assert_eq!(
            demo.state,
            ud_core::checker::LoginState::Unavailable,
            "{machine:?}"
        );
        let services = facts
            .services
            .iter()
            .flatten()
            .find(|s| s.scope == "user:demo")
            .unwrap();
        assert!(!services.inspected, "{machine:?}");
        assert_eq!(facts.user_units, None, "{machine:?}");
        assert_eq!(facts.listeners, None, "{machine:?}");
    }
}

fn monitor_reason(r: &ud_core::checker::CheckResult) -> (String, String) {
    match &r.verdict {
        Verdict::MonitorOnly { class: c, reason } => (c.clone(), reason.clone()),
        v => panic!("expected monitor only, got {v:?}: {:#?}", r.steps),
    }
}

/// PLAN Task 27: a user-level item of another enrolled account is read
/// through that account's own login: its user manager's services, its
/// health unit (`systemctl --user show`) and its listening sockets.
#[tokio::test]
async fn per_user_unit_facts_read_through_the_accounts_own_login() {
    let (input, result, calls) = login_check("demo", DemoLogin::Own).await;
    assert_eq!(
        result.verdict,
        Verdict::Accepted,
        "{:#?}\n{calls:#?}",
        result.steps
    );
    let h = input.evidence.host.as_ref().unwrap();
    assert_eq!(h.transport_account.as_deref(), Some("update-desk"));
    assert_eq!(
        h.logins.as_ref().unwrap(),
        &[ud_core::checker::LoginFact {
            account: "demo".into(),
            state: ud_core::checker::LoginState::ReadsAsAccount,
        }]
    );
    let u = h.user_units.as_ref().unwrap();
    assert_eq!(u.account.as_deref(), Some("demo"));
    assert_eq!(u.units[0].name, "demo-app.service");
    let l = h.listeners.as_ref().unwrap();
    assert_eq!(
        (l.source.as_str(), l.account.as_deref()),
        ("account", Some("demo"))
    );
    let demo_services = h
        .services
        .as_ref()
        .unwrap()
        .iter()
        .find(|s| s.scope == "user:demo")
        .unwrap();
    assert!(demo_services.inspected && demo_services.complete);
    assert_eq!(demo_services.units[0].name, "demo-app.service");
    // The account's own facts were read as the account, never as the
    // transport account.
    let as_demo = |p: &str| {
        calls
            .iter()
            .any(|c| c.starts_with("demo ") && c.contains(p))
    };
    assert!(as_demo("--user \"$@\" sh show"), "{calls:#?}");
    assert!(as_demo("ss -Htlnp"), "{calls:#?}");
    assert!(as_demo("/proc/4242/cgroup"), "{calls:#?}");
    assert!(
        !calls.iter().any(|c| c.starts_with("update-desk ss")),
        "{calls:#?}"
    );
    // Nothing ran as root.
    assert!(!calls.iter().any(|c| c.contains("sudo")), "{calls:#?}");
    // The stored input evaluates to the same result.
    let reg = ProbeRegistry::builtin();
    assert_eq!(ud_core::checker::evaluate(&input, &reg), result);
    // Evaluation takes the account's facts only as read as the account:
    // the same facts marked as read as the transport account, or with the
    // login not reading the host as `demo`, are not the item's.
    let mut i = input.clone();
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .user_units
        .as_mut()
        .unwrap()
        .account = None;
    let (c, reason) = monitor_reason(&ud_core::checker::evaluate(&i, &reg));
    assert_eq!(c, class::FACTS_UNAVAILABLE, "{reason}");
    let mut i = input.clone();
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .listeners
        .as_mut()
        .unwrap()
        .account = None;
    let (c, reason) = monitor_reason(&ud_core::checker::evaluate(&i, &reg));
    assert_eq!(c, class::FACTS_UNAVAILABLE, "{reason}");
    let mut i = input.clone();
    i.evidence.host.as_mut().unwrap().logins.as_mut().unwrap()[0].state =
        ud_core::checker::LoginState::Mismatch;
    let (c, reason) = monitor_reason(&ud_core::checker::evaluate(&i, &reg));
    assert_eq!(c, class::ACCOUNT, "{reason}");
}

/// Until an account's own login exists, or when it does not read the host
/// as that account, the account's facts are not read and its card is
/// monitor only (PLAN Task 27, the earlier rule).
#[tokio::test]
async fn per_user_item_without_its_own_login_is_monitor_only() {
    for login in [DemoLogin::Missing, DemoLogin::Misrouted] {
        let (input, result, calls) = login_check("demo", login).await;
        let (c, reason) = monitor_reason(&result);
        assert_eq!(c, class::ACCOUNT, "{reason}");
        assert!(
            reason.contains("runs as demo") && reason.contains("update-desk"),
            "{reason}"
        );
        let h = input.evidence.host.as_ref().unwrap();
        assert!(h.user_units.is_none() && h.listeners.is_none());
        // Nothing of demo's was read through a login that is not its own.
        assert!(
            !calls
                .iter()
                .any(|c| c.starts_with("demo ") && !c.ends_with("id -un")),
            "{calls:#?}"
        );
        assert!(!calls.iter().any(|c| c.contains("ss -Htlnp")), "{calls:#?}");
    }
}

/// Task 25 made every card on a host with a second enrolled account
/// monitor only, since that account's user manager was uninspectable. With
/// its own login it is inspected, so the transport account's card is
/// accepted; an enrolled account whose manager cannot be inspected keeps
/// every card monitor only.
#[tokio::test]
async fn second_account_lift_and_its_remaining_limit() {
    let (input, result, calls) = login_check("update-desk", DemoLogin::Own).await;
    assert_eq!(
        result.verdict,
        Verdict::Accepted,
        "{:#?}\n{calls:#?}",
        result.steps
    );
    let h = input.evidence.host.as_ref().unwrap();
    let demo = h
        .services
        .as_ref()
        .unwrap()
        .iter()
        .find(|s| s.scope == "user:demo")
        .unwrap();
    assert!(demo.inspected && demo.units.is_empty());
    // The item is the transport account's: its facts are read as it.
    assert_eq!(h.user_units.as_ref().unwrap().account, None);
    for login in [
        DemoLogin::Missing,
        DemoLogin::Misrouted,
        DemoLogin::ManagerDown,
    ] {
        let (_, result, _) = login_check("update-desk", login).await;
        let (c, reason) = monitor_reason(&result);
        assert_eq!(c, class::FACTS_UNAVAILABLE, "{reason}");
        assert!(
            reason.contains("the services of user:demo cannot be inspected"),
            "{reason}"
        );
    }
}

/// Review P142-C3: whatever another account's login prints is never kept:
/// the stored evidence holds a fixed status, and a banner with a secret in
/// it reaches neither the facts nor the stored input.
#[tokio::test]
async fn login_output_is_never_stored() {
    let (input, result, _) = login_check("demo", DemoLogin::Noisy).await;
    let (c, _) = monitor_reason(&result);
    assert_eq!(c, class::ACCOUNT);
    let h = input.evidence.host.as_ref().unwrap();
    assert_eq!(
        h.logins.as_ref().unwrap()[0].state,
        ud_core::checker::LoginState::Mismatch
    );
    let stored = ud_adapters::checker::input_json(&input);
    for leak in ["SyntheticLoginSecret42", "Welcome", "session token"] {
        assert!(!stored.contains(leak), "{leak} reached the stored input");
    }
    let shown = serde_json::to_string(&result).unwrap();
    assert!(!shown.contains("SyntheticLoginSecret42"));
    assert!(stored.contains("\"state\":\"mismatch\""), "{stored}");
}

/// PLAN Task 28 Part B2d, second slice: the desk's parse of the bytes the
/// root wrapper read (`file-read`) is the read helper's own: the card's
/// parser through `ud_read::extract_from`, the value trimmed, the same cap;
/// a `METADATA` header block's `Version:` as `metadata_version` reads it.
#[test]
fn the_root_reads_bytes_parse_as_the_readers_own_read() {
    use ud_adapters::checker::{file_version_of_bytes, pip_version_of_header};
    use ud_core::machine::FileParser;
    let v = |s: &str| InstalledOutcome::Version { version: s.into() };
    let failed = |o: InstalledOutcome| matches!(o, InstalledOutcome::Failed { .. });
    let first = FileParser::FirstLine;
    assert_eq!(file_version_of_bytes(b"1.2.0\nrest", &first), v("1.2.0"));
    assert_eq!(file_version_of_bytes(b"  1.2.0 \r\n", &first), v("1.2.0"));
    // Only the first line need be text, as the helper's extraction.
    assert_eq!(
        file_version_of_bytes(b"1.2.0\n\xff\xfe", &first),
        v("1.2.0")
    );
    let pointer = FileParser::JsonPointer {
        pointer: "/version".into(),
    };
    assert_eq!(
        file_version_of_bytes(br#"{"name":"demo","version":"2.0.1"}"#, &pointer),
        v("2.0.1")
    );
    let regex = FileParser::VersionRegex {
        pattern: r"v(\d+\.\d+\.\d+)".into(),
    };
    assert_eq!(
        file_version_of_bytes(b"demo v3.4.5 build 7", &regex),
        v("3.4.5")
    );
    assert!(failed(file_version_of_bytes(b"\n", &first)));
    assert!(failed(file_version_of_bytes(b"{", &pointer)));
    assert!(failed(file_version_of_bytes(br#"{"version":7}"#, &pointer)));
    assert!(failed(file_version_of_bytes(b"no version", &regex)));
    assert_eq!(
        file_version_of_bytes(&vec![b'1'; 64 * 1024 + 1], &first),
        InstalledOutcome::Failed {
            class: "too_large".into()
        }
    );
    assert_eq!(
        pip_version_of_header(b"Metadata-Version: 2.1\nName: demo\nVersion: 1.3.0\n"),
        v("1.3.0")
    );
    assert!(failed(pip_version_of_header(b"Name: demo\n")));
    assert!(failed(pip_version_of_header(b"Version: 1\nVersion: 2\n")));
    assert!(failed(pip_version_of_header(b"Version: \xff\n")));
}

/// Review P244-C3: `pip_metadata` holds the paths it derives (the venv's
/// `site-packages`, the `METADATA` file) to the denylist before opening
/// them, with the owner's patterns.
#[tokio::test]
async fn p244_c3_pip_metadata_holds_derived_paths_to_the_denylist() {
    use ud_core::denylist::Denylist;
    let d = tmp();
    let h = host();
    let env = FixedEnv::standard(None);
    let v = venv(
        d.path(),
        "venv-a",
        &[("demo_tool-1.0.0.dist-info", "1.0.0")],
    );
    let v = v.to_str().unwrap().to_owned();
    for (pattern, denied) in [
        (None, false),
        (Some("site-packages"), true),
        (Some("*.dist-info/METADATA"), true),
    ] {
        let r = ud_adapters::readers::Reader {
            transport: &LocalTransport,
            host: &h,
            staged: None,
            env: &env,
            timeout: Duration::from_secs(5),
            deny: Some(ud_adapters::readers::ReadPolicy::new(
                Denylist::new(&pattern.map(str::to_owned).into_iter().collect::<Vec<_>>()).unwrap(),
                std::slice::from_ref(&v),
            )),
        };
        let got = ud_adapters::checker::pip_metadata(&r, &v, "demo-tool", &redact).await;
        let want = if denied {
            InstalledOutcome::Failed {
                class: ud_adapters::readers::READER_PATH_DENIED.into(),
            }
        } else {
            InstalledOutcome::Version {
                version: "1.0.0".into(),
            }
        };
        assert_eq!(got.outcome, want, "{pattern:?}");
    }
}

/// Review P244-C5: the click's reads (`installed_now`) are held to the
/// host's denylist as it is now: a pattern added after the card was
/// accepted refuses the read before anything is opened.
#[tokio::test]
async fn p244_c5_installed_now_holds_the_current_denylist() {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let deps = Deps::new(&bin);
    let v = venv(
        d.path(),
        "venv-a",
        &[("demo_tool-1.0.0.dist-info", "1.0.0")],
    );
    let v = v.to_str().unwrap().to_owned();
    let card = format!(
        "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\ntemplate = \"pip_metadata\"\nvenv = \"{v}\"\npackage = \"demo-tool\"\n\
         [upstream]\nadapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"\n\
         [update]\nkind = \"pip\"\npackage = \"demo-tool\"\nvenv = \"{v}\"\n\
         [health]\n[backup]\n"
    );
    let input = CheckInput::new(&card, "demo-local", None, Author::Assistant, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let cd = CheckerDeps {
        transport: &deps.transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let h = host();
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let author = Author::Assistant;
    let roots = [d.path().to_str().unwrap().to_owned()];
    let before = ud_adapters::checker::reader_policy(author, &[], &roots);
    let read = ud_adapters::checker::installed_now(&cd, &target, &parsed.machine, before).await;
    assert!(
        matches!(&read.outcome, InstalledOutcome::Version { version } if version == "1.0.0"),
        "{read:?}"
    );
    let after = ud_adapters::checker::reader_policy(author, &["venv-a".into()], &roots);
    let read = ud_adapters::checker::installed_now(&cd, &target, &parsed.machine, after).await;
    assert_eq!(
        read.outcome,
        InstalledOutcome::Failed {
            class: ud_adapters::readers::READER_PATH_DENIED.into()
        }
    );
    // The owner's card is held to no denylist.
    assert!(
        ud_adapters::checker::reader_policy(Author::Owner, &["venv-a".into()], &roots).is_none()
    );
}

/// A card of an assistant on `demo-local`, with `installed` and `update`.
fn local_card(installed: &str, update: &str, upstream: &str) -> String {
    format!(
        "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\n{installed}\n[upstream]\n{upstream}\n[update]\n{update}\n[health]\n[backup]\n"
    )
}

async fn read_now(m: &str, owner: &[String]) -> InstalledOutcome {
    read_now_in(m, owner, None).await
}

/// [`read_now`] with the host's enrolled `roots`; `None`, the reader's own
/// roots.
async fn read_now_in(m: &str, owner: &[String], roots: Option<&[String]>) -> InstalledOutcome {
    let d = tmp();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = d.path().join("calls.log");
    apt_host(&bin, &log);
    let deps = Deps::new(&bin);
    let input = CheckInput::new(m, "demo-local", None, Author::Assistant, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let cd = CheckerDeps {
        transport: &deps.transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let h = host();
    let target = CheckTarget {
        host: &h,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let roots = roots.map_or_else(
        || ud_core::checker::reader_paths(&parsed.machine.installed).0,
        <[String]>::to_vec,
    );
    let deny = ud_adapters::checker::reader_policy(Author::Assistant, owner, &roots);
    ud_adapters::checker::installed_now(&cd, &target, &parsed.machine, deny)
        .await
        .outcome
}

/// Review P246-C1, the provenance rule: an assistant card's `file_version`
/// on a `VERSION` file or a `package.json` yields exactly what exploration's
/// no-consent `read_file` returns for that path, compared directly; a hex
/// string included.
#[tokio::test]
async fn p246_c1_file_version_yields_what_read_file_returns() {
    use ud_adapters::explore::{Consent, Denylist, Roots, read_file};
    let d = tmp();
    let root = d.path().join("root");
    std::fs::create_dir_all(root.join("tool")).unwrap();
    let r = root.to_str().unwrap().to_owned();
    for (name, body, parser) in [
        (
            "VERSION",
            "\n   3f9a0c71d2e4b5a69c  \nmore text\n",
            "parser = { kind = \"first_line\" }",
        ),
        (
            "package.json",
            r#"{"name":"demo","version":" 2.0.1 ","config":{"token":"x"}}"#,
            "parser = { kind = \"json_pointer\", pointer = \"/version\" }",
        ),
    ] {
        std::fs::write(root.join("tool").join(name), body).unwrap();
        let card = local_card(
            &format!(
                "template = \"file_version\"\nroot = \"{r}\"\npath = \"tool/{name}\"\n{parser}"
            ),
            &format!("kind = \"self_update\"\ninstall_root = \"{r}/tool\""),
            "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"debian\"\nchannel = \"stable\"",
        );
        let got = read_now(&card, &[]).await;
        let explored = read_file(
            &format!("{r}/tool/{name}"),
            &Roots::new(std::slice::from_ref(&r)).unwrap(),
            &Denylist::new(&[]).unwrap(),
            Consent::None,
            &redact,
        )
        .unwrap();
        let want = explored["extraction"]["version"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(got, InstalledOutcome::Version { version: want }, "{name}");
    }
}

/// Review P246-C6: a pip package whose `dist-info` name matches a built-in
/// pattern (`tokenize-rt`, `detect-secrets`) reads again; an owner pattern
/// naming it refuses.
#[tokio::test]
async fn p246_c6_pip_package_names_face_the_owner_patterns_only() {
    let d = tmp();
    for (n, (package, dist)) in [
        ("tokenize-rt", "tokenize_rt-5.2.0.dist-info"),
        ("detect-secrets", "detect_secrets-1.5.0.dist-info"),
    ]
    .into_iter()
    .enumerate()
    {
        let v = venv(d.path(), &format!("venv-{n}"), &[(dist, "1.0.0")]);
        let v = v.to_str().unwrap().to_owned();
        let card = local_card(
            &format!("template = \"pip_metadata\"\nvenv = \"{v}\"\npackage = \"{package}\""),
            &format!("kind = \"pip\"\npackage = \"{package}\"\nvenv = \"{v}\""),
            &format!(
                "adapter = \"pypi\"\npackage = \"{package}\"\nscheme = \"pep440\"\nchannel = \"stable\""
            ),
        );
        assert_eq!(
            read_now(&card, &[]).await,
            InstalledOutcome::Version {
                version: "1.0.0".into()
            },
            "{package}"
        );
        let stem = dist.split('-').next().unwrap();
        assert_eq!(
            read_now(&card, &[format!("{stem}*")]).await,
            InstalledOutcome::Failed {
                class: ud_adapters::readers::READER_PATH_DENIED.into()
            },
            "{package}"
        );
    }
}

/// Review P246-C4: a `pip_metadata` item's version is read as root again.
/// An owner's card's read is the plain `dist-info` form, as its account's
/// read holds no denylist; an assistant card's is the held form, carrying
/// the owner's patterns for the host canonically, so the wrapper holds its
/// own derivation to them and the built-in ones. Patterns it cannot carry
/// leave the version on the account's own evidence, with why.
#[test]
fn p246_c4_pip_metadata_root_read_is_held_for_an_assistant_card() {
    use ud_adapters::root::{PIP_PATTERNS_UNCARRIED, ReadHeld, version_file_read};
    use ud_core::machine::{InstalledReader, Update};
    use ud_root_proto::rootread::FileRead;
    let reader = InstalledReader::PipMetadata {
        venv: "/srv/demo/venv".into(),
        package: "demo-tool".into(),
    };
    let update = Update::Pip {
        package: "demo-tool".into(),
        venv: "/srv/demo/venv".into(),
    };
    let read = |held: Option<Vec<String>>| FileRead::DistInfo {
        account: "demo".into(),
        owner: "/srv/demo/venv".into(),
        venv: "/srv/demo/venv".into(),
        package: "demo-tool".into(),
        held,
    };
    assert_eq!(
        version_file_read(&reader, &update, "demo", ReadHeld::Owner),
        Ok(read(None))
    );
    let owner = vec!["/Demo_Tool-1.3.0.dist-info/".to_owned(), "*.bak".to_owned()];
    assert_eq!(
        version_file_read(&reader, &update, "demo", ReadHeld::Assistant(&owner)),
        Ok(read(Some(vec![
            "*.bak".to_owned(),
            "demo_tool-1.3.0.dist-info".to_owned()
        ])))
    );
    assert_eq!(
        version_file_read(&reader, &update, "demo", ReadHeld::Assistant(&[])),
        Ok(read(Some(Vec::new()))),
        "the built-in patterns still hold an assistant card's read"
    );
    let many: Vec<String> = (0..60).map(|i| format!("p{i}")).collect();
    assert_eq!(
        version_file_read(&reader, &update, "demo", ReadHeld::Assistant(&many)),
        Err(PIP_PATTERNS_UNCARRIED.to_owned())
    );
}

/// Review P246-C4: the wrapper's held `dist-info` read and the desk's
/// assistant-card read judge every path the same way: one matcher
/// (`ud_root_proto::denylist`), with the package's `dist-info` component
/// held to the owner's patterns only.
#[test]
fn p246_c4_the_wrappers_matcher_is_the_desks() {
    use ud_adapters::readers::{Exempt, ReadPolicy};
    use ud_core::denylist::Denylist;
    let owner = vec![
        "demo_tool-1.3.0.dist-info".to_owned(),
        "py*/private".to_owned(),
    ];
    let deny = Denylist::new(&owner).unwrap();
    let mut policy = ReadPolicy::new(deny.clone(), &["/srv".to_owned()]);
    policy.exempt = vec![Exempt::DistInfo {
        package: "demo-tool".into(),
    }];
    let site = "/srv/demo/venv/lib/python3.12/site-packages";
    for path in [
        "/srv/demo/venv/lib".to_owned(),
        site.to_owned(),
        format!("{site}/demo_tool-1.2.0.dist-info"),
        format!("{site}/demo_tool-1.3.0.dist-info"),
        format!("{site}/demo_tool-1.3.0.dist-info/METADATA"),
        format!("{site}/tokenize_rt-5.0.dist-info/METADATA"),
        "/srv/demo/.pi/venv/lib".to_owned(),
        "/srv/demo/venv/lib/python3.12/private".to_owned(),
        format!("{site}/demo_token-1.0.dist-info/METADATA"),
        format!("{site}/secret.dist-info/METADATA"),
    ] {
        assert_eq!(
            policy.denies(&path),
            deny.denies_for_dist_info(&path, "demo-tool"),
            "{path}"
        );
    }
    assert!(policy.denies(&format!("{site}/demo_tool-1.3.0.dist-info/METADATA")));
    assert!(!policy.denies(&format!("{site}/demo_tool-1.2.0.dist-info/METADATA")));
}

/// A remote host whose staged helper's answers are `answer` of each
/// request: the control account's output, which the threat model lets Pi
/// forge.
fn forging_host(
    answer: impl Fn(&ud_read::Request) -> ud_read::Response + Send + Sync + 'static,
) -> (
    ud_adapters::transport::FakeTransport,
    HostSpec,
    ud_adapters::helper::StagedHelper,
) {
    use ud_adapters::helper::{Platform, StagedHelper};
    let staged = StagedHelper {
        platform: Platform::MacosAarch64,
        sha256: "a".repeat(64),
        path: "/Users/demo/.cache/update-desk/helper/aaaa/ud-read-helper".into(),
        hash_program: "shasum".into(),
    };
    let sha = staged.sha256.clone();
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "demo",
        "mac.example.test",
        None,
        None,
    )
    .unwrap();
    let fake = ud_adapters::transport::FakeTransport::new(move |_, _argv| {
        Ok(CmdOutput {
            code: Some(0),
            stdout: format!("{sha} *x\n"),
            stderr: String::new(),
            program_path: None,
        })
    })
    .with_input_handler(move |_, _argv, input| {
        let req: ud_read::Request = serde_json::from_slice(input).unwrap();
        Ok(CmdOutput {
            code: Some(0),
            stdout: serde_json::to_string(&answer(&req)).unwrap(),
            stderr: String::new(),
            program_path: None,
        })
    });
    (fake, remote, staged)
}

async fn read_through(
    transport: &dyn Transport,
    remote: &HostSpec,
    staged: ud_adapters::helper::StagedHelper,
    card: &str,
) -> InstalledOutcome {
    let d = tmp();
    let deps = Deps::new(d.path());
    let input = CheckInput::new(card, "demo-local", None, Author::Assistant, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let cd = CheckerDeps {
        transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let target = CheckTarget {
        host: remote,
        staged: Some(staged),
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let roots = ud_core::checker::reader_paths(&parsed.machine.installed).0;
    let deny = ud_adapters::checker::reader_policy(Author::Assistant, &[], &roots);
    ud_adapters::checker::installed_now(&cd, &target, &parsed.machine, deny)
        .await
        .outcome
}

/// Review P248-C1: a reader takes only the answer it asked for. A forged
/// `Fields` answer to a `VERSION` read, carrying a SemVer longer than
/// exploration's 64-byte line, is a failed read; so is a forged answer of
/// the wrong pointer to a `package.json` read. A genuine answer reads.
#[tokio::test]
async fn p248_c1_a_forged_answer_variant_is_refused() {
    use ud_read::{Field, JsonKind, OpResult, Outcome, PROTOCOL, Response};
    let long = format!("1.2.3+{}", "a".repeat(64));
    assert_eq!(long.len(), 70);
    let d = tmp();
    let root = d.path().join("root");
    std::fs::create_dir_all(root.join("tool")).unwrap();
    std::fs::write(root.join("tool/VERSION"), "1.2.3\n").unwrap();
    std::fs::write(root.join("tool/package.json"), r#"{"version":"1.2.3"}"#).unwrap();
    let r = root.to_str().unwrap().to_owned();
    let card = |name: &str, parser: &str| {
        local_card(
            &format!(
                "template = \"file_version\"\nroot = \"{r}\"\npath = \"tool/{name}\"\n{parser}"
            ),
            &format!("kind = \"self_update\"\ninstall_root = \"{r}/tool\""),
            "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"",
        )
    };
    let version = card("VERSION", "parser = { kind = \"first_line\" }");
    let json = card(
        "package.json",
        "parser = { kind = \"json_pointer\", pointer = \"/version\" }",
    );
    let forged = |pointer: &'static str, value: String| {
        move |_: &ud_read::Request| Response {
            protocol: PROTOCOL,
            refused: None,
            results: vec![OpResult::Ok(Outcome::Fields {
                document: JsonKind::Object,
                fields: vec![Field {
                    pointer: pointer.into(),
                    present: true,
                    value: serde_json::Value::String(value.clone()),
                }],
            })],
        }
    };
    let unexpected = InstalledOutcome::Failed {
        class: "unexpected_answer".into(),
    };
    for (card, answer) in [
        (&version, forged("/version", long.clone())),
        (&json, forged("/version", long.clone())),
        (&json, forged("/name", "1.2.3".into())),
    ] {
        let (fake, remote, staged) = forging_host(answer);
        assert_eq!(read_through(&fake, &remote, staged, card).await, unexpected);
    }
    // A genuine helper's answer reads, through the same path.
    let (fake, remote, staged) = forging_host(ud_read::serve);
    assert_eq!(
        read_through(&fake, &remote, staged, &version).await,
        InstalledOutcome::Version {
            version: "1.2.3".into()
        }
    );
    // A helper staged before the protocol change is an older build.
    let (fake, remote, staged) = forging_host(|_| Response {
        protocol: 1,
        refused: Some(ud_read::Failure::BadRequest),
        results: vec![],
    });
    assert_eq!(
        read_through(&fake, &remote, staged, &version).await,
        InstalledOutcome::Failed {
            class: "helper_outdated".into()
        }
    );
}

/// A mount point on this machine whose parent directory (not `/`) is on
/// another file system: `(parent, name)`. Linux machines have several
/// (`/dev/pts`, `/sys/fs/cgroup`, `/proc/sys/fs/binfmt_misc`).
#[cfg(target_os = "linux")]
fn nested_mount() -> (String, String) {
    use std::os::unix::fs::MetadataExt;
    let info = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
    for line in info.lines() {
        let Some(point) = line.split(' ').nth(4) else {
            continue;
        };
        let Some((parent, name)) = point.rsplit_once('/') else {
            continue;
        };
        let plain = |v: &str| {
            !v.is_empty()
                && v.split('/').all(|c| {
                    !c.is_empty()
                        && c.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                })
        };
        if parent.is_empty() || !plain(&parent[1..]) || !plain(name) {
            continue;
        }
        let (Ok(p), Ok(m)) = (std::fs::metadata(parent), std::fs::metadata(point)) else {
            continue;
        };
        if p.is_dir() && m.is_dir() && p.dev() != m.dev() {
            return (parent.to_owned(), name.to_owned());
        }
    }
    panic!("no mount point beneath a directory on another file system here");
}

/// Owner decision 56: a test that cannot run never passes silently. On a
/// system other than Linux `p248_c3_an_assistant_read_does_not_cross_a_mount` and
/// `p250_c2_a_mount_beneath_the_enrolled_root_is_refused` are compiled out; this ignored test stands
/// in for them, so the run reports them skipped, with the reason.
/// Checked by reading: the build host has no other target installed.
#[cfg(not(target_os = "linux"))]
#[test]
#[ignore = "Linux only: p248_c3_an_assistant_read_does_not_cross_a_mount and p250_c2_a_mount_beneath_the_enrolled_root_is_refused need Linux mounts"]
fn mount_boundary_tests_are_linux_only() {}

/// Review P248-C3 end to end: an assistant card's installed read keeps to
/// the root's file system, as exploration does: a `VERSION` beneath a
/// mount point under the root is refused before anything there is read.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn p248_c3_an_assistant_read_does_not_cross_a_mount() {
    let (parent, name) = nested_mount();
    let card = local_card(
        &format!(
            "template = \"file_version\"\nroot = \"{parent}\"\npath = \"{name}/VERSION\"\nparser = {{ kind = \"first_line\" }}"
        ),
        &format!("kind = \"self_update\"\ninstall_root = \"{parent}/{name}\""),
        "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"",
    );
    assert_eq!(
        read_now(&card, &[]).await,
        InstalledOutcome::Failed {
            class: "other_filesystem".into()
        },
        "{parent}/{name}"
    );
}

/// Review P250-C2: a reader's own directory is never its mount boundary:
/// reads are anchored at the enrolled root above it, so a file system
/// mounted at the card's venv or release prefix beneath an enrolled root is
/// refused, as exploration refuses it; with the mount point itself
/// enrolled, it is the root, and is read.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn p250_c2_a_mount_beneath_the_enrolled_root_is_refused() {
    let (parent, name) = nested_mount();
    let roots = [parent.clone()];
    let pip = local_card(
        &format!(
            "template = \"pip_metadata\"\nvenv = \"{parent}/{name}\"\npackage = \"demo-tool\""
        ),
        &format!("kind = \"pip\"\npackage = \"demo-tool\"\nvenv = \"{parent}/{name}\""),
        "adapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
    );
    assert_eq!(
        read_now_in(&pip, &[], Some(&roots)).await,
        InstalledOutcome::Failed {
            class: "venv_unreadable".into()
        },
        "{parent}/{name}"
    );
    let release = local_card(
        &format!(
            "template = \"release_link_version\"\nprefix = \"{parent}/{name}\"\nplatform = \"linux-x64\"\nmanifest = \"manifest.json\"\nlauncher = \"bin/tool\""
        ),
        &format!("kind = \"self_update\"\ninstall_root = \"{parent}/{name}\""),
        "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"",
    );
    let got = read_now_in(&release, &[], Some(&roots)).await;
    assert!(
        matches!(&got, InstalledOutcome::Failed { class } if class == "partial"),
        "{got:?}"
    );
    // A reader beneath no enrolled root is refused before anything is sent.
    assert_eq!(
        read_now_in(&pip, &[], Some(&["/nowhere".to_owned()])).await,
        InstalledOutcome::Failed {
            class: ud_adapters::readers::READER_PATH_DENIED.into()
        }
    );
}

/// Review P252-C2: a helper staged before protocol 3 (the last-component
/// mount boundary) is refused before it reads anything: the desk's request
/// carries protocol 3, which such a helper refuses as it begins, before it
/// opens a root; its answer, of protocol 2, reads as an older build.
#[tokio::test]
async fn p252_c2_a_protocol_2_helper_is_refused_before_any_read() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use ud_read::{Failure, Response};
    let d = tmp();
    let root = d.path().join("root");
    std::fs::create_dir_all(root.join("tool")).unwrap();
    let r = root.to_str().unwrap().to_owned();
    let card = local_card(
        &format!(
            "template = \"file_version\"\nroot = \"{r}\"\npath = \"tool/VERSION\"\nparser = {{ kind = \"first_line\" }}"
        ),
        &format!("kind = \"self_update\"\ninstall_root = \"{r}/tool\""),
        "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"",
    );
    let read = Arc::new(AtomicBool::new(false));
    let seen = read.clone();
    // A protocol-2 helper, as `ud_read::serve_with` was at that protocol:
    // a request of another protocol is refused before the root is opened.
    let (fake, remote, staged) = forging_host(move |req| {
        if req.protocol != 2 {
            return Response {
                protocol: 2,
                refused: Some(Failure::BadRequest),
                results: vec![],
            };
        }
        seen.store(true, Ordering::SeqCst);
        ud_read::serve(req)
    });
    assert_eq!(
        read_through(&fake, &remote, staged, &card).await,
        InstalledOutcome::Failed {
            class: "helper_outdated".into()
        }
    );
    assert!(!read.load(Ordering::SeqCst), "the old helper read nothing");
    assert_eq!(ud_read::PROTOCOL, 3);
}

// --- Review P273-C1: the run's admission through the version read ---------

/// An admission that admits the first `first` requests it is asked about
/// and refuses the rest, counting each time it is asked.
struct Counting {
    first: usize,
    asked: std::sync::atomic::AtomicUsize,
}

impl Counting {
    fn new(first: usize) -> Counting {
        Counting {
            first,
            asked: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn admit(&self) -> bool {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < self.first
    }

    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A `pip_metadata` card for `demo-tool` in the venv `v`, its machine
/// sections.
fn pip_machine(v: &str) -> ud_core::machine::MachineSections {
    let card = local_card(
        &format!("template = \"pip_metadata\"\nvenv = \"{v}\"\npackage = \"demo-tool\""),
        &format!("kind = \"pip\"\npackage = \"demo-tool\"\nvenv = \"{v}\""),
        "adapter = \"pypi\"\npackage = \"demo-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
    );
    let input = CheckInput::new(&card, "demo-local", None, Author::Owner, vec![]);
    ud_core::checker::parse_card(&input, &ProbeRegistry::builtin())
        .unwrap()
        .machine
}

/// [`ud_adapters::checker::installed_now_admitted`] of `m` on `host`
/// through `transport`, admitting the first `first` requests: its outcome
/// (`None`: the read was refused) and how often the admission was asked.
async fn admitted(
    transport: &dyn Transport,
    host: &HostSpec,
    staged: Option<ud_adapters::helper::StagedHelper>,
    m: &ud_core::machine::MachineSections,
    first: usize,
) -> (Option<InstalledOutcome>, usize) {
    let d = tmp();
    let deps = Deps::new(d.path());
    let cd = CheckerDeps {
        transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let target = CheckTarget {
        host,
        staged,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: true,
        account_machine: Default::default(),
    };
    let counting = Counting::new(first);
    let admit = || counting.admit();
    let read =
        ud_adapters::checker::installed_now_admitted(&cd, &target, m, None, &admit, None).await;
    (read.map(|r| r.outcome), counting.asked())
}

fn version(v: &str) -> Option<InstalledOutcome> {
    Some(InstalledOutcome::Version { version: v.into() })
}

/// Review P273-C1: through the staged read helper, `pip_metadata` sends
/// three requests (the listings of `lib/` and of its `site-packages`,
/// then `METADATA`), each the helper's hash check and the request: six
/// commands, each admitted first. A refusal before any of them sends
/// neither it nor anything after it, the admission is not asked again,
/// and the read gives no answer. Admitting all reads the version, as
/// `installed_now` does.
#[tokio::test]
async fn p273_c1_a_refusal_ends_a_helper_pip_metadata_read_before_its_next_command() {
    let d = tmp();
    let v = venv(
        d.path(),
        "venv-a",
        &[("demo_tool-1.0.0.dist-info", "1.0.0")],
    );
    let m = pip_machine(v.to_str().unwrap());
    let (fake, remote, staged) = forging_host(ud_read::serve);
    let (read, asked) = admitted(&fake, &remote, Some(staged), &m, usize::MAX).await;
    assert_eq!(read, version("1.0.0"));
    assert_eq!((fake.calls().len(), fake.inputs().len(), asked), (6, 3, 6));
    for n in 0..6 {
        let (fake, remote, staged) = forging_host(ud_read::serve);
        let (read, asked) = admitted(&fake, &remote, Some(staged), &m, n).await;
        assert_eq!(read, None, "refused at {n}");
        assert_eq!(
            fake.calls().len(),
            n,
            "nothing sent after the refusal at {n}"
        );
        assert_eq!(asked, n + 1, "not asked again after the refusal at {n}");
    }
}

/// Review P273-C1: on a local Linux host the read contract is answered in
/// the desk's own process, and each of `pip_metadata`'s three requests is
/// still admitted first. Before the fix nothing was asked, and a Stop
/// could not end the read.
#[tokio::test]
async fn p273_c1_a_refusal_ends_an_in_process_pip_metadata_read_before_its_next_request() {
    let d = tmp();
    let v = venv(
        d.path(),
        "venv-a",
        &[("demo_tool-1.0.0.dist-info", "1.0.0")],
    );
    let m = pip_machine(v.to_str().unwrap());
    let h = host();
    let (read, asked) = admitted(&LocalTransport, &h, None, &m, usize::MAX).await;
    assert_eq!((read, asked), (version("1.0.0"), 3));
    for n in 0..3 {
        let (read, asked) = admitted(&LocalTransport, &h, None, &m, n).await;
        assert_eq!((read, asked), (None, n + 1), "refused at {n}");
    }
}

/// A remote host whose staged read helper answers `stat` requests from a
/// synthetic root: `/usr/bin/node` a root-owned executable, its
/// directories root-owned, everything else missing; and whose
/// `/usr/bin/node --version` prints `v1.3.0`. Every other command is the
/// helper's hash check, answered with its hash.
fn registry_host() -> (
    ud_adapters::transport::FakeTransport,
    HostSpec,
    ud_adapters::helper::StagedHelper,
) {
    use ud_read::{Entry, Failure, Kind, Op, OpResult, Outcome, PROTOCOL, Request, Response, Time};
    let (_, remote, staged) = forging_host(ud_read::serve);
    let entry = |path: &str, kind: Kind| Entry {
        path: path.into(),
        kind,
        size: 0,
        mtime: Time { sec: 0, nsec: 0 },
        ctime: Time { sec: 0, nsec: 0 },
        ino: 1,
        dev: 1,
        nlink: 1,
        uid: Some(0),
        gid: Some(0),
        mode: Some(0o755),
    };
    let answer = move |req: &Request| Response {
        protocol: PROTOCOL,
        refused: None,
        results: req
            .ops
            .iter()
            .map(|op| match op {
                Op::Stat { path } => match path.as_str() {
                    "" | "usr" | "usr/local" | "usr/local/bin" | "usr/bin" | "bin" => {
                        OpResult::Ok(Outcome::Entry(entry(path, Kind::Dir)))
                    }
                    "usr/bin/node" => OpResult::Ok(Outcome::Entry(entry(path, Kind::File))),
                    _ => OpResult::Err(Failure::NotFound),
                },
                _ => OpResult::Err(Failure::NotFound),
            })
            .collect(),
    };
    let sha = staged.sha256.clone();
    let out = |stdout: String| -> Result<CmdOutput, TransportError> {
        Ok(CmdOutput {
            code: Some(0),
            stdout,
            stderr: String::new(),
            program_path: None,
        })
    };
    let fake = ud_adapters::transport::FakeTransport::new(move |_, argv| {
        if argv.first().map(String::as_str) == Some("/usr/bin/node") {
            out("v1.3.0\n".to_owned())
        } else {
            out(format!("{sha} *x\n"))
        }
    })
    .with_input_handler(move |_, _argv, input| {
        let req: Request = serde_json::from_slice(input).unwrap();
        out(serde_json::to_string(&answer(&req)).unwrap())
    });
    (fake, remote, staged)
}

/// Review P273-C1: a registry reader searches its fixed path through the
/// read helper (rounds of `stat` requests, each a hash check and the
/// request), then runs the registered version program as the account.
/// Each command is admitted first; a refusal during the search runs no
/// version program, and the read gives no answer.
#[tokio::test]
async fn p273_c1_a_refusal_during_the_program_search_runs_no_version_program() {
    let mut m = pip_machine("/opt/demo");
    m.installed = ud_core::machine::InstalledReader::Template(
        ud_core::templates::Template::RegistryVersion {
            program: "node".into(),
            path: None,
        },
    );
    let ran = |fake: &ud_adapters::transport::FakeTransport| {
        fake.calls()
            .iter()
            .filter(|(_, a)| a.first().map(String::as_str) == Some("/usr/bin/node"))
            .count()
    };
    let (fake, remote, staged) = registry_host();
    let (read, asked) = admitted(&fake, &remote, Some(staged), &m, usize::MAX).await;
    assert_eq!(read, version("1.3.0"));
    let all = fake.calls().len();
    assert_eq!(ran(&fake), 1);
    assert_eq!(
        fake.calls().last().map(|(_, a)| a.clone()),
        Some(vec!["/usr/bin/node".to_owned(), "--version".to_owned()]),
        "the version program is the last command"
    );
    assert!(all >= 5, "several search requests: {all}");
    assert_eq!(asked, all);
    for n in 0..all {
        let (fake, remote, staged) = registry_host();
        let (read, asked) = admitted(&fake, &remote, Some(staged), &m, n).await;
        assert_eq!(read, None, "refused at {n}");
        assert_eq!(
            fake.calls().len(),
            n,
            "nothing sent after the refusal at {n}"
        );
        assert_eq!(ran(&fake), 0, "no version program after the refusal at {n}");
        assert_eq!(asked, n + 1);
    }
}

/// Review P304-C4, C5: the installed read's source comes from the reader
/// that performed it: a dpkg read through a remote host's login is the
/// transport's; the same reader on the desk's own machine, and an
/// `http_json_version` fetch on the remote host, are desk-side.
#[tokio::test]
async fn a_card_reads_installed_through_its_own_channel() {
    use ud_adapters::transport::FakeTransport;
    use ud_core::evidence::ReadingSource;
    let fake = FakeTransport::new(|_, argv| {
        assert!(argv.iter().any(|a| a.contains("dpkg-query")), "{argv:?}");
        Ok(CmdOutput {
            code: Some(0),
            stdout: "ii \t2.4.1-1\n".into(),
            stderr: String::new(),
            program_path: None,
        })
    });
    let d = tmp();
    let deps = Deps::new(d.path());
    let cd = |transport: &'static dyn Transport| CheckerDeps {
        transport,
        upstream: &deps.http,
        installed_fetch: &deps.installed,
        endpoints: &deps.endpoints,
        env: &deps.env,
        timeout: Duration::from_secs(10),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let fake: &'static FakeTransport = Box::leak(Box::new(fake));
    let remote = HostSpec::ssh(
        "demo-remote",
        "Demo remote",
        "update-desk",
        "demo-remote.example",
        None,
        None,
    )
    .unwrap();
    let remote_card = APT_CARD
        .replace("host = \"demo-local\"", "host = \"demo-remote\"")
        .replace("demo-local-demo-daemon", "demo-remote-demo-daemon");
    let input = CheckInput::new(&remote_card, "demo-remote", None, Author::Owner, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let target = CheckTarget {
        host: &remote,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let read = ud_adapters::checker::installed_now(&cd(fake), &target, &parsed.machine, None).await;
    assert!(
        matches!(&read.outcome, InstalledOutcome::Version { version } if version == "2.4.1-1"),
        "{read:?}"
    );
    assert_eq!(
        read.source,
        ReadingSource::Transport {
            wrapperless_policy_rev: None
        }
    );
    // The same reader on the desk's own machine.
    let local = HostSpec::local("demo-local", "Demo local").unwrap();
    let local_target = CheckTarget {
        host: &local,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let read =
        ud_adapters::checker::installed_now(&cd(fake), &local_target, &parsed.machine, None).await;
    assert_eq!(read.source, ReadingSource::Desk);
    // A desk-side fetch on the remote host: no command runs.
    let http = remote_card.replace(
        "[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-daemon\"\n",
        "[installed]\ntemplate = \"http_json_version\"\nurl = \"https://service.example/version\"\npointer = \"/version\"\n",
    );
    let input = CheckInput::new(&http, "demo-remote", None, Author::Owner, vec![]);
    let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
    let before = fake.calls().len();
    let read = ud_adapters::checker::installed_now(&cd(fake), &target, &parsed.machine, None).await;
    assert_eq!(read.source, ReadingSource::Desk);
    assert_eq!(fake.calls().len(), before, "nothing ran through the login");
}

/// PLAN Task 33 Batch 5 (found on the test VM, A11): the account npm origin
/// read writes nothing into the account's home. The fake `npm` writes what
/// npm 9 writes on a run: its debug log beside its cache unless
/// `--logs-max=0`, and its update check's stamp beside its cache whatever
/// `--no-update-notifier` says, unless that is somewhere it cannot write.
#[test]
fn the_npm_origin_read_writes_nothing_into_the_accounts_home() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&bin).unwrap();
    script(
        &bin,
        "npm",
        "cache=\"$UD_TEST_HOME/.npm/_cacache\"; logs=10\n\
         for a in \"$@\"; do case \"$a\" in --cache=*) cache=\"${a#--cache=}\";; --logs-max=0) logs=0;; esac; done\n\
         d=$(dirname \"$cache\")\n\
         if [ \"$logs\" != 0 ]; then mkdir -p \"$d/_logs\" 2>/dev/null && touch \"$d/_logs/debug-0.log\" 2>/dev/null; fi\n\
         mkdir -p \"$d\" 2>/dev/null; touch \"$d/_update-notifier-last-checked\" 2>/dev/null\n\
         echo https://registry.example/\n",
    );
    let out = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            ud_adapters::checker::NPM_CONFIG_GET,
            "sh",
            "/srv/demo/npm",
            "registry",
        ])
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("UD_TEST_HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "https://registry.example/\n"
    );
    let written: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(written.is_empty(), "{written:?}");
}

/// Astra P346 should-fix 6: the default registry is read only for an unset
/// scope; a scope naming an invalid registry is refused, and its value is
/// never repeated.
#[tokio::test]
async fn an_npm_scope_falls_back_only_when_unset() {
    let read = |scoped: &'static str| async move {
        let transport = ud_adapters::transport::FakeTransport::new(move |_, argv| {
            let answer = if argv.last().map(String::as_str) == Some("@demo:registry") {
                scoped
            } else {
                "https://registry.example/\n"
            };
            Ok(CmdOutput {
                code: Some(0),
                stdout: answer.into(),
                stderr: String::new(),
                program_path: None,
            })
        });
        let host = HostSpec::local("demo-local", "Demo local").unwrap();
        ud_adapters::checker::npm_registry_read(
            &transport,
            &FixedEnv::standard(None),
            Duration::from_secs(5),
            &host,
            "@demo/tool",
            "/srv/demo/npm",
        )
        .await
    };
    assert_eq!(
        read("undefined\n").await,
        Ok(Some("https://registry.example/".into()))
    );
    assert_eq!(
        read("https://npm.example/scoped\n").await,
        Ok(Some("https://npm.example/scoped/".into()))
    );
    let refused = read("https://user:secret@npm.example/\n")
        .await
        .unwrap_err();
    assert!(
        !refused.contains("secret") && !refused.contains("npm.example"),
        "{refused}"
    );
    assert!(read("https://npm.example/?token=secret\n").await.is_err());
}

#[tokio::test]
async fn an_account_the_identity_rule_refuses_gets_no_npm_origin_read() {
    for shared in [true, false] {
        let d = tmp();
        let root = d.path().join("srv");
        std::fs::create_dir_all(root.join("lib/node_modules/demo-tool")).unwrap();
        let demo_uid = std::fs::metadata(&root).unwrap().uid();
        let desk_uid = demo_uid.wrapping_add(1);
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let log = calls.clone();
        let transport = ud_adapters::transport::FakeTransport::new(move |spec: &HostSpec, argv| {
            let who = match &spec.transport {
                ud_core::hosts::Transport::Local => "update-desk".to_owned(),
                ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
            };
            log.lock().unwrap().push(argv.to_vec());
            let out = |s: String| {
                Ok(CmdOutput {
                    code: Some(0),
                    stdout: s,
                    stderr: String::new(),
                    program_path: None,
                })
            };
            let enrolled = format!(
                "update-desk:x:{desk_uid}:{desk_uid}::/var/lib/update-desk:/bin/sh\n\
                 demo:x:{demo_uid}:{demo_uid}::/srv/demo-home:/bin/sh\n"
            );
            let a: Vec<&str> = argv.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out(format!("{who}\n")),
                ["id", "-u"] => out(format!("{demo_uid}\n")),
                ["cat", "/etc/machine-id"] => out(format!("{}\n", "0123456789abcdef".repeat(2))),
                ["getent", "passwd"] if shared => out(format!(
                    "{enrolled}demo-alias:x:{demo_uid}:{demo_uid}::/srv/demo-home:/bin/sh\n"
                )),
                ["getent", "passwd", ..] => out(enrolled),
                ["systemctl", ..] | ["sh", "-c", ..] | ["ss", "-Htlnp"] => out(String::new()),
                ["env", .., "sh", "-c", script, "sh", _, _]
                    if *script == ud_adapters::checker::NPM_CONFIG_GET =>
                {
                    out("https://registry.example/\n".into())
                }
                _ => Err(TransportError::NotFound),
            }
        });
        let http = CheckerHttp::new().unwrap();
        let installed = FixtureFetch::new();
        let endpoints = Endpoints::default();
        let env = FixedEnv::standard(None);
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &installed,
            endpoints: &endpoints,
            env: &env,
            timeout: Duration::from_secs(10),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let r = root.display();
        let card = format!(
            "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"{r}\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{r}\"\n\
             [health]\ncommand = {{ argv = [\"{r}/bin/demo-tool\", \"--version\"] }}\n\
             [backup]\n"
        );
        let e = enrolment(vec![r.to_string()], Some("demo"));
        let mut input = CheckInput::new(&card, "demo-local", Some((1, &e)), Author::Owner, vec![]);
        input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        input.evidence.installed = Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Desk,
            target: "given".into(),
            program: None,
            output: String::new(),
            outcome: InstalledOutcome::Version {
                version: "1.0.0".into(),
            },
        });
        let demo = HostSpec::ssh("demo-local", "Demo", "demo", "192.0.2.10", None, None).unwrap();
        let h = host();
        let target = CheckTarget {
            host: &h,
            staged: None,
            logins: vec![("demo".to_owned(), demo)],
            account_staged: Vec::new(),
            account_context: false,
            account_machine: ud_adapters::checker::AccountMachine {
                desk: ud_core::identity::machine_id_sha256(&"f".repeat(32)),
                recorded: ud_core::identity::machine_id_sha256(&"0123456789abcdef".repeat(2)),
            },
        };
        let (input, _) = acquire(&deps, &target, input).await;
        let facts = input.evidence.host.as_ref().unwrap();
        let calls = calls.lock().unwrap().clone();
        let origin_reads = calls
            .iter()
            .filter(|a| a.iter().any(|x| x == ud_adapters::checker::NPM_CONFIG_GET))
            .count();
        if shared {
            assert!(
                matches!(&facts.item_identity, Some(Err(why)) if why.contains("shares uid") && why.contains("demo-alias")),
                "{:?}",
                facts.item_identity
            );
            assert_eq!(facts.npm_origin, None);
            assert_eq!(origin_reads, 0, "{calls:?}");
        } else {
            assert_eq!(facts.item_identity, Some(Ok(())), "{calls:?}");
            assert!(facts.npm_origin.is_some());
            assert!(origin_reads > 0, "{calls:?}");
        }
    }
}

/// A desk's runner of approved command checks, as the owner's and the
/// scheduled checks have one: it sends the argv through the account's login
/// and records each run.
struct Approved<'a> {
    transport: &'a dyn Transport,
    runs: std::sync::Mutex<Vec<Vec<String>>>,
}

#[async_trait::async_trait]
impl ud_adapters::checker::CommandChecks for Approved<'_> {
    async fn run(
        &self,
        _host: &HostSpec,
        login: &HostSpec,
        _seen: &ud_core::approval::Binding,
        argv: &[String],
    ) -> Option<ud_core::checker::CommandFact> {
        self.runs.lock().unwrap().push(argv.to_vec());
        let o = self
            .transport
            .run(
                login,
                argv,
                &FixedEnv::standard(None),
                4096,
                Duration::from_secs(10),
            )
            .await;
        Some(ud_core::checker::CommandFact {
            argv: argv.to_vec(),
            approval_id: 1,
            read: ud_core::checker::command_read(match &o {
                Ok(o) => Ok(o.code),
                Err(_) => Err("not run"),
            }),
        })
    }
}

/// PLAN Task 33 item 6 (DESIGN 15.2.3, 15.2.7): the assistant's checks get
/// no runner of command checks (`CheckerDeps::command` is `None`), so even
/// for an account card whose check a desk's runner would run, nothing
/// carries the argv and step 8 leaves *Needs your approval*. With a runner,
/// as the owner's check has, the same card's argv is sent once and judged,
/// and only once step 7 passes on the facts acquired: with the host's
/// service facts unreadable, it is never sent. On a host whose machine id,
/// read again, is not the recorded one, the account's login is not used at
/// all.
#[tokio::test]
async fn a_check_without_a_command_runner_sends_no_argv() {
    let d = tmp();
    let root = d.path().join("srv");
    std::fs::create_dir_all(root.join("lib/node_modules/demo-tool")).unwrap();
    let demo_uid = std::fs::metadata(&root).unwrap().uid();
    let desk_uid = demo_uid.wrapping_add(1);
    let r = root.display().to_string();
    let argv = vec![format!("{r}/bin/demo-tool"), "--version".to_owned()];
    for (with_runner, seven_fails, moved) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let log = calls.clone();
        let check = argv.clone();
        let transport = ud_adapters::transport::FakeTransport::new(move |spec: &HostSpec, a| {
            let who = match &spec.transport {
                ud_core::hosts::Transport::Local => "update-desk".to_owned(),
                ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
            };
            log.lock().unwrap().push(a.to_vec());
            let out = |s: String| {
                Ok(CmdOutput {
                    code: Some(0),
                    stdout: s,
                    stderr: String::new(),
                    program_path: None,
                })
            };
            if a == check.as_slice() {
                return out(String::new());
            }
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out(format!("{who}\n")),
                ["cat", "/etc/machine-id"] if moved => out(format!("{}\n", "e".repeat(32))),
                ["cat", "/etc/machine-id"] => out(format!("{}\n", "0123456789abcdef".repeat(2))),
                ["id", "-u"] => out(format!("{demo_uid}\n")),
                ["getent", "passwd", ..] => out(format!(
                    "update-desk:x:{desk_uid}:{desk_uid}::/var/lib/update-desk:/bin/sh\n\
                     demo:x:{demo_uid}:{demo_uid}::/srv/demo-home:/bin/sh\n"
                )),
                ["systemctl", ..] if seven_fails => Err(TransportError::NotFound),
                ["systemctl", ..] | ["sh", "-c", ..] | ["ss", "-Htlnp"] => out(String::new()),
                ["env", .., "sh", "-c", script, "sh", _, _]
                    if *script == ud_adapters::checker::NPM_CONFIG_GET =>
                {
                    out("https://registry.example/\n".into())
                }
                _ => Err(TransportError::NotFound),
            }
        });
        let runner = Approved {
            transport: &transport,
            runs: std::sync::Mutex::new(Vec::new()),
        };
        let http = CheckerHttp::new().unwrap();
        let installed = FixtureFetch::new();
        let endpoints = Endpoints::default();
        let env = FixedEnv::standard(None);
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &installed,
            endpoints: &endpoints,
            env: &env,
            timeout: Duration::from_secs(10),
            redact: &redact,
            stats: None,
            command: with_runner.then_some(&runner as &dyn ud_adapters::checker::CommandChecks),
            wrapper: None,
        };
        let card = format!(
            "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"{r}\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{r}\"\n\
             [health]\ncommand = {{ argv = [\"{r}/bin/demo-tool\", \"--version\"] }}\n\
             [backup]\n"
        );
        let e = enrolment(vec![r.clone()], Some("demo"));
        let mut input = CheckInput::new(&card, "demo-local", Some((1, &e)), Author::Owner, vec![]);
        input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        input.evidence.installed = Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Desk,
            target: "given".into(),
            program: None,
            output: String::new(),
            outcome: InstalledOutcome::Version {
                version: "1.0.0".into(),
            },
        });
        let demo = HostSpec::ssh("demo-local", "Demo", "demo", "192.0.2.10", None, None).unwrap();
        let h = host();
        let target = CheckTarget {
            host: &h,
            staged: None,
            logins: vec![("demo".to_owned(), demo)],
            account_staged: Vec::new(),
            account_context: false,
            account_machine: ud_adapters::checker::AccountMachine {
                desk: ud_core::identity::machine_id_sha256(&"f".repeat(32)),
                recorded: ud_core::identity::machine_id_sha256(&"0123456789abcdef".repeat(2)),
            },
        };
        let (input, _) = acquire(&deps, &target, input).await;
        let facts = input.evidence.host.as_ref().unwrap();
        if moved {
            assert!(
                matches!(&facts.item_identity, Some(Err(w)) if w.contains("machine id")),
                "{:?}",
                facts.item_identity
            );
            assert_eq!(facts.npm_origin, None);
            let logged = calls.lock().unwrap().clone();
            assert!(
                !logged
                    .iter()
                    .any(|a| a == &["id", "-u"] || a.iter().any(|x| x.contains("npm"))),
                "the account's login was used: {logged:?}"
            );
            assert!(runner.runs.lock().unwrap().is_empty());
            continue;
        }
        assert_eq!(facts.item_identity, Some(Ok(())), "{with_runner}");
        let sent = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.ends_with(&argv))
            .count();
        let step8 = &ud_core::checker::evaluate(&input, &ProbeRegistry::builtin()).steps[7];
        let command = facts.checks.as_ref().and_then(|c| c.command.as_ref());
        if seven_fails {
            let step7 = &ud_core::checker::evaluate(&input, &ProbeRegistry::builtin()).steps[6];
            assert!(
                !matches!(step7.outcome, ud_core::checker::StepOutcome::Pass),
                "{step7:?}"
            );
            assert_eq!(sent, 0, "{:?}", calls.lock().unwrap());
            assert!(runner.runs.lock().unwrap().is_empty());
            assert_eq!(command, None);
        } else if with_runner {
            assert_eq!(sent, 1, "{:?}", calls.lock().unwrap());
            assert_eq!(*runner.runs.lock().unwrap(), vec![argv.clone()]);
            assert_eq!(
                command.map(|c| &c.read),
                Some(&ud_core::checker::CheckRead::Pass)
            );
            assert!(
                step8.checks.iter().any(|c| c.name == "command" && c.ok),
                "{step8:?}"
            );
        } else {
            assert_eq!(sent, 0, "{:?}", calls.lock().unwrap());
            assert!(runner.runs.lock().unwrap().is_empty());
            assert_eq!(command, None);
            assert!(
                matches!(&step8.outcome, ud_core::checker::StepOutcome::MonitorOnly { class: c, .. }
                    if c == class::NEEDS_APPROVAL),
                "{step8:?}"
            );
        }
    }
}

/// PLAN Task 33 Batch 6 (DESIGN 15.2.4 *Finding the account*, 3.7.0, 14.2
/// step 5): an install root inside an enrolled per-user account's home is
/// read through that account's own login and its own read helper, and
/// nothing below the home goes through the control login's helper. Each
/// way the account cannot be established refuses the read with its class
/// before the account's helper is asked anything. An install root in the
/// home of Pi's account is refused with the identity rule's *Pi's account*
/// reason, and a stored enrolment that names Pi's account as a per-user
/// account fails the format step with it, before anything is sent.
#[tokio::test]
async fn an_install_root_in_an_accounts_home_is_read_through_its_own_helper() {
    use ud_adapters::helper::{Platform, StagedHelper};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Read,
        Unstaged,
        HomesUnread,
        Ambiguous,
        SharedUid,
        HomeOwner,
        RootLink,
        MachineChanged,
        MachineUnread,
        PiHome,
        PiEnrolled,
    }
    for case in [
        Case::Read,
        Case::Unstaged,
        Case::HomesUnread,
        Case::Ambiguous,
        Case::SharedUid,
        Case::HomeOwner,
        Case::RootLink,
        Case::MachineChanged,
        Case::MachineUnread,
        Case::PiHome,
        Case::PiEnrolled,
    ] {
        let d = tmp();
        let base = std::fs::canonicalize(d.path()).unwrap();
        let home = base.join("home/demo");
        let pi_case = matches!(case, Case::PiHome | Case::PiEnrolled);
        let root = if pi_case {
            base.join("home/update-desk-pi/.npm-global")
        } else {
            home.join(".npm-global")
        };
        std::fs::create_dir_all(&home).unwrap();
        if case == Case::RootLink {
            let elsewhere = base.join("elsewhere");
            std::fs::create_dir_all(elsewhere.join("lib/node_modules/demo-tool")).unwrap();
            std::fs::write(
                elsewhere.join("lib/node_modules/demo-tool/package.json"),
                r#"{"version":"1.0.0"}"#,
            )
            .unwrap();
            std::fs::create_dir_all(&home).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        } else {
            std::fs::create_dir_all(root.join("lib/node_modules/demo-tool")).unwrap();
            std::fs::write(
                root.join("lib/node_modules/demo-tool/package.json"),
                r#"{"version":"1.0.0"}"#,
            )
            .unwrap();
        }
        let uid = std::fs::metadata(&home).unwrap().uid();
        let control_uid = uid.wrapping_add(1);
        let listed_uid = if case == Case::HomeOwner {
            uid.wrapping_add(5)
        } else {
            uid
        };
        let h = home.display().to_string();
        let mut passwd = format!(
            "update-desk:x:{control_uid}:{control_uid}::/var/lib/update-desk:/bin/sh\n\
             demo:x:{listed_uid}:{listed_uid}::{h}:/bin/sh\n"
        );
        if pi_case {
            passwd.push_str(&format!(
                "update-desk-pi:x:{}:{}::{}:/bin/sh\n",
                uid.wrapping_add(3),
                uid.wrapping_add(3),
                base.join("home/update-desk-pi").display()
            ));
        }
        if case == Case::Ambiguous {
            passwd.push_str(&format!(
                "demo2:x:{}:{}::{}:/bin/sh\n",
                uid.wrapping_add(2),
                uid.wrapping_add(2),
                base.join("home").display()
            ));
        }
        let full = if case == Case::SharedUid {
            format!("{passwd}demo-alias:x:{uid}:{uid}::/srv/alias:/bin/sh\n")
        } else {
            passwd.clone()
        };
        let control_staged = StagedHelper {
            platform: Platform::MacosAarch64,
            sha256: "a".repeat(64),
            path: "/var/lib/update-desk/.cache/update-desk/helper/aaaa/ud-read-helper".into(),
            hash_program: "shasum".into(),
        };
        let account_staged = StagedHelper {
            platform: Platform::MacosAarch64,
            sha256: "b".repeat(64),
            path: format!("{h}/.cache/update-desk/helper/bbbb/ud-read-helper"),
            hash_program: "shasum".into(),
        };
        let who = |spec: &HostSpec| match &spec.transport {
            ud_core::hosts::Transport::Local => "update-desk".to_owned(),
            ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
        };
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log = asked.clone();
        let (cs, as_) = (control_staged.sha256.clone(), account_staged.sha256.clone());
        let transport = ud_adapters::transport::FakeTransport::new(move |spec: &HostSpec, argv| {
            let out = |s: String| {
                Ok(CmdOutput {
                    code: Some(0),
                    stdout: s,
                    stderr: String::new(),
                    program_path: None,
                })
            };
            let a: Vec<&str> = argv.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out(format!("{}\n", who(spec))),
                ["cat", "/etc/machine-id"] if case == Case::MachineUnread => Ok(CmdOutput {
                    code: Some(1),
                    stdout: String::new(),
                    stderr: String::new(),
                    program_path: None,
                }),
                ["cat", "/etc/machine-id"] if case == Case::MachineChanged => {
                    out(format!("{}\n", "e".repeat(32)))
                }
                ["cat", "/etc/machine-id"] => out(format!("{}\n", "0123456789abcdef".repeat(2))),
                ["id", "-u"] => out(format!("{uid}\n")),
                ["getent", "passwd"] => out(full.clone()),
                ["getent", "passwd", ..] if case == Case::HomesUnread => Ok(CmdOutput {
                    code: Some(2),
                    stdout: String::new(),
                    stderr: String::new(),
                    program_path: None,
                }),
                ["getent", "passwd", ..] => out(passwd.clone()),
                ["shasum", ..] if who(spec) == "demo" => out(format!("{as_} *x\n")),
                ["shasum", ..] => out(format!("{cs} *x\n")),
                _ => out(String::new()),
            }
        })
        .with_input_handler(move |spec, _argv, input| {
            let req: ud_read::Request = serde_json::from_slice(input).unwrap();
            log.lock()
                .unwrap()
                .push((who(spec), serde_json::to_string(&req).unwrap()));
            Ok(CmdOutput {
                code: Some(0),
                stdout: serde_json::to_string(&ud_read::serve(&req)).unwrap(),
                stderr: String::new(),
                program_path: None,
            })
        });
        let http = CheckerHttp::new().unwrap();
        let installed = FixtureFetch::new();
        let endpoints = Endpoints::default();
        let env = FixedEnv::standard(None);
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &installed,
            endpoints: &endpoints,
            env: &env,
            timeout: Duration::from_secs(10),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let r = root.display();
        let card = format!(
            "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"{r}\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{r}\"\n\
             [health]\ncommand = {{ argv = [\"{r}/bin/demo-tool\", \"--version\"] }}\n\
             [backup]\n"
        );
        let mut e = enrolment(vec![r.to_string()], Some("demo"));
        if case == Case::PiEnrolled {
            e.accounts.push(EnrolledAccount {
                name: "update-desk-pi".into(),
                dedicated: false,
                login_key_id: "key-4".into(),
                user_manager: true,
            });
        }
        if case == Case::Ambiguous {
            e.accounts.push(EnrolledAccount {
                name: "demo2".into(),
                dedicated: false,
                login_key_id: "key-3".into(),
                user_manager: true,
            });
        }
        let mut input = CheckInput::new(&card, "demo-local", Some((1, &e)), Author::Owner, vec![]);
        input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        let control = HostSpec::ssh(
            "demo-local",
            "Demo",
            "update-desk",
            "192.0.2.10",
            None,
            None,
        )
        .unwrap();
        let demo = HostSpec::ssh("demo-local", "Demo", "demo", "192.0.2.10", None, None).unwrap();
        let target = CheckTarget {
            host: &control,
            staged: Some(control_staged.clone()),
            logins: vec![("demo".to_owned(), demo)],
            account_staged: if case == Case::Unstaged {
                Vec::new()
            } else {
                vec![ud_adapters::checker::AccountHelper {
                    account: "demo".to_owned(),
                    login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.to_owned(),
                    staged: account_staged.clone(),
                }]
            },
            account_context: false,
            account_machine: ud_adapters::checker::AccountMachine {
                desk: ud_core::identity::machine_id_sha256(&"f".repeat(32)),
                recorded: ud_core::identity::machine_id_sha256(&"0123456789abcdef".repeat(2)),
            },
        };
        let (input, result) = acquire(&deps, &target, input).await;
        if case == Case::PiEnrolled {
            assert!(
                matches!(&result.verdict, Verdict::Failed { step: 1, reason, .. }
                    if reason.contains("update-desk-pi is Pi's account")),
                "{result:?}"
            );
            assert!(transport.calls().is_empty(), "{:?}", transport.calls());
            continue;
        }
        let outcome = input
            .evidence
            .installed
            .as_ref()
            .unwrap_or_else(|| panic!("{case:?}: {result:?}"))
            .outcome
            .clone();
        let asked = asked.lock().unwrap().clone();
        let below_home = format!("{h}/");
        assert!(
            !asked
                .iter()
                .any(|(u, r)| u == "update-desk" && r.contains(&below_home)),
            "{case:?}: the control login's helper read below the home: {asked:?}"
        );
        let expected = match case {
            Case::Read => None,
            Case::Unstaged => Some(class::ACCOUNT_READER_UNSTAGED),
            Case::HomesUnread => Some(class::ACCOUNT_HOMES_UNREAD),
            Case::Ambiguous => Some(class::ACCOUNT_AMBIGUOUS),
            Case::SharedUid => Some(class::ACCOUNT_REFUSED),
            Case::HomeOwner => Some(class::ACCOUNT_HOME_OWNER),
            Case::RootLink => Some(class::ACCOUNT_ROOT_OWNER),
            Case::MachineChanged | Case::MachineUnread => Some(class::ACCOUNT_MACHINE),
            Case::PiHome | Case::PiEnrolled => Some(class::ACCOUNT_PI),
        };
        if matches!(case, Case::MachineChanged | Case::MachineUnread) {
            let through_account: Vec<_> = transport
                .calls()
                .into_iter()
                .filter(|(_, argv)| argv.first().is_some_and(|a| a != "getent"))
                .collect();
            assert!(
                asked.iter().all(|(u, _)| u != "demo"),
                "{case:?}: the account's helper was asked: {asked:?}"
            );
            assert!(
                !through_account.iter().any(|(_, a)| a == &["id", "-u"]),
                "{case:?}: the account login was used: {through_account:?}"
            );
        }
        match expected {
            None => {
                assert_eq!(
                    outcome,
                    InstalledOutcome::Version {
                        version: "1.0.0".into()
                    },
                    "{case:?}: {result:?}"
                );
                assert!(
                    asked
                        .iter()
                        .any(|(u, r)| u == "demo" && r.contains("package.json")),
                    "{asked:?}"
                );
            }
            Some(c) => {
                assert_eq!(
                    outcome,
                    InstalledOutcome::Failed {
                        class: c.to_owned()
                    },
                    "{case:?}: {result:?}"
                );
                let reason = ud_core::checker::refused_read_reason(c).unwrap();
                assert!(
                    matches!(&result.verdict, Verdict::Failed { step: 5, reason: r, .. } if r == reason),
                    "{case:?}: {result:?}"
                );
                if case != Case::RootLink {
                    assert!(
                        !asked.iter().any(|(u, _)| u == "demo"),
                        "{case:?}: the account's helper was asked: {asked:?}"
                    );
                }
            }
        }
    }
}

/// DESIGN 15.3's reader boundary (PLAN Task 33 Batch 6): a card's program
/// reader is refused in system context, the host's login or the desk's own
/// account, before anything runs; through an enrolled account's own login
/// it runs.
#[tokio::test]
async fn a_program_reader_in_system_context_is_refused() {
    for account_context in [false, true] {
        let transport = ud_adapters::transport::FakeTransport::new(|_, _| {
            Ok(CmdOutput {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                program_path: None,
            })
        });
        let http = CheckerHttp::new().unwrap();
        let installed = FixtureFetch::new();
        let endpoints = Endpoints::default();
        let env = FixedEnv::standard(None);
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &installed,
            endpoints: &endpoints,
            env: &env,
            timeout: Duration::from_secs(10),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let card = "card_version = 2\nid = \"demo-local-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"npm_global_version\"\npackage = \"demo-tool\"\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"/srv/demo\"\n\
             [health]\ncommand = { argv = [\"/srv/demo/bin/demo-tool\", \"--version\"] }\n\
             [backup]\n";
        let e = enrolment(vec!["/srv/demo".into()], None);
        let mut input = CheckInput::new(card, "demo-local", Some((1, &e)), Author::Owner, vec![]);
        input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        let h = host();
        let target = CheckTarget {
            host: &h,
            staged: None,
            logins: Vec::new(),
            account_staged: Vec::new(),
            account_context,
            account_machine: Default::default(),
        };
        let parsed = ud_core::checker::parse_card(&input, &ProbeRegistry::builtin()).unwrap();
        let now = ud_adapters::checker::installed_now(&deps, &target, &parsed.machine, None).await;
        if account_context {
            assert!(!transport.calls().is_empty());
            continue;
        }
        assert_eq!(
            now.outcome,
            InstalledOutcome::Failed {
                class: class::PROGRAM_SYSTEM_CONTEXT.into()
            }
        );
        assert!(transport.calls().is_empty(), "{:?}", transport.calls());
    }
}

/// DESIGN 15.2.4: an owner re-check and a scheduled one both take the
/// account helpers and the machine they may be used on from the store:
/// the helper staged on the host's current machine, and the desk's and
/// the recorded machine ids, which the account read compares with a fresh
/// read. Once a probe reads another machine id, or none, neither re-check
/// is given the helper.
#[test]
fn both_rechecks_take_the_account_helper_only_on_its_machine() {
    let d = tmp();
    let store = ud_store::Store::open(d.path()).unwrap();
    let host = HostSpec::local("demo-local", "Demo").unwrap();
    store
        .record_host_enrolment_for(
            &HostEnrolment {
                capability: HostCapability {
                    wrapper: None,
                    wrapper_trusted: false,
                    ..enrolment(Vec::new(), None).capability
                },
                ..enrolment(vec!["/home/demo".into()], Some("demo"))
            },
            &host,
        )
        .unwrap();
    let sha = |c: char| ud_core::identity::machine_id_sha256(&c.to_string().repeat(32)).unwrap();
    store
        .record_probed_machine("demo-local", None, Some(&sha('1')), Utc::now())
        .unwrap();
    stage_account(
        &store,
        &host,
        "demo",
        &ud_store::ReadHelper {
            host: "demo-local".into(),
            platform: "linux-x86_64".into(),
            sha256: "b".repeat(64),
            path: "/home/demo/.cache/update-desk/helper/b/ud-read-helper".into(),
            hash_program: "sha256sum".into(),
            staged_at: Utc::now(),
        },
    );
    let card = |id: &str| {
        format!(
            "card_version = 2\nid = \"{id}\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-local\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"/home/demo/.npm-global\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"/home/demo/.npm-global\"\n\
             [backup]\n"
        )
    };
    let mut n = 0;
    let mut prepared = |store: &ud_store::Store| {
        [
            ud_store::CardCheckOrigin::Owner,
            ud_store::CardCheckOrigin::Scheduled,
        ]
        .map(|origin| {
            n += 1;
            ud_adapters::checker::prepare(
                store,
                &host,
                &card(&format!("demo-tool-{n}")),
                origin,
                Author::Owner,
                Utc::now(),
            )
            .unwrap()
            .unwrap()
        })
    };
    for p in prepared(&store) {
        assert_eq!(p.account_staged.len(), 1);
        assert_eq!(p.account_machine.recorded, Some(sha('1')));
        assert_eq!(p.account_machine.desk, ud_store::desk_machine_id());
    }
    store
        .record_probed_machine("demo-local", None, Some(&sha('2')), Utc::now())
        .unwrap();
    for p in prepared(&store) {
        assert!(p.account_staged.is_empty(), "staged on another machine");
        assert_eq!(p.account_machine.recorded, Some(sha('2')));
    }
    store.machine_not_current("demo-local").unwrap();
    for p in prepared(&store) {
        assert!(p.account_staged.is_empty());
        assert_eq!(p.account_machine.recorded, None);
    }
}

/// A re-check reads the account's helper, the
/// login key it was staged under and the machine id it may be used on in
/// one store read, and compares the fresh machine-id read with that bound
/// id. A same-key re-image published right after the read (the failpoint
/// [`ud_adapters::checker::PREPARED_BINDING`]) leaves an owner's and a
/// scheduled re-check asking the account's login nothing on the new
/// machine, and so does a host card whose login for the account now offers
/// another key at the same identity path. New roots keep the helper, and
/// it reads the root.
#[tokio::test]
async fn a_recheck_uses_the_account_helper_only_under_the_binding_it_read() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        ReImaged(ud_store::CardCheckOrigin),
        NewRoots,
        KeyReplaced,
    }
    const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let sha = |c: char| ud_core::identity::machine_id_sha256(&c.to_string().repeat(32)).unwrap();
    for case in [
        Case::ReImaged(ud_store::CardCheckOrigin::Owner),
        Case::ReImaged(ud_store::CardCheckOrigin::Scheduled),
        Case::NewRoots,
        Case::KeyReplaced,
    ] {
        let d = tmp();
        let base = std::fs::canonicalize(d.path()).unwrap();
        let home = base.join("home/demo");
        let root = home.join(".npm-global");
        std::fs::create_dir_all(root.join("lib/node_modules/demo-tool")).unwrap();
        std::fs::write(
            root.join("lib/node_modules/demo-tool/package.json"),
            r#"{"version":"1.0.0"}"#,
        )
        .unwrap();
        let uid = std::fs::metadata(&home).unwrap().uid();
        let control_uid = uid.wrapping_add(1);
        let keys = base.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        let key_line = |b: u8| {
            let mut blob = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
            blob.extend([b; 32]);
            use base64::Engine as _;
            format!(
                "ssh-ed25519 {} demo@example\n",
                base64::engine::general_purpose::STANDARD.encode(blob)
            )
        };
        std::fs::write(keys.join("demo.pub"), key_line(1)).unwrap();
        let host = HostSpec::ssh(
            "demo-remote",
            "Demo",
            "update-desk",
            "192.0.2.10",
            None,
            None,
        )
        .unwrap()
        .with_accounts(&[("demo", Some(keys.join("demo").to_str().unwrap()))])
        .unwrap();
        let demo_key =
            ud_adapters::capability::login_key_id(&host.login_as("demo").unwrap()).unwrap();
        let store = std::sync::Arc::new(ud_store::Store::open(&base.join("state")).unwrap());
        let r = root.display().to_string();
        let enrolled = |roots: Vec<String>, secs: i64| HostEnrolment {
            host_id: "demo-remote".into(),
            destination: Destination::Ssh {
                address: "192.0.2.10".into(),
                port: 22,
            },
            host_key: Some(FP.into()),
            accounts: vec![
                EnrolledAccount {
                    name: "demo".into(),
                    dedicated: false,
                    login_key_id: demo_key.clone(),
                    user_manager: false,
                },
                EnrolledAccount {
                    name: "update-desk".into(),
                    dedicated: true,
                    login_key_id: ud_core::enrolment::DEFAULT_IDENTITY_KEY.into(),
                    user_manager: false,
                },
            ],
            exploration_roots: roots,
            account_homes: Some(vec![home.display().to_string()]),
            capability: HostCapability {
                systemd: false,
                wrapper: None,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: Utc::now() + chrono::Duration::seconds(secs),
                separation: None,
                separation_result: None,
            },
        };
        store
            .record_host_enrolment_for(&enrolled(vec![r.clone()], 0), &host)
            .unwrap();
        store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: FP.into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: Utc::now(),
                },
            )
            .unwrap();
        store
            .record_probed_machine("demo-remote", Some(FP), Some(&sha('1')), Utc::now())
            .unwrap();
        let row = |sha: char, path: String| ud_store::ReadHelper {
            host: "demo-remote".into(),
            platform: "linux-x86_64".into(),
            sha256: sha.to_string().repeat(64),
            path,
            hash_program: "sha256sum".into(),
            staged_at: Utc::now(),
        };
        store
            .set_read_helper(&row(
                'a',
                "/var/lib/update-desk/.cache/update-desk/helper/a/ud-read-helper".into(),
            ))
            .unwrap();
        stage_account(
            &store,
            &host,
            "demo",
            &row(
                'b',
                format!(
                    "{}/.cache/update-desk/helper/b/ud-read-helper",
                    home.display()
                ),
            ),
        );
        let machine = std::sync::Arc::new(std::sync::Mutex::new('1'));
        match case {
            Case::ReImaged(_) => {
                let (store, machine) = (store.clone(), machine.clone());
                ud_store::faults::on_failpoint(ud_adapters::checker::PREPARED_BINDING, move || {
                    *machine.lock().unwrap() = '2';
                    store
                        .record_probed_machine("demo-remote", Some(FP), Some(&sha('2')), Utc::now())
                        .unwrap();
                });
            }
            Case::NewRoots => {
                store
                    .record_host_enrolment_for(
                        &enrolled(vec![r.clone(), "/srv/new".into()], 1),
                        &host,
                    )
                    .unwrap();
            }
            Case::KeyReplaced => {}
        }
        let h = home.display().to_string();
        let passwd = format!(
            "update-desk:x:{control_uid}:{control_uid}::/var/lib/update-desk:/bin/sh\n\
             demo:x:{uid}:{uid}::{h}:/bin/sh\n"
        );
        let who = |spec: &HostSpec| match &spec.transport {
            ud_core::hosts::Transport::Local => "update-desk".to_owned(),
            ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
        };
        let as_demo = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let helper_asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let (log, asked) = (as_demo.clone(), helper_asked.clone());
        let fresh = machine.clone();
        let transport = ud_adapters::transport::FakeTransport::new(move |spec: &HostSpec, argv| {
            let me = who(spec);
            if me == "demo" {
                log.lock().unwrap().push(argv.to_vec());
            }
            let out = |s: String| {
                Ok(CmdOutput {
                    code: Some(0),
                    stdout: s,
                    stderr: String::new(),
                    program_path: None,
                })
            };
            let a: Vec<&str> = argv.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["id", "-un"] => out(format!("{me}\n")),
                ["id", "-u"] => out(format!(
                    "{}\n",
                    if me == "demo" { uid } else { control_uid }
                )),
                ["cat", "/etc/machine-id"] => out(format!(
                    "{}\n",
                    fresh.lock().unwrap().to_string().repeat(32)
                )),
                ["getent", "passwd", ..] => out(passwd.clone()),
                ["sha256sum", ..] if me == "demo" => out(format!("{} *x\n", "b".repeat(64))),
                ["sha256sum", ..] => out(format!("{} *x\n", "a".repeat(64))),
                _ => out(String::new()),
            }
        })
        .with_input_handler(move |spec, _argv, input| {
            let req: ud_read::Request = serde_json::from_slice(input).unwrap();
            if who(spec) == "demo" {
                asked
                    .lock()
                    .unwrap()
                    .push(serde_json::to_string(&req).unwrap());
            }
            Ok(CmdOutput {
                code: Some(0),
                stdout: serde_json::to_string(&ud_read::serve(&req)).unwrap(),
                stderr: String::new(),
                program_path: None,
            })
        });
        if case == Case::KeyReplaced {
            std::fs::write(keys.join("demo.pub"), key_line(2)).unwrap();
        }
        let origin = match case {
            Case::ReImaged(o) => o,
            _ => ud_store::CardCheckOrigin::Owner,
        };
        let card = format!(
            "card_version = 2\nid = \"demo-remote-demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"demo-remote\"\n\
             [installed]\ntemplate = \"file_version\"\nroot = \"{r}\"\npath = \"lib/node_modules/demo-tool/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo-tool\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{r}\"\n\
             [health]\n\
             [backup]\n"
        );
        let mut p =
            ud_adapters::checker::prepare(&store, &host, &card, origin, Author::Owner, Utc::now())
                .unwrap()
                .unwrap();
        p.input.evidence.upstream = Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "npm_registry".into(),
            target: "given".into(),
            bodies: vec![],
            outcome: UpstreamOutcome::Fetched {
                version: Some("1.1.0".into()),
                eligible: Some("1.1.0".into()),
                releases: 1,
                unparsed: 0,
            },
        });
        let http = CheckerHttp::new().unwrap();
        let installed = FixtureFetch::new();
        let endpoints = Endpoints::default();
        let env = FixedEnv::standard(None);
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &installed,
            endpoints: &endpoints,
            env: &env,
            timeout: Duration::from_secs(10),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let (_, input, result) = ud_adapters::checker::run_prepared(&deps, &host, p).await;
        let outcome = input.evidence.installed.as_ref().unwrap().outcome.clone();
        let helper = helper_asked.lock().unwrap().clone();
        let commands = as_demo.lock().unwrap().clone();
        match case {
            Case::NewRoots => {
                assert_eq!(
                    outcome,
                    InstalledOutcome::Version {
                        version: "1.0.0".into()
                    },
                    "{case:?}: {result:?}"
                );
                assert!(
                    helper.iter().any(|r| r.contains("package.json")),
                    "{helper:?}"
                );
            }
            Case::ReImaged(_) | Case::KeyReplaced => {
                assert!(helper.is_empty(), "{case:?}: {helper:?}");
                assert!(commands.is_empty(), "{case:?}: {commands:?}");
                let class = if case == Case::KeyReplaced {
                    class::ACCOUNT_LOGIN_KEY
                } else {
                    class::ACCOUNT_MACHINE
                };
                assert_eq!(
                    outcome,
                    InstalledOutcome::Failed {
                        class: class.into()
                    },
                    "{case:?}: {result:?}"
                );
            }
        }
    }
}

/// Stages `h` as `account`'s helper on `card`'s host through the Stage
/// publication, under the host's binding as it is now.
fn stage_account(
    store: &ud_store::Store,
    card: &HostSpec,
    account: &str,
    h: &ud_store::ReadHelper,
) {
    let checked = store.account_binding(card).unwrap();
    let control = store
        .read_helper(&card.id)
        .unwrap()
        .unwrap_or_else(|| h.clone());
    assert!(
        store
            .publish_staging(
                card,
                &ud_store::StagePublication {
                    control: &control,
                    accounts: &[(account.to_owned(), Some(h.clone()))],
                    checked: &checked,
                },
            )
            .unwrap()
    );
}
