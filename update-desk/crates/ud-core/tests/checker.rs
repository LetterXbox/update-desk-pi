//! The card checker's evaluation (DESIGN 14.2; PLAN Task 25): unit tests
//! over synthetic cards, enrolments and host facts.

use chrono::{TimeZone, Utc};
use ud_core::checker::{
    AccountFact, AptRestoreFact, Author, Binding, CheckFacts, CheckInput, CheckRead, CheckResult,
    ComposeFacts, ComposeService, ContainerFact, EnvFileRef, ExecCommand, ExecutableFacts,
    HostFacts, InputFile, InputKind, InstalledOutcome, InstalledRead, LaunchInputs, Listener,
    ListenerFacts, LoginFact, LoginState, Need, OUTSIDE_UNIT_DIRS, PackageFact, PackageUnits,
    PathFact, PathKind, PathOwner, PidCgroup, ReadState, SavedDeb, ServiceFacts, ServiceUnit,
    StepOutcome, UnitClass, UnitEvidence, UnitFact, UnitFacts, UnitReason, UpstreamOutcome,
    UpstreamRead, Verdict, Walk, binding_covers, check8, class, counted_paths, evaluate, glob_dir,
    image_repository, launch, launch_needs, names_dir, needs, process_read, service_values,
    standard_unit_path, unit_evidence, walk,
};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::templates::ProbeRegistry;
use ud_core::version::Release;

const HOST: &str = "demo-host";

fn reg() -> &'static ProbeRegistry {
    static REG: std::sync::LazyLock<ProbeRegistry> =
        std::sync::LazyLock::new(ProbeRegistry::builtin);
    &REG
}

fn enrolment() -> HostEnrolment {
    HostEnrolment {
        host_id: HOST.into(),
        destination: Destination::Ssh {
            address: "192.0.2.10".into(),
            port: 22,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: vec![
            EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "key-1".into(),
                user_manager: true,
            },
            EnrolledAccount {
                name: "demo".into(),
                dedicated: false,
                login_key_id: "key-2".into(),
                user_manager: true,
            },
        ],
        exploration_roots: vec!["/opt".into(), "/srv/demo".into(), "/usr/local".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            }),
            wrapper_trusted: true,
            dpkg_repack: true,
            clock_offset_ms: 0,
            observed_at: Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap(),
            separation: None,
            separation_result: None,
        },
    }
}

const HEAD: &str = "card_version = 2\nid = \"demo-host-demo-daemon\"\nname = \"Demo daemon\"\nkind = \"app\"\nhost = \"demo-host\"\n";

/// A card from its section bodies; `None` leaves a section out.
fn card(sections: &[(&str, Option<&str>)]) -> String {
    let mut s = HEAD.to_owned();
    for (name, body) in sections {
        if let Some(b) = body {
            s.push_str(&format!("[{name}]\n{b}\n"));
        }
    }
    s
}

const APT_INSTALLED: &str = "template = \"dpkg_version\"\npackage = \"demo-daemon\"\n";
const APT_UPSTREAM: &str = "adapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"debian\"\nchannel = \"stable\"\n";
const APT_UPDATE: &str = "kind = \"apt\"\npackages = [\"demo-daemon\"]\n";
const APT_HEALTH: &str = "unit = { name = \"demo-daemon.service\" }\nhttp = { port = 8080, path = \"/healthz\", expect = { statuses = [200] } }\n";
const APT_BACKUP: &str = "paths = [\"/srv/demo/data\"]\nstop_unit = false\n";

fn apt_card() -> String {
    apt_card_with("health", APT_HEALTH)
}

fn apt_card_with(section: &str, body: &str) -> String {
    let pick = |s: &str, d: &'static str| -> String {
        if s == section {
            body.to_owned()
        } else {
            d.to_owned()
        }
    };
    let (i, u, up, h, b) = (
        pick("installed", APT_INSTALLED),
        pick("upstream", APT_UPSTREAM),
        pick("update", APT_UPDATE),
        pick("health", APT_HEALTH),
        pick("backup", APT_BACKUP),
    );
    card(&[
        ("installed", Some(&i)),
        ("upstream", Some(&u)),
        ("update", Some(&up)),
        ("health", Some(&h)),
        ("backup", Some(&b)),
    ])
}

fn dir(path: &str) -> PathFact {
    PathFact {
        path: path.into(),
        kind: PathKind::Dir,
        uid: Some(0),
        mode: Some(0o755),
        target: None,
    }
}

fn file(path: &str, uid: u32, mode: u32) -> PathFact {
    PathFact {
        path: path.into(),
        kind: PathKind::File,
        uid: Some(uid),
        mode: Some(mode),
        target: None,
    }
}

fn missing(path: &str) -> PathFact {
    PathFact {
        path: path.into(),
        kind: PathKind::Missing,
        uid: None,
        mode: None,
        target: None,
    }
}

fn link(path: &str, target: &str) -> PathFact {
    PathFact {
        path: path.into(),
        kind: PathKind::Symlink,
        uid: Some(0),
        mode: Some(0o777),
        target: Some(target.into()),
    }
}

fn unit(name: &str) -> UnitFact {
    UnitFact {
        name: name.into(),
        names: vec![name.into()],
        load_state: "loaded".into(),
        active_state: "active".into(),
        sub_state: Some("running".into()),
        fragment_path: Some(format!("/lib/systemd/system/{name}")),
        drop_in_paths: vec![],
        success_action: "none".into(),
        failure_action: "none".into(),
        start_limit_action: "none".into(),
        job_timeout_action: "none".into(),
        requires: vec![],
        wants: vec![],
        binds_to: vec![],
        on_failure: vec![],
        on_success: vec![],
    }
}

fn apt_facts() -> HostFacts {
    let mut daemon = unit("demo-daemon.service");
    daemon.requires = vec!["sysinit.target".into()];
    HostFacts {
        acquired: true,
        transport_account: Some("update-desk".into()),
        logins: None,
        accounts: Some(vec![
            AccountFact {
                name: "update-desk".into(),
                uid: 990,
            },
            AccountFact {
                name: "demo".into(),
                uid: 1000,
            },
        ]),
        paths: Some(vec![]),
        packages: Some(vec![PackageFact {
            name: "demo-daemon".into(),
            installed: true,
            version: Some("2.4.1-1".into()),
            architecture: Some("amd64".into()),
            status: "install ok installed".into(),
        }]),
        package_units: Some(vec![PackageUnits {
            package: "demo-daemon".into(),
            defines: vec!["demo-daemon.service".into()],
            extends: vec![],
            files: vec!["/lib/systemd/system/demo-daemon.service".into()],
        }]),
        template_instances: None,
        units: Some(UnitFacts {
            scope: "system".into(),
            account: None,
            units: vec![daemon, unit("sysinit.target")],
            complete: true,
        }),
        unit_owners: Some(vec![PathOwner {
            path: "/lib/systemd/system/demo-daemon.service".into(),
            packages: vec!["demo-daemon".into()],
        }]),
        systemd_modified: None,
        user_units: None,
        listeners: Some(ListenerFacts {
            source: "wrapper".into(),
            account: None,
            listeners: vec![Listener {
                protocol: "tcp".into(),
                address: "0.0.0.0".into(),
                port: 8080,
                pids: vec![4242],
            }],
            cgroups: vec![PidCgroup {
                pid: 4242,
                cgroup: "/system.slice/demo-daemon.service".into(),
            }],
        }),
        apt_restore: Some(vec![AptRestoreFact {
            package: "demo-daemon".into(),
            version: "2.4.1-1".into(),
            in_cache: false,
            in_repository: true,
            missing_files: None,
        }]),
        services: scopes(vec![apt_svc("demo-daemon.service", "active")]),
        saved_debs: None,
        compose: None,
        apt_plan: None,
        apt_refresh: None,
        checks: Some(fetched_checks()),
        npm_origin: None,
        item_identity: None,
    }
}

fn upstream(adapter: &str, version: &str) -> UpstreamRead {
    UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: adapter.into(),
        target: format!("{adapter} target"),
        bodies: vec![],
        outcome: UpstreamOutcome::Fetched {
            version: Some(version.into()),
            eligible: Some(version.into()),
            releases: 1,
            unparsed: 0,
        },
    }
}

/// A word as a unit file writes it: quoted when it must be, `$` as `$$`.
fn unit_word(a: &str) -> String {
    let a = a.replace('$', "$$");
    if a.is_empty() || a.contains(|c: char| c.is_whitespace() || "\"'\\;".contains(c)) {
        format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        a
    }
}

/// A unit file whose one `ExecStart=` runs `exec`.
fn unit_text(exec: &[&str]) -> String {
    format!(
        "[Unit]\nDescription=demo\n\n[Service]\nExecStart={}\n",
        exec.iter()
            .map(|a| unit_word(a))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

fn read_file(path: &str, kind: InputKind, text: &str) -> InputFile {
    InputFile {
        path: path.into(),
        kind,
        state: ReadState::Read,
        text: Some(text.into()),
    }
}

const FRAGMENT: &str = "/etc/systemd/system/t.service";

/// The launch inputs of a unit whose fragment's one `ExecStart=` runs
/// `exec` (program first), as systemd reports it and as the file says.
fn li(exec: &[&str]) -> LaunchInputs {
    LaunchInputs {
        exec: if exec.is_empty() {
            vec![]
        } else {
            vec![ExecCommand {
                path: exec[0].into(),
                argv: exec.iter().map(|p| (*p).to_owned()).collect(),
            }]
        },
        fragment_path: Some(FRAGMENT.into()),
        files: vec![read_file(
            FRAGMENT,
            InputKind::Fragment,
            &if exec.is_empty() {
                "[Unit]\n".into()
            } else {
                unit_text(exec)
            },
        )],
        ..LaunchInputs::default()
    }
}

/// The same, its fragment `text` instead.
fn li_text(exec: &[&str], text: &str) -> LaunchInputs {
    let mut l = li(exec);
    l.files[0].text = Some(text.into());
    l
}

/// The installations of the test cards.
const DIRS: [&str; 2] = ["/srv/demo/tool", "/usr/local/lib/node_modules/@example/cli"];

fn ev_with(l: &LaunchInputs, facts: &[PathFact]) -> UnitEvidence {
    let dirs: Vec<String> = DIRS.iter().map(|d| (*d).to_owned()).collect();
    unit_evidence(&dirs, l, facts)
}

fn ev(l: &LaunchInputs) -> UnitEvidence {
    ev_with(l, &tool_facts())
}

#[track_caller]
fn is(e: &UnitEvidence, reason: UnitReason) {
    assert_eq!(e.reason, reason, "{e:?}");
    assert_eq!(e.class, reason.class(), "{e:?}");
}

/// A stored unit, its evidence derived from `l` against the test cards'
/// installations, as acquisition would.
fn unit_with(name: &str, active: &str, l: &LaunchInputs) -> ServiceUnit {
    ServiceUnit {
        name: name.into(),
        active_state: active.into(),
        unit_file_state: "static".into(),
        user: None,
        evidence: Some(ev(l)),
    }
}

/// A stored unit whose one `ExecStart=` runs `exec`.
fn svc(name: &str, active: &str, exec: &[&str]) -> ServiceUnit {
    unit_with(name, active, &li(exec))
}

/// An apt item's unit: no launch evidence (its packages decide).
fn apt_svc(name: &str, active: &str) -> ServiceUnit {
    ServiceUnit {
        name: name.into(),
        active_state: active.into(),
        unit_file_state: "static".into(),
        user: None,
        evidence: None,
    }
}

/// The managers the desk inspects, all answering: the system's with
/// `system`, and the user managers of both enrolled accounts, empty.
fn scopes(system: Vec<ServiceUnit>) -> Option<Vec<ServiceFacts>> {
    let sf = |scope: &str, units| ServiceFacts {
        scope: scope.into(),
        inspected: true,
        units,
        complete: true,
    };
    Some(vec![
        sf("system", system),
        sf("user:update-desk", vec![]),
        sf("user:demo", vec![]),
    ])
}

fn system_services(h: &mut HostFacts) -> &mut Vec<ServiceUnit> {
    &mut h.services.as_mut().unwrap()[0].units
}

/// Path facts for `dpkg-repack`: an executable root-owned file in
/// `/usr/sbin`, a file there that is not executable, or none.
fn repack(h: &mut HostFacts, mode: Option<u32>) {
    let facts = h.paths.get_or_insert_with(Vec::new);
    facts.retain(|f| {
        ![
            "/",
            "/usr",
            "/usr/local",
            "/usr/sbin",
            "/usr/sbin/dpkg-repack",
            "/usr/bin",
            "/usr/bin/dpkg-repack",
            "/sbin",
            "/bin",
        ]
        .contains(&f.path.as_str())
    });
    facts.extend([
        dir("/"),
        dir("/usr"),
        missing("/usr/local"),
        dir("/usr/sbin"),
        dir("/usr/bin"),
        missing("/usr/bin/dpkg-repack"),
        missing("/sbin"),
        missing("/bin"),
    ]);
    facts.push(match mode {
        Some(m) => file("/usr/sbin/dpkg-repack", 0, m),
        None => missing("/usr/sbin/dpkg-repack"),
    });
}

fn installed(version: &str) -> InstalledRead {
    InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        program: None,
        target: "reader".into(),
        output: version.into(),
        outcome: InstalledOutcome::Version {
            version: version.into(),
        },
    }
}

/// Step 8's facts a passing check acquires beside the wrapper's: the
/// desk's `http` fetch and, for a container item, the compose read.
fn fetched_checks() -> CheckFacts {
    CheckFacts {
        http: Some(CheckRead::Pass),
        compose: Some(CheckRead::Pass),
        ..CheckFacts::default()
    }
}

fn input(card: &str) -> CheckInput {
    let e = enrolment();
    CheckInput::new(card, HOST, Some((3, &e)), Author::Assistant, vec![])
}

/// A complete apt input: every evidence present, accepted.
fn apt_input(card: &str) -> CheckInput {
    let mut i = input(card);
    i.evidence.upstream = Some(upstream("apt_candidate", "2.4.2-1"));
    i.evidence.installed = Some(installed("2.4.1-1"));
    i.evidence.host = Some(apt_facts());
    i
}

/// Whether the card's `[update]` is a container's.
fn is_container(i: &CheckInput) -> bool {
    i.card
        .parse::<toml::Table>()
        .ok()
        .and_then(|t| {
            t.get("update")?
                .get("kind")?
                .as_str()
                .map(|k| k == "container")
        })
        .unwrap_or(false)
}

/// Evaluates `i`, and checks that the verdict reader accepts every result
/// the checker produces, so the two cannot drift apart (review P139-C1).
#[track_caller]
fn eval(i: &CheckInput) -> CheckResult {
    let r = evaluate(i, reg());
    let v = ud_core::reliability::reliability(&r, is_container(i));
    assert!(
        v.well_formed,
        "the verdict reader refused a checker result: {:?}\n{:#?}",
        ud_core::reliability::malformed(&r, is_container(i)),
        r
    );
    assert_eq!(v.yes, r.verdict == Verdict::Accepted);
    r
}

#[track_caller]
fn failed(i: &CheckInput, step: u8, want: &str) -> String {
    match eval(i).verdict {
        Verdict::Failed {
            step: s,
            class,
            reason,
        } => {
            assert_eq!((s, class.as_str()), (step, want), "{reason}");
            reason
        }
        v => panic!("expected step {step} {want}, got {v:?}"),
    }
}

#[track_caller]
fn monitor_only(i: &CheckInput, want: &str) -> String {
    match eval(i).verdict {
        Verdict::MonitorOnly { class, reason } => {
            assert_eq!(class, want, "{reason}");
            reason
        }
        v => panic!("expected monitor only {want}, got {v:?}"),
    }
}

#[track_caller]
fn accepted(i: &CheckInput) {
    let r = eval(i);
    assert_eq!(r.verdict, Verdict::Accepted, "{:#?}", r.steps);
}

// --- step 1 --------------------------------------------------------------

#[test]
fn every_format_failure() {
    let f = |c: &str, want: &str| {
        let i = input(c);
        failed(&i, 1, want);
        // Nothing is acquired for a card that does not parse.
        assert_eq!(needs(&i, reg()), None);
    };
    f("this is not toml = [", class::FORMAT);
    // Version 1: the owner's acceptance, not the checker's.
    f(
        "id = \"demo-x\"\nname = \"X\"\nkind = \"app\"\nhost = \"demo-host\"\n",
        class::NOT_VERSION_2,
    );
    // A missing section.
    f(
        &card(&[
            ("installed", Some(APT_INSTALLED)),
            ("upstream", Some(APT_UPSTREAM)),
            ("update", Some(APT_UPDATE)),
            ("health", Some("")),
        ]),
        class::FORMAT,
    );
    // An unknown field.
    f(
        &apt_card_with(
            "update",
            "kind = \"apt\"\npackages = [\"demo-daemon\"]\nextra = 1\n",
        ),
        class::FORMAT,
    );
    // Raw argv in the reader.
    f(
        &apt_card_with(
            "installed",
            "template = \"dpkg_version\"\npackage = \"x1\"\nargv = [\"sh\"]\n",
        ),
        class::FORMAT,
    );
    // A control character in text.
    f(
        &apt_card().replace("Demo daemon", "Demo\u{7}daemon"),
        class::FORMAT,
    );
    // Oversize.
    let mut big = apt_card();
    big.push_str(&format!(
        "# {}\n",
        "x".repeat(ud_core::checker::MAX_CARD_BYTES)
    ));
    f(&big, class::CARD_TOO_LARGE);
    // Another host's card.
    f(
        &apt_card().replace("host = \"demo-host\"", "host = \"demo-other\""),
        class::WRONG_HOST,
    );
    // An invalid pin, a version-1 section on a version-2 card.
    f(
        &apt_card_with("upstream", &format!("{APT_UPSTREAM}pin = \">=\"\n")),
        class::FORMAT,
    );
    f(
        &format!("{}[update_plan]\nrestart = []\n", apt_card()),
        class::FORMAT,
    );
}

// --- step 2 --------------------------------------------------------------

#[test]
fn host_without_enrolment_fails_closed() {
    let i = CheckInput::new(&apt_card(), HOST, None, Author::Assistant, vec![]);
    failed(&i, 2, class::HOST_NOT_ENROLLED);
}

#[test]
fn file_version_root_must_be_enrolled() {
    let reader = |root: &str| {
        format!(
            "template = \"file_version\"\nroot = \"{root}\"\npath = \"lib/node_modules/@example/cli/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n"
        )
    };
    let c = |root: &str| {
        card(&[
            ("installed", Some(&reader(root))),
            (
                "upstream",
                Some(
                    "adapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"\n",
                ),
            ),
            (
                "update",
                Some("kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n"),
            ),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let r = failed(
        &input(&c("/home/demo/.npm-global")),
        2,
        class::FILE_ROOT_NOT_ENROLLED,
    );
    assert!(r.contains("/home/demo/.npm-global"), "{r}");
    // An enrolled root goes on to the upstream read.
    let i = input(&c("/usr/local"));
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
    // A backup path outside every root is refused too.
    let i = input(&apt_card_with("backup", "paths = [\"/var/lib/demo\"]\n"));
    failed(&i, 2, class::BACKUP_PATH_NOT_ENROLLED);
}

fn node_card() -> String {
    card(&[
        (
            "installed",
            Some("template = \"registry_version\"\nprogram = \"node\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"node\"\nscheme = \"semver\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some("kind = \"script\"\ninstall_root = \"/opt/node\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ])
}

fn exe(paths: Vec<PathFact>) -> ExecutableFacts {
    ExecutableFacts {
        search_path: vec!["/usr/local/bin".into(), "/usr/bin".into(), "/bin".into()],
        paths,
        error: None,
    }
}

fn safe_chain() -> Vec<PathFact> {
    vec![
        dir("/"),
        dir("/usr"),
        dir("/usr/local"),
        dir("/usr/local/bin"),
        missing("/usr/local/bin/node"),
        dir("/usr/bin"),
        link("/usr/bin/node", "../lib/nodejs/node"),
        dir("/usr/lib"),
        dir("/usr/lib/nodejs"),
        file("/usr/lib/nodejs/node", 0, 0o755),
    ]
}

#[test]
fn registry_executable_must_be_root_owned() {
    let mut i = input(&node_card());
    // Facts first: nothing runs before step 2 has its facts.
    assert_eq!(needs(&i, reg()), Some(Need::Executable));
    i.evidence.executable = Some(exe(safe_chain()));
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));

    let with = |f: &dyn Fn(&mut Vec<PathFact>)| {
        let mut chain = safe_chain();
        f(&mut chain);
        let mut i = input(&node_card());
        i.evidence.executable = Some(exe(chain));
        i
    };
    let set = |chain: &mut Vec<PathFact>, p: PathFact| {
        let at = chain.iter().position(|x| x.path == p.path).unwrap();
        chain[at] = p;
    };
    // The file itself owned by an account.
    let i = with(&|c| set(c, file("/usr/lib/nodejs/node", 1000, 0o755)));
    let r = failed(&i, 2, class::REGISTRY_NOT_ROOT_OWNED);
    assert!(r.contains("/usr/lib/nodejs/node"), "{r}");
    // A directory above it writable by its group.
    let i = with(&|c| {
        let mut d = dir("/usr/lib/nodejs");
        d.mode = Some(0o775);
        set(c, d);
    });
    failed(&i, 2, class::REGISTRY_NOT_ROOT_OWNED);
    // A link into an account's home.
    let i = with(&|c| {
        set(c, link("/usr/bin/node", "/home/demo/.nvm/node"));
        c.extend([
            dir("/home"),
            PathFact {
                uid: Some(1000),
                ..dir("/home/demo")
            },
            PathFact {
                uid: Some(1000),
                ..dir("/home/demo/.nvm")
            },
            file("/home/demo/.nvm/node", 1000, 0o755),
        ]);
    });
    failed(&i, 2, class::REGISTRY_NOT_ROOT_OWNED);
    // An earlier PATH directory others could write to.
    let i = with(&|c| {
        let mut d = dir("/usr/local/bin");
        d.mode = Some(0o777);
        set(c, d);
    });
    failed(&i, 2, class::REGISTRY_NOT_ROOT_OWNED);
    // Not on the PATH at all.
    let i = with(&|c| {
        set(c, missing("/usr/bin/node"));
        c.push(missing("/bin"));
    });
    failed(&i, 2, class::REGISTRY_NOT_FOUND);
    // Facts the helper could not read.
    let mut i = input(&node_card());
    i.evidence.executable = Some(ExecutableFacts {
        error: Some("reader_unavailable".into()),
        ..exe(vec![])
    });
    failed(&i, 2, class::REGISTRY_FACTS_UNAVAILABLE);
}

#[test]
fn custom_reader_never_accepted_automatically() {
    let reader = "template = \"custom_command\"\nargv = [\"demo\", \"--version\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-11-01T00:00:00Z\"\ncustom_command_trusted_for = \"ctx1-sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n";
    let i = input(&apt_card_with("installed", reader));
    match eval(&i).verdict {
        Verdict::Failed { step, class: c, .. } => {
            assert!(
                step <= 2 && (c == class::CUSTOM_READER || c == class::FORMAT),
                "{c}"
            );
        }
        v => panic!("{v:?}"),
    }
}

// --- steps 3 to 6 ------------------------------------------------------------

#[test]
fn upstream_must_be_real() {
    let mut i = apt_input(&apt_card());
    i.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: UpstreamOutcome::Failed {
            class: "http_404".into(),
        },
        ..upstream("apt_candidate", "x")
    });
    failed(&i, 3, class::UPSTREAM_UNREADABLE);
    i.evidence.upstream = Some(UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: UpstreamOutcome::Fetched {
            version: None,
            eligible: None,
            releases: 3,
            unparsed: 3,
        },
        ..upstream("apt_candidate", "x")
    });
    failed(&i, 3, class::UPSTREAM_NO_VERSION);
}

#[test]
fn upstream_not_linked_refused() {
    let npm = |upstream_pkg: &str| {
        card(&[
            (
                "installed",
                Some(
                    "template = \"file_version\"\nroot = \"/usr/local\"\npath = \"lib/node_modules/@example/cli/package.json\"\nparser = { kind = \"json_pointer\", pointer = \"/version\" }\n",
                ),
            ),
            (
                "upstream",
                Some(&format!(
                    "adapter = \"npm_registry\"\npackage = \"{upstream_pkg}\"\nscheme = \"semver\"\nchannel = \"latest\"\n"
                )),
            ),
            (
                "update",
                Some("kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n"),
            ),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let mut i = input(&npm("@example/other"));
    i.evidence.upstream = Some(upstream("npm_registry", "3.1.0"));
    let r = failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    assert!(
        r.contains("upstream not linked to the installed software"),
        "{r}"
    );
    let mut i = input(&npm("@example/cli"));
    i.evidence.upstream = Some(upstream("npm_registry", "3.1.0"));
    assert_eq!(needs(&i, reg()), Some(Need::Installed));

    // A GitHub repository must appear in the host's evidence. (The reader
    // reads beneath the install root: since owner decision 53 a script
    // item's dpkg reader is not an assistant card's.)
    let gh = node_card().replace(
        "template = \"registry_version\"\nprogram = \"node\"\n",
        "template = \"file_version\"\nroot = \"/opt\"\npath = \"node/VERSION\"\nparser = { kind = \"first_line\" }\n",
    );
    let mut i = input(&gh);
    i.evidence.upstream = Some(upstream("github_releases", "22.1.0"));
    failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    // Linked by structured extraction.
    i.linked = vec!["https://github.com/example/node".into()];
    assert_eq!(needs(&i, reg()), Some(Need::Installed));
    // Or the owner wrote the card.
    i.linked.clear();
    i.authored_by = Author::Owner;
    assert_eq!(needs(&i, reg()), Some(Need::Installed));

    // apt_candidate names one of the update's packages.
    let mut i = apt_input(&apt_card_with(
        "upstream",
        "adapter = \"apt_candidate\"\npackage = \"demo-other\"\nscheme = \"debian\"\nchannel = \"stable\"\n",
    ));
    i.evidence.upstream = Some(upstream("apt_candidate", "1.0-1"));
    failed(&i, 4, class::UPSTREAM_NOT_LINKED);
}

#[test]
fn installed_version_must_be_real() {
    let mut i = apt_input(&apt_card());
    i.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: InstalledOutcome::Failed {
            class: "timeout".into(),
        },
        ..installed("x")
    });
    failed(&i, 5, class::INSTALLED_UNREADABLE);
    i.evidence.installed = Some(installed("not a version!"));
    failed(&i, 5, class::INSTALLED_UNPARSED);
    // A definite "not installed" is an answer.
    i.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: InstalledOutcome::NotInstalled,
        ..installed("")
    });
    let r = eval(&i);
    assert!(r.steps[4].outcome == StepOutcome::Pass, "{:?}", r.steps[4]);
}

#[test]
fn scheme_fit_refusal() {
    // 2.4.1-1 from dpkg, read as semver, would be a prerelease of 2.4.1.
    let c = card(&[
        (
            "installed",
            Some("template = \"dpkg_version\"\npackage = \"demo-tool\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some("kind = \"script\"\ninstall_root = \"/opt/tool\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ]);
    let mut i = input(&c);
    i.linked = vec!["https://github.com/example/tool".into()];
    // The owner's: since owner decision 53 a script item's dpkg reader is
    // not an assistant card's (step 4).
    i.authored_by = Author::Owner;
    i.evidence.upstream = Some(upstream("github_releases", "2.4.1"));
    i.evidence.installed = Some(installed("2.4.1-1"));
    let r = failed(&i, 6, class::SCHEME_UNFIT);
    assert!(r.contains("Debian"), "{r}");
}

// --- replay ------------------------------------------------------------------

#[test]
fn evaluation_replays_from_stored_evidence() {
    let i = apt_input(&apt_card());
    let first = eval(&i);
    assert_eq!(first.verdict, Verdict::Accepted, "{:#?}", first.steps);
    assert_eq!(needs(&i, reg()), None);
    let stored_input = serde_json::to_string(&i).unwrap();
    let stored_result = serde_json::to_string(&first).unwrap();
    let back: CheckInput = serde_json::from_str(&stored_input).unwrap();
    assert_eq!(back, i);
    assert_eq!(eval(&back), first);
    assert_eq!(serde_json::to_string(&eval(&back)).unwrap(), stored_result);
    // Every step is in the result, in order.
    let names: Vec<u8> = first.steps.iter().map(|s| s.step).collect();
    assert_eq!(names, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(first.checker_version, ud_core::checker::CHECKER_VERSION);
}

#[test]
fn evaluation_replays_with_host_facts() {
    // A monitor-only result that consulted every kind of host fact.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    h.units.as_mut().unwrap().units[0].failure_action = "reboot".into();
    h.saved_debs = Some(vec![SavedDeb {
        package: "demo-daemon".into(),
        version: "2.4.1-1".into(),
        sha256: "b".repeat(64),
    }]);
    let first = eval(&i);
    assert!(matches!(first.verdict, Verdict::MonitorOnly { .. }));
    let json = serde_json::to_string(&i).unwrap();
    let back: CheckInput = serde_json::from_str(&json).unwrap();
    assert_eq!(eval(&back), first);
    // Step 7 lists each check.
    let s7 = &first.steps[6];
    assert!(s7.checks.len() >= 6, "{:?}", s7.checks);
    assert!(
        s7.checks
            .iter()
            .any(|c| !c.ok && c.class.as_deref() == Some(class::REBOOT))
    );
    // Unknown fields in a stored input are refused, not ignored.
    let tampered = json.replacen("\"acquired\":true", "\"acquired\":true,\"trusted\":true", 1);
    assert!(serde_json::from_str::<CheckInput>(&tampered).is_err());
}

// --- step 7 --------------------------------------------------------------

#[test]
fn needs_host_facts_after_step_6() {
    let mut i = apt_input(&apt_card());
    i.evidence.host = None;
    assert_eq!(needs(&i, reg()), Some(Need::HostFacts));
    failed(&i, 7, class::NOT_ACQUIRED);
}

#[test]
fn reboot_capable_unit_makes_monitor_only() {
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .failure_action = "reboot".into();
    let r = monitor_only(&i, class::REBOOT);
    assert!(
        r.contains("can reboot the host") && r.contains("FailureAction=reboot"),
        "{r}"
    );

    // Through a dependency, followed transitively.
    let mut i = apt_input(&apt_card());
    let units = i.evidence.host.as_mut().unwrap().units.as_mut().unwrap();
    units.units[0].wants = vec!["demo-helper.service".into()];
    let mut helper = unit("demo-helper.service");
    helper.on_failure = vec!["demo-panic.service".into()];
    let mut panic = unit("demo-panic.service");
    panic.success_action = "reboot-force".into();
    units.units.extend([helper, panic]);
    monitor_only(&i, class::REBOOT);

    // Pulling in a reboot target.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .binds_to = vec!["poweroff.target".into()];
    monitor_only(&i, class::REBOOT);

    // A unit the package ships, not the health unit.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    h.package_units.as_mut().unwrap()[0]
        .defines
        .push("demo-watchdog.service".into());
    let mut w = unit("demo-watchdog.service");
    w.job_timeout_action = "poweroff".into();
    h.units.as_mut().unwrap().units.push(w);
    monitor_only(&i, class::REBOOT);

    // A dependency without facts is not taken as safe.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .wants = vec!["demo-unknown.service".into()];
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

fn systemd_facts() -> (String, CheckInput) {
    let c = card(&[
        (
            "installed",
            Some("template = \"dpkg_version\"\npackage = \"systemd\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"apt_candidate\"\npackage = \"systemd\"\nscheme = \"debian\"\nchannel = \"stable\"\n",
            ),
        ),
        ("update", Some("kind = \"apt\"\npackages = [\"systemd\"]\n")),
        (
            "health",
            Some("unit = { name = \"systemd-logind.service\" }\n"),
        ),
        ("backup", Some("")),
    ]);
    let mut i = input(&c);
    i.evidence.upstream = Some(upstream("apt_candidate", "257.9-1"));
    i.evidence.installed = Some(installed("257.8-1"));
    let mut h = apt_facts();
    let shipped = [
        "systemd-logind.service",
        "systemd-reboot.service",
        "reboot.target",
        "ctrl-alt-del.target",
        "kexec.target",
    ];
    h.packages = Some(vec![PackageFact {
        name: "systemd".into(),
        installed: true,
        version: Some("257.8-1".into()),
        architecture: Some("amd64".into()),
        status: "install ok installed".into(),
    }]);
    h.package_units = Some(vec![PackageUnits {
        package: "systemd".into(),
        defines: shipped.iter().map(|s| (*s).to_owned()).collect(),
        extends: vec![],
        files: shipped
            .iter()
            .map(|s| format!("/lib/systemd/system/{s}"))
            .collect(),
    }]);
    let mut reboot_svc = unit("systemd-reboot.service");
    reboot_svc.success_action = "reboot-force".into();
    let mut reboot_t = unit("reboot.target");
    reboot_t.names = vec!["reboot.target".into(), "ctrl-alt-del.target".into()];
    reboot_t.job_timeout_action = "reboot-force".into();
    reboot_t.requires = vec!["systemd-reboot.service".into()];
    let mut kexec = unit("kexec.target");
    kexec.job_timeout_action = "reboot-force".into();
    h.units = Some(UnitFacts {
        scope: "system".into(),
        account: None,
        units: vec![unit("systemd-logind.service"), reboot_svc, reboot_t, kexec],
        complete: true,
    });
    h.unit_owners = Some(
        shipped
            .iter()
            .map(|s| PathOwner {
                path: format!("/lib/systemd/system/{s}"),
                packages: vec!["systemd".into()],
            })
            .collect(),
    );
    h.systemd_modified = Some(vec![]);
    h.listeners = None;
    h.apt_restore = Some(vec![AptRestoreFact {
        package: "systemd".into(),
        version: "257.8-1".into(),
        in_cache: true,
        in_repository: false,
        missing_files: None,
    }]);
    i.evidence.host = Some(h);
    (c, i)
}

#[test]
fn systemd_shutdown_units_exempt_only_as_subjects() {
    // The systemd package's own unit files do not refuse it.
    let (_, i) = systemd_facts();
    accepted(&i);

    // A modified exempt unit file is not exempt.
    let (_, mut i) = systemd_facts();
    i.evidence.host.as_mut().unwrap().systemd_modified = Some(vec![
        "/usr/lib/systemd/system/systemd-reboot.service".into(),
    ]);
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("systemd-reboot.service"), "{r}");
    // So is one with a drop-in.
    let (_, mut i) = systemd_facts();
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[3]
        .drop_in_paths = vec!["/etc/systemd/system/kexec.target.d/x.conf".into()];
    monitor_only(&i, class::REBOOT);
    // Or one another package owns.
    let (_, mut i) = systemd_facts();
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .unit_owners
        .as_mut()
        .unwrap()[1]
        .packages = vec!["demo-other".into()];
    monitor_only(&i, class::REBOOT);
    // Without the verification facts it is not assumed unmodified.
    let (_, mut i) = systemd_facts();
    i.evidence.host.as_mut().unwrap().systemd_modified = None;
    monitor_only(&i, class::FACTS_UNAVAILABLE);

    // Never exempt as a dependency: an item depending on
    // systemd-reboot.service stays monitor only.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    h.units.as_mut().unwrap().units[0].wants = vec!["systemd-reboot.service".into()];
    let mut reboot_svc = unit("systemd-reboot.service");
    reboot_svc.success_action = "reboot-force".into();
    h.units.as_mut().unwrap().units.push(reboot_svc);
    h.unit_owners.as_mut().unwrap().push(PathOwner {
        path: "/lib/systemd/system/systemd-reboot.service".into(),
        packages: vec!["systemd".into()],
    });
    h.systemd_modified = Some(vec![]);
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("a dependency"), "{r}");

    // Never a health unit: under its own name the card does not parse
    // (Task 24b); under an alias it is monitor only.
    let named = apt_card_with("health", "unit = { name = \"systemd-reboot.service\" }\n");
    failed(&input(&named), 1, class::FORMAT);
    let mut i = apt_input(&apt_card_with(
        "health",
        "unit = { name = \"demo-reboot.service\" }\n",
    ));
    let h = i.evidence.host.as_mut().unwrap();
    let mut alias = unit("demo-reboot.service");
    alias.names = vec![
        "systemd-reboot.service".into(),
        "demo-reboot.service".into(),
    ];
    alias.fragment_path = Some("/lib/systemd/system/systemd-reboot.service".into());
    h.units.as_mut().unwrap().units.push(alias);
    let r = monitor_only(&i, class::HEALTH_UNIT);
    assert!(r.contains("never a health unit"), "{r}");
}

#[test]
fn service_item_needs_operational_health() {
    // The package runs a service; version only is not enough.
    let mut i = apt_input(&apt_card_with("health", ""));
    let r = monitor_only(&i, class::SERVICE_NEEDS_HEALTH);
    assert!(r.contains("demo-daemon.service"), "{r}");
    // Enabled but stopped still runs it.
    let services = |i: &mut CheckInput| {
        system_services(i.evidence.host.as_mut().unwrap())[0]
            .clone_from(&apt_svc("demo-daemon.service", "inactive"));
    };
    services(&mut i);
    system_services(i.evidence.host.as_mut().unwrap())[0].unit_file_state = "enabled".into();
    monitor_only(&i, class::SERVICE_NEEDS_HEALTH);
    // A service that neither runs nor starts leaves version only allowed.
    services(&mut i);
    accepted(&i);
    // An instance of a template the package ships counts (review
    // P132-C3).
    let mut i = apt_input(&apt_card_with("health", ""));
    let h = i.evidence.host.as_mut().unwrap();
    h.package_units.as_mut().unwrap()[0].defines = vec!["demo-daemon@.service".into()];
    *system_services(h) = vec![apt_svc("demo-daemon@eth0.service", "active")];
    h.units.as_mut().unwrap().units.extend([
        unit("demo-daemon@eth0.service"),
        unit("demo-daemon@.service"),
    ]);
    let r = monitor_only(&i, class::SERVICE_NEEDS_HEALTH);
    assert!(r.contains("demo-daemon@eth0.service"), "{r}");
    // Without the service facts, it is not assumed to run none.
    let mut i = apt_input(&apt_card_with("health", ""));
    i.evidence.host.as_mut().unwrap().services = None;
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

#[test]
fn a_template_unit_is_judged_by_its_instances_in_the_facts() {
    let template = |h: &mut HostFacts| {
        h.package_units.as_mut().unwrap()[0]
            .defines
            .push("demo-daemon@.service".into());
        h.package_units.as_mut().unwrap()[0]
            .extends
            .push("demo-other@.timer".into());
        h.template_instances = Some(Vec::new());
    };
    let mut i = apt_input(&apt_card());
    template(i.evidence.host.as_mut().unwrap());
    accepted(&i);
    let with = |units: &[(&str, &[&str], &str)]| {
        let mut i = apt_input(&apt_card());
        let h = i.evidence.host.as_mut().unwrap();
        template(h);
        h.units
            .as_mut()
            .unwrap()
            .units
            .extend(units.iter().map(|(n, names, action)| UnitFact {
                names: names.iter().map(|x| (*x).to_owned()).collect(),
                failure_action: (*action).into(),
                ..unit(n)
            }));
        i
    };
    accepted(&with(&[(
        "demo-daemon@a.service",
        &["demo-daemon@a.service"],
        "none",
    )]));
    accepted(&with(&[(
        "other@a.service",
        &["other@a.service"],
        "reboot",
    )]));
    for (name, names) in [
        ("demo-daemon@a.service", &["demo-daemon@a.service"][..]),
        ("demo-daemon@a@b.service", &["demo-daemon@a@b.service"]),
        ("demo-other@a.timer", &["demo-other@a.timer"]),
        (
            "other@a.service",
            &["other@a.service", "demo-daemon@a.service"],
        ),
    ] {
        let r = monitor_only(&with(&[(name, names, "reboot")]), class::REBOOT);
        assert!(
            r.contains(&format!("{name} has FailureAction=reboot")),
            "{r}"
        );
    }
    let mut i = with(&[]);
    i.evidence.host.as_mut().unwrap().units = None;
    monitor_only(&i, class::FACTS_UNAVAILABLE);
    let mut i = with(&[]);
    i.evidence.host.as_mut().unwrap().template_instances = None;
    monitor_only(&i, class::FACTS_UNAVAILABLE);
    for listed in ["demo-daemon@a.service", "demo-other@a.timer"] {
        let mut i = with(&[]);
        i.evidence.host.as_mut().unwrap().template_instances = Some(vec![listed.into()]);
        monitor_only(&i, class::FACTS_UNAVAILABLE);
        let mut i = with(&[(listed, &[listed], "none")]);
        i.evidence.host.as_mut().unwrap().template_instances = Some(vec![listed.into()]);
        accepted(&i);
    }
    let mut i = with(&[]);
    let h = i.evidence.host.as_mut().unwrap();
    h.template_instances = Some(vec!["other@a.service".into()]);
    h.units.as_mut().unwrap().units.push(UnitFact {
        failure_action: "reboot".into(),
        ..unit("other@a.service")
    });
    monitor_only(&i, class::REBOOT);
    let mut i = with(&[]);
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .complete = false;
    let r = monitor_only(&i, class::FACTS_UNAVAILABLE);
    assert!(r.contains("closure incomplete"), "{r}");
    let mut i = apt_input(&apt_card_with("health", ""));
    let h = i.evidence.host.as_mut().unwrap();
    h.package_units.as_mut().unwrap()[0].defines = vec!["demo-daemon@.service".into()];
    *system_services(h) = Vec::new();
    h.template_instances = Some(Vec::new());
    h.units = None;
    accepted(&i);
    let h = i.evidence.host.as_mut().unwrap();
    h.template_instances = Some(vec!["demo-daemon@a.service".into()]);
    monitor_only(&i, class::FACTS_UNAVAILABLE);
    i.evidence.host.as_mut().unwrap().template_instances = None;
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

#[test]
fn a_card_never_names_a_bare_template() {
    for (name, ok) in [
        ("demo-daemon@.service", false),
        ("demo-daemon@a.service", true),
    ] {
        let card = apt_card().replace("demo-daemon.service", name);
        let parsed = ud_core::checker::parse_card(&apt_input(&card), &ProbeRegistry::builtin());
        assert_eq!(parsed.is_ok(), ok, "{name}: {:?}", parsed.err());
    }
    for (name, template, of) in [
        ("sshd@.service", true, Some("sshd@.service")),
        ("sshd@a.service", false, Some("sshd@.service")),
        ("a@b@c.d.timer", false, Some("a@.timer")),
        ("ssh.service", false, None),
    ] {
        assert_eq!(ud_core::checker::template_unit(name), template, "{name}");
        assert_eq!(ud_core::checker::template_of(name).as_deref(), of, "{name}");
    }
}

#[test]
fn health_unit_must_belong_to_the_item() {
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .unit_owners
        .as_mut()
        .unwrap()[0]
        .packages = vec!["demo-other".into()];
    monitor_only(&i, class::HEALTH_UNIT);
    // The merged-/usr spelling of the same file counts.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .fragment_path = Some("/usr/lib/systemd/system/demo-daemon.service".into());
    accepted(&i);
    // A unit file outside the standard unit directories is no package's
    // (review P136-C1).
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .fragment_path = Some(OUTSIDE_UNIT_DIRS.into());
    monitor_only(&i, class::HEALTH_UNIT);
}

/// Review P136-C1: only unit-file paths in systemd's standard unit
/// directories are stored; any other is never exempt.
#[test]
fn unit_paths_outside_standard_directories() {
    for p in [
        "/etc/systemd/system/a.service",
        "/etc/systemd/system/a.service.d/x.conf",
        "/run/systemd/transient/a.service",
        "/run/systemd/generator.late/a.service",
        "/usr/lib/systemd/system/a.service",
        "/lib/systemd/system/a.service",
    ] {
        assert!(standard_unit_path(p, None), "{p}");
    }
    for p in [
        "/srv/secret-token/a.service",
        "/etc/systemd/systemx/a.service",
        "/etc/systemd/system",
        "/etc/systemd/system/../../../srv/a.service",
        "/run/systemd/system.control/a.service.d/50-x.conf",
        "/home/demo/.config/systemd/user/a.service",
    ] {
        assert!(!standard_unit_path(p, None), "{p}");
    }
    let user = Some(("/home/demo", 1000));
    for p in [
        "/home/demo/.config/systemd/user/a.service",
        "/run/user/1000/systemd/transient/a.service",
        "/usr/lib/systemd/user/a.service",
        "/etc/systemd/user/a.service.d/x.conf",
    ] {
        assert!(standard_unit_path(p, user), "{p}");
    }
    for p in [
        "/home/other/.config/systemd/user/a.service",
        "/run/user/1001/systemd/user/a.service",
        "/etc/systemd/system/a.service",
    ] {
        assert!(!standard_unit_path(p, user), "{p}");
    }
    // A special unit whose file lies elsewhere is never exempt.
    let (_, mut i) = systemd_facts();
    for u in &mut i
        .evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units
    {
        if u.special() {
            u.fragment_path = Some(OUTSIDE_UNIT_DIRS.into());
        }
    }
    monitor_only(&i, class::REBOOT);
}

#[test]
fn health_port_for_a_system_unit_needs_the_wrapper_facts() {
    let mut i = apt_input(&apt_card());
    i.evidence.host.as_mut().unwrap().listeners = None;
    let r = monitor_only(&i, class::FACTS_UNAVAILABLE);
    assert!(r.contains("listening port"), "{r}");
    // Another unit's process on the port.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .listeners
        .as_mut()
        .unwrap()
        .cgroups[0]
        .cgroup = "/system.slice/demo-other.service".into();
    monitor_only(&i, class::PORT);
    // UDP does not count.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .listeners
        .as_mut()
        .unwrap()
        .listeners[0]
        .protocol = "udp".into();
    monitor_only(&i, class::PORT);
}

#[test]
fn root_items_need_the_wrapper_and_systemd() {
    let mut i = apt_input(&apt_card());
    let mut e = enrolment();
    (e.capability.wrapper, e.capability.wrapper_trusted) = (None, false);
    i.enrolment = Some(ud_core::checker::EnrolmentRef {
        rev: 4,
        content: e.revision_content(),
    });
    let r = monitor_only(&i, class::NO_WRAPPER);
    assert!(r.contains("needs root and the host has no wrapper"), "{r}");
    // Review P194-C1: an observed wrapper that is not the desk's trusted
    // release (an older release answering the same protocol) is not
    // enough.
    let mut e = enrolment();
    e.capability.wrapper_trusted = false;
    i.enrolment = Some(ud_core::checker::EnrolmentRef {
        rev: 6,
        content: e.revision_content(),
    });
    let r = monitor_only(&i, class::NO_WRAPPER);
    assert!(
        r.contains("the installed wrapper is not the desk's current release"),
        "{r}"
    );
    // Lingering off for the dedicated account.
    let mut e = enrolment();
    e.accounts[0].user_manager = false;
    i.enrolment = Some(ud_core::checker::EnrolmentRef {
        rev: 5,
        content: e.revision_content(),
    });
    monitor_only(&i, class::NO_USER_MANAGER);
}

#[test]
fn apt_restore_material_accepts_saved_copy_or_rebuild() {
    let base = || {
        let mut i = apt_input(&apt_card());
        let h = i.evidence.host.as_mut().unwrap();
        let f = &mut h.apt_restore.as_mut().unwrap()[0];
        f.in_cache = false;
        f.in_repository = false;
        f.missing_files = None;
        repack(h, None);
        i
    };
    let edit = |f: &dyn Fn(&mut HostFacts)| {
        let mut i = base();
        f(i.evidence.host.as_mut().unwrap());
        i
    };
    // Nothing keeps the installed version.
    let r = monitor_only(&base(), class::RESTORE);
    assert!(
        r.contains("previous package version not downloadable"),
        "{r}"
    );
    // A copy the desk saved.
    accepted(&edit(&|h| {
        h.saved_debs = Some(vec![SavedDeb {
            package: "demo-daemon".into(),
            version: "2.4.1-1".into(),
            sha256: "c".repeat(64),
        }]);
    }));
    // A saved copy of another version does not count.
    monitor_only(
        &edit(&|h| {
            h.saved_debs = Some(vec![SavedDeb {
                package: "demo-daemon".into(),
                version: "2.4.0-1".into(),
                sha256: "c".repeat(64),
            }]);
        }),
        class::RESTORE,
    );
    // The apt cache, or a configured repository.
    accepted(&edit(&|h| {
        h.apt_restore.as_mut().unwrap()[0].in_cache = true
    }));
    accepted(&edit(&|h| {
        h.apt_restore.as_mut().unwrap()[0].in_repository = true
    }));
    // A rebuild: dpkg-repack present and no file missing.
    accepted(&edit(&|h| {
        repack(h, Some(0o755));
        h.apt_restore.as_mut().unwrap()[0].missing_files = Some(vec![]);
    }));
    let r = monitor_only(
        &edit(&|h| {
            repack(h, Some(0o755));
            h.apt_restore.as_mut().unwrap()[0].missing_files =
                Some(vec!["/usr/share/doc/demo-daemon/README".into()]);
        }),
        class::RESTORE,
    );
    assert!(r.contains("cannot be rebuilt"), "{r}");
    // dpkg-repack present but the files unverified: not assumed.
    monitor_only(&edit(&|h| repack(h, Some(0o755))), class::FACTS_UNAVAILABLE);
    // Review P132-C7: a dpkg-repack that is not executable, or not
    // root-owned, is not a rebuild.
    let none = |mode: u32, uid: u32| {
        edit(&move |h| {
            repack(h, Some(mode));
            if let Some(f) = h
                .paths
                .as_mut()
                .unwrap()
                .iter_mut()
                .find(|f| f.path == "/usr/sbin/dpkg-repack")
            {
                f.uid = Some(uid);
            }
            h.apt_restore.as_mut().unwrap()[0].missing_files = Some(vec![]);
        })
    };
    let r = monitor_only(&none(0o644, 0), class::RESTORE);
    assert!(r.contains("dpkg-repack is not installed"), "{r}");
    monitor_only(&none(0o755, 1000), class::RESTORE);
    monitor_only(&none(0o775, 0), class::RESTORE);
    // A failed read is unknown, whatever the enrolment recorded earlier.
    let mut i = edit(&|h| {
        h.paths = None;
        h.apt_restore.as_mut().unwrap()[0].missing_files = Some(vec![]);
    });
    assert!(enrolment().capability.dpkg_repack);
    let r = monitor_only(&i, class::FACTS_UNAVAILABLE);
    assert!(r.contains("dpkg-repack"), "{r}");
    i.evidence.host.as_mut().unwrap().paths = Some(vec![]);
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

fn pip_card(venv: &str, reader: &str) -> String {
    card(&[
        ("installed", Some(reader)),
        (
            "upstream",
            Some(
                "adapter = \"pypi\"\npackage = \"Demo.Tool\"\nscheme = \"pep440\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some(&format!(
                "kind = \"pip\"\npackage = \"demo-tool\"\nvenv = \"{venv}\"\n"
            )),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ])
}

fn pip_reader(venv: &str) -> String {
    format!("template = \"pip_metadata\"\nvenv = \"{venv}\"\npackage = \"demo_tool\"\n")
}

fn owned(f: PathFact, uid: u32) -> PathFact {
    PathFact {
        uid: Some(uid),
        ..f
    }
}

fn pip_input(venv: &str, owner: u32, transport: &str) -> CheckInput {
    let mut i = input(&pip_card(venv, &pip_reader(venv)));
    i.evidence.upstream = Some(upstream("pypi", "1.5.0"));
    i.evidence.installed = Some(installed("1.4.0"));
    let mut h = apt_facts();
    h.transport_account = Some(transport.into());
    h.packages = None;
    h.package_units = None;
    h.units = None;
    h.listeners = None;
    h.apt_restore = None;
    h.services = scopes(vec![]);
    h.paths = Some(vec![
        dir("/"),
        dir("/srv"),
        owned(dir("/srv/demo"), owner),
        owned(dir(venv), owner),
    ]);
    i.evidence.host = Some(h);
    i
}

#[test]
fn user_level_item_runs_as_the_install_root_owner() {
    let venv = "/srv/demo/venv";
    accepted(&pip_input(venv, 1000, "demo"));
    // Owned by an account that is not enrolled.
    monitor_only(&pip_input(venv, 1500, "demo"), class::ACCOUNT);
    // Owned by root: no wrapper verb updates a venv.
    monitor_only(&pip_input(venv, 0, "demo"), class::ACCOUNT);
    // Gone.
    let mut i = pip_input(venv, 1000, "demo");
    i.evidence.host.as_mut().unwrap().paths.as_mut().unwrap()[3] = missing(venv);
    monitor_only(&i, class::IDENTITY_MISSING);
}

/// Review P132-C1, P133-C1: a reader names one installation and runs
/// nothing from it. Two installations of the same package: only the
/// card's own counts.
#[test]
fn readers_bound_to_the_named_installation() {
    // npm: `npm_global_version` reads the account's default prefix.
    let npm = |installed: &str, prefix: &str| {
        card(&[
            ("installed", Some(installed)),
            (
                "upstream",
                Some(
                    "adapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"\n",
                ),
            ),
            (
                "update",
                Some(&format!(
                    "kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"{prefix}\"\n"
                )),
            ),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let file = |root: &str| {
        format!(
            "template = \"file_version\"\nroot = \"{root}\"\npath = \"lib/node_modules/@example/cli/package.json\"\nparser = {{ kind = \"json_pointer\", pointer = \"/version\" }}\n"
        )
    };
    let mut e = enrolment();
    e.exploration_roots = vec!["/opt/npm-a".into(), "/opt/npm-b".into(), "/srv/demo".into()];
    let with = |c: &str, up: &str| {
        let mut i = CheckInput::new(c, HOST, Some((3, &e)), Author::Assistant, vec![]);
        i.evidence.upstream = Some(upstream(up, "3.1.0"));
        i
    };
    let i = with(
        &npm(
            "template = \"npm_global_version\"\npackage = \"@example/cli\"\n",
            "/opt/npm-b",
        ),
        "npm_registry",
    );
    let r = failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    assert!(r.contains("file_version"), "{r}");
    failed(
        &with(&npm(&file("/opt/npm-a"), "/opt/npm-b"), "npm_registry"),
        4,
        class::UPSTREAM_NOT_LINKED,
    );
    assert_eq!(
        needs(
            &with(&npm(&file("/opt/npm-b"), "/opt/npm-b"), "npm_registry"),
            reg()
        ),
        Some(Need::Installed)
    );

    // pip: `pip_version` would run the account's default python3.
    let (a, b) = ("/srv/demo/venv-a", "/srv/demo/venv-b");
    let i = with(
        &pip_card(b, "template = \"pip_version\"\npackage = \"demo_tool\"\n"),
        "pypi",
    );
    let r = failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    assert!(r.contains("pip_metadata"), "{r}");
    // The other venv's metadata is not this item's.
    failed(
        &with(&pip_card(b, &pip_reader(a)), "pypi"),
        4,
        class::UPSTREAM_NOT_LINKED,
    );
    // This one's is read, and nothing needs running for it.
    let i = with(&pip_card(b, &pip_reader(b)), "pypi");
    assert_eq!(needs(&i, reg()), Some(Need::Installed));
    accepted(&pip_input(b, 1000, "demo"));
    // A venv outside the enrolled roots is refused before anything is read.
    let i = with(
        &pip_card("/home/demo/venv", &pip_reader("/home/demo/venv")),
        "pypi",
    );
    let r = failed(&i, 2, class::FILE_ROOT_NOT_ENROLLED);
    assert!(r.contains("/home/demo/venv"), "{r}");
    assert_eq!(needs(&i, reg()), None);
}

/// Review P132-C4: an item of another account than the one the desk reads
/// as is monitor only, whatever its health configuration.
#[test]
fn cross_account_item_monitor_only_even_version_only() {
    let c = card(&[
        (
            "installed",
            Some("template = \"dpkg_version\"\npackage = \"demo-tool\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"debian\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some("kind = \"script\"\ninstall_root = \"/srv/demo/tool\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ]);
    let mut i = input(&c);
    i.authored_by = Author::Owner;
    i.evidence.upstream = Some(upstream("github_releases", "1.1-1"));
    i.evidence.installed = Some(installed("1.0-1"));
    let mut h = pip_input("/srv/demo/venv", 1000, "update-desk")
        .evidence
        .host
        .unwrap();
    h.paths = Some(vec![
        dir("/"),
        dir("/srv"),
        owned(dir("/srv/demo"), 1000),
        owned(dir("/srv/demo/tool"), 1000),
    ]);
    i.evidence.host = Some(h.clone());
    let r = monitor_only(&i, class::ACCOUNT);
    assert!(
        r.contains("runs as demo") && r.contains("update-desk"),
        "{r}"
    );
    h.transport_account = Some("demo".into());
    i.evidence.host = Some(h.clone());
    accepted(&i);
    h.transport_account = None;
    i.evidence.host = Some(h);
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

/// A `self_update` item of `demo` at `/srv/demo/tool`, read as `demo`,
/// with the given system and user services.
/// The path facts of the tool cards' host.
fn tool_facts() -> Vec<PathFact> {
    vec![
        dir("/"),
        dir("/srv"),
        owned(dir("/srv/demo"), 1000),
        owned(dir("/srv/demo/tool"), 1000),
        owned(dir("/srv/demo/tool/bin"), 1000),
        owned(file("/srv/demo/tool/bin/tool", 1000, 0o755), 1000),
        owned(link("/srv/demo/run-tool", "tool/bin/tool"), 1000),
        owned(dir("/srv/demo/bin"), 1000),
        dir("/usr"),
        dir("/usr/bin"),
        dir("/usr/local"),
        dir("/usr/local/bin"),
        dir("/usr/sbin"),
        dir("/usr/local/sbin"),
        file("/usr/bin/other", 0, 0o755),
        file("/usr/bin/node", 0, 0o755),
        file("/usr/bin/env", 0, 0o755),
        file("/bin/sh", 0, 0o755),
        dir("/bin"),
        dir("/sbin"),
        missing("/usr/local/sbin/demo-tool"),
        missing("/usr/local/bin/demo-tool"),
        missing("/usr/sbin/demo-tool"),
        missing("/usr/bin/demo-tool"),
        missing("/sbin/demo-tool"),
        missing("/bin/demo-tool"),
        owned(link("/srv/demo/bin-tool", "/srv/demo/tool/bin/tool"), 1000),
    ]
}

fn tool_input(system: Vec<ServiceUnit>, user_demo: Vec<ServiceUnit>) -> CheckInput {
    let c = card(&[
        (
            "installed",
            Some("template = \"dpkg_version\"\npackage = \"demo-tool\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"debian\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some("kind = \"self_update\"\ninstall_root = \"/srv/demo/tool\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ]);
    let mut i = input(&c);
    i.authored_by = Author::Owner;
    i.evidence.upstream = Some(upstream("github_releases", "1.1-1"));
    i.evidence.installed = Some(installed("1.0-1"));
    let mut h = pip_input("/srv/demo/venv", 1000, "demo")
        .evidence
        .host
        .unwrap();
    h.paths = Some(tool_facts());
    let s = h.services.as_mut().unwrap();
    s[0].units = system;
    s[2].units = user_demo;
    i.evidence.host = Some(h);
    i
}

/// Review P135: membership is positive evidence. An Exec program, a path
/// argument or an interpreter's script that resolves into the
/// installation, or a working directory in it, makes the unit a member;
/// nothing is assumed from what the reader cannot evaluate.
#[test]
fn launch_evidence_resolves_paths() {
    // Unrelated: a program elsewhere.
    is(&ev(&li(&["/usr/bin/other"])), UnitReason::NoEvidence);
    // A link into the installation.
    let e = ev(&li(&["/srv/demo/run-tool"]));
    is(&e, UnitReason::ExecPath);
    assert_eq!(e.path.as_deref(), Some("/srv/demo/tool/bin/tool"));
    // `env` with the unit's PATH (which also names it).
    let mut l = li(&["/usr/bin/env", "LANG=C", "demo-tool"]);
    l.environment = vec!["PATH=/srv/demo/tool/bin:/usr/bin".into()];
    assert_eq!(ev(&l).class, UnitClass::Member);
    // `sh -c` with a relative command in the working directory.
    let mut l = li(&["/bin/sh", "-c", "exec ./tool/bin/tool --serve"]);
    l.working_directory = Some("/srv/demo".into());
    is(&ev(&l), UnitReason::ExecPath);
    // An interpreter's relative script.
    let mut l = li(&["/usr/bin/node", "../tool/bin/tool"]);
    l.working_directory = Some("/srv/demo/bin".into());
    is(&ev(&l), UnitReason::ExecPath);
    // A path argument through a link.
    is(
        &ev(&li(&["/usr/bin/other", "--run", "/srv/demo/bin-tool"])),
        UnitReason::ExecPath,
    );
    // Only the working directory.
    let mut l = li(&["/usr/bin/other"]);
    l.working_directory = Some("-/srv/demo/tool".into());
    is(&ev(&l), UnitReason::WorkingDirectory);
    // Every Exec directive counts, not only ExecStart=.
    for d in [
        "ExecCondition",
        "ExecStartPre",
        "ExecReload",
        "ExecStopPost",
    ] {
        let l = li_text(
            &["/usr/bin/other"],
            &format!("[Service]\nExecStart=/usr/bin/other\n{d}=/srv/demo/run-tool\n"),
        );
        is(&ev(&l), UnitReason::ExecPath);
    }
    // An expansion the reader cannot evaluate is no evidence (**honest
    // limit**).
    is(
        &ev(&li(&["/bin/sh", "-c", "exec $DEMO_HOME/run"])),
        UnitReason::NoEvidence,
    );
}

/// Review P135: text that names the installation, an executed script's
/// paths, and mount sources.
#[test]
fn launch_evidence_from_text_and_mounts() {
    let other = "[Service]\nExecStart=/usr/bin/other\n";
    // An environment value in the unit file names it.
    let e = ev(&li_text(
        &["/usr/bin/other"],
        &format!("{other}Environment=DATA=/srv/demo/tool/data\n"),
    ));
    is(&e, UnitReason::Mention);
    assert_eq!(e.path.as_deref(), Some("/srv/demo/tool"));
    // A longer name is another directory.
    is(
        &ev(&li_text(
            &["/usr/bin/other"],
            &format!("{other}Environment=DATA=/srv/demo/toolbox\n"),
        )),
        UnitReason::NoEvidence,
    );
    // A drop-in names it.
    let mut l = li(&["/usr/bin/other"]);
    l.drop_in_paths = vec!["/etc/systemd/system/t.service.d/x.conf".into()];
    l.files.push(read_file(
        "/etc/systemd/system/t.service.d/x.conf",
        InputKind::DropIn,
        "[Service]\nReadWritePaths=/srv/demo/tool/state\n",
    ));
    is(&ev(&l), UnitReason::Mention);
    // An environment file read names it; unreadable, it is no evidence.
    let mut l = li(&["/usr/bin/other"]);
    l.environment_files = vec![EnvFileRef {
        path: "/etc/default/t".into(),
        optional: false,
    }];
    let mut with = l.clone();
    with.files.push(read_file(
        "/etc/default/t",
        InputKind::Environment,
        "HOME_DIR=/srv/demo/tool\n",
    ));
    is(&ev(&with), UnitReason::Mention);
    let mut unreadable = l.clone();
    unreadable.files.push(InputFile {
        path: "/etc/default/t".into(),
        kind: InputKind::Environment,
        state: ReadState::Unreadable,
        text: None,
    });
    is(&ev(&unreadable), UnitReason::NoEvidence);
    // An executed `#!` script names it, or names a path that resolves
    // into it; a file that is not a script is no evidence.
    let mut facts = tool_facts();
    facts.extend([
        file("/bin/bash", 0, 0o755),
        file("/usr/local/bin/start.sh", 0, 0o755),
    ]);
    let mut l = li(&["/bin/bash", "/usr/local/bin/start.sh"]);
    let script = |text: &str| read_file("/usr/local/bin/start.sh", InputKind::Script, text);
    l.files
        .push(script("#!/bin/bash\nexec /srv/demo/tool/bin/tool \"$@\"\n"));
    is(&ev_with(&l, &facts), UnitReason::Mention);
    l.files.pop();
    l.files
        .push(script("#!/bin/bash\nexec /srv/demo/run-tool\n"));
    let e = ev_with(&l, &facts);
    is(&e, UnitReason::ScriptPath);
    assert_eq!(e.path.as_deref(), Some("/srv/demo/tool/bin/tool"));
    l.files.pop();
    l.files.push(script("exec /srv/demo/tool/bin/tool\n"));
    is(&ev_with(&l, &facts), UnitReason::NoEvidence);
    // Mount sources: a root that contains it, a bind source around it.
    let mut l = li(&["/usr/bin/other"]);
    l.mount_sources = vec!["/srv/demo".into()];
    let e = ev(&l);
    is(&e, UnitReason::MountSource);
    assert_eq!(e.path.as_deref(), Some("/srv/demo/tool"));
    is(
        &ev(&li_text(
            &["/usr/bin/other"],
            &format!("{other}BindReadOnlyPaths=-/srv:/mnt/srv:rbind\n"),
        )),
        UnitReason::MountSource,
    );
    is(
        &ev(&li_text(
            &["/usr/bin/other"],
            &format!("{other}RootDirectory=/srv/elsewhere\n"),
        )),
        UnitReason::NoEvidence,
    );
    // `/` contains everything and says nothing.
    let mut l = li_text(
        &["/usr/bin/other"],
        &format!("{other}BindReadOnlyPaths=/:/host\n"),
    );
    l.mount_sources = vec!["/".into()];
    is(&ev(&l), UnitReason::NoEvidence);
}

/// Review P135: only an unread unit file, or an Exec program, interpreter
/// script or working directory that cannot be resolved, leaves a unit
/// unresolved. An unreadable argument, environment file or other
/// directive's path is no evidence either way.
#[test]
fn launch_evidence_unresolved_only_for_launch_paths() {
    let mut facts = tool_facts();
    facts.extend([
        dir("/var"),
        dir("/var/lib"),
        PathFact {
            path: "/var/lib/private".into(),
            kind: PathKind::Unreadable,
            uid: None,
            mode: None,
            target: None,
        },
    ]);
    let unread = |l: &mut LaunchInputs, i: usize, state: ReadState| {
        l.files[i].state = state;
        l.files[i].text = None;
    };
    // Unit files.
    let mut l = li(&["/usr/bin/other"]);
    unread(&mut l, 0, ReadState::Unreadable);
    is(&ev_with(&l, &facts), UnitReason::UnitFileUnreadable);
    let mut l = li(&["/usr/bin/other"]);
    l.drop_in_paths = vec!["/etc/systemd/system/t.service.d/x.conf".into()];
    l.files.push(read_file(
        "/etc/systemd/system/t.service.d/x.conf",
        InputKind::DropIn,
        "",
    ));
    unread(&mut l, 1, ReadState::Missing);
    is(&ev_with(&l, &facts), UnitReason::UnitFileUnreadable);
    // ... unless what systemd reports already ties it.
    let mut l = li(&["/srv/demo/run-tool"]);
    unread(&mut l, 0, ReadState::Unreadable);
    is(&ev_with(&l, &facts), UnitReason::ExecPath);
    // An Exec program, an interpreter's script, a working directory.
    is(
        &ev_with(&li(&["/var/lib/private/run"]), &facts),
        UnitReason::LaunchPathUnreadable,
    );
    is(
        &ev_with(&li(&["/usr/bin/node", "/var/lib/private/app.js"]), &facts),
        UnitReason::LaunchPathUnreadable,
    );
    let mut l = li(&["/usr/bin/other"]);
    l.working_directory = Some("/var/lib/private/x".into());
    is(&ev_with(&l, &facts), UnitReason::LaunchPathUnreadable);
    // Not an argument, another directive or an environment file.
    is(
        &ev_with(
            &li(&["/usr/bin/other", "--config", "/var/lib/private/x.toml"]),
            &facts,
        ),
        UnitReason::NoEvidence,
    );
    let l = li_text(
        &["/usr/bin/other"],
        "[Service]\nExecStart=/usr/bin/other\nReadWritePaths=/var/lib/private/x\nPIDFile=/var/lib/private/x/pid\nInaccessiblePaths=/var/lib/private\n",
    );
    is(&ev_with(&l, &facts), UnitReason::NoEvidence);
    let mut l = li(&["/usr/bin/other"]);
    l.environment_files = vec![EnvFileRef {
        path: "/var/lib/private/env".into(),
        optional: false,
    }];
    l.files.push(InputFile {
        path: "/var/lib/private/env".into(),
        kind: InputKind::Environment,
        state: ReadState::Unreadable,
        text: None,
    });
    is(&ev_with(&l, &facts), UnitReason::NoEvidence);
}

/// Several `ExecStart=` lines (a `Type=oneshot` unit or not): for
/// membership every line in effect counts. A drop-in's empty assignment
/// resets only its own directive.
#[test]
fn exec_lines_accumulate() {
    for ty in ["oneshot", "simple"] {
        let l = li_text(
            &["/usr/bin/other"],
            &format!(
                "[Service]\nType={ty}\nExecStart=/usr/bin/other\nExecStart=/srv/demo/bin-tool --once\n"
            ),
        );
        is(&ev(&l), UnitReason::ExecPath);
    }
    let frag = "[Service]\nExecStartPre=/usr/bin/true\nExecStart=/srv/demo/bin-tool\n";
    let drop = "[Service]\nExecStart=\nExecStart=/usr/bin/other\n";
    assert_eq!(
        service_values(&[frag, drop], "ExecStart"),
        ["/usr/bin/other"]
    );
    assert_eq!(
        service_values(&[frag, drop], "ExecStartPre"),
        ["/usr/bin/true"]
    );
}

/// Review P135-C7: an unresolved unit makes the card monitor only, named
/// with its fixed reason and nothing read from the host.
#[test]
fn unresolved_units_named_with_codes() {
    let mut l = li(&["/usr/bin/other", "--token=hunter-violet-42"]);
    l.files[0].state = ReadState::Unreadable;
    l.files[0].text = None;
    let u = unit_with("pkg.service", "active", &l);
    let r = monitor_only(&tool_input(vec![u], vec![]), class::SERVICE_UNRESOLVED);
    assert!(
        r.contains("system:pkg.service (unit_file_unreadable)"),
        "{r}"
    );
    assert!(
        !r.contains("hunter-violet-42") && !r.contains("/usr/bin"),
        "{r}"
    );
    // No evidence derived: the facts are not available.
    let mut u = svc("pkg.service", "active", &["/usr/bin/other"]);
    u.evidence = None;
    monitor_only(&tool_input(vec![u], vec![]), class::FACTS_UNAVAILABLE);
    // A member that runs needs a health unit; an unrelated unit does not.
    monitor_only(
        &tool_input(
            vec![svc("t.service", "active", &["/srv/demo/run-tool"])],
            vec![],
        ),
        class::SERVICE_NEEDS_HEALTH,
    );
    accepted(&tool_input(
        vec![svc("o.service", "active", &["/usr/bin/other"])],
        vec![],
    ));
}

/// Review P135-C7: a stored unit holds its name, state, account and
/// evidence only; nothing of its launch inputs.
#[test]
fn stored_units_hold_evidence_only() {
    let mut l = li(&["/usr/bin/other", "--token=hunter-violet-42"]);
    l.environment = vec!["SECRET_TOKEN=zq-synthetic-7f3a".into()];
    let i = tool_input(vec![unit_with("t.service", "active", &l)], vec![]);
    let v = serde_json::to_value(&i).unwrap();
    let mut seen = 0;
    for sf in v["evidence"]["host"]["services"].as_array().unwrap() {
        for u in sf["units"].as_array().unwrap() {
            let keys: std::collections::BTreeSet<&str> =
                u.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(
                keys,
                [
                    "active_state",
                    "evidence",
                    "name",
                    "unit_file_state",
                    "user"
                ]
                .into()
            );
            let keys: std::collections::BTreeSet<&str> = u["evidence"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(keys, ["class", "path", "reason"].into());
            seen += 1;
        }
    }
    assert_eq!(seen, 1);
    let text = v.to_string();
    for secret in ["zq-synthetic-7f3a", "hunter-violet-42", "--token"] {
        assert!(!text.contains(secret), "{secret}");
    }
}

/// Review P135: what acquisition reads next, in stages, every file at the
/// path its links lead to (a merged-`/usr` host's `/lib` included).
#[test]
fn launch_needs_in_stages() {
    let dirs = vec!["/srv/demo/tool".to_owned()];
    let mut l = LaunchInputs {
        exec: vec![ExecCommand {
            path: "/usr/local/bin/start.sh".into(),
            argv: vec!["/usr/local/bin/start.sh".into()],
        }],
        fragment_path: Some("/lib/systemd/system/t.service".into()),
        environment_files: vec![EnvFileRef {
            path: "/etc/tool/*.env".into(),
            optional: true,
        }],
        ..LaunchInputs::default()
    };
    // The fragment's facts first.
    let n = launch_needs(&dirs, &l, &[]);
    assert_eq!(n.facts, ["/lib/systemd/system/t.service"]);
    assert!(n.reads.is_empty());
    // Read where `/lib` leads.
    let mut facts = vec![
        dir("/"),
        link("/lib", "usr/lib"),
        dir("/usr"),
        dir("/usr/lib"),
        dir("/usr/lib/systemd"),
        dir("/usr/lib/systemd/system"),
        file("/usr/lib/systemd/system/t.service", 0, 0o644),
    ];
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(n.reads.len(), 1);
    assert_eq!(n.reads[0].named, "/lib/systemd/system/t.service");
    assert_eq!(
        n.reads[0].at.as_deref(),
        Some("/usr/lib/systemd/system/t.service")
    );
    l.files.push(read_file(
        "/lib/systemd/system/t.service",
        InputKind::Fragment,
        "[Service]\nExecStart=/usr/local/bin/start.sh\n",
    ));
    // The glob's directory, its listing, then each match.
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(n.facts, ["/etc/tool"]);
    facts.extend([dir("/etc"), dir("/etc/tool")]);
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(
        n.lists,
        [("/etc/tool".to_owned(), Some("/etc/tool".to_owned()))]
    );
    l.listings.push((
        "/etc/tool".into(),
        Some(vec!["a.env".into(), ".hidden.env".into(), "b.conf".into()]),
    ));
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(n.facts, ["/etc/tool/a.env"]);
    facts.push(file("/etc/tool/a.env", 0, 0o644));
    let n = launch_needs(&dirs, &l, &facts);
    let named: Vec<&str> = n.reads.iter().map(|r| r.named.as_str()).collect();
    assert_eq!(named, ["/etc/tool/a.env"]);
    l.files.push(read_file(
        "/etc/tool/a.env",
        InputKind::Environment,
        "X=1\n",
    ));
    // The launch's paths, then the script outside the installation.
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(n.facts, ["/usr/local/bin/start.sh"]);
    facts.extend([
        dir("/usr/local"),
        dir("/usr/local/bin"),
        file("/usr/local/bin/start.sh", 0, 0o755),
    ]);
    let n = launch_needs(&dirs, &l, &facts);
    assert_eq!(n.reads.len(), 1);
    assert_eq!(n.reads[0].kind, InputKind::Script);
    l.files.push(read_file(
        "/usr/local/bin/start.sh",
        InputKind::Script,
        "#!/bin/sh\nexec /srv/demo/run-tool\n",
    ));
    // Then the paths the script names, outside the path limit.
    let n = launch_needs(&dirs, &l, &facts);
    assert!(n.facts.is_empty(), "{n:?}");
    assert_eq!(n.uncounted, ["/srv/demo/run-tool"]);
    facts.extend(tool_facts());
    assert!(launch_needs(&dirs, &l, &facts).is_empty());
    is(&unit_evidence(&dirs, &l, &facts), UnitReason::ScriptPath);
    // A masked unit's file, a link to `/dev/null`, reads as empty.
    let m = LaunchInputs {
        fragment_path: Some("/etc/systemd/system/m.service".into()),
        ..LaunchInputs::default()
    };
    let f = vec![
        dir("/"),
        dir("/etc"),
        dir("/etc/systemd"),
        dir("/etc/systemd/system"),
        link("/etc/systemd/system/m.service", "/dev/null"),
        dir("/dev"),
        PathFact {
            path: "/dev/null".into(),
            kind: PathKind::Other,
            uid: Some(0),
            mode: Some(0o666),
            target: None,
        },
    ];
    let n = launch_needs(&dirs, &m, &f);
    assert_eq!(
        (n.reads[0].at.clone(), n.reads[0].state),
        (None, ReadState::Read)
    );
}

/// Review P133-C3: the system manager, including units run as an account,
/// and the user managers of every enrolled account are inspected.
#[test]
fn services_inspected_in_every_required_manager() {
    // A system unit with User=demo running from demo's installation.
    let mut u = svc("demo-tool.service", "active", &["/srv/demo/tool/bin/tool"]);
    u.user = Some("demo".into());
    let r = monitor_only(&tool_input(vec![u], vec![]), class::SERVICE_NEEDS_HEALTH);
    assert!(r.contains("(system)"), "{r}");
    // A user unit of an enrolled account using a root-owned global npm
    // installation.
    let mut e = enrolment();
    e.exploration_roots = vec!["/usr/local".into()];
    let c = card(&[
        (
            "installed",
            Some(
                "template = \"file_version\"\nroot = \"/usr/local\"\npath = \"lib/node_modules/@example/cli/package.json\"\nparser = { kind = \"json_pointer\", pointer = \"/version\" }\n",
            ),
        ),
        (
            "upstream",
            Some(
                "adapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"\n",
            ),
        ),
        (
            "update",
            Some("kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ]);
    let mut i = CheckInput::new(&c, HOST, Some((3, &e)), Author::Assistant, vec![]);
    i.evidence.upstream = Some(upstream("npm_registry", "3.1.0"));
    i.evidence.installed = Some(installed("3.0.0"));
    let mut h = apt_facts();
    h.packages = None;
    h.package_units = None;
    h.units = None;
    h.listeners = None;
    h.apt_restore = None;
    h.paths = Some(vec![
        dir("/"),
        dir("/usr"),
        dir("/usr/local"),
        dir("/usr/local/lib"),
        dir("/usr/local/lib/node_modules"),
        dir("/usr/local/lib/node_modules/@example"),
        dir("/usr/local/lib/node_modules/@example/cli"),
    ]);
    h.services = scopes(vec![]);
    h.services.as_mut().unwrap()[2].units = vec![svc(
        "cli-watch.service",
        "active",
        &["/usr/local/lib/node_modules/@example/cli/bin/cli.js"],
    )];
    i.evidence.host = Some(h.clone());
    let r = monitor_only(&i, class::SERVICE_NEEDS_HEALTH);
    assert!(r.contains("user:demo"), "{r}");
    // An enrolled account's manager that cannot be inspected.
    h.services.as_mut().unwrap()[2] = ServiceFacts {
        scope: "user:demo".into(),
        inspected: false,
        units: vec![],
        complete: false,
    };
    i.evidence.host = Some(h.clone());
    let r = monitor_only(&i, class::FACTS_UNAVAILABLE);
    assert!(r.contains("user:demo"), "{r}");
    // Or one missing altogether.
    h.services.as_mut().unwrap().remove(2);
    i.evidence.host = Some(h);
    monitor_only(&i, class::FACTS_UNAVAILABLE);
}

/// Review P132-C3: the item's system services join the reboot subjects.
#[test]
fn member_service_joins_reboot_subjects() {
    // A user unit cannot reboot the host and needs no system facts.
    let mut i = tool_input(
        vec![],
        vec![svc(
            "demo-web.service",
            "inactive",
            &["/srv/demo/tool/bin/tool"],
        )],
    );
    accepted(&i);
    // A system unit of the item must be read, and is checked.
    let s = &mut i.evidence.host.as_mut().unwrap().services.as_mut().unwrap()[0];
    s.units = vec![svc(
        "demo-web.service",
        "inactive",
        &["/srv/demo/tool/bin/tool"],
    )];
    monitor_only(&i, class::FACTS_UNAVAILABLE);
    let mut w = unit("demo-web.service");
    w.failure_action = "reboot".into();
    i.evidence.host.as_mut().unwrap().units = Some(UnitFacts {
        scope: "system".into(),
        account: None,
        units: vec![w],
        complete: true,
    });
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("demo-web.service"), "{r}");
    // An apt item's member instance with an action.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    h.package_units.as_mut().unwrap()[0]
        .defines
        .push("demo-worker@.service".into());
    h.template_instances = Some(vec!["demo-worker@1.service".into()]);
    system_services(h).push(apt_svc("demo-worker@1.service", "inactive"));
    let mut w = unit("demo-worker@1.service");
    w.failure_action = "reboot".into();
    h.units.as_mut().unwrap().units.push(w);
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("demo-worker@1.service"), "{r}");
}

/// Review P132-C2: systemd's special units, under any name, are unsafe as
/// dependencies even with every action `none`.
#[test]
fn special_units_unsafe_as_dependencies() {
    let mut i = apt_input(&apt_card());
    let units = i.evidence.host.as_mut().unwrap().units.as_mut().unwrap();
    units.units[0].wants = vec!["systemd-halt.service".into()];
    units.units.push(unit("systemd-halt.service"));
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("systemd-halt.service"), "{r}");
    let mut i = apt_input(&apt_card());
    let units = i.evidence.host.as_mut().unwrap().units.as_mut().unwrap();
    units.units[0].requires.push("demo-stop.service".into());
    let mut alias = unit("demo-stop.service");
    alias.names = vec![
        "demo-stop.service".into(),
        "systemd-soft-reboot.service".into(),
    ];
    units.units.push(alias);
    let r = monitor_only(&i, class::REBOOT);
    assert!(r.contains("systemd-soft-reboot.service"), "{r}");
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .on_failure = vec!["exit.target".into()];
    monitor_only(&i, class::REBOOT);
}

/// The launch reader on its own: evidence only, nothing decided by what it
/// cannot follow.
#[test]
fn launch_names_paths() {
    let mut l = li(&[
        "/usr/bin/env",
        "-u",
        "X",
        "--chdir=/srv/app",
        "A=1",
        "run",
        "./cfg.toml",
    ]);
    l.environment = vec!["PATH=/opt/a:/opt/b".into()];
    let x = launch(&l);
    for p in ["/opt/a/run", "/opt/b/run", "/srv/app/./cfg.toml"] {
        assert!(x.loose.contains(&p.to_owned()), "{p}: {x:?}");
    }
    assert_eq!(x.strict, ["/usr/bin/env"]);
    // A separator inside quotes is part of the script.
    let x = launch(&li(&["/bin/sh", "-c", "true ; exec /srv/tool/bin/server"]));
    assert!(
        x.loose.contains(&"/srv/tool/bin/server".to_owned()),
        "{x:?}"
    );
    // env → sh -c → env.
    let x = launch(&li(&[
        "/usr/bin/env",
        "/bin/sh",
        "-c",
        "exec env PATH=/opt/x run",
    ]));
    assert!(x.loose.contains(&"/opt/x/run".to_owned()), "{x:?}");
    // A relative PATH component is skipped.
    let mut l = li(&["/usr/bin/env", "run"]);
    l.environment = vec!["PATH=bin:/usr/bin".into()];
    assert_eq!(launch(&l).loose, ["/usr/bin/run"]);
    // A bare interpreter script against the working directory: strict,
    // and read for a `#!` script.
    let mut l = li(&["/usr/bin/python3", "runner.py"]);
    l.working_directory = Some("/srv/app".into());
    let x = launch(&l);
    assert!(x.strict.contains(&"/srv/app/runner.py".to_owned()), "{x:?}");
    assert!(
        x.scripts.contains(&"/srv/app/runner.py".to_owned()),
        "{x:?}"
    );
    assert_eq!(x.wd.as_deref(), Some("/srv/app"));
    // A specifier stays as written; a continued line is one value.
    let x = launch(&li_text(
        &["/usr/bin/other"],
        "[Service]\nExecStart=/usr/bin/other %i \\\n  --flag /srv/x\n",
    ));
    assert!(x.loose.contains(&"/srv/x".to_owned()), "{x:?}");
    // `env -S` is not followed.
    let x = launch(&li(&["/usr/bin/env", "-S", "run x"]));
    assert!(x.loose.is_empty(), "{x:?}");
}

/// Review P136-C5: a mention is the installation path itself, not a part
/// of a longer path.
#[test]
fn mentions_need_both_boundaries() {
    let d = "/srv/tool";
    assert!(!names_dir("/backup/srv/tool/data", d));
    assert!(!names_dir("//srv/tool", d));
    assert!(!names_dir("/srv/toolbox", d));
    for t in [
        "X=/srv/tool/bin",
        "\"/srv/tool\"",
        "'/srv/tool/x'",
        "/srv/tool",
        "a /srv/tool:b",
    ] {
        assert!(names_dir(t, d), "{t}");
    }
}

/// Review P136-C2, C3: mount sources are judged after link resolution;
/// a shell's arguments after its `-c` script are evidence.
#[test]
fn resolved_mounts_and_shell_arguments() {
    let mut facts = tool_facts();
    facts.extend([
        dir("/opt"),
        link("/opt/root-link", "/srv"),
        link("/opt/root-all", "/"),
        link("/opt/tool-link", "/srv/demo/tool/bin/tool"),
    ]);
    let mut l = li(&["/usr/bin/other"]);
    l.mount_sources = vec!["/opt/root-link".into()];
    let e = ev_with(&l, &facts);
    is(&e, UnitReason::MountSource);
    assert_eq!(e.path.as_deref(), Some("/srv/demo/tool"));
    l.mount_sources = vec!["/opt/root-all".into()];
    is(&ev_with(&l, &facts), UnitReason::NoEvidence);
    let l = li(&["/bin/sh", "-c", "exec \"$1\"", "--", "/opt/tool-link"]);
    is(&ev_with(&l, &facts), UnitReason::ExecPath);
}

/// Review P137-C1: a shell's options end at its first operand; a `-c`
/// after the script is the script's, and the argument after it is
/// evidence. An absolute argument with spaces is one path.
#[test]
fn shell_options_and_spaced_arguments() {
    let mut facts = tool_facts();
    facts.extend([
        dir("/opt"),
        file("/opt/runner.sh", 0, 0o755),
        link("/opt/tool-link", "/srv/demo/tool/bin/tool"),
        link("/opt/my tool", "/srv/demo/tool/bin/tool"),
    ]);
    let l = li(&["/bin/sh", "/opt/runner.sh", "-c", "--data=/opt/tool-link"]);
    is(&ev_with(&l, &facts), UnitReason::ExecPath);
    let x = launch(&l);
    assert!(x.strict.contains(&"/opt/runner.sh".to_owned()), "{x:?}");
    // A combined `-ec` takes the command string; `-o` takes an option.
    let x = launch(&li(&[
        "/bin/sh",
        "-o",
        "pipefail",
        "-ec",
        "exec /opt/x/run",
    ]));
    assert!(x.loose.contains(&"/opt/x/run".to_owned()), "{x:?}");
    assert!(!x.strict.iter().any(|p| p.ends_with("pipefail")), "{x:?}");
    // The script a shell runs, whatever options come first: a strict path,
    // and read for a `#!` script; an option's argument is neither.
    let script = |argv: &[&str]| {
        let x = launch(&li(argv));
        let runner = "/opt/runner.sh".to_owned();
        assert!(x.strict.contains(&runner), "{argv:?}: {x:?}");
        assert!(x.scripts.contains(&runner), "{argv:?}: {x:?}");
        x
    };
    // After `-o pipefail`.
    let x = script(&["/bin/sh", "-o", "pipefail", "/opt/runner.sh"]);
    assert!(!x.strict.iter().any(|p| p.ends_with("pipefail")), "{x:?}");
    // After `+o`.
    let x = script(&["/bin/sh", "+o", "posix", "/opt/runner.sh"]);
    assert!(!x.strict.iter().any(|p| p.ends_with("posix")), "{x:?}");
    // After long options.
    script(&["/bin/bash", "--norc", "--login", "/opt/runner.sh"]);
    // After `--`, and a `-c` after the script is the script's.
    script(&["/bin/sh", "-e", "--", "/opt/runner.sh", "-c", "x"]);
    // After a lone `-`.
    script(&["/bin/sh", "-", "/opt/runner.sh"]);
    // `-c` then `--`: the next argument is the command string, read as a
    // script and never as a path.
    let x = launch(&li(&["/bin/sh", "-c", "--", "exec /opt/x/run"]));
    assert!(x.loose.contains(&"/opt/x/run".to_owned()), "{x:?}");
    assert!(
        !x.loose.iter().chain(&x.strict).any(|p| p.contains("exec ")),
        "{x:?}"
    );
    let l = li(&["/usr/bin/other", "/opt/my tool"]);
    is(&ev_with(&l, &facts), UnitReason::ExecPath);
}

/// Review P137-C2: a mount source counts when its walk passes through
/// the installation, even if it ends elsewhere.
#[test]
fn mount_source_through_a_link_in_the_installation() {
    let mut facts = tool_facts();
    facts.extend([
        dir("/opt"),
        link("/opt/root-link", "/srv/demo/tool/root-link"),
        link("/srv/demo/tool/root-link", "/var/lib/other-root"),
        dir("/var"),
        dir("/var/lib"),
        dir("/var/lib/other-root"),
        link("/opt/elsewhere", "/srv/demo/other-link"),
        link("/srv/demo/other-link", "/var/lib/other-root"),
    ]);
    let mut l = li(&["/usr/bin/other"]);
    l.mount_sources = vec!["/opt/root-link".into()];
    is(&ev_with(&l, &facts), UnitReason::MountSource);
    // A source passing only the installation's ancestors is not around it.
    l.mount_sources = vec!["/opt/elsewhere".into()];
    is(&ev_with(&l, &facts), UnitReason::NoEvidence);
}

/// The path walk on its own: a terminal `..`, a link to `/`, and the facts
/// it visits.
#[test]
fn walk_ends_where_the_kernel_would() {
    let facts = vec![
        dir("/"),
        dir("/srv"),
        dir("/srv/a"),
        link("/srv/a/up", ".."),
        link("/srv/root", "/"),
        dir("/opt"),
        link("/opt/l", "/srv/a"),
    ];
    let end = |p: &str| match walk(p, &facts) {
        Walk::Done { end, .. } => end.path,
        w => panic!("{p}: {w:?}"),
    };
    assert_eq!(end("/srv/a/.."), "/srv");
    assert_eq!(end("/srv/a/up"), "/srv");
    assert_eq!(end("/srv/root"), "/");
    assert_eq!(end("/srv/root/srv/a"), "/srv/a");
    match walk("/opt/l", &facts) {
        Walk::Done { visited, end } => {
            assert_eq!(end.path, "/srv/a");
            let seen: Vec<&str> = visited.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(seen, ["/", "/opt", "/opt/l", "/srv", "/srv/a"]);
        }
        w => panic!("{w:?}"),
    }
}

/// Review P136-C7: the paths that count toward the path limit, whether or
/// not their facts are known; and a glob in `/` (non-blocking).
#[test]
fn counted_paths_and_root_globs() {
    let mut l = li(&["/opt/x/run", "--data", "/opt/x/data"]);
    l.working_directory = Some("/srv/app".into());
    l.mount_sources = vec!["/srv/m".into()];
    l.environment_files = vec![EnvFileRef {
        path: "/etc/tool/*.env".into(),
        optional: true,
    }];
    l.listings = vec![("/etc/tool".into(), Some(vec!["a.env".into()]))];
    let c = counted_paths(&l);
    for p in [
        FRAGMENT,
        "/opt/x/run",
        "/srv/app",
        "/srv/m",
        "/etc/tool",
        "/etc/tool/a.env",
    ] {
        assert!(c.contains(&p.to_owned()), "{p}: {c:?}");
    }
    // An argument does not count; the same path as another unit's
    // program does, facts read or not.
    assert!(!c.contains(&"/opt/x/data".to_owned()), "{c:?}");
    assert!(counted_paths(&li(&["/opt/x/data"])).contains(&"/opt/x/data".to_owned()));
    // `/*.env` lists `/`.
    assert_eq!(glob_dir("/*.env"), Some(("/", "*.env")));
    let mut l = li(&["/usr/bin/other"]);
    l.environment_files = vec![EnvFileRef {
        path: "/*.env".into(),
        optional: true,
    }];
    let facts = tool_facts();
    let n = launch_needs(&["/srv/demo/tool".to_owned()], &l, &facts);
    assert_eq!(n.lists, [("/".to_owned(), Some("/".to_owned()))]);
    l.listings = vec![("/".into(), Some(vec!["a.env".into()]))];
    assert!(counted_paths(&l).contains(&"/a.env".to_owned()));
}

// --- containers ----------------------------------------------------------

const CONTAINER_INSTALLED: &str =
    "template = \"docker_image_digest\"\nimage = \"ghcr.io/example/app\"\n";
const CONTAINER_UPSTREAM: &str = "adapter = \"container_registry\"\nimage = \"ghcr.io/example/app\"\ntag = \"stable\"\nscheme = \"docker_digest\"\nchannel = \"stable\"\n";
const CONTAINER_UPDATE: &str =
    "kind = \"container\"\ncompose_file = \"/srv/demo/compose.yaml\"\nservices = [\"app\"]\n";

fn container_card(health: &str, installed: &str) -> String {
    card(&[
        ("installed", Some(installed)),
        ("upstream", Some(CONTAINER_UPSTREAM)),
        ("update", Some(CONTAINER_UPDATE)),
        ("health", Some(health)),
        ("backup", Some("paths = [\"/srv/demo/compose.yaml\"]\n")),
    ])
}

fn digest(n: char) -> String {
    format!("sha256:{}", n.to_string().repeat(64))
}

fn compose(image: &str, containers: usize, bindings: Vec<Binding>) -> ComposeFacts {
    ComposeFacts {
        file_root_owned: true,
        pull_never: true,
        services: vec![ComposeService {
            name: "app".into(),
            image: Some(image.into()),
            build: false,
            deploy_replicas: None,
            scale: None,
            containers: (0..containers)
                .map(|n| ContainerFact {
                    id: format!("c{n}"),
                    state: "running".into(),
                    image_id: digest('e'),
                    bindings: bindings.clone(),
                })
                .collect(),
        }],
    }
}

fn container_input(health: &str, facts: Option<ComposeFacts>) -> CheckInput {
    let mut i = input(&container_card(health, CONTAINER_INSTALLED));
    i.evidence.upstream = Some(upstream("container_registry", &digest('a')));
    i.evidence.installed = Some(installed(&digest('b')));
    let mut h = apt_facts();
    h.packages = None;
    h.package_units = None;
    h.units = None;
    h.listeners = None;
    h.apt_restore = None;
    h.compose = facts;
    i.evidence.host = Some(h);
    i
}

fn tcp(ip: &str, port: u16) -> Binding {
    Binding {
        host_ip: ip.into(),
        host_port: port,
        protocol: "tcp".into(),
    }
}

const HTTP_ONLY: &str =
    "http = { port = 8080, path = \"/healthz\", expect = { statuses = [200] } }\n";

#[test]
fn container_card_refuses_unit_and_stop_unit() {
    let i = input(&container_card(
        "unit = { name = \"demo-app.service\" }\n",
        CONTAINER_INSTALLED,
    ));
    let r = failed(&i, 1, class::FORMAT);
    assert!(
        r.contains("health.unit does not apply to a container"),
        "{r}"
    );
    let c = container_card("", CONTAINER_INSTALLED).replace(
        "paths = [\"/srv/demo/compose.yaml\"]\n",
        "paths = [\"/srv/demo/compose.yaml\"]\nstop_unit = true\n",
    );
    let r = failed(&input(&c), 1, class::FORMAT);
    assert!(r.contains("stop_unit does not apply to a container"), "{r}");
    // `http` without `unit` is a container's own form.
    let i = input(&container_card(HTTP_ONLY, CONTAINER_INSTALLED));
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
    // Every other kind still needs the unit for `http`.
    failed(
        &input(&apt_card_with("health", HTTP_ONLY)),
        1,
        class::FORMAT,
    );
}

#[test]
fn container_card_monitor_only_without_facts() {
    let i = container_input(HTTP_ONLY, None);
    let r = monitor_only(&i, class::CONTAINER_FACTS);
    assert_eq!(r, "monitor only: container facts not available");
    // Steps 1 to 6 passed.
    let res = eval(&i);
    assert!(
        res.steps[..6]
            .iter()
            .all(|s| s.outcome == StepOutcome::Pass)
    );
}

#[test]
fn container_image_must_match_update() {
    assert_eq!(image_repository("nginx"), "docker.io/library/nginx");
    assert_eq!(image_repository("nginx:1.27"), "docker.io/library/nginx");
    assert_eq!(
        image_repository("docker.io/library/nginx@sha256:abc"),
        "docker.io/library/nginx"
    );
    assert_eq!(
        image_repository("ghcr.io/example/app:2"),
        "ghcr.io/example/app"
    );
    assert_eq!(
        image_repository("registry.example:5000/app:2"),
        "registry.example:5000/app"
    );
    // From the effective configuration.
    // The reason names the card's image, not the one the host's
    // configuration gave (owner decision 53: no value read is repeated).
    let i = container_input("", Some(compose("ghcr.io/example/other:1", 1, vec![])));
    let r = failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    assert!(r.contains("another image than"), "{r}");
    assert!(!r.contains("ghcr.io/example/other"), "{r}");
    accepted(&container_input(
        "",
        Some(compose("ghcr.io/example/app:1.2", 1, vec![])),
    ));
    // Without the compose facts, the installed reader must read the image.
    let mut i = input(&container_card(
        "",
        "template = \"docker_image_digest\"\nimage = \"ghcr.io/example/other\"\n",
    ));
    i.evidence.upstream = Some(upstream("container_registry", &digest('a')));
    failed(&i, 4, class::UPSTREAM_NOT_LINKED);
}

#[test]
fn container_replica_count_from_effective_config() {
    let with = |deploy: Option<u32>, scale: Option<u32>, n: usize| {
        let mut f = compose("ghcr.io/example/app", n, vec![]);
        f.services[0].deploy_replicas = deploy;
        f.services[0].scale = scale;
        container_input("", Some(f))
    };
    accepted(&with(None, None, 1));
    monitor_only(&with(None, None, 2), class::CONTAINER);
    accepted(&with(Some(3), None, 3));
    let r = monitor_only(&with(Some(3), None, 2), class::CONTAINER);
    assert!(r.contains("expects 3"), "{r}");
    accepted(&with(None, Some(2), 2));
    // deploy.replicas wins over scale.
    accepted(&with(Some(2), Some(5), 2));
    monitor_only(&with(Some(2), Some(5), 5), class::CONTAINER);
    // A locally built image cannot be restored to the kept image.
    let mut f = compose("ghcr.io/example/app", 1, vec![]);
    f.services[0].build = true;
    monitor_only(&container_input("", Some(f)), class::CONTAINER);
}

#[test]
fn container_http_needs_tcp_binding_covering_destination() {
    let v4: std::net::IpAddr = "192.0.2.10".parse().unwrap();
    let v6: std::net::IpAddr = "2001:db8::5".parse().unwrap();
    assert!(
        !binding_covers(&tcp("127.0.0.1", 8080), 8080, v4),
        "loopback"
    );
    assert!(
        !binding_covers(
            &Binding {
                protocol: "udp".into(),
                ..tcp("0.0.0.0", 8080)
            },
            8080,
            v4
        ),
        "udp"
    );
    assert!(
        !binding_covers(&tcp("192.0.2.11", 8080), 8080, v4),
        "other address"
    );
    assert!(!binding_covers(&tcp("::", 8080), 8080, v4), "wrong family");
    assert!(
        !binding_covers(&tcp("0.0.0.0", 8080), 8080, v6),
        "wrong family"
    );
    assert!(
        !binding_covers(&tcp("0.0.0.0", 9090), 8080, v4),
        "other port"
    );
    assert!(!binding_covers(&tcp("", 8080), 8080, v4), "no address");
    assert!(binding_covers(&tcp("192.0.2.10", 8080), 8080, v4));
    assert!(binding_covers(&tcp("0.0.0.0", 8080), 8080, v4));
    assert!(binding_covers(&tcp("::", 8080), 8080, v6));
    assert!(binding_covers(&tcp("2001:db8::5", 8080), 8080, v6));
    // In the checker.
    let r = monitor_only(
        &container_input(
            HTTP_ONLY,
            Some(compose(
                "ghcr.io/example/app",
                1,
                vec![tcp("127.0.0.1", 8080)],
            )),
        ),
        class::CONTAINER,
    );
    assert!(r.contains("TCP port 8080"), "{r}");
    accepted(&container_input(
        HTTP_ONLY,
        Some(compose(
            "ghcr.io/example/app",
            1,
            vec![tcp("0.0.0.0", 8080)],
        )),
    ));
    accepted(&container_input(
        HTTP_ONLY,
        Some(compose(
            "ghcr.io/example/app",
            1,
            vec![tcp("192.0.2.10", 8080)],
        )),
    ));
}

#[test]
fn assistant_card_labels_sections_and_refuses_unknown_ones() {
    let at = Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap();
    let sections: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        r#"{"installed":{"template":"dpkg_version","package":"demo-daemon"},
            "upstream":{"adapter":"apt_candidate","package":"demo-daemon","scheme":"debian","channel":"stable"},
            "update":{"kind":"apt","packages":["demo-daemon"]},
            "health":{},"backup":{}}"#,
    )
    .unwrap();
    let ev = vec![format!("sha256:{}", "d".repeat(64))];
    let text = ud_core::checker::assistant_card(
        "demo-host-demo-daemon",
        "Demo daemon",
        HOST,
        &sections,
        None,
        &ev,
        at,
    )
    .unwrap();
    let r = ud_core::catalog::Catalog::parse_record(&text, reg()).unwrap();
    assert_eq!(r.card_version(), 2);
    for s in ["installed", "upstream", "update", "health", "backup"] {
        let p = &r.provenance[s];
        assert_eq!(p.source, ud_core::card::Source::Assistant);
        assert_eq!(p.evidence, ev);
    }
    let mut bad = sections.clone();
    bad.insert("update_plan".into(), serde_json::json!({}));
    assert!(ud_core::checker::assistant_card("demo-x", "X", HOST, &bad, None, &[], at).is_err());
    // The attempt key is the item's, whatever the record is called.
    let k1 = ud_core::checker::attempt_key(HOST, &text);
    let k2 = ud_core::checker::attempt_key(HOST, &text.replace("Demo daemon", "Other name"));
    assert_eq!(k1, k2);
    assert!(k1.starts_with("item1-sha256:"));
    assert_eq!(
        ud_core::checker::attempt_key(HOST, "not toml ["),
        "unidentified:demo-host"
    );
}

/// PLAN Task 27: step 2 refuses a backup path that is or contains the
/// home of any account on the host, enrolled or not, wherever it lies;
/// homes the record does not know refuse every backup path.
#[test]
fn backup_path_that_is_an_account_home_refused() {
    let with = |homes: Option<Vec<&str>>, paths: &str| {
        let mut e = enrolment();
        e.account_homes = homes.map(|h| h.into_iter().map(str::to_owned).collect());
        let card = apt_card_with("backup", &format!("paths = [{paths}]\n"));
        CheckInput::new(&card, HOST, Some((3, &e)), Author::Assistant, vec![])
    };
    // `other-user` is not enrolled; its home is under an exploration root,
    // outside the usual home parents.
    let homes = || Some(vec!["/home/demo", "/srv/demo/other-user"]);
    let r = failed(
        &with(homes(), "\"/srv/demo/other-user\""),
        2,
        class::BACKUP_PATH_HOME,
    );
    assert!(
        r.contains("is or contains the home directory \"/srv/demo/other-user\""),
        "{r}"
    );
    failed(&with(homes(), "\"/srv/demo\""), 2, class::BACKUP_PATH_HOME);
    // Beside the home, or beneath it, is not the home.
    for ok in ["\"/srv/demo/other-user-data\"", "\"/srv/demo/app\""] {
        assert_eq!(
            needs(&with(homes(), ok), reg()),
            Some(Need::Upstream),
            "{ok}"
        );
    }
    // Unknown homes: every backup path is refused, none is fine.
    let r = failed(&with(None, "\"/srv/demo/app\""), 2, class::BACKUP_PATH_HOME);
    assert!(r.contains("not known"), "{r}");
    assert_eq!(needs(&with(None, ""), reg()), Some(Need::Upstream));
}

/// PLAN Task 27: a user-level item of another enrolled account is read
/// as that account through its own login. Without a login that read the
/// host as the account, it stays monitor only.
#[test]
fn user_item_needs_a_login_reading_as_its_account() {
    let venv = "/srv/demo/venv";
    // Owned by `demo` (uid 1000), read as `update-desk`: monitor only.
    let i = pip_input(venv, 1000, "update-desk");
    let r = monitor_only(&i, class::ACCOUNT);
    assert!(r.contains("runs as demo"), "{r}");
    let with = |state: LoginState| {
        let mut i = pip_input(venv, 1000, "update-desk");
        i.evidence.host.as_mut().unwrap().logins = Some(vec![LoginFact {
            account: "demo".into(),
            state,
        }]);
        i
    };
    accepted(&with(LoginState::ReadsAsAccount));
    for s in [
        LoginState::Mismatch,
        LoginState::Unavailable,
        LoginState::NoLogin,
    ] {
        monitor_only(&with(s), class::ACCOUNT);
    }
    // Another account's login fact does not count for `demo`.
    let mut i = with(LoginState::ReadsAsAccount);
    i.evidence.host.as_mut().unwrap().logins.as_mut().unwrap()[0].account = "alice".into();
    monitor_only(&i, class::ACCOUNT);
}

#[test]
fn decision44_targets_never_health_units_or_dependencies() {
    for name in [
        "system-update.target",
        "storage-target-mode.target",
        "initrd.target",
    ] {
        let named = apt_card_with("health", &format!("unit = {{ name = \"{name}\" }}\n"));
        failed(&input(&named), 1, class::FORMAT);
        let mut i = apt_input(&apt_card_with(
            "health",
            "unit = { name = \"demo-boot.service\" }\n",
        ));
        let mut alias = unit("demo-boot.service");
        alias.names.push(name.into());
        i.evidence
            .host
            .as_mut()
            .unwrap()
            .units
            .as_mut()
            .unwrap()
            .units
            .push(alias);
        assert!(monitor_only(&i, class::HEALTH_UNIT).contains("never a health unit"));
        let mut i = apt_input(&apt_card());
        let units = &mut i
            .evidence
            .host
            .as_mut()
            .unwrap()
            .units
            .as_mut()
            .unwrap()
            .units;
        units[0].wants.push(name.into());
        units.push(unit(name));
        monitor_only(&i, class::REBOOT);
    }
}
#[test]
fn decision44_systemd_subjects_pass_step7() {
    let (_, mut i) = systemd_facts();
    let h = i.evidence.host.as_mut().unwrap();
    for name in [
        "system-update.target",
        "storage-target-mode.target",
        "initrd.target",
    ] {
        let mut u = unit(name);
        u.wants = vec!["systemd-reboot.service".into()];
        let path = u.fragment_path.clone().unwrap();
        h.units.as_mut().unwrap().units.push(u);
        h.package_units.as_mut().unwrap()[0]
            .defines
            .push(name.into());
        h.package_units.as_mut().unwrap()[0]
            .files
            .push(path.clone());
        h.unit_owners.as_mut().unwrap().push(PathOwner {
            path,
            packages: vec!["systemd".into()],
        });
    }
    accepted(&i);
}

// Owner decision 54: systemd's sleep units.
const SLEEP_UNITS: [&str; 9] = [
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
    "suspend-then-hibernate.target",
    "systemd-suspend.service",
    "systemd-hibernate.service",
    "systemd-hybrid-sleep.service",
    "systemd-suspend-then-hibernate.service",
];
/// What a stock sleep unit pulls in (systemd 257): each target its
/// service, each service `sleep.target`.
fn sleep_unit(name: &str) -> UnitFact {
    let mut u = unit(name);
    u.active_state = "inactive".into();
    u.requires = match name {
        "sleep.target" => vec![],
        n if n.ends_with(".target") => {
            vec![format!("systemd-{}", n.replace(".target", ".service"))]
        }
        _ => vec!["sleep.target".into()],
    };
    u
}
/// systemd's facts with the nine sleep units shipped, owned by `systemd`
/// and unmodified.
fn systemd_sleep_facts() -> CheckInput {
    let (_, mut i) = systemd_facts();
    let h = i.evidence.host.as_mut().unwrap();
    for name in SLEEP_UNITS {
        let u = sleep_unit(name);
        let path = u.fragment_path.clone().unwrap();
        h.units.as_mut().unwrap().units.push(u);
        h.package_units.as_mut().unwrap()[0]
            .defines
            .push(name.into());
        h.package_units.as_mut().unwrap()[0]
            .files
            .push(path.clone());
        h.unit_owners.as_mut().unwrap().push(PathOwner {
            path,
            packages: vec!["systemd".into()],
        });
    }
    i
}
#[test]
fn decision54_sleep_units_never_health_units_or_dependencies() {
    // The audit's card (W-M1): `systemd` with `systemd-suspend.service` as
    // its health unit, stopped for the backup. Refused at step 1.
    let (c, _) = systemd_facts();
    let c = c
        .replace("systemd-logind.service", "systemd-suspend.service")
        .replace("[backup]\n", "[backup]\nstop_unit = true\n");
    assert!(c.contains("stop_unit = true"));
    let r = failed(&input(&c), 1, class::FORMAT);
    assert!(r.contains("never a health unit"), "{r}");
    for name in SLEEP_UNITS {
        // By name: step 1 (a target is not a service unit at all).
        let named = apt_card_with("health", &format!("unit = {{ name = \"{name}\" }}\n"));
        let r = failed(&input(&named), 1, class::FORMAT);
        if name.ends_with(".service") {
            assert!(r.contains("never a health unit"), "{r}");
        }
        // By an alias: monitor only.
        let mut i = apt_input(&apt_card_with(
            "health",
            "unit = { name = \"demo-sleep.service\" }\n",
        ));
        let mut alias = unit("demo-sleep.service");
        alias.names.push(name.into());
        i.evidence
            .host
            .as_mut()
            .unwrap()
            .units
            .as_mut()
            .unwrap()
            .units
            .push(alias);
        assert!(monitor_only(&i, class::HEALTH_UNIT).contains("never a health unit"));
        // As a dependency, wanted or required: monitor only.
        for required in [false, true] {
            let mut i = apt_input(&apt_card());
            let units = &mut i
                .evidence
                .host
                .as_mut()
                .unwrap()
                .units
                .as_mut()
                .unwrap()
                .units;
            if required {
                units[0].requires.push(name.into());
            } else {
                units[0].wants.push(name.into());
            }
            units.push(sleep_unit(name));
            let r = monitor_only(&i, class::REBOOT);
            assert!(r.contains(name), "{r}");
        }
    }
}
#[test]
fn decision54_stock_sleep_units_pass_step7_for_systemd() {
    accepted(&systemd_sleep_facts());
    // One modified, or with a drop-in, loses the exemption, and a sleep
    // unit that is not exempt makes the item monitor only.
    for name in SLEEP_UNITS {
        let mut i = systemd_sleep_facts();
        let h = i.evidence.host.as_mut().unwrap();
        h.systemd_modified = Some(vec![format!("/lib/systemd/system/{name}")]);
        assert!(monitor_only(&i, class::REBOOT).contains(name));
        let mut i = systemd_sleep_facts();
        let h = i.evidence.host.as_mut().unwrap();
        let u = h
            .units
            .as_mut()
            .unwrap()
            .units
            .iter_mut()
            .find(|u| u.name == name)
            .unwrap();
        u.drop_in_paths = vec![format!("/etc/systemd/system/{name}.d/local.conf")];
        assert!(monitor_only(&i, class::REBOOT).contains(name));
    }
}

/// `u` as `systemctl show` reads a unit the administrator masked in
/// `/etc` (`systemctl mask`): `LoadState=masked`, the fragment the mask,
/// which no package owns, and nothing pulled in.
fn mask(u: &mut UnitFact) {
    u.load_state = "masked".into();
    u.active_state = "inactive".into();
    u.fragment_path = Some(format!("/etc/systemd/system/{}", u.name));
    u.success_action = "none".into();
    u.failure_action = "none".into();
    u.start_limit_action = "none".into();
    u.job_timeout_action = "none".into();
    u.requires = vec![];
    u.wants = vec![];
}
fn unit_mut<'a>(i: &'a mut CheckInput, name: &str) -> &'a mut UnitFact {
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units
        .iter_mut()
        .find(|u| u.name == name)
        .unwrap()
}
const MASKED_SLEEP: [&str; 4] = [
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
];
#[test]
fn decision54_masked_sleep_targets_pass_step7_for_systemd() {
    // The usual way to turn suspend off on a server.
    let mut i = systemd_sleep_facts();
    for name in MASKED_SLEEP {
        mask(unit_mut(&mut i, name));
    }
    accepted(&i);
    // Masked with its stock properties still reported: skipped by the
    // load state, not by what it would pull in.
    let mut i = systemd_sleep_facts();
    for name in MASKED_SLEEP {
        let u = unit_mut(&mut i, name);
        u.load_state = "masked".into();
        u.fragment_path = Some(format!("/etc/systemd/system/{name}"));
    }
    accepted(&i);
}
#[test]
fn decision54_an_etc_copy_that_is_not_a_mask_is_not_exempt() {
    for name in MASKED_SLEEP {
        // A loaded copy in /etc: not systemd's file, so judged by name.
        let mut i = systemd_sleep_facts();
        unit_mut(&mut i, name).fragment_path = Some(format!("/etc/systemd/system/{name}"));
        assert!(monitor_only(&i, class::REBOOT).contains(name));
        // Any other load state is not a mask.
        for state in ["not-found", "error", "bad-setting", "merged", "stub"] {
            let mut i = systemd_sleep_facts();
            let u = unit_mut(&mut i, name);
            mask(u);
            u.load_state = state.into();
            assert!(
                monitor_only(&i, class::REBOOT).contains(name),
                "{state} {name}"
            );
        }
    }
}
#[test]
fn decision54_masked_subject_rule_holds_for_the_listed_shutdown_units() {
    // kexec.target masked in /etc: skipped. Unmasked, it is a subject only
    // through the passive exemption (its JobTimeoutAction=reboot-force).
    let (_, mut i) = systemd_facts();
    mask(unit_mut(&mut i, "kexec.target"));
    accepted(&i);
    // reboot.target masked: asked by its own name, systemd 257 reports only
    // that name, and it would be skipped; but `systemd` also ships the alias
    // ctrl-alt-del.target, and asked by it systemd reports the masked
    // reboot.target under both names. The alias is not on the list, so the
    // skip does not apply (only the asked name counts, review P240-C1) and
    // the subject is judged: monitor only, as before decision 54.
    let (_, mut i) = systemd_facts();
    mask(unit_mut(&mut i, "reboot.target"));
    let mut through = unit_mut(&mut i, "reboot.target").clone();
    through.name = "ctrl-alt-del.target".into();
    unit_mut(&mut i, "reboot.target").names = vec!["reboot.target".into()];
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units
        .push(through);
    assert!(monitor_only(&i, class::REBOOT).contains("ctrl-alt-del.target"));
    // ctrl-alt-del.target masked alone is a unit of its own, no longer a
    // name of reboot.target.
    let (_, mut i) = systemd_facts();
    unit_mut(&mut i, "reboot.target").names = vec!["reboot.target".into()];
    let mut alias = unit("ctrl-alt-del.target");
    mask(&mut alias);
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units
        .push(alias);
    accepted(&i);
    // A masked unit is still judged by name as a dependency, and the
    // health unit is never skipped.
    let mut i = systemd_sleep_facts();
    mask(unit_mut(&mut i, "suspend.target"));
    unit_mut(&mut i, "systemd-logind.service")
        .wants
        .push("suspend.target".into());
    assert!(monitor_only(&i, class::REBOOT).contains("suspend.target"));
    let mut i = apt_input(&apt_card());
    let health = i
        .evidence
        .host
        .as_ref()
        .unwrap()
        .units
        .as_ref()
        .unwrap()
        .units[0]
        .name
        .clone();
    mask(unit_mut(&mut i, &health));
    monitor_only(&i, class::HEALTH_UNIT);
}

/// `apt_input` with a second unit the package ships, `demo.service`, beside
/// the health unit `demo-daemon.service`.
fn apt_with_second_subject(u: UnitFact) -> CheckInput {
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    let path = u.fragment_path.clone().unwrap();
    let pu = &mut h.package_units.as_mut().unwrap()[0];
    pu.defines.push(u.name.clone());
    pu.files.push(path.clone());
    let owner = h.unit_owners.as_ref().unwrap()[0].packages.clone();
    h.unit_owners.as_mut().unwrap().push(PathOwner {
        path,
        packages: owner,
    });
    h.units.as_mut().unwrap().units.push(u);
    i
}
#[test]
fn p240_forged_mask_on_an_ordinary_subject_is_ignored() {
    // Review P240-C1: the control account's output says `LoadState=masked`
    // for a package subject whose real configuration reboots the host.
    let mut demo = unit("demo.service");
    demo.failure_action = "reboot".into();
    accepted(&apt_with_second_subject(unit("demo.service")));
    let r = monitor_only(&apt_with_second_subject(demo.clone()), class::REBOOT);
    assert!(r.contains("FailureAction=reboot"), "{r}");
    demo.load_state = "masked".into();
    let r = monitor_only(&apt_with_second_subject(demo.clone()), class::REBOOT);
    assert!(r.contains("demo.service has FailureAction=reboot"), "{r}");
    // Also with the fragment moved to /etc, as a real mask reports it.
    demo.fragment_path = Some("/etc/systemd/system/demo.service".into());
    monitor_only(&apt_with_second_subject(demo.clone()), class::REBOOT);
    // A forged `Names=` (or Id) of a listed unit gains nothing either: the
    // skip reads only the name the subject is asked by.
    for listed in ["suspend.target", "systemd-suspend.service", "reboot.target"] {
        let mut d = demo.clone();
        d.names = vec![listed.into(), "demo.service".into()];
        let r = monitor_only(&apt_with_second_subject(d), class::REBOOT);
        assert!(r.contains(listed) || r.contains("FailureAction"), "{r}");
    }
}
#[test]
fn p240_masked_dependency_is_still_judged() {
    // A masked unit that is not on the list, reached as a dependency of
    // the health unit: judged by its facts as before.
    let mut i = apt_input(&apt_card());
    let units = &mut i
        .evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units;
    units[0].wants.push("demo-helper.service".into());
    let mut helper = unit("demo-helper.service");
    mask(&mut helper);
    helper.failure_action = "reboot".into();
    units.push(helper);
    let r = monitor_only(&i, class::REBOOT);
    assert!(
        r.contains("demo-helper.service has FailureAction=reboot"),
        "{r}"
    );
    // Without the action it passes, masked or not.
    let mut i = apt_input(&apt_card());
    let units = &mut i
        .evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units;
    units[0].wants.push("demo-helper.service".into());
    let mut helper = unit("demo-helper.service");
    mask(&mut helper);
    units.push(helper);
    accepted(&i);
}

// --- review P195-C3: what a checker-produced No offers on the row ---------

/// The Inventory row of a run of `i`, as the store would hold it: the
/// checker's own result, and the run's reads as observations.
fn row_of(i: &CheckInput) -> ud_core::update_row::Control {
    use ud_core::evidence::{CheckOrigin, Observation};
    use ud_core::update_row::{RowInputs, RunFacts, observations_of};
    let result = evaluate(i, reg());
    let record = ud_core::catalog::Catalog::parse_record(&i.card, reg()).unwrap();
    let m = record.machine.as_ref().unwrap();
    let at = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
    let mut seq = 10;
    let obs: Vec<Observation> = observations_of(&record.id, m, &i.evidence, at)
        .into_iter()
        .map(|o| {
            seq += 1;
            Observation {
                seq,
                check_id: 1,
                origin: CheckOrigin::CardCheck,
                catalog_rev: 1,
                probe_rev: 0,
                scope_rev: 1,
                started_seq: 1,
                started_at: at,
                obs: o,
            }
        })
        .collect();
    let on = |axis| obs.iter().find(|o| o.obs.axis == axis);
    let e = enrolment();
    // PLAN Task 33 Batch 1: as the owner's Re-check reads it, the
    // wrapper's plan, the target from a synthetic established source.
    let mut planned = i.clone();
    if let (
        Some(h),
        Some(UpstreamOutcome::Fetched {
            eligible: Some(v), ..
        }),
    ) = (
        planned.evidence.host.as_mut(),
        i.evidence.upstream.as_ref().map(|u| &u.outcome),
    ) {
        let origin: ud_core::click::AptOrigin = serde_json::from_value(serde_json::json!({
            "package": "demo-daemon",
            "version": v,
            "index": {
                "repo_uri": "copy:/srv/demo/repo/",
                "base_uri": "copy:/srv/demo/repo/dists/stable/",
                "meta_key": "main/binary-amd64/Packages",
                "sourcesentry": "/etc/apt/sources.list.d/demo.sources:1",
            },
            "packages": { "sha256": "a".repeat(64), "size": 471 },
            "stanza_sha256": "b".repeat(64),
            "signer": {
                "policy": "source_keyring",
                "keyring": [{ "path": "/usr/share/keyrings/demo.pgp", "sha256": "c".repeat(64) }],
            },
            "verified": ["9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C"],
            "release": { "date": 1, "sha256": "d".repeat(64) },
        }))
        .unwrap();
        h.apt_plan = Some(ud_core::checker::AptPlanFact {
            effect_set: Vec::new(),
            origins: vec![origin],
        });
    }
    ud_core::update_row::evaluate(&RowInputs {
        record: &record,
        in_scope: true,
        enrolment: Some((3, &e)),
        desk_machine: ud_core::identity::DeskMachine::Different,
        run: Some(RunFacts {
            state: result.verdict.state(),
            result: Some(&result),
            input: Some(&planned),
            installed: on(ud_core::evidence::Axis::Installed),
            upstream: on(ud_core::evidence::Axis::Upstream),
        }),
        approvals: &[],
        now: at + chrono::Duration::minutes(10),
        fresh: ud_core::status::Freshness::product_default(),
    })
    .control
}

/// A real checker failure of a read (an upstream read that timed out, an
/// installed reader that failed, a read never made) offers Re-check; a
/// monitor-only capability or restore failure, or a card the checker
/// refused for another reason, offers no control (DESIGN 14.1 item 2,
/// 14.3). The checker's class decides, not its text.
#[test]
fn checker_read_failures_offer_recheck_on_the_row() {
    use ud_core::update_row::Control;
    // The baseline: accepted, and the row offers Update.
    let i = apt_input(&apt_card());
    accepted(&i);
    assert!(matches!(row_of(&i), Control::Update(_)), "{:?}", row_of(&i));

    let recheck = |i: &CheckInput, step: u8, want: &str| {
        failed(i, step, want);
        match row_of(i) {
            Control::Recheck(why) => {
                assert!(why.contains("Can be updated reliably: no"), "{why}");
                assert!(why.contains("Re-check reads the evidence again."), "{why}");
            }
            other => panic!("{want}: {other:?}"),
        }
    };
    // The upstream read timed out.
    let mut i = apt_input(&apt_card());
    i.evidence.upstream.as_mut().unwrap().outcome = UpstreamOutcome::Failed {
        class: "timeout".into(),
    };
    recheck(&i, 3, class::UPSTREAM_UNREADABLE);
    // The installed reader failed.
    let mut i = apt_input(&apt_card());
    i.evidence.installed.as_mut().unwrap().outcome = InstalledOutcome::Failed {
        class: "exit_1".into(),
    };
    recheck(&i, 5, class::INSTALLED_UNREADABLE);
    // A read that was not made, and host facts that were not acquired.
    let mut i = apt_input(&apt_card());
    i.evidence.upstream = None;
    recheck(&i, 3, class::NOT_ACQUIRED);
    let mut i = apt_input(&apt_card());
    i.evidence.host.as_mut().unwrap().acquired = false;
    recheck(&i, 7, class::NOT_ACQUIRED);

    let nothing = |i: &CheckInput, needle: &str| match row_of(i) {
        Control::Nothing(why) => assert!(why.contains(needle), "{needle}: {why}"),
        other => panic!("{needle}: {other:?}"),
    };
    // Monitor only for a capability: a unit that can reboot the host.
    let mut i = apt_input(&apt_card());
    i.evidence
        .host
        .as_mut()
        .unwrap()
        .units
        .as_mut()
        .unwrap()
        .units[0]
        .failure_action = "reboot".into();
    monitor_only(&i, class::REBOOT);
    nothing(&i, "the desk has no way to perform this update");
    // Monitor only for the restore.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    let f = &mut h.apt_restore.as_mut().unwrap()[0];
    (f.in_cache, f.in_repository, f.missing_files) = (false, false, None);
    repack(h, None);
    monitor_only(&i, class::RESTORE);
    nothing(&i, "the desk has no way to undo this update");
    // Refused for something other than a read: the host is not enrolled.
    let mut i = apt_input(&apt_card());
    i.enrolment = None;
    failed(&i, 2, class::HOST_NOT_ENROLLED);
    nothing(&i, "the desk has no way to perform this update");
}

/// Review P197-C1: the checker's own results for version evidence the
/// run could not use. An installed version that does not parse under the
/// card's scheme, and an upstream value that does not, offer Re-check and
/// keep the No verdict; an upstream read whose releases all parsed with
/// none in the card's channel is a verified absence, with no control; an
/// `opaque` scheme, which never chooses a release, is the card, with no
/// control. The class and the run's structured evidence decide, not the
/// text.
#[test]
fn checker_unusable_versions_offer_recheck_on_the_row() {
    use ud_core::update_row::Control;
    let recheck = |i: &CheckInput, step: u8, want: &str| {
        failed(i, step, want);
        match row_of(i) {
            Control::Recheck(why) => {
                assert!(why.contains("Can be updated reliably: no"), "{why}");
                assert!(why.contains("Re-check reads the evidence again."), "{why}");
            }
            other => panic!("{want}: {other:?}"),
        }
    };
    let fetched = |version: Option<&str>, releases: u64, unparsed: u64| UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: UpstreamOutcome::Fetched {
            version: version.map(Into::into),
            eligible: version.map(Into::into),
            releases,
            unparsed,
        },
        ..upstream("apt_candidate", "x")
    };
    // The installed version does not parse under the card's scheme.
    let mut i = apt_input(&apt_card());
    i.evidence.installed.as_mut().unwrap().outcome = InstalledOutcome::Version {
        version: "not a version!".into(),
    };
    recheck(&i, 5, class::INSTALLED_UNPARSED);
    // An upstream release that does not parse, and none that does in the
    // channel.
    let mut i = apt_input(&apt_card());
    i.evidence.upstream = Some(fetched(None, 1, 1));
    recheck(&i, 3, class::UPSTREAM_NO_VERSION);
    // An upstream version that does not parse.
    let mut i = apt_input(&apt_card());
    i.evidence.upstream = Some(fetched(Some("not a version!"), 1, 0));
    recheck(&i, 3, class::UPSTREAM_NO_VERSION);

    let nothing = |i: &CheckInput, needle: &str| match row_of(i) {
        Control::Nothing(why) => {
            assert!(why.contains(needle), "{needle}: {why}");
            assert!(!why.contains("Re-check"), "{why}");
        }
        other => panic!("{needle}: {other:?}"),
    };
    // Every release parsed and none is in the channel: verified absence.
    for releases in [0, 2] {
        let mut i = apt_input(&apt_card());
        i.evidence.upstream = Some(fetched(None, releases, 0));
        failed(&i, 3, class::UPSTREAM_NO_VERSION);
        nothing(
            &i,
            "No release in the card's channel: nothing to update to.",
        );
    }
    // An opaque scheme never chooses a release: the card.
    let mut i = apt_input(&apt_card_with(
        "upstream",
        "adapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"opaque\"\nchannel = \"stable\"\n",
    ));
    i.evidence.upstream = Some(fetched(None, 1, 0));
    failed(&i, 3, class::UPSTREAM_NO_VERSION);
    nothing(&i, "the desk has no way to perform this update");
    // A card or method incompatibility keeps no control: a dpkg reader
    // under a scheme that is not Debian's.
    let mut i = apt_input(&apt_card_with(
        "upstream",
        "adapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"semver\"\nchannel = \"stable\"\n",
    ));
    i.evidence.installed.as_mut().unwrap().outcome = InstalledOutcome::Version {
        version: "2.4.1".into(),
    };
    i.evidence.upstream = Some(fetched(Some("2.4.2"), 1, 0));
    failed(&i, 6, class::SCHEME_UNFIT);
    nothing(&i, "the desk has no way to perform this update");
}

/// Review P197-C2: Monitoring's explanation comes from the same
/// classification as the row's control, on the checker's own results.
#[test]
fn monitoring_explanation_follows_the_row_classification() {
    use ud_core::update_row::{EVIDENCE_TEXT, NO_RELEASE_TEXT, NoKind, no_kind};
    let kind = |i: &CheckInput| {
        let result = evaluate(i, reg());
        let record = ud_core::catalog::Catalog::parse_record(&i.card, reg()).unwrap();
        let v = ud_core::reliability::of_stored(result.verdict.state(), Some(&result), false);
        no_kind(&v, record.machine.as_ref().unwrap(), Some(i))
    };
    let i = apt_input(&apt_card());
    assert_eq!(kind(&i), None);
    let mut i = apt_input(&apt_card());
    i.evidence.upstream.as_mut().unwrap().outcome = UpstreamOutcome::Failed {
        class: "timeout".into(),
    };
    assert_eq!(kind(&i), Some(NoKind::Evidence));
    assert_eq!(NoKind::Evidence.text(), EVIDENCE_TEXT);
    assert!(!EVIDENCE_TEXT.contains("no way to perform"));
    assert!(!EVIDENCE_TEXT.contains("the reason is the update method"));
    // Without the run's input, an upstream value that may not have parsed
    // is not a verified absence.
    let mut i = apt_input(&apt_card());
    i.evidence.upstream.as_mut().unwrap().outcome = UpstreamOutcome::Fetched {
        version: None,
        eligible: None,
        releases: 2,
        unparsed: 0,
    };
    assert_eq!(kind(&i), Some(NoKind::NoRelease));
    assert_eq!(NoKind::NoRelease.text(), NO_RELEASE_TEXT);
    let result = evaluate(&i, reg());
    let record = ud_core::catalog::Catalog::parse_record(&i.card, reg()).unwrap();
    let v = ud_core::reliability::of_stored(result.verdict.state(), Some(&result), false);
    assert_eq!(
        no_kind(&v, record.machine.as_ref().unwrap(), None),
        Some(NoKind::Evidence)
    );
    // A restore failure keeps Task 26's explanation.
    let mut i = apt_input(&apt_card());
    let h = i.evidence.host.as_mut().unwrap();
    let f = &mut h.apt_restore.as_mut().unwrap()[0];
    (f.in_cache, f.in_repository, f.missing_files) = (false, false, None);
    repack(h, None);
    assert_eq!(
        kind(&i),
        Some(NoKind::Desk(ud_core::reliability::NoUpdate::Undo))
    );
}

/// The upstream read a run of `card` stores when the source listed
/// `releases`: through the real eligibility selector, under the card's
/// scheme, channel and pin, exactly as the checker's acquisition records
/// it (review P199-C1).
fn selected(card: &str, releases: &[Release]) -> UpstreamRead {
    let record = ud_core::catalog::Catalog::parse_record(card, reg()).unwrap();
    let up = &record.machine.as_ref().unwrap().upstream;
    UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        outcome: UpstreamOutcome::fetched(up, releases),
        ..upstream(up.source.name(), "unused")
    }
}

/// Review P199-C1: a verified absence only from a consistent read, with
/// the read's fields from the real selector rather than constructed. A
/// channel that holds no release (prereleases on a stable channel, a
/// yanked release, nothing listed) offers no control; a pin that excludes
/// every release in the channel offers none either; a release that does
/// not parse, or two distinct digests in a container's channel, which the
/// selector reports like an absence, offer Re-check. None offers Update.
#[test]
fn absence_from_the_real_selector_by_channel_and_pin() {
    use ud_core::update_row::{Control, NoKind, no_kind};
    let kind = |i: &CheckInput| {
        let result = evaluate(i, reg());
        let record = ud_core::catalog::Catalog::parse_record(&i.card, reg()).unwrap();
        let v =
            ud_core::reliability::of_stored(result.verdict.state(), Some(&result), is_container(i));
        no_kind(&v, record.machine.as_ref().unwrap(), Some(i))
    };
    let row = |i: &CheckInput| {
        let c = row_of(i);
        assert!(!matches!(c, Control::Update(_)), "{c:?}");
        c
    };
    let fields = |r: &UpstreamRead| match &r.outcome {
        UpstreamOutcome::Fetched {
            version,
            eligible,
            releases,
            unparsed,
        } => (version.clone(), eligible.clone(), *releases, *unparsed),
        o => panic!("{o:?}"),
    };
    let pre = |v: &str| Release {
        prerelease: true,
        ..Release::new(v)
    };
    let yanked = |v: &str| Release {
        yanked: true,
        ..Release::new(v)
    };
    let card = apt_card();
    // The baseline: one stable release, accepted, and the row offers
    // Update.
    let mut i = apt_input(&card);
    i.evidence.upstream = Some(selected(&card, &[Release::new("2.4.2-1")]));
    accepted(&i);
    assert!(matches!(row_of(&i), Control::Update(_)), "{:?}", row_of(&i));

    // A real absence: nothing in the stable channel.
    for releases in [
        vec![pre("2.5.0-1"), pre("2.6.0-1")],
        vec![pre("2.5.0~rc1-1")],
        vec![yanked("2.4.2-1")],
        vec![],
    ] {
        let mut i = apt_input(&card);
        let read = selected(&card, &releases);
        assert_eq!(
            fields(&read),
            (None, None, releases.len() as u64, 0),
            "{releases:?}"
        );
        i.evidence.upstream = Some(read);
        failed(&i, 3, class::UPSTREAM_NO_VERSION);
        assert_eq!(kind(&i), Some(NoKind::NoRelease), "{releases:?}");
        match row(&i) {
            Control::Nothing(why) => assert!(
                why.contains("No release in the card's channel: nothing to update to."),
                "{why}"
            ),
            other => panic!("{releases:?}: {other:?}"),
        }
    }

    // A pin that excludes every release in the channel: the channel has a
    // version, the pin none. The check passes; the row has nothing to
    // update to.
    let pinned = apt_card_with("upstream", &format!("{APT_UPSTREAM}pin = \"<2.0\"\n"));
    let mut i = apt_input(&pinned);
    let read = selected(&pinned, &[Release::new("2.4.2-1"), pre("2.5.0-1")]);
    assert_eq!(fields(&read), (Some("2.4.2-1".into()), None, 2, 0));
    i.evidence.upstream = Some(read);
    accepted(&i);
    match row(&i) {
        Control::Nothing(why) => assert!(
            why.contains("No release in the card's channel and pin."),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }

    // A release that does not parse, and none that does in the channel.
    for releases in [
        vec![Release::new("not a version!")],
        vec![Release::new("not a version!"), pre("2.5.0-1")],
    ] {
        let mut i = apt_input(&card);
        let read = selected(&card, &releases);
        assert_eq!(fields(&read), (None, None, releases.len() as u64, 1));
        i.evidence.upstream = Some(read);
        failed(&i, 3, class::UPSTREAM_NO_VERSION);
        assert_eq!(kind(&i), Some(NoKind::Evidence), "{releases:?}");
        assert!(matches!(row(&i), Control::Recheck(_)), "{releases:?}");
    }
    // Under the pin too.
    let mut i = apt_input(&pinned);
    i.evidence.upstream = Some(selected(&pinned, &[Release::new("not a version!")]));
    failed(&i, 3, class::UPSTREAM_NO_VERSION);
    assert!(matches!(row(&i), Control::Recheck(_)));

    // Containers: the channel (`stable`) names a digest only when it holds
    // exactly one.
    let tagged = |d: char| Release {
        tags: vec!["stable".into()],
        ..Release::new(&digest(d))
    };
    let facts = || Some(compose("ghcr.io/example/app:1.2", 1, vec![]));
    let ccard = container_input("", facts()).card;
    let mut i = container_input("", facts());
    let read = selected(&ccard, &[tagged('a'), tagged('a')]);
    assert_eq!(fields(&read), (Some(digest('a')), Some(digest('a')), 2, 0));
    i.evidence.upstream = Some(read);
    accepted(&i);
    // Two distinct digests: the selector reports no version and nothing
    // unparsed, as for an absence, and the stored read cannot tell the
    // two apart. Re-check, never Update.
    for releases in [
        vec![tagged('a'), tagged('c')],
        vec![tagged('a'), tagged('c'), tagged('d')],
    ] {
        let mut i = container_input("", facts());
        let read = selected(&ccard, &releases);
        assert_eq!(fields(&read), (None, None, releases.len() as u64, 0));
        i.evidence.upstream = Some(read);
        failed(&i, 3, class::UPSTREAM_NO_VERSION);
        assert_eq!(kind(&i), Some(NoKind::Evidence), "{releases:?}");
        match row(&i) {
            Control::Recheck(why) => {
                assert!(why.contains("Re-check reads the evidence again."), "{why}")
            }
            other => panic!("{releases:?}: {other:?}"),
        }
    }
    // One digest, yanked, or nothing listed: fewer than two releases
    // cannot be ambiguous, so the absence is verified.
    for releases in [
        vec![Release {
            yanked: true,
            ..tagged('a')
        }],
        vec![],
    ] {
        let mut i = container_input("", facts());
        i.evidence.upstream = Some(selected(&ccard, &releases));
        failed(&i, 3, class::UPSTREAM_NO_VERSION);
        assert_eq!(kind(&i), Some(NoKind::NoRelease), "{releases:?}");
        assert!(matches!(row(&i), Control::Nothing(_)), "{releases:?}");
    }
}

// --- owner decision 53: an assistant card's reader is bound -------------------

/// A unique string planted in what a reader reads; it must never appear in
/// a refusal, a result or a tool reply (owner decision 53).
const MARKER: &str = "zq53-planted-marker";

const GH_UPSTREAM: &str = "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\nscheme = \"semver\"\nchannel = \"stable\"\n";
const GH_URL: &str = "https://github.com/example/tool";

/// A `kind` item of `/srv/demo/tool` read with `installed`, the upstream
/// linked through the host's evidence, as Pi would send it.
fn tool_card(kind: &str, installed: &str) -> String {
    card(&[
        ("installed", Some(installed)),
        ("upstream", Some(GH_UPSTREAM)),
        (
            "update",
            Some(&format!(
                "kind = \"{kind}\"\ninstall_root = \"/srv/demo/tool\"\n"
            )),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ])
}

fn file_reader(root: &str, path: &str, parser: &str) -> String {
    format!(
        "template = \"file_version\"\nroot = \"{root}\"\npath = \"{path}\"\nparser = {parser}\n"
    )
}

const FIRST_LINE: &str = "{ kind = \"first_line\" }";

fn assistant(card: &str) -> CheckInput {
    let e = enrolment();
    CheckInput::new(
        card,
        HOST,
        Some((3, &e)),
        Author::Assistant,
        vec![GH_URL.into()],
    )
}

/// `i` with an installed read that carries the marker, as if a reader had
/// read it: whatever step refuses, the marker is not repeated.
fn planted(mut i: CheckInput, version: &str) -> CheckInput {
    i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
    i.evidence.installed = Some(InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        program: None,
        target: "reader".into(),
        output: MARKER.into(),
        outcome: InstalledOutcome::Version {
            version: version.into(),
        },
    });
    i
}

#[track_caller]
fn no_marker(i: &CheckInput) {
    let r = eval(i);
    let text = serde_json::to_string(&r).unwrap();
    assert!(!text.contains(MARKER), "{text}");
}

/// Audit A-H2's route: a `.env` file (and another denylisted file) beneath
/// an enrolled root is refused at step 2, before anything is read, with a
/// reason that names the rule and holds no file bytes.
#[test]
fn d53_denylisted_reader_path_refused_before_reading() {
    for path in ["tool/.env", "tool/conf/.env.production", "tool/id_ed25519"] {
        let i = assistant(&tool_card(
            "self_update",
            &file_reader("/srv/demo", path, FIRST_LINE),
        ));
        assert_eq!(needs(&i, reg()), None, "{path}");
        let r = failed(&i, 2, class::READER_PATH_DENIED);
        assert!(r.contains("denylist"), "{r}");
        let i = planted(i, MARKER);
        failed(&i, 2, class::READER_PATH_DENIED);
        no_marker(&i);
    }
    // The owner's own patterns count too.
    let mut i = assistant(&tool_card(
        "self_update",
        &file_reader("/srv/demo", "tool/vault/VERSION", FIRST_LINE),
    ));
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
    i.denylist = vec!["vault".into()];
    failed(&i, 2, class::READER_PATH_DENIED);
    // A file that is not a metadata file needs the owner, whatever it is
    // called.
    let i = assistant(&tool_card(
        "self_update",
        &file_reader(
            "/srv/demo",
            "tool/config.ini",
            "{ kind = \"version_regex\", pattern = \"password=(.+)\" }",
        ),
    ));
    let r = failed(&i, 2, class::READER_FILE_NOT_METADATA);
    assert!(r.contains("needs the owner"), "{r}");
    // A metadata file whose fields exploration returns, but whose text a
    // parser could capture any token from, under a loose scheme too.
    for (path, parser) in [
        (
            "tool/HISTORY",
            "{ kind = \"version_regex\", pattern = \"token=(\\\\S+)\" }",
        ),
        ("tool/SKILL.md", FIRST_LINE),
        (
            "tool/pyproject.toml",
            "{ kind = \"version_regex\", pattern = \"key = (\\\\S+)\" }",
        ),
        (
            "tool/lib/demo_tool-1.0.dist-info/METADATA",
            "{ kind = \"version_regex\", pattern = \"Version: (\\\\S+)\" }",
        ),
        (
            "tool/VERSION",
            "{ kind = \"version_regex\", pattern = \"(\\\\S+)\" }",
        ),
    ] {
        let c = tool_card("self_update", &file_reader("/srv/demo", path, parser));
        let i = planted(assistant(&c), MARKER);
        failed(&i, 2, class::READER_FILE_NOT_METADATA);
        no_marker(&i);
    }
    // `package.json` only at `/version`.
    let i = assistant(&tool_card(
        "self_update",
        &file_reader(
            "/srv/demo",
            "tool/package.json",
            "{ kind = \"json_pointer\", pointer = \"/config/token\" }",
        ),
    ));
    failed(&i, 2, class::READER_FILE_NOT_METADATA);
    // The owner's card keeps the owner's trust.
    let mut i = assistant(&tool_card(
        "self_update",
        &file_reader("/srv/demo", "tool/config.ini", FIRST_LINE),
    ));
    i.authored_by = Author::Owner;
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
}

/// A reader outside the enrolled roots is refused before anything is read.
#[test]
fn d53_reader_outside_the_enrolled_roots_refused() {
    let i = assistant(&tool_card(
        "self_update",
        &file_reader("/home/demo", "tool/VERSION", FIRST_LINE),
    ));
    failed(&i, 2, class::FILE_ROOT_NOT_ENROLLED);
    assert_eq!(needs(&i, reg()), None);
}

/// Audit A-H3's route: `http_json_version` as an installed reader is not
/// an assistant card's, whatever the address, so nothing is fetched; every
/// address gets the same step, class and reason.
#[test]
fn d53_http_installed_reader_not_an_assistant_reader() {
    let reader = |url: &str| {
        format!("template = \"http_json_version\"\nurl = \"{url}\"\npointer = \"/version\"\n")
    };
    let mut reasons = std::collections::BTreeSet::new();
    for url in [
        "http://127.0.0.1:8080/version",
        "http://192.0.2.1/version",
        "http://[::1]:9000/version",
        "https://example.com/version",
    ] {
        let i = assistant(&tool_card("self_update", &reader(url)));
        assert_eq!(needs(&i, reg()), None, "{url}");
        reasons.insert(failed(&i, 2, class::READER_NOT_ALLOWED));
    }
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    // The owner may read a service's own endpoint.
    let mut i = assistant(&tool_card(
        "self_update",
        &reader("http://127.0.0.1:8080/version"),
    ));
    i.authored_by = Author::Owner;
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
}

/// Two different read failures give one class and one reason on an
/// assistant card (no probe), and an owner card's network reader's too;
/// an owner's file reader names its class.
#[test]
fn d53_installed_read_failures_are_uniform() {
    let fail_with = |mut i: CheckInput, why: &str| {
        i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
        i.evidence.installed = Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Desk,
            program: None,
            target: "reader".into(),
            output: MARKER.into(),
            outcome: InstalledOutcome::Failed { class: why.into() },
        });
        let r = failed(&i, 5, class::INSTALLED_UNREADABLE);
        no_marker(&i);
        r
    };
    let c = tool_card(
        "self_update",
        &file_reader("/srv/demo", "tool/VERSION", FIRST_LINE),
    );
    let a = fail_with(assistant(&c), "not_found");
    let b = fail_with(assistant(&c), "access_denied");
    assert_eq!(a, b);
    assert!(!a.contains("not_found"), "{a}");
    let mut owner = assistant(&c);
    owner.authored_by = Author::Owner;
    assert!(fail_with(owner, "access_denied").contains("access_denied"));
    let http = tool_card(
        "self_update",
        "template = \"http_json_version\"\nurl = \"http://127.0.0.1:8080/v\"\npointer = \"/version\"\n",
    );
    let with = |why: &str| {
        let mut i = assistant(&http);
        i.authored_by = Author::Owner;
        fail_with(i, why)
    };
    assert_eq!(with("connect_refused"), with("http_404"));
    // A class that is not a plain token is never repeated.
    let mut owner = assistant(&c);
    owner.authored_by = Author::Owner;
    let r = fail_with(owner, &format!("x {MARKER}"));
    assert_eq!(r, "the installed reader failed");
}

/// Step 5's parse refusal and step 4's image mismatch repeat no value the
/// host gave.
#[test]
fn d53_refusals_repeat_no_value_read() {
    let i = planted(
        assistant(&tool_card(
            "self_update",
            &file_reader("/srv/demo", "tool/VERSION", FIRST_LINE),
        )),
        MARKER,
    );
    let r = failed(&i, 5, class::INSTALLED_UNPARSED);
    assert!(r.contains("does not parse under semver"), "{r}");
    no_marker(&i);
    // An owner card's too.
    let mut i = i;
    i.authored_by = Author::Owner;
    failed(&i, 5, class::INSTALLED_UNPARSED);
    no_marker(&i);
    // Step 4: the image the host's configuration names is not said.
    let i = container_input(
        "",
        Some(compose(&format!("ghcr.io/example/{MARKER}:1"), 1, vec![])),
    );
    failed(&i, 4, class::UPSTREAM_NOT_LINKED);
    no_marker(&i);
    // A version that does not parse is not recorded as one (the row and
    // `ud_evidence_get` show what this records).
    let p = ud_core::checker::parse_card(&i, reg()).ok().unwrap();
    let mut ev = i.evidence.clone();
    ev.installed = Some(installed(MARKER));
    let obs =
        ud_core::update_row::observations_of("demo-host-demo-daemon", &p.machine, &ev, Utc::now());
    let inst = obs
        .iter()
        .find(|o| o.axis == ud_core::evidence::Axis::Installed)
        .unwrap();
    assert_eq!(inst.parsed_version, None);
    assert_eq!(inst.error_class.as_deref(), Some(class::INSTALLED_UNPARSED));
}

/// Audit A-M8: the installed reader reads the update's item.
#[test]
fn d53_installed_reader_tied_to_the_update_identity() {
    // apt: updating demo-daemon while reading another package's version,
    // for an assistant card and an owner's alike.
    for author in [Author::Assistant, Author::Owner] {
        let mut i = apt_input(&apt_card_with(
            "installed",
            "template = \"dpkg_version\"\npackage = \"demo-other\"\n",
        ));
        i.authored_by = author;
        let r = failed(&i, 4, class::INSTALLED_NOT_LINKED);
        assert!(r.contains("dpkg_version"), "{r}");
    }
    accepted(&apt_input(&apt_card()));
    let mut i = apt_input(&apt_card_with(
        "installed",
        "template = \"registry_version\"\nprogram = \"node\"\n",
    ));
    i.evidence.executable = Some(exe(safe_chain()));
    failed(&i, 4, class::INSTALLED_NOT_LINKED);

    // brew: the same formula or cask.
    let brew = |installed: &str| {
        card(&[
            ("installed", Some(installed)),
            ("upstream", Some(GH_UPSTREAM)),
            ("update", Some("kind = \"brew\"\nformula = \"demo-tool\"\n")),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let formula = |f: &str| {
        format!(
            "template = \"brew_formula_version\"\nformula = \"{f}\"\nprefix = \"/opt/homebrew\"\n"
        )
    };
    let mut i = assistant(&brew(&formula("demo-other")));
    i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
    failed(&i, 4, class::INSTALLED_NOT_LINKED);
    i.authored_by = Author::Owner;
    failed(&i, 4, class::INSTALLED_NOT_LINKED);
    let mut i = assistant(&brew(&formula("demo-tool")));
    i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
    assert_eq!(needs(&i, reg()), Some(Need::Installed));
    let mut i = assistant(&brew(
        "template = \"brew_cask_version\"\ncask = \"demo-tool\"\nprefix = \"/opt/homebrew\"\n",
    ));
    i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
    assert_eq!(needs(&i, reg()), Some(Need::Installed));

    // container: the image the upstream names, even with compose facts.
    let mut i = container_input("", Some(compose("ghcr.io/example/app:1.2", 1, vec![])));
    i.card = container_card(
        "",
        "template = \"docker_image_digest\"\nimage = \"ghcr.io/example/other\"\n",
    );
    failed(&i, 4, class::INSTALLED_NOT_LINKED);

    // script and self_update: beneath the install root.
    for kind in ["script", "self_update"] {
        let with = |installed: &str| {
            let mut i = assistant(&tool_card(kind, installed));
            i.evidence.upstream = Some(upstream("github_releases", "1.5.0"));
            i
        };
        let i = with(&file_reader("/srv/demo", "other/VERSION", FIRST_LINE));
        let r = failed(&i, 4, class::INSTALLED_NOT_LINKED);
        assert!(r.contains("/srv/demo/tool"), "{r}");
        let i = with(&file_reader("/srv/demo", "tool/VERSION", FIRST_LINE));
        assert_eq!(needs(&i, reg()), Some(Need::Installed));
        let i = with("template = \"dpkg_version\"\npackage = \"demo-tool\"\n");
        failed(&i, 4, class::INSTALLED_NOT_LINKED);
        let i = with("template = \"npm_global_version\"\npackage = \"demo-tool\"\n");
        failed(&i, 4, class::INSTALLED_NOT_LINKED);
        // A registry program: only where its path resolves into the root.
        let mut i = with("template = \"registry_version\"\nprogram = \"node\"\n");
        i.evidence.executable = Some(exe(safe_chain()));
        failed(&i, 4, class::INSTALLED_NOT_LINKED);
        let mut chain = safe_chain();
        let at = chain
            .iter()
            .position(|p| p.path == "/usr/bin/node")
            .unwrap();
        chain[at] = link("/usr/bin/node", "/srv/demo/tool/bin/node");
        chain.extend([
            dir("/srv"),
            dir("/srv/demo"),
            dir("/srv/demo/tool"),
            dir("/srv/demo/tool/bin"),
            file("/srv/demo/tool/bin/node", 0, 0o755),
        ]);
        // Review P244-C4: path facts the control account can forge are no
        // binding, so even a link into the install root is refused.
        i.evidence.executable = Some(exe(chain));
        failed(&i, 4, class::INSTALLED_NOT_LINKED);
        // The owner's card keeps the owner's choice.
        let mut i = with("template = \"dpkg_version\"\npackage = \"demo-tool\"\n");
        i.authored_by = Author::Owner;
        assert_eq!(needs(&i, reg()), Some(Need::Installed));
    }
}

/// Audit A-M9: the Homebrew, runtime-state and release-link readers read
/// beneath an enrolled root, and outside the denylist.
#[test]
fn d53_brew_runtime_and_release_readers_bound_to_the_roots() {
    let c = |installed: &str| {
        card(&[
            ("installed", Some(installed)),
            ("upstream", Some(GH_UPSTREAM)),
            (
                "update",
                Some("kind = \"self_update\"\ninstall_root = \"/opt/tool\"\n"),
            ),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let brew = |prefix: &str| {
        card(&[
            (
                "installed",
                Some(&format!(
                    "template = \"brew_formula_version\"\nformula = \"demo-tool\"\nprefix = \"{prefix}\"\n"
                )),
            ),
            ("upstream", Some(GH_UPSTREAM)),
            ("update", Some("kind = \"brew\"\nformula = \"demo-tool\"\n")),
            ("health", Some("")),
            ("backup", Some("")),
        ])
    };
    let runtime = |state: &str, versions: &str| {
        format!(
            "template = \"runtime_state_version\"\nstate_root = \"{state}\"\nstate_file = \"state.json\"\nversions_root = \"{versions}\"\nbin = \"tool\"\n"
        )
    };
    let release = |prefix: &str, manifest: &str| {
        format!(
            "template = \"release_link_version\"\nprefix = \"{prefix}\"\nplatform = \"linux-x64\"\nmanifest = \"{manifest}\"\nlauncher = \"bin/tool\"\n"
        )
    };
    let outside = [
        brew("/home/linuxbrew/.linuxbrew"),
        c(&runtime(
            "/home/demo/.local/state/tool",
            "/opt/tool/versions",
        )),
        c(&runtime("/opt/tool/state", "/home/demo/.local/share/tool")),
        c(&release("/home/demo/.tool", "manifest.json")),
    ];
    for card in &outside {
        let i = assistant(card);
        failed(&i, 2, class::READER_ROOT_NOT_ENROLLED);
        assert_eq!(needs(&i, reg()), None);
        // The owner's card is not bound to the roots.
        let mut i = i;
        i.authored_by = Author::Owner;
        assert_eq!(needs(&i, reg()), Some(Need::Upstream), "{card}");
    }
    let inside = [
        brew("/opt/homebrew"),
        c(&runtime("/opt/tool/state", "/opt/tool/versions")),
        c(&release("/opt/tool", "manifest.json")),
    ];
    for card in &inside {
        assert_eq!(
            needs(&assistant(card), reg()),
            Some(Need::Upstream),
            "{card}"
        );
    }
    // A denylisted name the card gives is refused.
    let i = assistant(&c(&release("/opt/tool", "secrets/manifest.json")));
    failed(&i, 2, class::READER_PATH_DENIED);
    // A formula's name is not a file's: Homebrew's receipts stay readable.
    let i = assistant(&card(&[
        (
            "installed",
            Some(
                "template = \"brew_formula_version\"\nformula = \"git-credential-manager\"\nprefix = \"/opt/homebrew\"\n",
            ),
        ),
        ("upstream", Some(GH_UPSTREAM)),
        (
            "update",
            Some("kind = \"brew\"\nformula = \"git-credential-manager\"\n"),
        ),
        ("health", Some("")),
        ("backup", Some("")),
    ]));
    assert_eq!(needs(&i, reg()), Some(Need::Upstream));
}

// --- review P244 ---------------------------------------------------------------

/// A digit-led hexadecimal secret: it parses as a Debian version.
const HEX_SECRET: &str = "3f9a0c71d2e4b5a69c";

/// P246-C5: the shape rule is gone (the provenance rule replaced it).
/// Ordinary versions in any form are accepted again: Homebrew's `9f`,
/// SemVer build metadata, dates, and a VERSION file's date. An assistant
/// card's file reader still cannot use `opaque`.
#[test]
fn p246_c5_ordinary_versions_are_accepted_again() {
    // A VERSION file the card names, holding a date or a hex value: the
    // checker no longer judges the value's shape; the reader yields what
    // exploration's no-consent read returns (ud-adapters tests).
    for (scheme, now, up) in [
        ("debian", "20230311", "20250419"),
        ("debian", HEX_SECRET, "4"),
        ("semver", "1.0.0+deadbeef12", "1.1.0"),
    ] {
        let c = tool_card(
            "self_update",
            &file_reader("/srv/demo", "tool/VERSION", FIRST_LINE),
        )
        .replace("scheme = \"semver\"", &format!("scheme = \"{scheme}\""));
        let mut i = planted(assistant(&c), now);
        i.evidence.upstream = Some(upstream("github_releases", up));
        let r = eval(&i);
        assert_eq!(
            r.steps[4].outcome,
            StepOutcome::Pass,
            "{now}: {:?}",
            r.steps[4]
        );
    }
    // Homebrew's `jpeg 9f`, compared as Debian.
    let brew = card(&[
        (
            "installed",
            Some(
                "template = \"brew_formula_version\"\nformula = \"jpeg\"\nprefix = \"/opt/homebrew\"\n",
            ),
        ),
        ("upstream", Some(&GH_UPSTREAM.replace("semver", "debian"))),
        ("update", Some("kind = \"brew\"\nformula = \"jpeg\"\n")),
        ("health", Some("")),
        ("backup", Some("")),
    ]);
    let mut i = assistant(&brew);
    i.evidence.upstream = Some(upstream("github_releases", "10"));
    i.evidence.installed = Some(installed("9f"));
    let r = eval(&i);
    assert_eq!(r.steps[4].outcome, StepOutcome::Pass, "{:?}", r.steps[4]);
    // An assistant card's file reader cannot use `opaque` at all.
    let c = tool_card(
        "self_update",
        &file_reader("/srv/demo", "tool/VERSION", FIRST_LINE),
    )
    .replace("scheme = \"semver\"", "scheme = \"opaque\"");
    let i = planted(assistant(&c), MARKER);
    failed(&i, 2, class::READER_SCHEME_NOT_ALLOWED);
    no_marker(&i);
}

/// P246-C2: an assistant card's value recorded under a checker before the
/// provenance rule is not shown; an owner's is, and so is one recorded
/// from the rule on.
#[test]
fn p246_c2_values_before_the_rule_are_not_shown() {
    use ud_core::checker::installed_shown;
    // Review P248: checker-12's readers had gaps the provenance rule
    // closes (a forged answer's variant, mounts, the listing bound); review
    // P252-C1: checker-13's had a final-component bind mount. Their values
    // are masked too.
    for v in [
        "checker-9",
        "checker-10",
        "checker-11",
        "checker-12",
        "checker-13",
        "",
        "nonsense",
    ] {
        assert!(!installed_shown("assistant", v), "{v}");
        assert!(installed_shown("owner", v), "{v}");
    }
    for v in [
        "checker-14",
        "checker-15",
        ud_core::checker::CHECKER_VERSION,
    ] {
        assert!(installed_shown("assistant", v), "{v}");
    }
}

/// Review P246's notes: the effective denylist's hash ignores the owner
/// patterns' order, duplicates and spelling the matcher normalises; and
/// the product redactor leaves a digest and hex build metadata unchanged,
/// so redacting every version before it is stored changes none.
#[test]
fn p246_denylist_hash_is_a_set_and_versions_survive_redaction() {
    use ud_core::denylist::effective_sha256;
    let s = |v: &[&str]| effective_sha256(&v.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>());
    assert_eq!(s(&["a", "b/c"]), s(&["B/C/", "a", "a"]));
    assert_ne!(s(&["a"]), s(&["a", "b"]));
    let clock = std::sync::Arc::new(ud_core::clock::TestClock::new(Utc::now()));
    let r = ud_core::redact::Redactor::new(clock);
    for v in [
        digest('a'),
        "1.0.0+deadbeef12".to_owned(),
        HEX_SECRET.to_owned(),
        "2024b-0+deb12u1".to_owned(),
    ] {
        assert_eq!(r.redact(&v), v);
    }
}

/// P244-C2: the pre-start decision's texts repeat no version read, now's
/// or the click's.
#[test]
fn p244_c2_pre_start_texts_repeat_no_value_read() {
    use ud_core::click::{PreStart, prestart_decision};
    use ud_core::version::Scheme;
    for (scheme, now) in [
        (Scheme::Debian, Some(MARKER)),
        (Scheme::Debian, Some("1.1-1")),
        (Scheme::Opaque, Some(MARKER)),
        (Scheme::Debian, None),
    ] {
        match prestart_decision(scheme, "1.2-1", "1.3-1", now) {
            PreStart::ChangedSinceClick(why) => {
                assert!(!why.contains(MARKER) && !why.contains("1.1-1"), "{why}");
                assert!(!why.contains("1.2-1"), "{why}");
            }
            other => panic!("{other:?}"),
        }
    }
    // The parser's own error names no value either.
    let e = ud_core::version::validate(Scheme::Semver, MARKER).unwrap_err();
    assert!(!e.to_string().contains(MARKER), "{e}");
}

/// P244-C4: an assistant `script` or `self_update` card never reads with a
/// registry program, whatever its path facts say.
#[test]
fn p244_c4_a_forged_node_link_is_no_binding() {
    let mut chain = safe_chain();
    let at = chain
        .iter()
        .position(|p| p.path == "/usr/bin/node")
        .unwrap();
    chain[at] = link("/usr/bin/node", "/opt/node/bin/node");
    chain.extend([
        dir("/opt"),
        dir("/opt/node"),
        dir("/opt/node/bin"),
        file("/opt/node/bin/node", 0, 0o755),
    ]);
    let mut i = input(&node_card());
    i.linked = vec!["https://github.com/example/node".into()];
    i.evidence.executable = Some(exe(chain));
    i.evidence.upstream = Some(upstream("github_releases", "22.1.0"));
    let r = failed(&i, 4, class::INSTALLED_NOT_LINKED);
    assert!(!r.contains("registry_version"), "{r}");
}

/// Date-versioned Debian packages (tzdata, ca-certificates): an assistant
/// apt card is accepted and its value recorded.
#[test]
fn p246_package_manager_dates_are_accepted() {
    for (now, up) in [
        ("2024b-0+deb12u1", "2025a-0+deb12u1"),
        ("20230311", "20250419"),
    ] {
        let mut i = apt_input(&apt_card());
        i.evidence.upstream = Some(upstream("apt_candidate", up));
        i.evidence.installed = Some(installed(now));
        accepted(&i);
        let p = ud_core::checker::parse_card(&i, reg()).ok().unwrap();
        let o = ud_core::update_row::observations_of("r", &p.machine, &i.evidence, Utc::now());
        let inst = o
            .iter()
            .find(|o| o.axis == ud_core::evidence::Axis::Installed)
            .unwrap();
        assert_eq!(inst.parsed_version.as_deref(), Some(now));
    }
}

/// Review P320-C6: a refresh that failed under the host's maintenance
/// fails step 3 as *refresh failed*: the cached candidate is never a fresh
/// check. A refresh that passed, or none (a read-only check), changes
/// nothing.
#[test]
fn a_failed_refresh_is_reported_and_never_a_fresh_check() {
    let mut i = apt_input(&apt_card());
    i.evidence.host.as_mut().unwrap().apt_refresh = Some(Err("E: lists locked".into()));
    let why = failed(&i, 3, class::REFRESH_FAILED);
    assert!(
        why.contains("refresh failed") && why.contains("lists locked"),
        "{why}"
    );
    i.evidence.host.as_mut().unwrap().apt_refresh = Some(Ok(()));
    assert!(eval(&i).verdict.passed(), "{:?}", eval(&i).verdict);
    i.evidence.host.as_mut().unwrap().apt_refresh = None;
    assert!(eval(&i).verdict.passed(), "{:?}", eval(&i).verdict);
}

// --- step 8 (PLAN Task 33 Batch 3; DESIGN 15.2.7) ---------------------------

/// The card's `service` check, read on step 7's unit facts, runs once: a
/// unit that is not active and running rejects the card at step 8; one
/// whose sub-state was not read leaves it monitor only.
#[test]
fn step8_rejects_failing_check() {
    let mut i = apt_input(&apt_card());
    {
        let u = unit_mut(&mut i, "demo-daemon.service");
        u.active_state = "failed".into();
        u.sub_state = Some("failed".into());
    }
    let reason = failed(&i, 8, class::CHECK_FAILS);
    assert_eq!(
        reason,
        "the unit demo-daemon.service is failed (failed), not active and running"
    );
    let r = eval(&i);
    let names: Vec<&str> = r.steps[7].checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, [check8::SERVICE, check8::HTTP]);
    assert!(!r.steps[7].checks[0].ok);
    // A unit still starting is not running either.
    let mut i = apt_input(&apt_card());
    unit_mut(&mut i, "demo-daemon.service").sub_state = Some("start".into());
    failed(&i, 8, class::CHECK_FAILS);
    // Not read: monitor only, never a failure.
    let mut i = apt_input(&apt_card());
    unit_mut(&mut i, "demo-daemon.service").sub_state = None;
    let why = monitor_only(&i, class::CHECK_UNAVAILABLE);
    assert!(why.contains("sub-state"), "{why}");
    // The wrapper's sealed status, when it was read, is the system unit's
    // answer (DESIGN 15.2.7: root's read), whatever step 7's read says.
    let mut i = apt_input(&apt_card());
    i.evidence.host.as_mut().unwrap().checks = Some(CheckFacts {
        service: Some(ud_core::checker::service_read(
            "demo-daemon.service",
            "activating",
            "auto-restart",
        )),
        ..fetched_checks()
    });
    let why = failed(&i, 8, class::CHECK_FAILS);
    assert!(why.contains("activating (auto-restart)"), "{why}");
    // Passing: accepted, with its two sub-checks.
    let r = eval(&apt_input(&apt_card()));
    assert_eq!(r.verdict, Verdict::Accepted);
    assert_eq!(r.steps[7].checks.len(), 2);
    assert!(r.steps[7].checks.iter().all(|c| c.ok));
}

/// `process { exe }`: the wrapper's `proc-read` result, once. A process
/// found passes; none fails the card; a read that found nothing (no
/// answer, or not acquired) leaves it monitor only.
#[test]
fn step8_reads_the_process_check() {
    let card = apt_card_with(
        "health",
        &format!("{APT_HEALTH}process = {{ exe = \"/usr/sbin/demo-daemon\" }}\n"),
    );
    let with = |read: Option<CheckRead>| {
        let mut i = apt_input(&card);
        i.evidence.host.as_mut().unwrap().checks = Some(CheckFacts {
            process: read,
            ..fetched_checks()
        });
        i
    };
    accepted(&with(Some(process_read("/usr/sbin/demo-daemon", &[4242]))));
    let why = failed(
        &with(Some(process_read("/usr/sbin/demo-daemon", &[]))),
        8,
        class::CHECK_FAILS,
    );
    assert_eq!(why, "no process of the host runs /usr/sbin/demo-daemon");
    monitor_only(&with(None), class::CHECK_UNAVAILABLE);
    monitor_only(
        &with(Some(CheckRead::Unavailable {
            reason: "the wrapper's process read: no answer".into(),
        })),
        class::CHECK_UNAVAILABLE,
    );
    // Every check listed, in order: the service, the process, then `http`.
    let r = eval(&with(Some(CheckRead::Pass)));
    let names: Vec<&str> = r.steps[7].checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, [check8::SERVICE, check8::PROCESS, check8::HTTP]);
    // A failing service and a failing process: the first failure names it.
    let mut i = with(Some(process_read("/usr/sbin/demo-daemon", &[])));
    unit_mut(&mut i, "demo-daemon.service").sub_state = Some("dead".into());
    let why = failed(&i, 8, class::CHECK_FAILS);
    assert!(why.contains("demo-daemon.service"), "{why}");
    // An apt item has no install root to name.
    let card = apt_card_with(
        "health",
        &format!("{APT_HEALTH}process = {{ install_root = true }}\n"),
    );
    failed(&apt_input(&card), 1, class::FORMAT);
}

/// DESIGN 15.2.7: the `http` check is the desk's one fetch, and a
/// container item's *compose* check the wrapper's one `compose-status`
/// read, both judged at step 8: a failing one rejects the card, one not
/// read leaves it monitor only.
#[test]
fn step8_reads_the_http_and_compose_checks() {
    let fail = || CheckRead::Fail {
        reason: "the health URL answered 503, not one of [200]".into(),
    };
    let with = |i: &mut CheckInput, http: Option<CheckRead>, compose: Option<CheckRead>| {
        i.evidence.host.as_mut().unwrap().checks = Some(CheckFacts {
            http,
            compose,
            ..CheckFacts::default()
        });
    };
    let mut i = apt_input(&apt_card());
    with(&mut i, Some(fail()), None);
    let why = failed(&i, 8, class::CHECK_FAILS);
    assert!(why.contains("answered 503"), "{why}");
    with(&mut i, None, None);
    let why = monitor_only(&i, class::CHECK_UNAVAILABLE);
    assert!(why.contains("the http check was not read"), "{why}");
    let mut i = container_input("", Some(compose("ghcr.io/example/app:1.2", 1, vec![])));
    accepted(&i);
    with(
        &mut i,
        None,
        Some(CheckRead::Fail {
            reason: "the container 0123456789ab of the service web is exited, not running".into(),
        }),
    );
    let why = failed(&i, 8, class::CHECK_FAILS);
    assert!(why.contains("not running"), "{why}");
    with(&mut i, None, None);
    let why = monitor_only(&i, class::CHECK_UNAVAILABLE);
    assert!(why.contains("the compose check was not read"), "{why}");
    let r = eval(&container_input(
        HTTP_ONLY,
        Some(compose(
            "ghcr.io/example/app:1.2",
            1,
            vec![tcp("0.0.0.0", 8080)],
        )),
    ));
    let names: Vec<&str> = r.steps[7].checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, [check8::HTTP, check8::COMPOSE], "{r:?}");
}

/// `command { argv }` parses, and is parked: the card is *Needs your
/// approval* (monitor only), and nothing of it is read or run, until a run
/// of exactly its argv under an approval is judged. An apt item may not
/// have one (it would run as root).
#[test]
fn command_check_parked_unrun() {
    let venv = "/srv/demo/venv";
    let mut i = pip_input(venv, 1000, "demo");
    i.card = pip_card(venv, &pip_reader(venv)).replace(
        "[health]\n",
        "[health]\ncommand = { argv = [\"/srv/demo/venv/bin/demo-tool\", \"--check\"] }\n",
    );
    assert!(i.card.contains("command = "), "{}", i.card);
    let why = monitor_only(&i, class::NEEDS_APPROVAL);
    assert!(why.contains("Needs your approval"), "{why}");
    let r = eval(&i);
    assert_eq!(r.steps[7].checks.len(), 1);
    assert_eq!(r.steps[7].checks[0].name, check8::COMMAND);
    // Nothing more is needed: the command is never acquired.
    assert_eq!(needs(&i, reg()), None);
    // An input stored before the command fact existed has no `command`
    // fact and reads back to the same parked answer: the fact alone needs
    // no new checker version (the rule on `CHECKER_VERSION`).
    let stored = serde_json::to_value(&i).unwrap();
    assert!(
        stored["evidence"]["host"]["checks"]
            .get("command")
            .is_none(),
        "{stored}"
    );
    let back: ud_core::checker::CheckInput = serde_json::from_value(stored).unwrap();
    assert_eq!(eval(&back), r);
    // DESIGN 15.2.3: once approved, its one run is judged. A run of
    // another argv is not this card's: still *Needs your approval*.
    let ran = |argv: &[&str], read: CheckRead| {
        let mut j = i.clone();
        j.evidence.host.as_mut().unwrap().checks = Some(ud_core::checker::CheckFacts {
            command: Some(ud_core::checker::CommandFact {
                argv: argv.iter().map(|a| (*a).to_owned()).collect(),
                approval_id: 1,
                read,
            }),
            ..Default::default()
        });
        j
    };
    let argv = ["/srv/demo/venv/bin/demo-tool", "--check"];
    let passed = eval(&ran(&argv, CheckRead::Pass));
    assert!(passed.steps[7].checks[0].ok, "{:?}", passed.steps[7]);
    assert!(
        !matches!(passed.verdict, Verdict::Failed { step: 8, .. }),
        "{:?}",
        passed.verdict
    );
    let why = failed(
        &ran(&argv, ud_core::checker::command_read(Ok(Some(3)))),
        8,
        class::CHECK_FAILS,
    );
    assert!(why.contains("exited with status 3"), "{why}");
    monitor_only(
        &ran(&["/srv/demo/venv/bin/demo-tool"], CheckRead::Pass),
        class::NEEDS_APPROVAL,
    );
    // An apt item: refused at step 1.
    let card = apt_card_with(
        "health",
        &format!("{APT_HEALTH}command = {{ argv = [\"/usr/bin/demo-check\"] }}\n"),
    );
    failed(&apt_input(&card), 1, class::FORMAT);
    // Relative argv[0]: refused at step 1.
    let mut i = pip_input(venv, 1000, "demo");
    i.card = pip_card(venv, &pip_reader(venv)).replace(
        "[health]\n",
        "[health]\ncommand = { argv = [\"demo-tool\"] }\n",
    );
    failed(&i, 1, class::FORMAT);
}
