//! proc: a recording fake `ssh` first on PATH. No real SSH connection.

#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ud_adapters::ssh_compat::{SshCompatError, ssh_compat_check};
use ud_adapters::transport::{
    FixedEnv, SshTransport, Transport, TransportError, remote_command, ssh_argv,
};
use ud_core::hosts::{HostName, HostSpec, Transport as HostTransport};

/// Writes an executable without this process ever holding a write handle to
/// it: a concurrently forked test child could otherwise inherit that handle
/// and make exec fail with ETXTBSY.
fn write_executable(path: &Path, content: &str) {
    let src = path.with_extension("src");
    fs::write(&src, content).unwrap();
    let _ = fs::remove_file(path);
    let ok = std::process::Command::new("/bin/cp")
        .arg(&src)
        .arg(path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake ssh that records its argv (one argument per line) and then runs
/// `body`. Every call is recorded, `ssh -G` included.
fn raw_fake_ssh(dir: &Path, body: &str) -> PathBuf {
    let p = dir.join("ssh");
    let log = dir.join("ssh.log");
    write_executable(
        &p,
        &format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n{body}\n",
            log.display()
        ),
    );
    p
}

/// A fake ssh that passes the compatibility check (`-G` prints a complete
/// configuration and is not recorded) and otherwise records and runs `body`.
fn fake_ssh(dir: &Path, body: &str) -> PathBuf {
    let p = dir.join("ssh");
    let log = dir.join("ssh.log");
    write_executable(
        &p,
        &format!(
            "#!/bin/sh\nif [ \"$3\" = \"-G\" ]; then\n{g}\nexit 0\nfi\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n{body}\n",
            log.display(),
            g = g_answer(GOOD_G)
        ),
    );
    p
}

fn logged(dir: &Path) -> Option<Vec<String>> {
    fs::read_to_string(dir.join("ssh.log"))
        .ok()
        .map(|s| s.lines().map(str::to_owned).collect())
}

fn remote(identity: Option<&str>) -> HostSpec {
    HostSpec::ssh(
        "demo-remote",
        "Demo remote",
        "deploy",
        "demo-remote.example",
        Some(2222),
        identity,
    )
    .unwrap()
}

fn transport(dir: &Path) -> SshTransport {
    let env = FixedEnv {
        path: format!("{}:/usr/bin:/bin", dir.display()),
        lang: "C.UTF-8".into(),
        home: Some(dir.to_string_lossy().into_owned()),
    };
    SshTransport::find(&env, dir.join("known_hosts")).expect("compatible fake ssh")
}

#[tokio::test]
async fn ssh_argv_exact() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fake_ssh(dir.path(), "echo remote-ok");
    let t = transport(dir.path());
    let out = t
        .run(
            &remote(Some("/srv/update-desk/ssh/demo-remote_ed25519")),
            &["node".into(), "--version".into()],
            &FixedEnv::standard(None),
            4096,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(out.stdout.trim(), "remote-ok");
    let kh = dir.path().join("known_hosts");
    let expected: Vec<String> = [
        "-F",
        "none",
        "-p",
        "2222",
        "-o",
        "IdentityFile=/srv/update-desk/ssh/demo-remote_ed25519",
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "IdentityAgent=none",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        &format!("UserKnownHostsFile={}", kh.display()),
        "-o",
        "GlobalKnownHostsFile=none",
        "-o",
        "ProxyCommand=none",
        "-o",
        "ProxyJump=none",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "ConnectTimeout=8",
        "-l",
        "deploy",
        "--",
        "demo-remote.example",
        "cd / && env -i 'PATH=/usr/local/bin:/usr/bin:/bin' 'LANG=C.UTF-8' HOME=\"$HOME\" 'node' '--version'",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(logged(dir.path()).unwrap(), expected);
    // The pure builder agrees with what was spawned.
    let built = ssh_argv(
        &remote(Some("/srv/update-desk/ssh/demo-remote_ed25519")),
        &kh,
        &remote_command(
            &FixedEnv::standard(None),
            &["node".into(), "--version".into()],
        ),
    )
    .unwrap();
    assert_eq!(built, expected);
}

#[test]
fn ssh_argv_omits_identity_when_unset() {
    let a = ssh_argv(&remote(None), Path::new("/kh"), "true").unwrap();
    assert!(!a.iter().any(|x| x == "-i"));
    assert!(!a.iter().any(|x| x.starts_with("IdentityFile")));
}

/// Review P206-C2: an explicit identity is passed as `-o IdentityFile=`,
/// never `-i` (which `ssh` drops when the file is missing, then falling
/// back to its default identities), with `-F none`, `IdentitiesOnly=yes`
/// and `IdentityAgent=none`, so only that key can be offered. A path the
/// configuration parser would split, unquote or expand is refused before
/// anything is spawned.
#[test]
fn explicit_identity_cannot_fall_back_to_a_default_one() {
    let a = ssh_argv(
        &remote(Some("/srv/update-desk/ssh/demo_ed25519")),
        Path::new("/kh"),
        "true",
    )
    .unwrap();
    assert!(!a.iter().any(|x| x == "-i"), "{a:?}");
    let opts: Vec<&str> = a
        .windows(2)
        .filter(|w| w[0] == "-o")
        .map(|w| w[1].as_str())
        .collect();
    assert_eq!(
        opts.iter()
            .filter(|o| o.starts_with("IdentityFile="))
            .collect::<Vec<_>>(),
        [&"IdentityFile=/srv/update-desk/ssh/demo_ed25519"]
    );
    for o in ["IdentitiesOnly=yes", "IdentityAgent=none"] {
        assert!(opts.contains(&o), "{o}");
    }
    assert_eq!(&a[..2], ["-F", "none"]);
    for bad in [
        "/srv/update desk/key",
        "/srv/update-desk/key\"x",
        "/srv/update-desk/it's",
        "/srv/update-desk/a\\b",
        "/srv/update-desk/%u",
        "/srv/update-desk/${HOME}",
        "/srv/update-desk/tab\tkey",
    ] {
        let h = HostSpec {
            id: "demo-x".into(),
            name: "x".into(),
            transport: HostTransport::Ssh {
                user: "deploy".into(),
                host: HostName::Dns("demo.example".into()),
                port: 22,
                identity: Some(PathBuf::from(bad)),
            },
            accounts: Vec::new(),
        };
        assert!(
            matches!(
                ssh_argv(&h, Path::new("/kh"), "true"),
                Err(TransportError::Refused(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn ssh_quotes_each_remote_argument() {
    let cmd = remote_command(
        &FixedEnv::standard(None),
        &["echo".into(), "a b;rm".into(), "it's".into(), "$(x)".into()],
    );
    assert!(cmd.ends_with("'echo' 'a b;rm' 'it'\\''s' '$(x)'"), "{cmd}");
}

#[tokio::test]
async fn ssh_refuses_dash_host_before_spawn() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fake_ssh(dir.path(), "echo should-not-run");
    let t = transport(dir.path());
    // Validating constructors refuse it …
    assert!(HostSpec::ssh("demo-x", "x", "deploy", "-oProxyCommand=x", None, None).is_err());
    // … and a hand-built spec is refused again before spawning.
    for (user, host) in [
        ("deploy", HostName::Dns("-oProxyCommand=x".into())),
        ("-oProxyCommand=x", HostName::Dns("demo.example".into())),
    ] {
        let h = HostSpec {
            id: "demo-x".into(),
            name: "x".into(),
            transport: HostTransport::Ssh {
                user: user.into(),
                host,
                port: 22,
                identity: None,
            },
            accounts: Vec::new(),
        };
        let err = t
            .run(
                &h,
                &["true".into()],
                &FixedEnv::standard(None),
                1024,
                Duration::from_secs(2),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, TransportError::Refused(_)), "{err:?}");
    }
    assert!(logged(dir.path()).is_none(), "fake ssh was spawned");
}

#[tokio::test]
async fn ssh_exit_255_is_classified() {
    for (stderr, want) in [
        (
            "ssh: connect to host demo-remote.example port 2222: Connection refused",
            "connect",
        ),
        ("Host key verification failed.", "host_key"),
        (
            "deploy@demo-remote.example: Permission denied (publickey).",
            "auth",
        ),
    ] {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        fake_ssh(dir.path(), &format!("echo '{stderr}' >&2\nexit 255"));
        let err = transport(dir.path())
            .run(
                &remote(None),
                &["true".into()],
                &FixedEnv::standard(None),
                1024,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        let got = match err {
            TransportError::Connect(_) => "connect",
            TransportError::HostKey => "host_key",
            TransportError::AuthDenied => "auth",
            other => panic!("{other:?}"),
        };
        assert_eq!(got, want, "{stderr}");
    }
}

/// `ssh -G` output from OpenSSH 10.0 for the DESIGN 3.1 options.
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

const GOOD_G: &str = "user probe
hostname probe.invalid
port 22
batchmode yes
controlmaster false
clearallforwardings yes
identitiesonly yes
permitlocalcommand no
stricthostkeychecking true
identityagent none
globalknownhostsfile none
userknownhostsfile /nonexistent/update-desk-compat/known_hosts
forwardagent no
connecttimeout 8
identityfile /nonexistent/update-desk-compat/identity
";

#[test]
fn ssh_compat_accepts_complete_output() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let ssh = raw_fake_ssh(dir.path(), &g_answer(GOOD_G));
    // Three evaluations: the plain argv (17 options), the run's master
    // (20) and a run's command (17).
    assert_eq!(ssh_compat_check(&ssh).unwrap().options_checked, 54);
    // The last, a run's command: over the probe socket, no master.
    let argv = logged(dir.path()).unwrap();
    assert!(argv.contains(&"ControlMaster=no".to_owned()), "{argv:?}");
    assert!(
        argv.contains(&"ControlPath=/nonexistent/update-desk-compat/m-probe".to_owned()),
        "{argv:?}"
    );
    assert_eq!(&argv[..3], ["-F", "none", "-G"]);
    assert_eq!(argv[argv.len() - 2..], ["--", "probe.invalid"]);
}

#[test]
fn ssh_compat_detects_missing_option() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let without = GOOD_G.replace("identityagent none\n", "");
    let ssh = raw_fake_ssh(dir.path(), &g_answer(&without));
    match ssh_compat_check(&ssh) {
        Err(SshCompatError::Option { option, .. }) => assert_eq!(option, "identityagent"),
        other => panic!("{other:?}"),
    }
    // A client that would offer its default identities beside an explicit
    // one (review P206-C2).
    let defaults = format!("{GOOD_G}identityfile ~/.ssh/id_ed25519\n");
    let ssh = raw_fake_ssh(dir.path(), &g_answer(&defaults));
    match ssh_compat_check(&ssh) {
        Err(SshCompatError::Option { option, .. }) => assert_eq!(option, "identityfile"),
        other => panic!("{other:?}"),
    }
    // P329's ruling (a): the run's master and its commands are checked too.
    // A client that drops the master's keepalive, or that would not use the
    // run's socket for a command, fails the check.
    let no_keepalive = g_answer(GOOD_G).replace("ServerAliveInterval=*|", "");
    let ssh = raw_fake_ssh(dir.path(), &no_keepalive);
    match ssh_compat_check(&ssh) {
        Err(SshCompatError::Option { option, .. }) => {
            assert_eq!(option, "serveraliveinterval (the run's master)")
        }
        other => panic!("{other:?}"),
    }
    let no_path = g_answer(GOOD_G).replace("ControlPath=*) cp=", "ControlPath=*) nocp=");
    let ssh = raw_fake_ssh(dir.path(), &no_path);
    match ssh_compat_check(&ssh) {
        Err(SshCompatError::Option { option, .. }) => {
            assert_eq!(option, "controlpath (the run's master)")
        }
        other => panic!("{other:?}"),
    }
    // A wrong value is as bad as a missing one.
    let wrong = GOOD_G.replace("batchmode yes", "batchmode no");
    let ssh = raw_fake_ssh(dir.path(), &g_answer(&wrong));
    assert!(ssh_compat_check(&ssh).is_err());
    // An option the client does not know fails the whole check.
    let ssh = raw_fake_ssh(
        dir.path(),
        "echo 'command-line: line 0: Bad configuration option: identityagent' >&2\nexit 255",
    );
    assert!(matches!(
        ssh_compat_check(&ssh),
        Err(SshCompatError::Rejected(_))
    ));
}

/// Owner decision 56: without `/usr/bin/ssh` this test **fails**, unless its
/// skip variable (`skip::SSH`) is exactly `1`; then it writes the shared
/// `SKIPPED` line and returns.
#[test]
fn ssh_compat_accepts_installed_openssh_if_present() {
    // `ssh -G` evaluates configuration only; it does not connect.
    let ssh = Path::new("/usr/bin/ssh");
    if !ssh.exists() {
        skip::or_fail(
            skip::SSH,
            "the whole test",
            "/usr/bin/ssh (OpenSSH) is not installed",
        );
        return;
    }
    ssh_compat_check(ssh).unwrap();
}

// --- Astra M1-A finding 5: the compatibility check is enforced ---

#[tokio::test]
async fn incompatible_ssh_yields_no_transport() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    // Passes nothing at -G (option unknown) but would happily "connect".
    raw_fake_ssh(
        dir.path(),
        "case \"$3\" in -G) echo 'Bad configuration option: identityagent' >&2; exit 255;; esac\necho remote-ok",
    );
    let env = FixedEnv {
        path: format!("{}:/usr/bin:/bin", dir.path().display()),
        lang: "C.UTF-8".into(),
        home: None,
    };
    assert!(matches!(
        SshTransport::find(&env, dir.path().join("known_hosts")),
        Err(SshCompatError::Rejected(_))
    ));
    // The only call was the -G evaluation.
    assert!(logged(dir.path()).unwrap().contains(&"-G".to_string()));
}

#[test]
fn missing_ssh_yields_no_transport() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let env = FixedEnv {
        path: dir.path().to_string_lossy().into_owned(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    assert!(matches!(
        SshTransport::find(&env, dir.path().join("known_hosts")),
        Err(SshCompatError::Spawn(_))
    ));
}

// --- M1-A2 Important 2: the checked executable is the one that runs ---

#[test]
fn checked_requires_an_absolute_executable() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    for bad in ["ssh", "./ssh", "bin/ssh"] {
        assert!(
            matches!(
                SshTransport::checked(bad.into(), dir.path().join("kh"), FixedEnv::standard(None)),
                Err(SshCompatError::NotAbsolute(_))
            ),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn find_runs_the_same_executable_it_checked() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let first = dir.path().join("a");
    let second = dir.path().join("b");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    fake_ssh(&first, "echo from-first");
    fake_ssh(&second, "echo from-second");
    let env = FixedEnv {
        path: format!("{}:{}", first.display(), second.display()),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let t = SshTransport::find(&env, dir.path().join("kh")).unwrap();
    assert_eq!(t.program(), first.join("ssh"));
    let out = t
        .run(
            &remote(None),
            &["true".into()],
            &FixedEnv::standard(None),
            1024,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(out.stdout.trim(), "from-first");
}

// --- Astra M1-B finding 6 and minor 1: known_hosts maintenance ----------------

#[test]
fn concurrent_known_hosts_installs_keep_every_entry() {
    use ud_adapters::enroll::{install_host_keys, parse_known_hosts};
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let kh = std::sync::Arc::new(dir.path().join("ssh/known_hosts"));
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8g";
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let (kh, b) = (kh.clone(), barrier.clone());
            std::thread::spawn(move || {
                let host = format!("host{i}.example");
                let keys = parse_known_hosts(&format!("{host} {key}\n"), &host);
                b.wait();
                install_host_keys(&kh, &host, &keys).unwrap();
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let text = fs::read_to_string(&*kh).unwrap();
    for i in 0..16 {
        assert!(
            text.contains(&format!("host{i}.example ")),
            "host{i} lost:\n{text}"
        );
    }
    let leftovers: Vec<_> = fs::read_dir(dir.path().join("ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
}

#[test]
fn removing_a_host_keeps_its_aliases() {
    use ud_adapters::enroll::remove_host_keys;
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let kh = dir.path().join("known_hosts");
    fs::write(
        &kh,
        "one.example,two.example ssh-ed25519 AAAA\nthree.example ssh-ed25519 BBBB\n",
    )
    .unwrap();
    remove_host_keys(&kh, "one.example").unwrap();
    let text = fs::read_to_string(&kh).unwrap();
    assert_eq!(
        text,
        "two.example ssh-ed25519 AAAA\nthree.example ssh-ed25519 BBBB\n"
    );
    remove_host_keys(&kh, "two.example").unwrap();
    assert_eq!(
        fs::read_to_string(&kh).unwrap(),
        "three.example ssh-ed25519 BBBB\n"
    );
}

/// A fake `ssh` for the multiplexed transport: every call's argv appended
/// to `calls.log` (one line each). A master (`-N`) appends its
/// `ControlPath` to `masters.log`, writes its pid beside the socket and
/// stays in the foreground (as the real master now does) until `-O exit`
/// on that socket ends it; `master_exit` makes it exit at once with that
/// status. A command fails to attach (the marker on standard error, exit
/// 255, as `ssh` running the client's proxy) while `attach_fails` exists,
/// once per line in it. The test's [`Masters`] binds each socket, as a
/// master would.
fn mux_fake(dir: &Path) {
    let calls = dir.join("calls.log");
    let masters = dir.join("masters.log");
    let exit = dir.join("master_exit");
    let attach = dir.join("attach_fails");
    fake_ssh(
        dir,
        &format!(
            "for a in \"$@\"; do printf '%s ' \"$a\"; done >> '{c}'\necho >> '{c}'\n\
             CP=; N=; X=; PX=; for a in \"$@\"; do case \"$a\" in ControlPath=*) CP=\"${{a#ControlPath=}}\";; ProxyCommand=*) PX=\"${{a#ProxyCommand=}}\";; -N) N=1;; exit) X=1;; esac; done\n\
             if [ -n \"$X\" ]; then kill \"$(cat \"$CP.pid\")\" 2>/dev/null; exit 0; fi\n\
             if [ -n \"$N\" ]; then\n  if [ -e '{e}' ]; then exit \"$(cat '{e}')\"; fi\n  printf '%s\\n' \"$CP\" >> '{m}'; echo $$ > \"$CP.pid\"; trap 'exit 0' TERM; n=0; while [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done; exit 0\nfi\n\
             if [ -s '{f}' ]; then sed -i 1d '{f}'; eval \"$PX\"; exit 255; fi\n\
             if [ -e '{g}' ]; then echo 'ud-mux-not-attached' >&2; echo 'ud-mux-not-attached-0123456789abcdef' >&2; exit 255; fi\n\
             echo remote-ok",
            c = calls.display(),
            m = masters.display(),
            e = exit.display(),
            f = attach.display(),
            g = dir.join("remote_forges").display()
        ),
    );
}

/// Binds each socket a fake master names, until dropped; `close` drops
/// the listeners (each socket file stays, answering no one) and returns
/// once each socket refuses: a child another test forked meanwhile holds
/// a copy of a listener until it execs, and that copy still answers.
struct Masters {
    listeners: std::sync::Arc<std::sync::Mutex<Vec<std::os::unix::net::UnixListener>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Masters {
    fn serve(dir: &Path) -> Masters {
        let listeners: std::sync::Arc<std::sync::Mutex<Vec<_>>> = std::sync::Arc::default();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (l, st, log) = (listeners.clone(), stop.clone(), dir.join("masters.log"));
        std::thread::spawn(move || {
            let mut seen = 0;
            while !st.load(std::sync::atomic::Ordering::SeqCst) {
                let lines: Vec<String> = fs::read_to_string(&log)
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect();
                for p in &lines[seen..] {
                    let _ = fs::remove_file(p);
                    l.lock()
                        .unwrap()
                        .push(std::os::unix::net::UnixListener::bind(p).unwrap());
                }
                seen = lines.len();
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Masters { listeners, stop }
    }
    fn close(&self) {
        let sockets: Vec<PathBuf> = self
            .listeners
            .lock()
            .unwrap()
            .drain(..)
            .filter_map(|l| Some(l.local_addr().ok()?.as_pathname()?.to_owned()))
            .collect();
        for s in sockets {
            let refused = (0..1000).any(|_| {
                let r = std::os::unix::net::UnixStream::connect(&s)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
                if !r {
                    std::thread::sleep(Duration::from_millis(10));
                }
                r
            });
            assert!(refused, "{} still answers", s.display());
        }
    }
}
impl Drop for Masters {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn mux_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn control_path(line: &str) -> String {
    line.split(' ')
        .find_map(|a| a.strip_prefix("ControlPath="))
        .unwrap()
        .to_owned()
}

async fn mux_run(t: &SshTransport, dest: &HostSpec) -> String {
    t.run(
        dest,
        &["true".into()],
        &FixedEnv::standard(None),
        4096,
        Duration::from_secs(5),
    )
    .await
    .unwrap()
    .stdout
}

/// Review P329's ruling (a) and P330-9: a multiplexed transport opens one
/// master (`ControlMaster=yes`, keepalives, `-N`, no command, no `-f` and
/// no `ControlPersist`: the transport's own foreground child) on a socket
/// in the `known_hosts` directory, and sends each command over it
/// (`ControlMaster=no`, the same `ControlPath`, its proxy the one that
/// connects nowhere); while its master answers, no other is opened; a
/// master of its whose socket no longer answers is reaped and replaced;
/// done with the transport, each master is told to exit once and is
/// reaped. Nothing is noted: no fallback.
#[tokio::test]
async fn a_multiplexed_transport_sends_its_commands_over_one_master() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    let masters = Masters::serve(dir.path());
    let t = transport(dir.path()).with_mux();
    assert_eq!(mux_run(&t, &remote(None)).await.trim(), "remote-ok");
    let first = mux_lines(dir.path());
    assert_eq!(first.len(), 2, "{first:?}");
    let master = &first[0];
    let socket = control_path(master);
    assert!(
        Path::new(&socket).parent() == Some(dir.path())
            && Path::new(&socket)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .strip_prefix("m-")
                .is_some_and(|t| t.len() == 16),
        "{socket}"
    );
    for want in [
        "ControlMaster=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "ProxyCommand=none",
        " -N -l deploy -- demo-remote.example ",
    ] {
        assert!(master.contains(want), "{want}: {master}");
    }
    assert!(
        !master.contains("ControlMaster=no")
            && !master.contains("ControlPath=none")
            && !master.contains("ControlPersist")
            && !master.contains(" -f "),
        "{master}"
    );
    let client = &first[1];
    assert!(
        client.contains("ControlMaster=no")
            && control_path(client) == socket
            && client
                .split("ProxyCommand=/bin/sh -c 'echo ud-mux-not-attached-")
                .nth(1)
                .is_some_and(|rest| rest.len() > 16
                    && rest[..16].bytes().all(|b| b.is_ascii_hexdigit())
                    && rest[16..].starts_with(" >&2; exit 1' "))
            && !client.contains("ServerAlive")
            && !client.contains(" -N "),
        "{client}"
    );
    // A socket that answers: the command goes over it, no master opened.
    mux_run(&t, &remote(None)).await;
    let second = mux_lines(dir.path());
    assert_eq!(second.len(), 3, "{second:?}");
    assert!(second[2].contains("ControlMaster=no"), "{second:?}");
    // Its own master's socket answers no one: reaped, the socket removed,
    // and a master opened again.
    masters.close();
    mux_run(&t, &remote(None)).await;
    let third = mux_lines(dir.path());
    assert_eq!(third.len(), 5, "{third:?}");
    assert!(third[3].contains("ControlMaster=yes") && third[4].contains("ControlMaster=no"));
    assert!(t.take_events().is_empty(), "no fallback");
    // Done with the transport: its master is told to exit, once, and is
    // gone (reaped), its socket file removed.
    let pid: i32 = fs::read_to_string(format!("{socket}.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    t.close_masters();
    t.close_masters();
    let gone = |pid: i32| !Path::new(&format!("/proc/{pid}")).exists();
    for _ in 0..100 {
        if gone(pid) && !Path::new(&socket).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone(pid), "the master was reaped");
    assert!(!Path::new(&socket).exists());
    let exit: Vec<String> = mux_lines(dir.path())[5..].to_vec();
    assert_eq!(exit.len(), 1, "{exit:?}");
    assert!(
        control_path(&exit[0]) == socket && exit[0].contains(" -O exit "),
        "{exit:?}"
    );
}

/// The coordinator's follow-up to (a): a master is tied to one login. Two
/// logins differing only in the user, the port or the identity each get
/// their own master on their own socket, and each command goes over its
/// own login's master only, never another's.
#[tokio::test]
async fn a_master_carries_only_its_own_logins_commands() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    let _masters = Masters::serve(dir.path());
    let t = transport(dir.path()).with_mux();
    let login = |user: &str, port: u32, identity: Option<&str>| {
        HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            user,
            "demo-remote.example",
            Some(port),
            identity,
        )
        .unwrap()
    };
    let logins = [
        login("deploy", 2222, None),
        login("other", 2222, None),
        login("deploy", 2223, None),
        login(
            "deploy",
            2222,
            Some("/srv/update-desk/ssh/demo-remote_ed25519"),
        ),
    ];
    for l in &logins {
        mux_run(&t, l).await;
    }
    // Again, in the other order: no new master, each its own socket.
    for l in logins.iter().rev() {
        mux_run(&t, l).await;
    }
    let lines = mux_lines(dir.path());
    let (masters, clients): (Vec<&String>, Vec<&String>) =
        lines.iter().partition(|l| l.contains("ControlMaster=yes"));
    assert_eq!(masters.len(), 4, "{lines:?}");
    assert_eq!(clients.len(), 8, "{lines:?}");
    let sockets: std::collections::BTreeSet<String> =
        masters.iter().map(|m| control_path(m)).collect();
    assert_eq!(sockets.len(), 4, "one socket per login: {sockets:?}");
    let key = |l: &str| -> (String, String, String) {
        let w: Vec<&str> = l.split(' ').collect();
        let port = w[w.iter().position(|a| *a == "-p").unwrap() + 1].to_owned();
        let user = w[w.iter().position(|a| *a == "-l").unwrap() + 1].to_owned();
        let id = w
            .iter()
            .find_map(|a| a.strip_prefix("IdentityFile="))
            .unwrap_or("")
            .to_owned();
        (user, port, id)
    };
    for c in &clients {
        let m = masters
            .iter()
            .find(|m| control_path(m) == control_path(c))
            .unwrap_or_else(|| panic!("a command over no master: {c}"));
        assert_eq!(key(m), key(c), "{c} went over {m}");
    }
    assert!(t.take_events().is_empty());
    t.close_masters();
}

/// The coordinator's follow-up to (a), and P330-8 and 9: when no master
/// can be used, the commands still run, each logging in on its own (the
/// plain argv: `ControlMaster=no`, `ControlPath=none`), and the transport
/// keeps the fallback standing, once per login and reason, for every run
/// that shares it (never drained). A master that exits is not tried
/// again; a socket path too long to bind tries no master; a socket there
/// that this transport did not start is never removed.
#[tokio::test]
async fn a_master_that_cannot_be_used_falls_back_and_is_noted() {
    // A failing master.
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    fs::write(dir.path().join("master_exit"), "255").unwrap();
    let t = transport(dir.path()).with_mux();
    for _ in 0..3 {
        assert_eq!(mux_run(&t, &remote(None)).await.trim(), "remote-ok");
    }
    let lines = mux_lines(dir.path());
    assert_eq!(
        lines.len(),
        4,
        "one master tried, three commands: {lines:?}"
    );
    assert!(lines[0].contains("ControlMaster=yes"));
    for c in &lines[1..] {
        assert!(
            c.contains("ControlMaster=no") && c.contains("ControlPath=none"),
            "{c}"
        );
    }
    let events = t.take_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].login, "deploy@demo-remote");
    assert!(
        events[0].what.contains("ssh exited 255") && events[0].what.contains("on its own"),
        "{events:?}"
    );
    // Standing: shown again to the next run that asks, still once.
    mux_run(&t, &remote(None)).await;
    assert_eq!(t.take_events(), events);

    // A state directory whose socket path would pass 90 bytes.
    let base = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let deep = base.path().join("x".repeat(80));
    fs::create_dir(&deep).unwrap();
    mux_fake(&deep);
    let t = transport(&deep).with_mux();
    mux_run(&t, &remote(None)).await;
    mux_run(&t, &remote(None)).await;
    let lines = mux_lines(&deep);
    assert_eq!(lines.len(), 2, "no master: {lines:?}");
    assert!(lines.iter().all(|c| c.contains("ControlPath=none")));
    let events = t.take_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        events[0].what.contains("longer than 90 bytes"),
        "{events:?}"
    );

    // A socket there that this transport did not start: left alone, the
    // commands on their own, noted.
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    let masters = Masters::serve(dir.path());
    let t = transport(dir.path()).with_mux();
    mux_run(&t, &remote(None)).await;
    let socket = control_path(&mux_lines(dir.path())[0]);
    t.close_masters();
    for _ in 0..100 {
        if !Path::new(&socket).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(masters);
    let other = transport(dir.path()).with_mux();
    // Another transport for the same known_hosts and login: same socket
    // name; a stranger's socket file there.
    fs::write(&socket, "").unwrap();
    mux_run(&other, &remote(None)).await;
    assert!(
        Path::new(&socket).exists(),
        "a socket it did not start is never removed"
    );
    let events = other.take_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].what.contains("not this run's"), "{events:?}");
}

/// Review P330-8: a command that could not attach to its master (the
/// master gone between the probe and the attach) fails observably: the
/// marker from its proxy, nothing sent. Only then is it run again on its
/// own login, the fallback noted, and the login's later commands go on
/// their own too. A failure without the marker (the command may have
/// reached the host) is not run again.
#[tokio::test]
async fn a_command_that_cannot_attach_is_noted_then_run_on_its_own() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    let _masters = Masters::serve(dir.path());
    let t = transport(dir.path()).with_mux();
    mux_run(&t, &remote(None)).await;
    fs::write(dir.path().join("attach_fails"), "once\n").unwrap();
    assert_eq!(mux_run(&t, &remote(None)).await.trim(), "remote-ok");
    let lines = mux_lines(dir.path());
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[2].contains("ControlMaster=no") && !lines[2].contains("ControlPath=none"));
    assert!(
        lines[3].contains("ControlPath=none") && lines[3].contains("ProxyCommand=none"),
        "the same command, on its own: {lines:?}"
    );
    let events = t.take_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].what.contains("could not attach"), "{events:?}");
    mux_run(&t, &remote(None)).await;
    assert!(mux_lines(dir.path())[4].contains("ControlPath=none"));
    t.close_masters();

    // A remote command that writes the marker (with a token of its own
    // choosing) and exits 255 is not taken for one that did not attach: it
    // is not run again.
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    let _masters = Masters::serve(dir.path());
    let t = transport(dir.path()).with_mux();
    mux_run(&t, &remote(None)).await;
    fs::write(dir.path().join("remote_forges"), "").unwrap();
    let forged = t
        .run(
            &remote(None),
            &["true".into()],
            &FixedEnv::standard(None),
            4096,
            Duration::from_secs(5),
        )
        .await;
    assert!(forged.is_err(), "{forged:?}");
    let lines = mux_lines(dir.path());
    assert_eq!(lines.len(), 3, "not run again: {lines:?}");
    assert!(t.take_events().is_empty());
    t.close_masters();
}

/// Starts `program` as a master on `socket`, as a desk that then died
/// would have left it: a process of this user, its command line a master's
/// (`ControlMaster=yes`, that `ControlPath`), not the sweeping transport's
/// child. `program` is the fake `ssh` (which publishes its socket through
/// [`Masters`]) or a script that never does (a master still opening).
fn orphan_master(program: &Path, socket: &Path) -> std::process::Child {
    std::process::Command::new(program)
        .args([
            "-F",
            "none",
            "-o",
            "ControlMaster=yes",
            "-o",
            &format!("ControlPath={}", socket.display()),
            "-N",
            "-l",
            "deploy",
            "--",
            "demo-remote.example",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

/// Whether `child` has ended (it is this test's own child, so it stays a
/// zombie until reaped here).
fn ended(child: &mut std::process::Child) -> bool {
    for _ in 0..100 {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Review P330-9 and P331-6: crash cleanup at start, for a desk that died
/// abruptly. Its master that was still opening (a process, no socket yet)
/// and its master that was live (a process listening on its socket) are
/// both ended and shown gone; only then is the live one's socket removed.
/// Nothing else is touched: a socket of another name, a file that is not a
/// socket, a master of another directory.
#[test]
fn the_startup_sweep_ends_every_earlier_master() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(dir.path());
    // Before its socket is published: the process alone, never answering.
    let opening = dir.path().join("m-1111111111111111");
    let stalled = dir.path().join("opening");
    write_executable(
        &stalled,
        "#!/bin/sh\nn=0; while [ $n -lt 600 ]; do sleep 0.1; n=$((n+1)); done\n",
    );
    let mut early = orphan_master(&stalled, &opening);
    // A live master: the process, and its socket answering.
    let masters = Masters::serve(dir.path());
    let live = dir.path().join("m-0123456789abcdef");
    let mut late = orphan_master(&dir.path().join("ssh"), &live);
    for _ in 0..100 {
        if std::os::unix::net::UnixStream::connect(&live).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(std::os::unix::net::UnixStream::connect(&live).is_ok());
    // The test's listener stood for the master's; a killed master leaves
    // its socket file with nothing listening, as this does.
    masters.close();
    let other = dir.path().join("m-short");
    let _other = std::os::unix::net::UnixListener::bind(&other).unwrap();
    let plain = dir.path().join("m-fedcba9876543210");
    fs::write(&plain, "").unwrap();
    let elsewhere = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    mux_fake(elsewhere.path());
    let mut stranger = orphan_master(&stalled, &elsewhere.path().join("m-2222222222222222"));
    let t = transport(dir.path());
    let swept = t.sweep_leftover_masters().unwrap();
    assert!(ended(&mut early), "the opening master ended");
    assert!(ended(&mut late), "the live master ended");
    assert!(!live.exists(), "its socket removed: {swept:?}");
    assert!(other.exists() && plain.exists(), "nothing else touched");
    assert!(
        stranger.try_wait().unwrap().is_none(),
        "another directory's master left alone"
    );
    let _ = stranger.kill();
    let _ = stranger.wait();
    assert_eq!(
        swept.iter().filter(|s| s.starts_with("master ")).count(),
        2,
        "{swept:?}"
    );
    // A second start finds nothing.
    assert_eq!(t.sweep_leftover_masters(), Ok(Vec::new()));
    // A desk's first start (found on the test VM): its known_hosts'
    // directory not made yet, nothing to sweep, not a failure.
    let fresh = transport(dir.path()).with_known_hosts(dir.path().join("state/known_hosts"));
    assert_eq!(fresh.sweep_leftover_masters(), Ok(Vec::new()));
    // Something answering on a master's socket that is no master of this
    // desk's: the sweep fails, the socket is left.
    let _squatter = std::os::unix::net::UnixListener::bind(&live).unwrap();
    assert!(t.sweep_leftover_masters().is_err());
    assert!(live.exists());
}
