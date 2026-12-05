//! root-ns tests (PLAN M8 test kinds): the real wrapper, built with
//! `test-hooks`, in a user and mount namespace where the test is uid 0,
//! inside a complete synthetic root. The root, the wrapper at its fixed
//! path, the recording stubs at `/usr/bin/systemd-run`,
//! `/usr/bin/systemctl` and `/usr/bin/true`, the key and host-id files and
//! the shared libraries the binaries need are all created by the test, so
//! the namespace sees them owned by its uid 0; host files appear as the
//! overflow uid. The wrapper's ownership checks are the production ones.
//!
//! The namespace comes from `unshare --user --map-root-user --mount` with
//! `chroot` where that is allowed, else from `bwrap --unshare-user --uid 0`
//! with the synthetic root bound as `/` (Ubuntu's
//! `kernel.apparmor_restrict_unprivileged_userns` refuses the first and allows
//! the second). Where neither works, each test **fails**, unless the root-ns
//! skip variable (`skip::ROOT_NS`) is exactly `1`: then it writes the shared
//! `SKIPPED` line (`tests/support/skip.rs`) and returns, so a skip is always a
//! choice someone made (review P145-C8). There is no systemd: the stubs record
//! what the wrapper asks of it and play its part (see `src/bin/stub.rs`).
//! `/usr/bin/env` is the build host's own, with its libraries, since the
//! wrapper runs the action through it.

#[path = "../../../tests/support/scratch.rs"]
mod scratch;
#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use ud_root::silent_status;
use ud_root_proto::{
    Act, Answer, Effect, KeyBytes, Kind, LIFETIME_SECS, MAX_MESSAGE_BYTES, Message, Outcome,
    REPLY_PROTOCOL, Refusal, Refused, Reply, ReplyKey, State, WRAPPER_PATH,
};

const KEY: [u8; 32] = [0x5a; 32];
const HOST: &str = "demo-web";
const ID: &str = "0123456789abcdef0123456789abcdef";
const ID2: &str = "fedcba9876543210fedcba9876543210";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mech {
    Unshare,
    Bwrap,
}

fn quiet(c: &mut Command) -> bool {
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether the namespace launch `m` works here.
fn usable(m: Mech) -> bool {
    match m {
        Mech::Unshare => {
            quiet(Command::new("unshare").args(["--user", "--map-root-user", "--mount", "true"]))
        }
        Mech::Bwrap => quiet(Command::new("bwrap").args([
            "--unshare-user",
            "--uid",
            "0",
            "--gid",
            "0",
            "--ro-bind",
            "/",
            "/",
            "true",
        ])),
    }
}

fn mech() -> Option<Mech> {
    static M: OnceLock<Option<Mech>> = OnceLock::new();
    *M.get_or_init(|| {
        [Mech::Unshare, Mech::Bwrap]
            .into_iter()
            .find(|m| usable(*m))
    })
}

macro_rules! root_or_skip {
    () => {
        match mech() {
            Some(m) => Root::new(m),
            None => {
                skip::or_fail(
                    skip::ROOT_NS,
                    "the whole root-ns test",
                    "user namespaces are unavailable here (neither `unshare --user \
                     --map-root-user --mount` nor `bwrap --unshare-user` works)",
                );
                return;
            }
        }
    };
}

fn set_mode(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// This test process's scratch session (`tests/support/scratch.rs`): its
/// roots and its copies live there, under the target's temporary
/// directory, and what an earlier run left is removed when it starts.
fn session() -> &'static scratch::Session {
    static S: OnceLock<scratch::Session> = OnceLock::new();
    S.get_or_init(|| {
        scratch::Session::new(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("udpi-rootns"))
    })
}

/// The wrapper, the stub, the unit check's driver and the host's `env`,
/// copied once per test process with mode 0755 (the build host's umask
/// makes build output group-writable), and the shared libraries they load.
/// They are the session's `bin` (removed with it).
struct Master {
    wrapper: PathBuf,
    stub: PathBuf,
    driver: PathBuf,
    env: PathBuf,
    libs: Vec<String>,
}

fn master() -> &'static Master {
    static M: OnceLock<Master> = OnceLock::new();
    M.get_or_init(|| {
        let dir = session().dir().join("bin");
        std::fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o755);
        let copy = |from: &str, name: &str| {
            let to = dir.join(name);
            std::fs::copy(from, &to).unwrap();
            set_mode(&to, 0o755);
            to
        };
        let wrapper = copy(env!("CARGO_BIN_EXE_ud-root"), "ud-root");
        let stub = copy(env!("CARGO_BIN_EXE_ud-root-stub"), "ud-root-stub");
        let driver = copy(
            env!("CARGO_BIN_EXE_ud-root-unit-check"),
            "ud-root-unit-check",
        );
        let env = copy("/usr/bin/env", "env");
        let mut libs = Vec::new();
        for bin in [&wrapper, &stub, &driver, &env] {
            let out = Command::new("ldd").arg(bin).output().unwrap();
            for tok in String::from_utf8_lossy(&out.stdout).split_whitespace() {
                if tok.starts_with('/') && !libs.iter().any(|l| l == tok) {
                    libs.push(tok.to_owned());
                }
            }
        }
        Master {
            wrapper,
            stub,
            driver,
            env,
            libs,
        }
    })
}

/// A stub call: its arguments and its environment.
type Call = (Vec<String>, Vec<(String, String)>);

impl Drop for Root {
    fn drop(&mut self) {
        let test = std::thread::current().name().unwrap_or("?").to_owned();
        match scratch::remove_tree(&self.root) {
            Ok(None) => {}
            Ok(Some(e)) => eprintln!(
                "root-ns: {test}: {} was removed once its directories were opened ({e})",
                self.root.display()
            ),
            // Left for the next session's sweep.
            Err(e) => eprintln!(
                "root-ns: {test}: {} could not be removed: {e}",
                self.root.display()
            ),
        }
    }
}

/// One synthetic root, in the session; removed when dropped, whatever its
/// tests made of its modes.
struct Root {
    root: PathBuf,
    mech: Mech,
    /// Host paths bound over paths in the root.
    binds: Vec<(String, String)>,
}

const DIRS_0755: &[&str] = &[
    "usr",
    "usr/bin",
    "usr/local",
    "usr/local/libexec",
    "usr/local/libexec/update-desk",
    "etc",
    "var",
    "var/lib",
    "var/lib/update-desk",
    "stub",
    "stub/units",
    "stub/apt",
    "stub/show",
    "var/cache",
    "var/cache/apt",
    "var/cache/apt/archives",
    "proc",
    "proc/self",
    "hook",
    "dev",
    "var/lib/dpkg",
    "var/lib/dpkg/triggers",
];

fn link_or_copy(from: &Path, to: &Path) {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap();
        set_mode(to, 0o755);
    }
}

impl Root {
    fn new(mech: Mech) -> Root {
        let m = master();
        let root = tempfile::Builder::new()
            .prefix("r")
            .tempdir_in(session().dir())
            .unwrap()
            .keep();
        set_mode(&root, 0o755);
        for d in DIRS_0755 {
            std::fs::create_dir_all(root.join(d)).unwrap();
            set_mode(&root.join(d), 0o755);
        }
        // dpkg's trigger interest database: no interest, nothing
        // unincorporated (review P163-C1).
        std::fs::write(root.join("var/lib/dpkg/triggers/Unincorp"), "").unwrap();
        set_mode(&root.join("var/lib/dpkg/triggers/Unincorp"), 0o644);
        for d in ["etc/update-desk", "var/lib/update-desk/requests"] {
            std::fs::create_dir(root.join(d)).unwrap();
            set_mode(&root.join(d), 0o700);
        }
        link_or_copy(&m.wrapper, &root.join(WRAPPER_PATH.trim_start_matches('/')));
        link_or_copy(&m.env, &root.join("usr/bin/env"));
        for name in [
            "systemd-run",
            "systemctl",
            "true",
            "dpkg-query",
            "dpkg-deb",
            "apt-get",
            "dpkg",
            "dpkg-repack",
            "perl",
        ] {
            link_or_copy(&m.stub, &root.join("usr/bin").join(name));
        }
        link_or_copy(&m.driver, &root.join("usr/bin/ud-root-unit-check"));
        // Merged `/usr`, as on Debian 13: `/lib` is a link to `usr/lib`
        // (the libraries copied below land under `/usr/lib` through it).
        std::fs::create_dir_all(root.join("usr/lib")).unwrap();
        set_mode(&root.join("usr/lib"), 0o755);
        std::os::unix::fs::symlink("usr/lib", root.join("lib")).unwrap();
        for lib in &m.libs {
            let to = root.join(lib.trim_start_matches('/'));
            let parent = to.parent().unwrap();
            std::fs::create_dir_all(parent).unwrap();
            let mut p = parent;
            while p != root {
                set_mode(p, 0o755);
                p = p.parent().unwrap();
            }
            std::fs::copy(lib, &to).unwrap();
            set_mode(&to, 0o755);
        }
        let r = Root {
            root,
            mech,
            binds: Vec::new(),
        };
        r.write_secret("etc/update-desk/request-key", &format!("{}\n", hex(&KEY)));
        r.write_secret("etc/update-desk/host-id", &format!("{HOST}\n"));
        r
    }

    fn p(&self, inside: &str) -> PathBuf {
        self.root.join(inside.trim_start_matches('/'))
    }

    fn write_secret(&self, inside: &str, text: &str) {
        let p = self.p(inside);
        std::fs::write(&p, text).unwrap();
        set_mode(&p, 0o600);
    }

    fn bind(&mut self, host: &str, inside: &str) {
        self.binds.push((host.to_owned(), inside.to_owned()));
    }

    fn command(&self, argv: &[&str], env: &[(&str, &str)]) -> Command {
        let root = self.root.to_str().unwrap();
        match self.mech {
            Mech::Bwrap => {
                let mut c = Command::new("bwrap");
                c.args([
                    "--unshare-user",
                    "--uid",
                    "0",
                    "--gid",
                    "0",
                    "--bind",
                    root,
                    "/",
                ]);
                for (host, inside) in &self.binds {
                    c.args(["--ro-bind", host, inside]);
                }
                c.args(["--dev", "/dev", "--chdir", "/", "--clearenv"]);
                for (k, v) in env {
                    c.args(["--setenv", k, v]);
                }
                c.arg("--").args(argv);
                c
            }
            Mech::Unshare => {
                let mut script =
                    String::from("set -e; r=\"$1\"; shift; mount --rbind /dev \"$r/dev\"; ");
                for (host, inside) in &self.binds {
                    script.push_str(&format!("mount --bind '{host}' \"$r{inside}\"; "));
                }
                script.push_str("exec chroot \"$r\" \"$@\"");
                let mut c = Command::new("unshare");
                c.args([
                    "--user",
                    "--map-root-user",
                    "--mount",
                    "sh",
                    "-c",
                    &script,
                    "sh",
                    root,
                ])
                .args(argv)
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .envs(env.iter().copied());
                c
            }
        }
    }

    fn spawn(&self, argv: &[&str], env: &[(&str, &str)], input: &[u8]) -> Child {
        let mut child = self
            .command(argv, env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        child
    }

    /// Runs `argv` in the root; its exit code and parsed answer.
    fn run(
        &self,
        argv: &[&str],
        env: &[(&str, &str)],
        input: &[u8],
    ) -> (Option<i32>, Option<Answer>) {
        finish(self.spawn(argv, env, input), input)
    }

    /// One invocation of the wrapper with `input`: its answer, checked
    /// sealed ([`read_answer`]) and against its exit status.
    fn send_once(&self, input: &[u8]) -> Answer {
        let (code, answer) = self.run(&[WRAPPER_PATH], &[], input);
        let a = answer.unwrap_or_else(|| panic!("no answer (exit {code:?})"));
        assert_eq!(code, Some(if a.refused.is_some() { 2 } else { 0 }), "{a:?}");
        a
    }

    /// As [`Root::send_once`]; and for an `act` answered *claimed* (PLAN
    /// Task 28 review P229: an `act` only claims), its `go` at once,
    /// naming the claim nonce, as the desk sends it: the `go`'s answer.
    /// The tests of the two-phase start itself use `send_once`.
    fn send(&self, input: &[u8]) -> Answer {
        let a = self.send_once(input);
        match (ud_root_proto::decode(input, &KEY), a.reply.as_ref()) {
            (Ok(m), Some(r)) if m.kind == Kind::Act && r.state == State::Claimed => {
                let nonce = r.nonce.clone().expect("a claimed act answers its nonce");
                self.send_once(&frame(&go_msg(&m, &nonce)))
            }
            _ => a,
        }
    }

    /// `act` alone (review P229): the claim, and its nonce.
    fn claim(&self, m: &Message) -> String {
        let a = self.send_once(&frame(m));
        assert_eq!(state(&a), State::Claimed, "{a:?}");
        a.reply
            .unwrap()
            .nonce
            .expect("a claimed act answers its nonce")
    }

    fn calls(&self, prog: &str) -> Vec<Call> {
        let text = std::fs::read_to_string(self.p("stub/calls.jsonl")).unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["prog"] == prog)
            .map(|v| {
                (
                    serde_json::from_value(v["args"].clone()).unwrap(),
                    serde_json::from_value(v["env"].clone()).unwrap(),
                )
            })
            .collect()
    }

    fn requests(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.p("var/lib/update-desk/requests"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn unit_loaded(&self, id: &str) -> bool {
        self.p(&format!("stub/units/ud-req-{id}.service")).exists()
    }

    fn unload(&self, id: &str) {
        std::fs::remove_file(self.p(&format!("stub/units/ud-req-{id}.service"))).unwrap();
    }

    fn status(&self, id: &str) -> Answer {
        self.send(&frame(&msg(Kind::Status, id)))
    }

    fn cancel(&self, id: &str) -> Answer {
        self.send(&frame(&msg(Kind::Cancel, id)))
    }

    fn status_from(&self, id: &str, from: u64) -> Answer {
        let mut m = msg(Kind::Status, id);
        m.output_from = Some(from);
        self.send(&frame(&m))
    }

    /// `record-result <id>` run with `env`: its exit status, and what it
    /// wrote to standard output and error (it must write nothing).
    fn record(&self, id: &str, env: &[(&str, &str)]) -> (Option<i32>, Vec<u8>) {
        let out = self
            .command(&[WRAPPER_PATH, "record-result", id], env)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let mut written = out.stdout;
        written.extend_from_slice(&out.stderr);
        (out.status.code(), written)
    }

    fn act(&self, id: &str, args: &[&str]) -> Answer {
        self.send(&frame(&test_act(id, args)))
    }
}

fn finish(child: Child, input: &[u8]) -> (Option<i32>, Option<Answer>) {
    let out = child.wait_with_output().unwrap();
    (out.status.code(), read_answer(&out.stdout, input))
}

/// The refusals the wrapper gives before it has authenticated a message,
/// which it cannot seal (review P226-C1): its invocation, standard input,
/// key, frame, HMAC, and the checks `decode` makes of the message.
const UNSEALED: [Refusal; 13] = [
    Refusal::BadInvocation,
    Refusal::Io,
    Refusal::TooLarge,
    Refusal::KeyUnusable,
    Refusal::BadFrame,
    Refusal::BadMac,
    Refusal::BadJson,
    Refusal::NotCanonical,
    Refusal::BadMessage,
    Refusal::BadRequestId,
    Refusal::BadLifetime,
    Refusal::UnknownVerb,
    Refusal::BadArgument,
];

/// The wrapper's answer on `stdout` to `input` (review P226-C1): sealed
/// for the message, opened under its reply key with the test key, its
/// kind and ids the message's; or, unsealed, only a refusal of
/// [`UNSEALED`]. Every root-ns test that reads an answer checks this.
fn read_answer(stdout: &[u8], input: &[u8]) -> Option<Answer> {
    let line = stdout.strip_suffix(b"\n")?;
    assert!(!line.contains(&b'\n'), "one line");
    if line.starts_with(REPLY_PROTOCOL.as_bytes()) {
        let (m, mac) = ud_root_proto::decode_with_mac(input, &KEY)
            .unwrap_or_else(|e| panic!("sealed for a message not under the test key: {e:?}"));
        let key = ReplyKey::derive(&KeyBytes(KEY), &mac).unwrap();
        let s = ud_root_proto::seal::open(line, &key)
            .unwrap_or_else(|e| panic!("a sealed answer that does not open: {e:?}"));
        assert_eq!(
            (s.kind, &s.request_id, &s.host_id, &s.run_id, &s.item_id),
            (m.kind, &m.request_id, &m.host_id, &m.run_id, &m.item_id)
        );
        return Some(s.answer);
    }
    let a: Answer = serde_json::from_slice(line).ok()?;
    assert!(
        a.refused
            .as_ref()
            .is_some_and(|f| UNSEALED.contains(&f.code)),
        "an unsealed answer to an authenticated message: {a:?}"
    );
    Some(a)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .try_into()
        .unwrap()
}

fn msg(kind: Kind, id: &str) -> Message {
    let t = now();
    Message {
        kind,
        request_id: id.into(),
        host_id: HOST.into(),
        run_id: "run-1".into(),
        item_id: "item-1".into(),
        act: None,
        output_from: None,
        nonce: None,
        signed_at: t,
        expires_at: t + LIFETIME_SECS,
    }
}

/// The `go` that starts the request `act` claimed with `nonce` (PLAN Task
/// 28 review P229): its ids, freshly signed.
fn go_msg(act: &Message, nonce: &str) -> Message {
    Message {
        run_id: act.run_id.clone(),
        item_id: act.item_id.clone(),
        host_id: act.host_id.clone(),
        nonce: Some(nonce.to_owned()),
        ..msg(Kind::Go, &act.request_id)
    }
}

fn act_msg(id: &str, verb: &str, args: &[&str]) -> Message {
    Message {
        act: Some(Act {
            verb: verb.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            effect_set: None,
            approval_id: None,
            origins: None,
            vector: None,
        }),
        ..msg(Kind::Act, id)
    }
}

fn test_act(id: &str, args: &[&str]) -> Message {
    act_msg(id, "test-echo", args)
}

fn frame(m: &Message) -> Vec<u8> {
    ud_root_proto::encode(m, &KeyBytes(KEY)).unwrap()
}

/// `body` framed and signed under `key` as it is, checked or not.
fn raw_frame(body: &[u8], key: &[u8; 32]) -> Vec<u8> {
    let mac = ud_root_proto::hmac::hmac_sha256(key, &[b"ud-root/1", b"\n", body]);
    let mut out = format!("ud-root/1 {}\n", hex(&mac)).into_bytes();
    out.extend_from_slice(body);
    out
}

fn raw(m: &Message) -> Vec<u8> {
    raw_frame(&ud_root_proto::canonical::to_vec(m).unwrap(), &KEY)
}

fn refused(a: &Answer) -> Refusal {
    a.refused
        .as_ref()
        .unwrap_or_else(|| panic!("not refused: {a:?}"))
        .code
}

fn state(a: &Answer) -> State {
    a.reply
        .as_ref()
        .unwrap_or_else(|| panic!("refused: {a:?}"))
        .state
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const NOT_RUN: State = State::CancelledBeforeStart;

// --- verbs and arguments ---

#[test]
fn unknown_verb_refused() {
    let r = root_or_skip!();
    for verb in ["apt-frobnicate", "reboot", "exec", "APT-PLAN", "apt plan"] {
        // Signed as it is: the desk's encoder refuses a malformed name too.
        let a = r.send(&raw(&act_msg(ID, verb, &[])));
        assert_eq!(refused(&a), Refusal::UnknownVerb, "{verb:?}");
    }
    // Every verb of DESIGN 14.4 parses; those of Part D2 are not performed
    // yet. `backup` and `restore` (Part D1) take arguments: none is
    // `bad_argument`, before anything is claimed.
    for verb in ["backup", "restore"] {
        let a = r.send(&frame(&act_msg(ID, verb, &[])));
        assert_eq!(refused(&a), Refusal::BadArgument, "{verb:?}");
    }
    assert!(r.requests().is_empty(), "a refused verb claims nothing");
    assert!(r.calls("systemd-run").is_empty());
}

#[test]
fn option_injection_refused() {
    let r = root_or_skip!();
    for (verb, args) in [
        ("apt-plan", vec!["-oAPT::Update::Pre-Invoke::=/bin/sh"]),
        ("apt-plan", vec!["--allow-downgrades"]),
        ("apt-plan", vec!["demo-tool=0.1"]),
        ("apt-plan", vec!["demo-tool", "-y"]),
        ("apt-upgrade", vec!["demo-tool", "--force-yes"]),
        ("apt-refresh", vec!["-o"]),
        ("apt-keep", vec!["demo-tool=1.0=2"]),
        ("apt-keep", vec!["--option=1.0"]),
        ("npm-global", vec!["--prefix=/tmp@1.0.0"]),
        ("npm-global", vec!["demo-cli@latest"]),
        ("service", vec!["restart", "-.mount"]),
        ("service", vec!["restart", "--now"]),
        ("compose-up", vec!["--build"]),
        ("test-echo", vec!["-x"]),
        ("test-echo", vec!["demo-tool=1"]),
        ("test-echo", vec!["demo tool"]),
    ] {
        let a = r.send(&frame(&act_msg(ID, verb, &args)));
        assert_eq!(refused(&a), Refusal::BadArgument, "{verb} {args:?}");
    }
    // An effect set or approval where the verb takes none.
    let mut m = act_msg(ID, "apt-plan", &["demo-tool"]);
    m.act.as_mut().unwrap().approval_id = Some("approval-1".into());
    assert_eq!(refused(&r.send(&frame(&m))), Refusal::BadArgument);
    let mut m = act_msg(ID, "apt-plan", &["demo-tool"]);
    m.act.as_mut().unwrap().effect_set = Some(vec![]);
    assert_eq!(refused(&r.send(&frame(&m))), Refusal::BadArgument);
    // A control character in an argument.
    let m = act_msg(ID, "test-echo", &["demo\ntool"]);
    assert_eq!(refused(&r.send(&raw(&m))), Refusal::BadArgument);
    assert!(r.requests().is_empty());
    assert!(r.calls("systemd-run").is_empty());
}

/// The exact `systemd-run` call, and the environment every child gets.
#[test]
fn act_passes_exact_argv_to_systemd_run() {
    let r = root_or_skip!();
    let a = r.act(ID, &["demo-tool", "libdemo1"]);
    assert_eq!(state(&a), State::Started);
    assert!(a.test_hooks, "a test build says so in every answer");
    let calls = r.calls("systemd-run");
    assert_eq!(calls.len(), 1);
    let (args, env) = &calls[0];
    let want: Vec<String> = [
        "--no-block",
        "--collect",
        "--quiet",
        &format!("--unit=ud-req-{ID}.service"),
        "-p",
        "RuntimeMaxSec=900",
        "-p",
        "KillMode=control-group",
        "-p",
        "TimeoutStopSec=90",
        "-p",
        "SendSIGKILL=yes",
        "-p",
        &format!("StandardOutput=append:/var/lib/update-desk/requests/{ID}.out"),
        "-p",
        &format!("StandardError=append:/var/lib/update-desk/requests/{ID}.out"),
        "-p",
        &format!("ExecStopPost=/usr/local/libexec/update-desk/ud-root record-result {ID}"),
        "--",
        "/usr/bin/env",
        "-i",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin",
        "LC_ALL=C",
        "/usr/bin/true",
        "demo-tool",
        "libdemo1",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    assert_eq!(args, &want);
    assert_eq!(
        env,
        &vec![
            ("LC_ALL".to_owned(), "C".to_owned()),
            (
                "PATH".to_owned(),
                "/usr/sbin:/usr/bin:/sbin:/bin".to_owned()
            ),
        ]
    );
    // `status` asks systemctl with the same environment.
    assert_eq!(state(&r.status(ID)), State::Running);
    let shows = r.calls("systemctl");
    assert_eq!(
        shows[0].0,
        vec![
            "show".to_owned(),
            "--property=LoadState,ActiveState,ControlGroup".to_owned(),
            format!("ud-req-{ID}.service"),
        ]
    );
    assert_eq!(&shows[0].1, env);
}

// --- signatures, clock, ids ---

#[test]
fn unsigned_wrong_mac_expired_or_reused_refused() {
    let r = root_or_skip!();
    let good = test_act(ID, &[]);
    let body = ud_root_proto::canonical::to_vec(&good).unwrap();
    // Unsigned: a bare body, and a frame with no MAC.
    assert_eq!(refused(&r.send(&body)), Refusal::BadFrame);
    let mut unsigned = b"ud-root/1 \n".to_vec();
    unsigned.extend_from_slice(&body);
    assert_eq!(refused(&r.send(&unsigned)), Refusal::BadFrame);
    // Signed with another key, or altered after signing.
    assert_eq!(
        refused(&r.send(&raw_frame(&body, &[0x5b; 32]))),
        Refusal::BadMac
    );
    let mut altered = frame(&good);
    let n = altered.len();
    altered[n - 3] ^= 0x01;
    assert_eq!(refused(&r.send(&altered)), Refusal::BadMac);
    // Expired, and from too far in the future.
    let mut old = test_act(ID, &[]);
    old.signed_at -= LIFETIME_SECS + 1;
    old.expires_at -= LIFETIME_SECS + 1;
    assert_eq!(refused(&r.send(&frame(&old))), Refusal::Expired);
    let mut future = test_act(ID, &[]);
    future.signed_at += 600;
    future.expires_at += 600;
    assert_eq!(refused(&r.send(&frame(&future))), Refusal::FromFuture);
    // A longer lifetime than the protocol's.
    let mut long = test_act(ID, &[]);
    long.expires_at += 3600;
    assert_eq!(refused(&r.send(&raw(&long))), Refusal::BadLifetime);
    // Signed but not canonical, or with a field the protocol lacks.
    let spaced = String::from_utf8(body.clone()).unwrap().replace(':', ": ");
    assert_eq!(
        refused(&r.send(&raw_frame(spaced.as_bytes(), &KEY))),
        Refusal::NotCanonical
    );
    let extra =
        String::from_utf8(body.clone())
            .unwrap()
            .replacen('{', r#"{"argv":["/bin/sh"],"#, 1);
    assert_eq!(
        refused(&r.send(&raw_frame(extra.as_bytes(), &KEY))),
        Refusal::BadJson
    );
    assert!(r.requests().is_empty(), "nothing refused claims an id");
    // Reused: the second act on an id acts on nothing.
    assert_eq!(state(&r.send(&frame(&good))), State::Started);
    assert_eq!(refused(&r.send(&frame(&good))), Refusal::Reused);
    assert_eq!(refused(&r.act(ID, &["demo-tool"])), Refusal::Reused);
    assert_eq!(r.calls("systemd-run").len(), 1);
}

#[test]
fn non_canonical_or_oversized_request_id_refused() {
    let r = root_or_skip!();
    for id in [
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "../../../../etc/update-desk/key0",
        "0123456789abcdef0123456789abcdeg",
        &"a".repeat(4096),
    ] {
        for kind in [Kind::Status, Kind::Cancel] {
            assert_eq!(
                refused(&r.send(&raw(&msg(kind, id)))),
                Refusal::BadRequestId
            );
        }
        assert_eq!(
            refused(&r.send(&raw(&test_act(id, &[])))),
            Refusal::BadRequestId
        );
    }
    let mut big = frame(&test_act(ID, &[]));
    big.resize(MAX_MESSAGE_BYTES + 1, b' ');
    assert_eq!(refused(&r.send(&big)), Refusal::TooLarge);
    assert!(r.requests().is_empty());
    assert!(r.calls("systemd-run").is_empty() && r.calls("systemctl").is_empty());
}

#[test]
fn wrong_host_id_refused() {
    let r = root_or_skip!();
    let mut m = test_act(ID, &[]);
    m.host_id = "demo-other".into();
    assert_eq!(refused(&r.send(&frame(&m))), Refusal::WrongHost);
    r.write_secret("etc/update-desk/host-id", "demo-other\n");
    assert_eq!(refused(&r.act(ID, &[])), Refusal::WrongHost);
    for bad in ["", "Demo-Web\n", "demo-web\n\n"] {
        r.write_secret("etc/update-desk/host-id", bad);
        assert_eq!(refused(&r.act(ID, &[])), Refusal::HostIdUnusable, "{bad:?}");
    }
    r.write_secret("etc/update-desk/host-id", "demo-web\n");
    set_mode(&r.p("etc/update-desk/host-id"), 0o644);
    assert_eq!(refused(&r.act(ID, &[])), Refusal::HostIdUnusable);
    assert!(r.requests().is_empty());
}

#[test]
fn key_file_with_wrong_owner_or_mode_refused() {
    let mut r = root_or_skip!();
    let key = r.p("etc/update-desk/request-key");
    set_mode(&key, 0o640);
    let a = r.act(ID, &[]);
    assert_eq!(refused(&a), Refusal::KeyUnusable);
    assert_eq!(
        a.refused.unwrap().detail.as_deref(),
        Some("/etc/update-desk/request-key")
    );
    set_mode(&key, 0o600);
    set_mode(&r.p("etc/update-desk"), 0o770);
    let a = r.act(ID, &[]);
    assert_eq!(
        a.refused.unwrap().detail.as_deref(),
        Some("/etc/update-desk")
    );
    set_mode(&r.p("etc/update-desk"), 0o700);
    r.write_secret("etc/update-desk/request-key", &hex(&KEY).to_uppercase());
    assert_eq!(refused(&r.act(ID, &[])), Refusal::KeyUnusable);
    r.write_secret("etc/update-desk/request-key", &hex(&[0x5b; 32]));
    assert_eq!(refused(&r.act(ID, &[])), Refusal::BadMac);
    r.write_secret("etc/update-desk/request-key", &hex(&KEY));
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    // A file the namespace does not own (a host file, seen as the
    // overflow uid), bound over the key.
    r.bind("/etc/hostname", "/etc/update-desk/request-key");
    assert_eq!(refused(&r.act(ID2, &[])), Refusal::KeyUnusable);
    assert_eq!(
        r.requests(),
        vec![ID.to_owned(), format!("{ID}.act"), format!("{ID}.state")],
        "only the accepted act claimed"
    );
}

// --- executables and directories ---

#[test]
fn group_writable_executable_ancestor_refused() {
    let r = root_or_skip!();
    // `/` is above the key file too, which is checked first.
    for (dir, refused_kinds, code) in [
        (
            "usr/bin",
            vec![Kind::Act, Kind::Status, Kind::Cancel],
            Refusal::InsecurePath,
        ),
        (
            "usr/local/libexec/update-desk",
            vec![Kind::Act],
            Refusal::InsecurePath,
        ),
        ("usr/local", vec![Kind::Act], Refusal::InsecurePath),
        (
            "",
            vec![Kind::Act, Kind::Status, Kind::Cancel],
            Refusal::KeyUnusable,
        ),
    ] {
        for mode in [0o775, 0o757] {
            set_mode(&r.p(dir), mode);
            for kind in &refused_kinds {
                let m = match kind {
                    Kind::Act => test_act(ID, &[]),
                    k => msg(*k, ID),
                };
                let a = r.send(&frame(&m));
                let want = format!("/{dir}");
                assert_eq!(refused(&a), code, "{dir} {mode:o} {kind:?}");
                assert_eq!(a.refused.unwrap().detail.as_deref(), Some(want.as_str()));
            }
            set_mode(&r.p(dir), 0o755);
        }
    }
    // The executable itself, and the request directory.
    let systemctl = r.p("usr/bin/systemctl");
    std::fs::remove_file(&systemctl).unwrap();
    std::fs::copy(&master().stub, &systemctl).unwrap();
    set_mode(&systemctl, 0o775);
    assert_eq!(refused(&r.status(ID)), Refusal::InsecurePath);
    set_mode(&systemctl, 0o755);
    set_mode(&r.p("var/lib/update-desk/requests"), 0o750);
    assert_eq!(refused(&r.act(ID, &[])), Refusal::InsecurePath);
    set_mode(&r.p("var/lib/update-desk/requests"), 0o700);
    assert!(r.requests().is_empty());
    assert!(r.calls("systemd-run").is_empty());
    assert_eq!(state(&r.act(ID, &[])), State::Started, "fixed, it acts");
}

/// A bind-mounted host directory is owned, in the namespace, by the
/// overflow uid: refused like any directory root does not own.
#[test]
fn overflow_owned_ancestor_refused() {
    let mut r = root_or_skip!();
    r.bind("/usr/bin", "/usr/bin");
    let a = r.act(ID, &[]);
    assert_eq!(refused(&a), Refusal::InsecurePath);
    assert_eq!(a.refused.unwrap().detail.as_deref(), Some("/usr/bin"));
    assert_eq!(refused(&r.status(ID)), Refusal::InsecurePath);
    assert_eq!(refused(&r.cancel(ID)), Refusal::InsecurePath);
    assert!(r.requests().is_empty());
}

// --- request states ---

#[test]
fn concurrent_same_request_acts_once() {
    let r = root_or_skip!();
    for round in 0..8u8 {
        let id = format!("{round:02x}{}", &ID[2..]);
        let m = test_act(&id, &[]);
        let f = frame(&m);
        let a = r.spawn(&[WRAPPER_PATH], &[], &f);
        let b = r.spawn(&[WRAPPER_PATH], &[], &f);
        let answers = [finish(a, &f).1.unwrap(), finish(b, &f).1.unwrap()];
        let claimed: Vec<&Reply> = answers.iter().filter_map(|x| x.reply.as_ref()).collect();
        let reused = answers
            .iter()
            .filter(|x| {
                x.refused
                    .as_ref()
                    .is_some_and(|f| f.code == Refusal::Reused)
            })
            .count();
        assert_eq!(
            (claimed.len(), reused),
            (1, 1),
            "round {round}: {answers:?}"
        );
        // Review P229: the claim starts nothing; its `go` starts it once.
        assert_eq!(claimed[0].state, State::Claimed);
        assert_eq!(r.calls("systemd-run").len(), usize::from(round));
        let nonce = claimed[0].nonce.clone().unwrap();
        assert_eq!(
            state(&r.send_once(&frame(&go_msg(&m, &nonce)))),
            State::Started
        );
        assert_eq!(r.calls("systemd-run").len(), usize::from(round) + 1);
    }
}

#[test]
fn cancel_on_unknown_id_blocks_later_act() {
    let r = root_or_skip!();
    assert_eq!(state(&r.status(ID)), State::Unknown);
    assert_eq!(state(&r.cancel(ID)), NOT_RUN);
    assert_eq!(refused(&r.act(ID, &[])), Refusal::Reused);
    assert_eq!(state(&r.status(ID)), NOT_RUN);
    assert_eq!(
        state(&r.cancel(ID)),
        NOT_RUN,
        "cancel again changes nothing"
    );
    assert!(r.calls("systemd-run").is_empty());
    assert!(r.calls("systemctl").iter().all(|(a, _)| a[0] == "show"));
}

#[test]
fn status_never_creates_the_request_file() {
    let r = root_or_skip!();
    assert_eq!(state(&r.status(ID)), State::Unknown);
    assert_eq!(state(&r.status(ID)), State::Unknown);
    assert!(r.requests().is_empty());
}

/// Review P226-C1: every answer to a message the wrapper authenticated,
/// a reply or a refusal, is sealed for that message: it opens under the
/// message's reply key alone, names the message's kind and ids, and does
/// not open once its body is changed. Only a refusal before the message
/// is authenticated (here, a frame under another key) is unsealed.
#[test]
fn every_answer_to_an_authenticated_message_is_sealed_for_it() {
    use ud_root_proto::seal::open;
    let r = root_or_skip!();
    let stdout = |input: &[u8]| {
        r.spawn(&[WRAPPER_PATH], &[], input)
            .wait_with_output()
            .unwrap()
            .stdout
    };
    let reply_key = |input: &[u8]| {
        let (_, mac) = ud_root_proto::decode_with_mac(input, &KEY).unwrap();
        ReplyKey::derive(&KeyBytes(KEY), &mac).unwrap()
    };
    let mut old = msg(Kind::Status, ID);
    old.signed_at -= LIFETIME_SECS + 10;
    old.expires_at = old.signed_at + LIFETIME_SECS;
    let act = frame(&test_act(ID2, &[]));
    assert_eq!(state(&r.send(&act)), State::Started);
    let other = reply_key(&frame(&msg(Kind::Cancel, ID2)));
    for (input, refusal) in [
        (frame(&msg(Kind::Status, ID)), None),
        (frame(&msg(Kind::Status, ID2)), None),
        (
            frame(&Message {
                host_id: "demo-db".into(),
                ..msg(Kind::Status, ID)
            }),
            Some(Refusal::WrongHost),
        ),
        (frame(&old), Some(Refusal::Expired)),
        (act.clone(), Some(Refusal::Reused)),
        // Review P229: a `go`'s answers, a refusal included.
        (
            frame(&go_msg(
                &test_act(ID, &[]),
                "0123456789abcdef0123456789abcdef",
            )),
            Some(Refusal::NoSuchRequest),
        ),
        (
            frame(&go_msg(
                &test_act(ID2, &[]),
                "0123456789abcdef0123456789abcdef",
            )),
            Some(Refusal::BadState),
        ),
    ] {
        let out = stdout(&input);
        let line = out.strip_suffix(b"\n").unwrap();
        assert!(line.starts_with(b"ud-root-reply/1 "), "{refusal:?}");
        let a = read_answer(&out, &input).unwrap();
        assert_eq!(a.refused.as_ref().map(|f| f.code), refusal);
        let own = reply_key(&input);
        assert!(open(line, &own).is_ok());
        assert_eq!(open(line, &other), Err(ud_root_proto::Unsealed::BadMac));
        let text = String::from_utf8(line.to_vec()).unwrap();
        let forged = text.replacen("\"version\":\"", "\"version\":\"9", 1);
        assert_ne!(forged, text);
        assert_eq!(
            open(forged.as_bytes(), &own),
            Err(ud_root_proto::Unsealed::BadMac)
        );
    }
    let bad = raw_frame(
        &ud_root_proto::canonical::to_vec(&msg(Kind::Status, ID)).unwrap(),
        &[0x11; 32],
    );
    let out = stdout(&bad);
    assert!(!out.starts_with(REPLY_PROTOCOL.as_bytes()));
    assert_eq!(refused(&read_answer(&out, &bad).unwrap()), Refusal::BadMac);
}

/// Review P227-C1, the wrapper's side: the same signed `act` submitted
/// twice starts its unit once, and the second invocation's answer is a
/// genuine sealed `reused`; that refusal is no proof that nothing ran.
/// `status` (sealed) reads the request running, and `cancel` never
/// answers *cancelled before start* for it. For an id never claimed,
/// `status` reads *unknown* (sealed) and `cancel` alone proves *not run*,
/// barring any later invocation of the message.
#[test]
fn a_refused_repeat_of_a_started_act_is_resolved_by_status_and_cancel() {
    let r = root_or_skip!();
    let f = frame(&test_act(ID, &[]));
    assert_eq!(state(&r.send(&f)), State::Started);
    assert_eq!(refused(&r.send(&f)), Refusal::Reused);
    assert_eq!(r.calls("systemd-run").len(), 1, "the unit started once");
    assert_eq!(state(&r.status(ID)), State::Running);
    assert_ne!(state(&r.cancel(ID)), NOT_RUN);
    // Never claimed: unknown, then not run, and the message is barred.
    assert_eq!(state(&r.status(ID2)), State::Unknown);
    assert_eq!(state(&r.cancel(ID2)), NOT_RUN);
    let g = frame(&test_act(ID2, &[]));
    assert_eq!(refused(&r.send(&g)), Refusal::Reused);
    assert_eq!(r.calls("systemd-run").len(), 1);
}

// --- two invocations per root action (PLAN Task 28 review P229) ---

/// An `act` claims its id and starts nothing: it answers *claimed* with a
/// fresh claim nonce from the CSPRNG, sealed, and stores the `act` and the
/// *claimed* record; `status` reads *claimed* with the same nonce. Only a
/// `go` naming that nonce, the claim's run and item, starts the unit:
/// another nonce, run or item is `nonce_mismatch`, and starts nothing; the
/// right one starts it once; a second `go`, the same frame replayed or a
/// fresh one, is `bad_state`. Every answer is sealed (`read_answer`).
#[test]
fn an_act_only_claims_and_only_its_go_starts_the_unit() {
    let r = root_or_skip!();
    let m = test_act(ID, &["demo-tool"]);
    let a = r.send_once(&frame(&m));
    let reply = a.reply.clone().unwrap();
    assert_eq!(reply.state, State::Claimed);
    let nonce = reply.nonce.clone().unwrap();
    assert!(ud_root_proto::grammar::nonce_ok(&nonce), "{nonce}");
    assert!(
        r.calls("systemd-run").is_empty(),
        "the act submitted nothing"
    );
    assert!(!r.unit_loaded(ID));
    assert_eq!(
        r.requests(),
        vec![ID.to_owned(), format!("{ID}.act"), format!("{ID}.state")]
    );
    // `status` of a claimed request: *claimed*, with its nonce.
    let st = r.status(ID).reply.unwrap();
    assert_eq!(
        (st.state, st.nonce.as_deref()),
        (State::Claimed, Some(nonce.as_str()))
    );
    // Fresh nonces: another claim gets another.
    let other = r.claim(&test_act(ID2, &[]));
    assert_ne!(other, nonce);
    // A wrong nonce, or the right one for another run or item.
    let wrong = "f".repeat(32);
    assert_ne!(wrong, nonce);
    for go in [
        go_msg(&m, &wrong),
        Message {
            run_id: "run-2".into(),
            ..go_msg(&m, &nonce)
        },
        Message {
            item_id: "item-2".into(),
            ..go_msg(&m, &nonce)
        },
    ] {
        assert_eq!(refused(&r.send_once(&frame(&go))), Refusal::NonceMismatch);
    }
    assert!(r.calls("systemd-run").is_empty());
    assert_eq!(state(&r.status(ID)), State::Claimed);
    // The right one starts it, once.
    let go = frame(&go_msg(&m, &nonce));
    assert_eq!(state(&r.send_once(&go)), State::Started);
    assert_eq!(r.calls("systemd-run").len(), 1);
    assert!(r.unit_loaded(ID));
    let st = r.status(ID).reply.unwrap();
    assert_eq!((st.state, st.nonce), (State::Running, None));
    assert_eq!(refused(&r.send_once(&go)), Refusal::BadState, "replayed");
    assert_eq!(
        refused(&r.send_once(&frame(&go_msg(&m, &nonce)))),
        Refusal::BadState,
        "a second go"
    );
    assert_eq!(r.calls("systemd-run").len(), 1, "the unit started once");
    // The other claim is still inert.
    assert_eq!(state(&r.status(ID2)), State::Claimed);
    assert!(!r.unit_loaded(ID2));
}

/// Review P230-C1: a `go` signed with a life shorter than 15 minutes (the
/// desk caps it at its command's deadline) is taken while it lives and
/// refused once it has expired on the host's clock: sealed `expired`, the
/// request still *claimed*, nothing started; the `cancel` then proves it
/// never ran. Only a `go` may be signed short: an `act` that is is
/// refused by `decode` (`bad_lifetime`, unsealed), claiming nothing.
#[test]
fn a_go_past_its_capped_expiry_is_refused_by_the_host() {
    let r = root_or_skip!();
    let m = test_act(ID, &[]);
    let nonce = r.claim(&m);
    let mut late = go_msg(&m, &nonce);
    late.signed_at -= 120;
    late.expires_at = late.signed_at + 60;
    assert_eq!(refused(&r.send_once(&frame(&late))), Refusal::Expired);
    assert_eq!(state(&r.status(ID)), State::Claimed);
    assert!(r.calls("systemd-run").is_empty());
    assert_eq!(state(&r.cancel(ID)), NOT_RUN);
    // A short life still in force is taken.
    let m2 = test_act(ID2, &[]);
    let nonce2 = r.claim(&m2);
    let mut short = go_msg(&m2, &nonce2);
    short.expires_at = short.signed_at + 60;
    assert_eq!(state(&r.send_once(&frame(&short))), State::Started);
    assert_eq!(r.calls("systemd-run").len(), 1);
    let mut act = test_act("00112233445566778899aabbccddeeff", &[]);
    act.expires_at = act.signed_at + 60;
    assert_eq!(refused(&r.send_once(&raw(&act))), Refusal::BadLifetime);
    assert!(!r.requests().iter().any(|f| f.starts_with("0011")));
}

/// A kept `act` submitted late, or twice, is claimed and inert: nobody
/// sends its `go`, and `cancel` makes it *cancelled before start*. A `go`
/// after that `cancel`, a kept one replayed included, answers *cancelled
/// before start* (sealed), and nothing starts.
#[test]
fn a_go_after_cancel_reports_cancelled_before_start() {
    let r = root_or_skip!();
    let m = test_act(ID, &[]);
    let nonce = r.claim(&m);
    assert_eq!(refused(&r.send_once(&frame(&m))), Refusal::Reused);
    assert_eq!(state(&r.status(ID)), State::Claimed);
    let kept = frame(&go_msg(&m, &nonce));
    let c = r.cancel(ID).reply.unwrap();
    assert_eq!((c.state, c.nonce), (NOT_RUN, None));
    for _ in 0..2 {
        assert_eq!(state(&r.send_once(&kept)), NOT_RUN);
    }
    assert_eq!(state(&r.send_once(&frame(&go_msg(&m, &nonce)))), NOT_RUN);
    assert_eq!(state(&r.status(ID)), NOT_RUN);
    assert!(r.calls("systemd-run").is_empty());
}

/// A `go` never creates the request file: for an unknown id it is
/// `no_such_request`, sealed, and the id stays unclaimed (a later `act`
/// claims it). For a claim with no record (an `act` that stopped between
/// its claim and its record), there is no nonce, so no `go` starts it.
#[test]
fn a_go_for_an_unknown_or_unrecorded_claim_is_refused() {
    let r = root_or_skip!();
    let m = test_act(ID, &[]);
    let go = go_msg(&m, "0123456789abcdef0123456789abcdef");
    assert_eq!(refused(&r.send_once(&frame(&go))), Refusal::NoSuchRequest);
    assert!(r.requests().is_empty());
    std::fs::write(r.p(&format!("var/lib/update-desk/requests/{ID2}")), b"").unwrap();
    let bare = go_msg(&test_act(ID2, &[]), "0123456789abcdef0123456789abcdef");
    assert_eq!(refused(&r.send_once(&frame(&bare))), Refusal::BadState);
    assert_eq!(state(&r.status(ID2)), State::Claimed);
    assert_eq!(r.status(ID2).reply.unwrap().nonce, None);
    assert!(r.calls("systemd-run").is_empty());
    // The unknown id is still free.
    assert_eq!(state(&r.send_once(&frame(&m))), State::Claimed);
}

/// The `go` checks the stored `act`'s executables again, under the lock,
/// just before it submits: a program made unsafe since the claim refuses
/// the `go` (sealed), leaves the request *claimed*, and `cancel` then
/// proves it never ran.
#[test]
fn a_go_checks_the_executables_again() {
    let r = root_or_skip!();
    let m = test_act(ID, &[]);
    let nonce = r.claim(&m);
    // A private copy first: the file is hard-linked between roots.
    let p = r.p("usr/bin/true");
    let bytes = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    std::fs::write(&p, bytes).unwrap();
    set_mode(&p, 0o775);
    let a = r.send_once(&frame(&go_msg(&m, &nonce)));
    assert_eq!(refused(&a), Refusal::InsecurePath);
    assert_eq!(a.refused.unwrap().detail.as_deref(), Some("/usr/bin/true"));
    assert_eq!(state(&r.status(ID)), State::Claimed);
    assert_eq!(state(&r.cancel(ID)), NOT_RUN);
    set_mode(&p, 0o755);
    assert_eq!(state(&r.send_once(&frame(&go_msg(&m, &nonce)))), NOT_RUN);
    assert!(r.calls("systemd-run").is_empty());
}

#[test]
fn cancel_between_claim_and_launch_prevents_launch() {
    let r = root_or_skip!();
    let f = frame(&test_act(ID, &[]));
    let act = r.spawn(
        &[WRAPPER_PATH],
        &[("UD_ROOT_TEST_PAUSE_AFTER_CLAIM", "/hook")],
        &f,
    );
    wait_for("the claim", || r.p("hook/paused").exists());
    assert_eq!(state(&r.status(ID)), State::Claimed);
    assert_eq!(state(&r.cancel(ID)), NOT_RUN);
    std::fs::write(r.p("hook/go"), b"").unwrap();
    let (code, a) = finish(act, &f);
    assert_eq!(code, Some(0));
    assert_eq!(
        state(&a.unwrap()),
        NOT_RUN,
        "act re-read the state and did not act"
    );
    assert!(
        r.calls("systemd-run").is_empty(),
        "systemd-run was never called"
    );
    assert_eq!(state(&r.status(ID)), NOT_RUN);
}

#[test]
fn cancel_after_start_reports_stopped_not_not_run() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    assert_eq!(state(&r.status(ID)), State::Running);
    let a = r.cancel(ID);
    let reply = a.reply.unwrap();
    assert_eq!(reply.state, State::StoppedAfterStart);
    assert!(reply.cancel_requested);
    let result = reply.result.unwrap();
    assert_eq!(
        (
            result.service_result.as_str(),
            result.exit_code.as_deref(),
            result.exit_status.as_deref()
        ),
        ("success", Some("killed"), Some("TERM"))
    );
    assert_eq!(state(&r.status(ID)), State::StoppedAfterStart);
    assert_eq!(state(&r.cancel(ID)), State::StoppedAfterStart);
    assert_eq!(
        r.calls("systemctl")
            .iter()
            .filter(|(a, _)| a[0] == "stop")
            .count(),
        1,
        "a stopped request is not stopped again"
    );
}

/// The stub `systemctl stop` runs the unit's `record-result`, which must
/// get the request lock while `cancel` waits for the stop.
#[test]
fn cancel_releases_lock_before_stop() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    let a = r.cancel(ID);
    assert!(
        !r.p("stub/blocked").exists(),
        "record-result waited for the lock"
    );
    assert_eq!(state(&a), State::StoppedAfterStart);
    let post = std::fs::read_to_string(r.p("stub/post.status")).unwrap();
    assert_eq!(
        post,
        format!("ud-req-{ID}.service 0\n"),
        "record-result succeeded"
    );
}

#[test]
fn killed_after_submit_before_started_never_reads_not_run() {
    let r = root_or_skip!();
    // Review P229: the `go` submits the unit.
    let go = |id: &str| {
        let m = test_act(id, &[]);
        let nonce = r.claim(&m);
        frame(&go_msg(&m, &nonce))
    };
    let (code, a) = r.run(
        &[WRAPPER_PATH],
        &[("UD_ROOT_TEST_ABORT_AFTER_SUBMIT", "1")],
        &go(ID),
    );
    assert_ne!(code, Some(0));
    assert!(a.is_none(), "killed before it answered");
    assert_eq!(r.calls("systemd-run").len(), 1, "the unit was submitted");
    let saved =
        std::fs::read_to_string(r.p(&format!("var/lib/update-desk/requests/{ID}.state"))).unwrap();
    assert!(saved.contains(r#""phase":"launching""#), "{saved}");
    // The unit still loaded: running, and record-result takes *launching*.
    assert_eq!(state(&r.status(ID)), State::Running);
    assert_eq!(state(&r.cancel(ID)), State::StoppedAfterStart);
    // The same, with the unit gone and no result: interrupted, never not run.
    let (_, a) = r.run(
        &[WRAPPER_PATH],
        &[("UD_ROOT_TEST_ABORT_AFTER_SUBMIT", "1")],
        &go(ID2),
    );
    assert!(a.is_none());
    r.unload(ID2);
    assert_eq!(state(&r.status(ID2)), State::Interrupted);
    assert_eq!(state(&r.cancel(ID2)), State::Interrupted);
    assert_eq!(state(&r.status(ID2)), State::Interrupted);
}

#[test]
fn started_without_unit_or_result_reads_interrupted() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    r.unload(ID);
    assert_eq!(state(&r.status(ID)), State::Interrupted);
    let a = r.cancel(ID);
    assert_eq!(state(&a), State::Interrupted);
    assert!(a.reply.unwrap().cancel_requested);
    assert_eq!(state(&r.status(ID)), State::Interrupted);
}

/// Review P322-C1: a started request's state file becomes unreadable while
/// its unit still runs: `status` and `cancel` answer *uncertain*, never
/// *interrupted*, so nothing reads it as ended; once the unit is gone,
/// *interrupted*.
#[test]
fn an_unreadable_state_with_its_unit_running_reads_uncertain() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    assert!(r.unit_loaded(ID));
    std::fs::write(
        r.p(&format!("var/lib/update-desk/requests/{ID}.state")),
        b"\x00\x01garbage",
    )
    .unwrap();
    assert_eq!(state(&r.status(ID)), State::Uncertain);
    assert_eq!(state(&r.cancel(ID)), State::Uncertain);
    assert!(
        r.unit_loaded(ID),
        "nothing stopped it on an unreadable record"
    );
    r.unload(ID);
    assert_eq!(state(&r.status(ID)), State::Interrupted);
}

/// A start that fails at once: systemd runs `record-result` as soon as
/// `act` releases the lock, and the result is kept.
#[test]
fn immediate_start_failure_still_records_a_result() {
    let r = root_or_skip!();
    std::fs::write(r.p("stub/mode"), "fail-now").unwrap();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    wait_for("the unit to go", || !r.unit_loaded(ID));
    let a = r.status(ID);
    let reply = a.reply.unwrap();
    assert_eq!(reply.state, State::Ended);
    assert_eq!(reply.result.unwrap().service_result, "exit-code");
}

/// `systemd-run` failing may still have made the unit: never *not run*.
#[test]
fn failed_submission_never_reads_not_run() {
    let r = root_or_skip!();
    std::fs::write(r.p("stub/mode"), "submit-error").unwrap();
    let a = r.act(ID, &[]);
    let reply = a.reply.unwrap();
    assert_eq!(reply.state, State::Started);
    assert!(reply.submit_failed);
    assert_eq!(state(&r.status(ID)), State::Interrupted);
    assert_eq!(state(&r.cancel(ID)), State::Interrupted);
}

#[test]
fn truncated_or_garbage_state_never_reads_not_run() {
    let r = root_or_skip!();
    let dir = r.p("var/lib/update-desk/requests");
    let launching = r#"{"phase":"launching","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo"}"#;
    for (n, content) in [
        &launching.as_bytes()[..launching.len() / 2],
        b"\x00\x01\x02garbage".as_slice(),
        b"".as_slice(),
        // Parses, but *ended* with no result is not a state.
        br#"{"phase":"ended","claimed_by":"act","run_id":"run-1","item_id":"item-1"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"act","run_id":"r","item_id":"i","submit_failed":true}"#.as_slice(),
        // Well-formed but impossible (review P145-C4): only `cancel`
        // writes *cancelled before start*, without a verb or flags.
        br#"{"phase":"cancelled_before_start","claimed_by":"status","run_id":"run-1","item_id":"item-1"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"act","run_id":"run-1","item_id":"item-1"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"cancel","run_id":"run-1","item_id":"item-1","verb":"test-echo"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"cancel","run_id":"run-1","item_id":"item-1","cancel_requested":true}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"cancel","run_id":"../x","item_id":"item-1"}"#.as_slice(),
        br#"{"phase":"started","claimed_by":"cancel","run_id":"run-1","item_id":"item-1","verb":"test-echo"}"#.as_slice(),
        br#"{"phase":"started","claimed_by":"act","run_id":"run-1","item_id":"item-1"}"#.as_slice(),
        br#"{"phase":"launching","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","submit_failed":true}"#.as_slice(),
        br#"{"phase":"launching","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"Test Echo"}"#.as_slice(),
        br#"{"phase":"ended","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","result":{"service_result":"Success; rm"}}"#.as_slice(),
        br#"{"phase":"ended","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","cancel_requested":true,"result":{"service_result":"success"}}"#.as_slice(),
        br#"{"phase":"stopped_after_start","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","result":{"service_result":"success"}}"#.as_slice(),
        // Review P229: *claimed* only as `act` writes it, with a nonce of
        // its grammar; no other state with one.
        br#"{"phase":"claimed","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo"}"#.as_slice(),
        br#"{"phase":"claimed","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","nonce":"0123"}"#.as_slice(),
        br#"{"phase":"claimed","claimed_by":"cancel","run_id":"run-1","item_id":"item-1","verb":"test-echo","nonce":"0123456789abcdef0123456789abcdef"}"#.as_slice(),
        br#"{"phase":"claimed","claimed_by":"act","run_id":"run-1","item_id":"item-1","nonce":"0123456789abcdef0123456789abcdef"}"#.as_slice(),
        br#"{"phase":"claimed","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","cancel_requested":true,"nonce":"0123456789abcdef0123456789abcdef"}"#.as_slice(),
        br#"{"phase":"launching","claimed_by":"act","run_id":"run-1","item_id":"item-1","verb":"test-echo","nonce":"0123456789abcdef0123456789abcdef"}"#.as_slice(),
        br#"{"phase":"cancelled_before_start","claimed_by":"cancel","run_id":"run-1","item_id":"item-1","nonce":"0123456789abcdef0123456789abcdef"}"#.as_slice(),
    ]
    .iter()
    .enumerate()
    {
        let id = format!("{n:02x}{}", &ID[2..]);
        std::fs::write(dir.join(&id), b"").unwrap();
        std::fs::write(dir.join(format!("{id}.state")), content).unwrap();
        assert_eq!(state(&r.status(&id)), State::Interrupted, "{n}");
        assert_eq!(state(&r.cancel(&id)), State::Interrupted, "{n}");
        assert_eq!(refused(&r.act(&id, &[])), Refusal::Reused);
        // Review P229: nor does a `go` start it.
        let go = go_msg(&test_act(&id, &[]), "0123456789abcdef0123456789abcdef");
        assert_eq!(refused(&r.send_once(&frame(&go))), Refusal::BadState, "{n}");
        std::fs::write(r.p("proc/self/cgroup"), format!("0::/system.slice/ud-req-{id}.service\n"))
            .unwrap();
        let (code, written) = r.record(&id, &[("SERVICE_RESULT", "success")]);
        assert_eq!(code, Some(silent_status(Refusal::BadState)), "{n}");
        assert!(written.is_empty());
        assert_eq!(std::fs::read(dir.join(format!("{id}.state"))).unwrap(), *content);
    }
    assert!(r.calls("systemd-run").is_empty());
    // The check is not refusing everything: the record `cancel` writes
    // reads as written.
    let id = format!("ff{}", &ID[2..]);
    std::fs::write(dir.join(&id), b"").unwrap();
    std::fs::write(
        dir.join(format!("{id}.state")),
        br#"{"phase":"cancelled_before_start","claimed_by":"cancel","run_id":"run-1","item_id":"item-1"}"#,
    )
    .unwrap();
    assert_eq!(state(&r.status(&id)), NOT_RUN);
}

/// `record-result` has no signature, so it runs only inside the request's
/// own unit: the sudo rule cannot pass it arguments, and any other process
/// is refused.
#[test]
fn record_result_outside_its_unit_refused() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    // Refused or not, it writes nothing: its exit status says why.
    let record = |env: &[(&str, &str)]| {
        let (code, written) = r.record(ID, env);
        assert!(written.is_empty(), "{}", String::from_utf8_lossy(&written));
        code
    };
    let code = |f: Refusal| Some(silent_status(f));
    let env = [("SERVICE_RESULT", "success")];
    assert_eq!(record(&env), code(Refusal::NotInUnit));
    for other in [
        format!("0::/system.slice/ud-req-{ID2}.service\n"),
        format!("0::/user.slice/ud-req-{ID}.service.d\n"),
        format!("1:cpu:/system.slice/ud-req-{ID}.service\n"),
    ] {
        std::fs::write(r.p("proc/self/cgroup"), other).unwrap();
        assert_eq!(record(&env), code(Refusal::NotInUnit));
    }
    std::fs::write(
        r.p("proc/self/cgroup"),
        format!("0::/system.slice/ud-req-{ID}.service\n"),
    )
    .unwrap();
    assert_eq!(record(&[]), code(Refusal::BadResult));
    assert_eq!(
        record(&[("SERVICE_RESULT", "success; x")]),
        code(Refusal::BadResult)
    );
    assert_eq!(state(&r.status(ID)), State::Running, "nothing was recorded");
    // Other invocations: not systemd's, so they answer.
    for argv in [
        vec![WRAPPER_PATH, "record-result"],
        vec![WRAPPER_PATH, "status"],
        vec![WRAPPER_PATH, "record-result", ID, "x"],
    ] {
        assert_eq!(
            refused(&r.run(&argv, &env, b"").1.unwrap()),
            Refusal::BadInvocation
        );
    }
    let (c, written) = r.record("../x", &env);
    assert_eq!((c, written.is_empty()), (code(Refusal::BadRequestId), true));
    // In its unit (cgroup v1's systemd line too), it records once.
    std::fs::write(
        r.p("proc/self/cgroup"),
        format!("12:cpu:/\n1:name=systemd:/system.slice/ud-req-{ID}.service\n"),
    )
    .unwrap();
    assert_eq!(record(&env), Some(0));
    assert_eq!(
        state(&r.status(ID)),
        State::Running,
        "the unit is still loaded"
    );
    r.unload(ID);
    assert_eq!(state(&r.status(ID)), State::Ended);
    assert_eq!(record(&env), code(Refusal::BadState));
}

/// The output comes from the offset the desk signed, in chunks of at most
/// 64 KiB, with the file's size; `status` without an offset carries none.
#[test]
fn status_output_from_the_desks_offset() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    let mut text = vec![b'a'; 100 * 1024];
    text.extend_from_slice(b"E: the last line");
    std::fs::write(
        r.p(&format!("var/lib/update-desk/requests/{ID}.out")),
        &text,
    )
    .unwrap();
    let total = text.len() as u64;
    let chunk = |from: u64| {
        let out = r.status_from(ID, from).reply.unwrap().output.unwrap();
        assert_eq!((out.from, out.total), (from, total));
        ud_root_proto::message::hex_decode(&out.bytes).unwrap()
    };
    assert_eq!(chunk(0), text[..ud_root_proto::MAX_OUTPUT_BYTES]);
    assert_eq!(chunk(100 * 1024), b"E: the last line");
    assert_eq!(chunk(total), b"");
    assert_eq!(
        chunk(total + 5),
        b"",
        "beyond the end: nothing, and the size"
    );
    assert_eq!(r.status(ID).reply.unwrap().output, None);
    let a = r.status(ID);
    // `status` answers carry the wrapper's own hash.
    let want = {
        use sha2::{Digest, Sha256};
        hex(&Sha256::digest(std::fs::read(&master().wrapper).unwrap()))
    };
    assert_eq!(a.wrapper.sha256.as_deref(), Some(want.as_str()));
}

/// systemd appends `ExecStopPost`'s output to the action's file (the stub
/// does the same): `record-result` never writes into it, after a stop or
/// after the action ends, and `append:` never overwrites what the action
/// wrote (review P146-C2).
#[test]
fn record_result_writes_nothing_into_the_output_file() {
    let r = root_or_skip!();
    std::fs::write(r.p("stub/mode"), "run-now").unwrap();
    let out =
        |id: &str| std::fs::read(r.p(&format!("var/lib/update-desk/requests/{id}.out"))).unwrap();
    assert_eq!(state(&r.act(ID, &["demo-tool"])), State::Started);
    assert_eq!(out(ID), b"demo-tool\n");
    assert_eq!(state(&r.cancel(ID)), State::StoppedAfterStart);
    assert_eq!(out(ID), b"demo-tool\n", "nothing from record-result");
    // A start that fails at once: record-result runs through systemd's
    // output path too, and the file stays empty. (Refused, it writes
    // nothing either: `record_result_outside_its_unit_refused`.)
    std::fs::write(r.p("stub/mode"), "fail-now").unwrap();
    assert_eq!(state(&r.act(ID2, &["demo-tool"])), State::Started);
    wait_for("the unit to go", || !r.unit_loaded(ID2));
    assert_eq!(state(&r.status(ID2)), State::Ended);
    let file = r.p(&format!("var/lib/update-desk/requests/{ID2}.out"));
    assert_eq!(std::fs::read(&file).unwrap(), b"", "the file stays empty");
    let status = std::fs::read_to_string(r.p("stub/post.status")).unwrap();
    assert!(
        status.contains(&format!("ud-req-{ID2}.service 0")),
        "{status}"
    );
}

/// systemd starts the unit's command with the manager's environment, not
/// `systemd-run`'s: the action still runs with exactly the fixed one
/// (review P145-C3).
#[test]
fn action_runs_with_the_fixed_environment_despite_the_manager() {
    let r = root_or_skip!();
    std::fs::write(r.p("stub/mode"), "run-now").unwrap();
    assert_eq!(state(&r.act(ID, &["demo-tool"])), State::Started);
    let actions = r.calls("true");
    assert_eq!(actions.len(), 1, "the action ran once");
    let (args, env) = &actions[0];
    assert_eq!(args, &vec!["demo-tool".to_owned()]);
    assert_eq!(
        env,
        &vec![
            ("LC_ALL".to_owned(), "C".to_owned()),
            (
                "PATH".to_owned(),
                "/usr/sbin:/usr/bin:/sbin:/bin".to_owned()
            ),
        ],
        "none of the manager's PATH, locale or variables reach the action"
    );
    // `env` is checked like every executable the wrapper names. Each root
    // hard-links the shared `env`, so it is replaced by a private copy
    // first: changing the shared inode's mode would make `env` insecure in
    // every root running at the same time.
    let bytes = std::fs::read(r.p("usr/bin/env")).unwrap();
    std::fs::remove_file(r.p("usr/bin/env")).unwrap();
    std::fs::write(r.p("usr/bin/env"), bytes).unwrap();
    set_mode(&r.p("usr/bin/env"), 0o775);
    let a = r.act(ID2, &[]);
    assert_eq!(refused(&a), Refusal::InsecurePath);
    assert_eq!(a.refused.unwrap().detail.as_deref(), Some("/usr/bin/env"));
    set_mode(&r.p("usr/bin/env"), 0o755);
}

/// `systemctl stop` failing or timing out after the result was recorded,
/// the unit still loaded: `cancel` says *running*, not *stopped after
/// start*, until the unit is gone (review P145-C2).
#[test]
fn cancel_with_a_failed_stop_reads_running_until_the_unit_is_gone() {
    let r = root_or_skip!();
    std::fs::write(r.p("stub/stop-mode"), "fail-keep-loaded").unwrap();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    let reply = r.cancel(ID).reply.unwrap();
    assert_eq!(reply.state, State::Running);
    assert!(reply.cancel_requested);
    assert_eq!(
        reply.result.as_ref().map(|r| r.service_result.as_str()),
        Some("success"),
        "the result is already recorded: {reply:?}"
    );
    assert_eq!(state(&r.status(ID)), State::Running);
    r.unload(ID);
    assert_eq!(state(&r.status(ID)), State::StoppedAfterStart);
    assert_eq!(state(&r.cancel(ID)), State::StoppedAfterStart);
}

/// The test build carries the marker Part E's bundle step looks for
/// (review P145-C6); the release check is that it is absent.
#[test]
fn test_build_carries_the_hooks_marker() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_ud-root")).unwrap();
    let mark = b"UD-ROOT-TEST-HOOKS-BUILT";
    assert!(bytes.windows(mark.len()).any(|w| w == mark));
}

// --- the unit check (PLAN Task 27 Part C1) ---
//
// Through the test driver `/usr/bin/ud-root-unit-check`, which calls
// `ud_root::units::unit_check` and `live_check` as root in the synthetic
// root, with the recording stubs for `dpkg-query`, `dpkg-deb` and
// `systemctl`. Unit trees are written into the root; a downloaded package
// is a plain tar archive that the stub `dpkg-deb --fsys-tarfile` returns.

/// dpkg's whole database, one package a line, as `apt::statuses` reads
/// it (review P163-C2, P164-C1, P165-C1): `<pkg>\t<version>\t<abbrev>`
/// lines get empty pending and awaited trigger lists and no `Provides`;
/// five-field lines get no `Provides`; and every line gets the package's
/// own name as its `binary:Package`.
fn db(rows: &str) -> String {
    rows.lines()
        .map(|l| {
            let mut f: Vec<String> = l.split('\t').map(str::to_owned).collect();
            if f.len() < 7 {
                let name = f[0].clone();
                f.resize(6, String::new());
                f.push(name);
            }
            for items in &mut f[3..5] {
                if !items.is_empty() {
                    items.insert(0, ' ');
                }
            }
            format!("{}\n", f.join("\t"))
        })
        .collect()
}

/// The status query `apt::statuses` runs.
const ALL_QUERY: [&str; 2] = [
    "--show",
    "--showformat=${Package}\\t${Version}\\t${db:Status-Abbrev}\\t${Triggers-Pending}\\t${Triggers-Awaited}\\t${Provides}\\t${binary:Package}\\t${Architecture}\\n",
];

const SAFE: &str = "[Unit]\nDescription=demo\n\n[Service]\nExecStart=/usr/bin/demo\n";
const REBOOT: &str =
    "[Unit]\nDescription=demo\nFailureAction=reboot\n\n[Service]\nExecStart=/usr/bin/demo\n";
const GUARD: &str = "[Unit]\nFailureAction=none\n";
const REBOOT_TARGET: &str = "[Unit]\nDescription=Reboot\nDefaultDependencies=no\nRequires=systemd-reboot.service\nAfter=systemd-reboot.service\nAllowIsolate=yes\nJobTimeoutSec=30min\nJobTimeoutAction=reboot-force\n\n[Install]\nAlias=ctrl-alt-del.target\n";
const FIXED_ENV: [(&str, &str); 2] = [("LC_ALL", "C"), ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")];
const SHOW_PROPS: &str = "--property=Id,Names,LoadState,NeedDaemonReload,FragmentPath,DropInPaths,SuccessAction,FailureAction,StartLimitAction,JobTimeoutAction,Requires,Wants,BindsTo,OnFailure,OnSuccess,Upholds,Triggers";

/// A tar entry for a synthetic package.
enum T<'a> {
    F(&'a str, &'a str),
    D(&'a str),
    L(&'a str, &'a str),
    H(&'a str, &'a str),
    Dev(&'a str),
    /// A link with this owner's uid and user name.
    Lo(&'a str, &'a str, u32, &'a str),
    /// A directory with this mode, owner uid and user name.
    Dx(&'a str, u32, u32, &'a str),
}

/// A POSIX ustar archive of `entries`, as `dpkg-deb --fsys-tarfile` would
/// stream it.
fn tar(entries: &[T<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        let (name, flag, data, link): (&str, u8, &[u8], &str) = match e {
            T::F(n, d) => (n, b'0', d.as_bytes(), ""),
            T::D(n) | T::Dx(n, _, _, _) => (n, b'5', b"", ""),
            T::L(n, t) | T::Lo(n, t, _, _) => (n, b'2', b"", t),
            T::H(n, t) => (n, b'1', b"", t),
            T::Dev(n) => (n, b'3', b"", ""),
        };
        let (uid, uname) = match e {
            T::Lo(_, _, u, n) | T::Dx(_, _, u, n) => (*u, *n),
            _ => (0, ""),
        };
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let mode = match e {
            T::Dx(_, m, _, _) => *m,
            _ => 0o644,
        };
        h[100..108].copy_from_slice(format!("{mode:07o}\0").as_bytes());
        h[108..116].copy_from_slice(format!("{uid:07o}\0").as_bytes());
        h[116..124].copy_from_slice(b"0000000\0");
        h[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        h[265..265 + uname.len()].copy_from_slice(uname.as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[156] = flag;
        h[157..157 + link.len()].copy_from_slice(link.as_bytes());
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out.resize(out.len().div_ceil(10240) * 10240, 0);
    out
}

/// A `systemctl show` block for `id`: loaded, safe and current, its
/// fragment in `/usr/lib/systemd/system`, with `extra` replacing defaults.
fn block(id: &str, extra: &[(&str, &str)]) -> String {
    let fragment = format!("/usr/lib/systemd/system/{id}");
    let mut props: Vec<(&str, String)> = vec![
        ("Id", id.to_owned()),
        ("Names", id.to_owned()),
        ("LoadState", "loaded".into()),
        ("NeedDaemonReload", "no".into()),
        ("FragmentPath", fragment),
        ("DropInPaths", String::new()),
        ("SuccessAction", "none".into()),
        ("FailureAction", "none".into()),
        ("StartLimitAction", "none".into()),
        ("JobTimeoutAction", "none".into()),
        ("Requires", String::new()),
        ("Wants", String::new()),
        ("BindsTo", String::new()),
        ("OnFailure", String::new()),
        ("OnSuccess", String::new()),
        ("Upholds", String::new()),
        ("Triggers", String::new()),
    ];
    for (k, v) in extra {
        for p in props.iter_mut().filter(|p| p.0 == *k) {
            p.1 = (*v).to_owned();
        }
    }
    props.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

/// An effect: package, installed version, candidate version.
type Eff<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

impl Root {
    fn dirs_for(&self, p: &Path) {
        let parent = p.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        let mut d = parent;
        while d != self.root {
            set_mode(d, 0o755);
            d = d.parent().unwrap();
        }
    }

    /// Writes `text` at `inside` (mode 0644), making its directories (0755).
    fn put(&self, inside: &str, text: &str) {
        let p = self.p(inside);
        self.dirs_for(&p);
        std::fs::write(&p, text).unwrap();
        set_mode(&p, 0o644);
    }

    /// dpkg's whole database as the stub `dpkg-query` prints it ([`db`]).
    fn put_db(&self, inside: &str, rows: &str) {
        self.put(inside, &db(rows));
    }

    fn link(&self, inside: &str, target: &str) {
        let p = self.p(inside);
        self.dirs_for(&p);
        std::os::unix::fs::symlink(target, &p).unwrap();
    }

    /// dpkg knows `pkg` installed at `version`, with `files`.
    fn installed(&self, pkg: &str, version: &str, files: &[&str]) {
        self.put(
            &format!("stub/dpkg/{pkg}/status"),
            &format!("{pkg}\t{version}\tii \n"),
        );
        let mut list = String::from("/.\n");
        for f in files {
            list.push_str(f);
            list.push('\n');
        }
        self.put(&format!("stub/dpkg/{pkg}/list"), &list);
    }

    /// `pkg`'s `md5sums`: the sums of the files now at `paths`.
    fn md5sums(&self, pkg: &str, paths: &[&str]) {
        let mut text = String::new();
        for p in paths {
            let out = Command::new("md5sum").arg(self.p(p)).output().unwrap();
            let sum = String::from_utf8(out.stdout).unwrap();
            text.push_str(&format!("{}  {}\n", &sum[..32], p.trim_start_matches('/')));
        }
        self.put(&format!("stub/dpkg/{pkg}/md5sums"), &text);
    }

    /// A downloaded package: a plain tar of `entries`, its identity beside
    /// it for the stub's `--show`. Its path in the root.
    fn deb(&self, pkg: &str, version: &str, entries: &[T<'_>]) -> String {
        let inside = format!("/var/cache/apt/archives/{pkg}_{version}_all.deb");
        let p = self.p(&inside);
        self.dirs_for(&p);
        std::fs::write(&p, tar(entries)).unwrap();
        set_mode(&p, 0o644);
        self.put(&format!("{inside}.control"), &format!("{pkg}\t{version}\n"));
        inside
    }

    /// Undoes the harness's merged `/usr`: `/lib` absent, or a real,
    /// empty directory (the libraries stay under `/usr/lib`, which the
    /// loader also searches).
    fn unmerge(&self, real_dir: bool) {
        std::fs::remove_file(self.p("/lib")).unwrap();
        if real_dir {
            std::fs::create_dir(self.p("/lib")).unwrap();
            set_mode(&self.p("/lib"), 0o755);
        }
    }

    fn shows(&self, unit: &str, block: &str) {
        self.put(&format!("stub/show/{unit}"), block);
    }

    fn driver(&self, request: &Value) -> Value {
        let child = self.spawn(
            &["/usr/bin/ud-root-unit-check"],
            &[],
            request.to_string().as_bytes(),
        );
        let out = child.wait_with_output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
            panic!(
                "driver output: {} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        })
    }

    fn plan(&self, effects: &[Eff<'_>], debs: &[(&str, &str, &str)]) -> Value {
        let effects: Vec<Value> = effects
            .iter()
            .map(|(p, i, c)| serde_json::json!({"package": p, "installed": i, "candidate": c}))
            .collect();
        let debs: Vec<Value> = debs
            .iter()
            .map(|(p, v, path)| serde_json::json!({"package": p, "version": v, "path": path}))
            .collect();
        self.driver(&serde_json::json!({"mode": "plan", "effects": effects, "debs": debs}))
    }

    fn live(&self, units: &[&str]) -> Value {
        self.driver(&serde_json::json!({"mode": "live", "units": units}))
    }

    /// A new package `pkg` 1.0 whose download ships `entries`: the plan.
    fn plan_new(&self, pkg: &str, entries: &[T<'_>]) -> Value {
        let deb = self.deb(pkg, "1.0", entries);
        self.plan(&[(pkg, None, Some("1.0"))], &[(pkg, "1.0", &deb)])
    }
}

/// `(code, path, source)` of a refused check.
fn refusal(v: &Value) -> (String, Option<String>, String) {
    let r = v
        .get("refused")
        .unwrap_or_else(|| panic!("not refused: {v}"));
    (
        r["code"].as_str().unwrap().to_owned(),
        r["path"].as_str().map(str::to_owned),
        r["source"].as_str().unwrap().to_owned(),
    )
}

fn passed(v: &Value) -> &Value {
    v.get("ok").unwrap_or_else(|| panic!("refused: {v}"))
}

fn code(v: &Value) -> String {
    refusal(v).0
}

fn fixed_env() -> Vec<(String, String)> {
    FIXED_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

const UNIT: &str = "/usr/lib/systemd/system/demo-svc.service";
const UNIT_IN_DEB: &str = "./usr/lib/systemd/system/demo-svc.service";

#[test]
fn candidate_unit_with_reboot_action_refused_by_plan() {
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    r.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
    let deb = r.deb(
        "demo-svc",
        "1.1-1",
        &[
            T::D("./"),
            T::D("./usr/"),
            T::F(UNIT_IN_DEB, REBOOT),
            T::F("./usr/bin/demo", "binary"),
        ],
    );
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    // What the check asked dpkg, exactly, each with the fixed environment.
    let q = r.calls("dpkg-query");
    assert_eq!(
        q[0].0,
        [
            "--show",
            "--showformat=${Package}\\t${Version}\\t${db:Status-Abbrev}\\t${Architecture}\\n",
            "demo-svc"
        ]
    );
    assert_eq!(q[1].0, ["--listfiles", "demo-svc"]);
    let d = r.calls("dpkg-deb");
    assert_eq!(
        d.iter().map(|c| c.0.clone()).collect::<Vec<_>>(),
        [
            vec![
                "--show".to_owned(),
                "--showformat=${Package}\\t${Version}\\n".to_owned(),
                deb.clone()
            ],
            vec!["--fsys-tarfile".to_owned(), deb.clone()],
            vec!["--ctrl-tarfile".to_owned(), deb.clone()],
        ]
    );
    for (_, env) in q.iter().chain(&d) {
        assert_eq!(env, &fixed_env());
    }

    // The same upgrade with a safe candidate passes; its dependency outside
    // the set is read through `systemctl show`.
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    r.installed("demo-svc", "1.0-1", &[UNIT]);
    let deb = r.deb(
        "demo-svc",
        "1.1-1",
        &[T::F(
            UNIT_IN_DEB,
            "[Unit]\nWants=demo-dep.service\n[Service]\nExecStart=/usr/bin/demo\n",
        )],
    );
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    let ok = passed(&v);
    assert_eq!(ok["units"], serde_json::json!(["demo-svc.service"]));
    assert_eq!(ok["shown"], 1);
    let s = r.calls("systemctl");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].0, ["show", SHOW_PROPS, "--", "demo-dep.service"]);
    assert_eq!(s[0].1, fixed_env());
}

#[test]
fn existing_drop_in_adding_reboot_action_refused() {
    // The candidate unit's own drop-in.
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    r.installed("demo-svc", "1.0-1", &[UNIT]);
    let drop = "/etc/systemd/system/demo-svc.service.d/override.conf";
    r.put(drop, "[Unit]\nFailureAction=reboot\n");
    let deb = r.deb("demo-svc", "1.1-1", &[T::F(UNIT_IN_DEB, SAFE)]);
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(drop.into()),
            "disk".into()
        )
    );

    // Its template's drop-in, and a drop-in of one of its instances.
    for drop in [
        "/run/systemd/system/demo-w@.service.d/x.conf",
        "/etc/systemd/system/demo-w@a.service.d/x.conf",
    ] {
        let r = root_or_skip!();
        r.put(drop, "[Unit]\nJobTimeoutAction=reboot-force\n");
        let v = r.plan_new(
            "demo-w",
            &[T::F("./usr/lib/systemd/system/demo-w@.service", SAFE)],
        );
        assert_eq!(
            refusal(&v),
            (
                "unit_reboot_action".into(),
                Some(drop.into()),
                "disk".into()
            ),
            "{drop}"
        );
    }

    // A type-wide drop-in, with the legacy `[Service]` spelling.
    let r = root_or_skip!();
    let drop = "/usr/lib/systemd/system/service.d/limits.conf";
    r.put(drop, "[Service]\nStartLimitAction=reboot\n");
    let v = r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]);
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(drop.into()),
            "disk".into()
        )
    );
}

#[test]
fn socket_and_template_files_on_search_path_checked() {
    let pkg = [
        T::F(
            "./usr/lib/systemd/system/demo-sock.socket",
            "[Socket]\nListenStream=1234\nAccept=yes\n",
        ),
        T::F("./usr/lib/systemd/system/demo-sock@.service", SAFE),
    ];
    let r = root_or_skip!();
    let ok = r.plan_new("demo-sock", &pkg);
    // The socket's implicit `demo-sock.service` is a dependency, read
    // through `systemctl show`; its per-connection template is affected.
    assert_eq!(
        passed(&ok)["units"],
        serde_json::json!(["demo-sock.socket", "demo-sock@.service"])
    );
    assert_eq!(passed(&ok)["shown"], 1);
    for (path, text) in [
        (
            "/usr/local/lib/systemd/system/demo-sock@.service.d/limit.conf",
            "[Unit]\nStartLimitAction=reboot\n",
        ),
        (
            "/etc/systemd/system/socket.d/all.conf",
            "[Unit]\nFailureAction=poweroff\n",
        ),
        ("/etc/systemd/system/demo-sock@7.service", REBOOT),
        (
            "/run/systemd/system/demo-sock.socket.d/x.conf",
            "[Unit]\nSuccessAction=reboot-force\n",
        ),
    ] {
        let r = root_or_skip!();
        r.put(path, text);
        let v = r.plan_new("demo-sock", &pkg);
        assert_eq!(
            refusal(&v),
            (
                "unit_reboot_action".into(),
                Some(path.into()),
                "disk".into()
            ),
            "{path}"
        );
    }
    // A socket's implicit service, outside the set, read through
    // `systemctl show`.
    let r = root_or_skip!();
    r.shows(
        "demo-trig.service",
        &block("demo-trig.service", &[("FailureAction", "reboot")]),
    );
    let v = r.plan_new(
        "demo-trig",
        &[T::F(
            "./usr/lib/systemd/system/demo-trig.socket",
            "[Socket]\nListenStream=1235\n",
        )],
    );
    assert_eq!(
        refusal(&v),
        ("unit_reboot_action".into(), None, "system".into())
    );
}

#[test]
fn unsafe_unit_file_refused_even_with_protective_drop_in() {
    let r = root_or_skip!();
    r.put("/etc/systemd/system/demo-svc.service.d/guard.conf", GUARD);
    let v = r.plan_new(
        "demo-svc",
        &[
            T::F(UNIT_IN_DEB, REBOOT),
            T::F(
                "./usr/lib/systemd/system/demo-svc.service.d/zz-guard.conf",
                GUARD,
            ),
        ],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
}

#[test]
fn protective_drop_in_removed_by_new_version_refused() {
    let r = root_or_skip!();
    let guard = "/usr/lib/systemd/system/demo-svc.service.d/guard.conf";
    r.put(UNIT, REBOOT);
    r.put(guard, GUARD);
    r.installed("demo-svc", "1.0-1", &[UNIT, guard]);
    // 1.1 drops the guard: while apt unpacks, the unit is live without it.
    let deb = r.deb("demo-svc", "1.1-1", &[T::F(UNIT_IN_DEB, REBOOT)]);
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(UNIT.into()),
            "disk".into()
        )
    );
}

#[test]
fn unsafe_unit_of_unchanged_package_refused() {
    let r = root_or_skip!();
    // `demo-base`, outside the effect set, owns an unsafe unit.
    let base = "/usr/lib/systemd/system/demo-base.service";
    r.put(base, REBOOT);
    r.installed("demo-base", "1.0", &[base]);
    // `demo-guard` 1.0 guards it; 1.1 removes the guard.
    let guard = "/etc/systemd/system/demo-base.service.d/guard.conf";
    r.put(guard, GUARD);
    r.installed("demo-guard", "1.0", &[guard]);
    let deb = r.deb(
        "demo-guard",
        "1.1",
        &[T::F("./usr/share/doc/demo-guard/README", "gone")],
    );
    let v = r.plan(
        &[("demo-guard", Some("1.0"), Some("1.1"))],
        &[("demo-guard", "1.1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(base.into()),
            "disk".into()
        )
    );
    // `demo-base` itself was never asked about.
    assert!(
        r.calls("dpkg-query")
            .iter()
            .all(|c| !c.0.contains(&"demo-base".to_owned()))
    );
}

/// An installed-only list with nothing downloaded, as `apt-repair`'s
/// configure-only plan and each trigger recipient (review P162-C1) are
/// judged: the package's files as on disk, its units in the result.
#[test]
fn installed_only_list_without_downloads_checked() {
    let r = root_or_skip!();
    let unit = "/usr/lib/systemd/system/demo-consumer.service";
    r.put(unit, SAFE);
    r.installed("demo-consumer", "2.0-1", &[unit]);
    let v = r.plan(&[("demo-consumer", Some("2.0-1"), None)], &[]);
    let units = passed(&v)["units"].as_array().unwrap().clone();
    assert!(units.iter().any(|u| u == "demo-consumer.service"), "{v}");
    let r = root_or_skip!();
    r.put(unit, REBOOT);
    r.installed("demo-consumer", "2.0-1", &[unit]);
    let v = r.plan(&[("demo-consumer", Some("2.0-1"), None)], &[]);
    let (code, path, _) = refusal(&v);
    assert_eq!(
        (code.as_str(), path.as_deref()),
        ("unit_reboot_action", Some(unit))
    );
}

#[test]
fn unsafe_full_override_in_etc_refused() {
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    r.installed("demo-svc", "1.0-1", &[UNIT]);
    let full = "/etc/systemd/system/demo-svc.service";
    r.put(full, REBOOT);
    let deb = r.deb("demo-svc", "1.1-1", &[T::F(UNIT_IN_DEB, SAFE)]);
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(full.into()),
            "disk".into()
        )
    );
}

#[test]
fn package_shipping_generator_refused() {
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-gen",
        &[
            T::D("./usr/lib/systemd/system-generators/"),
            T::F(
                "./usr/lib/systemd/system-generators/demo-generator",
                "#!/bin/sh\n",
            ),
        ],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_generator".into(),
            Some("/usr/lib/systemd/system-generators/demo-generator".into()),
            "candidate:demo-gen".into()
        )
    );
    // The directory alone, and a masked generator, are no generators.
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-gen",
        &[
            T::D("./usr/lib/systemd/system-generators/"),
            T::L("./etc/systemd/system-generators/demo-masked", "/dev/null"),
        ],
    );
    passed(&v);
    // An installed version's generator, as it is on disk, refuses even its
    // removal.
    let r = root_or_skip!();
    let generator = "/usr/lib/systemd/system-generators/demo-gen2";
    r.put(generator, "#!/bin/sh\n");
    r.installed(
        "demo-gen2",
        "1.0",
        &["/usr/lib/systemd/system-generators", generator],
    );
    let v = r.plan(&[("demo-gen2", Some("1.0"), None)], &[]);
    assert_eq!(
        refusal(&v),
        (
            "unit_generator".into(),
            Some(generator.into()),
            "package:demo-gen2".into()
        )
    );
}

#[test]
fn generator_from_other_package_refused() {
    let generator = "/usr/lib/systemd/system-generators/systemd-fstab-generator";
    let setup = |r: &Root| -> String {
        r.put(generator, "ELF");
        r.installed("systemd", "257.1-1", &[generator]);
        r.deb(
            "systemd",
            "257.2-1",
            &[T::F(
                "./usr/lib/systemd/system-generators/systemd-fstab-generator",
                "ELF2",
            )],
        )
    };
    // systemd's own generators, installed and downloaded: the bounded rule.
    let r = root_or_skip!();
    let sd = setup(&r);
    let v = r.plan(
        &[("systemd", Some("257.1-1"), Some("257.2-1"))],
        &[("systemd", "257.2-1", &sd)],
    );
    passed(&v);
    // Another package's, in the same effect set: refused.
    let r = root_or_skip!();
    let sd = setup(&r);
    let extra = r.deb(
        "demo-extra",
        "1.0",
        &[T::F(
            "./etc/systemd/system-generators/demo-extra-generator",
            "#!/bin/sh\n",
        )],
    );
    let v = r.plan(
        &[
            ("demo-extra", None, Some("1.0")),
            ("systemd", Some("257.1-1"), Some("257.2-1")),
        ],
        &[("demo-extra", "1.0", &extra), ("systemd", "257.2-1", &sd)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_generator".into(),
            Some("/etc/systemd/system-generators/demo-extra-generator".into()),
            "candidate:demo-extra".into()
        )
    );
}

const REBOOT_UNIT: &str = "/usr/lib/systemd/system/reboot.target";

/// systemd 257.1-1 installed with an unmodified `reboot.target` and its
/// `md5sums`; 257.2-1 downloaded with its own.
fn systemd_upgrade(r: &Root) -> String {
    r.put(REBOOT_UNIT, REBOOT_TARGET);
    r.installed("systemd", "257.1-1", &[REBOOT_UNIT]);
    r.md5sums("systemd", &[REBOOT_UNIT]);
    r.deb(
        "systemd",
        "257.2-1",
        &[T::F(
            "./usr/lib/systemd/system/reboot.target",
            REBOOT_TARGET,
        )],
    )
}

fn plan_systemd(r: &Root, deb: &str) -> Value {
    r.plan(
        &[("systemd", Some("257.1-1"), Some("257.2-1"))],
        &[("systemd", "257.2-1", deb)],
    )
}

#[test]
fn modified_systemd_shutdown_unit_not_exempt() {
    let r = root_or_skip!();
    let deb = systemd_upgrade(&r);
    let v = plan_systemd(&r, &deb);
    // The exempt file's `Alias=ctrl-alt-del.target` is still read (review
    // P150-C2), so the alias is affected too.
    assert_eq!(
        passed(&v)["units"],
        serde_json::json!(["ctrl-alt-del.target", "reboot.target"])
    );
    assert!(
        r.calls("dpkg-query")
            .iter()
            .any(|c| c.0 == ["--control-show", "systemd", "md5sums"])
    );
    // Changed on disk after dpkg recorded it: judged like any unit file.
    let r = root_or_skip!();
    let deb = systemd_upgrade(&r);
    r.put(REBOOT_UNIT, &format!("{REBOOT_TARGET}# local\n"));
    let v = plan_systemd(&r, &deb);
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(REBOOT_UNIT.into()),
            "disk".into()
        )
    );
    // The same file in another package is not `systemd`'s.
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-shutdown",
        &[T::F(
            "./usr/lib/systemd/system/reboot.target",
            REBOOT_TARGET,
        )],
    );
    assert_eq!(code(&v), "unit_reboot_action");
}

#[test]
fn unmodified_shutdown_unit_passes_while_its_drop_ins_are_checked() {
    // Its alias reads the same exempt file.
    let r = root_or_skip!();
    let deb = systemd_upgrade(&r);
    r.link(
        "/usr/lib/systemd/system/ctrl-alt-del.target",
        "reboot.target",
    );
    // A protective setting in a drop-in is fine; so is an entry of its
    // `.wants/` that is itself safe (a boot splash's shutdown helper).
    r.put(
        "/etc/systemd/system/reboot.target.d/timeout.conf",
        "[Unit]\nJobTimeoutAction=none\n",
    );
    r.link(
        "/usr/lib/systemd/system/reboot.target.wants/demo-splash.service",
        "../demo-splash.service",
    );
    let v = plan_systemd(&r, &deb);
    let ok = passed(&v);
    assert_eq!(
        ok["units"],
        serde_json::json!(["ctrl-alt-del.target", "reboot.target"])
    );
    assert_eq!(ok["shown"], 1);
    // A drop-in giving it a dependency: refused, under its name or alias.
    for dir in ["reboot.target.d", "ctrl-alt-del.target.d"] {
        let r = root_or_skip!();
        let deb = systemd_upgrade(&r);
        r.link(
            "/usr/lib/systemd/system/ctrl-alt-del.target",
            "reboot.target",
        );
        let drop = format!("/etc/systemd/system/{dir}/helper.conf");
        r.put(&drop, "[Unit]\nWants=demo-helper.service\n");
        let v = plan_systemd(&r, &deb);
        assert_eq!(
            refusal(&v),
            (
                "unit_special_drop_in".into(),
                Some(drop.clone()),
                "disk".into()
            ),
            "{dir}"
        );
    }
    // A drop-in setting an action: refused as any file would be.
    let r = root_or_skip!();
    let deb = systemd_upgrade(&r);
    r.put(
        "/run/systemd/system/reboot.target.d/x.conf",
        "[Unit]\nSuccessAction=reboot\n",
    );
    assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_action");
}

#[test]
fn masks_are_safe_alone_and_hide_nothing() {
    let r = root_or_skip!();
    r.link("/etc/systemd/system/demo-svc.service", "/dev/null");
    r.link("/etc/systemd/system/demo-svc.service.d/x.conf", "/dev/null");
    r.put("/run/systemd/system/demo-svc.service.d/empty.conf", "");
    let v = r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]);
    passed(&v);
    // A mask in `/etc` does not make the unsafe file below it safe.
    let r = root_or_skip!();
    r.link("/etc/systemd/system/demo-svc.service", "/dev/null");
    r.put(UNIT, REBOOT);
    r.installed("demo-svc", "1.0-1", &[UNIT]);
    let deb = r.deb("demo-svc", "1.1-1", &[T::F(UNIT_IN_DEB, SAFE)]);
    let v = r.plan(
        &[("demo-svc", Some("1.0-1"), Some("1.1-1"))],
        &[("demo-svc", "1.1-1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(UNIT.into()),
            "disk".into()
        )
    );
}

#[test]
fn dependency_on_reboot_target_refused() {
    for unit in [
        "[Unit]\nWants=reboot.target\n",
        "[Unit]\nOnFailure=poweroff.target\n",
        "[Unit]\nRequires=demo-a.service \\\n  halt.target\n",
        "[Unit]\nBindTo=kexec.target\n",
        "[Unit]\nUpholds=systemd-poweroff.service\n",
        "[Install]\nAlso=systemd-reboot.service\n",
        // An alias of a reboot target on the host.
        "[Unit]\nRequires=runlevel6.target\n",
    ] {
        let r = root_or_skip!();
        r.link("/usr/lib/systemd/system/runlevel6.target", "reboot.target");
        let v = r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, unit)]);
        assert_eq!(
            refusal(&v),
            (
                "unit_reboot_dependency".into(),
                Some(UNIT.into()),
                "candidate:demo-svc".into()
            ),
            "{unit}"
        );
    }
    // A `.wants/` entry the package ships.
    let r = root_or_skip!();
    let entry = "./usr/lib/systemd/system/demo-svc.service.wants/halt.target";
    let v = r.plan_new(
        "demo-svc",
        &[T::F(UNIT_IN_DEB, SAFE), T::L(entry, "../halt.target")],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_dependency".into(),
            Some(entry.trim_start_matches('.').into()),
            "candidate:demo-svc".into()
        )
    );
    // A template whose instance could name a shutdown unit.
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-w",
        &[T::F(
            "./usr/lib/systemd/system/demo-w@.service",
            "[Unit]\nWants=%i.service\n",
        )],
    );
    assert_eq!(code(&v), "unit_reboot_dependency");
    // Ordering, conflicts and an instance-bound device are no such
    // dependency.
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-w",
        &[T::F(
            "./usr/lib/systemd/system/demo-w@.service",
            "[Unit]\nConflicts=reboot.target\nBefore=reboot.target\nAfter=poweroff.target\nBindsTo=dev-%i.device\nRequires=demo-helper@%i.service\n",
        )],
    );
    passed(&v);
}

#[test]
fn dependency_on_unsafe_unit_outside_the_set_refused() {
    let plan = |r: &Root| {
        r.plan_new(
            "demo-svc",
            &[T::F(
                UNIT_IN_DEB,
                "[Unit]\nWants=demo-other.service\n[Service]\nExecStart=/usr/bin/demo\n",
            )],
        )
    };
    // Review P286-C1: outside the affected set, a reboot or shutdown action
    // is `unit_reboot_action` and a reboot target or shutdown unit, at any
    // depth, `unit_reboot_dependency`, both approval refusals.
    for (blocks, want) in [
        (
            vec![block("demo-other.service", &[("FailureAction", "reboot")])],
            "unit_reboot_action",
        ),
        (
            vec![
                block("demo-other.service", &[("Wants", "demo-third.service")]),
                block("demo-third.service", &[("SuccessAction", "poweroff")]),
            ],
            "unit_reboot_action",
        ),
        (
            vec![block(
                "demo-other.service",
                &[("OnFailure", "reboot.target")],
            )],
            "unit_reboot_dependency",
        ),
        (
            vec![
                block("demo-other.service", &[("Wants", "demo-third.service")]),
                block("demo-third.service", &[("Requires", "poweroff.target")]),
            ],
            "unit_reboot_dependency",
        ),
        (
            vec![
                block("demo-other.service", &[("Wants", "demo-third.service")]),
                block(
                    "demo-third.service",
                    &[("Names", "demo-third.service systemd-reboot.service")],
                ),
            ],
            "unit_reboot_dependency",
        ),
        (
            vec![block(
                "demo-other.service",
                &[("Names", "demo-other.service systemd-poweroff.service")],
            )],
            "unit_reboot_dependency",
        ),
        (
            vec![block("demo-other.service", &[("NeedDaemonReload", "yes")])],
            "unit_view_stale",
        ),
        (
            vec![block("demo-other.service", &[("LoadState", "bad-setting")])],
            "unit_load_error",
        ),
    ] {
        let r = root_or_skip!();
        for b in &blocks {
            let id = b
                .lines()
                .next()
                .unwrap()
                .trim_start_matches("Id=")
                .to_owned();
            r.shows(&id, b);
        }
        assert_eq!(code(&plan(&r)), want, "{blocks:?}");
        let (_, path, _) = refusal(&plan(&r));
        assert_eq!(path.as_deref(), Some(UNIT));
        assert_eq!(
            ud_root_proto::reply::APPROVAL_REFUSALS
                .iter()
                .any(|c| c.as_str() == want),
            want.starts_with("unit_reboot_"),
            "{want}"
        );
    }
    // Safe, transitively: two units read, in two calls.
    let r = root_or_skip!();
    r.shows(
        "demo-other.service",
        &block("demo-other.service", &[("Wants", "demo-third.service")]),
    );
    r.shows("demo-third.service", &block("demo-third.service", &[]));
    assert_eq!(passed(&plan(&r))["shown"], 2);
    let s = r.calls("systemctl");
    assert_eq!(s[1].0, ["show", SHOW_PROPS, "--", "demo-third.service"]);
    // `systemctl` failing.
    let r = root_or_skip!();
    r.put("/stub/show-fails", "");
    assert_eq!(code(&plan(&r)), "unit_query_failed");
}

#[test]
fn dash_prefix_parents_checked() {
    for drop in [
        "/etc/systemd/system/demo-a-.service.d/x.conf",
        "/etc/systemd/system/demo-.service.d/x.conf",
    ] {
        let r = root_or_skip!();
        r.put(drop, "[Unit]\nFailureAction=reboot\n");
        let v = r.plan_new(
            "demo-a-b",
            &[T::F("./usr/lib/systemd/system/demo-a-b.service", SAFE)],
        );
        assert_eq!(
            refusal(&v),
            (
                "unit_reboot_action".into(),
                Some(drop.into()),
                "disk".into()
            ),
            "{drop}"
        );
    }
    // A package's dash-prefix drop-in reaches every unit below the prefix.
    let r = root_or_skip!();
    let other = "/etc/systemd/system/demo-x-y.service";
    r.put(other, REBOOT);
    let v = r.plan_new(
        "demo-pre",
        &[T::F(
            "./usr/lib/systemd/system/demo-x-.service.d/10-nice.conf",
            "[Service]\nNice=5\n",
        )],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(other.into()),
            "disk".into()
        )
    );
}

#[test]
fn package_identity_versions_and_archive_entries_checked() {
    let new = |r: &Root, entries: &[T<'_>]| r.plan_new("demo-svc", entries);
    // The download is not the effect set's version.
    let r = root_or_skip!();
    let deb = r.deb("demo-svc", "1.0", &[T::F(UNIT_IN_DEB, SAFE)]);
    r.put(&format!("{deb}.control"), "demo-svc\t9.9\n");
    let v = r.plan(
        &[("demo-svc", None, Some("1.0"))],
        &[("demo-svc", "1.0", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "deb_mismatch".into(),
            Some(deb.clone()),
            "candidate:demo-svc".into()
        )
    );
    // dpkg's installed version is not the effect set's.
    let r = root_or_skip!();
    r.installed("demo-svc", "0.9", &[]);
    let deb = r.deb("demo-svc", "1.1", &[T::F(UNIT_IN_DEB, SAFE)]);
    let v = r.plan(
        &[("demo-svc", Some("1.0"), Some("1.1"))],
        &[("demo-svc", "1.1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        ("installed_mismatch".into(), None, "package:demo-svc".into())
    );
    // Odd archive entries.
    let r = root_or_skip!();
    let v = new(
        &r,
        &[
            T::F("./usr/bin/demo", "x"),
            T::H(UNIT_IN_DEB, "./usr/bin/demo"),
        ],
    );
    assert_eq!(
        refusal(&v),
        (
            "deb_unreadable".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    for entries in [
        vec![T::Dev("./dev/demo")],
        vec![T::F("../etc/demo", "x")],
        vec![T::F("/etc/demo", "x")],
    ] {
        let r = root_or_skip!();
        assert_eq!(code(&new(&r, &entries)), "deb_unreadable");
    }
    // A truncated download.
    let r = root_or_skip!();
    let deb = r.deb("demo-svc", "1.0", &[T::F(UNIT_IN_DEB, SAFE)]);
    let p = r.p(&deb);
    let bytes = std::fs::read(&p).unwrap();
    std::fs::write(&p, &bytes[..700]).unwrap();
    let v = r.plan(
        &[("demo-svc", None, Some("1.0"))],
        &[("demo-svc", "1.0", &deb)],
    );
    assert_eq!(code(&v), "deb_unreadable");
    // A unit file the parser cannot read completely.
    let r = root_or_skip!();
    let v = new(
        &r,
        &[T::F(UNIT_IN_DEB, "[Unit]\n.include /etc/other.service\n")],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_unreadable".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    // A group-writable download, and a group-writable `dpkg-deb`.
    let r = root_or_skip!();
    let deb = r.deb("demo-svc", "1.0", &[T::F(UNIT_IN_DEB, SAFE)]);
    set_mode(&r.p(&deb), 0o664);
    let v = r.plan(
        &[("demo-svc", None, Some("1.0"))],
        &[("demo-svc", "1.0", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "insecure_path".into(),
            Some(deb.clone()),
            "candidate:demo-svc".into()
        )
    );
    let r = root_or_skip!();
    let p = r.p("/usr/bin/dpkg-deb");
    std::fs::remove_file(&p).unwrap();
    std::fs::copy(&master().stub, &p).unwrap();
    set_mode(&p, 0o775);
    let v = new(&r, &[T::F(UNIT_IN_DEB, SAFE)]);
    assert_eq!(
        refusal(&v),
        (
            "insecure_path".into(),
            Some("/usr/bin/dpkg-deb".into()),
            "system".into()
        )
    );
    assert!(r.calls("dpkg-deb").is_empty() && r.calls("dpkg-query").is_empty());
}

fn unsupported(v: &Value, path: &str, source: &str) {
    assert_eq!(
        refusal(v),
        (
            "unit_link_unsupported".into(),
            Some(path.into()),
            source.into()
        ),
        "{path}"
    );
}

/// A drop-in or dependency directory that is a link is refused before
/// anything is judged (review P151), naming it; so is a unit-named link to
/// a directory.
#[test]
fn directory_link_on_search_path_refused() {
    for (link, target) in [
        ("/etc/systemd/system/demo-svc.service.d", "/opt/demo/d"),
        ("/etc/systemd/system/demo-svc.service.wants", "/opt/demo/w"),
        (
            "/etc/systemd/system/demo-svc.service.d",
            "/usr/lib/systemd/system/demo-common.d",
        ),
        (
            "/etc/systemd/system/demo-dir.service",
            "/usr/lib/systemd/system/demo-dir.service",
        ),
    ] {
        let r = root_or_skip!();
        r.put("/opt/demo/d/x.conf", GUARD);
        r.put("/usr/lib/systemd/system/demo-common.d/x.conf", GUARD);
        r.put("/usr/lib/systemd/system/demo-dir.service/x", "");
        r.link(link, target);
        unsupported(
            &r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]),
            link,
            "disk",
        );
    }
}

#[test]
fn link_chain_refused() {
    // Each link alone is a standard form; the first leads to the second.
    let r = root_or_skip!();
    r.link(
        "/etc/systemd/system/demo-a.service",
        "/usr/lib/systemd/system/demo-b.service",
    );
    r.link("/usr/lib/systemd/system/demo-b.service", "demo-c.service");
    r.put("/usr/lib/systemd/system/demo-c.service", SAFE);
    unsupported(
        &r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]),
        "/etc/systemd/system/demo-a.service",
        "disk",
    );
}

#[test]
fn relative_or_outside_link_refused() {
    for (link, target) in [
        (
            "/etc/systemd/system/demo-svc.service",
            "/opt/demo/demo-svc.service",
        ),
        (
            "/etc/systemd/system/demo-svc.service",
            "../../../opt/demo/demo-svc.service",
        ),
        (
            "/etc/systemd/system/demo-svc.service",
            "../system/demo-svc.service",
        ),
        (
            "/etc/systemd/system/demo-svc.service",
            "/usr/lib/systemd/system/demo-svc.conf",
        ),
        (
            "/etc/systemd/system/demo-svc.service",
            "/usr/lib/systemd/user/demo-svc.service",
        ),
        (
            "/etc/systemd/system/multi-user.target.wants/demo-svc.service",
            "demo-svc.service",
        ),
        (
            "/etc/systemd/system/multi-user.target.wants/demo-svc.service",
            "../../demo-svc.service",
        ),
        (
            "/etc/systemd/system/README",
            "/usr/lib/systemd/system/demo-svc.service",
        ),
    ] {
        let r = root_or_skip!();
        r.put("/opt/demo/demo-svc.service", SAFE);
        r.link(link, target);
        unsupported(
            &r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]),
            link,
            "disk",
        );
    }
}

/// P150-C1's example is now refused outright: a drop-in is a file or a
/// mask, never a link elsewhere.
#[test]
fn linked_drop_in_refused() {
    for target in [
        "/usr/lib/systemd/system/shared.conf",
        "/usr/lib/systemd/system/demo-svc.service",
        "/opt/demo/shared.conf",
        "../shared.conf",
    ] {
        let r = root_or_skip!();
        let drop = "/etc/systemd/system/demo.service.d/x.conf";
        r.put("/usr/lib/systemd/system/shared.conf", GUARD);
        r.link(drop, target);
        unsupported(
            &r.plan_new(
                "demo-shared",
                &[T::F("./usr/share/doc/demo-shared/README", "")],
            ),
            drop,
            "disk",
        );
    }
}

#[test]
fn package_shipped_nonstandard_link_refused() {
    for (entries, at) in [
        (
            vec![T::L(
                "./usr/lib/systemd/system/demo-svc.service.d/x.conf",
                "/usr/lib/systemd/system/shared.conf",
            )],
            "/usr/lib/systemd/system/demo-svc.service.d/x.conf",
        ),
        (vec![T::L(UNIT_IN_DEB, "/opt/demo/demo-svc.service")], UNIT),
        (
            vec![T::L(
                "./usr/lib/systemd/system/demo-svc.service.d",
                "/opt/demo/d",
            )],
            "/usr/lib/systemd/system/demo-svc.service.d",
        ),
        (
            vec![
                T::L("./usr/lib/systemd/system/demo-a.service", "demo-b.service"),
                T::L("./usr/lib/systemd/system/demo-b.service", "demo-c.service"),
            ],
            "/usr/lib/systemd/system/demo-a.service",
        ),
        (
            vec![T::L(
                "./usr/lib/systemd/system/other/demo.service",
                "/usr/lib/systemd/system/demo-svc.service",
            )],
            "/usr/lib/systemd/system/other/demo.service",
        ),
        (
            vec![T::L("./usr/lib/systemd", "/opt/sd")],
            "/usr/lib/systemd",
        ),
        (
            vec![T::L("./etc/systemd/system", "/opt/sys")],
            "/etc/systemd/system",
        ),
    ] {
        let r = root_or_skip!();
        unsupported(&r.plan_new("demo-svc", &entries), at, "candidate:demo-svc");
    }
    // An installed version's link, as it is on disk, below the first level.
    let r = root_or_skip!();
    let odd = "/usr/lib/systemd/system/other/demo.service";
    r.link(odd, "/usr/lib/systemd/system/demo-svc.service");
    r.installed("demo-svc", "1.0", &[odd]);
    unsupported(
        &r.plan(&[("demo-svc", Some("1.0"), None)], &[]),
        odd,
        "package:demo-svc",
    );
    // The standard forms pass: an alias and an enablement link to the
    // package's own file, a mask, and merged `/usr`'s own link.
    let r = root_or_skip!();
    let v = r.plan_new(
        "demo-svc",
        &[
            T::F(UNIT_IN_DEB, SAFE),
            T::L(
                "./usr/lib/systemd/system/dbus-org.example.Demo.service",
                "demo-svc.service",
            ),
            T::L(
                "./usr/lib/systemd/system/multi-user.target.wants/demo-svc.service",
                "../demo-svc.service",
            ),
            T::L("./etc/systemd/system/demo-masked.service", "/dev/null"),
            T::L("./lib", "usr/lib"),
        ],
    );
    let units = passed(&v)["units"].clone();
    assert!(
        units
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("dbus-org.example.Demo.service"))
    );
}

/// `/lib/systemd/system/x` and `/usr/lib/systemd/system/x` are one path
/// on a merged-`/usr` host, in packages, dpkg's lists and links alike.
#[test]
fn merged_usr_paths_are_one_path() {
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    r.installed("demo-svc", "1.0", &["/lib/systemd/system/demo-svc.service"]);
    r.link(
        "/etc/systemd/system/multi-user.target.wants/demo-svc.service",
        "/lib/systemd/system/demo-svc.service",
    );
    let deb = r.deb(
        "demo-svc",
        "1.1",
        &[T::F("./lib/systemd/system/demo-svc.service", REBOOT)],
    );
    let v = r.plan(
        &[("demo-svc", Some("1.0"), Some("1.1"))],
        &[("demo-svc", "1.1", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    // The same path twice once normalised.
    let r = root_or_skip!();
    r.put(UNIT, SAFE);
    let v = r.plan_new(
        "demo-svc",
        &[
            T::F("./lib/systemd/system/demo-svc.service", SAFE),
            T::F(UNIT_IN_DEB, REBOOT),
        ],
    );
    assert_eq!(code(&v), "deb_unreadable");
    // dpkg's `lib/…` path in `md5sums` is the file under `/usr/lib`.
    let r = root_or_skip!();
    r.put(REBOOT_UNIT, REBOOT_TARGET);
    r.installed("systemd", "257.1-1", &["/lib/systemd/system/reboot.target"]);
    r.put("/stub/dpkg/systemd/md5sums", &{
        let out = Command::new("md5sum")
            .arg(r.p(REBOOT_UNIT))
            .output()
            .unwrap();
        format!(
            "{}  lib/systemd/system/reboot.target\n",
            &String::from_utf8(out.stdout).unwrap()[..32]
        )
    });
    let sd = r.deb(
        "systemd",
        "257.2-1",
        &[T::F("./lib/systemd/system/reboot.target", REBOOT_TARGET)],
    );
    passed(&plan_systemd(&r, &sd));
    // A search directory reached through any other link refuses.
    for (dir, target) in [
        ("/usr/local/lib/systemd/system", "/etc/systemd/system"),
        ("/run/systemd/system", "/opt/units"),
    ] {
        let r = root_or_skip!();
        r.put("/etc/systemd/system/README", "");
        r.put("/opt/units/README", "");
        r.link(dir, target);
        unsupported(
            &r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]),
            dir,
            "disk",
        );
    }
}

#[test]
fn alias_link_adds_target_to_affected_set() {
    // An alias of the package's unit: its drop-ins are the unit's.
    let r = root_or_skip!();
    r.link(
        "/etc/systemd/system/demo-alias.service",
        "/usr/lib/systemd/system/demo-svc.service",
    );
    let v = r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]);
    assert_eq!(
        passed(&v)["units"],
        serde_json::json!(["demo-alias.service", "demo-svc.service"])
    );
    let drop = "/etc/systemd/system/demo-alias.service.d/x.conf";
    r.put(drop, "[Unit]\nFailureAction=reboot\n");
    assert_eq!(
        refusal(&r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)])),
        (
            "unit_reboot_action".into(),
            Some(drop.into()),
            "disk".into()
        )
    );
    // A package's alias of a unit on disk makes that unit affected.
    let r = root_or_skip!();
    let other = "/usr/lib/systemd/system/demo-x.service";
    r.put(other, REBOOT);
    let v = r.plan_new(
        "demo-alias",
        &[T::L(
            "./usr/lib/systemd/system/dbus-org.example.X.service",
            "demo-x.service",
        )],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_action".into(),
            Some(other.into()),
            "disk".into()
        )
    );
}

/// The installed `reboot.target` declares `Alias=custom-reboot.target`, so
/// a downloaded `custom-reboot.target.d/` drop-in is one of its drop-ins,
/// under the strict rule (review P151-C4).
#[test]
fn installed_alias_makes_candidate_drop_in_strict() {
    let setup = |r: &Root| {
        r.put(
            REBOOT_UNIT,
            &format!("{REBOOT_TARGET}Alias=custom-reboot.target\n"),
        );
        r.installed("systemd", "257.1-1", &[REBOOT_UNIT]);
        r.md5sums("systemd", &[REBOOT_UNIT]);
    };
    let drop = "./usr/lib/systemd/system/custom-reboot.target.d/x.conf";
    let r = root_or_skip!();
    setup(&r);
    let v = r.plan_new(
        "demo-x",
        &[T::F(drop, "[Unit]\nWants=demo-helper.service\n")],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_special_drop_in".into(),
            Some(drop.trim_start_matches('.').into()),
            "candidate:demo-x".into()
        )
    );
    // Without a dependency it is a drop-in like any other.
    let r = root_or_skip!();
    setup(&r);
    let v = r.plan_new("demo-x", &[T::F(drop, "[Unit]\nDescription=custom\n")]);
    assert!(
        passed(&v)["units"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("reboot.target"))
    );
}

/// The exemption holds only for a regular file at its canonical place with
/// its 14.13 name; never through a link, never elsewhere (review P151-C5).
#[test]
fn special_basename_outside_search_dirs_not_exempt() {
    // `systemd` ships a `reboot.target` outside the unit directories, and a
    // link would make it `demo.service`: the link refuses.
    let r = root_or_skip!();
    let sd = systemd_upgrade(&r);
    let _ = sd;
    r.link(
        "/etc/systemd/system/demo.service",
        "/opt/example/reboot.target",
    );
    let sd = r.deb(
        "systemd",
        "257.2-1",
        &[
            T::F("./usr/lib/systemd/system/reboot.target", REBOOT_TARGET),
            T::F("./opt/example/reboot.target", REBOOT_TARGET),
        ],
    );
    unsupported(
        &plan_systemd(&r, &sd),
        "/etc/systemd/system/demo.service",
        "disk",
    );
    // A copy of the recorded file elsewhere on the search path is not the
    // recorded file.
    let r = root_or_skip!();
    let sd = systemd_upgrade(&r);
    let copy = "/etc/systemd/system/reboot.target";
    r.put(copy, REBOOT_TARGET);
    assert_eq!(
        refusal(&plan_systemd(&r, &sd)),
        (
            "unit_reboot_action".into(),
            Some(copy.into()),
            "disk".into()
        )
    );
}

/// A tree like a stock host's: relative aliases and `../` enablement links
/// in `/usr/lib`, absolute ones in `/etc` (to `/usr/lib` and, written the
/// old way, to `/lib`), `default.target`, D-Bus aliases, masks, and a
/// generator's `.requires/` links.
fn stock_tree(r: &Root) {
    let lib = "/usr/lib/systemd/system";
    r.put(&format!("{lib}/demo-d.service"), SAFE);
    r.put(&format!("{lib}/demo-e.service"), SAFE);
    r.put(&format!("{lib}/demo-f.service"), SAFE);
    r.put(
        &format!("{lib}/graphical.target"),
        "[Unit]\nDescription=Graphical\n",
    );
    r.put(
        &format!("{lib}/multi-user.target"),
        "[Unit]\nDescription=Multi-User\n",
    );
    r.link(&format!("{lib}/default.target"), "graphical.target");
    r.link(
        &format!("{lib}/dbus-org.example.Demo1.service"),
        "demo-d.service",
    );
    r.link(
        &format!("{lib}/multi-user.target.wants/demo-d.service"),
        "../demo-d.service",
    );
    r.link(&format!("{lib}/demo-gone.service"), "demo-removed.service");
    r.link(
        "/etc/systemd/system/multi-user.target.wants/demo-e.service",
        "/lib/systemd/system/demo-e.service",
    );
    r.link(
        "/etc/systemd/system/graphical.target.wants/demo-f.service",
        "/usr/lib/systemd/system/demo-f.service",
    );
    r.link(
        "/etc/systemd/system/dbus-org.example.Demo2.service",
        "/usr/lib/systemd/system/demo-d.service",
    );
    r.link(
        "/etc/systemd/system/default.target",
        "/usr/lib/systemd/system/multi-user.target",
    );
    r.link("/etc/systemd/system/demo-masked.service", "/dev/null");
    r.link(
        "/etc/systemd/system/demo-d.service.d/90-mask.conf",
        "/dev/null",
    );
    r.put(
        "/run/systemd/generator/-.mount",
        "[Mount]\nWhat=/dev/demo0\nWhere=/\n",
    );
    r.link(
        "/run/systemd/generator/local-fs.target.requires/-.mount",
        "../-.mount",
    );
}

#[test]
fn stock_like_tree_passes() {
    let lib = "/usr/lib/systemd/system";
    let r = root_or_skip!();
    stock_tree(&r);
    let (unit, alias) = (
        format!("{lib}/demo-d.service"),
        format!("{lib}/dbus-org.example.Demo1.service"),
    );
    r.installed("demo-d", "1.0", &[unit.as_str(), alias.as_str()]);
    let deb = r.deb(
        "demo-d",
        "1.1",
        &[
            T::F("./usr/lib/systemd/system/demo-d.service", SAFE),
            T::L(
                "./usr/lib/systemd/system/dbus-org.example.Demo1.service",
                "demo-d.service",
            ),
        ],
    );
    let v = r.plan(
        &[("demo-d", Some("1.0"), Some("1.1"))],
        &[("demo-d", "1.1", &deb)],
    );
    assert_eq!(
        passed(&v)["units"],
        serde_json::json!([
            "dbus-org.example.Demo1.service",
            "dbus-org.example.Demo2.service",
            "demo-d.service"
        ])
    );

    // A package enabling its unit in `multi-user.target`: that target, and
    // `graphical.target` and `default.target` aliased with it, are
    // affected, and every `.wants/` entry of theirs on the stock tree is a
    // dependency judged as usual, through `systemctl show` outside the set.
    let plan = |r: &Root| {
        r.plan_new(
            "demo-m",
            &[
                T::F("./usr/lib/systemd/system/demo-m.service", SAFE),
                T::L(
                    "./usr/lib/systemd/system/multi-user.target.wants/demo-m.service",
                    "../demo-m.service",
                ),
            ],
        )
    };
    let r = root_or_skip!();
    stock_tree(&r);
    for u in ["demo-d.service", "demo-e.service", "demo-f.service"] {
        r.shows(u, &block(u, &[]));
    }
    let v = plan(&r);
    let ok = passed(&v);
    assert_eq!(
        ok["units"],
        serde_json::json!([
            "default.target",
            "demo-m.service",
            "graphical.target",
            "multi-user.target"
        ])
    );
    assert_eq!(ok["shown"], 3);
    let calls: Vec<Vec<String>> = r.calls("systemctl").into_iter().map(|c| c.0).collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0][..3], ["show", SHOW_PROPS, "--"]);
    let mut names = calls[0][3..].to_vec();
    names.sort();
    assert_eq!(
        names,
        ["demo-d.service", "demo-e.service", "demo-f.service"]
    );
    // An unsafe unit wanted there, as the stock tree enabled it, refuses,
    // naming the entry that wants it.
    let r = root_or_skip!();
    stock_tree(&r);
    for u in ["demo-d.service", "demo-f.service"] {
        r.shows(u, &block(u, &[]));
    }
    r.shows(
        "demo-e.service",
        &block("demo-e.service", &[("FailureAction", "reboot")]),
    );
    assert_eq!(
        refusal(&plan(&r)),
        (
            "unit_reboot_action".into(),
            Some("/etc/systemd/system/multi-user.target.wants/demo-e.service".into()),
            "system".into()
        )
    );
}

/// A search directory that is a dangling link passes no walk, so nothing
/// below it can be judged elsewhere (review P152-C1).
#[test]
fn dangling_search_directory_link_refused() {
    let r = root_or_skip!();
    r.link("/etc/systemd/system", "/opt/demo-units");
    let v = r.plan_new(
        "demo-units",
        &[T::F("./opt/demo-units/demo.service", REBOOT)],
    );
    unsupported(&v, "/etc/systemd/system", "disk");
}

/// A link above a search directory that does not exist, dangling or not.
#[test]
fn ancestor_link_above_missing_descendant_refused() {
    for target in ["/opt/sd", "/opt/missing"] {
        let r = root_or_skip!();
        r.put("/opt/sd/README", "");
        r.link("/usr/local/lib/systemd", target);
        let v = r.plan_new("demo-svc", &[T::F(UNIT_IN_DEB, SAFE)]);
        unsupported(&v, "/usr/local/lib/systemd/system", "disk");
    }
}

/// A package may put only a directory, or merged `/usr`'s own link, at a
/// search directory or one of its ancestors.
#[test]
fn package_replacing_a_search_directory_refused() {
    for (entry, at) in [
        (T::F("./etc/systemd/system", "x"), "/etc/systemd/system"),
        (T::F("./usr/lib/systemd", ""), "/usr/lib/systemd"),
        (T::L("./lib", "/opt/lib"), "/lib"),
        (
            T::L("./run/systemd/system", "/opt/run"),
            "/run/systemd/system",
        ),
    ] {
        let r = root_or_skip!();
        unsupported(
            &r.plan_new("demo-base", &[entry]),
            at,
            "candidate:demo-base",
        );
    }
    let r = root_or_skip!();
    passed(&r.plan_new(
        "demo-base",
        &[
            T::D("./etc/systemd/system/"),
            T::D("./usr/lib/systemd/"),
            T::L("./lib", "usr/lib"),
        ],
    ));
}

/// One package's alias reads a place another turns into a link: each passes
/// alone, together they make a chain (review P152-C2).
#[test]
fn cross_package_link_chain_refused() {
    let a = || {
        [T::L(
            "./usr/lib/systemd/system/demo-a.service",
            "demo-b.service",
        )]
    };
    let b = || {
        [T::L(
            "./usr/lib/systemd/system/demo-b.service",
            "demo-c.service",
        )]
    };
    let r = root_or_skip!();
    passed(&r.plan_new("demo-a", &a()));
    let r = root_or_skip!();
    passed(&r.plan_new("demo-b", &b()));
    let r = root_or_skip!();
    let da = r.deb("demo-a", "1.0", &a());
    let db = r.deb("demo-b", "1.0", &b());
    let v = r.plan(
        &[("demo-a", None, Some("1.0")), ("demo-b", None, Some("1.0"))],
        &[("demo-a", "1.0", &da), ("demo-b", "1.0", &db)],
    );
    unsupported(
        &v,
        "/usr/lib/systemd/system/demo-a.service",
        "candidate:demo-a",
    );
}

/// An existing link's target, a regular file now, becomes a link in the
/// download.
#[test]
fn existing_link_target_replaced_by_candidate_link_refused() {
    let r = root_or_skip!();
    r.link(
        "/etc/systemd/system/demo-a.service",
        "/usr/lib/systemd/system/demo-b.service",
    );
    r.put("/usr/lib/systemd/system/demo-b.service", SAFE);
    r.installed("demo-b", "1.0", &["/usr/lib/systemd/system/demo-b.service"]);
    let deb = r.deb(
        "demo-b",
        "1.1",
        &[T::L(
            "./usr/lib/systemd/system/demo-b.service",
            "demo-c.service",
        )],
    );
    let v = r.plan(
        &[("demo-b", Some("1.0"), Some("1.1"))],
        &[("demo-b", "1.1", &deb)],
    );
    unsupported(&v, "/etc/systemd/system/demo-a.service", "disk");
}

/// A link's target becomes a directory in the download.
#[test]
fn candidate_turning_link_target_into_directory_refused() {
    let r = root_or_skip!();
    r.link(
        "/etc/systemd/system/demo-a.service",
        "/usr/lib/systemd/system/demo-b.service",
    );
    r.put("/usr/lib/systemd/system/demo-b.service", SAFE);
    let v = r.plan_new(
        "demo-b",
        &[
            T::D("./usr/lib/systemd/system/demo-b.service/"),
            T::F("./usr/lib/systemd/system/demo-b.service/README", ""),
        ],
    );
    unsupported(&v, "/etc/systemd/system/demo-a.service", "disk");
}

/// An exempt file's `Alias=` is read: a dependency on a name only the
/// downloaded `reboot.target` declares is a dependency on it (review
/// P150-C2). So is one an unaffected shutdown unit on disk declares.
#[test]
fn alias_declared_by_an_exempt_file_is_forbidden() {
    let r = root_or_skip!();
    let sd = systemd_upgrade(&r);
    let sd = {
        let _ = sd;
        r.deb(
            "systemd",
            "257.2-1",
            &[T::F(
                "./usr/lib/systemd/system/reboot.target",
                &format!("{REBOOT_TARGET}Alias=demo-restart.target\n"),
            )],
        )
    };
    let svc = r.deb(
        "demo-svc",
        "1.0",
        &[T::F(UNIT_IN_DEB, "[Unit]\nWants=demo-restart.target\n")],
    );
    let v = r.plan(
        &[
            ("demo-svc", None, Some("1.0")),
            ("systemd", Some("257.1-1"), Some("257.2-1")),
        ],
        &[("demo-svc", "1.0", &svc), ("systemd", "257.2-1", &sd)],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_dependency".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    // The installed file, unmodified as dpkg recorded it, outside the set.
    let r = root_or_skip!();
    r.put(
        REBOOT_UNIT,
        &format!("{REBOOT_TARGET}Alias=demo-restart.target\n"),
    );
    r.installed("systemd", "257.1-1", &[REBOOT_UNIT]);
    r.md5sums("systemd", &[REBOOT_UNIT]);
    let v = r.plan_new(
        "demo-svc",
        &[T::F(UNIT_IN_DEB, "[Unit]\nWants=demo-restart.target\n")],
    );
    assert_eq!(
        refusal(&v),
        (
            "unit_reboot_dependency".into(),
            Some(UNIT.into()),
            "candidate:demo-svc".into()
        )
    );
    // With no such dependency, the upgrade itself passes.
    let r = root_or_skip!();
    let _ = systemd_upgrade(&r);
    let sd = r.deb(
        "systemd",
        "257.2-1",
        &[T::F(
            "./usr/lib/systemd/system/reboot.target",
            &format!("{REBOOT_TARGET}Alias=demo-restart.target\n"),
        )],
    );
    passed(&plan_systemd(&r, &sd));
}

/// A safe file, then an unsafe one at the same path: refused, not judged
/// on the first (review P150-C3).
#[test]
fn duplicate_archive_paths_refused() {
    let r = root_or_skip!();
    let deb = r.deb(
        "demo-svc",
        "1.0",
        &[T::F(UNIT_IN_DEB, SAFE), T::F(UNIT_IN_DEB, REBOOT)],
    );
    let v = r.plan(
        &[("demo-svc", None, Some("1.0"))],
        &[("demo-svc", "1.0", &deb)],
    );
    assert_eq!(
        refusal(&v),
        (
            "deb_unreadable".into(),
            Some(deb.clone()),
            "candidate:demo-svc".into()
        )
    );
}

/// A stale view refuses whatever the unit's state, masked and not found
/// included, before installation and in the live check (review P150-C4).
#[test]
fn stale_masked_or_missing_units_refused() {
    for load in ["masked", "not-found"] {
        let stale = block(
            "demo-other.service",
            &[
                ("LoadState", load),
                ("NeedDaemonReload", "yes"),
                ("FragmentPath", ""),
            ],
        );
        let r = root_or_skip!();
        r.shows("demo-other.service", &stale);
        let v = r.plan_new(
            "demo-svc",
            &[T::F(UNIT_IN_DEB, "[Unit]\nWants=demo-other.service\n")],
        );
        assert_eq!(
            refusal(&v),
            ("unit_view_stale".into(), Some(UNIT.into()), "system".into()),
            "{load}"
        );
        let r = root_or_skip!();
        r.shows("demo-other.service", &stale);
        assert_eq!(
            code(&r.live(&["demo-other.service"])),
            "unit_view_stale",
            "{load}"
        );
        // Current, the same states pass.
        let r = root_or_skip!();
        r.shows(
            "demo-other.service",
            &block(
                "demo-other.service",
                &[("LoadState", load), ("FragmentPath", "")],
            ),
        );
        passed(&r.live(&["demo-other.service"]));
    }
}

#[test]
fn live_check_reads_units_and_generated_units_through_show() {
    let r = root_or_skip!();
    r.shows("demo-svc.service", &block("demo-svc.service", &[]));
    assert_eq!(passed(&r.live(&["demo-svc.service"]))["shown"], 1);
    let s = r.calls("systemctl");
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].0, ["show", SHOW_PROPS, "--", "demo-svc.service"]);
    assert_eq!(s[0].1, fixed_env());
    for (extra, want) in [
        (vec![("FailureAction", "reboot")], "unit_reboot_action"),
        (vec![("NeedDaemonReload", "yes")], "unit_view_stale"),
        (
            vec![("Requires", "systemd-reboot.service")],
            "unit_reboot_dependency",
        ),
        (vec![("LoadState", "error")], "unit_load_error"),
    ] {
        let r = root_or_skip!();
        r.shows("demo-svc.service", &block("demo-svc.service", &extra));
        assert_eq!(
            refusal(&r.live(&["demo-svc.service"])),
            (want.into(), Some(UNIT.into()), "system".into()),
            "{extra:?}"
        );
    }
    // A dependency whose alias is a reboot target.
    let r = root_or_skip!();
    r.shows(
        "demo-svc.service",
        &block("demo-svc.service", &[("Wants", "demo-x.target")]),
    );
    r.shows(
        "demo-x.target",
        &block("demo-x.target", &[("Names", "demo-x.target reboot.target")]),
    );
    assert_eq!(
        code(&r.live(&["demo-svc.service"])),
        "unit_reboot_dependency"
    );
    // A unit a generator wrote, though no package named it.
    let r = root_or_skip!();
    r.put("/run/systemd/generator/demo-gen.service", SAFE);
    r.shows(
        "demo-gen.service",
        &block("demo-gen.service", &[("SuccessAction", "reboot")]),
    );
    assert_eq!(code(&r.live(&[])), "unit_reboot_action");
    // A template stands for its loaded instances.
    let r = root_or_skip!();
    r.put("/stub/loaded", "demo-w@1.service\nother@1.service\n");
    r.shows(
        "demo-w@1.service",
        &block("demo-w@1.service", &[("JobTimeoutAction", "reboot-force")]),
    );
    assert_eq!(code(&r.live(&["demo-w@.service"])), "unit_reboot_action");
    let s = r.calls("systemctl");
    assert_eq!(
        s[0].0,
        [
            "list-units",
            "--all",
            "--plain",
            "--no-legend",
            "--full",
            "--",
            "*.service"
        ]
    );
}

/// An escaped unit name in a list property, as systemd 257 prints it
/// (`"systemd-fsck@dev-disk-by\\x2duuid-….service"`: the whole word in
/// double quotes, each backslash doubled), is read like its bare spelling
/// in the plan's check and in the live check, and malformed quoting
/// refuses (regression fix, PLAN Task 27).
#[test]
fn quoted_escaped_unit_names_read_like_bare_ones() {
    // The canonical name: systemd-fsck@dev-disk-by\x2duuid-0000\x2d1111.service
    const FSCK: &str = "systemd-fsck@dev-disk-by\\x2duuid-0000\\x2d1111.service";
    // As systemctl prints it in a list: "systemd-fsck@dev-disk-by\\x2duuid-0000\\x2d1111.service"
    let quoted = format!("\"{}\"", FSCK.replace('\\', "\\\\"));
    let plan = |r: &Root| {
        r.plan_new(
            "demo-svc",
            &[T::F(
                UNIT_IN_DEB,
                "[Unit]\nWants=demo-other.service\n[Service]\nExecStart=/usr/bin/demo\n",
            )],
        )
    };
    for spelling in [quoted.as_str(), FSCK] {
        // Requires=<spelling> -.mount
        let deps = format!("{spelling} -.mount");
        let fsck = |r: &Root, extra: &[(&str, &str)]| {
            // Names=<spelling>, or <spelling> and an alias.
            let mut props = vec![("Names", spelling)];
            props.extend_from_slice(extra);
            r.shows(FSCK, &block(FSCK, &props));
        };
        // The plan's check: a dependency outside the affected set requires
        // the fsck instance, read by its canonical name.
        let r = root_or_skip!();
        r.shows(
            "demo-other.service",
            &block("demo-other.service", &[("Requires", &deps)]),
        );
        fsck(&r, &[]);
        assert_eq!(passed(&plan(&r))["shown"], 3, "{spelling}");
        let s = r.calls("systemctl");
        assert_eq!(s[1].0, ["show", SHOW_PROPS, "--", FSCK, "-.mount"]);
        let alias = format!("{spelling} reboot.target");
        for (extra, want) in [
            (vec![("FailureAction", "reboot")], "unit_reboot_action"),
            (vec![("Names", alias.as_str())], "unit_reboot_dependency"),
        ] {
            let r = root_or_skip!();
            r.shows(
                "demo-other.service",
                &block("demo-other.service", &[("Requires", &deps)]),
            );
            fsck(&r, &extra);
            assert_eq!(
                refusal(&plan(&r)),
                (want.into(), Some(UNIT.into()), "system".into()),
                "{spelling} {extra:?}"
            );
        }
        // The live check: the plan's unit requires the fsck instance, and
        // another dependency names it in the other spelling; it is one
        // unit, read once.
        let other = if spelling == FSCK {
            quoted.as_str()
        } else {
            FSCK
        };
        let live_case = |r: &Root, extra: &[(&str, &str)]| {
            r.shows(
                "demo-svc.service",
                &block(
                    "demo-svc.service",
                    &[("Requires", &deps), ("Wants", "demo-other.service")],
                ),
            );
            r.shows(
                "demo-other.service",
                &block("demo-other.service", &[("BindsTo", other)]),
            );
            fsck(r, extra);
            r.live(&["demo-svc.service"])
        };
        let r = root_or_skip!();
        assert_eq!(passed(&live_case(&r, &[]))["shown"], 4, "{spelling}");
        let r = root_or_skip!();
        // Review P286-C1: the live check's dependency branch, as its roots.
        assert_eq!(
            code(&live_case(&r, &[("SuccessAction", "poweroff")])),
            "unit_reboot_action"
        );
        let r = root_or_skip!();
        assert_eq!(
            code(&live_case(&r, &[("Names", alias.as_str())])),
            "unit_reboot_dependency"
        );
        // A template stands for its loaded instances (`list-units` prints
        // names bare); the instance's own quoted name matches.
        let r = root_or_skip!();
        r.put("/stub/loaded", &format!("{FSCK}\n"));
        fsck(&r, &[]);
        assert_eq!(passed(&r.live(&["systemd-fsck@.service"]))["shown"], 1);
        let r = root_or_skip!();
        r.put("/stub/loaded", &format!("{FSCK}\n"));
        fsck(&r, &[("JobTimeoutAction", "reboot-force")]);
        assert_eq!(
            code(&r.live(&["systemd-fsck@.service"])),
            "unit_reboot_action"
        );
    }
    // Malformed quoting refuses, as any unreadable view.
    for bad in [
        // "systemd-fsck@dev-disk-by\x2duuid-0000\x2d1111.service": a lone backslash
        format!("\"{FSCK}\""),
        // "systemd-fsck@dev-disk-by\\x2duuid-0000\\x2d1111.service (unclosed)
        quoted.trim_end_matches('"').to_owned(),
        // demo"x.service
        "demo\"x.service".to_owned(),
    ] {
        let r = root_or_skip!();
        r.shows(
            "demo-other.service",
            &block("demo-other.service", &[("Requires", &bad)]),
        );
        r.shows(FSCK, &block(FSCK, &[("Names", quoted.as_str())]));
        assert_eq!(code(&plan(&r)), "unit_query_failed", "{bad}");
        let r = root_or_skip!();
        r.shows(
            "demo-svc.service",
            &block("demo-svc.service", &[("Wants", &bad)]),
        );
        assert_eq!(code(&r.live(&["demo-svc.service"])), "unit_query_failed");
        // In the fsck instance's own Names.
        let r = root_or_skip!();
        r.shows(
            "demo-other.service",
            &block("demo-other.service", &[("Requires", FSCK)]),
        );
        r.shows(FSCK, &block(FSCK, &[("Names", &bad)]));
        assert_eq!(code(&plan(&r)), "unit_query_failed", "{bad}");
    }
}

#[test]
fn live_check_passes_exempt_units_and_refuses_unsafe_drop_in() {
    let exempt_block = |extra: &[(&str, &str)]| {
        let mut e = vec![
            ("Names", "reboot.target ctrl-alt-del.target"),
            ("JobTimeoutAction", "reboot-force"),
            ("Requires", "systemd-reboot.service"),
        ];
        e.extend_from_slice(extra);
        block("reboot.target", &e)
    };
    let setup = |r: &Root| {
        r.put(REBOOT_UNIT, REBOOT_TARGET);
        r.installed("systemd", "257.2-1", &[REBOOT_UNIT]);
        r.md5sums("systemd", &[REBOOT_UNIT]);
    };
    let r = root_or_skip!();
    setup(&r);
    r.shows("reboot.target", &exempt_block(&[]));
    assert_eq!(passed(&r.live(&["reboot.target"]))["shown"], 1);
    // Its drop-in adds a dependency.
    let r = root_or_skip!();
    setup(&r);
    let drop = "/etc/systemd/system/reboot.target.d/x.conf";
    r.put(drop, "[Unit]\nWants=demo.service\n");
    r.shows("reboot.target", &exempt_block(&[("DropInPaths", drop)]));
    assert_eq!(
        refusal(&r.live(&["reboot.target"])),
        (
            "unit_special_drop_in".into(),
            Some(drop.into()),
            "disk".into()
        )
    );
    // Its unit file changed: judged by what `systemctl show` reports.
    let r = root_or_skip!();
    setup(&r);
    r.put(REBOOT_UNIT, &format!("{REBOOT_TARGET}# local\n"));
    r.shows("reboot.target", &exempt_block(&[]));
    assert_eq!(code(&r.live(&["reboot.target"])), "unit_reboot_action");
    // As a dependency, never exempt.
    let r = root_or_skip!();
    setup(&r);
    r.shows("reboot.target", &exempt_block(&[]));
    r.shows(
        "demo-svc.service",
        &block("demo-svc.service", &[("Wants", "reboot.target")]),
    );
    assert_eq!(
        code(&r.live(&["demo-svc.service"])),
        "unit_reboot_dependency"
    );
}

/// Review P188: a drop-in whose file name holds a space, `$`, `` ` `` or a
/// quote is printed by systemd 257 as one quoted word with `\$`, `` \` ``
/// and `\"`. The wrapper decodes it exactly and accepts it (**designer's
/// call**): it reads a drop-in only for a passively exempt unit, as a file
/// under its decoded name, and judges it like any other; the refusal names
/// no path, since such a path is no refusal detail. A control character in
/// the path still refuses, as does malformed quoting.
#[test]
fn quoted_drop_in_paths_with_spaces_and_dollars_are_read_exactly() {
    // The file: /etc/systemd/system/reboot.target.d/50-$local x`y".conf
    const DROP: &str = "/etc/systemd/system/reboot.target.d/50-$local x`y\".conf";
    // As systemctl prints it: "/etc/systemd/system/reboot.target.d/50-\$local x\`y\".conf"
    const PRINTED: &str = "\"/etc/systemd/system/reboot.target.d/50-\\$local x\\`y\\\".conf\"";
    let exempt = |r: &Root, dropins: &str| {
        r.put(REBOOT_UNIT, REBOOT_TARGET);
        r.installed("systemd", "257.2-1", &[REBOOT_UNIT]);
        r.md5sums("systemd", &[REBOOT_UNIT]);
        r.shows(
            "reboot.target",
            &block(
                "reboot.target",
                &[
                    ("Names", "reboot.target ctrl-alt-del.target"),
                    ("JobTimeoutAction", "reboot-force"),
                    ("Requires", "systemd-reboot.service"),
                    ("DropInPaths", dropins),
                ],
            ),
        );
    };
    // The passive exemption reads the drop-in by its decoded name: a
    // harmless one passes, one adding a dependency refuses.
    let r = root_or_skip!();
    r.put(DROP, "[Unit]\nDescription=local note\n");
    exempt(&r, PRINTED);
    assert_eq!(passed(&r.live(&["reboot.target"]))["shown"], 1);
    let r = root_or_skip!();
    r.put(DROP, "[Unit]\nWants=demo.service\n");
    exempt(&r, PRINTED);
    assert_eq!(
        refusal(&r.live(&["reboot.target"])),
        ("unit_special_drop_in".into(), None, "disk".into())
    );
    // A unit outside the plan's set, and a dependency in the live check,
    // with such a drop-in: its path is data, and both pass.
    let other = |r: &Root, dropins: &str| {
        r.shows(
            "demo-other.service",
            &block(
                "demo-other.service",
                &[("DropInPaths", &format!("{dropins} /etc/y.conf"))],
            ),
        );
    };
    let plan = |r: &Root| {
        r.plan_new(
            "demo-svc",
            &[T::F(
                UNIT_IN_DEB,
                "[Unit]\nWants=demo-other.service\n[Service]\nExecStart=/usr/bin/demo\n",
            )],
        )
    };
    let live = |r: &Root| {
        r.shows(
            "demo-svc.service",
            &block("demo-svc.service", &[("Wants", "demo-other.service")]),
        );
        r.live(&["demo-svc.service"])
    };
    let r = root_or_skip!();
    other(&r, PRINTED);
    assert_eq!(passed(&plan(&r))["shown"], 1);
    let r = root_or_skip!();
    other(&r, PRINTED);
    assert_eq!(passed(&live(&r))["shown"], 2);
    // A control character (**designer's call**), an unescaped `$` inside
    // quotes, or a quoted space split across words refuses.
    for bad in [
        "\"/etc/systemd/system/demo-other.service.d/a\\nb.conf\"",
        "\"/etc/systemd/system/demo-other.service.d/a\\033b.conf\"",
        "\"/etc/systemd/system/demo-other.service.d/50-$local.conf\"",
        "\"/etc/systemd/system/demo-other.service.d/50 x.conf",
    ] {
        let r = root_or_skip!();
        other(&r, bad);
        assert_eq!(code(&plan(&r)), "unit_query_failed", "{bad}");
        let r = root_or_skip!();
        other(&r, bad);
        assert_eq!(code(&live(&r)), "unit_query_failed", "{bad}");
        let r = root_or_skip!();
        r.put(DROP, "[Unit]\nDescription=local note\n");
        exempt(&r, bad);
        assert_eq!(code(&r.live(&["reboot.target"])), "unit_query_failed");
    }
}

/// A merged-`/usr` link from a download passes only when it changes
/// nothing: the disk is already merged by that root-owned link, the
/// archive's owner is root, and no statoverride names it (review P153).
#[test]
fn merged_usr_link_from_a_download_changes_nothing_or_refuses() {
    // The review's example: `/lib` absent, so `a -> /lib/…/b` passes as a
    // dangling one-hop link; the download's `/lib -> usr/lib` would make it
    // `a -> b -> c`. And the same with `/lib` a real directory.
    for real_dir in [false, true] {
        let r = root_or_skip!();
        r.unmerge(real_dir);
        r.link(
            "/etc/systemd/system/demo-a.service",
            "/lib/systemd/system/demo-b.service",
        );
        r.link("/usr/lib/systemd/system/demo-b.service", "demo-c.service");
        r.put("/usr/lib/systemd/system/demo-c.service", SAFE);
        let v = r.plan_new("demo-base", &[T::L("./lib", "usr/lib")]);
        unsupported(&v, "/lib", "candidate:demo-base");
    }
    // The disk already merged: the same download passes, over the stock
    // tree too, as an upgrade of a base package shipping the link would.
    let r = root_or_skip!();
    stock_tree(&r);
    passed(&r.plan_new(
        "demo-base",
        &[
            T::L("./lib", "usr/lib"),
            T::Lo("./bin", "usr/bin", 0, "root"),
        ],
    ));
    // Not root's in the archive, by uid or by name.
    for (uid, uname) in [(1000, ""), (0, "demo"), (1000, "root")] {
        let r = root_or_skip!();
        let v = r.plan_new("demo-base", &[T::Lo("./lib", "usr/lib", uid, uname)]);
        unsupported(&v, "/lib", "candidate:demo-base");
    }
    // A statoverride on it, by any spelling dpkg could read as it (review
    // P155); one elsewhere is no matter.
    for (line, refused) in [
        ("root root 0755 /lib\n", true),
        ("root root 0755 /usr/lib\n", true),
        ("root root 0755 /./lib\n", true),
        ("root  0755 /lib\n", true),
        // dpkg reads the path as a C string: a NUL ends it (review P156).
        ("#1000 #0 755 /lib\0ignored\n", true),
        ("root demo 0750 /usr/bin/demo\n", false),
    ] {
        let r = root_or_skip!();
        r.put("/var/lib/dpkg/statoverride", line);
        let v = r.plan_new("demo-base", &[T::L("./lib", "usr/lib")]);
        if refused {
            unsupported(&v, "/lib", "candidate:demo-base");
        } else {
            passed(&v);
        }
    }
    // A database dpkg would itself reject, naming nothing merged (review
    // P155, reversing P154's "malformed refuses"): that is dpkg's to report,
    // and the upgrade passes the check.
    for text in [
        "garbage\n",
        "root root invalid-mode /opt/demo\n",
        "   /opt/demo\n",
        "demo$ root 750 /srv/demo\n",
        "root root 0755 /srv/demo\nroot root 0755 /srv/demo\n",
        "#99999999999999999999 root 0755 /srv/demo\n",
        "root root 0755 /srv/demo",
        "root root 0755 /usr/bin/demo\n\nroot root 0755 /usr/bin/other\n",
    ] {
        let r = root_or_skip!();
        r.put("/var/lib/dpkg/statoverride", text);
        passed(&r.plan_new("demo-base", &[T::L("./lib", "usr/lib")]));
    }
    // A database that is not a regular file, or cannot be read (review
    // P154 note c): a directory, a link, a file no one may read.
    for shape in ["dir", "link", "unreadable"] {
        let r = root_or_skip!();
        let db = "/var/lib/dpkg/statoverride";
        match shape {
            "dir" => r.put("/var/lib/dpkg/statoverride/x", ""),
            "link" => {
                r.put(
                    "/var/lib/dpkg/statoverride.real",
                    "root root 0755 /usr/bin/demo\n",
                );
                r.link(db, "/var/lib/dpkg/statoverride.real");
            }
            _ => {
                r.put(db, "root root 0755 /usr/bin/demo\n");
                set_mode(&r.p(db), 0o000);
            }
        }
        unsupported(
            &r.plan_new("demo-base", &[T::L("./lib", "usr/lib")]),
            db,
            "disk",
        );
    }
}

/// An installed version that lists `/lib` meets the same rule as a
/// download that ships it (review P154-C1), and a real upgrade of a base
/// package shipping the link the disk already has passes (note a).
#[test]
fn installed_merged_usr_link_meets_the_same_rule() {
    let upgrade = |r: &Root, ships_link: bool| {
        r.installed("demo-base", "1.0", &["/", "/lib", "/usr", "/usr/lib"]);
        let entries: Vec<T<'_>> = if ships_link {
            vec![T::D("./usr/lib/"), T::Lo("./lib", "usr/lib", 0, "root")]
        } else {
            vec![T::F("./usr/share/doc/demo-base/README", "")]
        };
        let deb = r.deb("demo-base", "1.1", &entries);
        r.plan(
            &[("demo-base", Some("1.0"), Some("1.1"))],
            &[("demo-base", "1.1", &deb)],
        )
    };
    for over in ["/lib", "/usr/lib", "/./lib", "/lib\0ignored"] {
        let r = root_or_skip!();
        r.put(
            "/var/lib/dpkg/statoverride",
            &format!("root root 0755 {over}\n"),
        );
        unsupported(&upgrade(&r, false), "/lib", "package:demo-base");
    }
    let r = root_or_skip!();
    passed(&upgrade(&r, false));
    let r = root_or_skip!();
    stock_tree(&r);
    passed(&upgrade(&r, true));
}

// --- the apt verbs (PLAN Task 27 Part C2a) ---
//
// `act` launches `apt-refresh`, `apt-plan` and `apt-upgrade` as a unit whose
// command is the wrapper's own `apt-step <id>`. The stub `systemd-run` in
// `run-to-end` mode plays the manager: it writes `/proc/self/cgroup` for the
// unit, runs that command, then `record-result`, and unloads the unit. The
// stub `apt-get` answers from `/stub/apt/` and records every call.

const ARCHIVES: &str = "/var/cache/apt/archives";
const APT_SIM: &str = "Reading package lists...\nBuilding dependency tree...\nReading state information...\nCalculating upgrade...\nThe following NEW packages will be installed:\n  libdemo1\nThe following packages will be upgraded:\n  demo-svc\n1 upgraded, 1 newly installed, 0 to remove and 0 not upgraded.\nInst demo-svc [1.0-1] (1:1.1-1 Demo:13/stable [amd64])\nInst libdemo1 (2.0-1 Demo:13/stable, Demo-Security:13/stable-security [all])\nConf libdemo1 (2.0-1 Demo:13/stable [all])\nConf demo-svc (1:1.1-1 Demo:13/stable [amd64])\n";
/// The hook input apt would send for [`APT_SIM`]'s pinned install.
const HOOK_GOOD: &str = "demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none /var/cache/apt/archives/demo-svc_1%3a1.1-1_amd64.deb\nlibdemo1 - - none < 2.0-1 all foreign /var/cache/apt/archives/libdemo1_2.0-1_all.deb\nlibdemo1 - - none < 2.0-1 all foreign **CONFIGURE**\ndemo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none **CONFIGURE**\n";

fn hook_input(actions: &str) -> String {
    format!(
        "VERSION 3\nAPT::Architecture=amd64\nDPkg::Pre-Install-Pkgs::=/usr/sbin/dpkg-preconfigure --apt || true\nAcquire::http::User-Agent=demo%25agent\n\n{actions}"
    )
}

/// The downloads, as apt names them in its archive cache.
const SVC_DEB: &str = "/var/cache/apt/archives/demo-svc_1%3a1.1-1_amd64.deb";
const LIB_DEB: &str = "/var/cache/apt/archives/libdemo1_2.0-1_all.deb";

fn apt_env() -> Vec<(String, String)> {
    [
        ("APT_LISTCHANGES_FRONTEND", "none"),
        ("DEBIAN_FRONTEND", "noninteractive"),
        ("LC_ALL", "C"),
        ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

const COMMON: [&str; 5] = [
    "-q=2",
    "-o",
    "Dir::Cache::Archives=/var/cache/apt/archives/",
    "-o",
    "DPkg::Lock::Timeout=0",
];

fn apt_argv(rest: &[&str]) -> Vec<String> {
    strings(&COMMON.iter().chain(rest).copied().collect::<Vec<_>>())
}

fn simulate_argv(pkgs: &[&str]) -> Vec<String> {
    let mut v = apt_argv(&["-s", "install", "--only-upgrade", "--no-remove"]);
    v.extend(strings(pkgs));
    v
}

fn download_argv(pkgs: &[&str]) -> Vec<String> {
    let mut v = apt_argv(&[
        "-y",
        "--download-only",
        "install",
        "--only-upgrade",
        "--no-remove",
    ]);
    v.extend(strings(pkgs));
    v
}

/// The effect set of [`APT_SIM`], pinned.
const PINS: [&str; 2] = ["demo-svc=1:1.1-1", "libdemo1=2.0-1"];

fn install_argv(id: &str, pkgs: &[&str]) -> Vec<String> {
    let hook = format!("{WRAPPER_PATH} apt-verify {id}");
    let mut v = apt_argv(&[]);
    v.extend([
        "-o".to_owned(),
        format!("DPkg::Pre-Install-Pkgs::={hook}"),
        "-o".to_owned(),
        format!("DPkg::Tools::options::{WRAPPER_PATH}::Version=3"),
        "-o".to_owned(),
        format!("DPkg::Tools::options::{hook}::Version=3"),
        "-o".to_owned(),
        format!("DPkg::Post-Invoke::={WRAPPER_PATH} apt-snapshot {id}"),
        "-o".to_owned(),
        "Debug::NoLocking=false".to_owned(),
    ]);
    v.extend(strings(&[
        "-o",
        "DPkg::NoTriggers=true",
        "-o",
        "DPkg::ConfigurePending=false",
        "-o",
        "DPkg::TriggersPending=false",
        "-o",
        "Dpkg::Options::=--force-confdef",
        "-o",
        "Dpkg::Options::=--force-confold",
        "-y",
        "--no-download",
        "install",
        "--only-upgrade",
        "--no-remove",
    ]));
    v.extend(strings(pkgs));
    v
}

fn effects(e: &[Eff<'_>]) -> Vec<Effect> {
    e.iter()
        .map(|(p, i, c)| Effect {
            package: (*p).to_owned(),
            installed: i.map(str::to_owned),
            candidate: c.map(str::to_owned),
        })
        .collect()
}

/// The set [`APT_SIM`] gives.
fn planned() -> Vec<Effect> {
    effects(&[
        ("demo-svc", Some("1.0-1"), Some("1:1.1-1")),
        ("libdemo1", None, Some("2.0-1")),
    ])
}

fn upgrade_msg(id: &str, pkgs: &[&str], set: Vec<Effect>) -> Message {
    let mut m = act_msg(id, "apt-upgrade", pkgs);
    m.act.as_mut().unwrap().effect_set = Some(set);
    m
}

fn outcome(r: &Reply) -> &Outcome {
    r.outcome
        .as_ref()
        .unwrap_or_else(|| panic!("no outcome: {r:?}"))
}

fn refusal_of(r: &Reply) -> (Refusal, Option<String>) {
    let f = outcome(r)
        .refused
        .as_ref()
        .unwrap_or_else(|| panic!("not refused: {r:?}"));
    (f.code, f.detail.clone())
}

impl Root {
    fn apt(&self, mode: &str, out: &str, err: &str, exit: i32) {
        self.put(&format!("stub/apt/{mode}.out"), out);
        self.put(&format!("stub/apt/{mode}.err"), err);
        self.put(&format!("stub/apt/{mode}.exit"), &exit.to_string());
    }

    /// A package archive at `inside` with its identity beside it.
    fn deb_file(&self, inside: &str, pkg: &str, version: &str, entries: &[T<'_>]) {
        let p = self.p(inside);
        self.dirs_for(&p);
        std::fs::write(&p, tar(entries)).unwrap();
        set_mode(&p, 0o644);
        self.put(&format!("{inside}.control"), &format!("{pkg}\t{version}\n"));
    }

    /// `demo-svc` 1.0-1 installed with a safe unit; the simulation of
    /// [`APT_SIM`]; its two downloads in a pool the stub `--download-only`
    /// copies into the archive cache, beside an old cached download that
    /// must be ignored.
    fn apt_fixture(&self, unit: &str) {
        self.put(UNIT, SAFE);
        self.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
        self.apt("simulate", APT_SIM, "", 0);
        self.deb_file(
            "/stub/pool/svc.deb",
            "demo-svc",
            "1:1.1-1",
            &[T::D("./"), T::F(UNIT_IN_DEB, unit)],
        );
        self.deb_file(
            "/stub/pool/lib.deb",
            "libdemo1",
            "2.0-1",
            &[T::D("./"), T::F("./usr/lib/libdemo.so.1", "library")],
        );
        self.deb_file(
            "/var/cache/apt/archives/demo-svc_1.0-1_amd64.deb",
            "demo-svc",
            "1.0-1",
            &[T::F(UNIT_IN_DEB, REBOOT)],
        );
        self.copies(&[
            ("/stub/pool/svc.deb", SVC_DEB),
            ("/stub/pool/lib.deb", LIB_DEB),
        ]);
        self.hook_in(HOOK_GOOD);
        // The P326 follow-up: the package step leaves the set installed.
        self.put_db(
            "stub/apt/install.set",
            "demo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n",
        );
    }

    /// What apt hands the `apt-verify` hook: protocol 3, a %-encoded
    /// configuration, then `actions`.
    fn hook_in(&self, actions: &str) {
        self.put("stub/apt/hook.in", &hook_input(actions));
    }

    /// dpkg ran (the hook, if any, accepted).
    fn dpkg_ran(&self) -> bool {
        self.p("stub/apt/dpkg-ran").exists()
    }

    /// What the stub `--download-only` copies (each with its identity and
    /// any relation fields).
    fn copies(&self, pairs: &[(&str, &str)]) {
        let mut text = String::new();
        for (from, to) in pairs {
            text.push_str(&format!(
                "{from} {to}\n{from}.control {to}.control\n{from}.relations {to}.relations\n{from}.ctrl {to}.ctrl\n"
            ));
        }
        self.put("stub/apt/download.copy", &text);
    }

    /// Sends `m` with the stub manager running the unit to its end, and
    /// returns `status` once it has.
    fn apt_run(&self, m: &Message) -> Reply {
        std::fs::write(self.p("stub/mode"), "run-to-end").unwrap();
        let a = self.send(&frame(m));
        assert_eq!(state(&a), State::Started, "{a:?}");
        wait_for("the unit to end", || !self.unit_loaded(&m.request_id));
        self.status(&m.request_id).reply.unwrap()
    }

    fn apt_calls(&self) -> Vec<Vec<String>> {
        self.calls("apt-get").into_iter().map(|c| c.0).collect()
    }

    /// `apt-get` ran without `-s` or `--download-only`: the package step.
    fn installed_anything(&self) -> bool {
        self.apt_calls().iter().any(|c| {
            c.iter().any(|a| a == "install")
                && !c.iter().any(|a| a == "-s" || a == "--download-only")
        })
    }

    fn out_text(&self, id: &str) -> String {
        std::fs::read_to_string(self.p(&format!("var/lib/update-desk/requests/{id}.out")))
            .unwrap_or_default()
    }

    /// `apt-step <id>` run directly with `cgroup` as `/proc/self/cgroup`.
    fn step(&self, id: &str, cgroup: &str) -> Option<i32> {
        std::fs::write(self.p("proc/self/cgroup"), cgroup).unwrap();
        self.command(&[WRAPPER_PATH, "apt-step", id], &[])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .code()
    }
}

/// `apt-plan`'s happy path: the unit runs the step; the simulation's set
/// comes back sorted, from the files `--download-only` put in the archive
/// cache under apt's names (an epoch as `%3a`, `all` as the architecture),
/// each confirmed with `dpkg-deb --show`; nothing installs.
#[test]
fn apt_plan_returns_the_effect_set_from_the_archive_cache() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(reply.state, State::Ended);
    assert_eq!(reply.result.as_ref().unwrap().service_result, "success");
    assert_eq!(
        reply.outcome,
        Some(Outcome {
            verb: "apt-plan".into(),
            effect_set: Some(planned()),
            changed: false,
            complete: true,
            refused: None,
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: None,
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: None,
            // PLAN Task 33 Batch 1: the requested package's candidate
            // origin, unresolved here: the namespace has neither
            // `apt-config`, `sqv` nor `apt-cache`, and nothing more runs.
            origins: Some(vec![{
                use ud_root_proto::origin::{AptOrigin, reason};
                let mut o = AptOrigin::unresolved("demo-svc", "1:1.1-1", reason::NO_INDEX);
                o.add_reason(reason::CONFIG_UNREADABLE);
                o.add_reason(reason::VERIFIER_UNAVAILABLE);
                o
            }]),
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        })
    );
    // The unit's command is the wrapper's own step, under `env -i`.
    let run = &r.calls("systemd-run")[0].0;
    assert_eq!(
        run[run.len() - 6..],
        strings(&[
            "-i",
            "PATH=/usr/sbin:/usr/bin:/sbin:/bin",
            "LC_ALL=C",
            WRAPPER_PATH,
            "apt-step",
            ID
        ])
    );
    // Exactly the simulation and the download, with the fixed environment.
    let calls = r.calls("apt-get");
    assert_eq!(
        calls.iter().map(|c| c.0.clone()).collect::<Vec<_>>(),
        [
            simulate_argv(&["demo-svc"]),
            download_argv(&PINS),
            strings(&["--version"])
        ]
    );
    for (_, env) in &calls {
        assert_eq!(env, &apt_env());
    }
    assert!(!r.installed_anything());
    // Only the two downloads were read, never the old cached one: their
    // identity by the unit check, then their relation fields (review
    // P164-C1).
    let shown: Vec<String> = r
        .calls("dpkg-deb")
        .into_iter()
        .filter(|c| c.0[0] == "--show")
        .map(|c| c.0[2].clone())
        .collect();
    assert_eq!(shown, [SVC_DEB, LIB_DEB, SVC_DEB, LIB_DEB]);
    let out = r.out_text(ID);
    assert!(out.contains("Inst demo-svc [1.0-1]"), "{out}");
    assert!(out.contains("ud-root: checking units"), "{out}");
    // A plan of a package already at its newest version: an empty set,
    // nothing downloaded.
    let r = root_or_skip!();
    r.apt(
        "simulate",
        "demo-svc is already the newest version (1.1-1).\n",
        "",
        0,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(outcome(&reply).effect_set, Some(vec![]));
    assert!(outcome(&reply).refused.is_none());
    assert_eq!(r.apt_calls(), [simulate_argv(&["demo-svc"])]);
}

/// The origin a click froze for `demo-svc` (synthetic).
fn frozen_svc() -> ud_root_proto::origin::AptOrigin {
    serde_json::from_value(serde_json::json!({
        "package": "demo-svc",
        "version": "1:1.1-1",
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
    .unwrap()
}

/// PLAN Task 33 Batch 1 (DESIGN 15.2.2): an `apt-upgrade` carrying the
/// origins its click froze resolves them again inside the call, after the
/// plan and its downloads and before the package step. Here none can be
/// established (the namespace has no `apt-cache`, `apt-config` or `sqv`),
/// so the call is refused `origin_changed`, naming the package, and
/// nothing installs.
#[test]
fn apt_upgrade_refuses_frozen_origins_it_cannot_establish_again() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let mut m = upgrade_msg(ID, &["demo-svc"], planned());
    let frozen = frozen_svc();
    m.act.as_mut().unwrap().origins = Some(vec![frozen]);
    let reply = r.apt_run(&m);
    assert_eq!(reply.state, State::Ended);
    let o = outcome(&reply);
    assert_eq!((o.changed, o.complete), (false, true), "{o:?}");
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::OriginChanged),
        "{o:?}"
    );
    assert_eq!(o.package.as_deref(), Some("demo-svc"));
    assert!(!r.dpkg_ran(), "nothing installed");
    let calls: Vec<Vec<String>> = r.calls("apt-get").into_iter().map(|c| c.0).collect();
    assert!(
        !calls.iter().any(|c| c == &install_argv(ID, &PINS)),
        "{calls:?}"
    );
}

/// Review P317-C1, inside the signed call: the request names `demo-svc`
/// and `libdemo1`, both installed by the effect set, but the click froze
/// only `demo-svc`'s origin. The wrapper refuses `origin_changed` naming
/// `libdemo1` before it resolves any origin, and nothing installs.
#[test]
fn apt_upgrade_refuses_a_requested_package_without_a_frozen_origin() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let mut m = upgrade_msg(ID, &["demo-svc", "libdemo1"], planned());
    m.act.as_mut().unwrap().origins = Some(vec![frozen_svc()]);
    let reply = r.apt_run(&m);
    assert_eq!(reply.state, State::Ended);
    let o = outcome(&reply);
    assert_eq!((o.changed, o.complete), (false, true), "{o:?}");
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::OriginChanged),
        "{o:?}"
    );
    assert_eq!(o.package.as_deref(), Some("libdemo1"), "{o:?}");
    assert!(!r.dpkg_ran(), "nothing installed");
}

/// `apt-upgrade`'s order: simulate, compare, download, unit check, then
/// the package step without `-s` (`--no-download`, so only the checked
/// files install), then the live check on the checked units.
#[test]
fn apt_upgrade_installs_the_checked_set_then_runs_the_live_check() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(reply.state, State::Ended);
    assert_eq!(reply.result.as_ref().unwrap().service_result, "success");
    let o = outcome(&reply);
    assert_eq!((o.changed, o.complete, &o.refused), (true, true, &None));
    assert_eq!(o.effect_set, Some(planned()));
    let calls = r.calls("apt-get");
    assert_eq!(
        calls.iter().map(|c| c.0.clone()).collect::<Vec<_>>(),
        [
            simulate_argv(&["demo-svc"]),
            simulate_argv(&PINS),
            download_argv(&PINS),
            install_argv(ID, &PINS)
        ]
    );
    assert_eq!(calls[3].1, apt_env());
    // The hook accepted the checked transaction before dpkg ran.
    assert!(r.dpkg_ran());
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: the transaction is the checked one")
    );
    // The live check read the checked unit through `systemctl show`.
    let shows: Vec<Vec<String>> = r
        .calls("systemctl")
        .into_iter()
        .map(|c| c.0)
        .filter(|a| a[0] == "show" && a.len() > 3)
        .collect();
    assert_eq!(
        shows,
        [strings(&["show", SHOW_PROPS, "--", "demo-svc.service"])]
    );
    assert!(
        r.out_text(ID)
            .contains("ud-root: installed; the live check passed")
    );
    // The signed set is refused at `act`, before anything is claimed, when
    // it is empty or holds a removal.
    for set in [
        vec![],
        effects(&[("demo-svc", Some("1.0-1"), None)]),
        effects(&[
            ("demo-old", Some("0.5-1"), None),
            ("demo-svc", Some("1.0-1"), Some("1:1.1-1")),
        ]),
    ] {
        let a = r.send(&frame(&upgrade_msg(ID2, &["demo-svc"], set)));
        assert_eq!(refused(&a), Refusal::BadArgument);
    }
    assert!(!r.requests().iter().any(|f| f.starts_with(ID2)));
}

/// A removal in the simulation refuses `apt-upgrade` before it downloads
/// anything (real apt with `--no-remove` exits with an error instead of
/// printing `Remv`; this is the defence behind it).
#[test]
fn apt_upgrade_refuses_a_removal_in_the_simulation() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    for line in ["Remv demo-old [0.5-1]\n", "Purg demo-old [0.5-1]\n"] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.apt("simulate", &format!("{APT_SIM}{line}"), "", 0);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
        let o = outcome(&reply);
        assert!(!o.changed && o.complete);
        let mut with = planned();
        with.insert(0, effects(&[("demo-old", Some("0.5-1"), None)]).remove(0));
        assert_eq!(o.effect_set, Some(with), "the set is reported as simulated");
        assert_eq!(r.apt_calls(), [simulate_argv(&["demo-svc"])]);
        assert_eq!(
            reply.result.as_ref().unwrap().exit_status.as_deref(),
            Some("1")
        );
    }
    // `apt-plan` reports a removal rather than refusing it.
    r.installed("demo-old", "0.5-1", &[]);
    r.apt(
        "simulate",
        &format!("{APT_SIM}Remv demo-old [0.5-1]\n"),
        "",
        0,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert!(outcome(&reply).refused.is_none());
    assert_eq!(outcome(&reply).effect_set.as_ref().unwrap().len(), 3);
}

/// The simulated set must equal the signed one field by field.
#[test]
fn apt_upgrade_refuses_an_effect_set_other_than_the_signed_one() {
    for signed in [
        effects(&[
            ("demo-svc", Some("1.0-1"), Some("1:1.2-1")),
            ("libdemo1", None, Some("2.0-1")),
        ]),
        effects(&[
            ("demo-svc", None, Some("1:1.1-1")),
            ("libdemo1", None, Some("2.0-1")),
        ]),
        effects(&[("demo-svc", Some("1.0-1"), Some("1:1.1-1"))]),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], signed));
        assert_eq!(refusal_of(&reply), (Refusal::EffectSetChanged, None));
        assert_eq!(outcome(&reply).effect_set, Some(planned()));
        assert_eq!(r.apt_calls(), [simulate_argv(&["demo-svc"])]);
    }
}

/// Only a root-owned regular file at apt's name in the archive cache,
/// whose `dpkg-deb --show` is the effect's package and candidate, is
/// checked and installed.
#[test]
fn downloads_outside_the_cache_foreign_owned_or_mismatched_refused() {
    let upgrade = |r: &Root| r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    // Not in the cache: `--download-only` left nothing there.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    std::fs::remove_file(r.p("stub/apt/download.copy")).unwrap();
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::DownloadMissing, Some(ARCHIVES.into()))
    );
    assert!(!r.installed_anything());
    // In the cache only as a link to a file elsewhere.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.copies(&[("/stub/pool/svc.deb", SVC_DEB)]);
    r.link(LIB_DEB, "/stub/pool/lib.deb");
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::InsecurePath, Some(LIB_DEB.into()))
    );
    assert!(!r.installed_anything());
    // Two architectures of the same candidate.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.copies(&[
        ("/stub/pool/svc.deb", SVC_DEB),
        ("/stub/pool/lib.deb", LIB_DEB),
        (
            "/stub/pool/lib.deb",
            "/var/cache/apt/archives/libdemo1_2.0-1_amd64.deb",
        ),
    ]);
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::DownloadAmbiguous, Some(ARCHIVES.into()))
    );
    assert!(!r.installed_anything());
    // Not owned by root: a file the build host's own root owns, seen as
    // the overflow uid in the namespace (the test's own files map to its
    // uid 0).
    let mut r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.copies(&[("/stub/pool/svc.deb", SVC_DEB)]);
    r.put(LIB_DEB, "");
    r.put(&format!("{LIB_DEB}.control"), "libdemo1\t2.0-1\n");
    r.bind("/usr/bin/env", LIB_DEB);
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::InsecurePath, Some(LIB_DEB.into()))
    );
    assert!(!r.installed_anything());
    // Group-writable.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.copies(&[("/stub/pool/svc.deb", SVC_DEB)]);
    r.deb_file(LIB_DEB, "libdemo1", "2.0-1", &[T::D("./")]);
    set_mode(&r.p(LIB_DEB), 0o664);
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::InsecurePath, Some(LIB_DEB.into()))
    );
    // `dpkg-deb --show` names another version.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/stub/pool/lib.deb.control", "libdemo1\t2.0-2\n");
    let reply = upgrade(&r);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::DebMismatch, Some(LIB_DEB.into()))
    );
    assert!(!r.installed_anything());
    // The epoch's file refused: its `%3a` is no plain path, so the
    // outcome drops the detail and the log names it.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/stub/pool/svc.deb.control", "demo-svc\t1:1.1-2\n");
    let reply = upgrade(&r);
    assert_eq!(refusal_of(&reply), (Refusal::DebMismatch, None));
    assert!(
        r.out_text(ID)
            .contains(&format!("ud-root: refused: deb_mismatch {SVC_DEB}"))
    );
}

/// A refusing unit check stops `apt-upgrade` before the package step: the
/// stub records that `apt-get install` without `-s` never ran.
#[test]
fn unit_check_refusal_installs_nothing() {
    let r = root_or_skip!();
    r.apt_fixture(REBOOT);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(UNIT.into()))
    );
    let o = outcome(&reply);
    assert!(!o.changed && o.complete && !o.parser_mismatch);
    assert_eq!(
        r.apt_calls(),
        [
            simulate_argv(&["demo-svc"]),
            simulate_argv(&PINS),
            download_argv(&PINS)
        ]
    );
    assert!(!r.installed_anything());
    // `apt-plan` refuses the same set.
    let r = root_or_skip!();
    r.apt_fixture(REBOOT);
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(UNIT.into()))
    );
    assert_eq!(outcome(&reply).effect_set, Some(planned()));
}

/// Audit W-M3: a unit shipped through a linked directory, through the real
/// wrapper's `apt-plan`. Debian's root-owned `/var/run -> /run` is on disk.
/// A unit through it lands in `/run/systemd/system`, which the check
/// selects by the package's path, so it is refused by that path, safe or
/// not; so is one through any other root-owned link, an installed version
/// listing one, and a new link a package ships into the unit directories.
/// Through merged `/usr`'s own `/lib` the unit is the `/usr/lib` file and
/// is checked: refused for its action, planned when safe. An ordinary
/// package passes beside `/var/run`, base-files' own link included.
#[test]
fn unit_through_a_linked_directory_is_refused() {
    let linked = |r: &Root| {
        r.put("/run/.keep", "");
        r.link("/var/run", "/run");
    };
    let plan = |r: &Root, entries: &[T<'_>]| {
        r.deb_file("/stub/pool/svc.deb", "demo-svc", "1:1.1-1", entries);
        r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]))
    };
    let through = "/var/run/systemd/system/demo-svc.service";
    let in_deb = "./var/run/systemd/system/demo-svc.service";
    for unit in [REBOOT, SAFE] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        linked(&r);
        let reply = plan(
            &r,
            &[T::D("./"), T::F(UNIT_IN_DEB, SAFE), T::F(in_deb, unit)],
        );
        assert_eq!(
            refusal_of(&reply),
            (Refusal::UnitLinkUnsupported, Some(through.into()))
        );
    }
    // `apt-upgrade` refuses it before the package step.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    r.deb_file(
        "/stub/pool/svc.deb",
        "demo-svc",
        "1:1.1-1",
        &[T::D("./"), T::F(UNIT_IN_DEB, SAFE), T::F(in_deb, REBOOT)],
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitLinkUnsupported, Some(through.into()))
    );
    assert!(!r.installed_anything());
    // Any other root-owned link to a unit directory.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/etc/systemd/system/README", "");
    r.link("/opt/units", "/etc/systemd/system");
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::F("./opt/units/demo-x.service", REBOOT),
        ],
    );
    assert_eq!(
        refusal_of(&reply),
        (
            Refusal::UnitLinkUnsupported,
            Some("/opt/units/demo-x.service".into())
        )
    );
    // The installed version lists a file through the link.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    r.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo", through]);
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitLinkUnsupported, Some(through.into()))
    );
    // A new link into the unit directories, which another package's file
    // could land through.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/etc/systemd/system/README", "");
    r.put("/opt/README", "");
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::L("./opt/units", "../etc/systemd/system"),
        ],
    );
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitLinkUnsupported, Some("/opt/units".into()))
    );
    // Through merged `/usr`'s `/lib`: the `/usr/lib` file, checked.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F("./lib/systemd/system/demo-svc.service", REBOOT),
        ],
    );
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(UNIT.into()))
    );
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F("./lib/systemd/system/demo-svc.service", SAFE),
        ],
    );
    let o = outcome(&reply);
    assert_eq!((&o.refused, &o.effect_set), (&None, &Some(planned())));
    // A generator through `/lib` is a generator, not a linked path.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::F("./lib/systemd/system-generators/demo", "#!/bin/sh\n"),
        ],
    );
    assert_eq!(refusal_of(&reply).0, Refusal::UnitGenerator);
    // An ordinary package beside `/var/run`: its own files there, and
    // base-files' link as it is on disk.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    linked(&r);
    let reply = plan(
        &r,
        &[
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::L("./var/run", "/run"),
            T::D("./var/run/demo-svc/"),
            T::L("./usr/bin/demo-old", "demo"),
            T::L(
                "./usr/share/doc/demo-svc/changelog.gz",
                "../../../lib/demo/changelog.gz",
            ),
        ],
    );
    let o = outcome(&reply);
    assert_eq!((&o.refused, &o.effect_set), (&None, &Some(planned())));
}

/// Review P247: `demo-svc`'s and `libdemo1`'s downloads in the apt
/// fixture's pool replaced, the plan run through the real wrapper.
fn p247_plan(r: &Root, svc: &[T<'_>], lib: &[T<'_>]) -> Reply {
    r.deb_file("/stub/pool/svc.deb", "demo-svc", "1:1.1-1", svc);
    r.deb_file("/stub/pool/lib.deb", "libdemo1", "2.0-1", lib);
    r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]))
}

const LIB: T<'static> = T::F("./usr/lib/libdemo.so.1", "library");

fn p247_planned(reply: &Reply) {
    let o = outcome(reply);
    assert_eq!((&o.refused, &o.effect_set), (&None, &Some(planned())));
}

/// Review P247-C1: `libdemo1` adds `/opt/view -> /`, and `demo-svc`, in
/// the same transaction, ships a reboot unit beneath it. The link to `/`
/// is refused, by its path; so is the upgrade, before the package step.
#[test]
fn p247_c1_a_new_link_to_the_root_is_refused() {
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./opt/view/etc/systemd/system/demo-x.service", REBOOT),
    ];
    let lib = [T::D("./"), LIB, T::L("./opt/view", "/")];
    for opt in [false, true] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        if opt {
            r.put("/opt/README", "");
        }
        let reply = p247_plan(&r, &svc, &lib);
        assert_eq!(
            refusal_of(&reply),
            (Refusal::UnitLinkUnsupported, Some("/opt/view".into()))
        );
    }
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.deb_file("/stub/pool/svc.deb", "demo-svc", "1:1.1-1", &svc);
    r.deb_file("/stub/pool/lib.deb", "libdemo1", "2.0-1", &lib);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitLinkUnsupported, Some("/opt/view".into()))
    );
    assert!(!r.installed_anything());
}

/// Review P247-C2: dpkg writes a conffile through a link at its path. An
/// installed `/etc/demo.conf` linked to a unit file, named a conffile by
/// the download's control archive or by dpkg's record of the installed
/// version, is refused; a conffile linked elsewhere, or a plain one, is
/// planned.
#[test]
fn p247_c2_a_linked_conffile_is_refused() {
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./etc/demo.conf", REBOOT),
    ];
    let lib = [T::D("./"), LIB];
    let ctrl = tar(&[T::F("./conffiles", "/etc/demo.conf\n")]);
    for (target, by_candidate, refused) in [
        (Some("/etc/systemd/system/demo-x.service"), true, true),
        (Some("/etc/systemd/system/demo-x.service"), false, true),
        (Some("../usr/lib/systemd/system/demo-x.service"), true, true),
        (Some("/etc/demo-real.conf"), true, false),
        (None, true, false),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/etc/systemd/system/README", "");
        r.put("/etc/demo-real.conf", "");
        match target {
            Some(t) => r.link("/etc/demo.conf", t),
            None => r.put("/etc/demo.conf", "mode=1\n"),
        }
        if by_candidate {
            std::fs::write(r.p("/stub/pool/svc.deb.ctrl"), &ctrl).unwrap();
        } else {
            r.put(
                "/stub/dpkg/demo-svc/conffiles",
                " /etc/demo.conf 0123456789abcdef0123456789abcdef\n",
            );
        }
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some("/etc/demo.conf".into())),
                "{target:?}"
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P247-C3: an account other than root that can replace an entry
/// on a path dpkg writes could swap in a link after the check. A package
/// path under a group- or world-writable `/opt/app` is refused, as under
/// a sticky one where the next entry is absent; under root's 0755 one,
/// or a sticky one whose entry on the path is root's, it is planned.
#[test]
fn p247_c3_a_replaceable_directory_on_the_path_is_refused() {
    let path = "/opt/app/staging/demo.service";
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./opt/app/staging/demo.service", SAFE),
    ];
    let lib = [T::D("./"), LIB];
    for (mode, staging, refused) in [
        (0o777, true, true),
        (0o775, true, true),
        (0o2775, true, true),
        (0o1777, false, true),
        (0o755, true, false),
        (0o755, false, false),
        (0o1777, true, false),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        if staging {
            r.put("/opt/app/staging/README", "");
        } else {
            r.put("/opt/app/README", "");
        }
        set_mode(&r.p("/opt/app"), mode);
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some(path.into())),
                "{mode:o} {staging}"
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P247-C4: a local diversion sends `demo-svc`'s
/// `/usr/share/demo/template` to a unit file, so the download's reboot
/// unit would land there: refused by the package's path. So is a
/// diversion `demo-svc` makes into the unit directories. An ordinary
/// diversion elsewhere, or one of the package's own, is planned.
#[test]
fn p247_c4_a_diversion_into_the_units_is_refused() {
    let from = "/usr/share/demo/template";
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./usr/share/demo/template", REBOOT),
    ];
    let lib = [T::D("./"), LIB];
    for (to, by, refused) in [
        ("/etc/systemd/system/demo-x.service", ":", Some(from)),
        (
            "/etc/systemd/system/demo-x.service",
            "demo-other",
            Some(from),
        ),
        ("/lib/systemd/system/demo-x.service", ":", Some(from)),
        ("/etc/systemd/system/demo-x.service", "demo-svc", Some(from)),
        ("/usr/share/demo/template.distrib", ":", None),
        ("/usr/share/demo/template.distrib", "demo-other", None),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/etc/systemd/system/README", "");
        r.put("/var/lib/dpkg/diversions", &format!("{from}\n{to}\n{by}\n"));
        let reply = p247_plan(&r, &svc, &lib);
        match refused {
            Some(p) => assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some(p.into())),
                "{to} {by}"
            ),
            None => p247_planned(&reply),
        }
    }
}

/// A default ACL on `inside` (a directory of the test's root) whose
/// owning group may write: what a directory created inside inherits.
/// `false` if the file system takes no ACL.
fn default_acl_group_write(r: &Root, inside: &str) -> bool {
    use rustix::fs::{XattrFlags, setxattr};
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in [
        (0x01u16, 7u16, u32::MAX),
        (0x04, 7, u32::MAX),
        (0x20, 5, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(perm.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    skip::supported(
        "setting a default ACL",
        setxattr(
            r.p(inside),
            "system.posix_acl_default",
            &acl,
            XattrFlags::empty(),
        ),
    )
}

/// Review P249-C1: `libdemo1` makes `/opt/app/staging` (absent, under
/// root's 0755 `/opt/app`), and `demo-svc` ships a file beneath it in the
/// same transaction. The directory the transaction makes is judged by its
/// header: root's and writable by no group or other (sticky or not), or
/// a statoverride that makes it so; otherwise refused by its path. Also
/// when it exists already (a conservative policy: dpkg leaves an existing
/// directory's mode alone), and
/// when `/opt/app` carries a default ACL granting write. Made implicitly
/// (no header), it is root's 0755, and planned.
#[test]
fn p249_c1_a_directory_the_transaction_makes_must_be_roots() {
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./opt/app/staging/slot/demo.service", SAFE),
    ];
    let staging = "/opt/app/staging";
    for (dir, exists, statoverride, refused) in [
        (Some((0o777, 0, "root")), false, None, true),
        (Some((0o775, 0, "root")), false, None, true),
        (Some((0o1777, 0, "root")), false, None, true),
        (Some((0o755, 1000, "demo")), false, None, true),
        (Some((0o777, 0, "root")), true, None, true),
        (
            Some((0o755, 0, "root")),
            false,
            Some("demo demo 0755"),
            true,
        ),
        (
            Some((0o777, 0, "root")),
            false,
            Some("root root 0755"),
            false,
        ),
        (Some((0o755, 0, "root")), false, None, false),
        (Some((0o755, 0, "root")), true, None, false),
        (None, false, None, false),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        if exists {
            r.put("/opt/app/staging/README", "");
        } else {
            r.put("/opt/app/README", "");
        }
        if let Some(o) = statoverride {
            r.put("/var/lib/dpkg/statoverride", &format!("{o} {staging}\n"));
        }
        let mut lib = vec![T::D("./"), LIB];
        if let Some((mode, uid, uname)) = dir {
            lib.push(T::Dx("./opt/app/staging/", mode, uid, uname));
        }
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some(staging.into())),
                "{dir:?} {exists} {statoverride:?}"
            );
        } else {
            p247_planned(&reply);
        }
    }
    // An inherited ACL: refused, whether `staging` is made with a header
    // or implicitly.
    for with_header in [true, false] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/opt/app/README", "");
        if !default_acl_group_write(&r, "/opt/app") {
            skip::report(
                "the inherited-ACL cases",
                "this file system takes no POSIX ACL",
            );
            return;
        }
        let mut lib = vec![T::D("./"), LIB];
        if with_header {
            lib.push(T::Dx("./opt/app/staging/", 0o755, 0, "root"));
        }
        let reply = p247_plan(&r, &svc, &lib);
        let (code, path) = refusal_of(&reply);
        assert_eq!(code, Refusal::UnitLinkUnsupported);
        assert!(
            path.as_deref().is_some_and(|p| p.starts_with(staging)),
            "{path:?}"
        );
    }
}

/// Review P249-C2: a configure-only repair of `libpend1`, whose conffile
/// `/etc/demo.conf` is a root-owned link to a unit file with dpkg's new
/// version pending beside it, is refused before `dpkg --configure -a`
/// runs, by the plan and by the repair; a plain conffile is configured.
#[test]
fn p249_c2_a_pending_linked_conffile_is_refused_by_repair() {
    for linked in [true, false] {
        for plan in [true, false] {
            let r = root_or_skip!();
            r.repair_fixture(SAFE);
            r.apt(
                "simulate",
                "Conf libpend1 (1.0-1 Demo:13/stable [amd64])\n",
                "",
                0,
            );
            r.put("/etc/systemd/system/README", "");
            if linked {
                r.link("/etc/demo.conf", "/etc/systemd/system/demo-x.service");
            } else {
                r.put("/etc/demo.conf", "mode=1\n");
            }
            r.put("/etc/demo.conf.dpkg-new", REBOOT);
            r.put(
                "/stub/dpkg/libpend1/conffiles",
                " /etc/demo.conf 0123456789abcdef0123456789abcdef\n",
            );
            let reply = if plan {
                r.apt_run(&act_msg(ID, "apt-plan-repair", &[]))
            } else {
                r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], vec![]))
            };
            if linked {
                assert_eq!(
                    refusal_of(&reply),
                    (Refusal::UnitLinkUnsupported, Some("/etc/demo.conf".into())),
                    "plan {plan}"
                );
                assert!(!r.configured());
            } else {
                let o = outcome(&reply);
                assert!(o.refused.is_none(), "{o:?}");
                assert_eq!(r.configured(), !plan);
            }
        }
    }
}

/// Review P249-C3: a local diversion sends `/opt/template/link` to
/// `/etc/alias`; `libdemo1` ships that link reading `systemd/system`,
/// harmless where it is written in the archive and the unit directory
/// where it is installed, and `demo-svc` ships a file beneath
/// `/etc/alias`. Refused by the link's path. Without the diversion, or
/// with the link reading elsewhere, planned.
#[test]
fn p249_c3_a_diverted_relative_link_is_read_where_it_lands() {
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./etc/alias/demo.service", REBOOT),
    ];
    for (diverted, target, refused) in [
        (true, "systemd/system", true),
        (false, "systemd/system", false),
        (true, "demo-elsewhere", false),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/etc/systemd/system/README", "");
        r.put("/opt/README", "");
        if diverted {
            r.put(
                "/var/lib/dpkg/diversions",
                "/opt/template/link\n/etc/alias\n:\n",
            );
        }
        let lib = [T::D("./"), LIB, T::L("./opt/template/link", target)];
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (
                    Refusal::UnitLinkUnsupported,
                    Some("/opt/template/link".into())
                ),
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P251-C1: the statoverride record dpkg applies is found by
/// dpkg's key. `#1000 #0 755 /./opt/app/staging` gives the directory
/// `libdemo1` makes to account 1000, so it is refused though its header is
/// root's 0755; a safe record for `/lib/demo/staging` gives the shipped
/// `/usr/lib/demo/staging` (0777) nothing, so it is refused too; the exact
/// spelling's safe record is applied.
#[test]
fn p251_c1_statoverrides_by_dpkgs_key() {
    for (dir, file, mode, record, refused) in [
        (
            "/opt/app/staging",
            "./opt/app/staging/slot/demo.service",
            0o755,
            "#1000 #0 755 /./opt/app/staging",
            true,
        ),
        (
            "/usr/lib/demo/staging",
            "./usr/lib/demo/staging/slot/demo.service",
            0o777,
            "root root 0755 /lib/demo/staging",
            true,
        ),
        (
            "/usr/lib/demo/staging",
            "./usr/lib/demo/staging/slot/demo.service",
            0o777,
            "root root 0755 /usr/lib/demo/staging",
            false,
        ),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/opt/app/README", "");
        r.put("/usr/lib/demo/README", "");
        r.put("/var/lib/dpkg/statoverride", &format!("{record}\n"));
        let header = format!(".{dir}/");
        let svc = [T::D("./"), T::F(UNIT_IN_DEB, SAFE), T::F(file, SAFE)];
        let lib = [T::D("./"), LIB, T::Dx(&header, mode, 0, "root")];
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some(dir.into())),
                "{record}"
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P251-C2: a drop-in directory `libdemo1` ships at 0777, kept for
/// the unit analysis, is judged by its header too: `demo-svc`'s file
/// beneath it is refused by the directory's path. At root's 0755 it is
/// planned.
#[test]
fn p251_c2_a_drop_in_directory_is_judged_by_its_header() {
    let dropin = "/usr/lib/systemd/system/demo-svc.service.d";
    for (mode, refused) in [(0o777, true), (0o755, false)] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        let svc = [
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::F(
                "./usr/lib/systemd/system/demo-svc.service.d/staging/override.conf",
                "[Unit]\nFailureAction=reboot\n",
            ),
        ];
        let lib = [
            T::D("./"),
            LIB,
            T::Dx(
                "./usr/lib/systemd/system/demo-svc.service.d/",
                mode,
                0,
                "root",
            ),
        ];
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some(dropin.into()))
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P251-C3: a configure-only repair of `libpend1`, whose ordinary
/// conffile is a unit file with dpkg's pending new version beside it, is
/// refused by the pending file before `dpkg --configure -a`, by the plan
/// and by the repair. Without the pending file, or with the conffile
/// elsewhere, it is configured.
#[test]
fn p251_c3_a_pending_unit_conffile_is_refused_by_repair() {
    let unit = "/etc/systemd/system/demo-pend.service";
    for (conffile, pending, refused) in [
        (unit, true, true),
        (unit, false, false),
        ("/etc/demo-pend.conf", true, false),
    ] {
        for plan in [true, false] {
            let r = root_or_skip!();
            r.repair_fixture(SAFE);
            r.apt(
                "simulate",
                "Conf libpend1 (1.0-1 Demo:13/stable [amd64])\n",
                "",
                0,
            );
            r.put(conffile, SAFE);
            if pending {
                r.put(&format!("{conffile}.dpkg-new"), REBOOT);
            }
            r.put(
                "/stub/dpkg/libpend1/conffiles",
                &format!(" {conffile} 0123456789abcdef0123456789abcdef\n"),
            );
            let reply = if plan {
                r.apt_run(&act_msg(ID, "apt-plan-repair", &[]))
            } else {
                r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], vec![]))
            };
            if refused {
                assert_eq!(
                    refusal_of(&reply),
                    (
                        Refusal::UnitLinkUnsupported,
                        Some(format!("{conffile}.dpkg-new"))
                    ),
                    "plan {plan}"
                );
                assert!(!r.configured());
            } else {
                let o = outcome(&reply);
                assert!(o.refused.is_none(), "{conffile} {pending}: {o:?}");
                assert_eq!(r.configured(), !plan);
            }
        }
    }
}

/// Review P251-C4: a root-owned `/opt/alias ->
/// /opt/staging/slot/../../systemd/system`, with `/opt/staging` absent.
/// `libdemo1` makes `/opt/staging` at 0777, and `demo-svc` ships a file
/// beneath `/opt/alias`: the directory `..` leaves is still one the path
/// goes through, so it is refused by its header. At root's 0755, planned.
#[test]
fn p251_c4_a_directory_dot_dot_leaves_is_judged() {
    for (mode, refused) in [(0o777, true), (0o755, false)] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/opt/README", "");
        r.link("/opt/alias", "/opt/staging/slot/../../systemd/system");
        let svc = [
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::F("./opt/alias/demo.service", REBOOT),
        ];
        let lib = [T::D("./"), LIB, T::Dx("./opt/staging/", mode, 0, "root")];
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some("/opt/staging".into()))
            );
        } else {
            p247_planned(&reply);
        }
    }
}

/// Review P253-C1: a root-owned `/opt/staging` link, dangling to
/// `/opt/absent`, which dpkg replaces with the directory `libdemo1`
/// ships; `demo-svc` ships a file beneath it. The link's own entry is one
/// the path goes through, so a 0777 header there is refused by its path,
/// as for a link to an existing directory (kept by dpkg; judged the same,
/// conservatively). A root 0755 header is planned, and so is an ordinary
/// package shipping `./lib/` and `./lib/systemd/system/` headers through
/// merged `/usr`'s `/lib` link.
#[test]
fn p253_c1_a_followed_links_own_entry_is_judged() {
    for (target, mode, refused) in [
        ("/opt/absent", 0o777, true),
        ("/opt/real", 0o777, true),
        ("/opt/absent", 0o755, false),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/opt/real/README", "");
        r.link("/opt/staging", target);
        let svc = [
            T::D("./"),
            T::F(UNIT_IN_DEB, SAFE),
            T::F("./opt/staging/slot/demo.service", REBOOT),
        ];
        let lib = [T::D("./"), LIB, T::Dx("./opt/staging/", mode, 0, "root")];
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (Refusal::UnitLinkUnsupported, Some("/opt/staging".into())),
                "{target} {mode:o}"
            );
        } else {
            p247_planned(&reply);
        }
    }
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let svc = [
        T::D("./"),
        T::Dx("./lib/", 0o755, 0, "root"),
        T::Dx("./lib/systemd/", 0o755, 0, "root"),
        T::Dx("./lib/systemd/system/", 0o755, 0, "root"),
        T::F("./lib/systemd/system/demo-svc.service", SAFE),
    ];
    p247_planned(&p247_plan(&r, &svc, &[T::D("./"), LIB]));
}

/// Review P255-C1: `libdemo1` ships a new link `/opt/demo-current ->
/// /var/lib/demo-state`, a directory another account can change (0777
/// here; the namespace has root alone), where `slot` already leads into
/// the unit directories; `demo-svc` ships a reboot unit beneath the link.
/// The new link is refused by its path. A root 0755 target plans, and so
/// does base-files' `/var/lock -> /run/lock` (sticky 1777) as it is on
/// disk already, which the walk of each path beneath it judges.
#[test]
fn p255_c1_a_new_link_to_a_changeable_directory_is_refused() {
    let svc = [
        T::D("./"),
        T::F(UNIT_IN_DEB, SAFE),
        T::F("./opt/demo-current/slot/demo.service", REBOOT),
    ];
    let lib = [
        T::D("./"),
        LIB,
        T::L("./opt/demo-current", "/var/lib/demo-state"),
    ];
    for (mode, refused) in [(0o777, true), (0o1777, true), (0o775, true), (0o755, false)] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("/opt/README", "");
        r.put("/etc/systemd/system/README", "");
        r.link("/var/lib/demo-state/slot", "/etc/systemd/system");
        set_mode(&r.p("/var/lib/demo-state"), mode);
        let reply = p247_plan(&r, &svc, &lib);
        if refused {
            assert_eq!(
                refusal_of(&reply),
                (
                    Refusal::UnitLinkUnsupported,
                    Some("/opt/demo-current".into())
                ),
                "{mode:o}"
            );
        } else {
            p247_planned(&reply);
        }
    }
    // A default ACL granting write on the target: refused too.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/opt/README", "");
    r.put("/var/lib/demo-state/README", "");
    if default_acl_group_write(&r, "/var/lib/demo-state") {
        let reply = p247_plan(&r, &svc, &lib);
        assert_eq!(
            refusal_of(&reply),
            (
                Refusal::UnitLinkUnsupported,
                Some("/opt/demo-current".into())
            )
        );
    } else {
        skip::report(
            "the default-ACL target case",
            "this file system takes no POSIX ACL",
        );
    }
    // base-files' own link, already on disk to a sticky directory.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("/run/lock/README", "");
    set_mode(&r.p("/run/lock"), 0o1777);
    r.link("/var/lock", "/run/lock");
    let lib = [T::D("./"), LIB, T::L("./var/lock", "/run/lock")];
    p247_planned(&p247_plan(&r, &[T::D("./"), T::F(UNIT_IN_DEB, SAFE)], &lib));
}

/// The live check after the package step refusing is a parser mismatch:
/// the outcome says changed, carries the live check's refusal, and the
/// step's exit is a failure.
#[test]
fn live_check_failure_after_the_install_is_a_parser_mismatch() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.shows(
        "demo-svc.service",
        &block("demo-svc.service", &[("FailureAction", "reboot")]),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.complete && o.parser_mismatch, "{o:?}");
    assert_eq!(o.refused.as_ref().unwrap().code, Refusal::UnitRebootAction);
    assert!(r.installed_anything());
    assert_eq!(
        reply.result.as_ref().unwrap().exit_status.as_deref(),
        Some("1")
    );
    assert!(r.out_text(ID).contains("a parser mismatch"));
    // A package step that fails still gets its live check; passing it, the
    // failure is apt's.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.apt(
        "install",
        "",
        "E: Sub-process /usr/bin/dpkg returned an error code (1)\n",
        100,
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.complete && !o.parser_mismatch);
    assert_eq!(refusal_of(&reply), (Refusal::AptFailed, None));
    assert!(
        r.calls("systemctl")
            .iter()
            .any(|c| c.0.len() > 3 && c.0[0] == "show")
    );
}

/// `unit_view_stale` from the unit check: exactly one `daemon-reload` and
/// one plan again, never a loop.
#[test]
fn unit_view_stale_leads_to_one_reload_and_one_plan_again() {
    let wants = "[Unit]\nWants=demo-dep.service\n[Service]\nExecStart=/usr/bin/demo\n";
    let stale = block("demo-dep.service", &[("NeedDaemonReload", "yes")]);
    let reloads = |r: &Root| {
        r.calls("systemctl")
            .iter()
            .filter(|c| c.0 == ["daemon-reload"])
            .count()
    };
    // The reload makes the view current: the second plan passes.
    let r = root_or_skip!();
    r.apt_fixture(wants);
    r.shows("demo-dep.service", &stale);
    r.put(
        "stub/reload/demo-dep.service",
        &block("demo-dep.service", &[]),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.refused.is_none() && o.changed, "{o:?}");
    assert_eq!(reloads(&r), 1);
    assert_eq!(
        r.apt_calls(),
        [
            simulate_argv(&["demo-svc"]),
            simulate_argv(&PINS),
            download_argv(&PINS),
            simulate_argv(&["demo-svc"]),
            simulate_argv(&PINS),
            download_argv(&PINS),
            install_argv(ID, &PINS),
        ]
    );
    // Still stale after the reload: refused, after one reload only.
    let r = root_or_skip!();
    r.apt_fixture(wants);
    r.shows("demo-dep.service", &stale);
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(
        refusal_of(&reply).0,
        Refusal::UnitViewStale,
        "{:?}",
        reply.outcome
    );
    assert_eq!(reloads(&r), 1);
    assert_eq!(
        r.apt_calls(),
        [
            simulate_argv(&["demo-svc"]),
            download_argv(&PINS),
            simulate_argv(&["demo-svc"]),
            download_argv(&PINS),
        ]
    );
    assert!(!r.installed_anything());
}

/// A held apt or dpkg lock fails at once, as `apt_locked` naming the lock;
/// apt's own message reaches the log. Any other failure is `apt_failed`.
#[test]
fn lock_contention_refused_as_apt_locked() {
    let held = |path: &str| {
        format!("E: Could not get lock {path}. It is held by process 4242 (unattended-upgr)\n")
    };
    // `apt-plan`'s download.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.apt(
        "download",
        "",
        &format!(
            "{}E: Unable to lock directory /var/cache/apt/archives/\n",
            held("/var/cache/apt/archives/lock")
        ),
        100,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(
        refusal_of(&reply),
        (
            Refusal::AptLocked,
            Some("/var/cache/apt/archives/lock".into())
        )
    );
    assert!(r.out_text(ID).contains("It is held by process 4242"));
    // `apt-refresh`.
    let r = root_or_skip!();
    r.apt("update", "", &held("/var/lib/apt/lists/lock"), 100);
    let reply = r.apt_run(&act_msg(ID, "apt-refresh", &[]));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::AptLocked, Some("/var/lib/apt/lists/lock".into()))
    );
    // `apt-upgrade`'s package step: reported as changed, since the desk
    // trusts no message to say nothing ran.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.apt("install", "", &held("/var/lib/dpkg/lock-frontend"), 100);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (
            Refusal::AptLocked,
            Some("/var/lib/dpkg/lock-frontend".into())
        )
    );
    assert!(outcome(&reply).changed);
    // A failure without a lock message, and a lock message on success.
    let r = root_or_skip!();
    r.apt("update", "", "E: The repository is not signed.\n", 100);
    let reply = r.apt_run(&act_msg(ID, "apt-refresh", &[]));
    assert_eq!(refusal_of(&reply), (Refusal::AptFailed, None));
    let r = root_or_skip!();
    r.apt("update", "", &held("/var/lib/apt/lists/lock"), 0);
    let reply = r.apt_run(&act_msg(ID, "apt-refresh", &[]));
    assert!(outcome(&reply).refused.is_none());
}

/// A simulation line outside the effect-set grammar refuses the plan
/// before anything is downloaded.
#[test]
fn unparsable_simulation_line_refused() {
    for line in [
        "Inst demo-svc [1.0-1] 1:1.1-1\n",
        "Inst libdemo2:i386 (2.0-1 Demo:13/stable [i386])\n",
        "Inst libdemo1 (2.0-1 Demo:13/stable [all])\n",
        "Remv demo-old\n",
        // Suffixes that are not apt's markers (audit W-M2).
        "Inst libdemo2 (2.0-1 Demo:13/stable [all]) [libdemo1 ]\n",
        "Inst libdemo2 (2.0-1 Demo:13/stable [all]) [] []\n",
        "Inst libdemo2 (2.0-1 Demo:13/stable [all]) broken\n",
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.apt("simulate", &format!("{APT_SIM}{line}"), "", 0);
        let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::AptOutputUnparsed, None),
            "{line:?}"
        );
        assert_eq!(outcome(&reply).effect_set, None);
        assert_eq!(r.apt_calls(), [simulate_argv(&["demo-svc"])], "{line:?}");
    }
}

/// apt's markers of a state broken between two of its steps (audit W-M2):
/// a co-versioned group, each line marked as Debian 13's apt marks an
/// `openssh` group, or with a conflict entry and a broken list, is planned
/// and upgraded with the set of the unmarked lines; the raw lines stay in
/// the request's output.
#[test]
fn apt_markers_between_steps_are_planned() {
    let svc = "[amd64])\nInst libdemo1";
    let lib = "stable-security [all])\n";
    for (on_svc, on_lib) in [
        (" []", " []"),
        (" [demo-svc:amd64 on libdemo1:all]", " [demo-svc:amd64 ]"),
    ] {
        let sim = APT_SIM
            .replacen(svc, &format!("[amd64]){on_svc}\nInst libdemo1"), 1)
            .replacen(lib, &format!("stable-security [all]){on_lib}\n"), 1);
        assert_ne!(sim, APT_SIM);
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.apt("simulate", &sim, "", 0);
        let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
        let o = outcome(&reply);
        assert_eq!((&o.refused, &o.effect_set), (&None, &Some(planned())));
        assert_eq!(
            r.apt_calls(),
            [
                simulate_argv(&["demo-svc"]),
                download_argv(&PINS),
                strings(&["--version"])
            ]
        );
        let out = r.out_text(ID);
        assert!(
            out.contains(&format!("Demo:13/stable [amd64]){on_svc}\n")),
            "{out}"
        );
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.apt("simulate", &sim, "", 0);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        let o = outcome(&reply);
        assert_eq!((o.changed, o.complete, &o.refused), (true, true, &None));
        assert_eq!(o.effect_set, Some(planned()));
        assert!(r.dpkg_ran());
    }
}

/// `apt-refresh` runs `apt-get update` in its unit, with the fixed
/// options and environment.
#[test]
fn apt_refresh_runs_apt_get_update_in_its_unit() {
    let r = root_or_skip!();
    let reply = r.apt_run(&act_msg(ID, "apt-refresh", &[]));
    assert_eq!(reply.state, State::Ended);
    let o = outcome(&reply);
    assert_eq!(
        (o.verb.as_str(), o.complete, &o.refused),
        ("apt-refresh", true, &None)
    );
    let calls = r.calls("apt-get");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        apt_argv(&["-o", "APT::Update::Error-Mode=any", "update"])
    );
    assert_eq!(calls[0].1, apt_env());
}

/// The step runs only inside its request's unit, only while the request
/// is launched, and only once; refused, it writes nothing.
#[test]
fn apt_step_runs_only_inside_its_unit_and_once() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    // The default stub manager marks the unit loaded and runs nothing.
    assert_eq!(
        state(&r.send(&frame(&act_msg(ID, "apt-plan", &["demo-svc"])))),
        State::Started
    );
    let unit = format!("0::/system.slice/ud-req-{ID}.service\n");
    let other = format!("0::/system.slice/ud-req-{ID2}.service\n");
    assert_eq!(r.step(ID, &other), Some(silent_status(Refusal::NotInUnit)));
    assert_eq!(
        r.step(ID, "0::/user.slice/x.service\n"),
        Some(silent_status(Refusal::NotInUnit))
    );
    assert!(r.apt_calls().is_empty());
    assert_eq!(r.status(ID).reply.unwrap().outcome, None);
    assert_eq!(r.step(ID, &unit), Some(0));
    assert_eq!(
        outcome(&r.status(ID).reply.unwrap()).effect_set,
        Some(planned())
    );
    let calls = r.apt_calls().len();
    assert_eq!(r.step(ID, &unit), Some(silent_status(Refusal::Reused)));
    assert_eq!(r.apt_calls().len(), calls, "the second step ran nothing");
    // A request that is not launched, or not an apt verb's.
    assert_eq!(
        r.step(ID2, &other),
        Some(silent_status(Refusal::NoSuchRequest))
    );
    let a = r.act(ID2, &["demo-tool"]);
    assert_eq!(state(&a), State::Started);
    assert_eq!(r.step(ID2, &other), Some(silent_status(Refusal::BadState)));
    assert_eq!(r.apt_calls().len(), calls);
}

// --- review P158: binding the checked archives to the transaction ---

impl Root {
    /// `apt-verify <id>` run directly with `cgroup` as `/proc/self/cgroup`
    /// and [`HOOK_GOOD`] on standard input.
    fn verify(&self, id: &str, cgroup: &str) -> Option<i32> {
        std::fs::write(self.p("proc/self/cgroup"), cgroup).unwrap();
        let child = self.spawn(
            &[WRAPPER_PATH, "apt-verify", id],
            &[],
            hook_input(HOOK_GOOD).as_bytes(),
        );
        child.wait_with_output().unwrap().status.code()
    }
}

/// The hook refuses `(code, package)`, dpkg never runs, and the outcome
/// says so: not changed (review P329-5: the hook never accepted, so dpkg
/// never ran), complete, refused.
fn hook_refused(r: &Root, package: Option<&str>) -> Option<String> {
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(!o.changed && o.complete && !o.parser_mismatch, "{o:?}");
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::AptTransactionMismatch),
        "{o:?}"
    );
    assert_eq!(o.package.as_deref(), package, "{o:?}");
    assert!(!r.dpkg_ran(), "dpkg never ran");
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: refused: apt_transaction_mismatch")
    );
    o.refused.as_ref().unwrap().detail.clone()
}

/// Review P158-C1: what apt hands dpkg must be exactly the files the unit
/// check passed. The cached v2 was checked while v3 arrived; apt then
/// picks v3, or the same path with other bytes: the hook refuses before
/// dpkg runs.
#[test]
fn checked_archives_are_bound_to_the_transaction() {
    // v3 of the package, from another file of the cache.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.deb_file(
        "/var/cache/apt/archives/demo-svc_1%3a1.2-1_amd64.deb",
        "demo-svc",
        "1:1.2-1",
        &[T::F(UNIT_IN_DEB, REBOOT)],
    );
    r.hook_in(&HOOK_GOOD.replace(
        "1:1.1-1 amd64 none /var/cache/apt/archives/demo-svc_1%3a1.1-1_amd64.deb",
        "1:1.2-1 amd64 none /var/cache/apt/archives/demo-svc_1%3a1.2-1_amd64.deb",
    ));
    assert_eq!(hook_refused(&r, Some("demo-svc")), None);
    // The checked version, from another path (apt's partial directory).
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let partial = "/var/cache/apt/archives/partial/libdemo1_2.0-1_all.deb";
    r.deb_file(partial, "libdemo1", "2.0-1", &[T::D("./")]);
    r.hook_in(&HOOK_GOOD.replace(LIB_DEB, partial));
    assert_eq!(hook_refused(&r, Some("libdemo1")), Some(partial.into()));
    // The checked path with other bytes since the check.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.deb_file(
        "/stub/pool/other.deb",
        "libdemo1",
        "2.0-1",
        &[T::F("./usr/lib/other", "x")],
    );
    r.put(
        "stub/apt/install.copy",
        &format!("/stub/pool/other.deb {LIB_DEB}\n"),
    );
    assert_eq!(hook_refused(&r, Some("libdemo1")), Some(LIB_DEB.into()));
    // A package outside the set unpacked, one of the set left out, or
    // unpacked twice.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.hook_in(&format!(
        "{HOOK_GOOD}libextra1 - - none < 1.0 amd64 none /var/cache/apt/archives/libextra1_1.0_amd64.deb\n"
    ));
    hook_refused(&r, Some("libextra1"));
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.hook_in(
        &HOOK_GOOD
            .lines()
            .filter(|l| !(l.starts_with("libdemo1") && l.ends_with(".deb")))
            .map(|l| format!("{l}\n"))
            .collect::<String>(),
    );
    hook_refused(&r, Some("libdemo1"));
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let first = HOOK_GOOD.lines().next().unwrap();
    r.hook_in(&format!("{first}\n{HOOK_GOOD}"));
    hook_refused(&r, Some("demo-svc"));
}

/// Review P158-C2 (the hook's half), and protocol 3: no `**REMOVE**`, no
/// configuration of a package outside the set, no lower protocol, nothing
/// unparsable.
#[test]
fn hook_refuses_removals_foreign_configures_and_lower_protocols() {
    for (actions, package) in [
        (
            format!("{HOOK_GOOD}libother1 1.0-1 amd64 none = 1.0-1 amd64 none **CONFIGURE**\n"),
            Some("libother1"),
        ),
        (
            format!("{HOOK_GOOD}demo-old 0.5-1 amd64 none > - - none **REMOVE**\n"),
            Some("demo-old"),
        ),
        (
            format!("{HOOK_GOOD}demo-svc 1.0-1 amd64 none > - - none **REMOVE**\n"),
            Some("demo-svc"),
        ),
        (
            HOOK_GOOD.replace(
                "demo-svc 1.0-1 amd64 none < 1:1.1-1 amd64 none **CONFIGURE**",
                "demo-svc 1.0-1 amd64 none = 1.0-1 amd64 none **CONFIGURE**",
            ),
            Some("demo-svc"),
        ),
        (format!("{HOOK_GOOD}not an action line\n"), None),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.hook_in(&actions);
        hook_refused(&r, package);
    }
    // Version 2 (and 1's bare file names).
    for input in [
        format!("VERSION 2\nAPT::Architecture=amd64\n\ndemo-svc 1.0-1 < 1:1.1-1 {SVC_DEB}\n"),
        format!("{SVC_DEB}\n{LIB_DEB}\n"),
    ] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put("stub/apt/hook.in", &input);
        hook_refused(&r, None);
    }
}

/// Review P158-C2: dpkg's unfinished work refuses, before the simulation
/// and again right before the package step, naming the package.
#[test]
fn pending_dpkg_work_refused_before_the_simulation_and_the_install() {
    // Installed, configuration files only, not installed: fine.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db(
        "stub/dpkg-all",
        "demo-svc\t1.0-1\tii \nlibold1\t0.9\trc \nlibgone1\t\tun \n",
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    let all = strings(&ALL_QUERY);
    assert!(r.calls("dpkg-query").iter().any(|c| c.0 == all));
    assert_eq!(
        r.calls("dpkg")
            .iter()
            .map(|c| c.0.clone())
            .collect::<Vec<_>>(),
        [strings(&["--audit"])]
    );
    // Half-configured, unpacked, half-installed, awaiting or pending
    // triggers, reinstallation required: refused before anything runs.
    for abbrev in ["iF ", "iU ", "iH ", "iW ", "it ", "iiR"] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put_db(
            "stub/dpkg-all",
            &format!("demo-svc\t1.0-1\tii \nlibother1\t1.0-1\t{abbrev}\n"),
        );
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::DpkgPendingWork, None),
            "{abbrev:?}"
        );
        assert_eq!(outcome(&reply).package.as_deref(), Some("libother1"));
        assert!(!outcome(&reply).changed);
        assert!(r.apt_calls().is_empty(), "{abbrev:?}: nothing simulated");
    }
    // `dpkg --audit` reporting anything.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put(
        "stub/dpkg-audit",
        "The following packages are only half configured:\n libother1\n",
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan", &["demo-svc"]));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::DpkgPendingWork, Some("/usr/bin/dpkg".into()))
    );
    // Work that appears after the plan: refused right before the package
    // step, which never runs; the outcome is unchanged.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db("stub/pending", "libother1\t1.0-1\tiF \n");
    let copies = std::fs::read_to_string(r.p("stub/apt/download.copy")).unwrap();
    r.put(
        "stub/apt/download.copy",
        &format!("{copies}/stub/pending /stub/dpkg-all\n"),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::DpkgPendingWork, None));
    let o = outcome(&reply);
    assert_eq!(
        (o.changed, o.package.as_deref()),
        (false, Some("libother1"))
    );
    assert_eq!(o.effect_set, Some(planned()));
    assert!(!r.installed_anything());
}

/// The hook runs only inside its request's unit, for an `apt-upgrade` in
/// its installing stage; refused, it writes nothing.
#[test]
fn apt_verify_runs_only_for_the_installing_request() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let unit = format!("0::/system.slice/ud-req-{ID}.service\n");
    let other = format!("0::/system.slice/ud-req-{ID2}.service\n");
    assert_eq!(
        r.verify(ID, &unit),
        Some(silent_status(Refusal::NoSuchRequest))
    );
    // An `apt-upgrade` launched, its step not run: not installing.
    let a = r.send(&frame(&upgrade_msg(ID, &["demo-svc"], planned())));
    assert_eq!(state(&a), State::Started);
    assert_eq!(
        r.verify(ID, &other),
        Some(silent_status(Refusal::NotInUnit))
    );
    assert_eq!(r.verify(ID, &unit), Some(silent_status(Refusal::BadState)));
    // An `apt-plan`, even with its step done.
    let a = r.send(&frame(&act_msg(ID2, "apt-plan", &["demo-svc"])));
    assert_eq!(state(&a), State::Started);
    assert_eq!(r.step(ID2, &other), Some(0));
    assert_eq!(
        r.verify(ID2, &other),
        Some(silent_status(Refusal::BadState))
    );
    let files = r.requests();
    assert!(!files.iter().any(|f| f.ends_with(".verify")), "{files:?}");
}

/// Astra's notes on P158: during the package step `status` reads the
/// provisional *changed* outcome; a `cancel` then says *stopped after
/// start* and keeps it (on a host, systemd's stop ends the whole control
/// group).
#[test]
fn cancel_during_the_package_step_reads_changed() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("stub/apt/install.hang", "");
    std::fs::write(r.p("stub/mode"), "run-to-end").unwrap();
    let a = r.send(&frame(&upgrade_msg(ID, &["demo-svc"], planned())));
    assert_eq!(state(&a), State::Started);
    wait_for("dpkg to run", || r.dpkg_ran());
    let reply = r.status(ID).reply.unwrap();
    assert_eq!(reply.state, State::Running);
    let o = outcome(&reply);
    assert!(o.changed && !o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.effect_set, Some(planned()));
    let reply = r.cancel(ID).reply.unwrap();
    assert_eq!(reply.state, State::StoppedAfterStart);
    assert!(outcome(&reply).changed && !outcome(&reply).complete);
    // Let the stub's package step end, so the step finishes here too.
    r.put("stub/apt/install.go", "");
    wait_for("the step's last word", || {
        r.status(ID)
            .reply
            .and_then(|x| x.outcome)
            .is_some_and(|o| o.complete)
    });
}

/// Astra's notes on P158: the live check's one reload. A unit file the
/// package step changed without a reload reads stale once; after one
/// `daemon-reload` it passes. Still stale, it is a parser mismatch.
#[test]
fn live_check_gets_one_reload() {
    let stale = block("demo-svc.service", &[("NeedDaemonReload", "yes")]);
    let reloads = |r: &Root| {
        r.calls("systemctl")
            .iter()
            .filter(|c| c.0 == ["daemon-reload"])
            .count()
    };
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.shows("demo-svc.service", &stale);
    r.put(
        "stub/reload/demo-svc.service",
        &block("demo-svc.service", &[]),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert_eq!(reloads(&r), 1);
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.shows("demo-svc.service", &stale);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.parser_mismatch, "{o:?}");
    assert_eq!(o.refused.as_ref().unwrap().code, Refusal::UnitViewStale);
    assert_eq!(reloads(&r), 1);
}

// --- review P159: dpkg's own work, read again under apt's lock ---

/// Review P159-C1: unrelated work that appears after the step's second
/// check, before apt hands dpkg anything (another transaction leaving a
/// package triggers-pending), is refused by the hook, which reads dpkg's
/// state again while apt holds its locks; dpkg never runs.
#[test]
fn pending_work_appearing_under_apts_lock_refused_by_the_hook() {
    let all = strings(&ALL_QUERY);
    // The stub `apt-get install` injects it before it runs the hook.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db("stub/pending", "libother1\t1.0-1\tit \n");
    r.put("stub/apt/install.copy", "/stub/pending /stub/dpkg-all\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert_eq!(refusal_of(&reply), (Refusal::DpkgPendingWork, None));
    assert_eq!(o.package.as_deref(), Some("libother1"));
    assert!(!o.changed && o.complete && !o.parser_mismatch, "{o:?}");
    assert!(!r.dpkg_ran(), "dpkg never ran");
    // Read six times: before the simulation, by the plan's unpack-time
    // check (review P164-C1), before the package step, by the
    // await-interest check, as the database before the step, and in the
    // hook.
    let reads = r.calls("dpkg-query").iter().filter(|c| c.0 == all).count();
    assert_eq!(reads, 6);
    // `dpkg --audit` before the simulation and the package step; the
    // hook stopped at the status it read first.
    assert_eq!(r.calls("dpkg").len(), 2);
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: refused: dpkg_pending_work libother1")
    );
    // The same for what `dpkg --audit` reports.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put(
        "stub/audit",
        "The following packages are only half configured:\n libother1\n",
    );
    r.put("stub/apt/install.copy", "/stub/audit /stub/dpkg-audit\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::DpkgPendingWork, Some("/usr/bin/dpkg".into()))
    );
    assert!(!outcome(&reply).changed);
    assert!(!r.dpkg_ran());
}

/// Astra's notes on P159: a refusal stands should apt run the hook again,
/// even on the checked transaction.
#[test]
fn hook_refusal_stands_when_run_again() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.hook_in(&format!(
        "{HOOK_GOOD}demo-old 0.5-1 amd64 none > - - none **REMOVE**\n"
    ));
    r.put("stub/apt/hook2.in", &hook_input(HOOK_GOOD));
    r.put("stub/apt/hook.repeat", "");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply).0, Refusal::AptTransactionMismatch);
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-old"));
    assert_eq!(
        std::fs::read_to_string(r.p("stub/apt/hook.status")).unwrap(),
        "1\n1\n",
        "both runs refused"
    );
    assert!(!r.dpkg_ran());
}

/// Astra's notes on P159: the unit's deadline killing the step during the
/// package step leaves a consistent request: *ended* with systemd's
/// `timeout` result, and the provisional outcome, *changed* and
/// incomplete, which the desk reads as possibly changed.
#[test]
fn deadline_during_the_package_step_leaves_the_provisional_outcome() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("stub/apt/install.kill", "");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(reply.state, State::Ended);
    let res = reply.result.as_ref().unwrap();
    assert_eq!(
        (
            res.service_result.as_str(),
            res.exit_code.as_deref(),
            res.exit_status.as_deref()
        ),
        ("timeout", Some("killed"), Some("KILL"))
    );
    let o = outcome(&reply);
    assert!(o.changed && !o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.effect_set, Some(planned()));
    assert!(r.dpkg_ran());
    // `cancel` changes nothing now, and the outcome stays as it was.
    let again = r.cancel(ID).reply.unwrap();
    assert_eq!(again.state, State::Ended);
    assert_eq!(again.outcome.as_ref(), Some(o));
    r.put("stub/apt/install.go", "");
}

// --- PLAN Task 27 Part C2b: apt-install, apt-repair, apt-keep ---

fn mode_argv(head: &[&str], mode: &[&str], pkgs: &[&str]) -> Vec<String> {
    let mut v = apt_argv(head);
    v.extend(strings(mode));
    v.extend(strings(pkgs));
    v
}

const INSTALL: [&str; 2] = ["install", "--no-remove"];
const REPAIR: [&str; 3] = ["-f", "install", "--no-remove"];

fn install_mode_argv(id: &str, mode: &[&str], pkgs: &[&str]) -> Vec<String> {
    let mut v = install_argv(id, &[]);
    v.truncate(v.len() - 3);
    v.extend(strings(mode));
    v.extend(strings(pkgs));
    v
}

impl Root {
    /// Every recorded call, in order: program and arguments.
    fn call_order(&self) -> Vec<(String, Vec<String>)> {
        let text = std::fs::read_to_string(self.p("stub/calls.jsonl")).unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .map(|v| {
                (
                    v["prog"].as_str().unwrap().to_owned(),
                    serde_json::from_value(v["args"].clone()).unwrap(),
                )
            })
            .collect()
    }

    fn configured(&self) -> bool {
        self.p("stub/dpkg-configured").exists()
    }
}

const NEW_SIM: &str = "Reading package lists...\nThe following NEW packages will be installed:\n  demo-new libdemo1\nInst demo-new (3.0-1 Demo:13/stable [all])\nInst libdemo1 (2.0-1 Demo:13/stable [all])\nConf demo-new (3.0-1 Demo:13/stable [all])\nConf libdemo1 (2.0-1 Demo:13/stable [all])\n";
const NEW_UNIT_IN_DEB: &str = "./usr/lib/systemd/system/demo-new.service";
const NEW_DEB: &str = "/var/cache/apt/archives/demo-new_3.0-1_all.deb";
const NEW_HOOK: &str = "demo-new - - none < 3.0-1 all foreign /var/cache/apt/archives/demo-new_3.0-1_all.deb\nlibdemo1 - - none < 2.0-1 all foreign /var/cache/apt/archives/libdemo1_2.0-1_all.deb\ndemo-new - - none < 3.0-1 all foreign **CONFIGURE**\nlibdemo1 - - none < 2.0-1 all foreign **CONFIGURE**\n";
const NEW_PINS: [&str; 2] = ["demo-new=3.0-1", "libdemo1=2.0-1"];

fn new_set() -> Vec<Effect> {
    effects(&[
        ("demo-new", None, Some("3.0-1")),
        ("libdemo1", None, Some("2.0-1")),
    ])
}

impl Root {
    /// `demo-new` 3.0-1 and its dependency `libdemo1`, both new.
    fn install_fixture(&self, unit: &str) {
        self.apt("simulate", NEW_SIM, "", 0);
        self.deb_file(
            "/stub/pool/new.deb",
            "demo-new",
            "3.0-1",
            &[T::D("./"), T::F(NEW_UNIT_IN_DEB, unit)],
        );
        self.deb_file(
            "/stub/pool/lib.deb",
            "libdemo1",
            "2.0-1",
            &[T::D("./"), T::F("./usr/lib/libdemo.so.1", "library")],
        );
        self.copies(&[
            ("/stub/pool/new.deb", NEW_DEB),
            ("/stub/pool/lib.deb", LIB_DEB),
        ]);
        self.hook_in(NEW_HOOK);
        self.put_db(
            "stub/apt/install.set",
            "demo-new\t3.0-1\tii \nlibdemo1\t2.0-1\tii \n",
        );
    }
}

/// `apt-plan-install` returns the set of `install --no-remove`, new
/// packages included; `apt-install` then runs it as `apt-upgrade` runs its
/// own: both simulations, the pinned download and the package step bound
/// by the hook, which accepts the new packages the set lists.
#[test]
fn apt_install_plans_and_installs_new_packages() {
    let r = root_or_skip!();
    r.install_fixture(SAFE);
    let reply = r.apt_run(&act_msg(ID, "apt-plan-install", &["demo-new"]));
    let o = outcome(&reply);
    assert_eq!((o.verb.as_str(), &o.refused), ("apt-plan-install", &None));
    assert_eq!(o.effect_set, Some(new_set()));
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &INSTALL, &["demo-new"]),
            mode_argv(&["-y", "--download-only"], &INSTALL, &NEW_PINS),
        ]
    );
    assert!(!r.installed_anything());
    let r = root_or_skip!();
    r.install_fixture(SAFE);
    let mut m = act_msg(ID, "apt-install", &["demo-new"]);
    m.act.as_mut().unwrap().effect_set = Some(new_set());
    let reply = r.apt_run(&m);
    let o = outcome(&reply);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &INSTALL, &["demo-new"]),
            mode_argv(&["-s"], &INSTALL, &NEW_PINS),
            mode_argv(&["-y", "--download-only"], &INSTALL, &NEW_PINS),
            install_mode_argv(ID, &INSTALL, &NEW_PINS),
        ]
    );
    assert!(r.dpkg_ran());
    // At `act`: an empty set or a removal.
    for set in [vec![], effects(&[("demo-old", Some("1"), None)])] {
        let mut m = act_msg(ID2, "apt-install", &["demo-new"]);
        m.act.as_mut().unwrap().effect_set = Some(set);
        assert_eq!(refused(&r.send(&frame(&m))), Refusal::BadArgument);
    }
}

/// The hook takes `- < <ver>` for a package the set marks new, and refuses
/// a new package the set does not list, or a listed new one arriving as an
/// upgrade.
#[test]
fn hook_allows_listed_new_packages_and_refuses_unlisted_ones() {
    let run = |r: Root, hook: &str| {
        r.install_fixture(SAFE);
        r.hook_in(hook);
        let mut m = act_msg(ID, "apt-install", &["demo-new"]);
        m.act.as_mut().unwrap().effect_set = Some(new_set());
        let reply = r.apt_run(&m);
        (outcome(&reply).clone(), r.dpkg_ran())
    };
    let (o, ran) = run(
        root_or_skip!(),
        &format!(
            "{NEW_HOOK}libextra1 - - none < 1.0 amd64 none /var/cache/apt/archives/libextra1_1.0_amd64.deb\n"
        ),
    );
    assert_eq!(
        o.refused.as_ref().unwrap().code,
        Refusal::AptTransactionMismatch
    );
    assert_eq!(o.package.as_deref(), Some("libextra1"));
    assert!(!ran);
    let (o, ran) = run(
        root_or_skip!(),
        &NEW_HOOK.replacen("demo-new - - none <", "demo-new 2.0-1 all foreign <", 1),
    );
    assert_eq!(o.package.as_deref(), Some("demo-new"));
    assert!(!ran);
}

const PEND_UNIT: &str = "/usr/lib/systemd/system/demo-pend.service";
const DEP_DEB: &str = "/var/cache/apt/archives/libdep1_2.0-1_all.deb";
const REPAIR_SIM: &str = "Reading package lists...\nCorrecting dependencies... Done\nThe following NEW packages will be installed:\n  libdep1\nInst libdep1 (2.0-1 Demo:13/stable [all])\nConf libdep1 (2.0-1 Demo:13/stable [all])\nConf libpend1 (1.0-1 Demo:13/stable [amd64])\n";
const REPAIR_HOOK: &str = "libdep1 - - none < 2.0-1 all foreign /var/cache/apt/archives/libdep1_2.0-1_all.deb\nlibdep1 - - none < 2.0-1 all foreign **CONFIGURE**\n";
const ALL_BEFORE: &str = "demo-tool\t1.0-1\tii \nlibpend1\t1.0-1\tiU \n";
const ALL_AFTER: &str = "demo-tool\t1.0-1\tii \nlibpend1\t1.0-1\tii \n";

fn repair_set() -> Vec<Effect> {
    effects(&[("libdep1", None, Some("2.0-1"))])
}

fn repair_msg(id: &str, pending: &[&str], set: Vec<Effect>) -> Message {
    let mut m = act_msg(id, "apt-repair", pending);
    m.act.as_mut().unwrap().effect_set = Some(set);
    m
}

impl Root {
    /// `libpend1` 1.0-1 unpacked but not configured, its unit on disk; the
    /// `-f install` that brings its missing dependency `libdep1`; dpkg's
    /// database after `dpkg --configure -a`.
    fn repair_fixture(&self, unit: &str) {
        self.put(PEND_UNIT, unit);
        self.put("stub/dpkg/libpend1/status", "libpend1\t1.0-1\tiU \n");
        self.put("stub/dpkg/libpend1/list", &format!("/.\n{PEND_UNIT}\n"));
        self.put_db("stub/dpkg-all", ALL_BEFORE);
        self.put_db("stub/dpkg-all.after", ALL_AFTER);
        self.put(
            "stub/dpkg-configure.copy",
            "/stub/dpkg-all.after /stub/dpkg-all\n",
        );
        self.apt("simulate", REPAIR_SIM, "", 0);
        self.deb_file(
            "/stub/pool/dep.deb",
            "libdep1",
            "2.0-1",
            &[T::D("./"), T::F("./usr/lib/libdep.so.1", "library")],
        );
        self.copies(&[("/stub/pool/dep.deb", DEP_DEB)]);
        self.hook_in(REPAIR_HOOK);
    }
}

/// `apt-plan-repair` reads dpkg's pending set and the `-f install` set,
/// and unit checks both, the pending package as dpkg's version on disk
/// (nothing downloaded for it); nothing runs.
#[test]
fn apt_plan_repair_checks_the_pending_packages() {
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    let reply = r.apt_run(&act_msg(ID, "apt-plan-repair", &[]));
    let o = outcome(&reply);
    assert!(o.refused.is_none(), "{o:?}");
    assert_eq!(o.effect_set, Some(repair_set()));
    assert_eq!(
        o.pending,
        Some(vec![ud_root_proto::PackageVersion {
            package: "libpend1".into(),
            version: "1.0-1".into(),
        }])
    );
    // The pending package's installed files were read for the check.
    assert!(
        r.calls("dpkg-query")
            .iter()
            .any(|c| c.0 == ["--listfiles", "libpend1"])
    );
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &REPAIR, &[]),
            mode_argv(&["-y", "--download-only"], &REPAIR, &["libdep1=2.0-1"]),
        ]
    );
    assert!(!r.configured() && !r.installed_anything());
}

/// `apt-repair`'s happy path: the plan against the signed sets, `dpkg
/// --configure -a`, then `-f install` simulated again and run pinned with
/// the hook, then the live check.
#[test]
fn apt_repair_configures_then_installs_bound_by_the_hook() {
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert!(r.configured() && r.dpkg_ran());
    let order = r.call_order();
    let configure = order
        .iter()
        .position(|c| c.0 == "dpkg" && c.1.last().is_some_and(|a| a == "-a"))
        .unwrap();
    let install = order
        .iter()
        .position(|c| c.0 == "apt-get" && c.1.iter().any(|a| a == "--no-download"))
        .unwrap();
    assert!(configure < install, "dpkg --configure -a first");
    assert_eq!(
        order[configure].1,
        strings(&[
            "--force-confdef",
            "--force-confold",
            "--no-triggers",
            "--configure",
            "-a"
        ])
    );
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &REPAIR, &[]),
            mode_argv(&["-s"], &REPAIR, &["libdep1=2.0-1"]),
            mode_argv(&["-y", "--download-only"], &REPAIR, &["libdep1=2.0-1"]),
            mode_argv(&["-s"], &REPAIR, &[]),
            install_mode_argv(ID, &REPAIR, &["libdep1=2.0-1"]),
        ]
    );
    // A configure-only repair: no `-f install`, no checked transaction.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.apt(
        "simulate",
        "Conf libpend1 (1.0-1 Demo:13/stable [amd64])\n",
        "",
        0,
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], vec![]));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert!(r.configured() && !r.installed_anything());
    assert!(!r.requests().iter().any(|f| f.ends_with(".checked")));
}

/// A pending package's unsafe unit refuses before `dpkg --configure -a`
/// runs; so do a half-installed package (fail-closed) and a pending set
/// other than the signed one, also when it changes after the plan.
#[test]
fn apt_repair_refusals_before_dpkg_runs() {
    // An unsafe unit of the pending package, on disk.
    let r = root_or_skip!();
    r.repair_fixture(REBOOT);
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(PEND_UNIT.into()))
    );
    assert!(!outcome(&reply).changed && !r.configured() && !r.installed_anything());
    // Half-installed: refused, naming it, by the plan and the repair.
    for verb in ["apt-plan-repair", "apt-repair"] {
        let r = root_or_skip!();
        r.repair_fixture(SAFE);
        r.put_db(
            "stub/dpkg-all",
            &format!("{ALL_BEFORE}libhalf1\t1.0\tiH \n"),
        );
        let m = if verb == "apt-repair" {
            repair_msg(ID, &["libpend1=1.0-1"], repair_set())
        } else {
            act_msg(ID, verb, &[])
        };
        let reply = r.apt_run(&m);
        assert_eq!(
            refusal_of(&reply),
            (Refusal::RepairUnsupported, None),
            "{verb}"
        );
        assert_eq!(outcome(&reply).package.as_deref(), Some("libhalf1"));
        assert!(r.apt_calls().is_empty() && !r.configured());
    }
    // Another signed version, a package not pending, one left out.
    for pending in [
        &["libpend1=0.9-1"][..],
        &["demo-tool=1.0-1", "libpend1=1.0-1"],
        &[],
    ] {
        let r = root_or_skip!();
        r.repair_fixture(SAFE);
        let reply = r.apt_run(&repair_msg(ID, pending, repair_set()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::PendingSetChanged, None),
            "{pending:?}"
        );
        assert!(!r.configured());
    }
    // New pending work after the plan, before dpkg runs.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.put_db("stub/more", &format!("{ALL_BEFORE}libnew1\t1.0\tiF \n"));
    let copies = std::fs::read_to_string(r.p("stub/apt/download.copy")).unwrap();
    r.put(
        "stub/apt/download.copy",
        &format!("{copies}/stub/more /stub/dpkg-all\n"),
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(refusal_of(&reply), (Refusal::PendingSetChanged, None));
    assert!(!outcome(&reply).changed && !r.configured());
    // A pending package `-f install` would also install.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.apt(
        "simulate",
        &format!("{REPAIR_SIM}Inst libpend1 [1.0-1] (1.1-1 Demo:13/stable [amd64])\n"),
        "",
        0,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan-repair", &[]));
    assert_eq!(refusal_of(&reply).0, Refusal::RepairUnsupported);
    assert_eq!(outcome(&reply).package.as_deref(), Some("libpend1"));
}

/// After `dpkg --configure -a`, the `-f install` is bound by the hook
/// like any package step; and dpkg changing a package outside the pending
/// set is reported after the fact.
#[test]
fn apt_repair_package_step_bound_and_dpkg_compared() {
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.hook_in(&format!(
        "{REPAIR_HOOK}libextra1 - - none < 1.0 amd64 none /var/cache/apt/archives/libextra1_1.0_amd64.deb\n"
    ));
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert_eq!(
        o.refused.as_ref().unwrap().code,
        Refusal::AptTransactionMismatch
    );
    assert_eq!(o.package.as_deref(), Some("libextra1"));
    assert!(o.changed && r.configured() && !r.dpkg_ran());
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.put_db(
        "stub/dpkg-all.after",
        "demo-tool\t1.1-1\tii \nlibpend1\t1.0-1\tii \n",
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert_eq!(
        o.refused.as_ref().unwrap().code,
        Refusal::AptTransactionMismatch
    );
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert!(
        o.changed && !r.installed_anything(),
        "no -f install after it"
    );
    // At `act`: nothing to repair, or a removal.
    for m in [
        repair_msg(ID2, &[], vec![]),
        repair_msg(ID2, &[], effects(&[("demo-old", Some("1"), None)])),
    ] {
        assert_eq!(refused(&r.send(&frame(&m))), Refusal::BadArgument);
    }
}

// --- deferred, checked trigger processing (review P162-C1) ---
//
// The package step runs with triggers deferred; the stub `apt-get` then
// leaves dpkg's database as `/stub/apt/install.after` copies it, the
// installed, unchanged `demo-consumer` with a pending trigger (`t`). Each
// `dpkg --no-triggers --triggers-only <pkg>…` is recorded and leaves the
// database as `/stub/dpkg-trigger.<n>.copy` (or `.copy`) says.

/// A recorded call: program and arguments.
type Called = (String, Vec<String>);

const CONSUMER_UNIT: &str = "/usr/lib/systemd/system/demo-consumer.service";
const SECOND_UNIT: &str = "/usr/lib/systemd/system/demo-second.service";
const TRIG_BEFORE: &str =
    "demo-consumer\t2.0-1\tii \ndemo-second\t1.0\tii \ndemo-svc\t1.0-1\tii \n";
const TRIG_STEP: &str = "demo-consumer\t2.0-1\tit \tdemo-trigger\t\ndemo-second\t1.0\tii \ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n";
const TRIG_DONE: &str = "demo-consumer\t2.0-1\tii \ndemo-second\t1.0\tii \ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n";
/// After the consumer's trigger ran, the one it activated in `demo-second`.
const TRIG_CASCADE: &str = "demo-consumer\t2.0-1\tii \ndemo-second\t1.0\tit \tdemo-trigger2\t\ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n";

impl Root {
    /// [`Root::apt_fixture`]'s upgrade, with `demo-consumer` 2.0-1 (its
    /// unit `consumer`) and `demo-second` 1.0 (a safe unit) installed and
    /// outside the effect set; the package step leaves the consumer's
    /// trigger pending, and its trigger run completes it.
    fn trigger_fixture(&self, consumer: &str) {
        self.apt_fixture(SAFE);
        self.put(CONSUMER_UNIT, consumer);
        self.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT]);
        self.put(SECOND_UNIT, SAFE);
        self.installed("demo-second", "1.0", &[SECOND_UNIT]);
        self.put_db("stub/dpkg-all", TRIG_BEFORE);
        self.put_db("stub/db/step", TRIG_STEP);
        self.put_db("stub/db/done", TRIG_DONE);
        self.put_db("stub/db/cascade", TRIG_CASCADE);
        self.put("stub/apt/install.after", "/stub/db/step /stub/dpkg-all\n");
        self.trigger_round(1, "done");
        // Both consumers' interests are of the noawait kind: no activation
        // leaves its activator awaiting them, so dpkg never runs their
        // triggers ahead of time (review P163-C1).
        self.interest("demo-trigger", "demo-consumer/noawait\n");
        self.interest("demo-trigger2", "demo-second/noawait\n");
    }

    /// The interest file of the explicit trigger `name`.
    fn interest(&self, name: &str, lines: &str) {
        self.put(&format!("var/lib/dpkg/triggers/{name}"), lines);
    }

    /// The `n`-th trigger run leaves dpkg's database as `stub/db/<db>`.
    fn trigger_round(&self, n: usize, db: &str) {
        self.put(
            &format!("stub/dpkg-trigger.{n}.copy"),
            &format!("/stub/db/{db} /stub/dpkg-all\n"),
        );
    }

    /// The packages of each `dpkg --triggers-only` run, in order.
    fn trigger_runs(&self) -> Vec<Vec<String>> {
        self.calls("dpkg")
            .into_iter()
            .map(|c| c.0)
            .filter(|a| a.iter().any(|x| x == "--triggers-only"))
            .inspect(|a| assert_eq!(a[..2], strings(&["--no-triggers", "--triggers-only"])))
            .map(|a| a[2..].to_vec())
            .collect()
    }

    /// Whether the unit check read `pkg`'s installed file list.
    fn listed(&self, pkg: &str) -> usize {
        self.calls("dpkg-query")
            .iter()
            .filter(|c| c.0 == ["--listfiles", pkg])
            .count()
    }

    /// The units each live check (`systemctl show --property=… --`) read.
    fn live_shown(&self) -> Vec<String> {
        self.calls("systemctl")
            .into_iter()
            .map(|c| c.0)
            .filter(|a| a[0] == "show" && a.len() > 3)
            .flat_map(|a| a[3..].to_vec())
            .collect()
    }
}

/// Astra's scenario (review P162-C1): the transaction activates a trigger
/// of the installed, unchanged `demo-consumer`, whose unit has
/// `FailureAction=reboot`. The package step defers it; the consumer is
/// judged at its installed version before any of its scripts runs, and
/// refused, naming it, so its trigger never runs. The outcome is changed.
#[test]
fn trigger_of_an_unsafe_installed_consumer_refused_before_it_runs() {
    let r = root_or_skip!();
    r.trigger_fixture(REBOOT);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(CONSUMER_UNIT.into()))
    );
    assert_eq!(o.package.as_deref(), Some("demo-consumer"));
    assert!(o.changed && o.complete && !o.parser_mismatch, "{o:?}");
    assert!(r.dpkg_ran());
    // The package step deferred every trigger: all three options, and
    // nothing processed during it.
    let step = &r.apt_calls()[3];
    assert_eq!(step, &install_argv(ID, &PINS));
    for opt in [
        "DPkg::NoTriggers=true",
        "DPkg::ConfigurePending=false",
        "DPkg::TriggersPending=false",
    ] {
        assert!(
            step.windows(2).any(|w| w[0] == "-o" && w[1] == opt),
            "{opt}"
        );
    }
    assert!(!r.p("stub/dpkg-triggered").exists(), "no trigger ran");
    assert!(r.trigger_runs().is_empty());
    // It was judged at its installed version.
    assert_eq!(r.listed("demo-consumer"), 1);
    assert!(
        r.out_text(ID)
            .contains("checking units of trigger recipient demo-consumer 2.0-1")
    );
}

/// The P326 follow-up: another package manager moves an effect set
/// package (`demo-svc`, to 1:1.2-1) between apt's exit and the wrapper's
/// read after it: refused as `apt_transaction_mismatch`, naming it, before
/// the configure and trigger stage; the consumer's pending trigger is not
/// run.
#[test]
fn an_effect_package_moved_after_the_package_step_runs_no_trigger() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/step",
        &TRIG_STEP.replace("demo-svc\t1:1.1-1", "demo-svc\t1:1.2-1"),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply).0,
        Refusal::AptTransactionMismatch,
        "{reply:?}"
    );
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-svc"));
    assert!(outcome(&reply).changed);
    assert!(r.trigger_runs().is_empty(), "{:?}", r.trigger_runs());
    assert!(
        !r.calls("dpkg")
            .iter()
            .any(|c| c.0.iter().any(|a| a == "--configure")),
        "nothing configured"
    );
}

/// A consumer with a safe unit: judged, its trigger processed by name,
/// once, and its unit read by the live check; the outcome finished.
#[test]
fn trigger_of_a_safe_consumer_processed_and_live_checked() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
    assert_eq!(r.listed("demo-consumer"), 1);
    // The order: the package step, the trigger run, then the live check.
    let order = r.call_order();
    let at = |f: &dyn Fn(&Called) -> bool| order.iter().position(f).unwrap();
    let step = at(&|c| c.0 == "apt-get" && c.1.iter().any(|a| a == "--no-download"));
    let trig = at(&|c| c.0 == "dpkg" && c.1.iter().any(|a| a == "--triggers-only"));
    let live = at(&|c| c.0 == "systemctl" && c.1[0] == "show" && c.1.len() > 3);
    assert!(step < trig && trig < live, "{order:?}");
    let shown = r.live_shown();
    for u in ["demo-consumer.service", "demo-svc.service"] {
        assert!(shown.iter().any(|s| s == u), "{u}: {shown:?}");
    }
    assert!(!shown.iter().any(|s| s == "demo-second.service"));
}

/// The consumer's trigger run activates `demo-second`'s: a second round
/// judges and processes it; an unsafe `demo-second` refuses in that
/// round, naming it, before its trigger runs.
#[test]
fn trigger_cascade_gets_a_second_checked_round() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.trigger_round(1, "cascade");
    r.trigger_round(2, "done");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        r.trigger_runs(),
        [strings(&["demo-consumer"]), strings(&["demo-second"])]
    );
    assert_eq!(r.listed("demo-second"), 1);
    assert!(r.live_shown().iter().any(|s| s == "demo-second.service"));
    // `demo-second` unsafe.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put(SECOND_UNIT, REBOOT);
    r.trigger_round(1, "cascade");
    r.trigger_round(2, "done");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(SECOND_UNIT.into()))
    );
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-second"));
    assert!(outcome(&reply).changed);
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
}

/// A trigger that keeps coming back: after the last round it is
/// `dpkg_pending_work`, naming it; it was judged once.
#[test]
fn trigger_rounds_are_bounded() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    std::fs::remove_file(r.p("stub/dpkg-trigger.1.copy")).unwrap();
    // Every run leaves the consumer's trigger pending again.
    r.put("stub/dpkg-trigger.copy", "/stub/db/step /stub/dpkg-all\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::DpkgPendingWork, None));
    let o = outcome(&reply);
    assert_eq!(o.package.as_deref(), Some("demo-consumer"));
    assert!(o.changed && o.complete, "{o:?}");
    assert_eq!(r.trigger_runs().len(), 8);
    assert_eq!(r.listed("demo-consumer"), 1);
}

/// dpkg changing a package outside the recipients during a trigger round
/// (a version here) is `apt_transaction_mismatch`, naming it, after the
/// fact; so is a recipient's version changing.
#[test]
fn trigger_round_changing_another_package_refused() {
    for (db, who) in [
        (
            TRIG_DONE.replace("libdemo1\t2.0-1", "libdemo1\t2.1-1"),
            "libdemo1",
        ),
        (
            TRIG_DONE.replace("demo-consumer\t2.0-1", "demo-consumer\t2.1-1"),
            "demo-consumer",
        ),
        // An outside package's pending trigger processed: its scripts ran.
        (
            TRIG_DONE.replace("demo-second\t1.0\tii ", "demo-second\t1.0\tiF "),
            "demo-second",
        ),
    ] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put_db("stub/db/done", &db);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::AptTransactionMismatch, None),
            "{who}"
        );
        let o = outcome(&reply);
        assert_eq!(o.package.as_deref(), Some(who));
        assert!(o.changed && !o.parser_mismatch, "{o:?}");
    }
    // A failed trigger run, the database as allowed: `apt_failed`.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put("stub/dpkg-trigger.exit", "1");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptFailed, None));
    assert!(outcome(&reply).changed);
}

/// `apt-repair`: `dpkg --no-triggers --configure -a` leaving an outside,
/// installed package's trigger pending is no mismatch; the trigger stage
/// judges and processes it before the `-f install`.
#[test]
fn apt_repair_defers_triggers_and_checks_their_recipients() {
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.installed("demo-tool", "1.0-1", &[]);
    r.put_db(
        "stub/dpkg-all.after",
        "demo-tool\t1.0-1\tit \tdemo-trigger\t\nlibpend1\t1.0-1\tii \n",
    );
    r.put_db("stub/db/done", ALL_AFTER);
    r.trigger_round(1, "done");
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(r.trigger_runs(), [strings(&["demo-tool"])]);
    assert_eq!(r.listed("demo-tool"), 1);
    let order = r.call_order();
    let at = |f: &dyn Fn(&Called) -> bool| order.iter().position(f).unwrap();
    let configure = at(&|c| c.0 == "dpkg" && c.1.last().is_some_and(|a| a == "-a"));
    let trig = at(&|c| c.0 == "dpkg" && c.1.iter().any(|a| a == "--triggers-only"));
    let step = at(&|c| c.0 == "apt-get" && c.1.iter().any(|a| a == "--no-download"));
    assert!(configure < trig && trig < step, "{order:?}");
    assert!(order[configure].1.iter().any(|a| a == "--no-triggers"));
    // An unsafe recipient refuses before its trigger runs, and no `-f
    // install` follows.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    let unit = "/usr/lib/systemd/system/demo-tool.service";
    r.put(unit, REBOOT);
    r.installed("demo-tool", "1.0-1", &[unit]);
    r.put_db(
        "stub/dpkg-all.after",
        "demo-tool\t1.0-1\tit \tdemo-trigger\t\nlibpend1\t1.0-1\tii \n",
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(unit.into()))
    );
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-tool"));
    assert!(outcome(&reply).changed && r.configured());
    assert!(r.trigger_runs().is_empty() && !r.installed_anything());
}

// --- the await-interest bound (review P163-C1, C2) ---
//
// dpkg runs a trigger ahead of time, whatever `--no-triggers` says, when a
// package of the step depends on the triggers-awaited activator; only an
// await interest leaves the activator awaiting. The stub models it from
// `/stub/apt/deps`, `/stub/apt/activates` and the interest files.

impl Root {
    /// [`Root::trigger_fixture`] with `demo-consumer`'s interest of the
    /// await kind: `libdemo1` (of the set) activates `demo-trigger`, and
    /// `demo-svc` depends on it as `kind` says, so dpkg runs the consumer's
    /// trigger during the step and it ends installed.
    fn await_fixture(&self, consumer: &str, kind: &str) {
        self.trigger_fixture(consumer);
        self.interest("demo-trigger", "demo-consumer\n");
        self.put("stub/apt/deps", &format!("demo-svc {kind} libdemo1\n"));
        self.put("stub/apt/activates", "libdemo1 demo-trigger\n");
        self.put("stub/apt/install.after", "/stub/db/done /stub/dpkg-all\n");
    }

    fn triggered(&self) -> String {
        std::fs::read_to_string(self.p("stub/dpkg-triggered")).unwrap_or_default()
    }

    fn checked_record(&self, id: &str) -> Value {
        let raw =
            std::fs::read(self.p(&format!("var/lib/update-desk/requests/{id}.checked"))).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }
}

/// Astra's scenario (review P163-C1): an unchanged consumer with an await
/// interest, whose unit has `FailureAction=reboot`, would have its trigger
/// run by dpkg during the step whatever `--no-triggers` says. It is judged
/// before anything changes and refused, naming it: no package step, the
/// outcome unchanged.
#[test]
fn await_interest_consumer_refused_before_the_package_step() {
    for kind in ["Depends", "Pre-Depends"] {
        let r = root_or_skip!();
        r.await_fixture(REBOOT, kind);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::UnitRebootAction, Some(CONSUMER_UNIT.into())),
            "{kind}"
        );
        let o = outcome(&reply);
        assert_eq!(o.package.as_deref(), Some("demo-consumer"));
        assert!(!o.changed && o.complete, "{o:?}");
        assert!(!r.installed_anything() && !r.dpkg_ran());
        assert!(r.triggered().is_empty());
        assert!(!r.requests().iter().any(|f| f.ends_with(".checked")));
    }
}

/// A safe await-interest consumer: judged before the step, recorded in
/// the checked transaction, its trigger run by dpkg during the step (the
/// stub's forced processing, for a Depends and a Pre-Depends), and its unit
/// read by the live check; no named round was needed.
#[test]
fn await_interest_consumer_judged_then_forced_during_the_step() {
    for kind in ["Depends", "Pre-Depends"] {
        let r = root_or_skip!();
        r.await_fixture(SAFE, kind);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        let o = outcome(&reply);
        assert!(
            o.changed && o.complete && o.refused.is_none(),
            "{kind}: {o:?}"
        );
        assert_eq!(
            r.triggered(),
            format!("forced demo-consumer {kind} demo-svc\n")
        );
        assert!(r.trigger_runs().is_empty());
        assert_eq!(r.listed("demo-consumer"), 1);
        assert_eq!(
            r.checked_record(ID)["awaiting"],
            serde_json::json!([{"package": "demo-consumer", "version": "2.0-1"}])
        );
        assert!(r.live_shown().iter().any(|u| u == "demo-consumer.service"));
        // Judged before the package step.
        let order = r.call_order();
        let at = |f: &dyn Fn(&Called) -> bool| order.iter().position(f).unwrap();
        let listed = at(&|c| c.0 == "dpkg-query" && c.1 == ["--listfiles", "demo-consumer"]);
        let step = at(&|c| c.0 == "apt-get" && c.1.iter().any(|a| a == "--no-download"));
        assert!(listed < step, "{order:?}");
    }
    // With a noawait interest, nothing is forced: the consumer's trigger
    // stays pending for a named round.
    let r = root_or_skip!();
    r.await_fixture(SAFE, "Depends");
    r.interest("demo-trigger", "demo-consumer/noawait\n");
    r.put("stub/apt/install.after", "/stub/db/step /stub/dpkg-all\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert!(!r.triggered().contains("forced"), "{}", r.triggered());
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
}

/// Review P163-C2: recipients are read from the pending lists, so a
/// triggers-awaited package with pending triggers is one; two consumers
/// awaiting each other are both named, and finished, in one round.
#[test]
fn awaiting_packages_with_pending_triggers_are_recipients() {
    // `libdemo1` (of the set) awaits the consumer and has a pending
    // trigger of its own.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.interest("demo-trigger", "demo-consumer\n");
    r.put_db(
        "stub/db/step",
        "demo-consumer\t2.0-1\tit \tdemo-trigger\t\ndemo-second\t1.0\tii \ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tiW \tdemo-libtrig\tdemo-consumer\n",
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer", "libdemo1"])]);
    // Two consumers, each with a pending trigger, each awaiting the other.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.interest("demo-trigger", "demo-consumer\n");
    r.interest("demo-trigger2", "demo-second\n");
    r.put_db(
        "stub/db/step",
        "demo-consumer\t2.0-1\tiW \tdemo-trigger\tdemo-second\ndemo-second\t1.0\tiW \tdemo-trigger2\tdemo-consumer\ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n",
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert_eq!(
        r.trigger_runs(),
        [strings(&["demo-consumer", "demo-second"])]
    );
    // Both were judged before the step, as await-interest packages.
    assert_eq!((r.listed("demo-consumer"), r.listed("demo-second")), (1, 1));
}

/// The interest database read strictly: a line outside the grammar, a
/// link, unincorporated activations or no `Unincorp` at all refuse as
/// `trigger_interests_unreadable`, naming the file, before anything
/// changes.
#[test]
fn unreadable_trigger_interests_refused_before_anything_changes() {
    type Spoil = fn(&Root);
    let cases: [(&str, Spoil); 4] = [
        ("/var/lib/dpkg/triggers/File", |r| {
            r.put("var/lib/dpkg/triggers/File", "usr/lib/demo demo-consumer\n");
        }),
        ("/var/lib/dpkg/triggers/demo-link", |r| {
            r.link("var/lib/dpkg/triggers/demo-link", "demo-trigger");
        }),
        ("/var/lib/dpkg/triggers/Unincorp", |r| {
            r.put("var/lib/dpkg/triggers/Unincorp", "demo-trigger libdemo1\n");
        }),
        ("/var/lib/dpkg/triggers/Unincorp", |r| {
            std::fs::remove_file(r.p("var/lib/dpkg/triggers/Unincorp")).unwrap();
        }),
    ];
    for (path, spoil) in cases {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        spoil(&r);
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::TriggerInterestsUnreadable, Some(path.into()))
        );
        assert!(
            !outcome(&reply).changed && !r.installed_anything(),
            "{path}"
        );
    }
}

/// An await-interest package appearing after the plan, before apt hands
/// dpkg anything: the hook reads the interests again under apt's lock and
/// refuses it (sticky, the outcome changed); dpkg never runs.
#[test]
fn await_interest_appearing_under_apts_lock_refused_by_the_hook() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/late",
        &format!("{TRIG_BEFORE}demo-late\t1.0\tii \n"),
    );
    r.put("stub/late-interest", "demo-late\n");
    r.put(
        "stub/apt/install.copy",
        "/stub/db/late /stub/dpkg-all\n/stub/late-interest /var/lib/dpkg/triggers/demo-late\n",
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    let o = outcome(&reply);
    assert_eq!(o.package.as_deref(), Some("demo-late"));
    assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: refused: apt_transaction_mismatch demo-late")
    );
}

/// `apt-repair`: the await-interest consumer is judged before the
/// configure (an unsafe one refuses then, nothing changed), the interests
/// read again after the configure and after the `-f install` step, an
/// await interest appearing in either refusing, naming its package.
#[test]
fn apt_repair_bounds_triggers_for_the_configure_and_the_install() {
    let consumer = "demo-consumer\t2.0-1\tii \n";
    let setup = |r: &Root, unit: &str| {
        r.repair_fixture(SAFE);
        r.put(CONSUMER_UNIT, unit);
        r.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT]);
        r.installed("demo-late", "1.0", &[]);
        r.interest("demo-trigger", "demo-consumer\n");
        let late = "demo-late\t1.0\tii \n";
        r.put_db("stub/dpkg-all", &format!("{consumer}{late}{ALL_BEFORE}"));
        r.put_db(
            "stub/dpkg-all.after",
            &format!("{consumer}{late}{ALL_AFTER}"),
        );
        r.put("stub/late-interest", "demo-late\n");
    };
    // Safe: judged once, before the configure; recorded for the hook.
    let r = root_or_skip!();
    setup(&r, SAFE);
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.listed("demo-consumer"), 1);
    let order = r.call_order();
    let at = |f: &dyn Fn(&Called) -> bool| order.iter().position(f).unwrap();
    let listed = at(&|c| c.0 == "dpkg-query" && c.1 == ["--listfiles", "demo-consumer"]);
    let configure = at(&|c| c.0 == "dpkg" && c.1.last().is_some_and(|a| a == "-a"));
    assert!(listed < configure, "{order:?}");
    assert_eq!(
        r.checked_record(ID)["awaiting"],
        serde_json::json!([{"package": "demo-consumer", "version": "2.0-1"}])
    );
    // Unsafe: refused before the configure.
    let r = root_or_skip!();
    setup(&r, REBOOT);
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::UnitRebootAction, Some(CONSUMER_UNIT.into()))
    );
    assert!(!outcome(&reply).changed && !r.configured());
    // An await interest appearing during the configure: refused after it,
    // no `-f install`.
    let r = root_or_skip!();
    setup(&r, SAFE);
    r.put(
        "stub/dpkg-configure.copy",
        "/stub/dpkg-all.after /stub/dpkg-all\n/stub/late-interest /var/lib/dpkg/triggers/demo-late\n",
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-late"));
    assert!(outcome(&reply).changed && r.configured() && !r.installed_anything());
    // ... or during the `-f install` step: refused after it.
    let r = root_or_skip!();
    setup(&r, SAFE);
    r.put(
        "stub/apt/install.after",
        "/stub/late-interest /var/lib/dpkg/triggers/demo-late\n",
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-late"));
    assert!(outcome(&reply).changed && r.dpkg_ran());
}

const STORE: &str = "/var/lib/update-desk/debs";

fn sha256_of(p: &Path) -> String {
    let out = Command::new("sha256sum").arg(p).output().unwrap();
    String::from_utf8(out.stdout).unwrap()[..64].to_owned()
}

impl Root {
    /// The store, `demo-tool` 1:1.0-1 installed, and a repository offering
    /// that version (and `libdemo1` 2.0-1 if `lib`).
    fn keep_fixture(&self) {
        std::fs::create_dir_all(self.p(STORE)).unwrap();
        set_mode(&self.p(STORE), 0o700);
        self.installed("demo-tool", "1:1.0-1", &[]);
        self.offer(
            "demo-tool",
            "1:1.0-1",
            "demo-tool_1%3a1.0-1_amd64.deb",
            "tool",
        );
    }

    fn offer(&self, pkg: &str, ver: &str, name: &str, content: &str) {
        self.put(&format!("stub/fetch/{pkg}={ver}"), name);
        self.deb_file(
            &format!("/stub/fetch/{name}"),
            pkg,
            ver,
            &[T::F("./usr/share/doc/x", content)],
        );
    }

    /// A store entry as `apt-keep` writes one, `size` bytes long (sparse).
    fn stored(&self, pkg: &str, ver: &str, sha: &str, size: u64) {
        let deb = self.p(&format!("{STORE}/{sha}.deb"));
        std::fs::File::create(&deb).unwrap().set_len(size).unwrap();
        self.put(
            &format!("{STORE}/{sha}.json"),
            &serde_json::json!({"package": pkg, "version": ver, "arch": "amd64", "sha256": sha, "size": size}).to_string(),
        );
        // `put` opened the store's mode; the store is 0700.
        set_mode(&self.p(STORE), 0o700);
    }

    fn keep(&self, id: &str, pairs: &[&str]) -> Outcome {
        outcome(&self.apt_run(&act_msg(id, "apt-keep", pairs))).clone()
    }
}

fn kept_results(o: &Outcome) -> Vec<(String, ud_root_proto::KeepResult)> {
    o.kept
        .as_ref()
        .unwrap_or_else(|| panic!("{o:?}"))
        .iter()
        .map(|k| (k.package.clone(), k.result))
        .collect()
}

/// `apt-keep` saves the installed version into the store, named by its
/// SHA-256 with a sidecar, the store's modes kept; a second request finds
/// it saved; a version not installed refuses before anything downloads.
#[test]
fn apt_keep_saves_the_installed_version_with_its_hash() {
    use ud_root_proto::KeepResult;
    let r = root_or_skip!();
    r.keep_fixture();
    let o = r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert!(o.refused.is_none(), "{o:?}");
    let k = &o.kept.as_ref().unwrap()[0];
    assert_eq!(k.result, KeepResult::Saved);
    let sha = k.sha256.clone().unwrap();
    let deb = r.p(&format!("{STORE}/{sha}.deb"));
    assert_eq!(sha256_of(&deb), sha);
    assert_eq!(
        std::fs::read(&deb).unwrap(),
        std::fs::read(r.p("stub/fetch/demo-tool_1%3a1.0-1_amd64.deb")).unwrap()
    );
    let side: Value =
        serde_json::from_slice(&std::fs::read(r.p(&format!("{STORE}/{sha}.json"))).unwrap())
            .unwrap();
    assert_eq!(side["package"], "demo-tool");
    assert_eq!(side["version"], "1:1.0-1");
    assert_eq!(side["arch"], "amd64");
    assert_eq!(side["sha256"], sha.as_str());
    let mode = |p: &str| std::fs::metadata(r.p(p)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(STORE), 0o700);
    assert_eq!(mode(&format!("{STORE}/{sha}.json")), 0o600);
    let names: Vec<String> = std::fs::read_dir(r.p(STORE))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.starts_with('.') || n.starts_with(".staging"))
        .collect();
    assert_eq!(
        names.len(),
        2,
        "the deb and its sidecar, no staging left: {names:?}"
    );
    assert_eq!(
        r.apt_calls(),
        [mode_argv(&["download"], &[], &["demo-tool=1:1.0-1"])]
    );
    assert!(r.calls("apt-get").iter().all(|c| c.1 == apt_env()));
    // Again: already saved, nothing downloaded.
    r.register("/stub/fetch/demo-tool_1%3a1.0-1_amd64.deb");
    let o = r.keep(ID2, &["demo-tool=1:1.0-1"]);
    assert_eq!(
        kept_results(&o),
        [("demo-tool".to_owned(), KeepResult::AlreadySaved)]
    );
    assert_eq!(o.kept.unwrap()[0].sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(r.apt_calls().len(), 1);
    // A version not installed.
    let r = root_or_skip!();
    r.keep_fixture();
    let o = r.keep(ID, &["demo-tool=1:0.9-1"]);
    assert_eq!(o.refused.as_ref().unwrap().code, Refusal::NotInstalled);
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert!(r.apt_calls().is_empty());
}

/// Eviction before saving: an entry for a version no longer installed and
/// named by no kept backup goes; one a manifest names stays; and when a
/// manifest cannot be read, nothing goes.
#[test]
fn apt_keep_evicts_only_unkept_versions_no_longer_installed() {
    let (gone, named) = ("a".repeat(64), "b".repeat(64));
    let setup = |r: Root| {
        r.keep_fixture();
        r.stored("libold1", "0.9", &gone, 100);
        r.stored("libold2", "0.8", &named, 100);
        r
    };
    let exists = |r: &Root, sha: &str| r.p(&format!("{STORE}/{sha}.deb")).exists();
    // PLAN Task 27 Part D1: a kept backup is
    // `backup/<item key's hex>/<run>/manifest.json`, as the backup writes
    // it.
    let named_manifest = kept_manifest("run-1", &[("libold2", "0.8", &named, 100)], &[]);
    // No backups at all: both unkept, both go.
    let r = setup(root_or_skip!());
    r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert!(!exists(&r, &gone) && !exists(&r, &named));
    assert!(!r.p(&format!("{STORE}/{gone}.json")).exists());
    // A manifest naming one: it stays.
    let r = setup(root_or_skip!());
    r.manifest_at(KEY_HEX, "run-1", &named_manifest);
    r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert!(!exists(&r, &gone) && exists(&r, &named));
    // A manifest that cannot be read, a backup without one (a first backup
    // being written), a manifest without `debs` or of another run, or a
    // key directory not named by an item key: nothing goes.
    for (key, run, text) in [
        (KEY_HEX, "run-2", None),
        (KEY_HEX, "run-2", Some("not json".to_owned())),
        (KEY_HEX, "run-2", Some(r#"{"paths":[]}"#.to_owned())),
        (
            KEY_HEX,
            "run-2",
            Some(r#"{"debs":[{"sha256":"XYZ"}]}"#.to_owned()),
        ),
        (KEY_HEX, "run-2", Some(named_manifest.clone())),
        ("run-2", "x", Some(named_manifest.clone())),
    ] {
        let r = setup(root_or_skip!());
        r.manifest_at(KEY_HEX, "run-1", &named_manifest);
        match &text {
            Some(t) => r.manifest_at(key, run, t),
            None => {
                let d = r.p(&format!("{BACKUP}/{key}/{run}"));
                std::fs::create_dir_all(&d).unwrap();
                set_mode(&d, 0o700);
            }
        }
        r.keep(ID, &["demo-tool=1:1.0-1"]);
        assert!(
            exists(&r, &gone) && exists(&r, &named),
            "{key} {run} {text:?}"
        );
        assert!(r.out_text(ID).contains("nothing is evicted"));
    }
    // An entry of the backup directory that is not a directory.
    let r = setup(root_or_skip!());
    r.manifest_at(KEY_HEX, "run-1", &named_manifest);
    r.put(&format!("{BACKUP}/stray"), "x");
    set_mode(&r.p(BACKUP), 0o700);
    r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert!(exists(&r, &gone) && exists(&r, &named));
    // An installed version's entry is never evicted; nor one unpacked but
    // not configured at that version, which is what is on disk.
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libinst1", "2.0", &[]);
    r.stored("libinst1", "2.0", &gone, 100);
    r.put("stub/dpkg/libpend1/status", "libpend1\t1.0-1\tiU \n");
    r.stored("libpend1", "1.0-1", &named, 100);
    r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert!(exists(&r, &gone) && exists(&r, &named));
}

/// A store at its limit saves nothing more and says so per package, the
/// others going on; a version no repository offers is reported likewise;
/// a store directory not root's, or open to others, refuses.
#[test]
fn apt_keep_limits_and_store_ownership() {
    use ud_root_proto::KeepResult;
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libdemo1", "2.0-1", &[]);
    r.offer("libdemo1", "2.0-1", "libdemo1_2.0-1_all.deb", "lib");
    r.installed("libbig1", "1.0", &[]);
    // An installed entry filling the store to 15 000 bytes below 2 GiB;
    // each download here is a 10 240-byte archive.
    r.stored("libbig1", "1.0", &"c".repeat(64), (2u64 << 30) - 15_000);
    let o = r.keep(ID, &["demo-tool=1:1.0-1", "libdemo1=2.0-1"]);
    assert_eq!(
        kept_results(&o),
        [
            ("demo-tool".to_owned(), KeepResult::Saved),
            ("libdemo1".to_owned(), KeepResult::NoRoom),
        ]
    );
    assert!(o.refused.is_none());
    assert!(r.out_text(ID).contains("no room for libdemo1 2.0-1"));
    // Not offered, and the other still saved.
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libdemo1", "2.0-1", &[]);
    let o = r.keep(ID, &["demo-tool=1:1.0-1", "libdemo1=2.0-1"]);
    assert_eq!(
        kept_results(&o),
        [
            ("demo-tool".to_owned(), KeepResult::Saved),
            ("libdemo1".to_owned(), KeepResult::NotOffered),
        ]
    );
    // The download is not what was asked for.
    let r = root_or_skip!();
    r.keep_fixture();
    r.put(
        "/stub/fetch/demo-tool_1%3a1.0-1_amd64.deb.control",
        "demo-tool\t1:1.0-2\n",
    );
    let o = r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert_eq!(
        kept_results(&o),
        [("demo-tool".to_owned(), KeepResult::Unconfirmed)]
    );
    // The store open to others, or not root's (a directory the build
    // host's root owns, seen as the overflow uid).
    let r = root_or_skip!();
    r.keep_fixture();
    set_mode(&r.p(STORE), 0o755);
    let o = r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert_eq!(
        o.refused.as_ref().map(|f| (f.code, f.detail.clone())),
        Some((Refusal::InsecurePath, Some(STORE.into())))
    );
    assert!(r.apt_calls().is_empty());
    let mut r = root_or_skip!();
    r.keep_fixture();
    r.bind("/usr/share", STORE);
    let o = r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert_eq!(o.refused.as_ref().unwrap().code, Refusal::InsecurePath);
    assert!(r.apt_calls().is_empty());
}

// --- review P161-C2: the store's count is of the files present ---

/// A corrupt saved copy at the very name the new download takes is
/// replaced, charged only the difference: at capacity it is still saved.
#[test]
fn apt_keep_replacing_a_corrupt_copy_at_capacity_is_saved() {
    use ud_root_proto::KeepResult;
    let r = root_or_skip!();
    r.keep_fixture();
    let fetched = r.p("stub/fetch/demo-tool_1%3a1.0-1_amd64.deb");
    let sha = sha256_of(&fetched);
    let size = std::fs::metadata(&fetched).unwrap().len();
    // The entry's file has the right size but not the content.
    r.stored("demo-tool", "1:1.0-1", &sha, size);
    // An installed entry fills the store to 5 000 bytes below the limit,
    // the corrupt copy included.
    r.installed("libbig1", "1.0", &[]);
    r.stored(
        "libbig1",
        "1.0",
        &"c".repeat(64),
        (2u64 << 30) - 5_000 - size,
    );
    let o = r.keep(ID, &["demo-tool=1:1.0-1"]);
    assert_eq!(
        kept_results(&o),
        [("demo-tool".to_owned(), KeepResult::Saved)]
    );
    assert_eq!(o.kept.unwrap()[0].sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(sha256_of(&r.p(&format!("{STORE}/{sha}.deb"))), sha);
}

/// A failure after a file is renamed into the store (injected by the test
/// build's hook) leaves the file there; the store is listed again, so the
/// next package, which would have fit without it, is `no_room`.
#[test]
fn apt_keep_counts_a_file_left_by_a_failure_after_its_rename() {
    use ud_root_proto::KeepResult;
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libdemo1", "2.0-1", &[]);
    r.offer("libdemo1", "2.0-1", "libdemo1_2.0-1_all.deb", "lib");
    r.installed("libbig1", "1.0", &[]);
    // Room for one 10 240-byte archive, not two.
    r.stored("libbig1", "1.0", &"c".repeat(64), (2u64 << 30) - 15_000);
    r.put("hook/fail-store-after-rename", "");
    let o = r.keep(ID, &["demo-tool=1:1.0-1", "libdemo1=2.0-1"]);
    assert_eq!(
        kept_results(&o),
        [
            ("demo-tool".to_owned(), KeepResult::Unconfirmed),
            ("libdemo1".to_owned(), KeepResult::NoRoom),
        ]
    );
    let sha = sha256_of(&r.p("stub/fetch/demo-tool_1%3a1.0-1_amd64.deb"));
    assert!(
        r.p(&format!("{STORE}/{sha}.deb")).exists(),
        "the file stayed"
    );
    assert!(r.out_text(ID).contains("no room for libdemo1 2.0-1"));
}

/// Review P162-C2: once the listing after a failure cannot read an
/// archive's metadata (injected by the test build's hook for another
/// saved archive), the store's size is unknown, and every later package
/// that needs a save is `no_room` before anything is downloaded, however
/// small.
#[test]
fn apt_keep_refuses_later_saves_once_the_store_size_is_unknown() {
    use ud_root_proto::KeepResult;
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libdemo1", "2.0-1", &[]);
    r.offer("libdemo1", "2.0-1", "libdemo1_2.0-1_all.deb", "lib");
    r.installed("libbig1", "1.0", &[]);
    // A nearly empty store: room for both.
    let big = "c".repeat(64);
    r.stored("libbig1", "1.0", &big, 1_000);
    r.put("hook/fail-store-after-rename", "");
    r.put("hook/fail-store-metadata", &format!("{big}.deb"));
    let o = r.keep(ID, &["demo-tool=1:1.0-1", "libdemo1=2.0-1"]);
    assert_eq!(
        kept_results(&o),
        [
            ("demo-tool".to_owned(), KeepResult::Unconfirmed),
            ("libdemo1".to_owned(), KeepResult::NoRoom),
        ]
    );
    assert!(
        !r.apt_calls()
            .iter()
            .any(|c| c.last().is_some_and(|a| a == "libdemo1=2.0-1")),
        "nothing downloaded for it"
    );
    let out = r.out_text(ID);
    assert!(out.contains("its size is unknown"), "{out}");
    // Without the injected listing failure, the store is listed again and
    // the next package is downloaded (and fails the same way).
    let r = root_or_skip!();
    r.keep_fixture();
    r.installed("libdemo1", "2.0-1", &[]);
    r.offer("libdemo1", "2.0-1", "libdemo1_2.0-1_all.deb", "lib");
    r.put("hook/fail-store-after-rename", "");
    let o = r.keep(ID, &["demo-tool=1:1.0-1", "libdemo1=2.0-1"]);
    assert_eq!(
        kept_results(&o),
        [
            ("demo-tool".to_owned(), KeepResult::Unconfirmed),
            ("libdemo1".to_owned(), KeepResult::Unconfirmed),
        ]
    );
    assert!(
        r.apt_calls()
            .iter()
            .any(|c| c.last().is_some_and(|a| a == "libdemo1=2.0-1"))
    );
}

// --- review P164-C1, P165-C1/C2: what unpacking does to other packages ---
//
// The stub `dpkg-deb --show` prints a download's relation fields from its
// `.relations` sidecar (copied with it into the archive cache), the stub
// `dpkg --compare-versions` answers from `/stub/dpkg-compare`, and the
// stub `dpkg-query -L <pkg>…` prints every installed list.

const DEMO_OLD_DATA: &str = "/usr/share/demo-old/data";
const DEMO_OLD_NOTES: &str = "/usr/share/demo-old/notes";

impl Root {
    /// `pool`'s relation fields: `Breaks`, `Conflicts`.
    fn relations(&self, pool: &str, breaks: &str, conflicts: &str) {
        self.put(
            &format!("{pool}.relations"),
            &format!("{breaks}\t{conflicts}\n"),
        );
    }

    /// The archive at `pool`, of `pkg` at `version`, shipping `paths` (a
    /// directory where the path ends in `/`).
    fn ships(&self, pool: &str, pkg: &str, version: &str, paths: &[&str]) {
        let inside: Vec<String> = paths.iter().map(|p| format!(".{p}")).collect();
        let mut entries = vec![T::D("./")];
        for p in &inside {
            entries.push(if p.ends_with('/') {
                T::D(p)
            } else {
                T::F(p, "new")
            });
        }
        self.deb_file(pool, pkg, version, &entries);
    }

    /// [`Root::apt_fixture`] with `libdemo1` 2.0-1 also shipping `ships`,
    /// and `demo-old` 1.0 installed outside the set, its list `list`; no
    /// relation fields at all.
    fn takeover_fixture(&self, ships: &[&str], list: &[&str]) {
        self.apt_fixture(SAFE);
        let mut all = vec!["/usr/lib/libdemo.so.1"];
        all.extend(ships);
        self.ships("/stub/pool/lib.deb", "libdemo1", "2.0-1", &all);
        self.installed("demo-old", "1.0", list);
        self.put_db(
            "stub/dpkg-all",
            "demo-old\t1.0\tii \ndemo-svc\t1.0-1\tii \n",
        );
    }

    /// Whether the disappearance scan's `dpkg-query -L` listed `pkg`.
    fn scanned(&self, pkg: &str) -> bool {
        self.calls("dpkg-query")
            .iter()
            .any(|c| c.0[0] == "-L" && c.0[1..].iter().any(|a| a == pkg))
    }

    fn other_log(&self) -> String {
        std::fs::read_to_string(self.p("stub/other.log")).unwrap_or_default()
    }
}

/// Review P164-C1, P165-C1: a candidate that ships every path an
/// installed package lists makes dpkg remove it during the unpack and run
/// its `postrm disappear`, whether or not it declares `Replaces` (a forced
/// overwrite, or directories alone, need none). Refused before anything
/// changes, naming it; through merged `/usr` too. A partial overlap, and
/// the upgrade covering its own package's list, pass.
#[test]
fn disappearance_refused_on_coverage_alone() {
    let data = DEMO_OLD_DATA;
    let refused_naming = |r: &Root, who: &str| {
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None), "{who}");
        let o = outcome(&reply);
        assert_eq!(o.package.as_deref(), Some(who));
        assert!(!o.changed && o.complete, "{o:?}");
        assert!(!r.installed_anything() && !r.dpkg_ran());
    };
    // A file and its directory overwritten, no `Replaces`.
    let r = root_or_skip!();
    r.takeover_fixture(
        &["/usr/share/demo-old/", data],
        &["/usr/share/demo-old", data],
    );
    refused_naming(&r, "demo-old");
    assert!(r.scanned("demo-old") && r.scanned("demo-svc"));
    // Directories only.
    let r = root_or_skip!();
    r.takeover_fixture(&["/usr/share/demo-old/"], &["/usr/share/demo-old"]);
    refused_naming(&r, "demo-old");
    // Listed under `/lib`, shipped under `/usr/lib`.
    let r = root_or_skip!();
    r.takeover_fixture(
        &["/usr/lib/demo-old/", "/usr/lib/demo-old/data"],
        &["/lib/demo-old", "/lib/demo-old/data"],
    );
    refused_naming(&r, "demo-old");
    // Partial: `notes` stays `demo-old`'s.
    let r = root_or_skip!();
    r.takeover_fixture(
        &["/usr/share/demo-old/", data],
        &["/usr/share/demo-old", data, DEMO_OLD_NOTES],
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert!(r.dpkg_ran());
    // The upgrade itself: `demo-svc`'s candidate covers its installed list.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.deb_file(
        "/stub/pool/svc.deb",
        "demo-svc",
        "1:1.1-1",
        &[
            T::D("./"),
            T::D("./usr/lib/systemd/system/"),
            T::F(UNIT_IN_DEB, SAFE),
            T::D("./usr/bin/"),
            T::F("./usr/bin/demo", "new"),
        ],
    );
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert!(r.scanned("demo-svc"));
}

/// Review P165-C2: a package of the set can disappear too, when another
/// candidate covers its installed list (unpacked first) or its
/// candidate's (unpacked second). Refused either way, naming it.
#[test]
fn set_member_made_to_disappear_by_another_candidate_refused() {
    // `libdemo1` ships `demo-svc`'s one installed path.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.installed("demo-svc", "1.0-1", &["/usr/bin/demo"]);
    r.ships(
        "/stub/pool/lib.deb",
        "libdemo1",
        "2.0-1",
        &["/usr/lib/libdemo.so.1", "/usr/bin/demo"],
    );
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-svc"));
    assert!(!outcome(&reply).changed && !r.dpkg_ran());
    // `libdemo1` ships all `demo-svc`'s candidate holds.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.ships(
        "/stub/pool/svc.deb",
        "demo-svc",
        "1:1.1-1",
        &["/usr/share/demo-svc/data"],
    );
    r.ships(
        "/stub/pool/lib.deb",
        "libdemo1",
        "2.0-1",
        &["/usr/lib/libdemo.so.1", "/usr/share/demo-svc/data"],
    );
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-svc"));
    assert!(!outcome(&reply).changed && !r.dpkg_ran());
}

/// `Breaks` an installed package outside the set at a version the
/// relation matches: dpkg would deconfigure it (`--auto-deconfigure`) and
/// run its `prerm deconfigure`. Refused as `apt_deconfigure`, naming it;
/// the version comparison is dpkg's. Not matching, it passes.
#[test]
fn breaks_against_an_outside_package_refused_by_version() {
    let run = |r: Root, breaks: &str, answer: Option<&str>| {
        r.apt_fixture(SAFE);
        r.put_db(
            "stub/dpkg-all",
            "demo-svc\t1.0-1\tii \ndemo-tool\t1.0-1\tii \n",
        );
        r.relations("/stub/pool/lib.deb", breaks, "");
        if let Some(a) = answer {
            r.put("stub/dpkg-compare", &format!("1.0-1 << 2.0 {a}\n"));
        }
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        let compared: Vec<Vec<String>> = r
            .calls("dpkg")
            .into_iter()
            .map(|c| c.0)
            .filter(|a| a[0] == "--compare-versions")
            .collect();
        (outcome(&reply).clone(), compared, r.dpkg_ran())
    };
    let asked = vec![strings(&["--compare-versions", "1.0-1", "<<", "2.0"])];
    let (o, compared, ran) = run(root_or_skip!(), "demo-tool (<< 2.0)", Some("0"));
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::AptDeconfigure)
    );
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert!(!o.changed && !ran);
    assert_eq!(compared, asked);
    // dpkg says the installed version does not match: no deconfiguration.
    // Compared in the plan, and again by the hook under apt's lock.
    let (o, compared, ran) = run(root_or_skip!(), "demo-tool (<< 2.0)", Some("1"));
    assert!(o.refused.is_none() && o.changed && ran, "{o:?}");
    assert_eq!(compared, [asked[0].clone(), asked[0].clone()]);
    // Unversioned, with an architecture qualifier: always, nothing compared.
    let (o, compared, _) = run(root_or_skip!(), "demo-tool:any", None);
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert!(compared.is_empty());
    // A comparison dpkg cannot answer refuses.
    let (o, _, ran) = run(root_or_skip!(), "demo-tool (<< 2.0)", None);
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::PackageQueryFailed)
    );
    assert!(!ran);
}

/// `Conflicts` with `Replaces`: dpkg would remove the installed package
/// itself (`prerm remove`, `postrm remove`). Refused as `apt_removal`,
/// naming it, at the conflict, before any file list is read. So is a
/// conflict with a virtual package an installed one provides.
#[test]
fn conflicts_and_virtual_packages_refused() {
    let r = root_or_skip!();
    r.takeover_fixture(&[DEMO_OLD_DATA], &[DEMO_OLD_DATA, DEMO_OLD_NOTES]);
    r.relations("/stub/pool/lib.deb", "", "demo-old");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-old"));
    assert!(!outcome(&reply).changed && !r.dpkg_ran());
    assert!(!r.scanned("demo-old"));
    // `demo-mta` provides `mail-demo`, which `libdemo1` conflicts with
    // (versioned: a provided name matches whatever the version).
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db(
        "stub/dpkg-all",
        "demo-mta\t3\tii \t\t\tmail-demo\ndemo-svc\t1.0-1\tii \n",
    );
    r.relations("/stub/pool/lib.deb", "", "mail-demo (>= 9)");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-mta"));
    assert!(
        r.calls("dpkg")
            .iter()
            .all(|c| c.0[0] != "--compare-versions")
    );
    // Configuration files only: no conflict.
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db(
        "stub/dpkg-all",
        "demo-old\t1.0\trc \ndemo-svc\t1.0-1\tii \n",
    );
    r.relations("/stub/pool/lib.deb", "", "demo-old");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
}

/// The plan verbs refuse the same way, with the effect set and the
/// package: `apt-plan`, `apt-plan-install` and `apt-plan-repair`.
#[test]
fn plan_verbs_refuse_unpack_time_effects() {
    for verb in ["apt-plan", "apt-plan-install"] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put_db(
            "stub/dpkg-all",
            "demo-svc\t1.0-1\tii \ndemo-tool\t1.0-1\tii \n",
        );
        r.relations("/stub/pool/lib.deb", "demo-tool", "");
        let reply = r.apt_run(&act_msg(ID, verb, &["demo-svc"]));
        let o = outcome(&reply);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::AptDeconfigure),
            "{verb}"
        );
        assert_eq!(o.package.as_deref(), Some("demo-tool"), "{verb}");
        assert_eq!(o.effect_set, Some(planned()), "{verb}");
        assert!(!o.changed && !r.installed_anything());
    }
    // The repair's `-f install` set, against the installed `demo-tool`.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.relations("/stub/pool/dep.deb", "", "demo-tool");
    let reply = r.apt_run(&act_msg(ID, "apt-plan-repair", &[]));
    let o = outcome(&reply);
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::AptRemoval)
    );
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert_eq!(o.effect_set, Some(repair_set()));
}

/// An installed package the set breaks appearing after the plan, before
/// apt hands dpkg anything: the hook reads the relations and the database
/// again under apt's lock and refuses (sticky, the outcome changed); dpkg
/// never runs.
#[test]
fn unpack_time_effect_appearing_under_apts_lock_refused_by_the_hook() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    r.relations("/stub/pool/lib.deb", "demo-tool", "");
    r.put_db("stub/late", "demo-svc\t1.0-1\tii \ndemo-tool\t1.0-1\tii \n");
    r.put("stub/apt/install.copy", "/stub/late /stub/dpkg-all\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptDeconfigure, None));
    let o = outcome(&reply);
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: refused: apt_deconfigure demo-tool")
    );
}

// --- review P164-C2: dpkg's frontend lock on our own dpkg runs ---
//
// The wrapper takes `/var/lib/dpkg/lock-frontend` (and confirms
// `/var/lib/dpkg/lock`) as `fcntl` record locks before its own dpkg runs.
// The test process can hold either lock itself: record locks belong to
// the file, which the namespace shares with the host. The stub's "other
// frontend" honours the frontend lock as apt and dpkg do. Not modelled:
// dpkg's own handling of the database lock, a root process ignoring the
// protocol, and real apt.

/// Holds `inside`'s whole-file write record lock until the file is
/// dropped, as another frontend would.
fn hold_lock(r: &Root, inside: &str) -> std::fs::File {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(r.p(inside))
        .unwrap();
    let whole = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    nix::fcntl::fcntl(&f, nix::fcntl::FcntlArg::F_SETLK(&whole)).unwrap();
    f
}

/// Every dpkg run of ours is told the frontend lock is held
/// (`DPKG_FRONTEND_LOCKED`); `apt-get`, which takes the locks itself, and
/// `dpkg --audit`, which takes none, are not.
#[test]
fn dpkg_runs_under_our_frontend_lock() {
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.installed("demo-tool", "1.0-1", &[]);
    r.put_db(
        "stub/dpkg-all.after",
        "demo-tool\t1.0-1\tit \tdemo-trigger\t\nlibpend1\t1.0-1\tii \n",
    );
    r.put_db("stub/db/done", ALL_AFTER);
    r.trigger_round(1, "done");
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    let locked = ("DPKG_FRONTEND_LOCKED".to_owned(), "1".to_owned());
    let dpkg = r.calls("dpkg");
    let ours: Vec<&Call> = dpkg
        .iter()
        .filter(|c| c.0.iter().any(|a| a == "-a" || a == "--triggers-only"))
        .collect();
    assert_eq!(ours.len(), 2, "{dpkg:?}");
    for (args, env) in ours {
        assert!(env.contains(&locked), "{args:?}: {env:?}");
    }
    for (args, env) in dpkg.iter().filter(|c| c.0 == ["--audit"]) {
        assert!(!env.contains(&locked), "{args:?}");
    }
    for (args, env) in r.calls("apt-get") {
        assert_eq!(env, apt_env(), "{args:?}");
    }
    for lock in ["var/lib/dpkg/lock-frontend", "var/lib/dpkg/lock"] {
        assert!(r.p(lock).is_file(), "{lock}");
    }
}

/// Another process holding the frontend lock, or the database lock:
/// `apt-repair` refuses as `apt_locked`, naming the lock file, before
/// anything changes. After a package step, the wrapper's taking the lock
/// back refuses (`host_changed`, review P328), the outcome changed, no
/// trigger run.
#[test]
fn frontend_lock_held_elsewhere_refused() {
    for lock in ["/var/lib/dpkg/lock-frontend", "/var/lib/dpkg/lock"] {
        let r = root_or_skip!();
        r.repair_fixture(SAFE);
        let _held = hold_lock(&r, lock);
        let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
        assert_eq!(refusal_of(&reply), (Refusal::AptLocked, Some(lock.into())));
        assert!(!outcome(&reply).changed && !r.configured(), "{lock}");
        assert!(!r.requests().iter().any(|f| f.ends_with(".checked")));
    }
    // Review P328, P329: the lock held before apt: apt cannot take it and
    // fails before its hook (`apt_locked`), nothing changed. Another
    // process taking it as apt releases it, still holding it when the
    // wrapper takes it back: `host_changed`, no trigger run, no configure.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    let held = hold_lock(&r, "/var/lib/dpkg/lock-frontend");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (
            Refusal::AptLocked,
            Some("/var/lib/dpkg/lock-frontend".into())
        )
    );
    assert!(!outcome(&reply).changed && !r.dpkg_ran());
    drop(held);
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put("stub/apt/hold-after", "4");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::HostChanged, None));
    assert!(outcome(&reply).changed && r.dpkg_ran());
    assert!(r.trigger_runs().is_empty());
    assert!(
        !r.calls("dpkg")
            .iter()
            .any(|c| c.0.iter().any(|a| a == "--configure"))
    );
}

/// Review P164-C2's races, as far as a stub models them. Another frontend
/// that honours the lock tries to replace the judged recipient
/// `demo-consumer` between its check and its trigger run: blocked, so the
/// round runs the version judged. The same frontend, armed for `demo-svc`,
/// whose file list the plan reads before any lock of ours, gets through,
/// so the block is the lock's doing. In `apt-repair`, it tries to leave
/// `libother1` unpacked between the last read of the pending set and the
/// configure (while the await-interest consumer is judged): blocked, so
/// the configure acts on the signed pending set only.
#[test]
fn other_frontend_blocked_between_check_and_dpkg() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/replaced",
        &TRIG_STEP.replace("demo-consumer\t2.0-1", "demo-consumer\t2.1-1"),
    );
    r.put(
        "stub/other/demo-consumer",
        "/stub/db/replaced /stub/dpkg-all\n",
    );
    r.put("stub/marker", "");
    r.put("stub/other/demo-svc", "/stub/marker /stub/other-ran\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.other_log(), "changed demo-svc\nblocked demo-consumer\n");
    assert!(r.p("stub/other-ran").exists());
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
    // The repair.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.put(CONSUMER_UNIT, SAFE);
    r.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT]);
    r.interest("demo-trigger", "demo-consumer\n");
    let consumer = "demo-consumer\t2.0-1\tii \n";
    r.put_db("stub/dpkg-all", &format!("{consumer}{ALL_BEFORE}"));
    r.put_db("stub/dpkg-all.after", &format!("{consumer}{ALL_AFTER}"));
    r.put_db(
        "stub/db/other",
        &format!("{consumer}{ALL_BEFORE}libother1\t1.0-1\tiU \n"),
    );
    r.put(
        "stub/other/demo-consumer",
        "/stub/db/other /stub/dpkg-all\n",
    );
    let reply = r.apt_run(&repair_msg(ID, &["libpend1=1.0-1"], repair_set()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.other_log(), "blocked demo-consumer\n");
    assert!(r.configured());
}

// --- review P164-C3: an activation attributed to an outside package ---

/// A checked producer's script runs `dpkg-trigger --by-package=demo-second
/// --await demo-trigger`: the installed `demo-second`, outside the set,
/// goes from installed to triggers-awaited, awaiting the judged
/// await-interest consumer, without running any script of its own. The
/// comparison accepts it, the named round processes the consumer, and
/// `demo-second` is installed again.
#[test]
fn activation_attributed_to_an_outside_package_accepted() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.interest("demo-trigger", "demo-consumer\n");
    r.put_db(
        "stub/db/step",
        "demo-consumer\t2.0-1\tit \tdemo-trigger\t\ndemo-second\t1.0\tiW \t\tdemo-consumer\ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n",
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
    // Its awaited consumer not a judged await-interest package (a noawait
    // interest): refused after the package step, naming it.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/step",
        "demo-consumer\t2.0-1\tit \tdemo-trigger\t\ndemo-second\t1.0\tiW \t\tdemo-consumer\ndemo-svc\t1:1.1-1\tii \nlibdemo1\t2.0-1\tii \n",
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-second"));
    assert!(r.trigger_runs().is_empty());
}

/// Review P166-C1, Astra's scenario: `demo-c`, removed but not purged
/// (`rc`), keeps `/etc/demo/settings.conf` and `/etc/demo` in its list;
/// the installed `demo-b` holds only directories, `/etc/demo` among them,
/// its others listed by `demo-base`; the unrelated `libdemo1` is
/// unpacked. dpkg counts `demo-c`'s list as a third package's, so no path
/// saves `demo-b`: refused, naming it. Without `demo-c`'s list, `/etc/demo`
/// saves `demo-b` and the transaction passes.
#[test]
fn configuration_files_package_counts_as_an_owner() {
    let setup = |r: &Root, with_c: bool| {
        r.apt_fixture(SAFE);
        r.installed("demo-base", "1", &["/usr", "/usr/share", "/etc"]);
        r.installed("demo-b", "1.0", &["/usr/share", "/etc/demo"]);
        let mut rows = String::from("demo-b\t1.0\tii \ndemo-base\t1\tii \ndemo-svc\t1.0-1\tii \n");
        if with_c {
            r.put(
                "stub/dpkg/demo-c/list",
                "/.\n/etc/demo\n/etc/demo/settings.conf\n",
            );
            rows.push_str("demo-c\t0.9\trc \n");
        }
        r.put_db("stub/dpkg-all", &rows);
    };
    let r = root_or_skip!();
    setup(&r, true);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    let o = outcome(&reply);
    assert_eq!(o.package.as_deref(), Some("demo-b"));
    assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
    assert!(r.scanned("demo-c"), "the kept list was read");
    let r = root_or_skip!();
    setup(&r, false);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert!(r.dpkg_ran());
}

/// Review P165-C1: the plan verbs refuse a disappearance with the effect
/// set and the package, and so does the hook, under apt's lock, for a
/// package that appears, wholly covered, after the plan.
#[test]
fn plan_verbs_and_hook_refuse_disappearance() {
    for verb in ["apt-plan", "apt-plan-install"] {
        let r = root_or_skip!();
        r.takeover_fixture(&["/usr/share/demo-old/"], &["/usr/share/demo-old"]);
        let reply = r.apt_run(&act_msg(ID, verb, &["demo-svc"]));
        let o = outcome(&reply);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::AptRemoval),
            "{verb}"
        );
        assert_eq!(o.package.as_deref(), Some("demo-old"), "{verb}");
        assert_eq!(o.effect_set, Some(planned()), "{verb}");
        assert!(!o.changed && !r.installed_anything());
    }
    // The repair's `-f install` set covering the installed `demo-tool`.
    let r = root_or_skip!();
    r.repair_fixture(SAFE);
    r.installed("demo-tool", "1.0-1", &["/usr/share/demo-tool"]);
    r.ships(
        "/stub/pool/dep.deb",
        "libdep1",
        "2.0-1",
        &["/usr/lib/libdep.so.1", "/usr/share/demo-tool/"],
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan-repair", &[]));
    let o = outcome(&reply);
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::AptRemoval)
    );
    assert_eq!(o.package.as_deref(), Some("demo-tool"));
    assert_eq!(o.effect_set, Some(repair_set()));
    // The hook: `demo-old` installed after the plan.
    let r = root_or_skip!();
    r.takeover_fixture(&["/usr/share/demo-old/"], &["/usr/share/demo-old"]);
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    r.put_db("stub/late", "demo-old\t1.0\tii \ndemo-svc\t1.0-1\tii \n");
    r.put("stub/apt/install.copy", "/stub/late /stub/dpkg-all\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptRemoval, None));
    let o = outcome(&reply);
    assert_eq!(o.package.as_deref(), Some("demo-old"));
    assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
    assert!(
        r.out_text(ID)
            .contains("ud-root: apt-verify: refused: apt_removal demo-old")
    );
}

// --- review P165-C3: awaits by consumers the transaction brings ---

impl Root {
    /// [`Root::trigger_fixture`], the package step leaving the outside
    /// `demo-second` awaiting `consumer` (of the set, at its candidate
    /// `version`), whose pending trigger `demo-newtrig` the step recorded
    /// and whose await interest in it the step brought (`interest`, the
    /// interest file's line, copied in by the step).
    fn new_consumer_fixture(&self, consumer: &str, version: &str, interest: &str) {
        self.trigger_fixture(SAFE);
        let others = TRIG_DONE
            .lines()
            .filter(|l| !l.starts_with(consumer) && !l.starts_with("demo-second\t"))
            .map(|l| format!("{l}\n"))
            .collect::<String>();
        self.put_db(
            "stub/db/step",
            &format!(
                "{others}demo-second\t1.0\tiW \t\t{consumer}\n{consumer}\t{version}\tit \tdemo-newtrig\t\n"
            ),
        );
        self.put("stub/newtrig", interest);
        self.put(
            "stub/apt/install.after",
            "/stub/db/step /stub/dpkg-all\n/stub/newtrig /var/lib/dpkg/triggers/demo-newtrig\n",
        );
    }
}

/// Review P165-C3: a checked producer's script attributes an await
/// activation to the outside `demo-second` (`--by-package`), the consumer
/// being `libdemo1`, which the transaction newly installs with an await
/// interest; or `demo-svc`, which it upgrades and which gains one. The
/// consumer is installed at its judged candidate and holds an await
/// interest after the step, so `demo-second` may await it; the named
/// round processes it. A consumer with no such interest: refused, naming
/// `demo-second`.
#[test]
fn awaits_by_consumers_the_transaction_brings() {
    for (consumer, version) in [("libdemo1", "2.0-1"), ("demo-svc", "1:1.1-1")] {
        let r = root_or_skip!();
        r.new_consumer_fixture(consumer, version, &format!("{consumer}\n"));
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        let o = outcome(&reply);
        assert!(o.changed && o.refused.is_none(), "{consumer}: {o:?}");
        assert_eq!(r.trigger_runs(), [strings(&[consumer])], "{consumer}");
    }
    // The interest of the noawait kind: `libdemo1` is no await-interest
    // package, so nothing may come to await it.
    let r = root_or_skip!();
    r.new_consumer_fixture("libdemo1", "2.0-1", "libdemo1/noawait\n");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-second"));
    assert!(r.trigger_runs().is_empty());
    // Awaiting a package that is neither judged nor installed.
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/step",
        &TRIG_STEP.replace("demo-second\t1.0\tii ", "demo-second\t1.0\tiW \t\tdemo-x"),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply), (Refusal::AptTransactionMismatch, None));
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-second"));
}

// --- PLAN Task 27 Part D1: the apt backup and the apt restore ---
//
// `backup apt` keeps each covered package's version before the run, with a
// `.deb` from the first source that has one (the saved store, apt's cache,
// `apt-get download`, `dpkg-repack`), under
// `/var/lib/update-desk/backup/<key>/<run>/`; the apt `restore` runs the
// whole C2 path on the kept files. A copy of an archive has no `.control`
// beside it: the stub `dpkg-deb --show` reads `/stub/debs/<sha256>.*`,
// which [`Root::register`] writes.

const BACKUP: &str = "/var/lib/update-desk/backup";
const KEY_HEX: &str = "0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c";
const ID3: &str = "00112233445566778899aabbccddeeff";
const ID4: &str = "ffeeddccbbaa99887766554433221100";
/// The restore's resolution, with removals kept removals (review P168-C1).
const RESTORE: [&str; 7] = [
    "-o",
    "APT::Get::Purge=false",
    "-o",
    "APT::Get::AutomaticRemove=false",
    "install",
    "--allow-downgrades",
    "--no-install-recommends",
];
/// `demo-svc` 1.0-1 in apt's cache: what the backup keeps.
const SVC_OLD: &str = "/var/cache/apt/archives/demo-svc_1.0-1_amd64.deb";
/// What apt simulates for the restore: the downgrade and the removal.
const RESTORE_SIM: &str = "Reading package lists...\nThe following packages will be REMOVED:\n  demo-new\nThe following packages will be DOWNGRADED:\n  demo-svc\n0 upgraded, 0 newly installed, 1 downgraded, 1 to remove and 0 not upgraded.\nRemv demo-new [1.0]\nInst demo-svc [1:1.1-1] (1.0-1 local-deb [amd64])\nConf demo-svc (1.0-1 local-deb [amd64])\n";
/// dpkg's database before the run, after it, and after the restore (the
/// removed package keeps its configuration files).
const BEFORE_DB: &str = "demo-svc\t1.0-1\tii \n";
const RUN_DB: &str = "demo-new\t1.0\tii \ndemo-svc\t1:1.1-1\tii \n";
const RESTORED_DB: &str = "demo-new\t1.0\trc \ndemo-svc\t1.0-1\tii \n";

fn item_key() -> String {
    format!("item1-sha256:{KEY_HEX}")
}

fn backup_msg(id: &str, prev: Option<&str>, pkgs: &[&str]) -> Message {
    let key = item_key();
    let mut args = vec!["apt", key.as_str(), prev.unwrap_or("none")];
    args.extend(pkgs);
    act_msg(id, "backup", &args)
}

fn restore_msg(id: &str, digest: &str) -> Message {
    act_msg(id, "restore", &["apt", &item_key(), digest])
}

/// A request id from a number.
fn nth_id(n: u32) -> String {
    format!("{n:032x}")
}

/// A manifest exactly as the backup writes one, for `run` of the item
/// [`KEY_HEX`]: `debs` as `(package, version, sha256, size)`.
fn kept_manifest(run: &str, debs: &[(&str, &str, &str, u64)], absent: &[&str]) -> String {
    kept_manifest_at(run, 1_800_000_000, debs, absent)
}

fn kept_manifest_at(
    run: &str,
    created: i64,
    debs: &[(&str, &str, &str, u64)],
    absent: &[&str],
) -> String {
    let debs: Vec<String> = debs
        .iter()
        .map(|(p, v, sha, size)| {
            format!(
                r#"{{"package":"{p}","version":"{v}","sha256":"{sha}","size":{size},"source":"saved","architecture":"amd64"}}"#
            )
        })
        .collect();
    let absent: Vec<String> = absent.iter().map(|p| format!("\"{p}\"")).collect();
    format!(
        r#"{{"format":1,"item_key":"item1-sha256:{KEY_HEX}","run_id":"{run}","item_id":"item-1","created_at":{created},"debs":[{}],"absent":[{}],"config_files":[]}}"#,
        debs.join(","),
        absent.join(",")
    )
}

/// The hook input apt sends for the restore of [`RESTORE_SIM`].
fn restore_hook(kept: &str) -> String {
    format!(
        "demo-new 1.0 amd64 none > - - none **REMOVE**\ndemo-svc 1:1.1-1 amd64 none > 1.0-1 amd64 none {kept}\ndemo-svc 1:1.1-1 amd64 none > 1.0-1 amd64 none **CONFIGURE**\n"
    )
}

impl Root {
    /// The identity (and relation fields) beside the archive at `inside`,
    /// registered by its content, for its copies.
    fn register(&self, inside: &str) {
        let sha = sha256_of(&self.p(inside));
        for ext in ["control", "relations"] {
            if let Ok(t) = std::fs::read_to_string(self.p(&format!("{inside}.{ext}"))) {
                self.put(&format!("/stub/debs/{sha}.{ext}"), &t);
            }
        }
    }

    fn backup(&self, id: &str, prev: Option<&str>, pkgs: &[&str]) -> Outcome {
        outcome(&self.apt_run(&backup_msg(id, prev, pkgs))).clone()
    }

    /// `pkg` at `ver` in apt's cache (a version without an epoch); its
    /// path.
    fn cached(&self, pkg: &str, ver: &str, content: &str) -> String {
        let inside = format!("/var/cache/apt/archives/{pkg}_{ver}_all.deb");
        self.deb_file(&inside, pkg, ver, &[T::F("./usr/share/doc/c", content)]);
        self.register(&inside);
        inside
    }

    /// `pkg` at `ver` saved by `apt-keep`, a real archive; its SHA-256.
    fn saved(&self, pkg: &str, ver: &str, content: &str) -> String {
        let pool = format!("/stub/pool/saved-{pkg}.deb");
        self.deb_file(&pool, pkg, ver, &[T::F("./usr/share/doc/s", content)]);
        self.register(&pool);
        let sha = sha256_of(&self.p(&pool));
        std::fs::create_dir_all(self.p(STORE)).unwrap();
        std::fs::copy(self.p(&pool), self.p(&format!("{STORE}/{sha}.deb"))).unwrap();
        let size = std::fs::metadata(self.p(&pool)).unwrap().len();
        self.put(
            &format!("{STORE}/{sha}.json"),
            &serde_json::json!({"package": pkg, "version": ver, "arch": "all", "sha256": sha, "size": size}).to_string(),
        );
        set_mode(&self.p(STORE), 0o700);
        sha
    }

    /// `dpkg-repack <pkg>` writes `name` (which drops an epoch, as
    /// `dpkg-deb --build` names an archive); its pool path.
    fn repackable(&self, pkg: &str, ver: &str, name: &str, content: &str) -> String {
        self.put(&format!("stub/repack/{pkg}"), name);
        let inside = format!("/stub/repack/{name}");
        self.deb_file(&inside, pkg, ver, &[T::F("./usr/share/doc/r", content)]);
        self.register(&inside);
        inside
    }

    /// `text` as the manifest of `run` of the item `key`, the tree's modes
    /// as the backup makes them.
    fn manifest_at(&self, key: &str, run: &str, text: &str) {
        let file = format!("{BACKUP}/{key}/{run}/manifest.json");
        self.put(&file, text);
        set_mode(&self.p(&file), 0o600);
        for d in [
            BACKUP.to_owned(),
            format!("{BACKUP}/{key}"),
            format!("{BACKUP}/{key}/{run}"),
        ] {
            set_mode(&self.p(&d), 0o700);
        }
    }

    /// The entries of a directory in the root, sorted.
    fn names(&self, inside: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.p(inside))
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn mode_of(&self, inside: &str) -> u32 {
        std::fs::symlink_metadata(self.p(inside))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    /// `demo-svc` 1.0-1 installed (its old version's unit `unit`, in apt's
    /// cache), backed up with `demo-new` (absent) as run `run-1`: the
    /// manifest's SHA-256 and the kept file's path.
    fn backed_up_fixture(&self, unit: &str) -> (String, String) {
        self.put(UNIT, SAFE);
        self.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
        self.put_db("stub/dpkg-all", BEFORE_DB);
        self.deb_file(
            SVC_OLD,
            "demo-svc",
            "1.0-1",
            &[
                T::D("./"),
                T::F(UNIT_IN_DEB, unit),
                T::F("./usr/bin/demo", "old"),
            ],
        );
        self.register(SVC_OLD);
        let o = self.backup(ID3, None, &["demo-new", "demo-svc"]);
        let digest = o
            .backup
            .as_ref()
            .unwrap_or_else(|| panic!("{o:?}"))
            .manifest_sha256
            .clone();
        let kept = format!(
            "{BACKUP}/{KEY_HEX}/run-1/{}.deb",
            sha256_of(&self.p(SVC_OLD))
        );
        (digest, kept)
    }

    /// What the run did: `demo-svc` upgraded to 1:1.1-1, `demo-new` 1.0
    /// newly installed; and what apt does for the restore: [`RESTORE_SIM`],
    /// its hook input, and dpkg's database after it.
    fn after_the_run(&self, kept: &str) {
        self.installed("demo-svc", "1:1.1-1", &[UNIT, "/usr/bin/demo"]);
        self.installed("demo-new", "1.0", &["/usr/bin/demo-new"]);
        self.put_db("stub/dpkg-all", RUN_DB);
        self.apt("simulate", RESTORE_SIM, "", 0);
        self.hook_in(&restore_hook(kept));
        self.put_db("stub/db/restored", RESTORED_DB);
        self.put(
            "stub/apt/install.after",
            "/stub/db/restored /stub/dpkg-all\n",
        );
    }

    /// [`Root::backed_up_fixture`] and [`Root::after_the_run`].
    fn restore_fixture(&self, unit: &str) -> (String, String) {
        let (digest, kept) = self.backed_up_fixture(unit);
        self.after_the_run(&kept);
        (digest, kept)
    }

    fn restore(&self, id: &str, digest: &str) -> Outcome {
        outcome(&self.apt_run(&restore_msg(id, digest))).clone()
    }
}

/// The restore's set: `demo-new` removed, `demo-svc` downgraded.
fn restore_set() -> Vec<Effect> {
    effects(&[
        ("demo-new", Some("1.0"), None),
        ("demo-svc", Some("1:1.1-1"), Some("1.0-1")),
    ])
}

/// Each source in DESIGN 14.13's order, each package recorded once:
/// `apt-keep`'s saved copy before apt's cache, the cache, a download where
/// the cached file is not that version, and a `dpkg-repack` rebuild,
/// marked *rebuilt*, in its own staging directory as working directory and
/// `TMPDIR`; packages not on disk recorded as *absent*. The tree is root's
/// alone, the manifest the bytes the report's SHA-256 names, nothing staged
/// left. A second backup adds to it, naming that SHA-256; one naming
/// another manifest, or none, is refused.
#[test]
fn backup_keeps_restore_material_from_each_source() {
    use ud_root_proto::DebSource;
    let r = root_or_skip!();
    r.put_db(
        "stub/dpkg-all",
        "demo-a\t1.0\tii \ndemo-b\t2.0\tii \ndemo-c\t3.0\tii \ndemo-conf\t0.9\trc \ndemo-d\t1:4.0\tii \n",
    );
    let sha_a = r.saved("demo-a", "1.0", "a saved");
    r.cached("demo-a", "1.0", "a cached");
    let b = r.cached("demo-b", "2.0", "b cached");
    // demo-c: the cached file is another version, so it is skipped.
    let wrong = "/var/cache/apt/archives/demo-c_3.0_all.deb";
    r.deb_file(
        wrong,
        "demo-c",
        "3.1",
        &[T::F("./usr/share/doc/c", "c wrong")],
    );
    r.register(wrong);
    r.offer("demo-c", "3.0", "demo-c_3.0_amd64.deb", "c offered");
    r.register("/stub/fetch/demo-c_3.0_amd64.deb");
    let d = r.repackable("demo-d", "1:4.0", "demo-d_4.0_amd64.deb", "d rebuilt");
    let o = r.backup(
        ID,
        None,
        &[
            "demo-a",
            "demo-b",
            "demo-c",
            "demo-d",
            "demo-new",
            "demo-conf",
        ],
    );
    assert!(o.refused.is_none() && o.complete && !o.changed, "{o:?}");
    let report = o.backup.clone().unwrap();
    let got: Vec<(&str, Option<&str>, Option<DebSource>)> = report
        .packages
        .iter()
        .map(|c| {
            (
                c.package.as_str(),
                c.version.as_deref(),
                c.deb.as_ref().map(|d| d.source),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("demo-a", Some("1.0"), Some(DebSource::Saved)),
            ("demo-b", Some("2.0"), Some(DebSource::Cache)),
            ("demo-c", Some("3.0"), Some(DebSource::Download)),
            ("demo-conf", None, None),
            ("demo-d", Some("1:4.0"), Some(DebSource::Rebuilt)),
            ("demo-new", None, None),
        ]
    );
    assert!(report.packages[4].rebuilt());
    let sha = |i: usize| report.packages[i].deb.as_ref().unwrap().sha256.clone();
    assert_eq!(sha(0), sha_a);
    assert_eq!(sha(1), sha256_of(&r.p(&b)));
    assert_eq!(sha(2), sha256_of(&r.p("/stub/fetch/demo-c_3.0_amd64.deb")));
    assert_eq!(sha(4), sha256_of(&r.p(&d)));
    // The tree: root's alone, each kept file the bytes its name says.
    let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
    let mut want: Vec<String> = [0, 1, 2, 4]
        .iter()
        .map(|i| format!("{}.deb", sha(*i)))
        .collect();
    want.push("manifest.json".into());
    want.sort();
    assert_eq!(r.names(&dir), want, "nothing staged is left");
    for d in [
        BACKUP.to_owned(),
        format!("{BACKUP}/{KEY_HEX}"),
        dir.clone(),
    ] {
        assert_eq!(r.mode_of(&d), 0o700, "{d}");
    }
    for f in &want {
        let p = format!("{dir}/{f}");
        assert_eq!(r.mode_of(&p), 0o600, "{p}");
        if f.ends_with(".deb") {
            assert_eq!(format!("{}.deb", sha256_of(&r.p(&p))), *f);
        }
    }
    let manifest = r.p(&format!("{dir}/manifest.json"));
    assert_eq!(sha256_of(&manifest), report.manifest_sha256);
    let m: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(m["item_key"], item_key().as_str());
    assert_eq!(
        (m["run_id"].as_str(), m["item_id"].as_str()),
        (Some("run-1"), Some("item-1"))
    );
    assert_eq!(m["debs"][3]["source"], "rebuilt");
    assert_eq!(m["absent"], serde_json::json!(["demo-conf", "demo-new"]));
    // Review P168-C1: demo-conf had its configuration files only.
    assert_eq!(m["config_files"], serde_json::json!(["demo-conf"]));
    // Only demo-c and demo-d reached `apt-get download`; only demo-d was
    // rebuilt, in its staging directory, also its `TMPDIR`.
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["download"], &[], &["demo-c=3.0"]),
            mode_argv(&["download"], &[], &["demo-d=1:4.0"]),
        ]
    );
    let repack = std::fs::read_to_string(r.p("stub/repack.log")).unwrap();
    let lines: Vec<&str> = repack.lines().collect();
    let [line] = lines[..] else {
        panic!("{repack}")
    };
    let (cwd, tmp) = line.split_once(' ').unwrap();
    assert_eq!(cwd, tmp);
    assert!(cwd.starts_with(&format!("{dir}/.staging-{ID}/")), "{cwd}");
    assert_eq!(r.calls("dpkg-repack")[0].0, ["demo-d"]);
    assert!(
        r.out_text(ID)
            .contains("rebuilding demo-d with dpkg-repack")
    );
    // Added to: a covered package again changes nothing; a new one is
    // recorded.
    let o = r.backup(ID2, Some(&report.manifest_sha256), &["demo-a", "demo-e"]);
    let next = o.backup.unwrap();
    assert_ne!(next.manifest_sha256, report.manifest_sha256);
    assert_eq!(next.packages.len(), 7);
    assert_eq!(next.packages[..5], report.packages[..5]);
    assert_eq!(next.packages[5].package, "demo-e");
    assert_eq!(r.apt_calls().len(), 2, "nothing downloaded again");
    // Not the run's manifest: none where one exists, or another one.
    for prev in [None, Some(report.manifest_sha256.as_str())] {
        let o = r.backup(if prev.is_none() { ID3 } else { ID4 }, prev, &["demo-f"]);
        assert_eq!(o.refused.unwrap().code, Refusal::ManifestChanged);
        assert!(o.backup.is_none());
    }
    assert_eq!(sha256_of(&manifest), next.manifest_sha256);
}

/// Refusals, each changing nothing kept: a package with no source at all
/// (and a host without `dpkg-repack`), an interpreter open to others, a
/// package on disk but not configured, the 2 GiB limit, and a request
/// where one package fails after another was placed. At `act`: a run id
/// that cannot name a directory, a key outside its grammar.
#[test]
fn backup_refusals_change_nothing() {
    let refused = |o: &Outcome| {
        let f = o.refused.as_ref().unwrap_or_else(|| panic!("{o:?}"));
        (f.code, f.detail.clone(), o.package.clone())
    };
    let none = |r: Root| -> Root {
        r.put_db("stub/dpkg-all", "demo-x\t1.0\tii \n");
        r
    };
    // Nowhere: a first backup leaves no run directory.
    let r = none(root_or_skip!());
    let o = r.backup(ID, None, &["demo-x"]);
    assert_eq!(
        refused(&o),
        (Refusal::NoRestoreMaterial, None, Some("demo-x".into()))
    );
    assert!(o.backup.is_none());
    assert_eq!(
        r.names(&format!("{BACKUP}/{KEY_HEX}")),
        Vec::<String>::new()
    );
    assert!(
        r.out_text(ID)
            .contains("no .deb of demo-x 1.0 amd64 from any source")
    );
    // No `dpkg-repack` on the host.
    let r = none(root_or_skip!());
    std::fs::remove_file(r.p("/usr/bin/dpkg-repack")).unwrap();
    let o = r.backup(ID, None, &["demo-x"]);
    assert_eq!(refused(&o).0, Refusal::NoRestoreMaterial);
    assert!(r.out_text(ID).contains("dpkg-repack is not installed"));
    assert!(r.calls("dpkg-repack").is_empty());
    // Its interpreter writable by its group.
    let r = none(root_or_skip!());
    std::fs::remove_file(r.p("/usr/bin/perl")).unwrap();
    std::fs::write(r.p("/usr/bin/perl"), "").unwrap();
    set_mode(&r.p("/usr/bin/perl"), 0o775);
    let o = r.backup(ID, None, &["demo-x"]);
    assert_eq!(
        refused(&o),
        (Refusal::InsecurePath, Some("/usr/bin/perl".into()), None)
    );
    assert!(r.calls("dpkg-repack").is_empty());
    // Unpacked, not configured: no version before the run to record.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "demo-x\t1.0\tiU \n");
    r.cached("demo-x", "1.0", "x");
    let o = r.backup(ID, None, &["demo-x"]);
    assert_eq!(
        refused(&o),
        (Refusal::NotInstalled, None, Some("demo-x".into()))
    );
    // The 2 GiB limit: a manifest holding a file 5 000 bytes short of it;
    // a 10 240-byte archive does not fit, and nothing changes.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "demo-b\t2.0\tii \n");
    r.cached("demo-b", "2.0", "b");
    let big = "b".repeat(64);
    let text = kept_manifest(
        "run-1",
        &[("demo-big", "1.0", &big, (2u64 << 30) - 5000)],
        &[],
    );
    r.manifest_at(KEY_HEX, "run-1", &text);
    let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
    std::fs::File::create(r.p(&format!("{dir}/{big}.deb")))
        .unwrap()
        .set_len((2u64 << 30) - 5000)
        .unwrap();
    let digest = sha256_of(&r.p(&format!("{dir}/manifest.json")));
    let o = r.backup(ID, Some(&digest), &["demo-b"]);
    assert_eq!(
        refused(&o),
        (Refusal::BackupLimit, None, Some("demo-b".into()))
    );
    assert_eq!(
        r.names(&dir),
        [format!("{big}.deb"), "manifest.json".into()]
    );
    assert_eq!(sha256_of(&r.p(&format!("{dir}/manifest.json"))), digest);
    // One package placed, the next with nothing: the placed one is removed
    // again, the manifest unchanged.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "demo-b\t2.0\tii \ndemo-x\t1.0\tii \n");
    r.cached("demo-b", "2.0", "b");
    let first = r.backup(ID, None, &["demo-new"]).backup.unwrap();
    let o = r.backup(ID2, Some(&first.manifest_sha256), &["demo-b", "demo-x"]);
    assert_eq!(refused(&o).0, Refusal::NoRestoreMaterial);
    assert_eq!(r.names(&dir), ["manifest.json"]);
    assert_eq!(
        sha256_of(&r.p(&format!("{dir}/manifest.json"))),
        first.manifest_sha256
    );
    // At `act`: nothing is claimed.
    let r = root_or_skip!();
    let mut m = backup_msg(ID, None, &["demo-x"]);
    m.run_id = "..".into();
    assert_eq!(refused_answer(&r.send(&frame(&m))), Refusal::BadArgument);
    let mut m = restore_msg(ID, &"ab".repeat(32));
    m.run_id = ".hidden".into();
    assert_eq!(refused_answer(&r.send(&frame(&m))), Refusal::BadArgument);
    let m = act_msg(ID, "backup", &["apt", "apt:demo-x", "none", "demo-x"]);
    assert_eq!(refused_answer(&r.send(&frame(&m))), Refusal::BadArgument);
    assert!(r.requests().is_empty());
}

fn refused_answer(a: &Answer) -> Refusal {
    refused(a)
}

/// DESIGN 14.5: the last 3 runs of an item are kept. Each run's first
/// backup removes the item's older runs beyond the newest 3, and any run
/// directory a first backup left without a manifest; another item's runs
/// are not touched.
#[test]
fn backup_keeps_the_last_three_runs_of_an_item() {
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    let other = "0d".repeat(32);
    for run in ["run-1", "run-2", "run-3", "run-4"] {
        r.manifest_at(&other, run, &kept_manifest(run, &[], &["demo-x"]));
    }
    for (n, run) in ["run-1", "run-2", "run-3", "run-4"].into_iter().enumerate() {
        if run == "run-4" {
            let d = r.p(&format!("{BACKUP}/{KEY_HEX}/run-0"));
            std::fs::create_dir(&d).unwrap();
            set_mode(&d, 0o700);
        }
        let mut m = backup_msg(&nth_id(n as u32 + 1), None, &["demo-new"]);
        m.run_id = run.into();
        let o = outcome(&r.apt_run(&m)).clone();
        assert!(o.backup.is_some(), "{o:?}");
    }
    assert_eq!(
        r.names(&format!("{BACKUP}/{KEY_HEX}")),
        ["run-2", "run-3", "run-4"]
    );
    assert_eq!(
        r.names(&format!("{BACKUP}/{other}")),
        ["run-1", "run-2", "run-3", "run-4"]
    );
    assert!(
        r.out_text(&nth_id(4))
            .contains("removing run-0: a backup that never committed")
    );
}

/// PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): `backup-keep`
/// marks a run's committed backup as the item's last successful update's;
/// the last-3-runs rule never removes it, nor counts it, until another
/// run is marked. A run with no committed backup is refused.
#[test]
fn last_success_backup_kept() {
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    let backup = |n: u32, run: &str| {
        let mut m = backup_msg(&nth_id(n), None, &["demo-new"]);
        m.run_id = run.into();
        let o = outcome(&r.apt_run(&m)).clone();
        assert!(o.backup.is_some(), "{o:?}");
    };
    let keep = |n: u32, run: &str| {
        let mut m = act_msg(&nth_id(n), "backup-keep", &[&item_key(), run]);
        m.run_id = run.into();
        outcome(&r.apt_run(&m)).clone()
    };
    backup(1, "run-1");
    let o = keep(2, "run-1");
    assert!(o.refused.is_none() && !o.changed, "{o:?}");
    for (n, run) in [(3, "run-2"), (4, "run-3"), (5, "run-4"), (6, "run-5")] {
        backup(n, run);
    }
    let dirs = |r: &Root| -> Vec<String> {
        r.names(&format!("{BACKUP}/{KEY_HEX}"))
            .into_iter()
            .filter(|n| n.starts_with("run-"))
            .collect()
    };
    assert_eq!(dirs(&r), ["run-1", "run-3", "run-4", "run-5"]);
    // Another run marked: the earlier one is pruned like any other.
    assert!(keep(7, "run-5").refused.is_none());
    backup(8, "run-6");
    assert_eq!(dirs(&r), ["run-3", "run-4", "run-5", "run-6"]);
    // No committed backup: refused, the mark unchanged; review P325-C4: a
    // run with no directory is shown gone, apart from an unusable one.
    let o = keep(9, "run-9");
    assert_eq!(
        o.refused.as_ref().map(|r| r.code),
        Some(Refusal::BackupGone),
        "{o:?}"
    );
    backup(10, "run-7");
    assert_eq!(dirs(&r), ["run-4", "run-5", "run-6", "run-7"]);
    // Review P324-C4: a later run marks an earlier run's backup, by name.
    let mut m = act_msg(&nth_id(11), "backup-keep", &[&item_key(), "run-6"]);
    m.run_id = "run-8".into();
    assert!(outcome(&r.apt_run(&m)).refused.is_none());
    backup(12, "run-8");
    assert_eq!(dirs(&r), ["run-5", "run-6", "run-7", "run-8"]);
    // Review P324-C5: a mark that cannot be read is not an absent one:
    // nothing is pruned while the kept run cannot be established.
    std::fs::write(r.p(&format!("{BACKUP}/{KEY_HEX}/kept")), "not a run id\n").unwrap();
    for (n, run) in [(13, "run-9"), (14, "run-10")] {
        backup(n, run);
    }
    assert_eq!(dirs(&r).len(), 6, "{:?}", dirs(&r));
}

/// The backup tree and the saved store agree (the layout fix): a real
/// kept backup names the store's copy it was taken from, so `apt-keep`
/// keeps that copy once its version is no longer installed, while it still
/// evicts an unkept one.
#[test]
fn kept_backups_name_store_files_and_eviction_still_works() {
    let r = root_or_skip!();
    r.keep_fixture();
    let gone = "a".repeat(64);
    r.stored("libold1", "0.9", &gone, 100);
    r.put_db("stub/dpkg-all", "demo-a\t1.0\tii \n");
    let sha_a = r.saved("demo-a", "1.0", "a saved");
    let o = r.backup(ID, None, &["demo-a"]);
    assert_eq!(
        o.backup.unwrap().packages[0].deb.as_ref().unwrap().sha256,
        sha_a
    );
    // The run upgraded demo-a: 1.0 is no longer installed.
    r.put("stub/dpkg/demo-a/status", "demo-a\t1.1\tii \n");
    r.keep(ID2, &["demo-tool=1:1.0-1"]);
    assert!(
        r.p(&format!("{STORE}/{sha_a}.deb")).exists(),
        "named by the backup"
    );
    assert!(
        !r.p(&format!("{STORE}/{gone}.deb")).exists(),
        "unkept: evicted"
    );
    assert!(!r.out_text(ID2).contains("nothing is evicted"));
}

/// The restore of a run that upgraded `demo-svc` and newly installed
/// `demo-new`: one simulation of exactly the request (the kept file by its
/// path, `demo-new-`), the unit check and the unpack-time bound on the
/// kept file, then the package step bound by the hook (which sees the kept
/// file's path, the downgrade and the removal), the checks after it, the
/// trigger stage, the live check and the check of what was restored.
#[test]
fn restore_downgrades_and_removes_a_new_package() {
    let r = root_or_skip!();
    let (digest, kept) = r.restore_fixture(SAFE);
    let o = r.restore(ID, &digest);
    assert!(
        o.changed && o.complete && o.refused.is_none() && !o.parser_mismatch,
        "{o:?}"
    );
    assert_eq!(o.effect_set, Some(restore_set()));
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &RESTORE, &[&kept, "demo-new-"]),
            install_mode_argv(ID, &RESTORE, &[&kept, "demo-new-"]),
        ]
    );
    let step = &r.apt_calls()[1];
    for opt in [
        "DPkg::NoTriggers=true",
        "DPkg::ConfigurePending=false",
        "DPkg::TriggersPending=false",
    ] {
        assert!(
            step.windows(2).any(|w| w[0] == "-o" && w[1] == opt),
            "{opt}"
        );
    }
    assert!(!step.iter().any(|a| a == "--no-remove"));
    assert!(r.dpkg_ran());
    let out = r.out_text(ID);
    for line in [
        "ud-root: apt-verify: the transaction is the checked one",
        "ud-root: checking the restored versions",
        "ud-root: installed; the live check passed",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    // The kept file was read as the candidate: its identity, its files and
    // its relation fields.
    let debs = r.calls("dpkg-deb");
    assert!(
        debs.iter()
            .any(|c| c.0 == ["--fsys-tarfile", kept.as_str()])
    );
    assert!(debs.iter().any(|c| c.0[0] == "--show" && c.0[2] == kept));
    // The removed package's installed files were judged too.
    assert_eq!(r.listed("demo-new"), 1);
    // The checked transaction has the restore's shape.
    let checked: Value = serde_json::from_slice(
        &std::fs::read(r.p(&format!("var/lib/update-desk/requests/{ID}.checked"))).unwrap(),
    )
    .unwrap();
    assert_eq!(checked["restore"], true);
    assert_eq!(checked["files"][0]["path"], kept.as_str());
    assert!(r.live_shown().iter().any(|u| u == "demo-svc.service"));
}

/// A restore's removal marked with the package it leaves broken until
/// the downgrade (audit W-M2), as apt's `RealRemove` writes it: the same
/// set, restored.
#[test]
fn restore_reads_a_removal_marker() {
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    let sim = RESTORE_SIM.replacen(
        "Remv demo-new [1.0]\n",
        "Remv demo-new [1.0] [demo-svc:amd64 ]\n",
        1,
    );
    assert_ne!(sim, RESTORE_SIM);
    r.apt("simulate", &sim, "", 0);
    let o = r.restore(ID, &digest);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.effect_set, Some(restore_set()));
    assert!(r.dpkg_ran());
}

/// Nothing to restore (the run changed none of the manifest's packages):
/// no apt call, only the check; finished, unchanged, with an empty set.
#[test]
fn restore_with_nothing_to_do_only_checks() {
    let r = root_or_skip!();
    let (digest, _) = r.backed_up_fixture(SAFE);
    let o = r.restore(ID, &digest);
    assert!(!o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.effect_set, Some(vec![]));
    assert!(r.apt_calls().is_empty());
    assert!(r.out_text(ID).contains("nothing to restore"));
}

/// The restore refused before dpkg runs, the outcome unchanged: a
/// simulation with another package or another version (so a version apt
/// would take from elsewhere), a removal of a package the run did not
/// newly install, an unsafe unit in the kept file, a `Conflicts` or
/// `Breaks` naming another installed package, or another package made to
/// disappear; and dpkg with unfinished work. The named removal's own
/// `Conflicts` and disappearance pass.
#[test]
fn restore_refusals_before_dpkg_runs() {
    let check = |r: &Root, digest: &str, code: Refusal, package: Option<&str>| {
        let o = r.restore(ID, digest);
        assert_eq!(o.refused.as_ref().map(|f| f.code), Some(code), "{o:?}");
        assert_eq!(o.package.as_deref(), package, "{o:?}");
        assert!(!o.changed && o.complete, "{o:?}");
        assert!(!r.installed_anything() && !r.dpkg_ran());
    };
    for (sim, code, who) in [
        (
            format!("{RESTORE_SIM}Inst libother [1.0] (2.0 Demo:13/stable [amd64])\n"),
            Refusal::EffectSetChanged,
            "libother",
        ),
        (
            RESTORE_SIM.replace("(1.0-1 local-deb", "(1.0-2 Demo:13/stable"),
            Refusal::EffectSetChanged,
            "demo-svc",
        ),
        (
            RESTORE_SIM.replace("Remv demo-new [1.0]\n", ""),
            Refusal::EffectSetChanged,
            "demo-new",
        ),
        (
            format!("{RESTORE_SIM}Remv demo-other [2.0]\n"),
            Refusal::AptRemoval,
            "demo-other",
        ),
    ] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.apt("simulate", &sim, "", 0);
        check(&r, &digest, code, Some(who));
        assert_eq!(r.apt_calls().len(), 1, "the simulation only");
    }
    // An unsafe unit in the kept file.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(REBOOT);
    check(&r, &digest, Refusal::UnitRebootAction, None);
    // Relations of the kept file: on another installed package refused, on
    // the package the restore removes accepted.
    for (fields, code) in [
        ("\tdemo-other\n", Some(Refusal::AptRemoval)),
        ("demo-other (<< 3.0)\t\n", Some(Refusal::AptDeconfigure)),
        ("\tdemo-new\n", None),
    ] {
        let r = root_or_skip!();
        r.put(&format!("{SVC_OLD}.relations"), fields);
        r.put("stub/dpkg-compare", "2.0 << 3.0 0\n");
        let (digest, kept) = r.restore_fixture(SAFE);
        r.installed("demo-other", "2.0", &["/usr/share/demo-other"]);
        r.put_db("stub/dpkg-all", &format!("{RUN_DB}demo-other\t2.0\tii \n"));
        r.put_db(
            "stub/db/restored",
            &format!("{RESTORED_DB}demo-other\t2.0\tii \n"),
        );
        match code {
            Some(code) => check(&r, &digest, code, Some("demo-other")),
            None => {
                let o = r.restore(ID, &digest);
                assert!(o.changed && o.refused.is_none(), "{o:?}");
                assert!(r.calls("apt-get").iter().any(|c| c.0.contains(&kept)));
            }
        }
    }
    // Disappearance: another package whose every path the kept file
    // ships is refused; the removed package wholly covered passes.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    r.installed("demo-other", "2.0", &["/usr/bin/demo"]);
    r.put_db("stub/dpkg-all", &format!("{RUN_DB}demo-other\t2.0\tii \n"));
    check(&r, &digest, Refusal::AptRemoval, Some("demo-other"));
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    r.installed("demo-new", "1.0", &["/usr/bin/demo"]);
    let o = r.restore(ID, &digest);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    // Unfinished dpkg work before anything.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    r.put_db(
        "stub/dpkg-all",
        &RUN_DB.replace("1:1.1-1\tii ", "1:1.1-1\tiU "),
    );
    check(&r, &digest, Refusal::DpkgPendingWork, Some("demo-svc"));
    assert!(r.apt_calls().is_empty());
}

/// The restore's own manifest: another SHA-256, another item of the run,
/// or a kept file whose bytes changed, refuse before anything is
/// simulated.
#[test]
fn restore_reads_only_the_runs_own_verified_backup() {
    let r = root_or_skip!();
    let (digest, kept) = r.restore_fixture(SAFE);
    let check = |m: &Message, code: Refusal, detail: Option<&str>| {
        let o = outcome(&r.apt_run(m)).clone();
        let f = o.refused.as_ref().unwrap_or_else(|| panic!("{o:?}"));
        assert_eq!((f.code, f.detail.as_deref()), (code, detail), "{o:?}");
        assert!(!o.changed && o.complete);
    };
    check(
        &restore_msg(ID, &"ab".repeat(32)),
        Refusal::ManifestChanged,
        None,
    );
    let mut m = restore_msg(ID2, &digest);
    m.item_id = "item-2".into();
    let manifest = format!("{BACKUP}/{KEY_HEX}/run-1/manifest.json");
    check(&m, Refusal::BackupUnusable, Some(&manifest));
    let mut m = restore_msg(&nth_id(7), &digest);
    m.run_id = "run-2".into();
    check(
        &m,
        Refusal::BackupUnusable,
        Some(&format!("{BACKUP}/{KEY_HEX}/run-2")),
    );
    let mut bytes = std::fs::read(r.p(&kept)).unwrap();
    bytes[600] ^= 1;
    std::fs::write(r.p(&kept), bytes).unwrap();
    check(
        &restore_msg(ID4, &digest),
        Refusal::BackupUnusable,
        Some(&kept),
    );
    assert!(r.apt_calls().is_empty());
}

/// The hook takes the kept file by its path with its hash, the downgrade
/// and exactly the named removal: apt handing dpkg the archive cache's
/// copy instead (a version from a repository), removing another package,
/// leaving the named removal out, or upgrading, is refused before dpkg
/// runs; the outcome is changed (the package step began).
#[test]
fn restore_hook_binds_the_kept_files_and_named_removals() {
    let cases = |kept: &str| {
        let hook = restore_hook(kept);
        vec![
            (hook.replace(kept, SVC_OLD), "demo-svc"),
            (
                format!("{hook}demo-other 2.0 amd64 none > - - none **REMOVE**\n"),
                "demo-other",
            ),
            (
                hook.replace("demo-new 1.0 amd64 none > - - none **REMOVE**\n", ""),
                "demo-new",
            ),
            (
                hook.replace("1:1.1-1 amd64 none > 1.0-1", "1:1.1-1 amd64 none < 1.0-1"),
                "demo-svc",
            ),
        ]
    };
    for i in 0..4 {
        let r = root_or_skip!();
        let (digest, kept) = r.restore_fixture(SAFE);
        let (hook, who) = cases(&kept).swap_remove(i);
        // PLAN Task 33 Batch 1: the archive cache's copy is taken only when
        // it is the kept file byte for byte; here it is not.
        if i == 0 {
            r.put(SVC_OLD, "not the kept file");
        }
        r.hook_in(&hook);
        let o = r.restore(ID, &digest);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::AptTransactionMismatch),
            "{i}: {o:?}"
        );
        assert_eq!(o.package.as_deref(), Some(who), "{i}");
        assert!(!o.changed && o.complete, "{i}: {o:?}");
        assert!(!r.dpkg_ran(), "{i}");
    }
}

/// PLAN Task 33 Batch 1 (found on the test VM): apt hands dpkg the
/// archive cache's copy of the restored version, not the kept file the
/// restore named; the hook takes it, as it is the kept file byte for byte.
#[test]
fn restore_takes_the_archive_cache_copy_of_the_kept_file() {
    let r = root_or_skip!();
    let (digest, kept) = r.restore_fixture(SAFE);
    let bytes = std::fs::read(r.p(&kept)).unwrap();
    let p = r.p(SVC_OLD);
    r.dirs_for(&p);
    std::fs::write(&p, &bytes).unwrap();
    set_mode(&p, 0o644);
    r.hook_in(&restore_hook(&kept).replace(&kept, SVC_OLD));
    let o = r.restore(ID, &digest);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(r.dpkg_ran());
}

/// After the restore's package step, a trigger it left pending is the
/// trigger stage's: the recipient judged before its script runs, then
/// processed by name and live checked; an unsafe recipient is refused,
/// naming it, its trigger never run.
#[test]
fn restore_triggers_are_deferred_and_checked() {
    for (consumer, ok) in [(SAFE, true), (REBOOT, false)] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.put(CONSUMER_UNIT, consumer);
        r.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT]);
        r.interest("demo-trigger", "demo-consumer/noawait\n");
        r.put_db(
            "stub/dpkg-all",
            &format!("{RUN_DB}demo-consumer\t2.0-1\tii \n"),
        );
        r.put_db(
            "stub/db/restored",
            &format!("{RESTORED_DB}demo-consumer\t2.0-1\tit \tdemo-trigger\t\n"),
        );
        r.put_db(
            "stub/db/done",
            &format!("{RESTORED_DB}demo-consumer\t2.0-1\tii \n"),
        );
        r.trigger_round(1, "done");
        let o = r.restore(ID, &digest);
        assert!(o.changed && o.complete, "{o:?}");
        assert_eq!(r.listed("demo-consumer"), 1);
        if ok {
            assert!(o.refused.is_none(), "{o:?}");
            assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
            assert!(r.live_shown().iter().any(|u| u == "demo-consumer.service"));
        } else {
            assert_eq!(
                o.refused.as_ref().map(|f| f.code),
                Some(Refusal::UnitRebootAction)
            );
            assert_eq!(o.package.as_deref(), Some("demo-consumer"));
            assert!(r.trigger_runs().is_empty());
        }
    }
}

/// The check after the restore (DESIGN 14.5): a package not back at its
/// version, or a newly installed one still on disk, is
/// `restore_unverified`, naming it; the outcome is changed.
#[test]
fn restore_post_check_failure_is_reported() {
    for (db, who) in [
        (
            RESTORED_DB.replace("demo-svc\t1.0-1", "demo-svc\t1:1.1-1"),
            "demo-svc",
        ),
        (
            RESTORED_DB.replace("demo-new\t1.0\trc ", "demo-new\t1.0\tii "),
            "demo-new",
        ),
    ] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.put_db("stub/db/restored", &db);
        let o = r.restore(ID, &digest);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::RestoreUnverified),
            "{o:?}"
        );
        assert_eq!(o.package.as_deref(), Some(who));
        assert!(o.changed && o.complete && !o.parser_mismatch, "{o:?}");
        assert!(r.dpkg_ran());
    }
}

// --- review P168 ---

/// The backup lock's path, named by `apt_locked` (review P168-C3).
const BACKUP_LOCK: &str = "/var/lib/update-desk/backup.lock";

impl Root {
    /// The `backup` stages that fail (review P168-C2, C4).
    fn fail_backup(&self, stages: &[&str]) {
        self.put("hook/fail-backup", &format!("{}\n", stages.join("\n")));
    }

    fn manifest_sha(&self, run: &str) -> String {
        sha256_of(&self.p(&format!("{BACKUP}/{KEY_HEX}/{run}/manifest.json")))
    }
}

/// Review P168-C1: a restore removes, never purges. Both its simulation
/// and its package step set `APT::Get::Purge=false` (and
/// `APT::Get::AutomaticRemove=false`); a simulation that purges all the
/// same, or apt's configuration as the hook reads it saying purge, is
/// `apt_purge` before dpkg runs; and a package that had its configuration
/// files only before the run must have them again afterwards.
#[test]
fn restore_never_purges() {
    // The pins, on both calls.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    let o = r.restore(ID, &digest);
    assert!(o.refused.is_none(), "{o:?}");
    for call in r.apt_calls() {
        for pin in ["APT::Get::Purge=false", "APT::Get::AutomaticRemove=false"] {
            assert!(
                call.windows(2).any(|w| w[0] == "-o" && w[1] == pin),
                "{pin}: {call:?}"
            );
        }
    }
    // A simulation purging the package the run newly installed.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    r.apt(
        "simulate",
        &RESTORE_SIM.replace("Remv demo-new [1.0]", "Purg demo-new [1.0]"),
        "",
        0,
    );
    let o = r.restore(ID, &digest);
    assert_eq!(o.refused.as_ref().map(|f| f.code), Some(Refusal::AptPurge));
    assert_eq!(o.package.as_deref(), Some("demo-new"));
    assert!(!o.changed && !r.installed_anything());
    // A host whose `apt.conf` makes removals purges, the command line
    // somehow not winning: the hook reads it and refuses.
    let r = root_or_skip!();
    let (digest, kept) = r.restore_fixture(SAFE);
    r.put(
        "stub/apt/hook.in",
        &format!(
            "VERSION 3\nAPT::Architecture=amd64\nAPT::Get::Purge=true\n\n{}",
            restore_hook(&kept)
        ),
    );
    let o = r.restore(ID, &digest);
    assert_eq!(o.refused.as_ref().map(|f| f.code), Some(Refusal::AptPurge));
    assert!(!o.changed && o.complete, "{o:?}");
    assert!(!r.dpkg_ran());
    // As apt sends it with the pin: purge false, accepted.
    let r = root_or_skip!();
    let (digest, kept) = r.restore_fixture(SAFE);
    r.put(
        "stub/apt/hook.in",
        &format!(
            "VERSION 3\nAPT::Get::Purge=false\n\n{}",
            restore_hook(&kept)
        ),
    );
    assert!(r.restore(ID, &digest).refused.is_none());
    // A package with its configuration files only before the run: removed
    // it keeps them (`rc`), and passes; purged (gone from dpkg's database)
    // it is `restore_unverified`.
    for (after, ok) in [("demo-new\t1.0\trc \n", true), ("", false)] {
        let r = root_or_skip!();
        r.put(UNIT, SAFE);
        r.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
        r.put_db("stub/dpkg-all", &format!("demo-new\t0.9\trc \n{BEFORE_DB}"));
        r.deb_file(
            SVC_OLD,
            "demo-svc",
            "1.0-1",
            &[
                T::D("./"),
                T::F(UNIT_IN_DEB, SAFE),
                T::F("./usr/bin/demo", "old"),
            ],
        );
        r.register(SVC_OLD);
        let digest = r
            .backup(ID3, None, &["demo-new", "demo-svc"])
            .backup
            .unwrap()
            .manifest_sha256;
        let kept = format!("{BACKUP}/{KEY_HEX}/run-1/{}.deb", sha256_of(&r.p(SVC_OLD)));
        r.after_the_run(&kept);
        r.put_db(
            "stub/db/restored",
            &format!("{after}demo-svc\t1.0-1\tii \n"),
        );
        let o = r.restore(ID, &digest);
        if ok {
            assert!(o.refused.is_none(), "{o:?}");
        } else {
            assert_eq!(
                o.refused.as_ref().map(|f| f.code),
                Some(Refusal::RestoreUnverified)
            );
            assert_eq!(o.package.as_deref(), Some("demo-new"));
        }
    }
}

/// Review P168-C2: every kept file is synced before it is published, and
/// every directory entry of the tree is synced (review P169-C1: every
/// level, every backup), before anything is reported. A failed sync of a downloaded or a rebuilt file, or of a
/// first backup's new run directory, reports no success and leaves
/// nothing: no file, no run directory, the manifest as it was.
#[test]
fn backup_sync_failures_report_no_success() {
    let refused = |o: &Outcome| {
        assert!(o.backup.is_none(), "{o:?}");
        o.refused.as_ref().unwrap_or_else(|| panic!("{o:?}")).code
    };
    let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
    // A download, in a first backup.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "demo-c\t3.0\tii \n");
    r.offer("demo-c", "3.0", "demo-c_3.0_amd64.deb", "c offered");
    r.register("/stub/fetch/demo-c_3.0_amd64.deb");
    r.fail_backup(&["archive-sync"]);
    assert_eq!(refused(&r.backup(ID, None, &["demo-c"])), Refusal::Io);
    assert_eq!(r.apt_calls().len(), 1, "the download ran");
    assert!(!r.p(&dir).exists(), "no run directory");
    // A rebuild, extending a manifest: nothing changes.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "demo-d\t1:4.0\tii \n");
    r.repackable("demo-d", "1:4.0", "demo-d_4.0_amd64.deb", "d rebuilt");
    let first = r.backup(ID, None, &["demo-new"]).backup.unwrap();
    r.fail_backup(&["archive-sync"]);
    let o = r.backup(ID2, Some(&first.manifest_sha256), &["demo-d"]);
    assert_eq!(refused(&o), Refusal::Io);
    assert_eq!(r.calls("dpkg-repack").len(), 1, "the rebuild ran");
    assert_eq!(r.names(&dir), ["manifest.json"]);
    assert_eq!(r.manifest_sha("run-1"), first.manifest_sha256);
    // Without the failure, the same request keeps it.
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    let o = r.backup(ID3, Some(&first.manifest_sha256), &["demo-d"]);
    let kept = o.backup.clone().unwrap_or_else(|| panic!("{o:?}"));
    assert_ne!(kept.manifest_sha256, first.manifest_sha256);
    assert_eq!(r.manifest_sha("run-1"), kept.manifest_sha256);
    assert!(
        kept.packages.iter().any(|c| c.package == "demo-d"),
        "{kept:?}"
    );
    // A first backup's new run directory whose entry cannot be synced.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    for d in [BACKUP.to_owned(), format!("{BACKUP}/{KEY_HEX}")] {
        std::fs::create_dir_all(r.p(&d)).unwrap();
        set_mode(&r.p(&d), 0o700);
    }
    r.fail_backup(&["dir-sync key"]);
    assert_eq!(refused(&r.backup(ID, None, &["demo-new"])), Refusal::Io);
    assert!(!r.p(&dir).exists(), "no run directory");
}

/// Review P168-C4, P169-C2: the manifest's commit point is its rename. A
/// failure to write it, to store the request's intent record (its outcome,
/// written and synced before the rename), or to rename it undoes the
/// request (its files, a new run directory), the manifest as it was; a
/// failure to sync its directory after the rename reports the new
/// manifest, marked unconfirmed: the old digest is now `manifest_changed`,
/// the new one restores the run, and the request's own `status` confirms
/// it once the directory syncs.
#[test]
fn manifest_commit_point_failures() {
    let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
    let setup = |r: Root| {
        r.put_db("stub/dpkg-all", "demo-b\t2.0\tii \n");
        r.cached("demo-b", "2.0", "b");
        r
    };
    // Before the rename, in a first backup: no run directory.
    for stage in ["manifest-write", "manifest-intent", "manifest-rename"] {
        let r = setup(root_or_skip!());
        r.fail_backup(&[stage]);
        let o = r.backup(ID, None, &["demo-b"]);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::Io),
            "{stage}"
        );
        assert!(o.backup.is_none());
        assert!(!r.p(&dir).exists(), "{stage}");
        assert!(
            r.out_text(ID)
                .contains("the manifest could not be written: it is as it was")
        );
    }
    // Before the rename, extending: the placed file goes, the manifest is
    // as it was, no temporary file is left.
    for stage in ["manifest-write", "manifest-intent", "manifest-rename"] {
        let r = setup(root_or_skip!());
        let first = r.backup(ID, None, &["demo-new"]).backup.unwrap();
        r.fail_backup(&[stage]);
        let o = r.backup(ID2, Some(&first.manifest_sha256), &["demo-b"]);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::Io),
            "{stage}"
        );
        assert_eq!(r.names(&dir), ["manifest.json"], "{stage}");
        assert_eq!(r.manifest_sha("run-1"), first.manifest_sha256);
    }
    // After the rename: the new manifest, unconfirmed (and `status` cannot
    // confirm it yet either, review P169-C2).
    let r = root_or_skip!();
    let (before, _) = r.backed_up_fixture(SAFE);
    r.fail_backup(&["manifest-sync", "reconcile-sync"]);
    let o = r.backup(ID, Some(&before), &["demo-x"]);
    assert!(o.refused.is_none(), "{o:?}");
    let report = o.backup.unwrap();
    assert!(report.unconfirmed);
    assert_ne!(report.manifest_sha256, before);
    assert_eq!(r.manifest_sha("run-1"), report.manifest_sha256);
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    // The old digest no longer names the run's manifest.
    let o = r.backup(ID2, Some(&before), &["demo-y"]);
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::ManifestChanged)
    );
    // The new one restores the run (nothing to do here) ...
    let o = r.restore(ID4, &report.manifest_sha256);
    assert!(o.refused.is_none() && o.effect_set == Some(vec![]), "{o:?}");
    // ... and the request's `status` confirms it (review P169-C2).
    let o = outcome(&r.status(ID).reply.unwrap()).clone();
    let confirmed = o.backup.unwrap();
    assert!(!confirmed.unconfirmed);
    assert_eq!(confirmed.manifest_sha256, report.manifest_sha256);
}

/// Review P168-C3: the restore holds the backup lock from reading its
/// backup to the check after it. A backup meanwhile, one that would prune
/// the run being restored or one extending its manifest, refuses at once
/// (`apt_locked`, naming the lock) and changes nothing; the restore
/// finishes unaffected. Afterwards the first backup does prune that run,
/// so only the lock kept it.
#[test]
fn backups_during_a_restore_refused_and_the_restore_unaffected() {
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    // Two newer runs of the item: a third would prune run-1.
    for run in ["run-x", "run-y"] {
        r.manifest_at(
            KEY_HEX,
            run,
            &kept_manifest_at(run, 4_000_000_000, &[], &["demo-x"]),
        );
    }
    std::fs::write(r.p("stub/mode"), "run-to-end").unwrap();
    r.put("stub/apt/install.hang", "");
    let a = r.send(&frame(&restore_msg(ID, &digest)));
    assert_eq!(state(&a), State::Started);
    wait_for("the restore's package step", || r.dpkg_ran());
    let locked = |o: &Outcome| {
        let f = o.refused.as_ref().unwrap_or_else(|| panic!("{o:?}"));
        assert_eq!(
            (f.code, f.detail.as_deref()),
            (Refusal::AptLocked, Some(BACKUP_LOCK))
        );
    };
    let mut prune = backup_msg(&nth_id(20), None, &["demo-new"]);
    prune.run_id = "run-z".into();
    locked(&outcome(&r.apt_run(&prune)).clone());
    locked(&outcome(&r.apt_run(&backup_msg(&nth_id(21), Some(&digest), &["demo-x"]))).clone());
    assert_eq!(
        r.names(&format!("{BACKUP}/{KEY_HEX}")),
        ["run-1", "run-x", "run-y"]
    );
    assert_eq!(r.manifest_sha("run-1"), digest);
    // The restore goes on and finishes. The stub's `/proc/self/cgroup` is
    // one file for every process here, and the backups above rewrote it for
    // their units: it names the restore's again before its apt goes on and
    // runs its checkpoint (review P328), as each process's own would.
    std::fs::write(
        r.p("proc/self/cgroup"),
        format!("0::/system.slice/ud-req-{ID}.service\n"),
    )
    .unwrap();
    r.put("stub/apt/install.go", "");
    wait_for("the restore to end", || !r.unit_loaded(ID));
    let o = outcome(&r.status(ID).reply.unwrap()).clone();
    assert!(
        o.changed && o.complete && o.refused.is_none(),
        "{o:?} {}",
        r.out_text(ID)
    );
    // Now the same backup prunes run-1.
    let mut prune = backup_msg(&nth_id(22), None, &["demo-new"]);
    prune.run_id = "run-z".into();
    assert!(outcome(&r.apt_run(&prune)).backup.is_some());
    assert_eq!(
        r.names(&format!("{BACKUP}/{KEY_HEX}")),
        ["run-x", "run-y", "run-z"]
    );
}

// --- review P169 ---

impl Root {
    /// `status` of `id`: its outcome.
    fn status_outcome(&self, id: &str) -> Outcome {
        outcome(&self.status(id).reply.unwrap()).clone()
    }

    /// Sends `m` and waits for its unit to end, without reading `status`.
    fn run_to_end(&self, m: &Message) {
        std::fs::write(self.p("stub/mode"), "run-to-end").unwrap();
        assert_eq!(state(&self.send(&frame(m))), State::Started);
        wait_for("the unit to end", || !self.unit_loaded(&m.request_id));
    }
}

/// Review P169-C1: every backup, under the lock, syncs each level's
/// directory entry, whether or not it made the directory. A directory left
/// by a request whose sync failed is synced by the next: with the fault
/// still armed, the retry refuses too (it did sync an existing entry);
/// cleared, it succeeds. For `backup/` in `/var/lib/update-desk`, the
/// item's directory in `backup/`, and an existing run's directory in the
/// item's.
#[test]
fn directory_entries_are_synced_by_every_backup() {
    let refused = |o: &Outcome| o.refused.as_ref().map(|f| f.code);
    for (stage, made) in [
        ("dir-sync state", BACKUP.to_owned()),
        ("dir-sync backup", format!("{BACKUP}/{KEY_HEX}")),
    ] {
        let r = root_or_skip!();
        r.put_db("stub/dpkg-all", "");
        r.fail_backup(&[stage]);
        assert_eq!(
            refused(&r.backup(ID, None, &["demo-new"])),
            Some(Refusal::Io),
            "{stage}"
        );
        assert!(r.p(&made).exists(), "{stage}: the directory stays");
        assert_eq!(
            refused(&r.backup(ID2, None, &["demo-new"])),
            Some(Refusal::Io),
            "{stage}"
        );
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        assert!(
            r.backup(ID3, None, &["demo-new"]).backup.is_some(),
            "{stage}"
        );
    }
    // An existing run: its entry in the item's directory.
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    let first = r.backup(ID, None, &["demo-new"]).backup.unwrap();
    r.fail_backup(&["dir-sync key"]);
    let o = r.backup(ID2, Some(&first.manifest_sha256), &["demo-x"]);
    assert_eq!(refused(&o), Some(Refusal::Io));
    assert_eq!(r.manifest_sha("run-1"), first.manifest_sha256);
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    assert!(
        r.backup(ID3, Some(&first.manifest_sha256), &["demo-x"])
            .backup
            .is_some()
    );
}

/// Review P169-C2: the worker ends right after the manifest's rename,
/// before its outcome. The intent record (written durably before the
/// rename) is the stored outcome; the request's `status` reconciles it with
/// the run's manifest: the new manifest there is confirmed once its
/// directory syncs (unconfirmed until then, or while the backup lock is
/// held elsewhere), and the answer is kept, so it does not drift when the
/// run's manifest changes later; the old manifest put back (the rename did
/// not survive) is a refusal, the manifest unchanged.
#[test]
fn a_crash_after_the_rename_is_reconciled_by_status() {
    let setup = || -> Option<(Root, String, Vec<u8>)> {
        let r = Root::new(mech()?);
        r.put_db("stub/dpkg-all", "demo-b\t2.0\tii \n");
        r.cached("demo-b", "2.0", "b");
        let a = r
            .backup(ID, None, &["demo-new"])
            .backup
            .unwrap()
            .manifest_sha256;
        let bytes = std::fs::read(r.p(&format!("{BACKUP}/{KEY_HEX}/run-1/manifest.json"))).unwrap();
        r.fail_backup(&["manifest-crash", "reconcile-sync"]);
        r.run_to_end(&backup_msg(ID2, Some(&a), &["demo-b"]));
        Some((r, a, bytes))
    };
    if mech().is_none() {
        let _ = root_or_skip!();
        return;
    }
    // The rename survived.
    let (r, a, _) = setup().unwrap();
    let st = r.status(ID2).reply.unwrap();
    assert_ne!(
        st.result.as_ref().unwrap().service_result,
        "success",
        "it crashed"
    );
    let o = outcome(&st).clone();
    let b = o.backup.clone().unwrap_or_else(|| panic!("{o:?}"));
    assert!(b.unconfirmed, "the intent record, not yet confirmed");
    assert_ne!(b.manifest_sha256, a);
    assert_eq!(r.manifest_sha("run-1"), b.manifest_sha256);
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    // The backup lock held elsewhere: reported as it is.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r.p(BACKUP_LOCK))
        .unwrap();
    held.lock().unwrap();
    assert!(r.status_outcome(ID2).backup.unwrap().unconfirmed);
    drop(held);
    // Reconciled: confirmed, and kept.
    let o = r.status_outcome(ID2);
    assert_eq!(
        o.backup.clone().map(|x| (x.unconfirmed, x.manifest_sha256)),
        Some((false, b.manifest_sha256.clone()))
    );
    let later = r
        .backup(ID3, Some(&b.manifest_sha256), &["demo-y"])
        .backup
        .unwrap();
    assert_ne!(later.manifest_sha256, b.manifest_sha256);
    assert_eq!(r.status_outcome(ID2), o, "no drift");
    // The rename did not survive: the old manifest is back.
    let (r, a, bytes) = setup().unwrap();
    let manifest = format!("{BACKUP}/{KEY_HEX}/run-1/manifest.json");
    std::fs::write(r.p(&manifest), &bytes).unwrap();
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    let o = r.status_outcome(ID2);
    let f = o.refused.as_ref().unwrap_or_else(|| panic!("{o:?}"));
    assert_eq!(
        (f.code, f.detail.as_deref()),
        (Refusal::Io, Some(manifest.as_str()))
    );
    assert!(o.backup.is_none());
    assert_eq!(r.manifest_sha("run-1"), a);
    assert_eq!(r.status_outcome(ID2), o, "kept");
}

/// Review P169-C2, a run's first backup: the crash after the rename is
/// confirmed by `status`; with the new manifest gone again, or its run
/// directory gone, the manifest is unchanged (there was none); another
/// manifest in its place is `backup_unusable`.
#[test]
fn a_crash_in_a_first_backup_is_reconciled_by_status() {
    let manifest = format!("{BACKUP}/{KEY_HEX}/run-1/manifest.json");
    for case in ["survived", "manifest gone", "run gone", "another"] {
        let r = root_or_skip!();
        r.put_db("stub/dpkg-all", "");
        r.fail_backup(&["manifest-crash", "reconcile-sync"]);
        r.run_to_end(&backup_msg(ID, None, &["demo-new"]));
        let o = r.status_outcome(ID);
        assert!(
            o.backup.as_ref().is_some_and(|b| b.unconfirmed),
            "{case}: {o:?}"
        );
        match case {
            "manifest gone" => std::fs::remove_file(r.p(&manifest)).unwrap(),
            "run gone" => {
                std::fs::remove_dir_all(r.p(&format!("{BACKUP}/{KEY_HEX}/run-1"))).unwrap()
            }
            "another" => {
                std::fs::remove_file(r.p(&manifest)).unwrap();
                r.manifest_at(
                    KEY_HEX,
                    "run-1",
                    &kept_manifest("run-1", &[], &["demo-other"]),
                );
            }
            _ => {}
        }
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        let o = r.status_outcome(ID);
        match case {
            "survived" => assert!(o.backup.is_some_and(|b| !b.unconfirmed), "{case}"),
            "another" => assert_eq!(
                o.refused.map(|f| f.code),
                Some(Refusal::BackupUnusable),
                "{case}"
            ),
            _ => assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io), "{case}"),
        }
    }
}

/// A restore that only removes: the run's backup covers only packages the
/// run newly installed, so there is no kept file; the request is `pkg-`
/// alone, the hook takes the one `**REMOVE**`, and the check after it
/// passes.
#[test]
fn restore_that_only_removes() {
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    let digest = r
        .backup(ID3, None, &["demo-new"])
        .backup
        .unwrap()
        .manifest_sha256;
    r.installed("demo-new", "1.0", &["/usr/bin/demo-new"]);
    r.put_db("stub/dpkg-all", "demo-new\t1.0\tii \n");
    r.apt("simulate", "Remv demo-new [1.0]\n", "", 0);
    r.hook_in("demo-new 1.0 amd64 none > - - none **REMOVE**\n");
    r.put_db("stub/db/restored", "demo-new\t1.0\trc \n");
    r.put(
        "stub/apt/install.after",
        "/stub/db/restored /stub/dpkg-all\n",
    );
    let o = r.restore(ID, &digest);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.effect_set,
        Some(effects(&[("demo-new", Some("1.0"), None)]))
    );
    assert_eq!(
        r.apt_calls(),
        [
            mode_argv(&["-s"], &RESTORE, &["demo-new-"]),
            install_mode_argv(ID, &RESTORE, &["demo-new-"]),
        ]
    );
    assert!(r.dpkg_ran());
    let checked: Value = serde_json::from_slice(
        &std::fs::read(r.p(&format!("var/lib/update-desk/requests/{ID}.checked"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (checked["restore"].clone(), checked["files"].clone()),
        (Value::Bool(true), serde_json::json!([]))
    );
}

// --- review P170 ---

impl Root {
    /// `status` of `id` as it is answered: a refusal included.
    fn status_answer(&self, id: &str) -> Answer {
        self.send(&frame(&msg(Kind::Status, id)))
    }

    /// The outcome's read fails: `once`, or `always`.
    fn fail_outcome_read(&self, how: &str) {
        self.put("hook/fail-outcome-read", how);
    }
}

/// Review P170-C1: an outcome that exists but cannot be read fails
/// `status` itself (`io`, naming the file), for a `backup` as for any
/// verb, and is never reported as no outcome, which the desk would read as
/// "nothing renamed". Read once more, the confirmed report is there; read
/// failing every time, `status` fails every time; an outcome that is not
/// one the wrapper writes fails it likewise.
#[test]
fn an_unreadable_outcome_fails_status() {
    let r = root_or_skip!();
    r.put_db("stub/dpkg-all", "");
    let a = r
        .backup(ID, None, &["demo-new"])
        .backup
        .unwrap()
        .manifest_sha256;
    let b = r.backup(ID2, Some(&a), &["demo-x"]).backup.unwrap();
    assert!(!b.unconfirmed);
    let outcome_file = format!("/var/lib/update-desk/requests/{ID2}.outcome");
    let failed = |ans: &Answer| {
        let f = ans.refused.as_ref().unwrap_or_else(|| panic!("{ans:?}"));
        assert_eq!(
            (f.code, f.detail.as_deref()),
            (Refusal::Io, Some(outcome_file.as_str()))
        );
        assert!(ans.reply.is_none());
    };
    // Once: the first read fails, the next returns the confirmed report.
    r.fail_outcome_read("once");
    failed(&r.status_answer(ID2));
    let o = r.status_outcome(ID2);
    assert_eq!(o.backup, Some(b.clone()));
    // Always: every status fails, never an outcome, never a refusal of
    // the backup.
    r.fail_outcome_read("always");
    for _ in 0..2 {
        failed(&r.status_answer(ID2));
    }
    std::fs::remove_file(r.p("hook/fail-outcome-read")).unwrap();
    // A record that is not one the wrapper writes.
    let stored = std::fs::read(r.p(&outcome_file)).unwrap();
    std::fs::write(r.p(&outcome_file), b"{\"verb\":\"backup\"}").unwrap();
    failed(&r.status_answer(ID2));
    std::fs::write(r.p(&outcome_file), stored).unwrap();
    assert_eq!(r.status_outcome(ID2).backup, Some(b));
    // A request with no outcome at all still answers, with none.
    r.run_to_end(&test_act(ID3, &[]));
    let st = r.status(ID3).reply.unwrap();
    assert_eq!((st.state, st.outcome), (State::Ended, None));
}

/// Review P170 note: `status` ends while reconciling a backup, before or
/// after it stores its answer. The next `status` reconciles again (the
/// answer was not stored) or returns the stored answer, and either way the
/// confirmed report.
#[test]
fn a_crash_during_reconciliation_is_recovered_by_the_next_status() {
    for when in ["before", "after"] {
        let r = root_or_skip!();
        r.put_db("stub/dpkg-all", "");
        let a = r
            .backup(ID, None, &["demo-new"])
            .backup
            .unwrap()
            .manifest_sha256;
        r.fail_backup(&["manifest-crash", "reconcile-sync"]);
        r.run_to_end(&backup_msg(ID2, Some(&a), &["demo-x"]));
        let b = r.status_outcome(ID2).backup.unwrap();
        assert!(b.unconfirmed, "{when}");
        r.fail_backup(&[&format!("reconcile-crash {when}")]);
        let (code, answer) = r.run(&[WRAPPER_PATH], &[], &frame(&msg(Kind::Status, ID2)));
        assert!(answer.is_none() && code != Some(0), "{when}: it ended");
        // Was the answer stored? A status that cannot reconcile tells.
        r.fail_backup(&["reconcile-sync"]);
        let stored = r.status_outcome(ID2).backup.unwrap();
        assert_eq!(stored.unconfirmed, when == "before", "{when}");
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        let o = r.status_outcome(ID2).backup.unwrap();
        assert_eq!(
            (o.unconfirmed, o.manifest_sha256),
            (false, b.manifest_sha256),
            "{when}"
        );
    }
}

// --- review P171 notes, carried to Part D2a ---

impl Root {
    /// The stages of an outcome's write that fail (`write`, `sync`,
    /// `rename`, `dir-sync`).
    fn fail_outcome_write(&self, stages: &[&str]) {
        self.put(
            "hook/fail-outcome-write",
            &format!("{}\n", stages.join("\n")),
        );
    }

    /// A backup of `demo-x` extending the run's manifest whose worker ends
    /// after the rename: its stored outcome is the intent record.
    fn unconfirmed_backup(&self) -> ud_root_proto::BackupReport {
        self.put_db("stub/dpkg-all", "");
        let a = self
            .backup(ID, None, &["demo-new"])
            .backup
            .unwrap()
            .manifest_sha256;
        self.fail_backup(&["manifest-crash", "reconcile-sync"]);
        self.run_to_end(&backup_msg(ID2, Some(&a), &["demo-x"]));
        let b = self.status_outcome(ID2).backup.unwrap();
        assert!(b.unconfirmed);
        std::fs::remove_file(self.p("hook/fail-backup")).unwrap();
        b
    }
}

/// Review P171 note: failures inside the write of `status`'s reconciled
/// answer. A failure of its write, file sync or rename leaves the intent
/// record stored: that call reports it, unconfirmed, and so does a later
/// one that cannot reconcile; the next that can confirms it. A failure of
/// the directory sync after the rename leaves the resolved record stored
/// while that call reports the unconfirmed one it read; the next `status`
/// returns the resolved one, even when it could not reconcile again.
#[test]
fn failures_inside_a_reconciled_answers_write() {
    for stage in ["write", "sync", "rename", "dir-sync"] {
        let r = root_or_skip!();
        let b = r.unconfirmed_backup();
        r.fail_outcome_write(&[stage]);
        let o = r.status_outcome(ID2).backup.unwrap();
        assert!(o.unconfirmed, "{stage}: the call reports what it read");
        std::fs::remove_file(r.p("hook/fail-outcome-write")).unwrap();
        // Stored or not: a status that cannot reconcile tells.
        r.fail_backup(&["reconcile-sync"]);
        let o = r.status_outcome(ID2).backup.unwrap();
        assert_eq!(o.unconfirmed, stage != "dir-sync", "{stage}");
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        let o = r.status_outcome(ID2).backup.unwrap();
        assert_eq!(
            (o.unconfirmed, o.manifest_sha256),
            (false, b.manifest_sha256),
            "{stage}"
        );
    }
}

/// Review P171 note: `cancel` with an outcome that exists but cannot be
/// read fails the call itself (`io`, naming the file), after it stopped
/// the unit; and so does a `cancel` of a request already stopped.
#[test]
fn cancel_with_an_unreadable_outcome_fails_after_stopping() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    let file = format!("/var/lib/update-desk/requests/{ID}.outcome");
    let failed = |a: &Answer| {
        let f = a.refused.as_ref().unwrap_or_else(|| panic!("{a:?}"));
        assert_eq!(
            (f.code, f.detail.as_deref()),
            (Refusal::Io, Some(file.as_str()))
        );
        assert!(a.reply.is_none());
    };
    r.fail_outcome_read("always");
    failed(&r.cancel(ID));
    let stops = || {
        r.calls("systemctl")
            .iter()
            .filter(|(a, _)| a[0] == "stop")
            .count()
    };
    assert_eq!(stops(), 1, "the unit was stopped first");
    failed(&r.cancel(ID));
    assert_eq!(stops(), 1, "a stopped request is not stopped again");
    std::fs::remove_file(r.p("hook/fail-outcome-read")).unwrap();
    assert_eq!(state(&r.status(ID)), State::StoppedAfterStart);
}

/// Review P171 note: the `apt-verify` hook with an outcome it cannot read
/// refuses (`bad_state`) before writing any verdict, apt fails the package
/// step, and dpkg never runs; the step reports it refused and, since the
/// hook never accepted, not changed (review P329-5).
#[test]
fn the_apt_hook_with_an_unreadable_outcome_refuses() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.fail_outcome_read("once");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(!o.changed && o.complete, "{o:?}");
    assert_eq!(o.refused.as_ref().map(|f| f.code), Some(Refusal::AptFailed));
    assert!(!r.dpkg_ran());
    assert_eq!(
        std::fs::read_to_string(r.p("stub/apt/hook.status")).unwrap(),
        format!("{}\n", silent_status(Refusal::BadState))
    );
    assert!(!r.requests().iter().any(|f| f.ends_with(".verify")));
    assert!(!r.p("hook/fail-outcome-read").exists(), "the hook read it");
}

// --- PLAN Task 27 Part D2a: the path kind of `backup` and `restore` ---
//
// `backup path` keeps each path whole in the run's backup: its entries in
// the manifest, each regular file's bytes once per content as
// `<sha256>.file`; `restore path` builds each copy beside its destination
// and swaps it in, keeping what it replaced under that sibling's name
// until `discard-replaced`. The namespace maps only uid 0, so every entry
// is root's; owners other than root are not exercised here.

const RUN_DIR: &str = "/var/lib/update-desk/backup/0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c/run-1";

fn path_backup_msg(id: &str, prev: Option<&str>, paths: &[&str]) -> Message {
    let key = item_key();
    let mut args = vec!["path", key.as_str(), prev.unwrap_or("none")];
    args.extend(paths);
    act_msg(id, "backup", &args)
}

fn path_restore_msg(id: &str, digest: &str) -> Message {
    act_msg(id, "restore", &["path", &item_key(), digest])
}

fn discard_msg(id: &str, digest: &str) -> Message {
    act_msg(id, "discard-replaced", &[&item_key(), digest])
}

/// One entry as the host sees it: its path below the root, type, mode,
/// modification time, and content or target.
type Seen = (String, char, u32, i64, i64, String);

impl Root {
    fn pbackup(&self, id: &str, prev: Option<&str>, paths: &[&str]) -> Outcome {
        outcome(&self.apt_run(&path_backup_msg(id, prev, paths))).clone()
    }

    fn prestore(&self, id: &str, digest: &str) -> Outcome {
        outcome(&self.apt_run(&path_restore_msg(id, digest))).clone()
    }

    fn discard(&self, id: &str, digest: &str) -> Outcome {
        outcome(&self.apt_run(&discard_msg(id, digest))).clone()
    }

    fn dir(&self, inside: &str, mode: u32) {
        std::fs::create_dir_all(self.p(inside)).unwrap();
        set_mode(&self.p(inside), mode);
    }

    fn file(&self, inside: &str, text: &str, mode: u32) {
        std::fs::write(self.p(inside), text).unwrap();
        set_mode(&self.p(inside), mode);
    }

    /// Sets the modification time of `inside` (not followed).
    fn mtime(&self, inside: &str, secs: i64, nsec: i64) {
        let t = rustix::fs::Timestamps {
            last_access: rustix::fs::Timespec {
                tv_sec: secs,
                tv_nsec: nsec,
            },
            last_modification: rustix::fs::Timespec {
                tv_sec: secs,
                tv_nsec: nsec,
            },
        };
        rustix::fs::utimensat(
            rustix::fs::CWD,
            self.p(inside),
            &t,
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .unwrap();
    }

    /// What `inside` holds, as the host sees it, sorted; empty if absent.
    fn seen(&self, inside: &str) -> Vec<Seen> {
        use std::os::unix::fs::MetadataExt;
        let mut out = Vec::new();
        let mut todo = vec![inside.to_owned()];
        while let Some(at) = todo.pop() {
            let p = self.p(&at);
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = m.file_type();
            let (kind, what) = if ft.is_symlink() {
                ('l', std::fs::read_link(&p).unwrap().display().to_string())
            } else if ft.is_dir() {
                for e in std::fs::read_dir(&p).unwrap() {
                    let name = e.unwrap().file_name().into_string().unwrap();
                    todo.push(format!("{at}/{name}"));
                }
                ('d', String::new())
            } else {
                ('f', std::fs::read_to_string(&p).unwrap_or_default())
            };
            let mode = if ft.is_symlink() {
                0
            } else {
                m.mode() & 0o7777
            };
            out.push((at, kind, mode, m.mtime(), m.mtime_nsec(), what));
        }
        out.sort();
        out
    }

    fn manifest_value(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.p(&format!("{RUN_DIR}/manifest.json"))).unwrap())
            .unwrap()
    }

    /// The run's stored path contents (`<sha256>.file`).
    fn stored_files(&self) -> Vec<String> {
        self.names(RUN_DIR)
            .into_iter()
            .filter(|n| n.ends_with(".file"))
            .collect()
    }

    /// The paths of the fixture, as they are before the run:
    /// - `/opt/demo`, a tree: `bin/demo` (0755), `lib/` (0750) with two
    ///   files of one content (0640, 0644), `link` (to `bin/demo`),
    ///   `dangling` (to `../nowhere`), `sub/empty/` (0700), times set;
    /// - `/opt/demo.conf` (0600) and `/opt/gone` (0644), files;
    /// - `/opt/demo-link`, a link;
    /// - `/srv/new`, absent.
    fn path_fixture(&self) {
        for d in ["/opt", "/srv", "/opt/demo", "/opt/demo/bin"] {
            self.dir(d, 0o755);
        }
        self.dir("/opt/demo/lib", 0o750);
        self.dir("/opt/demo/sub", 0o755);
        self.dir("/opt/demo/sub/empty", 0o700);
        self.file("/opt/demo/bin/demo", "v1", 0o4755);
        self.file("/opt/demo/lib/a.txt", "same", 0o640);
        self.file("/opt/demo/lib/b.txt", "same", 0o644);
        std::os::unix::fs::symlink("bin/demo", self.p("/opt/demo/link")).unwrap();
        std::os::unix::fs::symlink("../nowhere", self.p("/opt/demo/dangling")).unwrap();
        self.file("/opt/demo.conf", "conf v1", 0o600);
        self.file("/opt/gone", "gone v1", 0o644);
        std::os::unix::fs::symlink("/opt/demo/bin/demo", self.p("/opt/demo-link")).unwrap();
        for (i, p) in [
            "/opt/demo/bin/demo",
            "/opt/demo/lib/a.txt",
            "/opt/demo/link",
            "/opt/demo/sub/empty",
            "/opt/demo/sub",
            "/opt/demo/bin",
            "/opt/demo/lib",
            "/opt/demo",
            "/opt/demo.conf",
            "/opt/demo-link",
        ]
        .iter()
        .enumerate()
        {
            self.mtime(p, 1_700_000_000 + i as i64, 123_456_789);
        }
    }

    /// What the run then does to them: a file changed, one added, one
    /// removed, a mode changed; `/opt/demo.conf` made a directory;
    /// `/opt/demo-link` pointed elsewhere; `/opt/gone` removed; `/srv/new`
    /// made.
    fn path_update(&self) {
        self.file("/opt/demo/bin/demo", "v2", 0o755);
        self.file("/opt/demo/new-file", "added", 0o644);
        std::fs::remove_file(self.p("/opt/demo/lib/b.txt")).unwrap();
        set_mode(&self.p("/opt/demo/lib"), 0o755);
        std::fs::remove_file(self.p("/opt/demo.conf")).unwrap();
        self.dir("/opt/demo.conf", 0o755);
        self.file("/opt/demo.conf/x", "x", 0o644);
        std::fs::remove_file(self.p("/opt/demo-link")).unwrap();
        std::os::unix::fs::symlink("elsewhere", self.p("/opt/demo-link")).unwrap();
        std::fs::remove_file(self.p("/opt/gone")).unwrap();
        self.dir("/srv/new", 0o755);
        self.file("/srv/new/f", "new", 0o644);
    }
}

const FIXTURE_PATHS: [&str; 5] = [
    "/opt/demo",
    "/opt/demo-link",
    "/opt/demo.conf",
    "/opt/gone",
    "/srv/new",
];

/// `backup path` keeps each entry type: a directory tree (files with their
/// mode, setuid kept, and time; one content stored once; links as their
/// target text, a dangling one too; an empty directory), a file, a link,
/// and a path absent before the run. The report gives each path's kind,
/// entries and bytes; the manifest is the bytes its SHA-256 names; the
/// stored files are root's alone. A second backup adds to it; a path
/// already covered, or within one, is left as it is; one holding a covered
/// path is refused.
#[test]
fn path_backup_keeps_each_entry_type() {
    use ud_root_proto::PathKind;
    let r = root_or_skip!();
    r.path_fixture();
    let o = r.pbackup(ID, None, &["/opt/demo", "/srv/new"]);
    let b = o.backup.clone().unwrap_or_else(|| panic!("{o:?}"));
    assert!(!b.unconfirmed && b.packages.is_empty());
    let kinds: Vec<_> = b
        .paths
        .iter()
        .map(|p| (p.path.as_str(), p.kind, p.entries, p.size))
        .collect();
    assert_eq!(
        kinds,
        [
            ("/opt/demo", Some(PathKind::Directory), 10, 10),
            ("/srv/new", None, 0, 0)
        ]
    );
    assert_eq!(r.manifest_sha("run-1"), b.manifest_sha256);
    let m = r.manifest_value();
    let entries = m["paths"][0]["entries"].as_array().unwrap();
    let by_rel = |rel: &str| {
        entries
            .iter()
            .find(|e| e["rel"] == rel)
            .unwrap_or_else(|| panic!("{rel}: {entries:?}"))
            .clone()
    };
    let rels: Vec<&str> = entries.iter().map(|e| e["rel"].as_str().unwrap()).collect();
    assert_eq!(
        rels,
        [
            "",
            "bin",
            "bin/demo",
            "dangling",
            "lib",
            "lib/a.txt",
            "lib/b.txt",
            "link",
            "sub",
            "sub/empty"
        ]
    );
    let demo = by_rel("bin/demo");
    assert_eq!(
        (
            demo["kind"].as_str(),
            demo["mode"].as_u64(),
            demo["size"].as_u64(),
            demo["mtime"].as_i64(),
            demo["mtime_nsec"].as_u64()
        ),
        (
            Some("file"),
            Some(0o4755),
            Some(2),
            Some(1_700_000_000),
            Some(123_456_789)
        )
    );
    assert_eq!(by_rel("lib")["mode"].as_u64(), Some(0o750));
    assert_eq!(by_rel("link")["target"].as_str(), Some("bin/demo"));
    assert_eq!(by_rel("dangling")["target"].as_str(), Some("../nowhere"));
    assert_eq!(by_rel("sub/empty")["kind"].as_str(), Some("directory"));
    assert_eq!(by_rel("lib/a.txt")["sha256"], by_rel("lib/b.txt")["sha256"]);
    assert_eq!(m["paths"][1], serde_json::json!({"path": "/srv/new"}));
    // One stored file per content, root's alone.
    let stored = r.stored_files();
    assert_eq!(stored.len(), 2, "{stored:?}");
    for f in &stored {
        assert_eq!(r.mode_of(&format!("{RUN_DIR}/{f}")), 0o600);
        let sha = f.strip_suffix(".file").unwrap();
        assert_eq!(sha256_of(&r.p(&format!("{RUN_DIR}/{f}"))), sha);
    }
    assert_eq!(r.mode_of(RUN_DIR), 0o700);
    // Adding a file and a link; a covered path, and one within it, left
    // as they are.
    let o = r.pbackup(
        ID2,
        Some(&b.manifest_sha256),
        &[
            "/opt/demo.conf",
            "/opt/demo-link",
            "/opt/demo/bin",
            "/srv/new",
        ],
    );
    let b2 = o.backup.clone().unwrap_or_else(|| panic!("{o:?}"));
    let kinds: Vec<_> = b2
        .paths
        .iter()
        .map(|p| (p.path.as_str(), p.kind, p.entries))
        .collect();
    assert_eq!(
        kinds,
        [
            ("/opt/demo", Some(PathKind::Directory), 10),
            ("/opt/demo-link", Some(PathKind::Symlink), 1),
            ("/opt/demo.conf", Some(PathKind::File), 1),
            ("/srv/new", None, 0)
        ]
    );
    assert_eq!(b2.paths[0], b.paths[0], "kept as it was");
    assert!(r.out_text(ID2).contains("/opt/demo/bin is covered already"));
    // A path holding a covered one; a manifest the desk did not name.
    let o = r.pbackup(ID3, Some(&b2.manifest_sha256), &["/opt"]);
    assert_eq!(
        o.refused.map(|f| (f.code, f.detail)),
        Some((Refusal::PathRefused, Some("/opt".to_owned())))
    );
    let o = r.pbackup(ID4, Some(&b.manifest_sha256), &["/opt/gone"]);
    assert_eq!(o.refused.map(|f| f.code), Some(Refusal::ManifestChanged));
    assert_eq!(r.manifest_sha("run-1"), b2.manifest_sha256);
}

/// The paths' backup shares the run's manifest with its packages: one
/// digest chain, an apt-only manifest keeping Part D1's bytes, and the
/// store's eviction still reading it.
#[test]
fn packages_and_paths_share_one_manifest() {
    let r = root_or_skip!();
    r.path_fixture();
    r.put_db("stub/dpkg-all", "");
    let a = r.backup(ID, None, &["demo-new"]).backup.unwrap();
    let text = std::fs::read_to_string(r.p(&format!("{RUN_DIR}/manifest.json"))).unwrap();
    assert!(!text.contains("paths"), "{text}");
    let b = r
        .pbackup(ID2, Some(&a.manifest_sha256), &["/opt/gone"])
        .backup
        .unwrap();
    assert_eq!(b.packages, a.packages);
    assert_eq!(b.paths.len(), 1);
    let c = r
        .backup(ID3, Some(&b.manifest_sha256), &["demo-x"])
        .backup
        .unwrap();
    assert_eq!((c.paths.clone(), c.packages.len()), (b.paths.clone(), 2));
    assert_eq!(r.stored_files().len(), 1, "a later backup cleans none away");
    // The apt restore reads it, and has nothing to do.
    let o = r.restore(ID4, &c.manifest_sha256);
    assert!(o.refused.is_none() && o.effect_set == Some(vec![]), "{o:?}");
}

/// Refused paths, named or found while walking, and entries that cannot
/// be kept and restored exactly: nothing is kept, no run directory is
/// left.
#[test]
fn path_backup_refusals_change_nothing() {
    let r = root_or_skip!();
    r.path_fixture();
    r.dir("/etc/ssh", 0o755);
    r.dir("/opt/app/.ssh", 0o700);
    r.file("/opt/app/.ssh/authorized_keys", "k", 0o600);
    r.dir("/opt/hl", 0o755);
    r.file("/opt/hl/a", "a", 0o644);
    std::fs::hard_link(r.p("/opt/hl/a"), r.p("/opt/hl/b")).unwrap();
    r.dir("/opt/fifo", 0o755);
    assert!(
        Command::new("mkfifo")
            .arg(r.p("/opt/fifo/p"))
            .status()
            .unwrap()
            .success()
    );
    r.dir("/opt/sock", 0o755);
    let _sock = scratch::bind_socket(&r.p("/opt/sock/s"));
    r.dir("/opt/real/app", 0o755);
    std::os::unix::fs::symlink("real", r.p("/opt/via")).unwrap();
    r.dir("/opt/gw/app", 0o755);
    set_mode(&r.p("/opt/gw"), 0o775);
    let mut n = 0u32;
    for (path, code, detail) in [
        ("/etc/ssh", Refusal::PathRefused, "/etc/ssh"),
        ("/etc", Refusal::PathRefused, "/etc"),
        ("/root", Refusal::PathRefused, "/root"),
        (
            "/var/lib/update-desk/requests",
            Refusal::PathRefused,
            "/var/lib/update-desk/requests",
        ),
        (
            "/etc/update-desk/request-key",
            Refusal::PathRefused,
            "/etc/update-desk/request-key",
        ),
        ("/proc/self", Refusal::PathRefused, "/proc/self"),
        ("/dev", Refusal::PathRefused, "/dev"),
        ("/run/demo", Refusal::PathRefused, "/run/demo"),
        ("/usr", Refusal::PathRefused, "/usr"),
        ("/opt/app", Refusal::PathRefused, "/opt/app/.ssh"),
        ("/opt/hl", Refusal::EntryUnsupported, "/opt/hl/a"),
        ("/opt/fifo", Refusal::EntryUnsupported, "/opt/fifo/p"),
        ("/opt/sock", Refusal::EntryUnsupported, "/opt/sock/s"),
        ("/opt/via/app", Refusal::PathParentUnusable, "/opt/via"),
        ("/opt/gw/app", Refusal::PathParentUnusable, "/opt/gw"),
    ] {
        n += 1;
        let o = r.pbackup(&nth_id(n), None, &["/opt/demo", path]);
        assert!(o.backup.is_none(), "{path}: {o:?}");
        assert_eq!(
            o.refused.map(|f| (f.code, f.detail)),
            Some((code, Some(detail.to_owned()))),
            "{path}"
        );
        assert!(!r.p(RUN_DIR).exists(), "{path}: no run directory");
    }
    // Extending a manifest: it stays as it was, with its stored files.
    let first = r
        .pbackup(&nth_id(100), None, &["/opt/demo"])
        .backup
        .unwrap();
    let files = r.stored_files();
    let o = r.pbackup(
        &nth_id(101),
        Some(&first.manifest_sha256),
        &["/opt/gone", "/opt/hl"],
    );
    assert_eq!(o.refused.map(|f| f.code), Some(Refusal::EntryUnsupported));
    assert_eq!(r.manifest_sha("run-1"), first.manifest_sha256);
    assert_eq!(r.stored_files(), files);
}

/// `restore path` replaces each path whole (*Replacing a path*): the copy
/// built beside it, swapped in with `RENAME_EXCHANGE`, the replaced entry
/// kept under the sibling's name, `<name>.ud-restore-<run>` (one rename per
/// path, review P173). Files the run added disappear, one
/// it removed comes back, a changed type is undone, a link points where it
/// did, a path absent before the run is moved aside; modes and times are
/// as they were. A second restore finds every path restored and changes
/// nothing; `discard-replaced` then removes what was set aside, and only
/// that.
#[test]
fn path_restore_replaces_whole_entries() {
    let r = root_or_skip!();
    r.path_fixture();
    let before: Vec<Vec<Seen>> = FIXTURE_PATHS.iter().map(|p| r.seen(p)).collect();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    let updated: Vec<Vec<Seen>> = FIXTURE_PATHS.iter().map(|p| r.seen(p)).collect();
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(strings(&FIXTURE_PATHS)));
    assert!(o.effect_set.is_none());
    for (i, p) in FIXTURE_PATHS.iter().enumerate() {
        assert_eq!(r.seen(p), before[i], "{p}");
    }
    // What was replaced is kept beside it, as the run left it.
    for (i, p) in FIXTURE_PATHS.iter().enumerate() {
        let aside = format!("{p}.ud-restore-run-1");
        let kept: Vec<Seen> = r
            .seen(&aside)
            .into_iter()
            .map(|mut s| {
                s.0 = s.0.replacen(&aside, p, 1);
                s
            })
            .collect();
        if *p == "/opt/gone" {
            assert!(kept.is_empty(), "nothing was there");
        } else {
            assert_eq!(kept, updated[i], "{p}");
        }
    }
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-probe-")));
    let rec: Value =
        serde_json::from_slice(&std::fs::read(r.p(&format!("{RUN_DIR}/restore.json"))).unwrap())
            .unwrap();
    let siblings = rec["siblings"].as_array().unwrap();
    assert_eq!(siblings.len(), 4);
    assert!(siblings.iter().all(|x| x["role"] == "aside"), "{rec}");
    assert!(rec.get("pending").is_none());
    // Again: every path reads as restored, nothing changes.
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(!o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(vec![]));
    // The item ends: what was set aside goes.
    let o = r.discard(ID4, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.paths,
        Some(strings(&[
            "/opt/demo",
            "/opt/demo-link",
            "/opt/demo.conf",
            "/srv/new"
        ]))
    );
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    assert!(!r.names("/srv").iter().any(|n| n.contains(".ud-")));
    for (i, p) in FIXTURE_PATHS.iter().enumerate() {
        assert_eq!(r.seen(p), before[i], "{p}");
    }
    let o = r.discard(&nth_id(9), &b.manifest_sha256);
    assert!(!o.changed && o.paths == Some(vec![]), "{o:?}");
}

/// Review P173: one rename per path, and a crash just after it, before
/// its parent is synced and its record updated: the run's next restore
/// reconciles the journalled step with what is there (no rename: the
/// record follows the namespace), reports the path, and puts back the
/// rest. For an exchange, a put and a removal.
#[test]
fn a_crash_after_a_rename_is_reconciled() {
    for only in [None, Some("/opt/gone"), Some("/srv/new")] {
        let r = root_or_skip!();
        r.path_fixture();
        let paths: Vec<&str> = only.map_or(FIXTURE_PATHS.to_vec(), |p| vec![p]);
        let before: Vec<Vec<Seen>> = paths.iter().map(|p| r.seen(p)).collect();
        let b = r.pbackup(ID, None, &paths).backup.unwrap();
        r.path_update();
        let updated = r.seen(paths[0]);
        r.fail_backup(&["restore-rename-crash"]);
        r.run_to_end(&path_restore_msg(ID2, &b.manifest_sha256));
        let o = r.status_outcome(ID2);
        assert!(o.changed && !o.complete, "{only:?}: {o:?}");
        // The rename journalled is the first path's, not yet uncertain.
        let pending = r.restore_record()["pending"].clone();
        assert_eq!(pending["path"], paths[0], "{only:?}: {pending}");
        assert!(pending.get("uncertain").is_none(), "{only:?}: {pending}");
        r.clear_hooks();
        let o = r.prestore(ID3, &b.manifest_sha256);
        assert!(o.changed && o.refused.is_none(), "{only:?}: {o:?}");
        assert_eq!(o.paths, Some(strings(&paths)), "{only:?}");
        assert!(r.out_text(ID3).contains("reconciling the journalled"));
        for (i, p) in paths.iter().enumerate() {
            assert_eq!(r.seen(p), before[i], "{only:?}: {p}");
        }
        let aside = format!("{}.ud-restore-run-1", paths[0]);
        let kept: Vec<Seen> = r
            .seen(&aside)
            .into_iter()
            .map(|mut s| {
                s.0 = s.0.replacen(&aside, paths[0], 1);
                s
            })
            .collect();
        if only == Some("/opt/gone") {
            assert!(kept.is_empty(), "a put sets nothing aside");
        } else {
            assert_eq!(kept, updated, "{only:?}");
        }
        assert!(r.restore_record().get("pending").is_none());
        let o = r.discard(ID4, &b.manifest_sha256);
        assert!(o.refused.is_none(), "{only:?}: {o:?}");
        assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    }
}

/// A restore refuses before anything changes: a stored file that is not
/// its content, a destination's parent that is now a link, an entry of the
/// replaced name it did not set aside, a manifest the desk did not name;
/// and a path restored earlier but changed since.
#[test]
fn path_restore_refusals_before_anything_changes() {
    let setup = || -> Option<(Root, String)> {
        let r = Root::new(mech()?);
        r.path_fixture();
        let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
        r.path_update();
        Some((r, b.manifest_sha256))
    };
    if mech().is_none() {
        let _ = root_or_skip!();
        return;
    }
    let unchanged = |r: &Root, o: &Outcome, code: Refusal, detail: &str| {
        assert!(!o.changed, "{o:?}");
        assert_eq!(o.paths, Some(vec![]));
        assert_eq!(
            o.refused.as_ref().map(|f| (f.code, f.detail.clone())),
            Some((code, Some(detail.to_owned())))
        );
        assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    };
    // A stored file corrupted.
    let (r, digest) = setup().unwrap();
    let blob = format!("{RUN_DIR}/{}", r.stored_files()[0]);
    std::fs::write(r.p(&blob), "other").unwrap();
    let updated = r.seen("/opt/demo");
    let o = r.prestore(ID2, &digest);
    unchanged(&r, &o, Refusal::BackupUnusable, &blob);
    assert_eq!(r.seen("/opt/demo"), updated);
    // A parent that is now a link.
    let (r, digest) = setup().unwrap();
    std::fs::rename(r.p("/srv"), r.p("/srv-real")).unwrap();
    std::os::unix::fs::symlink("srv-real", r.p("/srv")).unwrap();
    let o = r.prestore(ID2, &digest);
    unchanged(&r, &o, Refusal::PathParentUnusable, "/srv");
    // An entry at a sibling's name that the record does not account for.
    let (r, digest) = setup().unwrap();
    r.file("/opt/demo-link.ud-restore-run-1", "not ours", 0o644);
    let o = r.prestore(ID2, &digest);
    assert_eq!(
        o.refused.map(|f| (f.code, f.detail)),
        Some((
            Refusal::StagingEntry,
            Some("/opt/demo-link.ud-restore-run-1".to_owned())
        ))
    );
    assert!(!o.changed);
    assert_eq!(
        r.names("/opt")
            .into_iter()
            .filter(|n| n.contains(".ud-"))
            .collect::<Vec<_>>(),
        ["demo-link.ud-restore-run-1"]
    );
    // Another manifest.
    let (r, _) = setup().unwrap();
    let o = r.prestore(ID2, &"ab".repeat(32));
    assert_eq!(o.refused.map(|f| f.code), Some(Refusal::ManifestChanged));
    // Restored, then changed: a second restore will not displace it.
    let (r, digest) = setup().unwrap();
    assert!(r.prestore(ID2, &digest).changed);
    r.file("/opt/demo/bin/demo", "v3", 0o755);
    let o = r.prestore(ID3, &digest);
    assert_eq!(
        o.refused.map(|f| (f.code, f.detail)),
        Some((
            Refusal::ReplacedEntry,
            Some("/opt/demo.ud-restore-run-1".to_owned())
        ))
    );
    assert!(!o.changed);
}

/// `discard-replaced` removes only what the run's restore set aside: an
/// entry of that name it did not (another file put there since) refuses
/// the request before anything is removed, and is left.
#[test]
fn discard_removes_only_what_the_restore_set_aside() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    assert!(r.prestore(ID2, &b.manifest_sha256).changed);
    std::fs::rename(
        r.p("/opt/demo.conf.ud-restore-run-1"),
        r.p("/opt/elsewhere"),
    )
    .unwrap();
    r.file("/opt/demo.conf.ud-restore-run-1", "not ours", 0o644);
    let o = r.discard(ID3, &b.manifest_sha256);
    assert!(!o.changed, "{o:?}");
    assert_eq!(
        o.refused.map(|f| (f.code, f.detail)),
        Some((
            Refusal::ReplacedEntry,
            Some("/opt/demo.conf.ud-restore-run-1".to_owned())
        ))
    );
    for p in ["/opt/demo", "/opt/demo-link", "/opt/demo.conf", "/srv/new"] {
        assert!(r.p(&format!("{p}.ud-restore-run-1")).exists(), "{p}");
    }
}

/// Durability (as Part D1's): every stored file is synced before its
/// rename and the run directory before the manifest, and a failed sync
/// refuses the backup with nothing kept; a restore's copies are synced
/// before anything is replaced (a failure leaves the destinations and no
/// copy), its journal before each rename (a failure changes nothing), and
/// each parent after its rename (a failure stops it, changed, and the next
/// restore reconciles and finishes).
#[test]
fn path_durability_faults() {
    for stage in ["path-file-sync", "path-dir-sync"] {
        let r = root_or_skip!();
        r.path_fixture();
        r.fail_backup(&[stage]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io), "{stage}");
        assert!(!r.p(RUN_DIR).exists(), "{stage}");
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        let first = r.pbackup(ID2, None, &["/opt/gone"]).backup.unwrap();
        r.fail_backup(&[stage]);
        let o = r.pbackup(ID3, Some(&first.manifest_sha256), &["/opt/demo"]);
        assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io), "{stage}");
        assert_eq!(r.manifest_sha("run-1"), first.manifest_sha256, "{stage}");
        assert_eq!(r.stored_files().len(), 1, "{stage}");
    }
    for stage in ["restore-file-sync", "restore-record"] {
        let r = root_or_skip!();
        r.path_fixture();
        let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
        r.path_update();
        let updated: Vec<Vec<Seen>> = FIXTURE_PATHS.iter().map(|p| r.seen(p)).collect();
        r.fail_backup(&[stage]);
        let o = r.prestore(ID2, &b.manifest_sha256);
        assert!(!o.changed, "{stage}: {o:?}");
        assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io), "{stage}");
        for (i, p) in FIXTURE_PATHS.iter().enumerate() {
            assert_eq!(r.seen(p), updated[i], "{stage}: {p}");
        }
        assert!(
            !r.names("/opt").iter().any(|n| n.contains(".ud-")),
            "{stage}"
        );
    }
    // The journal's directory sync failing after its rename: the entry is
    // on disk, its step abandoned; the next restore finds it not done (the
    // destination untouched), removes the copy the record names, and
    // restores. For an exchange and for a put.
    for only in [None, Some("/opt/gone")] {
        let r = root_or_skip!();
        r.path_fixture();
        let paths: Vec<&str> = only.map_or(FIXTURE_PATHS.to_vec(), |p| vec![p]);
        let before: Vec<Vec<Seen>> = paths.iter().map(|p| r.seen(p)).collect();
        let b = r.pbackup(ID, None, &paths).backup.unwrap();
        r.path_update();
        // The copy's removal cannot be recorded either (its retiring write
        // fails), so the copy stays, named by the record, and the journal
        // entry stays for the next reconcile.
        r.fail_backup(&["restore-record-sync journal", "restore-record retire"]);
        let o = r.prestore(ID2, &b.manifest_sha256);
        assert!(!o.changed, "{only:?}: {o:?}");
        assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io));
        let (_, name) = paths[0].rsplit_once('/').unwrap();
        assert!(
            r.names("/opt")
                .contains(&format!("{name}.ud-restore-run-1")),
            "{only:?}"
        );
        let rec: Value = serde_json::from_slice(
            &std::fs::read(r.p(&format!("{RUN_DIR}/restore.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(rec["pending"]["path"], paths[0], "{only:?}");
        std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
        let o = r.prestore(ID3, &b.manifest_sha256);
        assert!(o.changed && o.refused.is_none(), "{only:?}: {o:?}");
        for (i, p) in paths.iter().enumerate() {
            assert_eq!(r.seen(p), before[i], "{only:?}: {p}");
        }
    }
    let r = root_or_skip!();
    r.path_fixture();
    let before: Vec<Vec<Seen>> = FIXTURE_PATHS.iter().map(|p| r.seen(p)).collect();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    // The parent's sync after the rename (since review P174-C1, the copies'
    // parents are synced before their inodes are recorded too).
    r.fail_backup(&["restore-parent-sync rename"]);
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(o.changed && o.complete, "{o:?}");
    assert_eq!(o.refused.map(|f| f.code), Some(Refusal::Io));
    assert_eq!(o.paths, Some(strings(&["/opt/demo"])));
    std::fs::remove_file(r.p("hook/fail-backup")).unwrap();
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.paths,
        Some(strings(&FIXTURE_PATHS)),
        "the reconciled one too"
    );
    for (i, p) in FIXTURE_PATHS.iter().enumerate() {
        assert_eq!(r.seen(p), before[i], "{p}");
    }
}

/// The path verbs take the backup lock without waiting, as the apt kind
/// does: held, each is `apt_locked`, naming it, and nothing changes.
#[test]
fn path_verbs_take_the_backup_lock() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    let updated = r.seen("/opt/demo");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r.p(BACKUP_LOCK))
        .unwrap();
    held.lock().unwrap();
    for (n, m) in [
        (
            ID2,
            path_backup_msg(ID2, Some(&b.manifest_sha256), &["/opt/x"]),
        ),
        (ID3, path_restore_msg(ID3, &b.manifest_sha256)),
        (ID4, discard_msg(ID4, &b.manifest_sha256)),
    ] {
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(
            o.refused.map(|f| (f.code, f.detail)),
            Some((Refusal::AptLocked, Some(BACKUP_LOCK.to_owned()))),
            "{n}"
        );
        assert!(!o.changed);
    }
    drop(held);
    assert_eq!(r.seen("/opt/demo"), updated);
    assert_eq!(r.manifest_sha("run-1"), b.manifest_sha256);
}

/// Extended attributes, POSIX ACLs (an access ACL naming a user, and a
/// default ACL on a directory) included, are kept and put back exactly:
/// one the run added is removed, one it removed comes back. Where the file
/// system here takes no `user.*` attribute or no ACL (`ENOTSUP`), that
/// part is reported skipped; where it takes neither, the test fails unless
/// the extended-attribute skip variable (`skip::XATTR`) is exactly `1`.
#[test]
fn path_backup_keeps_xattrs_and_acls() {
    use rustix::fs::{XattrFlags, getxattr, listxattr, removexattr, setxattr};
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    r.dir("/opt/x", 0o755);
    r.file("/opt/x/f", "f", 0o640);
    let user_ok = skip::supported(
        "setting a user.* attribute",
        setxattr(r.p("/opt/x/f"), "user.probe", b"1", XattrFlags::empty()),
    );
    // An ACL: version 2; the owner rw-, the test's own user r-- (uid 0
    // inside), the group r--, the mask r--, others ---.
    let uid = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(r.p("/opt/x/f")).unwrap().uid()
    };
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in [
        (0x01u16, 6u16, u32::MAX),
        (0x02, 4, uid),
        (0x04, 4, u32::MAX),
        (0x10, 4, u32::MAX),
        (0x20, 0, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(perm.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    let acl_ok = skip::supported(
        "setting an access ACL",
        setxattr(
            r.p("/opt/x/f"),
            "system.posix_acl_access",
            &acl,
            XattrFlags::empty(),
        ),
    ) && skip::supported(
        "setting a default ACL",
        setxattr(
            r.p("/opt/x"),
            "system.posix_acl_default",
            &acl,
            XattrFlags::empty(),
        ),
    );
    if !user_ok && !acl_ok {
        // Nothing the test is about would run: a whole test (P280-C1).
        skip::or_fail(
            skip::XATTR,
            "the whole test",
            "this file system takes neither user.* attributes nor POSIX ACLs",
        );
        return;
    }
    if user_ok {
        removexattr(r.p("/opt/x/f"), "user.probe").unwrap();
        setxattr(r.p("/opt/x/f"), "user.demo", b"v\0bin", XattrFlags::empty()).unwrap();
        setxattr(r.p("/opt/x"), "user.dir", b"d", XattrFlags::empty()).unwrap();
    } else {
        skip::report(
            "the user.* attribute cases",
            "this file system takes no user.* attribute",
        );
    }
    if !acl_ok {
        skip::report("the POSIX ACL cases", "this file system takes no POSIX ACL");
    }
    let attrs = |inside: &str| -> Vec<(String, Vec<u8>)> {
        let mut names = vec![0u8; 4096];
        let n = listxattr(r.p(inside), &mut names[..]).unwrap();
        let mut out: Vec<(String, Vec<u8>)> = names[..n]
            .split(|b| *b == 0)
            .filter(|n| !n.is_empty())
            .map(|n| {
                let name = String::from_utf8(n.to_vec()).unwrap();
                let mut v = vec![0u8; 4096];
                let k = getxattr(r.p(inside), name.as_str(), &mut v[..]).unwrap();
                (name, v[..k].to_vec())
            })
            .collect();
        out.sort();
        out
    };
    let before = (attrs("/opt/x"), attrs("/opt/x/f"), r.seen("/opt/x"));
    let b = r.pbackup(ID, None, &["/opt/x"]).backup.unwrap();
    let m = r.manifest_value();
    let names = |e: &Value| -> Vec<String> {
        e["xattrs"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| x["name"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let file = &m["paths"][0]["entries"][1];
    let mut want: Vec<String> = Vec::new();
    if acl_ok {
        want.push("system.posix_acl_access".into());
    }
    if user_ok {
        want.push("user.demo".into());
    }
    assert_eq!(names(file), want);
    if user_ok {
        let x = file["xattrs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == "user.demo")
            .unwrap();
        assert_eq!(x["value"], hex(b"v\0bin"));
    }
    // The run changes them.
    if user_ok {
        removexattr(r.p("/opt/x/f"), "user.demo").unwrap();
        setxattr(r.p("/opt/x/f"), "user.added", b"a", XattrFlags::empty()).unwrap();
    }
    if acl_ok {
        removexattr(r.p("/opt/x"), "system.posix_acl_default").unwrap();
    }
    r.file("/opt/x/f", "changed", 0o640);
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        (attrs("/opt/x"), attrs("/opt/x/f"), r.seen("/opt/x")),
        before
    );
}

// --- review P172 ---

impl Root {
    /// Path events, `<event> <path>` (`/hook/path-event`).
    fn path_event(&self, lines: &[&str]) {
        self.put("hook/path-event", &format!("{}\n", lines.join("\n")));
    }

    /// Lowered bounds, `<name> <value>` (`/hook/path-limits`).
    fn path_limits(&self, lines: &[&str]) {
        self.put("hook/path-limits", &format!("{}\n", lines.join("\n")));
    }

    /// The run's restore record.
    fn restore_record(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.p(&format!("{RUN_DIR}/restore.json"))).unwrap())
            .unwrap()
    }

    fn clear_hooks(&self) {
        for h in ["fail-backup", "path-event", "path-limits"] {
            let _ = std::fs::remove_file(self.p(&format!("hook/{h}")));
        }
    }
}

/// Review P329's ruling (b): a view that moved after the walk is refused
/// (`unit_view_stale`) for the attempt, recorded in `retries`, and the
/// action judged again from the walk on the new view. The first attempt's
/// refusal, and how the request ended.
fn rechecked(o: &Outcome) -> (Option<Refusal>, usize, Option<Refusal>) {
    (
        o.retries.first().map(|r| r.code),
        o.retries.len(),
        o.refused.as_ref().map(|f| f.code),
    )
}

fn refused_with(o: &Outcome) -> (Refusal, Option<String>) {
    let f = o
        .refused
        .as_ref()
        .unwrap_or_else(|| panic!("not refused: {o:?}"));
    (f.code, f.detail.clone())
}

/// Review P172-C1: a copy's name holding something the run's restore
/// record does not name as its copy, by inode, refuses the restore
/// (`staging_entry`) and stays; paths whose names (themselves, their
/// copies', their replaced entries') collide are refused at backup and at
/// restore (`path_refused`).
#[test]
fn restore_refuses_unowned_copies_and_colliding_paths() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    let updated = r.seen("/opt/demo");
    r.file("/opt/demo.ud-restore-run-1", "not ours", 0o644);
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(!o.changed, "{o:?}");
    assert_eq!(
        refused_with(&o),
        (
            Refusal::StagingEntry,
            Some("/opt/demo.ud-restore-run-1".to_owned())
        )
    );
    assert_eq!(
        std::fs::read_to_string(r.p("/opt/demo.ud-restore-run-1")).unwrap(),
        "not ours"
    );
    assert_eq!(r.seen("/opt/demo"), updated);
    // Colliding paths, at backup: in one request, and extending.
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    r.dir("/opt/app", 0o755);
    let o = r.pbackup(ID, None, &["/opt/app", "/opt/app.ud-restore-run-1"]);
    assert_eq!(
        refused_with(&o),
        (
            Refusal::PathRefused,
            Some("/opt/app.ud-restore-run-1".to_owned())
        )
    );
    let a = r.pbackup(ID2, None, &["/opt/app"]).backup.unwrap();
    let o = r.pbackup(
        ID3,
        Some(&a.manifest_sha256),
        &["/opt/app.ud-restore-run-1/x"],
    );
    assert_eq!(
        refused_with(&o),
        (
            Refusal::PathRefused,
            Some("/opt/app.ud-restore-run-1/x".to_owned())
        )
    );
    // And at restore and discard, for a manifest that names them.
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    let text = kept_manifest("run-1", &[], &[]).replacen(
        r#""config_files":[]}"#,
        r#""config_files":[],"paths":[{"path":"/opt/app"},{"path":"/opt/app.ud-restore-run-1"}]}"#,
        1,
    );
    r.manifest_at(KEY_HEX, "run-1", &text);
    let digest = r.manifest_sha("run-1");
    for o in [r.prestore(ID, &digest), r.discard(ID2, &digest)] {
        assert!(!o.changed, "{o:?}");
        assert_eq!(
            refused_with(&o),
            (
                Refusal::PathRefused,
                Some("/opt/app.ud-restore-run-1".to_owned())
            )
        );
    }
}

/// Review P172-C2: a rename done but its parent not yet synced (the worker
/// ended there): the journal stays. A reconcile whose own sync fails keeps
/// it too, yet reports the path; the next one syncs the parent and only
/// then clears it.
#[test]
fn recovery_syncs_the_parent_before_clearing_its_journal() {
    let r = root_or_skip!();
    r.path_fixture();
    let before = r.seen("/opt/demo");
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    r.fail_backup(&["restore-rename-crash"]);
    r.run_to_end(&path_restore_msg(ID2, &b.manifest_sha256));
    assert_eq!(r.seen("/opt/demo"), before, "exchanged");
    assert_eq!(r.restore_record()["pending"]["how"], "exchange");
    r.fail_backup(&["restore-parent-sync reconcile"]);
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert_eq!(refused_with(&o).0, Refusal::Io, "{o:?}");
    assert_eq!(o.paths, Some(strings(&["/opt/demo"])));
    assert_eq!(r.restore_record()["pending"]["how"], "exchange", "kept");
    r.clear_hooks();
    let o = r.prestore(ID4, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(strings(&["/opt/demo"])));
    assert!(r.restore_record().get("pending").is_none());
    assert_eq!(r.seen("/opt/demo"), before);
}

/// Review P172-C3, P173: a copy is root's and closed (mode 0700) while it
/// is built. A copy a stopped restore left, even one changed in place
/// since, is never used: the next restore removes it (the record names it
/// by inode) and builds afresh.
#[test]
fn a_leftover_copy_is_rebuilt_not_used() {
    let r = root_or_skip!();
    r.path_fixture();
    let before = r.seen("/opt/demo");
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    r.fail_backup(&["restore-built-crash"]);
    r.run_to_end(&path_restore_msg(ID2, &b.manifest_sha256));
    assert_eq!(r.mode_of("/opt/demo.ud-restore-run-1"), 0o700);
    r.clear_hooks();
    std::fs::write(r.p("/opt/demo.ud-restore-run-1/bin/demo"), "tampered").unwrap();
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert!(
        r.out_text(ID3)
            .contains("removing the copy a stopped restore left")
    );
    assert_eq!(r.seen("/opt/demo"), before);
}

/// Review P172-C4: a reconciled step is in the request's outcome: one path
/// whose worker ended just after its rename is found done by the next
/// restore, then reads as recorded, and is reported changed. A discard
/// names what it removes in a provisional outcome before it starts:
/// interrupted, that record stands; the next discard finishes.
#[test]
fn reconciled_steps_and_discards_are_in_the_outcome() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    r.fail_backup(&["restore-rename-crash"]);
    r.run_to_end(&path_restore_msg(ID2, &b.manifest_sha256));
    r.clear_hooks();
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(strings(&["/opt/demo"])));
    // A discard interrupted after its first removal.
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
    r.path_update();
    assert!(r.prestore(ID2, &b.manifest_sha256).changed);
    let asides = strings(&["/opt/demo", "/opt/demo-link", "/opt/demo.conf", "/srv/new"]);
    r.fail_backup(&["retire-crash"]);
    r.run_to_end(&discard_msg(ID3, &b.manifest_sha256));
    let o = r.status_outcome(ID3);
    assert!(o.changed && !o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(asides.clone()));
    assert!(!r.p("/opt/demo.ud-restore-run-1").exists());
    r.clear_hooks();
    let o = r.discard(ID4, &b.manifest_sha256);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(o.paths, Some(asides[1..].to_vec()));
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
}

/// Review P172-C5: the bounds hold while the walk reads. A file that grows
/// after it is opened is copied no further than its size (`io`); a
/// directory of more names than entries may still be read, and entries
/// whose metadata would pass the manifest's bound, are `backup_limit` as
/// they are met. Nothing is kept.
#[test]
fn backup_bounds_hold_while_reading() {
    let r = root_or_skip!();
    r.path_fixture();
    r.path_event(&["grow-on-read /opt/demo/lib/a.txt"]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::Io, Some("/opt/demo/lib/a.txt".to_owned()))
    );
    assert!(
        r.out_text(ID)
            .contains("/opt/demo/lib/a.txt grew while it was read")
    );
    assert!(!r.p(RUN_DIR).exists());
    let r = root_or_skip!();
    r.path_fixture();
    r.path_limits(&["entries 4"]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::BackupLimit, Some("/opt/demo".to_owned()))
    );
    assert!(!r.p(RUN_DIR).exists());
    let r = root_or_skip!();
    r.path_fixture();
    r.path_limits(&["meta 1000"]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(refused_with(&o).0, Refusal::BackupLimit);
    assert!(!r.p(RUN_DIR).exists());
}

/// Review P172-C6: content already stored costs nothing more: near the
/// limit (lowered to 100 bytes here), two files of one 60-byte content
/// fit, and so does another path holding it, extending the backup; a new
/// 60-byte content does not.
#[test]
fn duplicate_content_costs_nothing_near_the_limit() {
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    r.dir("/opt/dup", 0o755);
    let sixty = "d".repeat(60);
    r.file("/opt/dup/a", &sixty, 0o644);
    r.file("/opt/dup/b", &sixty, 0o644);
    r.file("/opt/same", &sixty, 0o644);
    r.file("/opt/other", &"o".repeat(60), 0o644);
    r.path_limits(&["bytes 100"]);
    let a = r.pbackup(ID, None, &["/opt/dup"]);
    let a = a.backup.clone().unwrap_or_else(|| panic!("{a:?}"));
    let b = r.pbackup(ID2, Some(&a.manifest_sha256), &["/opt/same"]);
    let b = b.backup.clone().unwrap_or_else(|| panic!("{b:?}"));
    assert_eq!(r.stored_files().len(), 1);
    let o = r.pbackup(ID3, Some(&b.manifest_sha256), &["/opt/other"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::BackupLimit, Some("/opt/other".to_owned()))
    );
    assert_eq!(r.manifest_sha("run-1"), b.manifest_sha256);
}

/// Review P172-C7: identities are checked when the restore acts. A
/// destination replaced after the plan, before its check, is
/// `destination_changed` with nothing renamed; one replaced after its check,
/// before its rename, is displaced by the exchange, which the check after it
/// finds: the journal keeps the step, uncertain, and later restores and
/// discards refuse so. A replaced entry swapped before `discard-replaced`
/// removes it is `replaced_entry`, and nothing is removed.
#[test]
fn concurrent_replacements_are_caught() {
    let setup = || -> Option<(Root, String)> {
        let r = Root::new(mech()?);
        r.path_fixture();
        let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
        r.path_update();
        Some((r, b.manifest_sha256))
    };
    if mech().is_none() {
        let _ = root_or_skip!();
        return;
    }
    let changed_dest = (Refusal::DestinationChanged, Some("/opt/demo".to_owned()));
    // Before the check.
    let (r, digest) = setup().unwrap();
    let updated = r.seen("/opt/demo");
    r.path_event(&["swap-before-check /opt/demo"]);
    let o = r.prestore(ID2, &digest);
    assert!(!o.changed, "{o:?}");
    assert_eq!(refused_with(&o), changed_dest);
    let moved: Vec<Seen> = r
        .seen("/opt/demo.swapped")
        .into_iter()
        .map(|mut s| {
            s.0 = s.0.replacen("/opt/demo.swapped", "/opt/demo", 1);
            s
        })
        .collect();
    assert_eq!(moved, updated, "the update's tree, untouched");
    assert!(r.names("/opt/demo").is_empty(), "the new entry, untouched");
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    // After the check, before the rename.
    let (r, digest) = setup().unwrap();
    r.path_event(&["swap-before-rename /opt/demo"]);
    let o = r.prestore(ID2, &digest);
    assert!(o.changed, "{o:?}");
    assert_eq!(refused_with(&o), changed_dest);
    assert_eq!(r.restore_record()["pending"]["uncertain"], true);
    r.clear_hooks();
    for o in [r.prestore(ID3, &digest), r.discard(ID4, &digest)] {
        assert!(!o.changed, "{o:?}");
        assert_eq!(refused_with(&o), changed_dest);
    }
    // A replaced entry swapped before its removal.
    let (r, digest) = setup().unwrap();
    assert!(r.prestore(ID2, &digest).changed);
    let aside = "/opt/demo.ud-restore-run-1";
    r.path_event(&[&format!("swap-before-remove {aside}")]);
    let o = r.discard(ID3, &digest);
    assert!(!o.changed, "{o:?}");
    assert_eq!(
        refused_with(&o),
        (Refusal::ReplacedEntry, Some(aside.to_owned()))
    );
    assert!(r.p(aside).is_dir() && r.names(aside).is_empty(), "left");
    assert!(r.p(&format!("{aside}.swapped/new-file")).exists());
}

/// Review P172-C8: an entry is recorded from its opened descriptor, which
/// must say what the first look said: a file, or a directory, changed
/// between the two (its mode here) refuses the backup (`io`).
#[test]
fn an_entry_changed_between_its_stat_and_its_open_refuses() {
    for p in ["/opt/demo/bin/demo", "/opt/demo/lib"] {
        let r = root_or_skip!();
        r.path_fixture();
        r.path_event(&[&format!("chmod-before-open {p}")]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(refused_with(&o), (Refusal::Io, Some(p.to_owned())), "{p}");
        assert!(
            r.out_text(ID)
                .contains(&format!("{p} changed while it was read"))
        );
        assert!(!r.p(RUN_DIR).exists());
    }
}

// --- review P173 ---

/// Review P173: a restore uses one rename per path, so the file system of
/// each parent must have `RENAME_EXCHANGE` and `RENAME_NOREPLACE`: a probe
/// at backup (two root-only files beside the path) and again at restore,
/// before anything is built. Without them (`EINVAL`, forced here) the
/// backup keeps nothing and the restore moves nothing
/// (`restore_unsupported`, naming the directory). A probe name already
/// there is never removed (`staging_entry`); a path named with the probe's
/// prefix is refused.
#[test]
fn backup_and_restore_need_their_renames() {
    let r = root_or_skip!();
    r.path_fixture();
    r.fail_backup(&["probe-unsupported"]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::RestoreUnsupported, Some("/opt".to_owned()))
    );
    assert!(!r.p(RUN_DIR).exists());
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    r.clear_hooks();
    let b = r.pbackup(ID2, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    let updated = r.seen("/opt/demo");
    r.fail_backup(&["probe-unsupported"]);
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(!o.changed, "{o:?}");
    assert_eq!(
        refused_with(&o),
        (Refusal::RestoreUnsupported, Some("/opt".to_owned()))
    );
    assert_eq!(r.seen("/opt/demo"), updated);
    assert!(!r.names("/opt").iter().any(|n| n.contains(".ud-")));
    r.clear_hooks();
    // A probe's name taken (as a crash mid-probe would leave it).
    r.file("/opt/.ud-probe-run-1-b", "left", 0o600);
    let o = r.prestore(ID4, &b.manifest_sha256);
    assert_eq!(
        refused_with(&o),
        (
            Refusal::StagingEntry,
            Some("/opt/.ud-probe-run-1-b".to_owned())
        )
    );
    assert_eq!(
        std::fs::read_to_string(r.p("/opt/.ud-probe-run-1-b")).unwrap(),
        "left"
    );
    // A path named with the probe's prefix.
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    let o = r.pbackup(ID, None, &["/opt/.ud-probe-x"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::PathRefused, Some("/opt/.ud-probe-x".to_owned()))
    );
}

/// Review P173-C2, C7: a recorded sibling is removed by the retiring
/// protocol. Interrupted after the removal, before its record is retired,
/// the next discard syncs the parent and only then drops the record; a
/// failed sync there keeps it retiring. An occupant at a retiring name is
/// ambiguous: refused (`staging_entry`) and never removed, whatever its
/// inode.
#[test]
fn an_interrupted_removal_is_retired_or_refused() {
    let setup = || -> Option<(Root, String)> {
        let r = Root::new(mech()?);
        r.path_fixture();
        let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
        r.path_update();
        assert!(r.prestore(ID2, &b.manifest_sha256).changed);
        r.fail_backup(&["retire-crash"]);
        r.run_to_end(&discard_msg(ID3, &b.manifest_sha256));
        r.clear_hooks();
        Some((r, b.manifest_sha256))
    };
    if mech().is_none() {
        let _ = root_or_skip!();
        return;
    }
    let retiring = |r: &Root| r.restore_record()["siblings"][0]["retiring"] == true;
    let (r, digest) = setup().unwrap();
    assert!(!r.p("/opt/demo.ud-restore-run-1").exists());
    assert!(retiring(&r));
    r.fail_backup(&["restore-parent-sync retire"]);
    let o = r.discard(ID4, &digest);
    assert_eq!(refused_with(&o).0, Refusal::Io, "{o:?}");
    assert!(retiring(&r), "kept");
    r.clear_hooks();
    let o = r.discard(&nth_id(5), &digest);
    assert!(o.refused.is_none() && !o.changed, "{o:?}");
    assert!(r.restore_record().get("siblings").is_none());
    // An occupant at the retiring name.
    let (r, digest) = setup().unwrap();
    r.file("/opt/demo.ud-restore-run-1", "someone's", 0o644);
    for o in [r.discard(ID4, &digest), r.prestore(&nth_id(5), &digest)] {
        assert_eq!(
            refused_with(&o),
            (
                Refusal::StagingEntry,
                Some("/opt/demo.ud-restore-run-1".to_owned())
            )
        );
        assert!(!o.changed);
    }
    assert_eq!(
        std::fs::read_to_string(r.p("/opt/demo.ud-restore-run-1")).unwrap(),
        "someone's"
    );
}

/// Review P173-C1: `discard-replaced` checks every destination against the
/// manifest before removing its replaced entry, each time: a destination
/// changed since its restore refuses (`restore_unverified`), and so does
/// the next discard; nothing is removed.
#[test]
fn discard_verifies_every_destination_each_time() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    assert!(r.prestore(ID2, &b.manifest_sha256).changed);
    r.file("/opt/demo/bin/demo", "changed since", 0o755);
    for id in [ID3, ID4] {
        let o = r.discard(id, &b.manifest_sha256);
        assert!(!o.changed, "{o:?}");
        assert_eq!(
            refused_with(&o),
            (Refusal::RestoreUnverified, Some("/opt/demo".to_owned()))
        );
        assert!(r.p("/opt/demo.ud-restore-run-1").exists());
    }
}

/// Review P173 note: a copy recorded by name before its name is made, and
/// by inode only once it is. A worker that ends between the two leaves a
/// record with no inode: an entry at that name then is not the run's
/// (`staging_entry`, left); with none there, the record entry is dropped
/// and the restore goes on.
#[test]
fn a_copy_recorded_by_name_alone_owns_nothing() {
    let r = root_or_skip!();
    r.path_fixture();
    let before = r.seen("/opt/demo");
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    r.fail_backup(&["restore-named-crash"]);
    r.run_to_end(&path_restore_msg(ID2, &b.manifest_sha256));
    r.clear_hooks();
    let s = r.restore_record()["siblings"][0].clone();
    assert_eq!((s["role"].as_str(), s.get("id")), (Some("copy"), None));
    assert!(!r.p("/opt/demo.ud-restore-run-1").exists());
    r.file("/opt/demo.ud-restore-run-1", "someone's", 0o644);
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert_eq!(
        refused_with(&o),
        (
            Refusal::StagingEntry,
            Some("/opt/demo.ud-restore-run-1".to_owned())
        )
    );
    assert!(r.p("/opt/demo.ud-restore-run-1").is_file());
    std::fs::remove_file(r.p("/opt/demo.ud-restore-run-1")).unwrap();
    let o = r.prestore(ID4, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.seen("/opt/demo"), before);
}

/// Review P173-C4: a name takes its entry, and its bytes, when it is
/// queued, not when it is visited. A tree whose first child is a directory
/// beside many files, at every level, meets the bound (lowered to 50 here)
/// at the second level's listing: the first level's names were already
/// charged.
#[test]
fn queued_names_take_their_allowance() {
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    let mut at = "/opt/wide".to_owned();
    for _ in 0..4 {
        r.dir(&at, 0o755);
        for i in 0..30 {
            r.file(&format!("{at}/f{i:02}"), "x", 0o644);
        }
        at.push_str("/a");
    }
    r.path_limits(&["entries 50"]);
    let o = r.pbackup(ID, None, &["/opt/wide"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::BackupLimit, Some("/opt/wide/a".to_owned()))
    );
    assert!(!r.p(RUN_DIR).exists());
}

/// Review P173-C5: an entry is charged its serialized size, escapes
/// included. Link targets of control characters (six bytes each in JSON)
/// meet a metadata bound (lowered to 5000 bytes here) that the same links
/// with plain targets fit within.
#[test]
fn metadata_is_charged_as_serialized() {
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    for (dir, c) in [("/opt/plain", 'a'), ("/opt/escaped", '\u{1}')] {
        r.dir(dir, 0o755);
        for i in 0..10 {
            let target: String = std::iter::repeat_n(c, 100).collect();
            std::os::unix::fs::symlink(target, r.p(&format!("{dir}/l{i}"))).unwrap();
        }
    }
    r.path_limits(&["meta 5000"]);
    let o = r.pbackup(ID, None, &["/opt/plain"]);
    assert!(o.backup.is_some(), "{o:?}");
    let digest = o.backup.unwrap().manifest_sha256;
    let o = r.pbackup(ID2, Some(&digest), &["/opt/escaped"]);
    assert_eq!(refused_with(&o).0, Refusal::BackupLimit, "{o:?}");
    assert_eq!(r.manifest_sha("run-1"), digest);
}

// --- review P174 ---

/// Review P174-C1: a copy's inode is recorded only once the copy's top and
/// its entry in the parent are durable. A parent sync failing just before
/// leaves the record naming the copy by name alone, which then refuses the
/// entry at that name (`staging_entry`) rather than take it for the run's;
/// once the owner removes it, the restore proceeds.
#[test]
fn a_copys_inode_is_recorded_only_once_it_is_durable() {
    let r = root_or_skip!();
    r.path_fixture();
    let before = r.seen("/opt/demo");
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    // Its removal cannot be recorded either, so the copy stays as made.
    r.fail_backup(&["restore-parent-sync staged", "restore-record retire"]);
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(!o.changed, "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::Io);
    let s = r.restore_record()["siblings"][0].clone();
    assert_eq!((s["role"].as_str(), s.get("id")), (Some("copy"), None));
    assert!(r.p("/opt/demo.ud-restore-run-1").exists());
    r.clear_hooks();
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert_eq!(
        refused_with(&o),
        (
            Refusal::StagingEntry,
            Some("/opt/demo.ud-restore-run-1".to_owned())
        )
    );
    assert!(r.p("/opt/demo.ud-restore-run-1").exists(), "left");
    std::fs::remove_dir_all(r.p("/opt/demo.ud-restore-run-1")).unwrap();
    let o = r.prestore(ID4, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(r.seen("/opt/demo"), before);
}

/// Review P174-C2: one bound for a whole removal. A small tree the run grew
/// into a nested wide one is restored (its grown tree set aside), and
/// `discard-replaced` under a lowered bound (50 entries) stops the removal
/// (`removal_limit`): the record stays retiring and the entry stays, partly
/// removed, for the owner; the next discard refuses it as ambiguous.
#[test]
fn a_removal_has_one_bound() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    let mut at = "/opt/demo/wide".to_owned();
    for _ in 0..4 {
        r.dir(&at, 0o755);
        for i in 0..30 {
            r.file(&format!("{at}/f{i:02}"), "x", 0o644);
        }
        at.push_str("/a");
    }
    assert!(r.prestore(ID2, &b.manifest_sha256).changed);
    r.path_limits(&["entries 50"]);
    let o = r.discard(ID3, &b.manifest_sha256);
    assert_eq!(refused_with(&o).0, Refusal::RemovalLimit, "{o:?}");
    assert!(o.changed, "its removal began");
    assert_eq!(r.restore_record()["siblings"][0]["retiring"], true);
    assert!(r.p("/opt/demo.ud-restore-run-1").exists());
    r.clear_hooks();
    let o = r.discard(ID4, &b.manifest_sha256);
    assert_eq!(
        refused_with(&o),
        (
            Refusal::StagingEntry,
            Some("/opt/demo.ud-restore-run-1".to_owned())
        )
    );
}

/// Review P174-C3, P175-C1: the probe touches only its own two files,
/// checked by inode before and after each rename. Something put at `-c`
/// meanwhile makes its `RENAME_NOREPLACE` fail and is kept
/// (`staging_entry`, naming it); `-a` or `-b` replaced after it was made is
/// found before the exchange, so the stranger stays at its own name, never
/// moved; the probe's own files are removed either way (the one the
/// stranger's maker moved aside, at a name the probe never claims, stays),
/// and nothing is backed up.
#[test]
fn the_probe_touches_only_its_own_entries() {
    let c = "/opt/.ud-probe-run-1-c";
    let r = root_or_skip!();
    r.path_fixture();
    r.path_event(&[&format!("occupy-probe {c}")]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::StagingEntry, Some(c.to_owned()))
    );
    assert!(r.p(c).is_file(), "kept");
    assert_eq!(r.probe_names(), [".ud-probe-run-1-c"]);
    assert!(!r.p(RUN_DIR).exists());
    for x in ["a", "b"] {
        let at = format!("/opt/.ud-probe-run-1-{x}");
        let r = root_or_skip!();
        r.path_fixture();
        r.path_event(&[&format!("swap-probe {at}")]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(at.clone())),
            "{x}"
        );
        // The stranger stays where it was put; the probe's other file is
        // removed; the probe's file moved aside stays there.
        assert!(r.p(&at).is_dir(), "{x}");
        assert!(r.p(&format!("{at}.swapped")).is_file(), "{x}");
        assert_eq!(
            r.probe_names(),
            [
                format!(".ud-probe-run-1-{x}"),
                format!(".ud-probe-run-1-{x}.swapped")
            ],
            "{x}"
        );
        assert!(!r.p(RUN_DIR).exists());
    }
}

/// Review P175-C2: an occupant at a probe name is reported, never success
/// nor `io`, and kept: one made after the probe found its names free but
/// before it made its files (its exclusive create's `EEXIST`), or one put
/// at `-b` or `-c` after the probe's renames succeeded, before its cleanup
/// (which removes its own files and keeps the stranger). It outranks
/// `restore_unsupported` too (**designer's call**), which the log still
/// notes.
#[test]
fn the_probe_reports_every_stranger() {
    for x in ["a", "b"] {
        let at = format!("/opt/.ud-probe-run-1-{x}");
        let r = root_or_skip!();
        r.path_fixture();
        r.path_event(&[&format!("occupy-probe-create {at}")]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(at.clone())),
            "{x}"
        );
        assert_eq!(std::fs::read(r.p(&at)).unwrap(), b"", "{x}: kept");
        assert_eq!(r.probe_names(), [format!(".ud-probe-run-1-{x}")], "{x}");
        assert!(!r.p(RUN_DIR).exists());
    }
    for x in ["b", "c"] {
        let at = format!("/opt/.ud-probe-run-1-{x}");
        let r = root_or_skip!();
        r.path_fixture();
        r.path_event(&[&format!("swap-probe-cleanup {at}")]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(at.clone())),
            "{x}"
        );
        assert!(r.p(&at).is_dir(), "{x}: kept");
        assert_eq!(
            r.probe_names(),
            [
                format!(".ud-probe-run-1-{x}"),
                format!(".ud-probe-run-1-{x}.swapped")
            ],
            "{x}"
        );
        assert!(!r.p(RUN_DIR).exists());
    }
    // A file system without the renames, and a stranger at cleanup.
    let a = "/opt/.ud-probe-run-1-a";
    let r = root_or_skip!();
    r.path_fixture();
    r.fail_backup(&["probe-unsupported"]);
    r.path_event(&[&format!("swap-probe-cleanup {a}")]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::StagingEntry, Some(a.to_owned()))
    );
    assert!(r.out_text(ID).contains("renameat2 lacks"));
    assert!(r.p(a).is_dir());
    assert_eq!(
        r.probe_names(),
        [".ud-probe-run-1-a", ".ud-probe-run-1-a.swapped"]
    );
}

/// Review P176 test notes (PLAN Task 27 Part D2b's first change): the
/// probe's precedence with several strangers at once. Strangers made at
/// two names before the probe makes its files: the first one seen is
/// reported, and both are kept (the probe's own file at `-a`, made before
/// `-b` refused, is removed). A stranger the step meets (`-c`, taken
/// before the rename to it) outranks one the cleanup meets at a name seen
/// earlier (`-a`, swapped after the renames): the step's is reported, the
/// cleanup's kept too.
#[test]
fn the_probe_reports_the_first_of_several_strangers() {
    for (x, y, left) in [
        ("a", "c", vec!["a", "c"]),
        ("b", "c", vec!["b", "c"]),
        ("a", "b", vec!["a", "b"]),
    ] {
        let first = format!("/opt/.ud-probe-run-1-{x}");
        let second = format!("/opt/.ud-probe-run-1-{y}");
        let r = root_or_skip!();
        r.path_fixture();
        r.path_event(&[
            &format!("occupy-probe-create {first}"),
            &format!("occupy-probe-create {second}"),
        ]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(first.clone())),
            "{x} {y}"
        );
        for at in [&first, &second] {
            assert_eq!(std::fs::read(r.p(at)).unwrap(), b"", "{at}: kept");
        }
        let want: Vec<String> = left
            .iter()
            .map(|n| format!(".ud-probe-run-1-{n}"))
            .collect();
        assert_eq!(r.probe_names(), want, "{x} {y}");
        assert!(!r.p(RUN_DIR).exists());
    }
    // The step's stranger before the cleanup's.
    let (a, c) = ("/opt/.ud-probe-run-1-a", "/opt/.ud-probe-run-1-c");
    let r = root_or_skip!();
    r.path_fixture();
    r.path_event(&[
        &format!("occupy-probe-create {c}"),
        &format!("swap-probe-cleanup {a}"),
    ]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::StagingEntry, Some(c.to_owned()))
    );
    assert_eq!(
        std::fs::read(r.p(c)).unwrap(),
        b"",
        "the step's stranger kept"
    );
    assert!(r.p(a).is_dir(), "the cleanup's stranger kept");
    assert_eq!(
        r.probe_names(),
        [
            ".ud-probe-run-1-a",
            ".ud-probe-run-1-a.swapped",
            ".ud-probe-run-1-c"
        ]
    );
    assert!(!r.p(RUN_DIR).exists());
}

/// Review P176 test notes: a stranger together with a cleanup I/O failure
/// (the probe's sync of its directory failing, `probe-sync`): the stranger
/// outranks `io`, whether the step met it or the cleanup did; alone, the
/// failed sync is `io`, naming the directory, every probe name removed.
#[test]
fn a_probe_stranger_outranks_a_cleanup_failure() {
    let r = root_or_skip!();
    r.path_fixture();
    r.fail_backup(&["probe-sync"]);
    let o = r.pbackup(ID, None, &["/opt/demo"]);
    assert_eq!(refused_with(&o), (Refusal::Io, Some("/opt".to_owned())));
    assert!(r.probe_names().is_empty());
    assert!(!r.p(RUN_DIR).exists());
    for (event, x) in [("occupy-probe-create", "a"), ("swap-probe-cleanup", "b")] {
        let at = format!("/opt/.ud-probe-run-1-{x}");
        let r = root_or_skip!();
        r.path_fixture();
        r.fail_backup(&["probe-sync"]);
        r.path_event(&[&format!("{event} {at}")]);
        let o = r.pbackup(ID, None, &["/opt/demo"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(at.clone())),
            "{event}"
        );
        assert!(r.p(&at).exists(), "{event}: kept");
        assert!(!r.p(RUN_DIR).exists());
    }
}

/// P176: the same precedence at restore, before any destination changes.
#[test]
fn restore_probe_preserves_multiple_strangers_and_prioritizes_them_over_io() {
    for fail_sync in [false, true] {
        let r = root_or_skip!();
        r.path_fixture();
        let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
        r.path_update();
        let before = r.seen("/opt/demo");
        let a = "/opt/.ud-probe-run-1-a";
        let c = "/opt/.ud-probe-run-1-c";
        r.path_event(&[
            &format!("occupy-probe-create {a}"),
            &format!("occupy-probe-create {c}"),
        ]);
        if fail_sync {
            r.fail_backup(&["probe-sync"]);
        }
        let o = r.prestore(ID2, &b.manifest_sha256);
        assert_eq!(refused_with(&o), (Refusal::StagingEntry, Some(a.into())));
        assert!(!o.changed);
        assert_eq!(r.seen("/opt/demo"), before);
        assert_eq!(std::fs::read(r.p(a)).unwrap(), b"");
        assert_eq!(std::fs::read(r.p(c)).unwrap(), b"");
        assert_eq!(r.probe_names(), [".ud-probe-run-1-a", ".ud-probe-run-1-c"]);
    }
}

impl Root {
    /// The probe's names left in `/opt`, sorted.
    fn probe_names(&self) -> Vec<String> {
        self.names("/opt")
            .into_iter()
            .filter(|n| n.starts_with(".ud-probe-"))
            .collect()
    }
}

/// Review P175 note: the wrapper applies the shared refusal rule before it
/// skips a covered path, as the desk's signer does, so a refused path
/// beneath a covered one is refused, not passed over; the manifest stays.
#[test]
fn a_refused_path_is_refused_even_when_covered() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    for (id, p) in [
        (ID2, "/opt/demo/.ssh"),
        (ID3, "/opt/demo/lib/.ud-probe-run-1-a"),
    ] {
        let o = r.pbackup(id, Some(&b.manifest_sha256), &["/opt/demo/bin", p]);
        assert_eq!(refused_with(&o), (Refusal::PathRefused, Some(p.to_owned())));
        assert_eq!(r.manifest_sha("run-1"), b.manifest_sha256);
    }
}

/// Review P175 note: a removal's other two bounds. A set-aside tree with
/// long names stops `discard-replaced` at a lowered byte bound, and one
/// deeper than 128 levels at the depth bound (`removal_limit` both, the
/// record left retiring, the entry partly removed and then refused).
#[test]
fn a_removal_stops_at_its_byte_and_depth_bounds() {
    for deep in [false, true] {
        let r = root_or_skip!();
        r.path_fixture();
        let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
        r.path_update();
        if deep {
            let mut at = "/opt/demo/deep".to_owned();
            for _ in 0..130 {
                at.push_str("/a");
            }
            r.dir(&at, 0o755);
        } else {
            r.dir("/opt/demo/names", 0o755);
            for i in 0..20 {
                r.file(
                    &format!("/opt/demo/names/{i:02}{}", "n".repeat(100)),
                    "x",
                    0o644,
                );
            }
        }
        let o = r.prestore(ID2, &b.manifest_sha256);
        assert!(o.changed && o.refused.is_none(), "{deep}: {o:?}");
        if !deep {
            r.path_limits(&["meta 2000"]);
        }
        let o = r.discard(ID3, &b.manifest_sha256);
        assert_eq!(refused_with(&o).0, Refusal::RemovalLimit, "{deep}: {o:?}");
        assert!(o.changed, "{deep}: its removal began");
        assert_eq!(r.restore_record()["siblings"][0]["retiring"], true);
        let aside = "/opt/demo.ud-restore-run-1";
        assert!(r.p(aside).exists());
        assert!(
            !r.p(&format!("{aside}/bin")).exists(),
            "{deep}: partly removed"
        );
        r.clear_hooks();
        let o = r.discard(ID4, &b.manifest_sha256);
        assert_eq!(
            refused_with(&o),
            (Refusal::StagingEntry, Some(aside.to_owned())),
            "{deep}"
        );
    }
}

/// Review P175 note: a restore stopped while building its copy (a file's
/// sync failing) removes the copy, best effort; one its removal's bound
/// stops is left retiring and noted, the request keeps its own refusal
/// (`io`), and the next restore refuses the copy (`staging_entry`) until
/// the owner removes it.
#[test]
fn a_stopped_copy_left_by_its_bound_is_refused_next() {
    let r = root_or_skip!();
    r.path_fixture();
    let b = r.pbackup(ID, None, &["/opt/demo"]).backup.unwrap();
    r.path_update();
    let updated = r.seen("/opt/demo");
    r.fail_backup(&["restore-file-sync"]);
    r.path_limits(&["entries 1"]);
    let o = r.prestore(ID2, &b.manifest_sha256);
    assert!(!o.changed, "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::Io);
    let copy = "/opt/demo.ud-restore-run-1";
    let out = r.out_text(ID2);
    assert!(
        out.contains(&format!(
            "{copy}: the stopped restore's cleanup of its copy did not complete"
        )),
        "{out}"
    );
    assert_eq!(r.restore_record()["siblings"][0]["retiring"], true);
    assert!(r.p(copy).exists());
    assert_eq!(r.seen("/opt/demo"), updated);
    r.clear_hooks();
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert_eq!(
        refused_with(&o),
        (Refusal::StagingEntry, Some(copy.to_owned()))
    );
    std::fs::remove_dir_all(r.p(copy)).unwrap();
    let o = r.prestore(ID4, &b.manifest_sha256);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
}

/// Review P174-C4: no component of a backed-up path may start with the
/// probe's prefix, so a path beneath a probe's name is refused at backup,
/// and a manifest naming one cannot be restored.
#[test]
fn probe_names_are_reserved_in_every_component() {
    let r = root_or_skip!();
    r.dir("/opt", 0o755);
    let p = "/opt/.ud-probe-run-1-a/child";
    let o = r.pbackup(ID, None, &["/opt/app", p]);
    assert_eq!(refused_with(&o), (Refusal::PathRefused, Some(p.to_owned())));
    assert!(!r.p(RUN_DIR).exists());
    let text = kept_manifest("run-1", &[], &[]).replacen(
        r#""config_files":[]}"#,
        &format!(r#""config_files":[],"paths":[{{"path":"{p}"}}]}}"#),
        1,
    );
    r.manifest_at(KEY_HEX, "run-1", &text);
    let digest = r.manifest_sha("run-1");
    let o = r.prestore(ID2, &digest);
    assert_eq!(refused_with(&o).0, Refusal::BackupUnusable, "{o:?}");
    assert!(!o.changed);
}

// --- Task 27 Part D2b: fixed npm and Docker executables ---
const COMPOSE_FILE: &str = "/srv/stack/compose.yaml";
const DOCKER_PLUGIN: &str = "/usr/libexec/docker/cli-plugins/docker-compose";
const DOCKER_CONFIG: &str = "/etc/update-desk/docker/config.json";
const NPM_CLI: &str = "/usr/share/nodejs/npm/bin/npm-cli.js";

impl Root {
    fn fake_program(&self, path: &str) {
        self.dirs_for(&self.p(path));
        link_or_copy(&master().stub, &self.p(path));
    }
    fn npm_fixture(&self) {
        self.fake_program("/usr/bin/node");
        self.file("/etc/update-desk/npm-user.npmrc", "", 0o600);
        self.file("/etc/update-desk/npm-global.npmrc", "", 0o600);
        self.dirs_for(&self.p(NPM_CLI));
        self.file(NPM_CLI, "synthetic npm script", 0o644);
        self.dirs_for(&self.p("/usr/local/lib/node_modules/package.json"));
        self.dir("/usr/local/bin", 0o755);
        self.dir("/stub/npm", 0o755);
        self.put("stub/npm/bins", "demo\n");
    }
    fn d2b(&self, id: &str, verb: &str, args: &[&str]) -> Outcome {
        let mut args: Vec<String> = args.iter().map(|a| (*a).into()).collect();
        if matches!(verb, "compose-up" | "compose-pull") {
            let hash = if self.p(RUN_DIR).join("manifest.json").exists() {
                self.manifest_value()["compose"]["report"]["config_sha256"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            } else {
                let cfg: Value = serde_json::from_slice(
                    &std::fs::read(self.p("stub/docker/config.out")).unwrap(),
                )
                .unwrap();
                ud_root_proto::kinds::compose_config_hash(
                    &cfg,
                    std::fs::read_to_string(self.p("/srv/stack/.env"))
                        .ok()
                        .as_deref(),
                )
            };
            args.insert(1, hash);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        outcome(&self.apt_run(&act_msg(id, verb, &args))).clone()
    }
    fn docker_fixture(&self) {
        self.fake_program("/usr/bin/docker");
        self.fake_program(DOCKER_PLUGIN);
        self.dirs_for(&self.p(DOCKER_CONFIG));
        self.file(
            DOCKER_CONFIG,
            r#"{"cliPluginsExtraDirs":["/usr/libexec/docker/cli-plugins"]}"#,
            0o600,
        );
        self.dirs_for(&self.p(COMPOSE_FILE));
        set_mode(&self.p("/etc/update-desk"), 0o700);
        self.file(
            COMPOSE_FILE,
            "services:\n  web:\n    image: demo/web:1\n    env_file: /srv/stack/web.env\n",
            0o644,
        );
        self.file("/srv/stack/web.env", "SYNTHETIC=before\n", 0o600);
        self.dir("/stub/docker", 0o755);
        self.put(
            "stub/docker/config.out",
            &serde_json::json!({
                "name":"stack", "services":{"web":{"image":"demo/web:1","deploy":{"replicas":1}}}
            })
            .to_string(),
        );
        self.put(
            "stub/docker/env.out",
            &serde_json::json!({
                "services":{"web":{"env_file":[{"path":"/srv/stack/web.env","required":true}]}}
            })
            .to_string(),
        );
        self.put("stub/docker/version.out", "v2.33.1\n");
        self.put(
            "stub/docker/ps.out",
            &serde_json::json!([
                {"ID":"c".repeat(64),"Service":"web"}
            ])
            .to_string(),
        );
        self.put(
            "stub/docker/inspect.out",
            &docker_container('a').to_string(),
        );
    }
    fn compose_backup(&self) -> ud_root_proto::BackupReport {
        let p = self.pbackup(
            ID,
            None,
            &[COMPOSE_FILE, "/srv/stack/.env", "/srv/stack/web.env"],
        );
        let p = p.backup.unwrap();
        let o = self.d2b(
            ID2,
            "backup",
            &[
                "compose",
                &item_key(),
                &p.manifest_sha256,
                COMPOSE_FILE,
                "web",
            ],
        );
        assert!(o.refused.is_none(), "{o:?}");
        o.backup.unwrap()
    }
}
fn docker_container(image: char) -> Value {
    serde_json::json!([{
        "Id":"c".repeat(64), "Image":format!("sha256:{}",image.to_string().repeat(64)),
        "State":{"Status":"running","StartedAt":"2026-11-01T00:00:00Z","Health":{"Status":"healthy"}},
        "RestartCount":2,
        "Config":{"Healthcheck":{"Test":["CMD","true"]},"Labels":{
            "com.docker.compose.service":"web", "com.docker.compose.project":"stack"
        }},
        "NetworkSettings":{"Ports":{"8080/tcp":[{"HostIp":"0.0.0.0","HostPort":"8080"}]}}
    }])
}

#[test]
fn npm_global_exact_argv_environment_and_verified_report() {
    let r = root_or_skip!();
    r.npm_fixture();
    let o = r.d2b(ID, "npm-global", &["@demo/cli@2.0.1"]);
    assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.npm.unwrap(),
        ud_root_proto::NpmReport {
            package: "@demo/cli".into(),
            version: "2.0.1".into(),
            bin_links: vec!["/usr/local/bin/demo".into()]
        }
    );
    let calls = r.calls("node");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        strings(&[
            NPM_CLI,
            "install",
            "--global",
            "--userconfig=/etc/update-desk/npm-user.npmrc",
            "--globalconfig=/etc/update-desk/npm-global.npmrc",
            "--prefix=/usr/local",
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            "@demo/cli@2.0.1"
        ])
    );
    assert_eq!(
        calls[0].1,
        vec![
            ("LC_ALL".into(), "C".into()),
            ("PATH".into(), "/usr/sbin:/usr/bin:/sbin:/bin".into())
        ]
    );
    assert!(r.calls("apt-get").is_empty());
}

#[test]
fn npm_new_package_and_bin_links_restore_as_absent() {
    let r = root_or_skip!();
    r.npm_fixture();
    let p = r.pbackup(
        ID,
        None,
        &[
            "/usr/local/lib/node_modules/demo-cli",
            "/usr/local/bin/demo",
        ],
    );
    let p = p.backup.unwrap();
    assert!(p.paths.iter().all(|p| p.kind.is_none()));
    assert!(
        r.d2b(ID2, "npm-global", &["demo-cli@1.2.3"])
            .refused
            .is_none()
    );
    let o = r.prestore(ID3, &p.manifest_sha256);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(!r.p("/usr/local/lib/node_modules/demo-cli").exists());
    assert_eq!(
        std::fs::symlink_metadata(r.p("/usr/local/bin/demo"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn npm_failure_or_unverified_install_is_changed() {
    for (marker, text, reason) in [
        ("fail", "", Refusal::NpmFailed),
        ("no-install", "", Refusal::NpmUnverified),
        ("version", "1.2.2", Refusal::NpmUnverified),
        ("bins", ".hidden\n", Refusal::NpmUnverified),
    ] {
        let r = root_or_skip!();
        r.npm_fixture();
        r.put(&format!("stub/npm/{marker}"), text);
        let o = r.d2b(ID, "npm-global", &["demo-cli@1.2.3"]);
        assert!(o.changed && o.complete, "{o:?}");
        assert_eq!(refused_with(&o).0, reason);
    }
}

#[test]
fn npm_refuses_symlinked_package_or_writable_prefix_before_running() {
    for path in ["/usr/local/lib/node_modules", "/usr/local/bin"] {
        let r = root_or_skip!();
        r.npm_fixture();
        set_mode(&r.p(path), 0o777);
        let o = r.d2b(ID, "npm-global", &["demo-cli@1.2.3"]);
        assert!(!o.changed);
        assert_eq!(refused_with(&o).0, Refusal::InsecurePath);
        assert!(r.calls("node").is_empty());
    }
    let r = root_or_skip!();
    r.npm_fixture();
    std::os::unix::fs::symlink("/opt", r.p("/usr/local/lib/node_modules/demo-cli")).unwrap();
    let o = r.d2b(ID, "npm-global", &["demo-cli@1.2.3"]);
    assert!(!o.changed);
    assert_eq!(refused_with(&o).0, Refusal::InsecurePath);
    assert!(r.calls("node").is_empty());
}

#[test]
fn d2b_fixed_executables_and_ancestors_refused_before_claim() {
    for path in [
        "/usr/bin/node",
        NPM_CLI,
        "/usr/share/nodejs/npm/bin",
        "/usr/bin/docker",
        DOCKER_PLUGIN,
        "/usr/libexec/docker/cli-plugins",
        DOCKER_CONFIG,
        COMPOSE_FILE,
    ] {
        let r = root_or_skip!();
        r.npm_fixture();
        r.docker_fixture();
        // A shared fixture executable is hardlinked: replace before chmod.
        let bytes = std::fs::read(r.p(path)).ok();
        if let Some(bytes) = bytes {
            std::fs::remove_file(r.p(path)).unwrap();
            std::fs::write(r.p(path), bytes).unwrap();
        }
        set_mode(&r.p(path), 0o777);
        let npm = path.contains("node") || path == NPM_CLI;
        let (verb, args) = if npm {
            ("npm-global", vec!["demo-cli@1.2.3"])
        } else {
            ("compose-status", vec![COMPOSE_FILE, "web"])
        };
        let a = r.send(&frame(&act_msg(ID, verb, &args)));
        assert_eq!(refused(&a), Refusal::InsecurePath, "{path}");
        assert!(r.requests().is_empty(), "{path}");
    }
}

#[test]
fn compose_status_reads_config_and_every_container_without_mutating() {
    let r = root_or_skip!();
    r.docker_fixture();
    let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
    assert!(!o.changed && o.complete && o.refused.is_none(), "{o:?}");
    let report = o.compose.unwrap();
    let c = &report;
    assert_eq!(c.version, "2.33.1");
    assert_eq!(c.services.len(), 1);
    let svc = &c.services[0];
    assert_eq!(svc.image.as_deref(), Some("demo/web:1"));
    assert_eq!(svc.deploy_replicas, Some(1));
    let c = &svc.containers[0];
    assert_eq!(c.restart_count, 2);
    assert!(c.healthcheck);
    assert_eq!(c.health.as_deref(), Some("healthy"));
    assert_eq!(c.bindings[0].host_port, 8080);
    // PLAN Task 28 Part B2c: the env inputs, the sibling `.env` among them
    // though absent, and no local image under the reference (the stub
    // names none), which is reported as none, not refused.
    assert_eq!(
        report.env_files,
        strings(&["/srv/stack/.env", "/srv/stack/web.env"])
    );
    assert_eq!(svc.image_id, None);
    let calls = r.calls("docker");
    assert_eq!(calls.len(), 6);
    assert_eq!(
        calls[5].0,
        strings(&[
            "--config",
            "/etc/update-desk/docker",
            "image",
            "inspect",
            "demo/web:1"
        ])
    );
    assert_eq!(
        calls[3].0,
        strings(&[
            "--config",
            "/etc/update-desk/docker",
            "compose",
            "--project-directory",
            "/srv/stack",
            "--env-file",
            "/dev/null",
            "-f",
            COMPOSE_FILE,
            "ps",
            "--all",
            "--no-trunc",
            "--format",
            "json",
            "web"
        ])
    );
    for (_, env) in calls {
        assert_eq!(env.len(), 2);
    }
    assert!(!r.out_text(ID).contains("SYNTHETIC"));
}

/// PLAN Task 28 Part B2c: `compose-status` reports the image id each
/// service's reference names on the host now (what an update pulled), read
/// with `docker image inspect` only; output that does not parse is refused,
/// as every other read of it.
#[test]
fn compose_status_reads_the_image_its_reference_names_now() {
    let r = root_or_skip!();
    r.docker_fixture();
    let pulled = format!("sha256:{}", "b".repeat(64));
    r.put(
        "stub/docker/images.json",
        &serde_json::json!({ "demo/web:1": pulled }).to_string(),
    );
    // Review P225-C1: the repository digests Docker records for that image
    // (out of order, one twice), reported sorted, each once.
    let digest = |c: &str| format!("docker.io/demo/web@sha256:{}", c.repeat(64));
    r.put(
        "stub/docker/repo-digests.json",
        &serde_json::json!({ pulled.clone(): [digest("2"), digest("1"), digest("2")] }).to_string(),
    );
    let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
    assert!(!o.changed && o.complete && o.refused.is_none(), "{o:?}");
    let c = o.compose.unwrap();
    assert_eq!(c.services[0].image_id.as_deref(), Some(pulled.as_str()));
    assert_eq!(c.services[0].repo_digests, vec![digest("1"), digest("2")]);
    // The container still runs the image before the pull: both are
    // reported, for the desk to compare.
    assert_eq!(
        c.services[0].containers[0].image_id,
        format!("sha256:{}", "a".repeat(64))
    );
    assert!(
        r.calls("docker")
            .iter()
            .all(|(a, _)| !a.iter().any(|x| x == "pull" || x == "up" || x == "tag"))
    );
    r.put(
        "stub/docker/images.json",
        &serde_json::json!({ "demo/web:1": "not-an-image-id" }).to_string(),
    );
    let o = r.d2b(ID2, "compose-status", &[COMPOSE_FILE, "web"]);
    assert!(o.compose.is_none());
    assert_eq!(refused_with(&o).0, Refusal::DockerOutputUnparsed);
    // A repository digest that is not one (a tag, no digest) is refused too.
    r.put(
        "stub/docker/images.json",
        &serde_json::json!({ "demo/web:1": pulled }).to_string(),
    );
    r.put(
        "stub/docker/repo-digests.json",
        &serde_json::json!({ pulled.clone(): ["docker.io/demo/web:1"] }).to_string(),
    );
    let o = r.d2b(ID3, "compose-status", &[COMPOSE_FILE, "web"]);
    assert!(o.compose.is_none());
    assert_eq!(refused_with(&o).0, Refusal::DockerOutputUnparsed);
}

#[test]
fn compose_pull_and_up_name_only_the_requested_services() {
    let r = root_or_skip!();
    r.docker_fixture();
    for (id, verb, tail) in [
        (ID, "compose-pull", vec!["pull", "web"]),
        (
            ID2,
            "compose-up",
            vec!["up", "-d", "--no-deps", "--remove-orphans=false", "web"],
        ),
    ] {
        let o = r.d2b(id, verb, &[COMPOSE_FILE, "web"]);
        assert!(o.changed && o.complete && o.refused.is_none(), "{o:?}");
        let mut want = strings(&[
            "--config",
            "/etc/update-desk/docker",
            "compose",
            "--project-directory",
            "/srv/stack",
            "--env-file",
            "/dev/null",
            "-f",
            COMPOSE_FILE,
        ]);
        want.extend(strings(&tail));
        assert_eq!(r.calls("docker").last().unwrap().0, want);
    }
}

#[test]
fn compose_status_refuses_wrong_services_projects_ids_and_malformed_output() {
    for (file, body) in [
        ("ps", r#"[{"ID":"oops","Service":"web"}]"#.to_owned()),
        (
            "ps",
            serde_json::json!([{"ID":"93028d6c1c22","Service":"web"}]).to_string(),
        ),
        (
            "ps",
            serde_json::json!([{"ID":"c".repeat(64),"Service":"other"}]).to_string(),
        ),
        ("inspect", {
            let mut v = docker_container('a');
            v[0]["Config"]["Labels"]["com.docker.compose.project"] = "other".into();
            v.to_string()
        }),
        ("inspect", "[]".to_owned()),
        ("config", "{}".to_owned()),
        ("version", "garbage".to_owned()),
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.put(&format!("stub/docker/{file}.out"), &body);
        let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
        assert!(!o.changed, "{file}: {o:?}");
        assert_eq!(
            refused_with(&o).0,
            Refusal::DockerOutputUnparsed,
            "{file}: {o:?}"
        );
    }
}

#[test]
fn compose_backup_tags_images_and_restore_checks_the_kept_image() {
    let r = root_or_skip!();
    r.docker_fixture();
    let b = r.compose_backup();
    let c = b.compose.as_ref().unwrap();
    assert_eq!(c.images.len(), 1);
    let tag = format!("update-desk-backup/{KEY_HEX}/web:run-1");
    let tagged: Value =
        serde_json::from_slice(&std::fs::read(r.p("stub/docker/images.json")).unwrap()).unwrap();
    assert_eq!(
        tagged[ud_root_proto::kinds::canonical_image_reference(&tag).unwrap()],
        format!("sha256:{}", "a".repeat(64))
    );
    let o = r.d2b(
        ID3,
        "restore",
        &["compose", &item_key(), &b.manifest_sha256],
    );
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(o.services, Some(strings(&["web"])));
    assert!(
        r.calls("docker")
            .iter()
            .any(|(a, _)| a.ends_with(&strings(&[
                "up",
                "-d",
                "--no-deps",
                "--remove-orphans=false",
                "--pull",
                "never",
                "web"
            ])))
    );
    r.put(
        "stub/docker/inspect.after",
        &docker_container('b').to_string(),
    );
    let o = r.d2b(
        ID4,
        "restore",
        &["compose", &item_key(), &b.manifest_sha256],
    );
    assert!(o.changed);
    assert_eq!(refused_with(&o).0, Refusal::BackupUnusable);
}

#[test]
fn compose_restore_refuses_missing_tags_or_unrestored_files_before_mutation() {
    for changed_file in [false, true] {
        let r = root_or_skip!();
        r.docker_fixture();
        let b = r.compose_backup();
        if changed_file {
            r.file(COMPOSE_FILE, "changed", 0o644);
        } else {
            r.put("stub/docker/images.json", "{}");
        }
        let before = r.calls("docker").len();
        let o = r.d2b(
            ID3,
            "restore",
            &["compose", &item_key(), &b.manifest_sha256],
        );
        assert!(!o.changed, "{o:?}");
        assert_eq!(
            refused_with(&o).0,
            // A changed file is not the kept configuration; a missing tag
            // is Docker's failed inspect of it.
            if changed_file {
                Refusal::BackupUnusable
            } else {
                Refusal::DockerFailed
            },
            "changed file: {changed_file}: {o:?}"
        );
        assert!(
            !r.calls("docker")[before..]
                .iter()
                .any(|(a, _)| a.iter().any(|x| x == "tag" || x == "up"))
        );
    }
}

#[test]
fn compose_backup_requires_path_coverage_and_supported_services() {
    let r = root_or_skip!();
    r.docker_fixture();
    let o = r.d2b(
        ID,
        "backup",
        &["compose", &item_key(), "none", COMPOSE_FILE, "web"],
    );
    assert_eq!(refused_with(&o).0, Refusal::BackupUnusable);
    assert!(!r.p(RUN_DIR).exists());
    assert!(
        !r.calls("docker")
            .iter()
            .any(|(a, _)| a.iter().any(|x| x == "tag"))
    );
    for output in ["[]", "[{\"ID\":\"bad\",\"Service\":\"web\"}]"] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.put("stub/docker/ps.out", output);
        let p = r
            .pbackup(ID, None, &[COMPOSE_FILE, "/srv/stack/web.env"])
            .backup
            .unwrap();
        let o = r.d2b(
            ID2,
            "backup",
            &[
                "compose",
                &item_key(),
                &p.manifest_sha256,
                COMPOSE_FILE,
                "web",
            ],
        );
        // No container for the service is `compose_unsupported` (its count
        // is not the configured one); a malformed id is unparsed output.
        assert_eq!(
            refused_with(&o),
            if output == "[]" {
                (Refusal::ComposeUnsupported, Some(COMPOSE_FILE.into()))
            } else {
                (Refusal::DockerOutputUnparsed, None)
            },
            "{output}: {o:?}"
        );
        assert!(!o.changed, "{output}: {o:?}");
    }
}

#[test]
fn d2b_executable_checks_repeat_inside_the_step() {
    for npm in [false, true] {
        let r = root_or_skip!();
        r.npm_fixture();
        r.docker_fixture();
        let hash = "ab".repeat(32);
        let (verb, args, executable) = if npm {
            ("npm-global", vec!["demo-cli@1.2.3"], "/usr/bin/node")
        } else {
            (
                "compose-up",
                vec![COMPOSE_FILE, &hash, "web"],
                DOCKER_PLUGIN,
            )
        };
        let a = r.send(&frame(&act_msg(ID, verb, &args)));
        assert_eq!(state(&a), State::Started);
        let bytes = std::fs::read(r.p(executable)).unwrap();
        std::fs::remove_file(r.p(executable)).unwrap();
        std::fs::write(r.p(executable), bytes).unwrap();
        set_mode(&r.p(executable), 0o777);
        r.step(ID, &format!("0::/system.slice/ud-req-{ID}.service\n"));
        let o = r.status_outcome(ID);
        assert!(!o.changed);
        assert_eq!(refused_with(&o).0, Refusal::InsecurePath);
        assert!(r.calls("node").is_empty());
        assert!(r.calls("docker").is_empty());
    }
}

#[test]
fn compose_backup_digest_reference_is_not_retagged_on_restore() {
    let r = root_or_skip!();
    r.docker_fixture();
    let reference = format!("demo/web@sha256:{}", "a".repeat(64));
    r.put(
        "stub/docker/config.out",
        &serde_json::json!({"name":"stack","services":{"web":{"image":reference}}}).to_string(),
    );
    r.put(
        "stub/docker/images.json",
        &serde_json::json!({&reference:format!("sha256:{}","a".repeat(64))}).to_string(),
    );
    let b = r.compose_backup();
    let before = r.calls("docker").len();
    let o = r.d2b(
        ID3,
        "restore",
        &["compose", &item_key(), &b.manifest_sha256],
    );
    assert!(o.refused.is_none(), "{o:?}");
    assert!(
        !r.calls("docker")[before..]
            .iter()
            .any(|(a, _)| a.iter().any(|x| x == "tag"))
    );
}

#[test]
fn compose_paths_restore_before_images_and_new_dotenv_is_removed() {
    let r = root_or_skip!();
    r.docker_fixture();
    let b = r.compose_backup();
    r.file(COMPOSE_FILE, "changed", 0o644);
    r.file("/srv/stack/.env", "NEW=value", 0o600);
    let o = r.prestore(ID3, &b.manifest_sha256);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(!r.p("/srv/stack/.env").exists());
    let o = r.d2b(
        ID4,
        "restore",
        &["compose", &item_key(), &b.manifest_sha256],
    );
    assert!(o.refused.is_none(), "{o:?}");
}

#[test]
fn compose_failure_after_mutation_keeps_changed_and_config_failure_does_not() {
    for (verb, mode) in [("compose-up", "up"), ("compose-pull", "pull")] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.put(&format!("stub/docker/{mode}.exit"), "1");
        let o = r.d2b(ID, verb, &[COMPOSE_FILE, "web"]);
        assert!(o.changed);
        assert_eq!(refused_with(&o).0, Refusal::DockerFailed);
    }
    let r = root_or_skip!();
    r.docker_fixture();
    r.put("stub/docker/fail", "");
    let o = r.d2b(ID, "compose-up", &[COMPOSE_FILE, "web"]);
    assert!(!o.changed);
    assert_eq!(refused_with(&o).0, Refusal::DockerFailed);
}

#[test]
fn compose_images_share_the_backup_byte_limit() {
    let r = root_or_skip!();
    r.docker_fixture();
    let p = r
        .pbackup(
            ID,
            None,
            &[COMPOSE_FILE, "/srv/stack/.env", "/srv/stack/web.env"],
        )
        .backup
        .unwrap();
    r.put("stub/docker/image-size", &(2u64 << 30).to_string());
    let o = r.d2b(
        ID2,
        "backup",
        &[
            "compose",
            &item_key(),
            &p.manifest_sha256,
            COMPOSE_FILE,
            "web",
        ],
    );
    assert_eq!(refused_with(&o).0, Refusal::BackupLimit);
    assert_eq!(r.manifest_sha("run-1"), p.manifest_sha256);
    assert!(
        !r.calls("docker")
            .iter()
            .any(|(a, _)| a.iter().any(|x| x == "tag"))
    );
}

#[test]
fn pruning_a_compose_backup_removes_only_its_reserved_tags() {
    let r = root_or_skip!();
    r.docker_fixture();
    r.compose_backup();
    let tag = format!("update-desk-backup/{KEY_HEX}/web:run-1");
    let mut images: Value =
        serde_json::from_slice(&std::fs::read(r.p("stub/docker/images.json")).unwrap()).unwrap();
    images["demo/other:1"] = format!("sha256:{}", "b".repeat(64)).into();
    r.put("stub/docker/images.json", &images.to_string());
    for n in 2..=4 {
        let mut m = backup_msg(&nth_id(n + 20), None, &["demo-new"]);
        m.run_id = format!("run-{n}");
        assert!(outcome(&r.apt_run(&m)).backup.is_some());
    }
    assert!(!r.p(RUN_DIR).exists());
    let images: Value =
        serde_json::from_slice(&std::fs::read(r.p("stub/docker/images.json")).unwrap()).unwrap();
    assert!(images[ud_root_proto::kinds::canonical_image_reference(&tag).unwrap()].is_null());
    assert!(!images["docker.io/demo/other:1"].is_null());
    let removes: Vec<_> = r
        .calls("docker")
        .into_iter()
        .filter(|(a, _)| a.iter().any(|x| x == "rm"))
        .collect();
    assert_eq!(removes.len(), 1);
    assert_eq!(removes[0].0.last(), Some(&tag));
}

// Review P177: real tools' input boundaries, modeled inside the synthetic root.
#[test]
fn npm_fake_rejects_loading_one_config_source_twice() {
    let r = root_or_skip!();
    r.npm_fixture();
    let out = r
        .command(
            &[
                "/usr/bin/node",
                NPM_CLI,
                "install",
                "--global",
                "--userconfig=/dev/null",
                "--globalconfig=/dev/null",
                "demo-cli@1.2.3",
            ],
            &[],
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("double-loading"));
    assert!(!r.p("/usr/local/lib/node_modules/demo-cli").exists());
}

#[test]
fn npm_config_files_must_be_empty_regular_and_root_controlled() {
    for config in [
        "/etc/update-desk/npm-user.npmrc",
        "/etc/update-desk/npm-global.npmrc",
    ] {
        for defect in ["contents", "writable", "symlink", "directory", "missing"] {
            let r = root_or_skip!();
            r.npm_fixture();
            match defect {
                "contents" => r.file(config, "audit=true\n", 0o600),
                "writable" => set_mode(&r.p(config), 0o622),
                other => {
                    std::fs::remove_file(r.p(config)).unwrap();
                    match other {
                        "symlink" => std::os::unix::fs::symlink("/dev/null", r.p(config)).unwrap(),
                        "directory" => r.dir(config, 0o700),
                        "missing" => (),
                        _ => unreachable!(),
                    }
                }
            }
            let a = r.send(&frame(&act_msg(ID, "npm-global", &["demo-cli@1.2.3"])));
            assert_eq!(refused(&a), Refusal::InsecurePath, "{config}: {defect}");
            assert!(r.requests().is_empty());
            assert!(r.calls("node").is_empty());
        }
    }
}

#[test]
fn npm_config_wrong_owner_is_refused() {
    for config in [
        "/etc/update-desk/npm-user.npmrc",
        "/etc/update-desk/npm-global.npmrc",
    ] {
        let mut r = root_or_skip!();
        r.npm_fixture();
        // The outside namespace's root-owned file appears as the overflow uid.
        r.bind("/etc/hostname", config);
        let a = r.send(&frame(&act_msg(ID, "npm-global", &["demo-cli@1.2.3"])));
        assert_eq!(refused(&a), Refusal::InsecurePath);
        assert!(r.requests().is_empty());
    }
}

#[test]
fn npm_config_checks_repeat_after_admission() {
    for config in [
        "/etc/update-desk/npm-user.npmrc",
        "/etc/update-desk/npm-global.npmrc",
    ] {
        let r = root_or_skip!();
        r.npm_fixture();
        let a = r.send(&frame(&act_msg(ID, "npm-global", &["demo-cli@1.2.3"])));
        assert_eq!(state(&a), State::Started);
        r.file(config, "prefix=/opt\n", 0o600);
        r.step(ID, &format!("0::/system.slice/ud-req-{ID}.service\n"));
        let o = r.status_outcome(ID);
        assert!(!o.changed);
        assert_eq!(refused_with(&o).0, Refusal::InsecurePath);
        assert!(r.calls("node").is_empty());
    }
}

#[test]
fn compose_external_inputs_and_ambiguous_yaml_refused_before_docker() {
    for yaml in [
        "include: other.yaml\nservices: {}\n",
        "services:\n  web:\n    image: demo/web:1\u{2028}include:\u{2028}  - other.yaml",
        "include:\n  - other.yaml\nservices: {}\n",
        "include:\n  - path: other.yaml\n    env_file: other.env\nservices: {}\n",
        "\"include\": https://example.invalid/compose.yaml\nservices: {}\n",
        "services:\n  web:\n    extends:\n      file: other.yaml\n      service: base\n",
        "services:\n  web:\n    extends:\n      file: https://example.invalid/compose.yaml\n      service: base\n",
        "services:\n  web:\n    env_file: https://example.invalid/vars.env\n",
        "services:\n  web:\n    env_file: ${INPUT_FILE}\n",
        "services:\n  web:\n    label_file: labels.txt\n",
        "services:\n  web:\n    build: .\n",
        "services:\n  web:\n    configs:\n      - source: secret\n",
        "services:\n  web: &base\n    image: demo/web:1\n",
        "services:\n  web:\n    <<: *base\n",
        "services: {web: {extends: {file: other.yaml, service: base}}}\n",
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.file("/srv/stack/other.yaml", "services: {}\n", 0o666);
        r.file(COMPOSE_FILE, yaml, 0o644);
        let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
        assert_eq!(
            refused_with(&o).0,
            Refusal::ComposeInputUnsupported,
            "{yaml}"
        );
        assert!(!o.changed && o.complete);
        assert!(r.calls("docker").is_empty(), "{yaml}");
    }
}

#[test]
fn compose_env_inputs_are_root_checked_before_evaluation() {
    for env in ["/srv/stack/.env", "/srv/stack/web.env"] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.file(env, "SYNTHETIC=unsafe\n", 0o666);
        let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
        assert_eq!(refused_with(&o).0, Refusal::InsecurePath);
        assert!(r.calls("docker").is_empty());
    }
}

#[test]
fn compose_same_file_extends_and_checked_dotenv_are_supported() {
    let r = root_or_skip!();
    r.docker_fixture();
    r.file(COMPOSE_FILE, "services:\n  base:\n    image: demo/web:1\n    env_file: /srv/stack/web.env\n  web:\n    extends:\n      service: base\n", 0o644);
    r.file("/srv/stack/.env", "SYNTHETIC=checked\n", 0o600);
    let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(
        r.calls("docker")[0]
            .0
            .windows(2)
            .any(|a| a == ["--env-file", "/srv/stack/.env"])
    );
}

#[test]
fn compose_mutations_reject_changed_effective_config_after_backup() {
    for verb in ["compose-up", "compose-pull"] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.compose_backup();
        // A pull is allowed with the original configuration. Its follow-up
        // up must still match the backup, even when a root writer edits it.
        let o = r.d2b(ID3, "compose-pull", &[COMPOSE_FILE, "web"]);
        assert!(o.refused.is_none(), "{o:?}");
        r.file(COMPOSE_FILE, "services:\n  web:\n    image: demo/web:2\n    privileged: true\n    env_file: /srv/stack/web.env\n", 0o644);
        r.put("stub/docker/config.out", &serde_json::json!({"name":"stack","services":{"web":{"image":"demo/web:2","privileged":true}}}).to_string());
        let before = r.calls("docker").len();
        let o = r.d2b(ID4, verb, &[COMPOSE_FILE, "web"]);
        assert_eq!(refused_with(&o).0, Refusal::ComposeConfigChanged);
        assert!(!o.changed && o.complete);
        assert!(
            !r.calls("docker")[before..]
                .iter()
                .any(|(a, _)| a.iter().any(|s| s == "up" || s == "pull"))
        );
    }
}

impl Root {
    fn two_services(&self, second_reference: &str, second_image: char) {
        self.docker_fixture();
        self.file(COMPOSE_FILE, &format!("services:\n  web:\n    image: demo/app:stable\n    env_file: /srv/stack/web.env\n  worker:\n    image: {second_reference}\n"), 0o644);
        self.put(
            "stub/docker/config.out",
            &serde_json::json!({"name":"stack","services":{
                "web":{"image":"demo/app:stable"}, "worker":{"image":second_reference}
            }})
            .to_string(),
        );
        let web = docker_container('a')[0].clone();
        let mut worker = docker_container(second_image)[0].clone();
        worker["Id"] = "d".repeat(64).into();
        worker["Config"]["Labels"]["com.docker.compose.service"] = "worker".into();
        self.put(
            "stub/docker/containers.json",
            &serde_json::json!({"c".repeat(64):web, "d".repeat(64):worker}).to_string(),
        );
        self.put(
            "stub/docker/ps.out",
            &serde_json::json!([
                {"ID":"c".repeat(64),"Service":"web"}, {"ID":"d".repeat(64),"Service":"worker"}
            ])
            .to_string(),
        );
    }
    fn backup_two_services(&self) -> (ud_root_proto::BackupReport, Outcome) {
        let p = self
            .pbackup(
                ID,
                None,
                &[COMPOSE_FILE, "/srv/stack/.env", "/srv/stack/web.env"],
            )
            .backup
            .unwrap();
        let o = self.d2b(
            ID2,
            "backup",
            &[
                "compose",
                &item_key(),
                &p.manifest_sha256,
                COMPOSE_FILE,
                "web",
                "worker",
            ],
        );
        (p, o)
    }
}

#[test]
fn compose_shared_reference_cannot_keep_different_images() {
    for reference in [
        "demo/app:stable",
        "docker.io/demo/app:stable",
        "INDEX.DOCKER.IO/demo/app:stable",
        "registry-1.docker.io/demo/app:stable",
    ] {
        let r = root_or_skip!();
        r.two_services(reference, 'b');
        let (p, o) = r.backup_two_services();
        assert_eq!(
            refused_with(&o).0,
            Refusal::ComposeImageConflict,
            "{reference}"
        );
        assert_eq!(r.manifest_sha("run-1"), p.manifest_sha256);
        assert!(
            !r.calls("docker")
                .iter()
                .any(|(a, _)| a.iter().any(|s| s == "tag"))
        );
    }
}

#[test]
fn compose_multiple_services_restore_consistent_canonical_images() {
    for (reference, image) in [
        ("docker.io/demo/app:stable", 'a'),
        ("demo/worker:stable", 'b'),
    ] {
        let r = root_or_skip!();
        r.two_services(reference, image);
        let (_, o) = r.backup_two_services();
        assert!(o.refused.is_none(), "{o:?}");
        let b = o.backup.unwrap();
        let o = r.d2b(
            ID3,
            "restore",
            &["compose", &item_key(), &b.manifest_sha256],
        );
        assert!(o.changed && o.refused.is_none(), "{o:?}");
        assert_eq!(o.services, Some(strings(&["web", "worker"])));
    }
}

#[test]
fn compose_restore_rejects_conflicting_saved_reference_assignments() {
    let r = root_or_skip!();
    r.two_services("docker.io/demo/app:stable", 'a');
    let (_, o) = r.backup_two_services();
    assert!(o.refused.is_none(), "{o:?}");
    let mut m = r.manifest_value();
    m["compose"]["report"]["images"][1]["image_id"] = format!("sha256:{}", "b".repeat(64)).into();
    let bytes = serde_json::to_vec(&m).unwrap();
    std::fs::write(r.p(&format!("{RUN_DIR}/manifest.json")), &bytes).unwrap();
    let before = r.calls("docker").len();
    let o = r.d2b(
        ID3,
        "restore",
        &["compose", &item_key(), &r.manifest_sha("run-1")],
    );
    assert!(!o.changed);
    assert_eq!(refused_with(&o).0, Refusal::BackupUnusable);
    assert_eq!(r.calls("docker").len(), before);
}

#[test]
fn compose_reserved_image_aliases_cannot_enter_backups() {
    for host in [
        "",
        "docker.io/",
        "index.docker.io/",
        "INDEX.DOCKER.IO/",
        "registry-1.docker.io/",
        "registry.hub.docker.com/",
        "docker.io:443/",
        "docker.io:0443/",
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        let reference = format!("{host}update-desk-backup/{KEY_HEX}/web:run-1");
        r.put(
            "stub/docker/config.out",
            &serde_json::json!({"name":"stack","services":{"web":{"image":reference}}}).to_string(),
        );
        let p = r
            .pbackup(
                ID,
                None,
                &[COMPOSE_FILE, "/srv/stack/.env", "/srv/stack/web.env"],
            )
            .backup
            .unwrap();
        let o = r.d2b(
            ID2,
            "backup",
            &[
                "compose",
                &item_key(),
                &p.manifest_sha256,
                COMPOSE_FILE,
                "web",
            ],
        );
        // The reserved reference is outside the status report's grammar.
        assert_eq!(
            refused_with(&o),
            (Refusal::DockerOutputUnparsed, None),
            "{host}: {o:?}"
        );
        assert_eq!(r.manifest_sha("run-1"), p.manifest_sha256);
        assert!(
            !r.calls("docker")
                .iter()
                .any(|(a, _)| a.iter().any(|s| s == "tag"))
        );
    }
}

#[test]
fn compose_oversized_status_is_a_durable_named_refusal() {
    let r = root_or_skip!();
    r.docker_fixture();
    let mut rows = Vec::new();
    let mut containers = serde_json::Map::new();
    for n in 1..=128 {
        let id = format!("{n:064x}");
        rows.push(serde_json::json!({"ID":id,"Service":"web"}));
        let mut c = docker_container('a')[0].clone();
        c["Id"] = id.clone().into();
        c["NetworkSettings"]["Ports"]["8080/tcp"] = (1..=64).map(|port| serde_json::json!({"HostIp":"2001:db8:1234:5678:9012:3456:7890:1234","HostPort":port.to_string()})).collect::<Vec<_>>().into();
        containers.insert(id, c);
    }
    r.put("stub/docker/ps.out", &serde_json::to_string(&rows).unwrap());
    r.put(
        "stub/docker/containers.json",
        &Value::Object(containers).to_string(),
    );
    let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
    assert_eq!(refused_with(&o).0, Refusal::ComposeReportTooLarge);
    assert!(!o.changed && o.complete && o.compose.is_none());
    assert_eq!(r.status_outcome(ID), o);
}

#[test]
fn compose_fake_models_dotenv_orphan_removal_and_explicit_false() {
    let r = root_or_skip!();
    r.docker_fixture();
    r.file("/srv/stack/.env", "COMPOSE_REMOVE_ORPHANS=true\n", 0o600);
    for explicit_false in [false, true] {
        r.put(
            "stub/docker/orphan.json",
            r#"{"service":"unrelated","state":"running"}"#,
        );
        let mut args = vec![
            "/usr/bin/docker",
            "--config",
            "/etc/update-desk/docker",
            "compose",
            "--env-file",
            "/srv/stack/.env",
            "-f",
            COMPOSE_FILE,
            "up",
            "-d",
            "--no-deps",
        ];
        if explicit_false {
            args.push("--remove-orphans=false");
        }
        args.push("web");
        assert!(r.command(&args, &[]).status().unwrap().success());
        assert_eq!(r.p("stub/docker/orphan.json").exists(), explicit_false);
    }
}

#[test]
fn compose_update_and_restore_preserve_unselected_orphan() {
    let r = root_or_skip!();
    r.docker_fixture();
    r.file("/srv/stack/.env", "APP_UNUSED=original\n", 0o600);
    let orphan = r#"{"service":"unrelated","state":"running"}"#;
    r.put("stub/docker/orphan.json", orphan);
    let b = r.compose_backup();
    let o = r.d2b(ID3, "compose-up", &[COMPOSE_FILE, "web"]);
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        std::fs::read_to_string(r.p("stub/docker/orphan.json")).unwrap(),
        orphan
    );
    let o = r.d2b(
        ID4,
        "restore",
        &["compose", &item_key(), &b.manifest_sha256],
    );
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        std::fs::read_to_string(r.p("stub/docker/orphan.json")).unwrap(),
        orphan
    );
    let ups: Vec<_> = r
        .calls("docker")
        .into_iter()
        .filter(|(a, _)| a.iter().any(|s| s == "up"))
        .collect();
    assert_eq!(ups.len(), 2);
    assert!(
        ups.iter()
            .all(|(a, _)| a.iter().any(|s| s == "--remove-orphans=false"))
    );
}

#[test]
fn compose_dotenv_controls_refused_before_docker() {
    for input in [
        "COMPOSE_REMOVE_ORPHANS=true\n",
        "export COMPOSE_IGNORE_ORPHANS=false\n",
        "DOCKER_HOST='unix:///run/other.sock'\n",
        "COMPOSE_PROFILES=other\n",
        "http_proxy=https://example.invalid\n",
        "OTEL_EXPORTER_OTLP_ENDPOINT=https://example.invalid\n",
        "HOME=/srv/other\n",
        "GODEBUG=http2debug=2\n",
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.file("/srv/stack/.env", input, 0o600);
        let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
        assert_eq!(refused_with(&o).0, Refusal::ComposeEnvControl, "{input}");
        assert!(!o.changed && o.complete);
        assert!(r.calls("docker").is_empty());
        assert!(!r.out_text(ID).contains("example.invalid"));
    }
}

#[test]
fn compose_dotenv_ambiguous_syntax_and_long_yaml_keys_refused() {
    for input in [
        "APP=${VALUE}\n",
        "APP: value\n",
        "APP=one\nAPP=two\n",
        "APP='unterminated\n",
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.file("/srv/stack/.env", input, 0o600);
        let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
        assert_eq!(refused_with(&o).0, Refusal::ComposeInputUnsupported);
        assert!(r.calls("docker").is_empty());
    }
    let r = root_or_skip!();
    r.docker_fixture();
    r.file(
        COMPOSE_FILE,
        &format!(
            "services:\n  web:\n    image: demo/web:1\n    labels:\n      {}: value\n",
            "x".repeat(1025)
        ),
        0o644,
    );
    let o = r.d2b(ID, "compose-status", &[COMPOSE_FILE, "web"]);
    assert_eq!(refused_with(&o).0, Refusal::ComposeInputUnsupported);
    assert!(r.calls("docker").is_empty());
}

#[test]
fn compose_dotenv_changes_between_backup_pull_and_up_refused() {
    for (before, after, refusal) in [
        (
            Some("APP_UNUSED=one\n"),
            Some("APP_UNUSED=two\n"),
            Refusal::ComposeConfigChanged,
        ),
        (
            Some("APP_UNUSED=one\n"),
            Some("APP_UNUSED=one # comment\n"),
            Refusal::ComposeConfigChanged,
        ),
        (None, Some(""), Refusal::ComposeConfigChanged),
        (Some(""), None, Refusal::ComposeConfigChanged),
        (
            Some("APP_UNUSED=one\n"),
            Some("COMPOSE_REMOVE_ORPHANS=true\n"),
            Refusal::ComposeEnvControl,
        ),
    ] {
        for verb in ["compose-pull", "compose-up"] {
            let r = root_or_skip!();
            r.docker_fixture();
            if let Some(raw) = before {
                r.file("/srv/stack/.env", raw, 0o600);
            }
            r.put("stub/docker/orphan.json", "unrelated container");
            r.compose_backup();
            let o = r.d2b(ID3, "compose-pull", &[COMPOSE_FILE, "web"]);
            assert!(o.refused.is_none(), "{o:?}");
            if let Some(raw) = after {
                r.file("/srv/stack/.env", raw, 0o600);
            } else {
                std::fs::remove_file(r.p("/srv/stack/.env")).unwrap();
            }
            // The fake's effective model remains byte-for-byte identical.
            let calls = r.calls("docker").len();
            let o = r.d2b(ID4, verb, &[COMPOSE_FILE, "web"]);
            assert_eq!(refused_with(&o).0, refusal, "{before:?} -> {after:?}");
            assert!(!o.changed && o.complete);
            let later = &r.calls("docker")[calls..];
            assert!(
                !later
                    .iter()
                    .any(|(a, _)| a.iter().any(|s| s == "up" || s == "pull"))
            );
            if refusal == Refusal::ComposeEnvControl {
                assert!(later.is_empty());
            }
            assert!(r.p("stub/docker/orphan.json").exists());
        }
    }
}

// --- Part D2c: service actions, sockets and saved-deb evidence ---
fn service_block(unit: &str) -> String {
    format!(
        "Id={unit}\nNames={unit}\nLoadState=loaded\nNeedDaemonReload=no\nFragmentPath=/usr/lib/systemd/system/{unit}\nDropInPaths=\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\nRequires=\nWants=\nBindsTo=\nOnFailure=\nOnSuccess=\nUpholds=\nTriggers=\nPropagatesStopTo=\nBoundBy=\nRequiredBy=\nRequisiteOf=\nConsistsOf=\nConflicts=\nConflictedBy=\nRequisite=\nUpheldBy=\nFollowing=\nPartOf=\nWantedBy=\nBefore=\nAfter=\nOnSuccessOf=\nOnFailureOf=\nTriggeredBy=\nPropagatesReloadTo=\nReloadPropagatedFrom=\nStopPropagatedFrom=\nJoinsNamespaceOf=\nSliceOf=\nSlice=\nUnit=\nRefuseManualStart=no\nRefuseManualStop=no\nCollectMode=inactive\nAccept=no\nStopWhenUnneeded=no\nOnSuccessJobMode=fail\nOnFailureJobMode=fail\nJob=\nActiveState=active\nSubState=running\nControlGroup=/system.slice/{unit}\n"
    )
}
impl Root {
    fn service_fixture(&self) {
        self.shows("demo.service", &service_block("demo.service"));
        self.put("proc/net/udp", " sl local_address remote_address st\n");
        self.put("proc/net/tcp", "  sl local_address rem_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode\n 0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000 0 0 123 1\n");
        self.put("proc/net/tcp6", " sl local_address remote_address st\n 0: 00000000000000000000000001000000:1F91 00000000000000000000000000000000:0000 0A 0:0 00:0 0 0 0 124 1\n");
        for (pid, cg, inode) in [
            (101, "/system.slice/demo.service", 123),
            (102, "/system.slice/demo.service/child", 124),
            (103, "/system.slice/demo.service-other", 123),
        ] {
            self.put(&format!("proc/{pid}/cgroup"), &format!("0::{cg}\n"));
            self.dir(&format!("/proc/{pid}/fd"), 0o755);
            std::os::unix::fs::symlink(
                format!("socket:[{inode}]"),
                self.p(&format!("/proc/{pid}/fd/3")),
            )
            .unwrap();
        }
    }
}
#[test]
fn service_status_reports_tcp_listeners_and_process_cgroups_without_mutation() {
    let r = root_or_skip!();
    r.service_fixture();
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.valid() && !o.changed && o.refused.is_none(), "{o:?}");
    let s = o.service.unwrap();
    assert_eq!(s.listeners.len(), 2);
    assert_eq!(
        (
            s.listeners[0].address.as_str(),
            s.listeners[0].port,
            s.listeners[0].pid
        ),
        ("127.0.0.1", 8080, 101)
    );
    assert_eq!(
        (
            s.listeners[1].address.as_str(),
            s.listeners[1].port,
            s.listeners[1].pid
        ),
        ("::1", 8081, 102)
    );
    assert_eq!(s.listeners[1].cgroup, "/system.slice/demo.service/child");
    assert!(!r.p("/stub/service-changed").exists());
    for (args, env) in r.calls("systemctl") {
        assert!(!args.contains(&"daemon-reload".into()));
        assert_eq!(env.len(), 2);
    }
}
/// PLAN Task 33 Batch 3 (the coordinator's addition): a status read examines
/// the named unit alone. With the unit's dependencies churning (another
/// login's session scope it names comes and goes, here gone, *not found*),
/// the status read still answers; a restart, which would reach that
/// dependency, still walks it and refuses.
#[test]
fn a_status_read_ignores_churning_transient_units() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("Wants=\n", "Wants=session-9.scope ud-req-1.service\n"),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.refused.is_none() && o.service.is_some(), "{o:?}");
    let shown: Vec<Vec<String>> = r
        .calls("systemctl")
        .into_iter()
        .map(|c| c.0)
        .filter(|a| a.first().is_some_and(|x| x == "show"))
        .collect();
    assert!(
        shown.iter().all(|a| !a
            .iter()
            .any(|x| x == "session-9.scope" || x == "ud-req-1.service")),
        "{shown:?}"
    );
    let o = r.d2b(ID2, "service", &["restart", "demo.service"]);
    assert_eq!(refused_with(&o).0, Refusal::UnitQueryFailed, "{o:?}");
    assert!(!o.changed && !r.p("/stub/service-changed").exists());
}

/// What the walk protected that a status read needs still holds, on the
/// named unit: a unit with a reboot or shutdown action, or one of the
/// shutdown set, is refused; a stale or incomplete view is refused.
#[test]
fn a_status_read_still_refuses_an_unsafe_named_unit() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("FailureAction=none", "FailureAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert_eq!(refused_with(&o).0, Refusal::UnitRebootAction, "{o:?}");
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("NeedDaemonReload=no", "NeedDaemonReload=yes"),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert_eq!(refused_with(&o).0, Refusal::UnitViewStale, "{o:?}");
    // Review P324-C6: the unit's own unsafe job modes, each.
    for (property, mode) in [
        ("OnSuccessJobMode", "isolate"),
        ("OnFailureJobMode", "isolate"),
        ("OnFailureJobMode", "ignore-dependencies"),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace(&format!("{property}=fail"), &format!("{property}={mode}")),
        );
        let o = r.d2b(ID, "service", &["status", "demo.service"]);
        assert_eq!(
            refused_with(&o).0,
            Refusal::UnitUnsafeDependency,
            "{property}={mode}: {o:?}"
        );
    }
}

#[test]
fn service_mutations_use_fixed_arguments_after_the_check() {
    for action in ["restart", "start", "stop"] {
        let r = root_or_skip!();
        r.service_fixture();
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert!(
            o.valid() && o.changed && o.complete && o.refused.is_none(),
            "{o:?}"
        );
        let calls = r.calls("systemctl");
        let at = calls
            .iter()
            .position(|c| c.0 == strings(&[action, "--job-mode=fail", "--", "demo.service"]))
            .unwrap();
        assert!(
            calls[..at]
                .iter()
                .any(|c| c.0.contains(&"demo.service".into()) && c.0[0] == "show")
        );
        assert_eq!(calls[at].1.len(), 2);
        assert_eq!(
            calls[at - 1].0,
            strings(&[
                "list-jobs",
                "--no-legend",
                "--no-pager",
                "--full",
                "--plain",
            ])
        );
        assert_eq!(calls[at - 1].1.len(), 2);
    }
}

#[test]
fn service_socket_accept_requires_evidence_and_refuses_future_instances() {
    for (accept, expected) in [
        ("Accept=yes\n", Some(Refusal::UnitSocketAcceptUnsupported)),
        ("", Some(Refusal::UnitQueryFailed)),
        ("Accept=unknown\n", Some(Refusal::UnitQueryFailed)),
        ("Accept=no\n", None),
    ] {
        for (socket, action) in ["inactive", "active"]
            .into_iter()
            .flat_map(|s| ["start", "stop", "restart"].map(|a| (s, a)))
        {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                "demo.service",
                &graph_block(
                    "demo.service",
                    "active",
                    &[
                        ("Wants", "listener.socket"),
                        ("TriggeredBy", "listener.socket"),
                    ],
                ),
            );
            // Accept=yes creates future listener@ instances; Triggers is empty.
            r.shows(
                "listener.socket",
                &service_block("listener.socket")
                    .replace("Accept=no\n", accept)
                    .replace("ActiveState=active", &format!("ActiveState={socket}")),
            );
            // P186: only the redundant start of an already listening socket
            // is exempt; its instances arise regardless of this action.
            let expected = if accept == "Accept=yes\n" && socket == "active" && action == "start" {
                None
            } else {
                expected
            };
            r.shows(
                "listener@.service",
                &graph_block(
                    "listener@.service",
                    "inactive",
                    &[("SuccessAction", "reboot")],
                ),
            );
            let o = r.d2b(ID, "service", &[action, "demo.service"]);
            assert_eq!(
                o.refused.as_ref().map(|r| r.code),
                expected,
                "{accept} {socket} {action}"
            );
            if expected.is_some() {
                assert!(!o.changed && !r.p("stub/service-changed").exists());
            }
            let calls = r.calls("systemctl");
            assert!(
                calls
                    .iter()
                    .any(|(a, _)| a.last().is_some_and(|s| s == "listener.socket")
                        && a[1].split(',').any(|p| p == "Accept"))
            );
        }
    }
}

#[test]
fn service_pending_ordering_only_timeout_refuses_before_mutation() {
    for action in ["start", "stop", "restart"] {
        for state in ["waiting", "running"] {
            let r = root_or_skip!();
            r.service_fixture();
            r.put("stub/jobs", &format!("42 danger.target start {state}\n"));
            r.shows(
                "danger.target",
                &graph_block(
                    "danger.target",
                    "active",
                    &[
                        ("After", "demo.service"),
                        ("Job", "42"),
                        ("JobTimeoutAction", "reboot"),
                    ],
                ),
            );
            let o = r.d2b(ID, "service", &[action, "demo.service"]);
            let code = refused_with(&o).0;
            assert_eq!(code, Refusal::UnitQueuedJobUnsafe);
            // Review P286-C1: another job's timeout could reboot the host.
            assert!(ud_root_proto::reply::APPROVAL_REFUSALS.contains(&code));
            assert!(!o.changed && !r.p("stub/service-changed").exists());
        }
    }
}

#[test]
fn service_pending_safe_job_passes_and_status_does_not_guard_jobs() {
    for action in ["start", "status"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put("stub/jobs", "42 other.target start waiting\n");
        r.shows(
            "other.target",
            &graph_block(
                "other.target",
                "active",
                &[
                    ("After", "demo.service"),
                    (
                        "JobTimeoutAction",
                        if action == "status" { "reboot" } else { "none" },
                    ),
                ],
            ),
        );
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert!(o.complete && o.refused.is_none(), "{o:?}");
        assert_eq!(o.changed, action == "start");
        // Review P331-1: a status reads the job list too (it reports every
        // unit with a job), without guarding on it.
        assert!(
            r.calls("systemctl")
                .iter()
                .any(|(a, _)| a[0] == "list-jobs")
        );
    }
}

#[test]
fn service_pending_job_evidence_fails_closed() {
    for malformed in [
        "garbage\n",
        "0 other.target start waiting\n",
        "1 ../other.target start waiting\n",
        "1 other.target start unknown\n",
        "1 other.target unknown waiting\n",
        "1 other.target start waiting extra\n",
        "1 other.target start waiting\n1 other.target stop waiting\n",
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put("stub/jobs", malformed);
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitQueryFailed);
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
    for (from, to, expected) in [
        ("JobTimeoutAction=none\n", "", Refusal::UnitQueryFailed),
        (
            "JobTimeoutAction=none",
            "JobTimeoutAction=",
            Refusal::UnitQueuedJobUnsafe,
        ),
        (
            "NeedDaemonReload=no",
            "NeedDaemonReload=yes",
            Refusal::UnitViewStale,
        ),
        (
            "LoadState=loaded",
            "LoadState=not-found",
            Refusal::UnitQueryFailed,
        ),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put("stub/jobs", "1 other.target start waiting\n");
        r.shows(
            "other.target",
            &service_block("other.target").replace(from, to),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, expected);
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
    let r = root_or_skip!();
    r.service_fixture();
    r.put("stub/jobs-fail", "");
    let o = r.d2b(ID, "service", &["restart", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitQueryFailed);
    assert!(!o.changed);
}

#[test]
fn service_pending_jobs_are_bounded() {
    for oversized in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        let jobs = if oversized {
            "x".repeat(4 * 1024 * 1024 + 1)
        } else {
            (1..=4097)
                .map(|id| format!("{id} other.target start waiting\n"))
                .collect()
        };
        r.put("stub/jobs", &jobs);
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(
            o.refused.unwrap().code,
            if oversized {
                Refusal::UnitQueryFailed
            } else {
                Refusal::UnitCheckLimit
            }
        );
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
}
#[test]
fn service_refuses_reboot_actions_and_transitive_dependencies() {
    let mut got = Vec::new();
    for property in [
        "SuccessAction",
        "FailureAction",
        "StartLimitAction",
        "JobTimeoutAction",
        "Requires",
        "Wants",
        "BindsTo",
        "OnFailure",
        "OnSuccess",
        "Upholds",
        "Triggers",
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        let mut block = service_block("demo.service");
        if property.ends_with("Action") {
            block = block.replace(&format!("{property}=none"), &format!("{property}=reboot"));
        } else {
            block = block.replace(
                &format!("{property}=\n"),
                &format!("{property}=helper.service\n"),
            );
            r.shows(
                "helper.service",
                &service_block("helper.service").replace("Wants=\n", "Wants=reboot.target\n"),
            );
            // The target itself as `systemctl show` reads it, so the walk
            // reaches its name, not a failed query (batch 2: without it,
            // every case here was `unit_query_failed`).
            r.shows("reboot.target", &service_block("reboot.target"));
        }
        r.shows("demo.service", &block);
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert!(!o.changed, "{property}: {o:?}");
        got.push((property, refused_with(&o).0));
        assert!(!r.p("/stub/service-changed").exists());
    }
    // Review P285-C1: an action other than `none` in the unit's own
    // `systemctl show` view is the reboot action's refusal; a reboot target
    // reached through any of the dependencies is refused by its name. Both
    // are refusals the desk stops for the owner's approval on (the
    // protocol's list, which Pi's update driver uses).
    let want: Vec<(&str, Refusal)> = got
        .iter()
        .map(|(p, _)| {
            (
                *p,
                if p.ends_with("Action") {
                    Refusal::UnitRebootAction
                } else {
                    Refusal::UnitRebootDependency
                },
            )
        })
        .collect();
    assert_eq!(got, want);
    assert_eq!(got.len(), 11);
    assert!(
        got.iter()
            .all(|(_, c)| ud_root_proto::reply::APPROVAL_REFUSALS.contains(c)),
        "{got:?}"
    );
}

/// Review P285-C1: every action value systemd takes in system mode, set
/// on the requested unit or on one its restart brings in, is refused as
/// `unit_reboot_action`, an approval refusal, and nothing changes. A
/// unit's hook job mode is still an unsafe dependency, not one.
#[test]
fn service_refuses_every_reboot_or_shutdown_action_for_the_owners_approval() {
    let values = [
        "reboot",
        "reboot-force",
        "reboot-immediate",
        "poweroff",
        "poweroff-force",
        "poweroff-immediate",
        "exit",
        "exit-force",
        "soft-reboot",
        "soft-reboot-force",
        "kexec",
        "kexec-force",
        "halt",
        "halt-force",
        "halt-immediate",
    ];
    for value in values {
        for on_dependency in [false, true] {
            let r = root_or_skip!();
            r.service_fixture();
            let with = |unit: &str| {
                service_block(unit).replace("FailureAction=none", &format!("FailureAction={value}"))
            };
            if on_dependency {
                r.shows(
                    "demo.service",
                    &service_block("demo.service").replace("Wants=\n", "Wants=helper.service\n"),
                );
                r.shows("helper.service", &with("helper.service"));
            } else {
                r.shows("demo.service", &with("demo.service"));
            }
            let o = r.d2b(ID, "service", &["restart", "demo.service"]);
            let code = refused_with(&o).0;
            assert_eq!(
                code,
                Refusal::UnitRebootAction,
                "{value}, on a dependency: {on_dependency}: {o:?}"
            );
            assert!(ud_root_proto::reply::APPROVAL_REFUSALS.contains(&code));
            assert!(!o.changed && !r.p("/stub/service-changed").exists());
        }
    }
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("OnFailureJobMode=fail", "OnFailureJobMode=isolate"),
    );
    let o = r.d2b(ID, "service", &["restart", "demo.service"]);
    let code = refused_with(&o).0;
    assert_eq!(code, Refusal::UnitUnsafeDependency, "{o:?}");
    assert!(!ud_root_proto::reply::APPROVAL_REFUSALS.contains(&code));
}
#[test]
fn service_refuses_shutdown_units_and_aliases() {
    let r = root_or_skip!();
    for name in ud_root_proto::SYSTEMD_SPECIAL_UNITS {
        assert_eq!(
            refused(&r.send(&frame(&act_msg(ID, "service", &["status", name])))),
            Refusal::BadArgument
        );
    }
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("systemd-reboot.service").replace(
            "Names=systemd-reboot.service",
            "Names=systemd-reboot.service demo.service",
        ),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootDependency);
}
#[test]
fn service_stale_incomplete_missing_or_malformed_state_fails_closed() {
    for (from, to) in [
        ("NeedDaemonReload=no", "NeedDaemonReload=yes"),
        ("SuccessAction=none\n", ""),
        ("Wants=\n", ""),
        ("LoadState=loaded", "LoadState=not-found"),
        ("Id=demo.service", "Id=other.service\nNames=other.service"),
        ("ControlGroup=/system.slice/demo.service", "ControlGroup=/"),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(from, to),
        );
        let o = r.d2b(ID, "service", &["status", "demo.service"]);
        assert!(
            o.refused.is_some() && o.service.is_none() && !o.changed,
            "{from}: {o:?}"
        );
        assert!(
            !r.calls("systemctl")
                .iter()
                .any(|c| c.0[0] == "daemon-reload")
        );
    }
}
#[test]
fn service_failure_after_dispatch_records_possible_mutation() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put("stub/service-fails", "");
    let o = r.d2b(ID, "service", &["restart", "demo.service"]);
    assert!(o.changed && o.complete && o.valid());
    assert_eq!(o.refused.unwrap().code, Refusal::ServiceFailed);
}
#[test]
fn service_status_refuses_malformed_socket_data() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put("proc/net/tcp", "not socket data\n");
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::ServiceFailed);
    assert!(o.service.is_none() && !o.changed);
}
#[test]
fn service_argument_patterns_refuse_options_targets_templates_and_extra_args() {
    let r = root_or_skip!();
    for args in [
        vec!["status", "demo.target"],
        vec!["status", "demo@.service"],
        vec!["status", "-demo.service"],
        vec!["reload", "demo.service"],
        vec!["start", "demo.service", "other.service"],
    ] {
        assert_eq!(
            refused(&r.send(&frame(&act_msg(ID, "service", &args)))),
            Refusal::BadArgument
        );
    }
    assert!(r.requests().is_empty());
}
#[test]
fn service_systemctl_ownership_checked_at_admission_and_execution() {
    for execution in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        // Break the shared hard link before changing the fixture.
        let p = r.p("/usr/bin/systemctl");
        let bytes = std::fs::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, bytes).unwrap();
        set_mode(&p, 0o755);
        if execution {
            // Admission's call succeeds; the fake manager changes it before the step.
            // Existing namespace machinery separates a claimed action from its step.
            let a = r.send(&frame(&act_msg(ID, "service", &["start", "demo.service"])));
            assert_eq!(state(&a), State::Started);
            set_mode(&p, 0o777);
            let _ = r.step(
                ID,
                &format!("0::/system.slice/{}\n", ud_root_proto::unit_name(ID)),
            );
            set_mode(&p, 0o755);
            let o = r.status_outcome(ID);
            assert_eq!(o.refused.unwrap().code, Refusal::InsecurePath);
        } else {
            set_mode(&p, 0o777);
            assert_eq!(
                refused(&r.send(&frame(&act_msg(ID, "service", &["start", "demo.service"])))),
                Refusal::InsecurePath
            );
        }
        assert!(!r.p("/stub/service-changed").exists());
    }
}
#[test]
fn deb_inventory_hashes_saved_bytes_and_filters_packages() {
    let r = root_or_skip!();
    let sha = r.saved("demo-tool", "1.0-1", "saved");
    r.saved("demo-other", "2.0-1", "other");
    let o = r.d2b(ID, "deb-inventory", &["demo-tool"]);
    assert!(o.valid() && !o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.saved_debs.unwrap(),
        vec![ud_root_proto::SavedDeb {
            package: "demo-tool".into(),
            version: "1.0-1".into(),
            sha256: sha.clone()
        }]
    );
    let path = r.p(&format!("{STORE}/{sha}.deb"));
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(path, bytes).unwrap();
    let o = r.d2b(ID2, "deb-inventory", &["demo-tool"]);
    assert_eq!(o.saved_debs, Some(vec![]));
    assert!(r.calls("apt-get").is_empty());
}
/// Review P226: `deb-installed` reads dpkg's record of each named package
/// as root, one `dpkg-query --show` with fixed arguments per package, and
/// changes nothing: installed and healthy, half-configured, and unknown
/// to dpkg, each as dpkg says, sorted. Its answer is sealed for its
/// `status` (every root-ns answer is opened so: `read_answer`). Output past
/// the query's 4 KiB bound, or a package of two architectures (two lines),
/// refuses the whole read: never a partial or empty record.
#[test]
fn deb_installed_reads_dpkgs_record_as_root_bounded_and_sealed() {
    use ud_root_proto::InstalledDeb;
    let r = root_or_skip!();
    r.put("stub/dpkg/demo-tool/status", "demo-tool\t1.3.0-1\tii \n");
    r.put("stub/dpkg/demo-half/status", "demo-half\t1.0\tiF \n");
    let o = r.d2b(
        ID,
        "deb-installed",
        &["demo-tool", "demo-half", "demo-gone"],
    );
    assert!(
        o.valid() && !o.changed && o.complete && o.refused.is_none(),
        "{o:?}"
    );
    let got = o.installed.unwrap();
    let deb = |p: &str, st: Option<&str>, v: Option<&str>| InstalledDeb {
        package: p.into(),
        status: st.map(Into::into),
        version: v.map(Into::into),
    };
    assert_eq!(
        got,
        vec![
            deb("demo-gone", None, None),
            deb("demo-half", Some("iF "), Some("1.0")),
            deb("demo-tool", Some("ii "), Some("1.3.0-1")),
        ]
    );
    assert_eq!(got[2].healthy_version(), Some("1.3.0-1"));
    assert_eq!(got[1].healthy_version(), None);
    let queries: Vec<Vec<String>> = r.calls("dpkg-query").into_iter().map(|c| c.0).collect();
    assert_eq!(queries.len(), 3, "{queries:?}");
    for (q, p) in queries.iter().zip(["demo-tool", "demo-half", "demo-gone"]) {
        assert_eq!(q.len(), 3, "{q:?}");
        assert_eq!(q[0], "--show");
        assert!(q[1].starts_with("--showformat="), "{q:?}");
        assert_eq!(q[2], p);
    }
    assert!(r.calls("apt-get").is_empty() && r.calls("dpkg").is_empty());
    r.put(
        "stub/dpkg/demo-big/status",
        &format!("demo-big\t1.0\tii \n{}\n", "x".repeat(5000)),
    );
    r.put(
        "stub/dpkg/demo-two/status",
        "demo-two\t1.0\tii \ndemo-two\t1.0\tii \n",
    );
    let third = "0c".repeat(16);
    for (id, pkg) in [(ID2, "demo-big"), (third.as_str(), "demo-two")] {
        let o = r.d2b(id, "deb-installed", &["demo-tool", pkg]);
        assert!(o.valid() && !o.changed, "{o:?}");
        assert_eq!(
            o.refused.map(|f| f.code),
            Some(Refusal::PackageQueryFailed),
            "{pkg}"
        );
        assert!(o.installed.is_none(), "{pkg}");
    }
}

/// Review P226: `deb-installed`'s arguments are package names in dpkg's
/// grammar, up to 64 of them, each once, checked before anything is
/// claimed: one that looks like an option (`--admindir=…`, `-L…`), an
/// architecture-qualified or upper-case name, or too many are refused,
/// sealed, and nothing is claimed or run.
#[test]
fn deb_installed_refuses_bad_package_names_before_claiming() {
    let r = root_or_skip!();
    let many: Vec<String> = (0..65).map(|i| format!("demo{i}")).collect();
    let cases: Vec<Vec<&str>> = vec![
        vec!["--admindir=/tmp"],
        vec!["-Ldemo-tool"],
        vec!["demo-tool", "--"],
        vec!["demo-tool:amd64"],
        vec!["Demo-tool"],
        vec!["demo-tool", "demo-tool"],
        many.iter().map(String::as_str).collect(),
    ];
    for args in cases {
        // Framed as it is: the desk's encoder would refuse some first.
        let a = r.send(&raw(&act_msg(ID, "deb-installed", &args)));
        assert_eq!(refused(&a), Refusal::BadArgument, "{args:?}");
    }
    assert!(r.requests().is_empty());
    assert!(r.calls("dpkg-query").is_empty());
}

#[test]
fn deb_installed_with_no_package_reads_the_whole_set_in_one_query() {
    use ud_root_proto::InstalledDeb;
    let r = root_or_skip!();
    r.put_db(
        "stub/dpkg-all",
        "demo-tool\t1.3.0-1\tii \ndemo-old\t0.9\trc \ndemo-gone\t\tun \nlibdemo\t2.0\thi \n",
    );
    let o = r.d2b(ID, "deb-installed", &[]);
    assert!(
        o.valid() && !o.changed && o.complete && o.refused.is_none(),
        "{o:?}"
    );
    let deb = |p: &str, st: &str, v: &str| InstalledDeb {
        package: p.into(),
        status: Some(st.into()),
        version: Some(v.into()),
    };
    assert_eq!(
        o.installed.unwrap(),
        vec![
            deb("demo-old", "rc ", "0.9"),
            deb("demo-tool", "ii ", "1.3.0-1"),
            deb("libdemo", "hi ", "2.0"),
        ]
    );
    let queries: Vec<Vec<String>> = r.calls("dpkg-query").into_iter().map(|c| c.0).collect();
    assert_eq!(queries, vec![ALL_QUERY.map(String::from).to_vec()]);
    assert!(r.calls("apt-get").is_empty());
    assert!(
        r.calls("dpkg")
            .iter()
            .all(|c| c.0 == ["--print-architecture"]),
        "{:?}",
        r.calls("dpkg")
    );
    r.put_db(
        "stub/dpkg-all",
        "demo-tool\t1.3.0-1\tii \nlibfoo\t1.0\tii \t\t\t\tlibfoo:i386\n",
    );
    let o = r.d2b(ID2, "deb-installed", &[]);
    assert!(o.valid() && !o.changed, "{o:?}");
    assert_eq!(
        o.refused.map(|f| f.code),
        Some(Refusal::SystemVectorMultiarch)
    );
    assert!(o.installed.is_none());
}

#[test]
fn deb_inventory_missing_or_insecure_store_is_not_an_empty_inventory() {
    for insecure in [false, true] {
        let r = root_or_skip!();
        if insecure {
            r.saved("demo-tool", "1.0-1", "saved");
            set_mode(&r.p(STORE), 0o777);
        }
        let o = r.d2b(ID, "deb-inventory", &["demo-tool"]);
        assert_eq!(
            refused_with(&o),
            (Refusal::InsecurePath, None),
            "insecure: {insecure}: {o:?}"
        );
        assert!(o.saved_debs.is_none() && !o.changed, "{o:?}");
    }
}

/// Audit gap (Task 28c Part D, batch 2): `deb-inventory` past either of
/// its bounds, more than 4096 matching archives or an answer past
/// `MAX_OUTCOME_BYTES`, is refused whole with `deb_inventory_too_large`:
/// never a partial inventory. 4096 short entries are still answered.
#[test]
fn deb_inventory_past_its_bounds_is_refused_whole() {
    use sha2::{Digest, Sha256};
    // A saved archive of `pkg` at `ver` whose bytes are `body`, written as
    // the store keeps one (the `.deb` beside its sidecar); its digest.
    fn keep(r: &Root, pkg: &str, ver: &str, body: &str) -> String {
        let sha = hex(&Sha256::digest(body.as_bytes()));
        let deb = r.p(&format!("{STORE}/{sha}.deb"));
        std::fs::write(&deb, body).unwrap();
        set_mode(&deb, 0o644);
        let side = r.p(&format!("{STORE}/{sha}.json"));
        std::fs::write(
            &side,
            serde_json::json!({"package": pkg, "version": ver, "arch": "all", "sha256": sha, "size": body.len()})
                .to_string(),
        )
        .unwrap();
        set_mode(&side, 0o644);
        sha
    }
    let r = root_or_skip!();
    std::fs::create_dir_all(r.p(STORE)).unwrap();
    set_mode(&r.p(STORE), 0o700);
    for n in 0..4096 {
        keep(&r, "dt", &format!("1-{n}"), &format!("deb {n}"));
    }
    let o = r.d2b(ID, "deb-inventory", &["dt"]);
    assert!(o.refused.is_none() && !o.changed, "{:?}", o.refused);
    assert_eq!(o.saved_debs.as_ref().map(Vec::len), Some(4096));
    keep(&r, "dt", "1-4096", "deb 4096");
    let o = r.d2b(ID2, "deb-inventory", &["dt"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::DebInventoryTooLarge, None),
        "{:?}",
        o.refused
    );
    assert!(o.saved_debs.is_none() && !o.changed);

    // Fewer entries, each as long as the grammar allows: the answer's bytes.
    let r = root_or_skip!();
    std::fs::create_dir_all(r.p(STORE)).unwrap();
    set_mode(&r.p(STORE), 0o700);
    let pkg = format!("d{}", "x".repeat(127));
    for n in 0..1600 {
        let ver = format!("{n:0>128}");
        keep(&r, &pkg, &ver, &format!("long {n}"));
    }
    let o = r.d2b(ID3, "deb-inventory", &[&pkg]);
    assert_eq!(
        refused_with(&o),
        (Refusal::DebInventoryTooLarge, None),
        "{:?}",
        o.refused
    );
    assert!(o.saved_debs.is_none() && !o.changed);
    assert!(r.calls("dpkg").is_empty() && r.calls("apt-get").is_empty());
}

/// Audit gap (Task 28c Part D, batch 2): `compose_unsupported` names the
/// compose file and changes nothing: a service not in the effective
/// configuration (`compose-pull`, nothing pulled), and, for the compose
/// kind of `backup`, a service built locally or without an image reference
/// (the run's manifest unchanged, nothing tagged).
#[test]
fn compose_unsupported_names_the_compose_file_and_changes_nothing() {
    let r = root_or_skip!();
    r.docker_fixture();
    let o = r.d2b(ID, "compose-pull", &[COMPOSE_FILE, "api"]);
    assert_eq!(
        refused_with(&o),
        (Refusal::ComposeUnsupported, Some(COMPOSE_FILE.into())),
        "{o:?}"
    );
    assert!(!o.changed, "{o:?}");
    assert!(
        !r.calls("docker")
            .iter()
            .any(|(a, _)| a.iter().any(|x| x == "pull")),
        "{:?}",
        r.calls("docker")
    );
    for (case, web) in [
        (
            "built locally",
            serde_json::json!({"image": "demo/web:1", "build": {"context": "."}, "deploy": {"replicas": 1}}),
        ),
        (
            "no image reference",
            serde_json::json!({"deploy": {"replicas": 1}}),
        ),
    ] {
        let r = root_or_skip!();
        r.docker_fixture();
        r.put(
            "stub/docker/config.out",
            &serde_json::json!({"name": "stack", "services": {"web": web}}).to_string(),
        );
        let p = r
            .pbackup(ID, None, &[COMPOSE_FILE, "/srv/stack/web.env"])
            .backup
            .unwrap();
        let o = r.d2b(
            ID2,
            "backup",
            &[
                "compose",
                &item_key(),
                &p.manifest_sha256,
                COMPOSE_FILE,
                "web",
            ],
        );
        assert_eq!(
            refused_with(&o),
            (Refusal::ComposeUnsupported, Some(COMPOSE_FILE.into())),
            "{case}: {o:?}"
        );
        assert!(!o.changed, "{case}: {o:?}");
        assert_eq!(r.manifest_sha("run-1"), p.manifest_sha256, "{case}");
        assert!(
            !r.calls("docker")
                .iter()
                .any(|(a, _)| a.iter().any(|x| x == "tag")),
            "{case}"
        );
    }
}

#[test]
fn service_status_reports_bound_udp() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put("proc/net/udp"," sl local_address remote_address st\n 0: 00000000:14E9 00000000:0000 07 0:0 00:0 0 0 0 125 1\n");
    std::os::unix::fs::symlink("socket:[125]", r.p("/proc/101/fd/4")).unwrap();
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.refused.is_none(), "{o:?}");
    let listeners = o.service.unwrap().listeners;
    assert!(
        listeners
            .iter()
            .any(|l| l.protocol == "udp" && l.port == 5353 && l.pid == 101)
    );
}
#[test]
fn service_oversized_report_is_a_durable_refusal() {
    let r = root_or_skip!();
    r.service_fixture();
    let cg = format!("/system.slice/demo.service/{}", "x".repeat(3500));
    r.put("proc/101/cgroup", &format!("0::{cg}\n"));
    let mut table = String::from(" sl local_address remote_address st\n");
    for i in 200..400 {
        table.push_str(&format!(
            " 0: 0100007F:1F90 00000000:0000 0A 0:0 00:0 0 0 0 {i} 1\n"
        ));
        std::os::unix::fs::symlink(format!("socket:[{i}]"), r.p(&format!("/proc/101/fd/{i}")))
            .unwrap();
    }
    r.put("proc/net/tcp", &table);
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert_eq!(
        o.refused.as_ref().unwrap().code,
        Refusal::ServiceReportTooLarge
    );
    assert!(o.valid() && o.service.is_none() && !o.changed);
}

#[test]
fn service_v1_groups_inactive_status_and_dependency_cycles() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put(
        "proc/101/cgroup",
        "1:name=systemd:/system.slice/demo.service\n2:cpu:/elsewhere\n",
    );
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("Wants=\n", "Wants=helper.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service").replace("Wants=\n", "Wants=demo.service\n"),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(o.service.unwrap().listeners.iter().any(|l| l.pid == 101));
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("ActiveState=active", "ActiveState=inactive")
            .replace("SubState=running", "SubState=dead")
            .replace("ControlGroup=/system.slice/demo.service", "ControlGroup="),
    );
    let o = r.d2b(ID2, "service", &["status", "demo.service"]);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(o.service.unwrap().listeners.is_empty());
}

// Review P180: action effects, rather than only outgoing start dependencies.
fn refuses_service_route(property: &str, action: &str) {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("ActiveState=active", "ActiveState=inactive")
            .replace(
                &format!("{property}=\n"),
                &format!("{property}=helper.service\n"),
            ),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &[action, "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed && !r.p("/stub/service-changed").exists());
}
#[test]
fn service_stop_checks_propagates_stop_to() {
    refuses_service_route("PropagatesStopTo", "stop");
}
#[test]
fn service_stop_checks_reverse_required_by() {
    refuses_service_route("RequiredBy", "stop");
}
#[test]
fn service_stop_checks_reverse_bound_by() {
    refuses_service_route("BoundBy", "stop");
}
#[test]
fn service_restart_checks_reverse_consists_of() {
    refuses_service_route("ConsistsOf", "restart");
}
#[test]
fn service_stop_checks_reverse_requisite_of() {
    refuses_service_route("RequisiteOf", "stop");
}
#[test]
fn service_start_checks_both_conflict_directions() {
    for property in ["Conflicts", "ConflictedBy"] {
        refuses_service_route(property, "start");
    }
}
#[test]
fn service_stop_follows_transitive_success_and_failure_start_effects() {
    for event in ["OnSuccess", "OnFailure"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("PropagatesStopTo=\n", "PropagatesStopTo=helper.service\n"),
        );
        r.shows(
            "helper.service",
            &service_block("helper.service")
                .replace(&format!("{event}=\n"), &format!("{event}=after.service\n")),
        );
        r.shows(
            "after.service",
            &service_block("after.service")
                .replace("ConflictedBy=\n", "ConflictedBy=danger.service\n"),
        );
        r.shows(
            "danger.service",
            &service_block("danger.service").replace("FailureAction=none", "FailureAction=reboot"),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed);
    }
}
#[test]
fn service_stop_checks_unneeded_dependency_stop_effects() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("Wants=\n", "Wants=helper.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service")
            .replace("StopWhenUnneeded=no", "StopWhenUnneeded=yes")
            .replace("BoundBy=\n", "BoundBy=danger.service\n"),
    );
    r.shows(
        "danger.service",
        &service_block("danger.service").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["stop", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_effect_closure_refuses_at_count_and_depth_bounds() {
    for count in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        if count {
            let names = (0..4095)
                .map(|i| format!("helper{i}.service"))
                .collect::<Vec<_>>()
                .join(" ");
            r.shows(
                "demo.service",
                &service_block("demo.service").replace(
                    "PropagatesStopTo=\n",
                    &format!("PropagatesStopTo={names}\n"),
                ),
            );
        } else {
            for i in 0..64 {
                let unit = if i == 0 {
                    "demo.service".into()
                } else {
                    format!("helper{i}.service")
                };
                r.shows(
                    &unit,
                    &service_block(&unit).replace(
                        "PropagatesStopTo=\n",
                        &format!("PropagatesStopTo=helper{}.service\n", i + 1),
                    ),
                );
            }
        }
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(
            o.refused.unwrap().code,
            Refusal::UnitCheckLimit,
            "count={count}"
        );
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
}
#[test]
fn service_effect_closure_requires_all_properties_and_refuses_isolation() {
    for from in [
        "PropagatesStopTo=\n",
        "BoundBy=\n",
        "RequiredBy=\n",
        "ConsistsOf=\n",
        "RequisiteOf=\n",
        "Conflicts=\n",
        "ConflictedBy=\n",
        "Requisite=\n",
        "UpheldBy=\n",
        "Upholds=\n",
        "Triggers=\n",
        "OnSuccessJobMode=fail\n",
        "OnFailureJobMode=fail\n",
        "StopWhenUnneeded=no\n",
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(from, ""),
        );
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitQueryFailed, "{from}");
        assert!(!o.changed);
    }
    for property in ["OnSuccessJobMode", "OnFailureJobMode"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace(&format!("{property}=fail"), &format!("{property}=isolate")),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitUnsafeDependency);
        assert!(!o.changed);
    }
}
#[test]
fn service_stop_does_not_start_conflicts() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("PropagatesStopTo=\n", "PropagatesStopTo=helper.service\n")
            .replace("Conflicts=\n", "Conflicts=unrelated.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service").replace("OnSuccess=\n", "OnSuccess=after.service\n"),
    );
    r.shows("after.service", &service_block("after.service"));
    r.shows(
        "unrelated.service",
        &service_block("unrelated.service").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["stop", "demo.service"]);
    assert!(o.complete && o.changed && o.refused.is_none(), "{o:?}");
}
#[test]
fn deb_inventory_archive_read_failure_refuses_without_partial_inventory() {
    let r = root_or_skip!();
    let sha = r.saved("demo-tool", "1.0-1", "saved");
    r.saved("demo-tool", "2.0-1", "other");
    // Inject failure only after the regular archive was opened and checked.
    r.put("hook/fail-sha256-read", &format!("{STORE}/{sha}.deb"));
    let o = r.d2b(ID, "deb-inventory", &["demo-tool"]);
    assert_eq!(o.refused.unwrap().code, Refusal::Io);
    assert!(o.saved_debs.is_none() && !o.changed);
}

#[test]
fn service_stop_checks_upholder_reactivation_effects() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("UpheldBy=\n", "UpheldBy=keeper.service\n")
            .replace("Conflicts=\n", "Conflicts=helper.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["stop", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_reactivation_retains_automatic_restart_lifecycle() {
    for trigger in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        let relation = if trigger { "TriggeredBy" } else { "UpheldBy" };
        let source = if trigger {
            "demo.path"
        } else {
            "keeper.service"
        };
        r.shows(
            "demo.service",
            &graph_block(
                "demo.service",
                "active",
                &[(relation, source), ("ConsistsOf", "helper.service")],
            ),
        );
        r.shows(
            "demo.path",
            &graph_block("demo.path", "active", &[("Unit", "demo.service")]),
        );
        r.shows(
            "helper.service",
            &graph_block("helper.service", "active", &[("Wants", "leaf.target")]),
        );
        r.shows(
            "leaf.target",
            &graph_block("leaf.target", "inactive", &[("Conflicts", "danger.target")]),
        );
        r.shows(
            "danger.target",
            &graph_block("danger.target", "active", &[("SuccessAction", "reboot")]),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
}
/// P187-C1: stopping the controller propagates a stop to the listening
/// `Accept=yes` socket, ordered first; then the controller's success hook
/// starts the socket afresh. A hook start is never redundant, and a later
/// start of a unit the closure also stops is a real start. `hook` is the
/// hook target: the socket itself, or a service that wants it. `chain`
/// lengthens the stop route so the socket's stop is found before, with,
/// or after its later start (the re-queue). Without the stop, a hook
/// target's running dependency stays a redundant start.
#[test]
fn service_ordered_stop_then_hook_start_of_accept_socket_refuses() {
    for (hook, chain, stops) in [
        ("listener.socket", 0, true),
        ("listener.socket", 0, false),
        ("helper.service", 0, true),
        ("helper.service", 1, true),
        ("helper.service", 2, true),
        ("helper.service", 3, true),
        ("helper.service", 0, false),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        let first = if chain == 0 {
            "listener.socket".to_owned()
        } else {
            "mid1.service".to_owned()
        };
        r.shows(
            "controller.service",
            &graph_block(
                "controller.service",
                "active",
                &[
                    ("PropagatesStopTo", if stops { first.as_str() } else { "" }),
                    ("Before", "listener.socket"),
                    ("OnSuccess", hook),
                    ("OnSuccessJobMode", "fail"),
                ],
            ),
        );
        for i in 1..=chain {
            let unit = format!("mid{i}.service");
            let next = if i == chain {
                "listener.socket".to_owned()
            } else {
                format!("mid{}.service", i + 1)
            };
            r.shows(
                &unit,
                &graph_block(&unit, "active", &[("PropagatesStopTo", &next)]),
            );
        }
        r.shows(
            "listener.socket",
            &graph_block(
                "listener.socket",
                "active",
                &[
                    ("Accept", "yes"),
                    ("After", "controller.service"),
                    ("OnSuccessOf", "controller.service"),
                    (
                        "StopPropagatedFrom",
                        if stops { "controller.service" } else { "" },
                    ),
                ],
            ),
        );
        r.shows(
            "helper.service",
            &graph_block(
                "helper.service",
                "active",
                &[
                    ("Wants", "listener.socket"),
                    ("OnSuccessOf", "controller.service"),
                ],
            ),
        );
        // Never queried: no Triggers names a per-connection instance.
        r.shows(
            "listener@.service",
            &graph_block(
                "listener@.service",
                "inactive",
                &[("FailureAction", "reboot")],
            ),
        );
        let o = r.d2b(ID, "service", &["stop", "controller.service"]);
        let refused = stops || hook == "listener.socket";
        assert_eq!(
            o.refused.map(|f| f.code),
            refused.then_some(Refusal::UnitSocketAcceptUnsupported),
            "{hook} {chain} {stops}"
        );
        assert_eq!(o.changed, !refused);
        if !refused {
            assert!(r.p("stub/service-changed").exists());
        }
    }
}
/// Controller, hook helper, the socket's canonical id, the spellings its
/// stop and the helper's start use, and the helper's wants-chain length.
type StopHookCase = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    usize,
);
/// P189-C1: starting an unneeded controller (`StopWhenUnneeded=yes`, no
/// default dependencies) lets it stop again; its `PropagatesStopTo=` stops
/// the listening `Accept=yes` socket first, and its `OnSuccess=` helper
/// then wants the socket, which starts it afresh. Rule 1: a stop anywhere
/// in the closure makes that start real, by canonical identity, whatever
/// the order found (`chain` 0: the start first, then re-queued; 1: the stop
/// first) or the spelling (alias either way round, instance units).
/// Without the propagation, the socket's start stays redundant and passes.
#[test]
fn service_unneeded_stop_then_hook_dependency_restarts_accept_socket() {
    let cases: [StopHookCase; 6] = [
        (
            "controller.service",
            "helper.service",
            "listener.socket",
            "listener.socket",
            "listener.socket",
            0,
        ),
        (
            "controller.service",
            "helper.service",
            "listener.socket",
            "listener.socket",
            "listener.socket",
            1,
        ),
        (
            "controller.service",
            "helper.service",
            "listener.socket",
            "listener.socket",
            "listener-alias.socket",
            0,
        ),
        (
            "controller.service",
            "helper.service",
            "listener.socket",
            "listener-alias.socket",
            "listener.socket",
            1,
        ),
        (
            "controller@a.service",
            "helper@a.service",
            "listener@a.socket",
            "listener@a.socket",
            "listener@a.socket",
            0,
        ),
        (
            "controller@a.service",
            "helper@a.service",
            "listener@a.socket",
            "listener@a.socket",
            "listener@a.socket",
            1,
        ),
    ];
    for (controller, helper, socket, stop_as, start_as, chain) in cases {
        for propagates in [true, false] {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                controller,
                &graph_block(
                    controller,
                    "inactive",
                    &[
                        ("StopWhenUnneeded", "yes"),
                        ("PropagatesStopTo", if propagates { stop_as } else { "" }),
                        ("Before", stop_as),
                        ("OnSuccess", helper),
                        ("OnSuccessJobMode", "fail"),
                    ],
                ),
            );
            r.shows(
                helper,
                &graph_block(
                    helper,
                    "inactive",
                    &[
                        ("Wants", if chain == 0 { start_as } else { "mid.service" }),
                        ("OnSuccessOf", controller),
                    ],
                ),
            );
            r.shows(
                "mid.service",
                &graph_block("mid.service", "active", &[("Wants", start_as)]),
            );
            let names = if stop_as == start_as {
                socket.to_owned()
            } else {
                format!("{socket} listener-alias.socket")
            };
            let block = graph_block(
                socket,
                "active",
                &[
                    ("Names", &names),
                    ("Accept", "yes"),
                    ("After", controller),
                    (
                        "StopPropagatedFrom",
                        if propagates { controller } else { "" },
                    ),
                ],
            );
            r.shows(socket, &block);
            if stop_as != start_as {
                r.shows("listener-alias.socket", &block);
            }
            // Never queried: no Triggers names a per-connection instance.
            r.shows(
                "listener@.service",
                &graph_block(
                    "listener@.service",
                    "inactive",
                    &[("FailureAction", "reboot")],
                ),
            );
            let o = r.d2b(ID, "service", &["start", controller]);
            let case = format!("{controller} {stop_as} {start_as} {chain} {propagates}");
            assert_eq!(
                o.refused.map(|f| f.code),
                propagates.then_some(Refusal::UnitSocketAcceptUnsupported),
                "{case}"
            );
            assert_eq!(o.changed, !propagates, "{case}");
            assert_eq!(r.p("stub/service-changed").exists(), !propagates, "{case}");
        }
    }
}
/// P187: a hook target is never a redundant start, so a running device
/// named by a hook refuses; a running service named by a hook gets its
/// lifecycle and passes when it is safe.
#[test]
fn service_hook_start_of_running_device_refuses() {
    for target in ["dev-sdz1.device", "helper.service"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[("OnFailure", target)]),
        );
        r.shows(target, &graph_block(target, "active", &[]));
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        let device = target.ends_with(".device");
        assert_eq!(
            o.refused.map(|f| f.code),
            device.then_some(Refusal::UnitDeviceUnsupported),
            "{target}"
        );
        assert_eq!(o.changed, !device);
    }
}
/// P187: the stop propagates to a listening `Accept=yes` socket; the
/// service's timer later fires and starts the service again, which starts
/// the socket it requires afresh. Without the stop, that start is redundant.
#[test]
fn service_stop_then_trigger_reactivation_restarts_stopped_socket() {
    for stops in [true, false] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block(
                "demo.service",
                "active",
                &[
                    ("Requires", "listener.socket"),
                    ("After", "listener.socket"),
                    (
                        "PropagatesStopTo",
                        if stops { "listener.socket" } else { "" },
                    ),
                    ("TriggeredBy", "demo.timer"),
                ],
            ),
        );
        r.shows(
            "demo.timer",
            &graph_block("demo.timer", "active", &[("Unit", "demo.service")]),
        );
        r.shows(
            "listener.socket",
            &graph_block(
                "listener.socket",
                "active",
                &[("Accept", "yes"), ("RequiredBy", "demo.service")],
            ),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(
            o.refused.map(|f| f.code),
            stops.then_some(Refusal::UnitSocketAcceptUnsupported),
            "{stops}"
        );
        assert_eq!(o.changed, !stops);
    }
}
#[test]
fn service_start_checks_bound_by_on_failure_and_hook_job_modes() {
    refuses_service_route("BoundBy", "start");
    for mode in [
        "isolate",
        "flush",
        "ignore-dependencies",
        "ignore-requirements",
        "unknown",
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("OnSuccess=\n", "OnSuccess=helper.service\n")
                .replace("OnSuccessJobMode=fail", &format!("OnSuccessJobMode={mode}")),
        );
        r.shows("helper.service", &service_block("helper.service"));
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitUnsafeDependency);
        assert!(!o.changed);
    }
}

// Owner decision 44: passive special-boot target files and vendor links.
const BOOT_TARGETS: [&str; 3] = [
    "system-update.target",
    "storage-target-mode.target",
    "initrd.target",
];
const BOOT_FILES: [(&str, &str); 6] = [
    (
        "system-update.target",
        "[Unit]\nWants=system-update-cleanup.service\n",
    ),
    (
        "storage-target-mode.target",
        "[Unit]\nWants=systemd-storagetm.service\n",
    ),
    ("initrd.target", "[Unit]\nDescription=Initial boot\n"),
    (
        "system-update-cleanup.service",
        "[Unit]\nSuccessAction=reboot\n",
    ),
    (
        "systemd-storagetm.service",
        "[Unit]\nSuccessAction=reboot-force\n",
    ),
    (
        "systemd-battery-check.service",
        "[Unit]\nFailureAction=poweroff-force\n",
    ),
];
const BOOT_LINK: &str = "/usr/lib/systemd/system/initrd.target.wants/systemd-battery-check.service";
fn boot_systemd(r: &Root) -> String {
    let paths: Vec<_> = BOOT_FILES
        .iter()
        .map(|(n, _)| format!("/usr/lib/systemd/system/{n}"))
        .collect();
    for ((_, body), path) in BOOT_FILES.iter().zip(&paths) {
        r.put(path, body);
    }
    r.link(BOOT_LINK, "../systemd-battery-check.service");
    let regular: Vec<_> = paths.iter().map(String::as_str).collect();
    let mut own = regular.clone();
    own.push(BOOT_LINK);
    r.installed("systemd", "257.1-1", &own);
    r.md5sums("systemd", &regular);
    let mut entries: Vec<_> = BOOT_FILES
        .iter()
        .zip(&paths)
        .map(|((_, body), path)| T::F(path.trim_start_matches('/'), body))
        .collect();
    entries.push(T::L(
        BOOT_LINK.trim_start_matches('/'),
        "../systemd-battery-check.service",
    ));
    r.deb("systemd", "257.2-1", &entries)
}
#[test]
fn decision44_systemd_targets_and_vendor_link_are_planned_and_pass_live() {
    let r = root_or_skip!();
    let deb = boot_systemd(&r);
    assert_eq!(
        passed(&plan_systemd(&r, &deb))["units"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    for (name, dep) in BOOT_TARGETS.into_iter().zip([
        "system-update-cleanup.service",
        "systemd-storagetm.service",
        "systemd-battery-check.service",
    ]) {
        r.shows(name, &block(name, &[("Wants", dep)]));
    }
    assert_eq!(passed(&r.live(&BOOT_TARGETS))["shown"], 3);
    // The installed-only path is used for trigger recipients and repairs.
    assert!(
        r.plan(&[("systemd", Some("257.1-1"), None)], &[])
            .get("ok")
            .is_some()
    );
}
#[test]
fn decision44_drop_ins_remain_checked_for_each_target() {
    for name in BOOT_TARGETS {
        let r = root_or_skip!();
        let deb = boot_systemd(&r);
        let path = format!("/etc/systemd/system/{name}.d/local.conf");
        r.put(&path, "[Unit]\nWants=demo-helper.service\n");
        assert_eq!(code(&plan_systemd(&r, &deb)), "unit_special_drop_in");
        r.shows(name, &block(name, &[("DropInPaths", &path)]));
        assert_eq!(code(&r.live(&[name])), "unit_special_drop_in");
    }
}
#[test]
fn decision44_other_package_dependencies_are_never_exempt() {
    for name in BOOT_TARGETS {
        let r = root_or_skip!();
        boot_systemd(&r);
        let text = format!("[Unit]\nWants={name}\n");
        assert_eq!(
            code(&r.plan_new(
                "demo-tool",
                &[T::F("usr/lib/systemd/system/demo.service", &text)]
            )),
            "unit_reboot_dependency"
        );
        r.put("/etc/systemd/system/demo.service.d/local.conf", &text);
        assert_eq!(
            code(&r.plan_new(
                "demo-tool",
                &[T::F(
                    "usr/lib/systemd/system/demo.service",
                    "[Unit]\nDescription=Demo\n"
                )]
            )),
            "unit_reboot_dependency"
        );
        r.shows("demo.service", &block("demo.service", &[("Wants", name)]));
        r.shows(name, &block(name, &[]));
        assert_eq!(code(&r.live(&["demo.service"])), "unit_reboot_dependency");
    }
}
#[test]
fn decision44_foreign_or_etc_enablement_entries_still_refuse() {
    for suffix in ["wants", "requires"] {
        for local in [false, true] {
            let r = root_or_skip!();
            let deb = boot_systemd(&r);
            let dir = if local {
                "/etc/systemd/system"
            } else {
                "/usr/lib/systemd/system"
            };
            let path = format!("{dir}/initrd.target.{suffix}/systemd-storagetm.service");
            r.link(&path, "../systemd-storagetm.service");
            r.installed("demo-other", "1.0", &[&path]);
            assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_dependency");
            r.shows("initrd.target", &block("initrd.target", &[]));
            assert_eq!(code(&r.live(&["initrd.target"])), "unit_reboot_dependency");
        }
        let r = root_or_skip!();
        boot_systemd(&r);
        let path =
            format!("/usr/lib/systemd/system/initrd.target.{suffix}/systemd-storagetm.service");
        assert_eq!(
            code(&r.plan_new(
                "demo-other",
                &[T::L(
                    path.trim_start_matches('/'),
                    "../systemd-storagetm.service"
                )]
            )),
            "unit_reboot_dependency"
        );
    }
}
#[test]
fn decision44_modified_or_unowned_vendor_links_and_payloads_are_not_exempt() {
    for change in ["link", "owner", "parent", "target"] {
        let r = root_or_skip!();
        let deb = boot_systemd(&r);
        match change {
            "link" => {
                std::fs::remove_file(r.p(BOOT_LINK)).unwrap();
                r.link(BOOT_LINK, "../systemd-storagetm.service");
            }
            "owner" => {
                let paths: Vec<_> = BOOT_FILES
                    .iter()
                    .map(|(n, _)| format!("/usr/lib/systemd/system/{n}"))
                    .collect();
                r.installed(
                    "systemd",
                    "257.1-1",
                    &paths.iter().map(String::as_str).collect::<Vec<_>>(),
                );
            }
            "parent" => r.put(
                "/usr/lib/systemd/system/initrd.target",
                "[Unit]\nDescription=Locally changed\n",
            ),
            _ => r.put(
                "/usr/lib/systemd/system/systemd-battery-check.service",
                "[Unit]\nDescription=Locally changed\n",
            ),
        }
        assert_eq!(
            code(&plan_systemd(&r, &deb)),
            "unit_reboot_dependency",
            "{change}"
        );
    }
}
#[test]
fn decision44_candidate_link_needs_systemds_own_regular_payloads() {
    for package in ["systemd", "demo-other"] {
        let r = root_or_skip!();
        let v = r.plan_new(
            package,
            &[T::L(
                BOOT_LINK.trim_start_matches('/'),
                "../systemd-battery-check.service",
            )],
        );
        assert_eq!(code(&v), "unit_reboot_dependency", "{package}");
    }
}
#[test]
fn decision44_service_refuses_target_names_and_service_aliases() {
    for name in BOOT_TARGETS {
        let r = root_or_skip!();
        assert_eq!(
            refused(&r.send(&frame(&act_msg(ID, "service", &["status", name])))),
            Refusal::BadArgument
        );
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("Names=demo.service", &format!("Names=demo.service {name}")),
        );
        let o = r.d2b(ID2, "service", &["restart", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootDependency);
        assert!(!o.changed);
    }
}

// Review P181: verification jobs and every activation's possible exit.
#[test]
fn service_start_checks_requisite_verification_timeout() {
    for action in ["start", "restart"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("Wants=\n", "Wants=slow.service\n")
                .replace("Requisite=\n", "Requisite=ready.service\n"),
        );
        r.shows("slow.service", &service_block("slow.service"));
        // The fake does not run jobs or timers. The real ordered verify-active
        // timeout scenario (including DefaultDependencies=no) is a VM check.
        r.shows(
            "ready.service",
            &format!(
                "{}JobTimeoutUSec=1s\nDefaultDependencies=no\n",
                service_block("ready.service")
                    .replace("After=\n", "After=slow.service\n")
                    .replace("ActiveState=active", "ActiveState=inactive")
                    .replace("JobTimeoutAction=none", "JobTimeoutAction=reboot")
            ),
        );
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
}
#[test]
fn service_hook_activation_checks_transitive_requisite() {
    for event in ["OnSuccess", "OnFailure"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace(&format!("{event}=\n"), &format!("{event}=helper.service\n")),
        );
        r.shows(
            "helper.service",
            &service_block("helper.service").replace("Requisite=\n", "Requisite=ready.service\n"),
        );
        r.shows(
            "ready.service",
            &service_block("ready.service")
                .replace("JobTimeoutAction=none", "JobTimeoutAction=reboot"),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed);
    }
}
#[test]
fn service_hook_activation_checks_automatic_unneeded_stop() {
    // `status` no longer walks the closure (PLAN Task 33 Batch 3).
    {
        let action = "stop";
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace("OnSuccess=\n", "OnSuccess=helper.service\n"),
        );
        r.shows(
            "helper.service",
            &service_block("helper.service")
                .replace("ActiveState=active", "ActiveState=inactive")
                .replace("StopWhenUnneeded=no", "StopWhenUnneeded=yes")
                .replace("PropagatesStopTo=\n", "PropagatesStopTo=danger.service\n"),
        );
        r.shows(
            "danger.service",
            &service_block("danger.service").replace("SuccessAction=none", "SuccessAction=reboot"),
        );
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
}
#[test]
fn service_start_exit_cleans_up_dependencies() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("ActiveState=active", "ActiveState=inactive")
            .replace("Requires=\n", "Requires=helper.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service")
            .replace("StopWhenUnneeded=no", "StopWhenUnneeded=yes")
            .replace("BoundBy=\n", "BoundBy=danger.service\n"),
    );
    r.shows(
        "danger.service",
        &service_block("danger.service").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_activation_may_stop_without_stop_when_unneeded() {
    // The conservative rule applies both to real starts and verify-active
    // jobs, even with StopWhenUnneeded=no and no unsafe action on that unit.
    for requisite in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        let at = if requisite {
            "ready.service"
        } else {
            "demo.service"
        };
        if requisite {
            r.shows(
                "demo.service",
                &service_block("demo.service").replace("Requisite=\n", "Requisite=ready.service\n"),
            );
        }
        r.shows(
            at,
            &service_block(at)
                .replace("ActiveState=active", "ActiveState=inactive")
                .replace("PropagatesStopTo=\n", "PropagatesStopTo=danger.service\n"),
        );
        r.shows(
            "danger.service",
            &service_block("danger.service")
                .replace("JobTimeoutAction=none", "JobTimeoutAction=reboot"),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed);
    }
}
#[test]
fn service_safe_activation_and_verification_cycle_passes() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace("Requisite=\n", "Requisite=ready.service\n")
            .replace("Wants=\n", "Wants=helper.service\n"),
    );
    r.shows(
        "ready.service",
        &service_block("ready.service").replace("Requisite=\n", "Requisite=demo.service\n"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service").replace("BoundBy=\n", "BoundBy=demo.service\n"),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert!(o.complete && o.changed && o.refused.is_none(), "{o:?}");
    assert!(
        r.calls("systemctl")
            .iter()
            .any(|c| c.0 == strings(&["start", "--job-mode=fail", "--", "demo.service"]))
    );
}
#[test]
fn service_requisite_requires_loaded_complete_non_special_view() {
    for (from, to, refusal) in [
        (
            "LoadState=loaded",
            "LoadState=not-found",
            Refusal::UnitQueryFailed,
        ),
        (
            "NeedDaemonReload=no",
            "NeedDaemonReload=yes",
            Refusal::UnitViewStale,
        ),
        ("JobTimeoutAction=none\n", "", Refusal::UnitQueryFailed),
        (
            "Names=ready.service",
            "Names=ready.service initrd.target",
            Refusal::UnitRebootDependency,
        ),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace("Requisite=\n", "Requisite=ready.service\n"),
        );
        r.shows(
            "ready.service",
            &service_block("ready.service").replace(from, to),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, refusal, "{from}");
        assert!(!o.changed);
    }
}

// Review P182: the vendor-link proof must survive dpkg redirections and
// pending metadata changes, including checks made after the package step.
const BOOT_PROOF: [&str; 3] = [
    BOOT_LINK,
    "/usr/lib/systemd/system/initrd.target",
    "/usr/lib/systemd/system/systemd-battery-check.service",
];
fn boot_diversion(r: &Root, path: &str, annotation: &str) {
    let list = std::fs::read_to_string(r.p("stub/dpkg/systemd/list")).unwrap();
    // Use merged-/usr's other spelling to exercise canonical attribution.
    r.put(
        "stub/dpkg/systemd/list",
        &list.replace(
            &format!("{path}\n"),
            &format!(
                "{}\n{annotation} /opt/demo-diverted\n",
                path.replacen("/usr/lib/", "/lib/", 1)
            ),
        ),
    );
}
#[test]
fn decision44_diversion_annotations_refuse_installed_and_live_proof() {
    for path in BOOT_PROOF {
        for annotation in [
            "locally diverted to:",
            "diverted by demo-other to:",
            "package diverts others to:",
        ] {
            let r = root_or_skip!();
            boot_systemd(&r);
            boot_diversion(&r, path, annotation);
            assert_eq!(
                code(&r.plan(&[("systemd", Some("257.1-1"), None)], &[])),
                "unit_reboot_dependency",
                "{path} {annotation}"
            );
            r.shows("initrd.target", &block("initrd.target", &[]));
            assert_eq!(
                code(&r.live(&["initrd.target"])),
                "unit_reboot_dependency",
                "{path} {annotation}"
            );
        }
    }
}
#[test]
fn decision44_diversion_annotations_refuse_candidate_proof() {
    for path in BOOT_PROOF {
        let r = root_or_skip!();
        let deb = boot_systemd(&r);
        boot_diversion(&r, path, "diverted by demo-other to:");
        // Isolate candidate attribution: there is no installed link to reject.
        std::fs::remove_file(r.p(BOOT_LINK)).unwrap();
        assert_eq!(
            code(&plan_systemd(&r, &deb)),
            "unit_reboot_dependency",
            "{path}"
        );
    }
}
#[test]
fn decision44_new_candidate_paths_check_diversion_database() {
    for path in BOOT_PROOF {
        for destination in [false, true] {
            let r = root_or_skip!();
            let deb = boot_systemd(&r);
            std::fs::remove_file(r.p(BOOT_LINK)).unwrap();
            // Candidate path need not be mentioned by the installed file list.
            r.put("stub/dpkg/systemd/list", "/.\n");
            let path = path.replacen("/usr/lib/", "/lib/", 1);
            let pair = if destination {
                format!("/opt/demo-original\n{path}")
            } else {
                format!("{path}\n/opt/demo-diverted")
            };
            r.put("/var/lib/dpkg/diversions", &format!("{pair}\ndemo-other\n"));
            // Review P247-C4 refuses a diversion from or to the unit
            // directories that names the set's path, before the proof.
            assert_eq!(code(&plan_systemd(&r, &deb)), "unit_link_unsupported");
        }
    }
}
#[test]
fn decision44_pending_statoverrides_refuse_before_installation() {
    for path in BOOT_PROOF {
        for merged in [false, true] {
            let r = root_or_skip!();
            let deb = boot_systemd(&r);
            let spelling = if merged {
                path.replacen("/usr/lib/", "/lib/", 1)
            } else {
                path.to_owned()
            };
            // Current metadata and hashes are still acceptable; only the
            // pending dpkg override would change them during installation.
            r.put(
                "/var/lib/dpkg/statoverride",
                &format!("demo-account root 0755 {spelling}\n"),
            );
            assert_eq!(
                code(&r.plan(&[("systemd", Some("257.1-1"), None)], &[])),
                "unit_reboot_dependency"
            );
            r.shows("initrd.target", &block("initrd.target", &[]));
            assert_eq!(code(&r.live(&["initrd.target"])), "unit_reboot_dependency");
            std::fs::remove_file(r.p(BOOT_LINK)).unwrap();
            assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_dependency");
        }
    }
}
#[test]
fn decision44_live_redirected_dependency_directory_is_not_exempt() {
    let r = root_or_skip!();
    boot_systemd(&r);
    let directory = "/usr/lib/systemd/system/initrd.target.wants";
    std::fs::remove_file(r.p(BOOT_LINK)).unwrap();
    std::fs::remove_dir(r.p(directory)).unwrap();
    r.link(
        "/opt/demo/initrd.target.wants/systemd-battery-check.service",
        "../systemd-battery-check.service",
    );
    r.put(
        "/opt/demo/systemd-battery-check.service",
        "[Unit]\nSuccessAction=reboot\n",
    );
    r.link(directory, "/opt/demo/initrd.target.wants");
    r.shows("initrd.target", &block("initrd.target", &[]));
    assert_eq!(code(&r.live(&["initrd.target"])), "unit_reboot_dependency");
}
#[test]
fn decision44_installed_and_candidate_payloads_can_differ() {
    let r = root_or_skip!();
    boot_systemd(&r);
    let bodies: Vec<_> = BOOT_FILES
        .iter()
        .map(|(_, body)| format!("{body}Description=Candidate revision\n"))
        .collect();
    let paths: Vec<_> = BOOT_FILES
        .iter()
        .map(|(name, _)| format!("usr/lib/systemd/system/{name}"))
        .collect();
    let mut entries: Vec<_> = paths.iter().zip(&bodies).map(|(p, b)| T::F(p, b)).collect();
    entries.push(T::L(
        BOOT_LINK.trim_start_matches('/'),
        "../systemd-battery-check.service",
    ));
    let deb = r.deb("systemd", "257.2-1", &entries);
    passed(&plan_systemd(&r, &deb));
    for (path, body) in paths.iter().zip(&bodies) {
        r.put(path, body);
    }
    let paths: Vec<_> = paths.iter().map(|p| format!("/{p}")).collect();
    r.md5sums(
        "systemd",
        &paths.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    r.shows("initrd.target", &block("initrd.target", &[]));
    passed(&r.live(&["initrd.target"]));
}
#[test]
fn decision44_unreadable_or_malformed_diversions_refuse_proof() {
    for malformed in [
        "/original\n",
        "/original\n/destination\ndemo-other",
        "/original\n/destination\n!bad!\n",
        "symlink",
    ] {
        let r = root_or_skip!();
        let deb = boot_systemd(&r);
        if malformed == "symlink" {
            r.put("/opt/demo-diversions", "");
            r.link("/var/lib/dpkg/diversions", "/opt/demo-diversions");
        } else {
            r.put("/var/lib/dpkg/diversions", malformed);
        }
        assert_eq!(
            code(&plan_systemd(&r, &deb)),
            "package_query_failed",
            "{malformed}"
        );
    }
}

// Owner decision 54: systemd's sleep units. A suspended host is down until
// someone wakes it, as after a shutdown.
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
/// The four sleep targets with a service, and that service.
const SLEEP_PAIRS: [(&str, &str); 4] = [
    ("suspend.target", "systemd-suspend.service"),
    ("hibernate.target", "systemd-hibernate.service"),
    ("hybrid-sleep.target", "systemd-hybrid-sleep.service"),
    (
        "suspend-then-hibernate.target",
        "systemd-suspend-then-hibernate.service",
    ),
];
/// A sleep unit's file as systemd 257 ships it (Debian 13): no action, but
/// each target requires its service and each service requires
/// `sleep.target`, so only the passive exemption lets these files pass.
fn sleep_file(name: &str) -> String {
    if name == "sleep.target" {
        return "[Unit]\nDescription=Sleep\nDocumentation=man:systemd.special(7)\nDefaultDependencies=no\nRefuseManualStart=yes\nStopWhenUnneeded=yes\n".into();
    }
    if let Some((_, service)) = SLEEP_PAIRS.iter().find(|(t, _)| *t == name) {
        return format!(
            "[Unit]\nDescription=Sleep state\nDocumentation=man:systemd.special(7)\nDefaultDependencies=no\nRequires={service}\nAfter={service}\nStopWhenUnneeded=yes\n"
        );
    }
    let verb = name
        .strip_prefix("systemd-")
        .and_then(|n| n.strip_suffix(".service"))
        .unwrap();
    format!(
        "[Unit]\nDescription=System sleep\nDefaultDependencies=no\nRequires=sleep.target\nAfter=sleep.target\n\n[Service]\nType=oneshot\nExecStart=/usr/lib/systemd/systemd-sleep {verb}\n"
    )
}
/// What `systemctl show` reads for a stock sleep unit.
fn sleep_block(name: &str) -> String {
    let requires = if name == "sleep.target" {
        String::new()
    } else if let Some((_, service)) = SLEEP_PAIRS.iter().find(|(t, _)| *t == name) {
        (*service).to_owned()
    } else {
        "sleep.target system.slice".to_owned()
    };
    block(name, &[("Requires", &requires)])
}
/// systemd 257.1-1 installed with the nine sleep units unmodified and in
/// its `md5sums`; 257.2-1 downloaded with the same files.
fn sleep_systemd(r: &Root) -> String {
    let paths: Vec<String> = SLEEP_UNITS
        .iter()
        .map(|n| format!("/usr/lib/systemd/system/{n}"))
        .collect();
    let texts: Vec<String> = SLEEP_UNITS.iter().map(|n| sleep_file(n)).collect();
    for (path, text) in paths.iter().zip(&texts) {
        r.put(path, text);
    }
    let own: Vec<&str> = paths.iter().map(String::as_str).collect();
    r.installed("systemd", "257.1-1", &own);
    r.md5sums("systemd", &own);
    let entries: Vec<T<'_>> = paths
        .iter()
        .zip(&texts)
        .map(|(p, t)| T::F(p.trim_start_matches('/'), t))
        .collect();
    r.deb("systemd", "257.2-1", &entries)
}
#[test]
fn decision54_stock_sleep_units_do_not_block_a_systemd_update() {
    let r = root_or_skip!();
    let deb = sleep_systemd(&r);
    let mut want: Vec<&str> = SLEEP_UNITS.to_vec();
    want.sort_unstable();
    assert_eq!(
        passed(&plan_systemd(&r, &deb))["units"],
        serde_json::json!(want)
    );
    for name in SLEEP_UNITS {
        r.shows(name, &sleep_block(name));
    }
    assert_eq!(passed(&r.live(&SLEEP_UNITS))["shown"], 9);
    // The installed-only path (trigger recipients and repairs).
    passed(&r.plan(&[("systemd", Some("257.1-1"), None)], &[]));
    // A drop-in that changes neither an action nor a dependency (a common
    // override) keeps the exemption.
    for name in SLEEP_UNITS {
        let path = format!("/etc/systemd/system/{name}.d/local.conf");
        r.put(
            &path,
            "[Service]\nEnvironment=SYSTEMD_SLEEP_FREEZE_USER_SESSIONS=false\n",
        );
        r.shows(
            name,
            &sleep_block(name).replace("DropInPaths=\n", &format!("DropInPaths={path}\n")),
        );
    }
    passed(&plan_systemd(&r, &deb));
    assert_eq!(passed(&r.live(&SLEEP_UNITS))["shown"], 9);
}
/// `grub-common`'s unit as Debian 13 ships it: ordered after the sleep
/// targets and enabled into them, which pulls nothing in.
const GRUB_COMMON: &str = "[Unit]\nDescription=Record successful boot for GRUB\nAfter=suspend.target hibernate.target hybrid-sleep.target suspend-then-hibernate.target\nConditionPathExists=/boot/grub/grub.cfg\n\n[Service]\nType=oneshot\nRestart=no\nExecStart=grub-editenv /boot/grub/grubenv unset recordfail\n\n[Install]\nWantedBy=multi-user.target suspend.target hibernate.target hybrid-sleep.target suspend-then-hibernate.target\n";
#[test]
fn decision54_enabled_grub_common_passes_both_updates() {
    let r = root_or_skip!();
    let deb = sleep_systemd(&r);
    let unit = "/usr/lib/systemd/system/grub-common.service";
    r.put(unit, GRUB_COMMON);
    r.installed("grub-common", "2.12-9", &[unit]);
    for (target, _) in SLEEP_PAIRS {
        r.link(
            &format!("/etc/systemd/system/{target}.wants/grub-common.service"),
            unit,
        );
    }
    r.shows(
        "grub-common.service",
        &block(
            "grub-common.service",
            &[("Requires", "system.slice sysinit.target")],
        ),
    );
    for u in ["system.slice", "sysinit.target"] {
        r.shows(u, &block(u, &[]));
    }
    // A `systemd` update: the enablement entries are followed as ordinary
    // dependencies of the sleep targets, and grub-common.service is safe.
    passed(&plan_systemd(&r, &deb));
    for name in SLEEP_UNITS {
        r.shows(name, &sleep_block(name));
    }
    passed(&r.live(&SLEEP_UNITS));
    // A `grub-common` update: ordering and `WantedBy=` are not dependencies.
    let g = r.deb(
        "grub-common",
        "2.12-10",
        &[T::F(
            "usr/lib/systemd/system/grub-common.service",
            GRUB_COMMON,
        )],
    );
    passed(&r.plan(
        &[("grub-common", Some("2.12-9"), Some("2.12-10"))],
        &[("grub-common", "2.12-10", &g)],
    ));
    passed(&r.live(&["grub-common.service"]));
}
#[test]
fn decision54_masked_sleep_targets_do_not_block_a_systemd_update() {
    // `systemctl mask` of the sleep targets, as servers often have it.
    let r = root_or_skip!();
    let deb = sleep_systemd(&r);
    let masked = [
        "sleep.target",
        "suspend.target",
        "hibernate.target",
        "hybrid-sleep.target",
    ];
    for name in masked {
        r.link(&format!("/etc/systemd/system/{name}"), "/dev/null");
    }
    passed(&plan_systemd(&r, &deb));
    for name in SLEEP_UNITS {
        let block = if masked.contains(&name) {
            sleep_block(name)
                .replace("LoadState=loaded", "LoadState=masked")
                .replace(
                    &format!("FragmentPath=/usr/lib/systemd/system/{name}"),
                    &format!("FragmentPath=/etc/systemd/system/{name}"),
                )
        } else {
            sleep_block(name)
        };
        r.shows(name, &block);
    }
    passed(&r.live(&SLEEP_UNITS));
}
#[test]
fn decision54_modified_sleep_unit_is_not_exempt() {
    for (target, service) in SLEEP_PAIRS {
        let r = root_or_skip!();
        let deb = sleep_systemd(&r);
        // Changed after dpkg recorded it: judged like any unit file, so its
        // stock `Requires=` of a sleep unit refuses.
        let path = format!("/usr/lib/systemd/system/{target}");
        r.put(
            &path,
            &format!("{}Description=Locally changed\n", sleep_file(target)),
        );
        assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_dependency");
        r.shows(target, &sleep_block(target));
        assert_eq!(code(&r.live(&[target])), "unit_reboot_dependency");
        let r = root_or_skip!();
        let deb = sleep_systemd(&r);
        r.put(
            &format!("/usr/lib/systemd/system/{service}"),
            &format!(
                "{}\n[Unit]\nDescription=Locally changed\n",
                sleep_file(service)
            ),
        );
        assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_dependency");
    }
}
#[test]
fn decision54_drop_ins_remain_checked_for_each_sleep_unit() {
    for name in SLEEP_UNITS {
        let r = root_or_skip!();
        let deb = sleep_systemd(&r);
        let path = format!("/etc/systemd/system/{name}.d/local.conf");
        r.put(&path, "[Unit]\nWants=demo-helper.service\n");
        assert_eq!(code(&plan_systemd(&r, &deb)), "unit_special_drop_in");
        r.shows(
            name,
            &sleep_block(name).replace("DropInPaths=\n", &format!("DropInPaths={path}\n")),
        );
        assert_eq!(code(&r.live(&[name])), "unit_special_drop_in");
        r.put(&path, "[Unit]\nFailureAction=reboot\n");
        assert_eq!(code(&plan_systemd(&r, &deb)), "unit_reboot_action");
    }
}
#[test]
fn decision54_other_package_dependencies_on_sleep_units_are_never_exempt() {
    for name in SLEEP_UNITS {
        let r = root_or_skip!();
        sleep_systemd(&r);
        for property in ["Wants", "Requires", "OnFailure"] {
            let text = format!("[Unit]\n{property}={name}\n");
            assert_eq!(
                code(&r.plan_new(
                    "demo-tool",
                    &[T::F("usr/lib/systemd/system/demo.service", &text)]
                )),
                "unit_reboot_dependency",
                "{property}={name}"
            );
            r.shows("demo.service", &block("demo.service", &[(property, name)]));
            r.shows(name, &sleep_block(name));
            assert_eq!(
                code(&r.live(&["demo.service"])),
                "unit_reboot_dependency",
                "{property}={name}"
            );
        }
        let text = format!("[Unit]\nWants={name}\n");
        r.put("/etc/systemd/system/demo.service.d/local.conf", &text);
        assert_eq!(
            code(&r.plan_new(
                "demo-tool",
                &[T::F(
                    "usr/lib/systemd/system/demo.service",
                    "[Unit]\nDescription=Demo\n"
                )]
            )),
            "unit_reboot_dependency"
        );
    }
    // The control: the same unit wanting an ordinary target passes.
    let r = root_or_skip!();
    sleep_systemd(&r);
    r.shows("demo-other.target", &block("demo-other.target", &[]));
    passed(&r.plan_new(
        "demo-tool",
        &[T::F(
            "usr/lib/systemd/system/demo.service",
            "[Unit]\nWants=demo-other.target\n",
        )],
    ));
}
#[test]
fn decision54_service_refuses_sleep_units_by_name_alias_and_dependency() {
    let r = root_or_skip!();
    // The task's two cases: a sleep service by name, and a sleep target.
    for name in ["systemd-suspend.service", "sleep.target"] {
        assert_eq!(
            refused(&r.send(&frame(&act_msg(ID, "service", &["start", name])))),
            Refusal::BadArgument,
            "{name}"
        );
    }
    for name in SLEEP_UNITS {
        for action in ["start", "stop", "restart", "status"] {
            assert_eq!(
                refused(&r.send(&frame(&act_msg(ID, "service", &[action, name])))),
                Refusal::BadArgument,
                "{action} {name}"
            );
        }
    }
    for name in SLEEP_UNITS {
        // Under an alias: a service whose names include a sleep unit.
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("Names=demo.service", &format!("Names=demo.service {name}")),
        );
        let o = r.d2b(ID2, "service", &["restart", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootDependency);
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
    // As a dependency: a service that wants a sleep target, with a passing
    // control that wants an ordinary target instead.
    for (wanted, refusal) in [
        ("suspend.target", Some(Refusal::UnitRebootDependency)),
        ("demo-other.target", None),
    ] {
        for action in ["start", "restart"] {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                "demo.service",
                &service_block("demo.service").replace("Wants=\n", &format!("Wants={wanted}\n")),
            );
            r.shows(
                wanted,
                &graph_block(wanted, "inactive", &[("ControlGroup", "")]),
            );
            let o = r.d2b(ID, "service", &[action, "demo.service"]);
            assert_eq!(o.refused.map(|f| f.code), refusal, "{action} {wanted}");
            assert_eq!(o.changed, refusal.is_none(), "{action} {wanted}");
        }
    }
}
#[test]
fn decision54_stock_graph_with_sleep_units_passes_all_actions() {
    for unit in ["demo.service", "dbus.service"] {
        for action in ["start", "stop", "restart", "status"] {
            let r = root_or_skip!();
            stock_service_graph(&r);
            // The sleep services sit in system.slice, inactive, as on a
            // stock Debian 13 host.
            let services: Vec<&str> = SLEEP_PAIRS.iter().map(|(_, s)| *s).collect();
            let slice = std::fs::read_to_string(r.p("stub/show/system.slice")).unwrap();
            let members = slice
                .lines()
                .find_map(|l| l.strip_prefix("RequiredBy="))
                .unwrap()
                .to_owned();
            let more = format!("{members} {}", services.join(" "));
            r.shows(
                "system.slice",
                &graph_block(
                    "system.slice",
                    "active",
                    &[
                        ("Requires", "-.slice"),
                        ("Slice", "-.slice"),
                        ("RequiredBy", &more),
                        ("SliceOf", &more),
                    ],
                ),
            );
            for (target, service) in SLEEP_PAIRS {
                r.shows(
                    service,
                    &graph_block(
                        service,
                        "inactive",
                        &[
                            ("Requires", "system.slice sleep.target"),
                            ("After", "system.slice sleep.target"),
                            ("Slice", "system.slice"),
                            ("RequiredBy", target),
                        ],
                    ),
                );
                r.shows(
                    target,
                    &graph_block(
                        target,
                        "inactive",
                        &[("Requires", service), ("After", service)],
                    ),
                );
            }
            r.shows(
                "sleep.target",
                &graph_block(
                    "sleep.target",
                    "inactive",
                    &[("RequiredBy", &services.join(" "))],
                ),
            );
            let o = r.d2b(ID, "service", &[action, unit]);
            assert!(o.complete && o.refused.is_none(), "{unit} {action}: {o:?}");
            assert_eq!(o.changed, action != "status");
        }
    }
}

// Review P183 regressions retained under P187's directed lifecycle closure.
#[test]
fn service_uniform_reverse_trigger_path_failure_refuses() {
    // `status` no longer walks the closure (PLAN Task 33 Batch 3).
    {
        let action = "stop";
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace("TriggeredBy=\n", "TriggeredBy=demo.path\n"),
        );
        r.shows(
            "demo.path",
            &service_block("demo.path")
                .replace("Unit=\n", "Unit=demo.service\n")
                .replace("FailureAction=none", "FailureAction=reboot"),
        );
        // Real path rechecks/start-limit timing belongs to VM validation.
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
}
#[test]
fn service_uniform_automatic_restart_reaches_dependents() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &format!(
            "{}Restart=on-failure\n",
            service_block("demo.service")
                .replace("ActiveState=active", "ActiveState=inactive")
                .replace("ConsistsOf=\n", "ConsistsOf=helper.service\n")
        ),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service")
            .replace("PartOf=\n", "PartOf=demo.service\n")
            .replace("Wants=\n", "Wants=leaf.target\n"),
    );
    r.shows(
        "leaf.target",
        &service_block("leaf.target")
            .replace("ActiveState=active", "ActiveState=inactive")
            .replace("Conflicts=\n", "Conflicts=danger.target\n"),
    );
    r.shows(
        "danger.target",
        &service_block("danger.target").replace("SuccessAction=none", "SuccessAction=reboot"),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed && !r.p("/stub/service-changed").exists());
}
#[test]
fn service_uniform_device_following_group_refuses() {
    for action in ["start", "stop", "restart"] {
        let r = root_or_skip!();
        r.service_fixture();
        // P186: an unplugged device gets a real start; a stop or restart
        // reaches it through ConsistsOf. A redundant start of a plugged
        // device is exempt (service_plugged_device_*).
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("Requires=\n", "Requires=dev-demo.device\n")
                .replace("ConsistsOf=\n", "ConsistsOf=dev-demo.device\n"),
        );
        r.shows(
            "dev-demo.device",
            &service_block("dev-demo.device").replace("ActiveState=active", "ActiveState=inactive"),
        );
        r.shows(
            "dev-demo-alias.device",
            &service_block("dev-demo-alias.device")
                .replace("Following=\n", "Following=dev-demo.device\n")
                .replace("Wants=\n", "Wants=reboot.target\n"),
        );
        let o = r.d2b(ID, "service", &[action, "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitDeviceUnsupported);
        assert!(!o.changed && !r.p("/stub/service-changed").exists());
    }
    for (from, to) in [
        ("Names=demo.service", "Names=demo.service dev-demo.device"),
        ("Following=\n", "Following=helper.service\n"),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(from, to),
        );
        let o = r.d2b(ID, "service", &["status", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitDeviceUnsupported);
    }
}
const UNIFORM_RELATIONS: [&str; 28] = [
    "Requires",
    "Requisite",
    "Wants",
    "BindsTo",
    "PartOf",
    "Upholds",
    "RequiredBy",
    "RequisiteOf",
    "WantedBy",
    "BoundBy",
    "UpheldBy",
    "ConsistsOf",
    "Conflicts",
    "ConflictedBy",
    "Before",
    "After",
    "OnSuccess",
    "OnSuccessOf",
    "OnFailure",
    "OnFailureOf",
    "Triggers",
    "TriggeredBy",
    "PropagatesReloadTo",
    "ReloadPropagatedFrom",
    "PropagatesStopTo",
    "StopPropagatedFrom",
    "JoinsNamespaceOf",
    "SliceOf",
];
#[test]
fn service_directed_relation_effects_match_the_table() {
    for property in UNIFORM_RELATIONS {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service")
                .replace("ActiveState=active", "ActiveState=inactive")
                .replace(
                    &format!("{property}=\n"),
                    &format!("{property}=helper.service\n"),
                ),
        );
        r.shows(
            "helper.service",
            &service_block("helper.service")
                .replace("JobTimeoutAction=none", "JobTimeoutAction=reboot"),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        if [
            "PartOf",
            "WantedBy",
            "Before",
            "After",
            "OnSuccessOf",
            "OnFailureOf",
            "PropagatesReloadTo",
            "ReloadPropagatedFrom",
            "StopPropagatedFrom",
            "JoinsNamespaceOf",
            "SliceOf",
            "UpheldBy",
        ]
        .contains(&property)
        {
            assert!(o.complete && o.refused.is_none(), "{property}: {o:?}");
        } else {
            assert_eq!(
                o.refused.unwrap().code,
                Refusal::UnitRebootAction,
                "{property}"
            );
            assert!(!o.changed);
        }
    }
}
#[test]
fn service_directed_requires_every_query_property() {
    for property in UNIFORM_RELATIONS.into_iter().chain(["Following", "Slice"]) {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(&format!("{property}=\n"), ""),
        );
        let o = r.d2b(ID, "service", &["status", "demo.service"]);
        assert_eq!(
            o.refused.unwrap().code,
            Refusal::UnitQueryFailed,
            "{property}"
        );
    }
    for line in [
        "RefuseManualStart=no\n",
        "RefuseManualStop=no\n",
        "CollectMode=inactive\n",
        "Job=\n",
        "ActiveState=active\n",
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(line, ""),
        );
        let o = r.d2b(ID, "service", &["status", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitQueryFailed, "{line}");
    }
}
#[test]
fn service_directed_type_references_required_and_followed() {
    for (ty, property, target) in [
        ("service", "Slice", "demo.slice"),
        ("socket", "Slice", "demo.slice"),
        ("mount", "Slice", "demo.slice"),
        ("swap", "Slice", "demo.slice"),
        ("slice", "Slice", "parent.slice"),
        ("scope", "Slice", "demo.slice"),
        ("path", "Unit", "other.service"),
        ("timer", "Unit", "other.service"),
    ] {
        for missing in [false, true] {
            let r = root_or_skip!();
            r.service_fixture();
            let unit = format!("helper.{ty}");
            r.shows(
                "demo.service",
                &service_block("demo.service").replace("Wants=\n", &format!("Wants={unit}\n")),
            );
            let replacement = if missing {
                String::new()
            } else {
                format!("{property}={target}\n")
            };
            r.shows(
                &unit,
                &service_block(&unit)
                    .replace(&format!("{property}=\n"), &replacement)
                    .replace("Requires=\n", &format!("Requires={target}\n")),
            );
            r.shows(
                target,
                &service_block(target).replace("StartLimitAction=none", "StartLimitAction=reboot"),
            );
            // PLAN Task 33 Batch 3: a restart walks the closure; a status
            // read examines the named unit alone, and answers.
            let o = r.d2b(ID, "service", &["restart", "demo.service"]);
            assert_eq!(
                o.refused.unwrap().code,
                if missing {
                    Refusal::UnitQueryFailed
                } else {
                    Refusal::UnitRebootAction
                },
                "{ty} missing={missing}"
            );
            let o = r.d2b(ID2, "service", &["status", "demo.service"]);
            assert!(o.refused.is_none(), "{ty} missing={missing}: {o:?}");
        }
    }
}
#[test]
fn service_reload_relations_do_not_enqueue_service_jobs() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service")
            .replace(
                "ReloadPropagatedFrom=\n",
                "ReloadPropagatedFrom=helper.service\n",
            )
            .replace("RefuseManualStart=no", "RefuseManualStart=yes")
            .replace("CollectMode=inactive", "CollectMode=inactive-or-failed"),
    );
    r.shows(
        "helper.service",
        &service_block("helper.service")
            .replace("PropagatesReloadTo=\n", "PropagatesReloadTo=demo.service\n")
            .replace("StopWhenUnneeded=no", "StopWhenUnneeded=yes")
            .replace("ActiveState=active", "ActiveState=inactive"),
    );
    let o = r.d2b(ID, "service", &["stop", "demo.service"]);
    assert!(o.complete && o.changed && o.refused.is_none(), "{o:?}");
}

// Public documentation model, not a host dump: systemd.service(5)'s default
// dependencies (Requires/After sysinit.target, After basic.target, and
// Conflicts/Before shutdown.target; no Wants=basic.target, P189);
// resource-control(5)'s implicit slice requirement; Debian 13's stock init,
// shutdown, socket and emergency unit files. P186 adds what the real graph showed, sanitized:
// basic.target's shipped wants, the shipped socket wants (dbus.socket and
// the Accept=yes systemd-creds.socket), the generated Accept=yes
// sshd-unix-local.socket, graphical.target's not-found display manager, a
// condition-skipped (inactive) systemd-fsck-root.service with its emergency
// hook, and a synthetic block-backed fstab filesystem: a mount requiring a
// plugged device and an fsck instance whose escaped name systemctl quotes.
// Timer, path and other shipped socket wants and generated swaps are omitted.
const STOCK_ENDS: [&str; 4] = ["reboot", "poweroff", "halt", "kexec"];
const FSCK: &str = r"systemd-fsck@dev-disk-by\x2duuid-0000\x2d0001.service";
const FSCK_Q: &str = r#""systemd-fsck@dev-disk-by\\x2duuid-0000\\x2d0001.service""#;
const UUID_DEV: &str = r"dev-disk-by\x2duuid-0000\x2d0001.device";
const UUID_DEV_Q: &str = r#""dev-disk-by\\x2duuid-0000\\x2d0001.device""#;
const FSCK_SLICE: &str = r"system-systemd\x2dfsck.slice";
const FSCK_SLICE_Q: &str = r#""system-systemd\\x2dfsck.slice""#;
const SYS_DEV: &str = "sys-devices-virtual-block-vdb-vdb1.device";
fn graph_block(unit: &str, active: &str, properties: &[(&str, &str)]) -> String {
    let mut s = service_block(unit)
        .replace("ActiveState=active", &format!("ActiveState={active}"))
        .replace("OnFailureJobMode=fail", "OnFailureJobMode=replace");
    for (key, value) in properties {
        s = s
            .lines()
            .map(|line| {
                if line.starts_with(&format!("{key}=")) {
                    format!("{key}={value}\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
    }
    s
}
fn stock_service_graph(r: &Root) {
    r.service_fixture();
    for unit in ["demo.service", "demo-getty.service", "dbus.service"] {
        let dbus = unit == "dbus.service";
        r.shows(
            unit,
            &graph_block(
                unit,
                "active",
                &[
                    (
                        "Requires",
                        if dbus {
                            "sysinit.target dbus.socket system.slice"
                        } else {
                            "system.slice sysinit.target"
                        },
                    ),
                    ("After", "sysinit.target basic.target system.slice"),
                    ("Slice", "system.slice"),
                    ("Conflicts", "shutdown.target"),
                    ("Before", "shutdown.target"),
                    ("WantedBy", "multi-user.target"),
                    ("TriggeredBy", if dbus { "dbus.socket" } else { "" }),
                ],
            ),
        );
    }
    r.shows(
        "-.slice",
        &graph_block(
            "-.slice",
            "active",
            &[("RequiredBy", "system.slice"), ("SliceOf", "system.slice")],
        ),
    );
    let members = format!(
        "demo.service demo-getty.service dbus.service dbus.socket systemd-creds.socket sshd-unix-local.socket srv-data.mount systemd-fsck-root.service {FSCK_SLICE_Q} emergency.service rescue.service systemd-reboot.service systemd-poweroff.service systemd-halt.service systemd-kexec.service"
    );
    r.shows(
        "system.slice",
        &graph_block(
            "system.slice",
            "active",
            &[
                ("Requires", "-.slice"),
                ("Slice", "-.slice"),
                ("RequiredBy", &members),
                ("SliceOf", &members),
            ],
        ),
    );
    r.shows(
        "sysinit.target",
        &graph_block(
            "sysinit.target",
            "active",
            &[
                (
                    "RequiredBy",
                    "demo.service demo-getty.service dbus.service dbus.socket sshd-unix-local.socket basic.target rescue.target",
                ),
                ("Wants", "local-fs.target swap.target"),
                ("After", "local-fs.target swap.target"),
                (
                    "Conflicts",
                    "shutdown.target emergency.service emergency.target",
                ),
                (
                    "Before",
                    "shutdown.target emergency.service emergency.target rescue.service rescue.target",
                ),
            ],
        ),
    );
    let fsck_requires = format!("dev-vdb1.device system.slice {FSCK_Q}");
    for (unit, active, properties) in [
        (
            "local-fs.target",
            "active",
            vec![
                ("Requires", "srv-data.mount"),
                ("Wants", "systemd-fsck-root.service"),
                (
                    "After",
                    "local-fs-pre.target srv-data.mount systemd-fsck-root.service",
                ),
                ("Before", "sysinit.target"),
                ("Conflicts", "shutdown.target"),
                ("WantedBy", "sysinit.target"),
                ("OnFailure", "emergency.target"),
                ("OnFailureJobMode", "replace-irreversibly"),
            ],
        ),
        (
            // ConditionPathIsReadWrite=!/ skipped it: inactive, no job.
            "systemd-fsck-root.service",
            "inactive",
            vec![
                ("Requires", "system.slice"),
                ("Slice", "system.slice"),
                ("Conflicts", "shutdown.target"),
                ("Before", "local-fs.target shutdown.target"),
                ("WantedBy", "local-fs.target"),
                ("OnFailure", "emergency.target"),
                ("OnFailureJobMode", "replace-irreversibly"),
            ],
        ),
        (
            "srv-data.mount",
            "active",
            vec![
                ("Requires", fsck_requires.as_str()),
                ("After", fsck_requires.as_str()),
                ("Slice", "system.slice"),
                ("RequiredBy", "local-fs.target"),
                ("Conflicts", "umount.target"),
                ("Before", "umount.target local-fs.target"),
            ],
        ),
        (
            "dev-vdb1.device",
            "active",
            vec![
                ("Following", SYS_DEV),
                ("RequiredBy", "srv-data.mount"),
                ("PropagatesStopTo", "srv-data.mount"),
            ],
        ),
        (
            FSCK,
            "active",
            vec![
                ("Names", FSCK_Q),
                ("Requires", FSCK_SLICE_Q),
                ("BindsTo", UUID_DEV_Q),
                ("After", UUID_DEV_Q),
                ("Slice", FSCK_SLICE),
                ("RequiredBy", "srv-data.mount"),
                (
                    "Conflicts",
                    "halt.target kexec.target poweroff.target reboot.target",
                ),
            ],
        ),
        (
            UUID_DEV,
            "active",
            vec![
                ("Names", UUID_DEV_Q),
                ("Following", SYS_DEV),
                ("BoundBy", FSCK_Q),
            ],
        ),
        (
            FSCK_SLICE,
            "active",
            vec![
                ("Names", FSCK_SLICE_Q),
                ("Requires", "system.slice"),
                ("Slice", "system.slice"),
                ("RequiredBy", FSCK_Q),
                ("Conflicts", "shutdown.target"),
            ],
        ),
        (
            "swap.target",
            "active",
            vec![
                ("Conflicts", "shutdown.target"),
                ("Before", "shutdown.target sysinit.target"),
                ("WantedBy", "sysinit.target"),
            ],
        ),
        (
            "emergency.target",
            "inactive",
            vec![
                ("Requires", "emergency.service"),
                ("After", "sysinit.target emergency.service"),
                ("Conflicts", "shutdown.target"),
                ("ConflictedBy", "sysinit.target"),
                ("Before", "shutdown.target"),
                ("OnFailureOf", "local-fs.target systemd-fsck-root.service"),
            ],
        ),
        (
            "emergency.service",
            "inactive",
            vec![
                ("Requires", "system.slice"),
                ("After", "sysinit.target system.slice"),
                ("Slice", "system.slice"),
                ("RequiredBy", "emergency.target"),
                ("Conflicts", "shutdown.target rescue.service"),
                ("ConflictedBy", "sysinit.target"),
                ("Before", "shutdown.target rescue.service emergency.target"),
            ],
        ),
        (
            "rescue.target",
            "inactive",
            vec![
                ("Requires", "sysinit.target rescue.service"),
                ("After", "sysinit.target rescue.service"),
                ("Conflicts", "shutdown.target"),
                ("ConflictedBy", "graphical.target"),
                ("Before", "shutdown.target"),
            ],
        ),
        (
            "rescue.service",
            "inactive",
            vec![
                ("Requires", "system.slice"),
                (
                    "After",
                    "system.slice sysinit.target emergency.service plymouth-start.service",
                ),
                ("Slice", "system.slice"),
                ("RequiredBy", "rescue.target"),
                ("Conflicts", "shutdown.target"),
                ("ConflictedBy", "emergency.service graphical.target"),
                ("Before", "shutdown.target rescue.target"),
            ],
        ),
        (
            "basic.target",
            "active",
            vec![
                ("Requires", "sysinit.target"),
                (
                    "Wants",
                    "sockets.target timers.target paths.target slices.target",
                ),
                (
                    "After",
                    "sysinit.target sockets.target paths.target slices.target",
                ),
                ("RequiredBy", "multi-user.target"),
            ],
        ),
        (
            "sockets.target",
            "active",
            vec![
                (
                    "Wants",
                    "dbus.socket systemd-creds.socket sshd-unix-local.socket",
                ),
                ("WantedBy", "basic.target"),
                ("Conflicts", "shutdown.target"),
            ],
        ),
        (
            "slices.target",
            "active",
            vec![
                ("Wants", "-.slice system.slice"),
                ("WantedBy", "basic.target"),
                ("Conflicts", "shutdown.target"),
            ],
        ),
        (
            "dbus.socket",
            "active",
            vec![
                ("Requires", "sysinit.target system.slice"),
                ("Slice", "system.slice"),
                ("RequiredBy", "dbus.service"),
                ("WantedBy", "sockets.target"),
                ("Conflicts", "shutdown.target"),
                ("Triggers", "dbus.service"),
            ],
        ),
        (
            // Accept=yes, listening: per-connection instances, empty Triggers.
            "systemd-creds.socket",
            "active",
            vec![
                ("Requires", "system.slice"),
                ("Slice", "system.slice"),
                ("WantedBy", "sockets.target"),
                ("Accept", "yes"),
            ],
        ),
        (
            // Generated by systemd-ssh-generator when sshd is installed.
            "sshd-unix-local.socket",
            "active",
            vec![
                ("Requires", "sysinit.target system.slice"),
                ("Slice", "system.slice"),
                ("WantedBy", "sockets.target"),
                ("Conflicts", "shutdown.target"),
                ("Accept", "yes"),
            ],
        ),
        (
            "multi-user.target",
            "active",
            vec![
                ("Requires", "basic.target"),
                ("Wants", "demo.service demo-getty.service dbus.service"),
                ("RequiredBy", "graphical.target"),
            ],
        ),
        (
            "graphical.target",
            "active",
            vec![
                ("Requires", "multi-user.target"),
                ("Wants", "display-manager.service"),
                ("Conflicts", "rescue.target shutdown.target rescue.service"),
            ],
        ),
        (
            // systemctl prints every property of a not-found unit.
            "display-manager.service",
            "inactive",
            vec![("LoadState", "not-found"), ("WantedBy", "graphical.target")],
        ),
    ] {
        r.shows(unit, &graph_block(unit, active, &properties));
    }
    for unit in ["timers.target", "paths.target"] {
        r.shows(
            unit,
            &graph_block(
                unit,
                "active",
                &[
                    ("WantedBy", "basic.target"),
                    ("Conflicts", "shutdown.target"),
                ],
            ),
        );
    }
    let ends = "systemd-reboot.service systemd-poweroff.service systemd-halt.service systemd-kexec.service";
    for unit in ["shutdown.target", "final.target", "umount.target"] {
        r.shows(
            unit,
            &graph_block(unit, "inactive", &[("RequiredBy", ends)]),
        );
    }
    for end in STOCK_ENDS {
        let service = format!("systemd-{end}.service");
        let target = format!("{end}.target");
        r.shows(
            &service,
            &graph_block(
                &service,
                "inactive",
                &[
                    (
                        "Requires",
                        "system.slice shutdown.target final.target umount.target",
                    ),
                    ("After", "shutdown.target final.target umount.target"),
                    ("Slice", "system.slice"),
                    ("RequiredBy", &target),
                    ("SuccessAction", &format!("{end}-force")),
                ],
            ),
        );
        r.shows(
            &target,
            &graph_block(
                &target,
                "inactive",
                &[
                    ("Requires", &service),
                    ("After", &service),
                    ("JobTimeoutAction", &format!("{end}-force")),
                    ("ConflictedBy", FSCK_Q),
                ],
            ),
        );
    }
}
#[test]
fn service_directed_stock_graph_passes_all_actions() {
    for unit in ["demo.service", "dbus.service"] {
        for active in ["active", "inactive"] {
            for action in ["start", "stop", "restart"] {
                let r = root_or_skip!();
                stock_service_graph(&r);
                let block = std::fs::read_to_string(r.p(&format!("stub/show/{unit}"))).unwrap();
                r.shows(
                    unit,
                    &block.replace("ActiveState=active", &format!("ActiveState={active}")),
                );
                let o = r.d2b(ID, "service", &[action, unit]);
                assert!(
                    o.complete && o.refused.is_none(),
                    "{unit} {active} {action}: {o:?}"
                );
                assert_eq!(o.changed, action != "status");
                // P186: the passing closure did reach the branches the real
                // graph showed, rather than stopping short of them.
                let shown: std::collections::BTreeSet<String> = r
                    .calls("systemctl")
                    .into_iter()
                    .filter(|(a, _)| a.first().is_some_and(|s| s == "show"))
                    .filter_map(|(a, _)| a.last().cloned())
                    .collect();
                let mut expect = vec![];
                if unit == "dbus.service" || action != "stop" {
                    expect = vec![
                        "dbus.socket",
                        "srv-data.mount",
                        "dev-vdb1.device",
                        FSCK,
                        UUID_DEV,
                        FSCK_SLICE,
                        "emergency.target",
                        "sshd-unix-local.socket",
                        "sockets.target",
                        "display-manager.service",
                    ];
                }
                for u in expect {
                    assert!(shown.contains(u), "{unit} {active} {action}: {u}");
                }
                // P189: a stock service does not want basic.target, so no
                // start reaches sockets.target's Accept=yes sockets; the
                // cascade only stops sshd-unix-local.socket and releases
                // sockets.target.
                assert!(
                    !shown.contains("systemd-creds.socket"),
                    "{unit} {active} {action}"
                );
            }
        }
    }
}

/// Unit, changed properties, a property changed before the re-read, refusal.
type RedundantCase = (
    &'static str,
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
    Refusal,
);
/// Owner decision 45, P186: a start of a plugged device or a listening
/// `Accept=yes` socket that is redundant has no unit-type refusal, but its
/// own start edges, any non-redundant effect, and its re-read still count.
#[test]
fn service_stock_graph_redundant_device_and_socket_limits() {
    let cases: [RedundantCase; 7] = [
        (
            "dev-vdb1.device",
            &[("Job", "42")],
            None,
            Refusal::UnitDeviceUnsupported,
        ),
        (
            "dev-vdb1.device",
            &[("ActiveState", "inactive")],
            None,
            Refusal::UnitDeviceUnsupported,
        ),
        (
            UUID_DEV,
            &[("Wants", "leaf.target")],
            None,
            Refusal::UnitRebootAction,
        ),
        ("dev-vdb1.device", &[], Some("Job"), Refusal::UnitViewStale),
        (
            "systemd-creds.socket",
            &[("ActiveState", "inactive")],
            None,
            Refusal::UnitSocketAcceptUnsupported,
        ),
        (
            "systemd-creds.socket",
            &[("Job", "42")],
            None,
            Refusal::UnitSocketAcceptUnsupported,
        ),
        (
            "systemd-creds.socket",
            &[],
            Some("ActiveState"),
            Refusal::UnitViewStale,
        ),
    ];
    for (unit, change, reread, refusal) in cases {
        let r = root_or_skip!();
        stock_service_graph(&r);
        // Synthetic, not stock (P189): a stock service does not want
        // sockets.target's sockets, so the listening Accept=yes socket gets
        // a direct route here.
        let demo = std::fs::read_to_string(r.p("stub/show/demo.service")).unwrap();
        r.shows(
            "demo.service",
            &demo.replace("Wants=\n", "Wants=systemd-creds.socket\n"),
        );
        r.shows(
            "leaf.target",
            &graph_block("leaf.target", "inactive", &[("JobTimeoutAction", "reboot")]),
        );
        let block = std::fs::read_to_string(r.p(&format!("stub/show/{unit}"))).unwrap();
        let edit = |block: &str, change: &[(&str, &str)]| {
            change.iter().fold(block.to_owned(), |b, (k, v)| {
                b.lines()
                    .map(|l| {
                        if l.starts_with(&format!("{k}=")) {
                            format!("{k}={v}\n")
                        } else {
                            format!("{l}\n")
                        }
                    })
                    .collect()
            })
        };
        r.shows(unit, &edit(&block, change));
        if let Some(key) = reread {
            let value = if key == "Job" { "42" } else { "activating" };
            r.put(
                &format!("stub/show-next/{unit}"),
                &edit(&block, &[(key, value)]),
            );
        }
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        if reread.is_some() {
            // The moved view, judged again: the unit-type refusal.
            let judged = if unit == "dev-vdb1.device" {
                Refusal::UnitDeviceUnsupported
            } else {
                Refusal::UnitSocketAcceptUnsupported
            };
            assert_eq!(
                rechecked(&o),
                (Some(refusal), 2, Some(judged)),
                "{unit} {reread:?}"
            );
        } else {
            assert_eq!(
                o.refused.map(|f| f.code),
                Some(refusal),
                "{unit} {change:?}"
            );
        }
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
}

/// P186: the emergency cascade stops the listening sshd-unix-local.socket;
/// a stop creates no per-connection instance. An upholder's reactivation
/// of the stopped socket is a real start and still refuses.
#[test]
fn service_stock_graph_accept_socket_stop_and_reactivation() {
    for upheld in [false, true] {
        let r = root_or_skip!();
        stock_service_graph(&r);
        if upheld {
            let block = std::fs::read_to_string(r.p("stub/show/sshd-unix-local.socket")).unwrap();
            r.shows(
                "sshd-unix-local.socket",
                &block.replace("UpheldBy=\n", "UpheldBy=keeper.service\n"),
            );
        }
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(
            o.refused.map(|f| f.code),
            upheld.then_some(Refusal::UnitSocketAcceptUnsupported)
        );
        assert_eq!(o.changed, !upheld);
    }
}

/// P189, a usability limit of non-stock units: a service that also wants
/// `basic.target` starts `sockets.target` and its listening `Accept=yes`
/// `sshd-unix-local.socket`, which the emergency cascade stops. Under rule
/// 1 that start is real, so every action that starts the service, or that
/// reaches it through `dbus.socket`'s trigger, refuses. Stopping a service
/// without a trigger releases `basic.target` and passes.
#[test]
fn service_nonstock_wants_basic_target_refuses_through_accept_socket() {
    for unit in ["demo.service", "dbus.service"] {
        for active in ["active", "inactive"] {
            for action in ["start", "stop", "restart"] {
                let r = root_or_skip!();
                stock_service_graph(&r);
                for service in ["demo.service", "demo-getty.service", "dbus.service"] {
                    let block =
                        std::fs::read_to_string(r.p(&format!("stub/show/{service}"))).unwrap();
                    let block = block.replace("Wants=\n", "Wants=basic.target\n");
                    r.shows(
                        service,
                        &if service == unit {
                            block.replace("ActiveState=active", &format!("ActiveState={active}"))
                        } else {
                            block
                        },
                    );
                }
                let o = r.d2b(ID, "service", &[action, unit]);
                let passes = unit == "demo.service" && action == "stop";
                assert_eq!(
                    o.refused.map(|f| f.code),
                    (!passes).then_some(Refusal::UnitSocketAcceptUnsupported),
                    "{unit} {active} {action}"
                );
                assert_eq!(o.changed, passes && action != "status");
            }
        }
    }
}
/// P186: releasing a not-found dependency stops nothing, but its view is
/// still current and re-read; a not-found unit that would be started, or
/// any other effect on it, still refuses.
#[test]
fn service_not_found_dependency_release_only() {
    for (relation, stale, reread, refusal) in [
        ("Wants", false, false, None),
        ("Requires", false, false, None),
        ("Wants", true, false, Some(Refusal::UnitViewStale)),
        ("Wants", false, true, Some(Refusal::UnitViewStale)),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[(relation, "absent.service")]),
        );
        let absent = |load: &str, reload: &str| {
            graph_block(
                "absent.service",
                "inactive",
                &[("LoadState", load), ("NeedDaemonReload", reload)],
            )
        };
        r.shows(
            "absent.service",
            &absent("not-found", if stale { "yes" } else { "no" }),
        );
        if reread {
            r.put("stub/show-next/absent.service", &absent("loaded", "no"));
        }
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        if reread {
            // The moved view (now loaded and inactive), judged again,
            // releases nothing that matters: the stop runs.
            assert_eq!(rechecked(&o), (refusal, 1, None), "{relation}");
        } else {
            assert_eq!(
                o.refused.as_ref().map(|f| f.code),
                refusal,
                "{relation} {stale} {reread}"
            );
        }
        assert_eq!(o.changed, o.refused.is_none());
    }
    for action in ["start", "restart"] {
        for (relation, refusal) in [
            ("Wants", None),
            ("Conflicts", None),
            ("Requires", Some(Refusal::UnitQueryFailed)),
            ("Upholds", Some(Refusal::UnitQueryFailed)),
        ] {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                "demo.service",
                &graph_block("demo.service", "active", &[(relation, "absent.service")]),
            );
            r.shows(
                "absent.service",
                &graph_block("absent.service", "inactive", &[("LoadState", "not-found")]),
            );
            let o = r.d2b(ID, "service", &[action, "demo.service"]);
            assert_eq!(
                o.refused.as_ref().map(|f| f.code),
                refusal,
                "{action} {relation}"
            );
            assert_eq!(o.changed, refusal.is_none());
        }
    }
}

#[test]
fn service_an_absent_unit_is_read_again_before_the_action() {
    let absent = |set: &[(&str, &str)]| {
        graph_block(
            "absent.service",
            "inactive",
            &[&[("LoadState", "not-found")][..], set].concat(),
        )
    };
    for relation in ["Wants", "Conflicts"] {
        for (set, judged) in [
            (
                &[
                    ("LoadState", "loaded"),
                    ("FailureAction", "reboot"),
                    ("ActiveState", "active"),
                ][..],
                Refusal::UnitRebootAction,
            ),
            (&[("Job", "23")], Refusal::UnitQueryFailed),
            (&[("FailureAction", "reboot")], Refusal::UnitRebootAction),
            (
                &[("Names", "absent.service reboot.target")],
                Refusal::UnitRebootDependency,
            ),
        ] {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                "demo.service",
                &graph_block("demo.service", "active", &[(relation, "absent.service")]),
            );
            r.shows("absent.service", &absent(&[]));
            r.put("stub/show-next/absent.service", &absent(set));
            let o = r.d2b(ID, "service", &["restart", "demo.service"]);
            assert_eq!(o.retries[0].code, Refusal::UnitViewStale, "{set:?}");
            assert_eq!(
                o.refused.map(|f| f.code),
                Some(judged),
                "{relation} {set:?}"
            );
            assert!(!o.changed && !r.p("stub/service-changed").exists());
        }
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[(relation, "absent.service")]),
        );
        r.shows("absent.service", &absent(&[]));
        r.put("stub/jobs", "9 absent.service start waiting\n");
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert_eq!(
            o.refused.map(|f| f.code),
            Some(Refusal::UnitQueryFailed),
            "{relation}"
        );
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
}

#[test]
fn service_restart_check_judges_and_changes_nothing() {
    use ud_root_proto::RestartVerdict::{Absent, Allowed, Refused, Unknown};
    let check = |r: &Root| {
        let o = r.d2b(ID, "service", &["restart-check", "demo.service"]);
        assert!(o.valid(), "{o:?}");
        assert!(o.complete && !o.changed && o.refused.is_none(), "{o:?}");
        assert!(!r.p("stub/service-changed").exists());
        assert_eq!(daemon_reloads(r), 0);
        *o.restart.unwrap()
    };
    let with = |r: Root, set: &[(&str, &str)]| {
        r.service_fixture();
        r.shows("demo.service", &graph_block("demo.service", "active", set));
        r
    };
    let r = with(root_or_skip!(), &[]);
    let j = check(&r);
    assert_eq!((j.verdict, j.unit.as_str()), (Allowed, "demo.service"));

    let r = with(root_or_skip!(), &[("Requires", "absent.service")]);
    r.shows(
        "absent.service",
        &graph_block("absent.service", "inactive", &[("LoadState", "not-found")]),
    );
    let j = check(&r);
    assert_eq!(j.verdict, Refused);
    let f = j.refusal.unwrap();
    assert_eq!(
        (f.code, f.unit.as_str(), f.load.as_deref()),
        (
            Refusal::UnitQueryFailed,
            "absent.service",
            Some("not-found")
        )
    );

    let r = with(root_or_skip!(), &[("Requires", "danger.service")]);
    r.shows(
        "danger.service",
        &graph_block("danger.service", "active", &[("FailureAction", "reboot")]),
    );
    let j = check(&r);
    let f = j.refusal.unwrap();
    assert_eq!(
        (j.verdict, f.code, f.unit.as_str(), f.load),
        (Refused, Refusal::UnitRebootAction, "danger.service", None)
    );

    let r = with(root_or_skip!(), &[]);
    r.put("stub/show-refused-units", "2");
    assert_eq!(check(&r).verdict, Allowed, "systemd answered again");
    let r = with(root_or_skip!(), &[]);
    r.put("stub/show-refused-units", "1000");
    assert_eq!(check(&r).verdict, Unknown, "systemd never answered");
    let r = with(root_or_skip!(), &[("NeedDaemonReload", "yes")]);
    assert_eq!(check(&r).verdict, Unknown, "a stale view");
    let r = with(root_or_skip!(), &[("Requires", "danger.service")]);
    r.shows(
        "danger.service",
        &graph_block(
            "danger.service",
            "activating",
            &[("FailureAction", "reboot")],
        ),
    );
    r.put(
        "stub/show-next/danger.service",
        &graph_block("danger.service", "active", &[]),
    );
    assert_eq!(check(&r).verdict, Allowed, "refused once, then not");
    let r = with(root_or_skip!(), &[("LoadState", "not-found")]);
    assert_eq!(check(&r).verdict, Absent);
}

/// P186-C1: an upholder keeps restarting its target while it is active,
/// so the target keeps a fresh lifecycle even when its start is redundant.
#[test]
fn service_upheld_running_target_keeps_fresh_lifecycle() {
    for relation in ["Upholds", "Wants"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "keeper.service",
            &graph_block(
                "keeper.service",
                "inactive",
                &[(relation, "helper.service")],
            ),
        );
        r.shows(
            "helper.service",
            &graph_block(
                "helper.service",
                "active",
                &[
                    ("OnFailure", "reboot.target"),
                    if relation == "Upholds" {
                        ("UpheldBy", "keeper.service")
                    } else {
                        ("WantedBy", "keeper.service")
                    },
                ],
            ),
        );
        r.shows(
            "reboot.target",
            &graph_block("reboot.target", "inactive", &[]),
        );
        let o = r.d2b(ID, "service", &["start", "keeper.service"]);
        assert_eq!(
            o.refused.map(|f| f.code),
            (relation == "Upholds").then_some(Refusal::UnitRebootDependency),
            "{relation}"
        );
        assert_eq!(o.changed, relation == "Wants");
    }
}

/// P186: systemd 257 shell-quotes escaped names in list properties. The
/// service queries and the queued-job guard read them; malformed quoting
/// refuses.
#[test]
fn service_quoted_escaped_names_are_read_strictly() {
    for (timeout, refusal) in [
        ("none", None),
        ("reboot", Some(Refusal::UnitQueuedJobUnsafe)),
    ] {
        let r = root_or_skip!();
        stock_service_graph(&r);
        r.put("stub/jobs", &format!("42 {FSCK} start waiting\n"));
        let block = std::fs::read_to_string(r.p(&format!("stub/show/{FSCK}"))).unwrap();
        r.shows(
            FSCK,
            &block.replace("Job=\n", "Job=42\n").replace(
                "JobTimeoutAction=none",
                &format!("JobTimeoutAction={timeout}"),
            ),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(o.refused.map(|f| f.code), refusal, "{timeout}");
        assert_eq!(o.changed, refusal.is_none());
    }
    for bad in [
        r#""systemd-fsck@dev-disk-by\x2duuid-0000-0001.service""#,
        r#""systemd-fsck@dev-disk-by\x2duuid-0000\x2d0001.service"#,
        r#"'systemd-fsck@dev-disk-by\x2duuid-0000\x2d0001.service'"#,
    ] {
        let r = root_or_skip!();
        stock_service_graph(&r);
        let block = std::fs::read_to_string(r.p("stub/show/srv-data.mount")).unwrap();
        r.shows("srv-data.mount", &block.replace(FSCK_Q, bad));
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(o.refused.unwrap().code, Refusal::UnitQueryFailed, "{bad}");
        assert!(!o.changed);
    }
}
#[test]
fn service_stock_graph_activating_reboot_service_refuses() {
    let r = root_or_skip!();
    stock_service_graph(&r);
    let block = std::fs::read_to_string(r.p("stub/show/systemd-reboot.service")).unwrap();
    r.shows(
        "systemd-reboot.service",
        &block.replace("ActiveState=inactive", "ActiveState=activating"),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootDependency);
    assert!(!o.changed);
}
#[test]
fn service_conflict_stop_active_action_refuses() {
    let r = root_or_skip!();
    stock_service_graph(&r);
    let block = std::fs::read_to_string(r.p("stub/show/demo.service")).unwrap();
    r.shows(
        "demo.service",
        &block.replace(
            "Conflicts=shutdown.target",
            "Conflicts=shutdown.target danger.service",
        ),
    );
    r.shows(
        "danger.service",
        &graph_block("danger.service", "active", &[("SuccessAction", "reboot")]),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_idle_stop_still_propagates_to_active_required_by() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &graph_block("demo.service", "active", &[("Conflicts", "idle.target")]),
    );
    r.shows(
        "idle.target",
        &graph_block(
            "idle.target",
            "inactive",
            &[
                ("RequiredBy", "danger.service"),
                ("SuccessAction", "reboot"),
            ],
        ),
    );
    r.shows(
        "danger.service",
        &graph_block("danger.service", "active", &[("SuccessAction", "reboot")]),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_idle_stop_then_start_is_not_pruned() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &graph_block(
            "demo.service",
            "active",
            &[("Wants", "helper.service"), ("Conflicts", "danger.service")],
        ),
    );
    r.shows(
        "helper.service",
        &graph_block("helper.service", "active", &[("Wants", "danger.service")]),
    );
    r.shows(
        "danger.service",
        &graph_block("danger.service", "inactive", &[("SuccessAction", "reboot")]),
    );
    let o = r.d2b(ID, "service", &["start", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
    assert!(!o.changed);
}
#[test]
fn service_idle_stop_requires_no_job_and_exact_inactive_state() {
    for (active, job) in [
        ("inactive", "23"),
        ("failed", ""),
        ("activating", ""),
        ("deactivating", ""),
        ("reloading", ""),
        ("refreshing", ""),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[("Conflicts", "danger.service")]),
        );
        r.shows(
            "danger.service",
            &graph_block(
                "danger.service",
                active,
                &[("Job", job), ("SuccessAction", "reboot")],
            ),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(
            o.refused.unwrap().code,
            Refusal::UnitRebootAction,
            "{active} {job}"
        );
    }
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &graph_block("demo.service", "inactive", &[("SuccessAction", "reboot")]),
    );
    let o = r.d2b(ID, "service", &["stop", "demo.service"]);
    assert_eq!(o.refused.unwrap().code, Refusal::UnitRebootAction);
}
#[test]
fn service_pruned_state_and_job_are_rechecked_before_submission() {
    for property in ["ActiveState", "Job", "RequiredBy"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[("Conflicts", "danger.service")]),
        );
        r.shows(
            "danger.service",
            &graph_block("danger.service", "inactive", &[("SuccessAction", "reboot")]),
        );
        let value = match property {
            "ActiveState" => "activating",
            "Job" => "23",
            _ => "other.service",
        };
        r.put(
            "stub/show-next/danger.service",
            &graph_block(
                "danger.service",
                "inactive",
                &[("SuccessAction", "reboot"), (property, value)],
            ),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        // Judged again: the moved unit is now reached and refused for its
        // reboot action, or (`RequiredBy` naming a unit not there) every
        // attempt's query fails, up to the bound.
        // Review P330-3: four attempts in all, each refusal recorded.
        let judged = match property {
            "RequiredBy" => (4, Refusal::UnitQueryFailed),
            _ => (2, Refusal::UnitRebootAction),
        };
        assert_eq!(
            rechecked(&o),
            (Some(Refusal::UnitViewStale), judged.0, Some(judged.1)),
            "{property}"
        );
        assert!(!o.changed && !r.p("stub/service-changed").exists());
    }
}

#[test]
fn service_running_prerequisite_keeps_start_edges_without_new_lifecycle() {
    for dangerous_leaf in [false, true] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "inactive", &[("Wants", "helper.service")]),
        );
        r.shows(
            "helper.service",
            &graph_block(
                "helper.service",
                "active",
                &[
                    ("Wants", "leaf.target"),
                    ("OnFailure", "danger.target"),
                    ("OnFailureJobMode", "isolate"),
                    ("ConsistsOf", "danger.target"),
                ],
            ),
        );
        r.shows(
            "danger.target",
            &graph_block("danger.target", "active", &[("SuccessAction", "reboot")]),
        );
        r.shows(
            "leaf.target",
            &graph_block(
                "leaf.target",
                "inactive",
                &[(
                    "JobTimeoutAction",
                    if dangerous_leaf { "reboot" } else { "none" },
                )],
            ),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(
            o.refused.map(|r| r.code),
            dangerous_leaf.then_some(Refusal::UnitRebootAction)
        );
        assert_eq!(o.changed, !dangerous_leaf);
    }
}

#[test]
fn service_running_start_requires_exact_state_and_no_job() {
    for (active, job) in [
        ("inactive", ""),
        ("activating", ""),
        ("failed", ""),
        ("reloading", ""),
        ("active", "42"),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[("Requires", "helper.service")]),
        );
        r.shows(
            "helper.service",
            &graph_block(
                "helper.service",
                active,
                &[("Job", job), ("OnFailure", "danger.target")],
            ),
        );
        r.shows(
            "danger.target",
            &graph_block("danger.target", "inactive", &[("SuccessAction", "reboot")]),
        );
        let o = r.d2b(ID, "service", &["start", "demo.service"]);
        assert_eq!(
            o.refused.unwrap().code,
            Refusal::UnitRebootAction,
            "{active} {job}"
        );
        assert!(!o.changed);
    }
}

#[test]
fn service_running_start_and_release_configuration_are_rechecked() {
    for action in ["start", "stop"] {
        for (key, value) in [
            ("ActiveState", "inactive"),
            ("Job", "42"),
            ("StopWhenUnneeded", "yes"),
        ] {
            let r = root_or_skip!();
            r.service_fixture();
            r.shows(
                "demo.service",
                &graph_block("demo.service", "active", &[("Requires", "helper.service")]),
            );
            r.shows("helper.service", &service_block("helper.service"));
            r.put(
                "stub/show-next/helper.service",
                &graph_block("helper.service", "active", &[(key, value)]),
            );
            let o = r.d2b(ID, "service", &[action, "demo.service"]);
            // Judged again on the moved view, which the walk finds safe:
            // the action is submitted after the second judgement only.
            assert_eq!(
                rechecked(&o),
                (Some(Refusal::UnitViewStale), 1, None),
                "{action} {key}"
            );
            assert!(o.changed && r.p("stub/service-changed").exists());
        }
    }
}

#[test]
fn service_dependency_release_only_stops_unneeded_units() {
    for stop_when_unneeded in ["no", "yes"] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &graph_block("demo.service", "active", &[("Wants", "helper.service")]),
        );
        r.shows(
            "helper.service",
            &graph_block(
                "helper.service",
                "active",
                &[
                    ("StopWhenUnneeded", stop_when_unneeded),
                    ("SuccessAction", "reboot"),
                ],
            ),
        );
        let o = r.d2b(ID, "service", &["stop", "demo.service"]);
        assert_eq!(
            o.refused.map(|r| r.code),
            (stop_when_unneeded == "yes").then_some(Refusal::UnitRebootAction)
        );
        assert_eq!(o.changed, stop_when_unneeded == "no");
    }
}

#[test]
fn service_replace_hooks_follow_targets_and_refuse_unsafe_routes() {
    for mode in ["replace", "replace-irreversibly"] {
        for event in ["OnSuccess", "OnFailure"] {
            for unsafe_hook in [false, true] {
                let r = root_or_skip!();
                r.service_fixture();
                r.shows(
                    "demo.service",
                    &graph_block(
                        "demo.service",
                        "active",
                        &[
                            (event, "helper.service"),
                            (&format!("{event}JobMode"), mode),
                        ],
                    ),
                );
                r.shows(
                    "helper.service",
                    &graph_block(
                        "helper.service",
                        "inactive",
                        &[("OnFailure", "leaf.target")],
                    ),
                );
                r.shows(
                    "leaf.target",
                    &graph_block(
                        "leaf.target",
                        "inactive",
                        &[("FailureAction", if unsafe_hook { "reboot" } else { "none" })],
                    ),
                );
                let o = r.d2b(ID, "service", &["stop", "demo.service"]);
                assert_eq!(
                    o.refused.map(|r| r.code),
                    unsafe_hook.then_some(Refusal::UnitRebootAction)
                );
                assert_eq!(o.changed, !unsafe_hook);
            }
        }
    }
}

// --- the install bundle's script (PLAN Task 27 Part E) ---
//
// The script the desk generates (`ud_root_proto::bundle`) runs as uid 0 in
// a synthetic root with the build host's `sh` and the few coreutils it
// uses, and shell stubs for `visudo`, `loginctl` and `apt-get` that log
// their arguments to `/stub/install.log`. Afterwards the real (test-build)
// wrapper must accept the layout it installed and answer `status` with the
// SHA-256 of the installed file. The account helper it installs beside the
// wrapper (PLAN Task 28 Part B2b) is synthetic bytes here: the script only
// checks its SHA-256 and copies it.

/// The programs the script runs that the root does not already hold.
const SCRIPT_TOOLS: [&str; 17] = [
    "sh",
    "id",
    "sha256sum",
    "stat",
    "mkdir",
    "chmod",
    "mv",
    "rm",
    "cat",
    "ln",
    // PLAN Task 28b Part 1: the account steps.
    "cut",
    "ls",
    "tr",
    "date",
    // Review P260-C2: the sealed home's staging directory.
    "mktemp",
    // Reviews P268, P269: the layout's superblock reads.
    "dd",
    "od",
];

/// The build host's copies of [`SCRIPT_TOOLS`] (mode 0755), and their
/// libraries, made once per test process: the session's `tools` (removed
/// with it).
struct Tools {
    bins: Vec<(&'static str, PathBuf)>,
    libs: Vec<String>,
}

fn tools() -> &'static Tools {
    static T: OnceLock<Tools> = OnceLock::new();
    T.get_or_init(|| {
        let dir = session().dir().join("tools");
        std::fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o755);
        let mut bins = Vec::new();
        let mut libs: Vec<String> = Vec::new();
        for t in SCRIPT_TOOLS {
            let from = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| Path::new(d).join(t))
                .find(|p| p.exists())
                .unwrap_or_else(|| panic!("{t} is not on this build host"));
            let to = dir.join(t);
            std::fs::copy(&from, &to).unwrap();
            set_mode(&to, 0o755);
            let out = Command::new("ldd").arg(&to).output().unwrap();
            for tok in String::from_utf8_lossy(&out.stdout).split_whitespace() {
                if tok.starts_with('/') && !libs.iter().any(|l| l == tok) {
                    libs.push(tok.to_owned());
                }
            }
            bins.push((t, to));
        }
        Tools { bins, libs }
    })
}

/// A shell stub at `inside` (a new file, never a shared fixture) that logs
/// its name and arguments, then runs `body`.
fn shell_stub(r: &Root, inside: &str, body: &str) {
    let p = r.p(inside);
    std::fs::write(
        &p,
        format!("#!/bin/sh\nprintf '%s %s\\n' \"${{0##*/}}\" \"$*\" >> /stub/install.log\n{body}"),
    )
    .unwrap();
    set_mode(&p, 0o755);
}

const SCRIPT_PATH: &str = "/srv/bundle/install.sh";
const SOURCE_PATH: &str = "/srv/bundle/ud-root";
/// The account helper the bundle offers: synthetic, a new file in each
/// root (never a shared fixture).
const XFER_SOURCE: &str = "/srv/bundle/ud-xfer";
const XFER_BYTES: &[u8] = b"\x7fELF synthetic release account helper";
/// Where the script installs it.
const XFER_PATH: &str = ud_root_proto::bundle::XFER_PATH;
/// Both files, as the install command names them.
const SOURCES: [&str; 2] = [SOURCE_PATH, XFER_SOURCE];

fn xfer_sha256() -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(XFER_BYTES))
}

fn wrapper_sha256() -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(std::fs::read(&master().wrapper).unwrap()))
}

/// Turns `r` into a host before installation: none of the bundle's paths
/// (the wrapper's own directory and its parent included), no `apt-get` or
/// `dpkg-repack`; with the script's tools, `/bin` as merged `/usr`'s link,
/// `/etc/sudoers.d`, the stubs, systemd's runtime directory when
/// `systemd`, and `apt-get` when `apt`. The release wrapper, the account
/// helper and the script (for `demo-web`, the dedicated account and the
/// per-user account `demo`) wait in `/srv/bundle`.
fn before_install(r: &Root, systemd: bool, apt: bool) {
    before_install_with(r, systemd, apt, false);
}

/// As [`before_install`]; with `seal`, the script carries Pi's account
/// and the desk's key (PLAN Task 28b Part 1).
fn before_install_with(r: &Root, systemd: bool, apt: bool, seal: bool) {
    for d in [
        "usr/local/libexec",
        "etc/update-desk",
        "var/lib/update-desk",
    ] {
        std::fs::remove_dir_all(r.p(d)).unwrap();
    }
    // Links to the shared stub: unlinked, never written.
    for f in ["usr/bin/apt-get", "usr/bin/dpkg-repack"] {
        std::fs::remove_file(r.p(f)).unwrap();
    }
    let t = tools();
    for (name, from) in &t.bins {
        link_or_copy(from, &r.p(&format!("usr/bin/{name}")));
    }
    for lib in &t.libs {
        let to = r.p(lib);
        if to.exists() {
            continue;
        }
        let parent = to.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        let mut p = parent;
        while p != r.root {
            set_mode(p, 0o755);
            p = p.parent().unwrap();
        }
        std::fs::copy(lib, &to).unwrap();
        set_mode(&to, 0o755);
    }
    std::os::unix::fs::symlink("usr/bin", r.p("bin")).unwrap();
    for d in ["usr/sbin", "etc/sudoers.d", "srv", "srv/bundle"] {
        std::fs::create_dir(r.p(d)).unwrap();
        set_mode(&r.p(d), 0o755);
    }
    // Review P261-C2: the verified inputs are copied into a directory made
    // in a sticky `/tmp` of root's.
    std::fs::create_dir(r.p("tmp")).unwrap();
    set_mode(&r.p("tmp"), 0o1777);
    if systemd {
        for d in ["run", "run/systemd", "run/systemd/system"] {
            std::fs::create_dir_all(r.p(d)).unwrap();
            set_mode(&r.p(d), 0o755);
        }
    }
    shell_stub(
        r,
        "usr/sbin/visudo",
        "if [ \"$1\" = -cf ]; then cat \"$2\" >> /stub/sudoers-checked; fi\n\
         if [ \"$1\" = -c ] && [ -e /stub/visudo-global-fails ]; then exit 1; fi\n\
         [ ! -e /stub/visudo-fails ]\n",
    );
    shell_stub(r, "usr/bin/loginctl", "");
    if apt {
        shell_stub(
            r,
            "usr/bin/apt-get",
            "printf 'frontend %s\\n' \"$DEBIAN_FRONTEND\" >> /stub/install.log\n\
             if [ \"$1\" = install ]; then\n\
             printf '#!/bin/sh\\n' > /usr/bin/dpkg-repack\n\
             chmod 0755 /usr/bin/dpkg-repack\n\
             fi\n",
        );
    }
    link_or_copy(&master().wrapper, &r.p(SOURCE_PATH));
    std::fs::write(r.p(XFER_SOURCE), XFER_BYTES).unwrap();
    set_mode(&r.p(XFER_SOURCE), 0o644);
    let sha = wrapper_sha256();
    let xfer = xfer_sha256();
    let key = hex(&KEY);
    let per_user = vec!["demo".to_owned()];
    let desk_key = ud_root_proto::accounts::PublicKey::parse(DESK_PUB).unwrap();
    let script = ud_root_proto::bundle::Bundle {
        host_id: HOST,
        dedicated: "update-desk",
        per_user: &per_user,
        wrapper_sha256: &sha,
        xfer_sha256: &xfer,
        request_key: &key,
        seal: seal.then_some(ud_root_proto::bundle::Seal {
            pi: "update-desk-pi",
            key: &desk_key,
        }),
    }
    .script()
    .unwrap();
    // Reviews P268, P269: a sealing script judges the layout from the mount
    // table and the devices' superblocks. The namespace has neither a real
    // `/proc` nor the devices, so its `/proc/self/mountinfo` is a fixture
    // file (the script reads that path unchanged), and the two functions
    // that read device nodes are replaced, after their definitions, by ones
    // reading fixture files. The decision logic and `stat` of the real paths
    // are the script's own.
    let script = if seal {
        let devices = ud_root_proto::bundle::LAYOUT_DEVICES;
        assert!(script.contains(devices));
        layout_fixture(r, &format!("{}\n", root_line(r, "ext4")), "ext4");
        script.replacen(devices, &format!("{devices}\n{LAYOUT_FIXTURE_DEVICES}"), 1)
    } else {
        script
    };
    std::fs::write(r.p(SCRIPT_PATH), script).unwrap();
    set_mode(&r.p(SCRIPT_PATH), 0o600);
}

/// The fixture device functions (reviews P268, P269): `/dev/udtest-root`,
/// the fixture root file system's node, is the device in
/// `/fixture/rdev/dev/udtest-root`, and its superblock is
/// `/fixture/sb/dev/udtest-root`.
const LAYOUT_FIXTURE_DEVICES: &str = r#"rdev_of() { cat "/fixture/rdev$1"; }
is_block() { [ -f "/fixture/rdev$1" ]; }
sb_bytes() {
  b=$(dd if="/fixture/sb$1" bs=1 skip="$2" count="$3" 2> /dev/null | od -An -v -tx1) || return 1
  set -f
  # shellcheck disable=SC2086
  set -- $b
  set +f
  printf '%s' "$*"
}"#;

/// The real device the namespace's root lies on, as `major:minor`.
fn root_dev(r: &Root) -> String {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(&r.root).unwrap().dev();
    let major = ((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0x0fff);
    let minor = ((dev >> 12) & 0xffff_ff00) | (dev & 0x00ff);
    format!("{major}:{minor}")
}

/// The mount table line of the namespace's root, of type `fs_type`.
fn root_line(r: &Root, fs_type: &str) -> String {
    format!(
        "21 1 {} / / rw,relatime shared:1 - {fs_type} /dev/udtest-root rw",
        root_dev(r)
    )
}

/// The layout fixture: `mountinfo` as the mount table, and the root's
/// superblock of `kind` (`ext4`, `ext4-casefold`).
fn layout_fixture(r: &Root, mountinfo: &str, kind: &str) {
    for d in ["proc/self", "fixture/rdev/dev", "fixture/sb/dev"] {
        std::fs::create_dir_all(r.p(d)).unwrap();
    }
    for d in [
        "proc",
        "proc/self",
        "fixture",
        "fixture/rdev",
        "fixture/rdev/dev",
        "fixture/sb",
        "fixture/sb/dev",
    ] {
        set_mode(&r.p(d), 0o755);
    }
    let _ = std::fs::remove_file(r.p("proc/self/mountinfo"));
    std::fs::write(r.p("proc/self/mountinfo"), mountinfo).unwrap();
    set_mode(&r.p("proc/self/mountinfo"), 0o444);
    std::fs::write(
        r.p("fixture/rdev/dev/udtest-root"),
        format!("{}\n", root_dev(r)),
    )
    .unwrap();
    let mut sb = vec![0u8; 2048];
    sb[1080] = 0x53;
    sb[1081] = 0xef;
    if kind == "ext4-casefold" {
        sb[1122] = 0x02;
    }
    std::fs::write(r.p("fixture/sb/dev/udtest-root"), sb).unwrap();
}

/// Runs the script with `args`: its exit code, standard output and error.
fn install(r: &Root, args: &[&str]) -> (Option<i32>, String, String) {
    let mut argv = vec!["/usr/bin/sh", SCRIPT_PATH];
    argv.extend_from_slice(args);
    let out = r.command(&argv, &[]).stdin(Stdio::null()).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn install_log(r: &Root) -> Vec<String> {
    std::fs::read_to_string(r.p("stub/install.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Every entry under the root but `/stub`: its kind, mode and contents (a
/// link's target), as seen from outside the namespace.
fn snapshot(r: &Root) -> std::collections::BTreeMap<String, String> {
    use std::os::unix::fs::MetadataExt;
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().display().to_string();
            if rel == "stub" {
                continue;
            }
            let m = std::fs::symlink_metadata(&p).unwrap();
            let mode = m.mode() & 0o7777;
            let v = if m.file_type().is_symlink() {
                format!("link {}", std::fs::read_link(&p).unwrap().display())
            } else if m.is_dir() {
                walk(base, &p, out);
                format!("dir {mode:o}")
            } else {
                let b = std::fs::read(&p).unwrap();
                format!(
                    "file {mode:o} {} {}",
                    b.len(),
                    b.iter().map(|x| u64::from(*x)).sum::<u64>()
                )
            };
            out.insert(rel, v);
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(&r.root, &r.root, &mut out);
    out
}

fn mode_of(r: &Root, inside: &str) -> u32 {
    std::fs::symlink_metadata(r.p(inside))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn install_script_installs_the_bundle_the_wrapper_accepts() {
    let r = root_or_skip!();
    before_install(&r, true, true);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    // The files, each with its mode and exact contents.
    let wrapper = std::fs::read(&master().wrapper).unwrap();
    assert_eq!(std::fs::read(r.p(WRAPPER_PATH)).unwrap(), wrapper);
    assert_eq!(mode_of(&r, WRAPPER_PATH), 0o755);
    // The account helper beside it (PLAN Task 28 Part B2b), as offered.
    assert_eq!(std::fs::read(r.p(XFER_PATH)).unwrap(), XFER_BYTES);
    assert_eq!(mode_of(&r, XFER_PATH), 0o755);
    assert!(out.contains("account helper installed at /usr/local/libexec/update-desk/ud-xfer"));
    let read = |p: &str| std::fs::read_to_string(r.p(p)).unwrap();
    assert_eq!(
        read("/etc/update-desk/request-key"),
        format!("{}\n", hex(&KEY))
    );
    assert_eq!(read("/etc/update-desk/host-id"), format!("{HOST}\n"));
    let sudoers = "update-desk ALL=(root) NOPASSWD: /usr/local/libexec/update-desk/ud-root \"\"\n";
    assert_eq!(read("/etc/sudoers.d/update-desk"), sudoers);
    assert_eq!(read("stub/sudoers-checked"), sudoers, "checked before use");
    assert_eq!(
        read("/etc/update-desk/docker/config.json"),
        r#"{"cliPluginsExtraDirs":["/usr/libexec/docker/cli-plugins"]}"#
    );
    for (p, m) in [
        ("/etc/update-desk/request-key", 0o600),
        ("/etc/update-desk/host-id", 0o600),
        ("/etc/update-desk/npm-user.npmrc", 0o600),
        ("/etc/update-desk/npm-global.npmrc", 0o600),
        ("/etc/update-desk/docker/config.json", 0o600),
        ("/etc/sudoers.d/update-desk", 0o440),
        ("/usr/local/libexec", 0o755),
        ("/usr/local/libexec/update-desk", 0o755),
        ("/etc/update-desk", 0o700),
        ("/etc/update-desk/docker", 0o700),
        ("/var/lib/update-desk", 0o700),
        ("/var/lib/update-desk/requests", 0o700),
        ("/var/lib/update-desk/debs", 0o700),
    ] {
        assert_eq!(mode_of(&r, p), m, "{p}");
    }
    for p in [
        "/etc/update-desk/npm-user.npmrc",
        "/etc/update-desk/npm-global.npmrc",
    ] {
        assert_eq!(read(p), "", "{p}");
    }
    assert_eq!(
        install_log(&r),
        [
            "visudo -cf /etc/sudoers.d/update-desk.ud-new",
            "visudo -c",
            "loginctl enable-linger update-desk",
            "loginctl enable-linger demo",
            "apt-get install -y --no-install-recommends dpkg-repack",
            "frontend noninteractive",
        ]
    );
    let after = snapshot(&r);
    assert!(
        !after.keys().any(|k| k.ends_with(".ud-new")),
        "nothing left beside its place"
    );
    // The wrapper accepts what was installed: a signed `status` with the
    // installed key and host id answers, with the installed file's hash.
    let a = r.status(ID);
    assert_eq!(state(&a), State::Unknown);
    assert_eq!(a.wrapper.sha256, Some(wrapper_sha256()));
    // Again: the same state, and dpkg-repack is not installed twice.
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(out.contains("dpkg-repack is present"), "{out}");
    assert_eq!(snapshot(&r), after);
    assert_eq!(install_log(&r).len(), 6 + 4, "{:?}", install_log(&r));
    assert!(
        !install_log(&r)[6..]
            .iter()
            .any(|l| l.starts_with("apt-get"))
    );
}

#[test]
fn install_script_without_systemd_or_apt_skips_lingering_and_dpkg_repack() {
    let r = root_or_skip!();
    before_install(&r, false, false);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(out.contains("lingering skipped"), "{out}");
    assert_eq!(
        install_log(&r),
        ["visudo -cf /etc/sudoers.d/update-desk.ud-new", "visudo -c"]
    );
    assert!(!r.p("usr/bin/dpkg-repack").exists());
    assert_eq!(mode_of(&r, WRAPPER_PATH), 0o755);
    assert_eq!(state(&r.status(ID)), State::Unknown);
}

#[test]
fn install_script_refuses_unsafe_states_changing_nothing() {
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, &str); 10] = [
        (
            "another file than the release wrapper",
            |r| link_or_copy(&master().env, &r.p("srv/bundle/other")),
            "is not the release wrapper the desk offered",
        ),
        (
            "another file than the release account helper",
            |r| link_or_copy(&master().env, &r.p("srv/bundle/other")),
            "is not the release account helper the desk offered",
        ),
        ("no argument", |_| {}, "usage:"),
        ("the wrapper alone", |_| {}, "usage:"),
        (
            "a group-writable ancestor",
            |r| set_mode(&r.p("var/lib"), 0o775),
            "/var/lib is writable by group or others",
        ),
        (
            "a linked directory",
            |r| std::os::unix::fs::symlink("/srv", r.p("etc/update-desk")).unwrap(),
            "/etc/update-desk is a symbolic link",
        ),
        (
            "an ancestor root does not own",
            |r| {
                std::fs::create_dir(r.p("usr/local/libexec")).unwrap();
                set_mode(&r.p("usr/local/libexec"), 0o755);
                r.bind("/usr/share", "/usr/local/libexec");
            },
            "/usr/local/libexec is not owned by root",
        ),
        (
            "a group-writable key file",
            |r| {
                std::fs::create_dir(r.p("etc/update-desk")).unwrap();
                set_mode(&r.p("etc/update-desk"), 0o700);
                std::fs::write(r.p("etc/update-desk/request-key"), "old\n").unwrap();
                set_mode(&r.p("etc/update-desk/request-key"), 0o620);
            },
            "/etc/update-desk/request-key is writable by group or others",
        ),
        (
            "an npm configuration that is not empty",
            |r| {
                std::fs::create_dir(r.p("etc/update-desk")).unwrap();
                set_mode(&r.p("etc/update-desk"), 0o700);
                std::fs::write(r.p("etc/update-desk/npm-user.npmrc"), "prefix=/x\n").unwrap();
                set_mode(&r.p("etc/update-desk/npm-user.npmrc"), 0o600);
            },
            "npm-user.npmrc is not empty",
        ),
        (
            "no sudoers drop-in directory",
            |r| std::fs::remove_dir(r.p("etc/sudoers.d")).unwrap(),
            "install sudo first",
        ),
    ];
    for (what, arrange, why) in cases {
        let mut r = root_or_skip!();
        before_install(&r, true, true);
        arrange(&mut r);
        let before = snapshot(&r);
        let args: &[&str] = match what {
            "no argument" => &[],
            "the wrapper alone" => &[SOURCE_PATH],
            "another file than the release wrapper" => &["/srv/bundle/other", XFER_SOURCE],
            "another file than the release account helper" => &[SOURCE_PATH, "/srv/bundle/other"],
            _ => &SOURCES,
        };
        let (code, out, err) = install(&r, args);
        assert_eq!(code, Some(1), "{what}: {out}\n{err}");
        assert!(err.contains(why), "{what}: {err}");
        assert_eq!(snapshot(&r), before, "{what}: something changed");
        assert!(install_log(&r).is_empty(), "{what}: {:?}", install_log(&r));
    }
}

/// Review P194: the new rule checks on its own (`visudo -cf`), but the
/// whole configuration with it does not (`visudo -c`). Without an earlier
/// drop-in the new rule is removed; with one, that one is put back exactly
/// (contents and mode), not deleted. Nothing after the rule runs.
#[test]
fn install_script_restores_the_previous_sudoers_rule_when_the_whole_configuration_fails() {
    for previous in [false, true] {
        let r = root_or_skip!();
        before_install(&r, true, true);
        let old = "update-desk ALL=(root) NOPASSWD: /usr/local/libexec/update-desk/ud-root \"\"\n\
                   # an earlier, working rule\n";
        if previous {
            // A new file, not a shared fixture.
            std::fs::write(r.p("etc/sudoers.d/update-desk"), old).unwrap();
            set_mode(&r.p("etc/sudoers.d/update-desk"), 0o440);
        }
        std::fs::write(r.p("stub/visudo-global-fails"), "").unwrap();
        let (code, _, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(1), "{previous}: {err}");
        assert!(
            err.contains("does not check with the new rule"),
            "{previous}: {err}"
        );
        if previous {
            assert!(err.contains("the previous rule was put back"), "{err}");
            assert_eq!(
                std::fs::read_to_string(r.p("etc/sudoers.d/update-desk")).unwrap(),
                old
            );
            assert_eq!(mode_of(&r, "/etc/sudoers.d/update-desk"), 0o440);
        } else {
            assert!(err.contains("so the rule was removed"), "{err}");
            assert!(!r.p("etc/sudoers.d/update-desk").exists());
        }
        for left in ["update-desk.ud-new", "update-desk.ud-old"] {
            assert!(
                !r.p(&format!("etc/sudoers.d/{left}")).exists(),
                "{previous}: {left} left behind"
            );
        }
        assert_eq!(
            install_log(&r),
            ["visudo -cf /etc/sudoers.d/update-desk.ud-new", "visudo -c"],
            "{previous}: nothing after the rule ran"
        );
    }
}

/// With an earlier drop-in and a configuration that checks, the new rule
/// replaces it and no copy is left (review P194).
#[test]
fn install_script_replaces_an_earlier_sudoers_rule() {
    let r = root_or_skip!();
    before_install(&r, true, true);
    std::fs::write(r.p("etc/sudoers.d/update-desk"), "# an earlier rule\n").unwrap();
    set_mode(&r.p("etc/sudoers.d/update-desk"), 0o440);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        std::fs::read_to_string(r.p("etc/sudoers.d/update-desk")).unwrap(),
        "update-desk ALL=(root) NOPASSWD: /usr/local/libexec/update-desk/ud-root \"\"\n"
    );
    assert!(!r.p("etc/sudoers.d/update-desk.ud-old").exists());
}

#[test]
fn install_script_removes_a_sudoers_rule_visudo_refuses() {
    let r = root_or_skip!();
    before_install(&r, true, true);
    std::fs::write(r.p("stub/visudo-fails"), "").unwrap();
    let (code, _, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1));
    assert!(err.contains("visudo refused the sudoers line"), "{err}");
    assert!(!r.p("etc/sudoers.d/update-desk").exists());
    assert!(!r.p("etc/sudoers.d/update-desk.ud-new").exists());
    // Nothing after the rule ran.
    assert_eq!(
        install_log(&r),
        ["visudo -cf /etc/sudoers.d/update-desk.ud-new"]
    );
}

// --- PLAN Task 28 Part B2d: the root read of a user-level item's paths ---

const APP: &str = "/home/demo/app";

/// A request id of its own for the `n`th read of a test.
fn rid(n: u32) -> String {
    format!("{:032x}", 0xb2d0_0000_u128 + u128::from(n))
}

impl Root {
    /// The root read's setup: the kernel's `/proc` bound at `/hostproc`
    /// (the root keeps its synthetic `/proc`, which the stub writes), named
    /// by `/hook/mountinfo`, and an account's install at [`APP`]: a
    /// directory, files, a nested directory, and links never followed (one
    /// to the request key).
    fn root_read_fixture(&mut self) {
        self.dir("/hostproc", 0o755);
        self.bind("/proc", "/hostproc");
        self.put("hook/mountinfo", "/hostproc/self/mountinfo\n");
        self.dir("/home", 0o755);
        self.dir("/home/demo", 0o750);
        self.dir(APP, 0o755);
        self.dir(&format!("{APP}/lib"), 0o750);
        self.dir(&format!("{APP}/lib/deep"), 0o700);
        self.file(&format!("{APP}/VERSION"), "1.2.0\n", 0o644);
        self.file(&format!("{APP}/lib/a.txt"), "alpha", 0o640);
        self.file(&format!("{APP}/lib/deep/b.bin"), "beta beta", 0o600);
        std::os::unix::fs::symlink("lib/a.txt", self.p(&format!("{APP}/current"))).unwrap();
        std::os::unix::fs::symlink(
            "/etc/update-desk/request-key",
            self.p(&format!("{APP}/key")),
        )
        .unwrap();
    }

    fn path_read(&self, n: u32, paths: &[&str]) -> Outcome {
        outcome(&self.apt_run(&act_msg(&rid(n), "path-read", paths))).clone()
    }

    /// The record of `inside` as the test reads it from outside the
    /// namespace, every owner the namespace's uid 0 (the test's own files):
    /// what the wrapper's read must give.
    fn expected_record(&self, inside: &str) -> ud_root_proto::rootread::PathDigest {
        use std::os::unix::fs::MetadataExt;
        use ud_root_proto::PathKind;
        use ud_root_proto::rootread::{PathDigest, TreeEntry};
        /// An entry: its relative path, type, mode, file size and SHA-256,
        /// and link target.
        type Seen = (String, PathKind, u32, Option<(u64, String)>, Option<String>);
        fn walk(p: &Path, rel: &str, out: &mut Vec<Seen>) {
            let Ok(m) = std::fs::symlink_metadata(p) else {
                return;
            };
            let ft = m.file_type();
            let mode = m.mode() & 0o7777;
            if ft.is_symlink() {
                let t = std::fs::read_link(p)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.push((rel.into(), PathKind::Symlink, mode, None, Some(t)));
            } else if ft.is_dir() {
                out.push((rel.into(), PathKind::Directory, mode, None, None));
                let mut names: Vec<String> = std::fs::read_dir(p)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                for n in names {
                    let child = if rel.is_empty() {
                        n.clone()
                    } else {
                        format!("{rel}/{n}")
                    };
                    walk(&p.join(&n), &child, out);
                }
            } else {
                let b = std::fs::read(p).unwrap();
                let sha = hex(&<sha2::Sha256 as sha2::Digest>::digest(&b));
                out.push((
                    rel.into(),
                    PathKind::File,
                    mode,
                    Some((b.len() as u64, sha)),
                    None,
                ));
            }
        }
        let mut v = Vec::new();
        walk(&self.p(inside), "", &mut v);
        let entries: Vec<TreeEntry<'_>> = v
            .iter()
            .map(|(rel, kind, mode, file, target)| TreeEntry {
                rel,
                kind: *kind,
                mode: *mode,
                uid: 0,
                gid: 0,
                size: file.as_ref().map(|f| f.0),
                sha256: file.as_ref().map(|f| f.1.as_str()),
                target: target.as_deref(),
            })
            .collect();
        PathDigest::of(inside, &entries)
    }
}

/// PLAN Task 28 Part B2d: `path-read` reads a tree as root and gives its
/// record, the test's own reading of it: every entry by type, mode, owner,
/// size and content, each link by its target and never followed (the
/// request key is not read). An absent path reads absent. Nothing is run:
/// no stub program was called but the unit's manager. Every answer is
/// sealed (`read_answer`).
#[test]
fn path_read_gives_the_trees_record_and_follows_nothing() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    let o = r.path_read(1, &[APP, "/home/demo/none"]);
    assert!(o.refused.is_none(), "{o:?}");
    assert!(o.complete && !o.changed);
    let reads = o.reads.clone().unwrap();
    assert_eq!(reads.len(), 2);
    let app = &reads[0];
    assert_eq!(*app, r.expected_record(APP));
    assert_eq!(
        (app.kind, app.entries, app.size),
        (Some(ud_root_proto::PathKind::Directory), 8, 6 + 5 + 9)
    );
    assert_eq!(reads[1].path, "/home/demo/none");
    assert_eq!((reads[1].kind, reads[1].entries), (None, 0));
    // No program of the host's, nor the account's, ran for it.
    for prog in ["dpkg-query", "dpkg-deb", "apt-get", "dpkg", "perl", "true"] {
        assert!(r.calls(prog).is_empty(), "{prog} ran");
    }
}

/// PLAN Task 28 Part B2d: each change between two reads is seen: a byte
/// changed in place (same size), an entry added, an entry removed, a
/// directory swapped for a link at a component inside the tree; a link at a
/// component above the path refuses the read (`path_parent_unusable`),
/// never followed.
#[test]
fn path_read_sees_a_changed_byte_an_added_or_missing_entry_and_a_swapped_link() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    let before = r.path_read(1, &[APP]).reads.unwrap()[0].clone();
    assert_eq!(before, r.expected_record(APP));
    let differs = |o: &Outcome| {
        let got = o.reads.clone().unwrap_or_else(|| panic!("refused: {o:?}"))[0].clone();
        assert_ne!(got.sha256, before.sha256, "{got:?}");
        got
    };
    // One byte, same size.
    r.file(&format!("{APP}/lib/a.txt"), "alphA", 0o640);
    let got = differs(&r.path_read(2, &[APP]));
    assert_eq!((got.entries, got.size), (before.entries, before.size));
    assert_eq!(got, r.expected_record(APP));
    r.file(&format!("{APP}/lib/a.txt"), "alpha", 0o640);
    assert_eq!(r.path_read(3, &[APP]).reads.unwrap()[0], before);
    // An entry added, then one missing.
    r.file(&format!("{APP}/added"), "", 0o644);
    assert_eq!(differs(&r.path_read(4, &[APP])).entries, before.entries + 1);
    std::fs::remove_file(r.p(&format!("{APP}/added"))).unwrap();
    std::fs::remove_file(r.p(&format!("{APP}/VERSION"))).unwrap();
    assert_eq!(differs(&r.path_read(5, &[APP])).entries, before.entries - 1);
    r.file(&format!("{APP}/VERSION"), "1.2.0\n", 0o644);
    // A directory swapped for a link to a copy of itself: the link is
    // recorded, the copy not read.
    let lib = r.p(&format!("{APP}/lib"));
    r.dir("/home/demo/elsewhere", 0o750);
    std::fs::rename(&lib, r.p("/home/demo/elsewhere/lib")).unwrap();
    std::os::unix::fs::symlink("/home/demo/elsewhere/lib", &lib).unwrap();
    let got = differs(&r.path_read(6, &[APP]));
    assert_eq!(got.entries, before.entries - 3);
    // A link at a component above the path.
    std::fs::remove_file(&lib).unwrap();
    std::fs::rename(r.p("/home/demo/elsewhere/lib"), &lib).unwrap();
    std::fs::rename(r.p("/home/demo"), r.p("/home/real")).unwrap();
    std::os::unix::fs::symlink("/home/real", r.p("/home/demo")).unwrap();
    let o = r.path_read(7, &[APP]);
    assert_eq!(
        refused_with(&o),
        (Refusal::PathParentUnusable, Some("/home/demo".into()))
    );
    assert!(o.reads.is_none());
}

/// PLAN Task 28 Part B2d: a FIFO, a device, a socket, a mount point inside
/// the tree (a directory of the same file system bound there: the device
/// numbers agree, the mount ids do not) each refuse the whole read
/// (`entry_unsupported`, naming the entry), with nothing returned and
/// nothing opened (a FIFO is never waited on).
#[test]
fn path_read_refuses_fifos_devices_sockets_and_nested_mounts() {
    for case in ["fifo", "device", "socket", "mount"] {
        let mut r = root_or_skip!();
        r.root_read_fixture();
        let at = format!("{APP}/lib/{case}");
        match case {
            "fifo" => assert!(
                Command::new("mkfifo")
                    .arg(r.p(&at))
                    .status()
                    .unwrap()
                    .success()
            ),
            "device" => {
                r.file(&at, "", 0o644);
                r.bind("/dev/null", &at);
            }
            "socket" => {
                let _l = scratch::bind_socket(&r.p(&at));
            }
            _ => {
                r.dir(&at, 0o755);
                r.dir("/srv/other", 0o755);
                r.file("/srv/other/x", "x", 0o644);
                let other = r.p("/srv/other").to_str().unwrap().to_owned();
                r.bind(&other, &at);
            }
        }
        let o = r.path_read(1, &[APP]);
        assert_eq!(
            refused_with(&o),
            (Refusal::EntryUnsupported, Some(at.clone())),
            "{case}"
        );
        assert!(o.reads.is_none(), "{case}");
    }
}

/// PLAN Task 28 Part B2d: each bound (entries, bytes, one file's bytes,
/// time), lowered below what the tree needs, refuses the whole read
/// (`read_limit`): no partial record.
#[test]
fn path_read_bounds_each_refuse_the_whole_read() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    let whole = r.path_read(1, &[APP]);
    assert!(whole.refused.is_none(), "{whole:?}");
    let whole = whole.reads.expect("the unbounded read");
    for (n, (bound, value)) in [("entries", 7), ("bytes", 19), ("file", 8), ("secs", 0)]
        .into_iter()
        .enumerate()
    {
        r.put("hook/read-limits", &format!("{bound} {value}\n"));
        let o = r.path_read(2 + n as u32, &[APP, "/home/demo/zzz"]);
        assert_eq!(refused_with(&o).0, Refusal::ReadLimit, "{bound}: {o:?}");
        assert!(o.reads.is_none(), "{bound}");
    }
    // At exactly what the tree needs, it is read.
    r.put("hook/read-limits", "entries 8\nbytes 20\nfile 9\n");
    let o = r.path_read(9, &[APP]);
    assert!(o.refused.is_none(), "{o:?}");
    assert_eq!(o.reads, Some(whole), "the same record as unbounded");
}

/// PLAN Task 28 Part B2d, owner decision 50: a path beneath a FUSE or
/// network mount (a stand-in, `/hook/fs-as`: the namespace cannot make
/// one), of any FUSE family type (review P233-C3: `fuseblk.<x>` too), is
/// refused at that mount (`file_system_unsupported`) and nothing beneath
/// it is read: on a host not ticked *user files are on network storage*
/// that refusal fails the item; on a ticked one it falls back, labelled
/// (the desk's side, `ud-exec/tests/run_user.rs`).
#[test]
fn path_read_never_reads_through_fuse_or_network_file_systems() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    for (n, t) in ["nfs4", "cifs", "fuse.sshfs", "fuseblk", "fuseblk.ntfs"]
        .into_iter()
        .enumerate()
    {
        r.put("hook/fs-as", &format!("/home/demo {t}\n"));
        let o = r.path_read(1 + n as u32, &[APP]);
        assert_eq!(
            refused_with(&o),
            (Refusal::FileSystemUnsupported, Some("/home/demo".into())),
            "{t}"
        );
        assert!(o.reads.is_none(), "{t}");
    }
    r.put("hook/fs-as", "");
    assert_eq!(
        r.path_read(40, &[APP]).reads.unwrap()[0],
        r.expected_record(APP)
    );
}

/// Review P233-C2, P234's note: an unresolved automount point (a stand-in
/// through `/hook/automount`: the namespace cannot make an `autofs`
/// trigger) at `/` or above the path refuses the read at that point
/// (`file_system_unsupported`) before it is opened, so nothing is
/// mounted; one at the path itself, the tree's top, or inside the tree
/// refuses it as a mount point there (`entry_unsupported`). Without it, the
/// same tree reads, through the path-only opens, `/` included.
#[test]
fn an_unresolved_automount_is_refused_before_it_is_opened() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    for (n, (at, code)) in [
        ("/", Refusal::FileSystemUnsupported),
        ("/home/demo", Refusal::FileSystemUnsupported),
        (APP, Refusal::EntryUnsupported),
    ]
    .into_iter()
    .enumerate()
    {
        r.put("hook/automount", &format!("{at}\n"));
        let o = r.path_read(1 + n as u32, &[APP]);
        assert_eq!(refused_with(&o), (code, Some(at.into())), "{at}");
        assert!(o.reads.is_none());
    }
    let lib = format!("{APP}/lib");
    r.put("hook/automount", &format!("{lib}\n"));
    let o = r.path_read(4, &[APP]);
    assert_eq!(refused_with(&o), (Refusal::EntryUnsupported, Some(lib)));
    r.put("hook/automount", "");
    assert_eq!(
        r.path_read(5, &[APP]).reads.unwrap()[0],
        r.expected_record(APP)
    );
}

/// Review P236-C1: `path-read` refuses (here a network file system, the
/// `/hook/fs-as` stand-in) and its step exits 1; `record-result` stores
/// systemd's true record, `exit-code`, `exited`, 1, renames it in, and then
/// its directory sync fails (`/hook/fail-state-write`), so it exits 9.
/// The record is true and only its durability failed: `status`, once the
/// unit is gone, answers *ended* with exactly that result and the read's
/// refusal, sealed (`read_answer`). Were the state to revert to the record
/// before (a crash before the sync landed), the same `status` answers
/// *interrupted*, which the desk makes uncertain.
#[test]
fn a_record_whose_directory_sync_failed_is_served_as_written() {
    let mut r = root_or_skip!();
    r.root_read_fixture();
    r.put("hook/fs-as", "/home/demo nfs4\n");
    // The default stub manager marks the unit loaded and runs nothing.
    let a = r.send(&frame(&act_msg(ID, "path-read", &[APP])));
    assert_eq!(state(&a), State::Started);
    let unit = format!("0::/system.slice/ud-req-{ID}.service\n");
    assert_eq!(r.step(ID, &unit), Some(1), "a refusal exits 1");
    let state_file = r.p(&format!("var/lib/update-desk/requests/{ID}.state"));
    let before = std::fs::read(&state_file).unwrap();
    r.put("hook/fail-state-write", "dir-sync\n");
    std::fs::write(r.p("proc/self/cgroup"), &unit).unwrap();
    let env = [
        ("SERVICE_RESULT", "exit-code"),
        ("EXIT_CODE", "exited"),
        ("EXIT_STATUS", "1"),
    ];
    let (code, written) = r.record(ID, &env);
    assert_eq!(code, Some(silent_status(Refusal::Io)), "the sync failed");
    assert!(written.is_empty());
    std::fs::remove_file(r.p("hook/fail-state-write")).unwrap();
    r.unload(ID);
    let reply = r.status(ID).reply.unwrap();
    assert_eq!(reply.state, State::Ended);
    let result = reply.result.clone().unwrap();
    assert_eq!(
        (
            result.service_result.as_str(),
            result.exit_code.as_deref(),
            result.exit_status.as_deref()
        ),
        ("exit-code", Some("exited"), Some("1"))
    );
    assert_eq!(
        refused_with(outcome(&reply)),
        (Refusal::FileSystemUnsupported, Some("/home/demo".into()))
    );
    // The state as it was before `record-result`: *started*, no result,
    // the unit gone.
    std::fs::write(&state_file, &before).unwrap();
    assert_eq!(state(&r.status(ID)), State::Interrupted);
}

// --- PLAN Task 28 Part B2d, second slice: `file-read`, a user-level
// item's version file read as root ---

const VENV: &str = "/home/demo/venv";
const SITE: &str = "/home/demo/venv/lib/python3.11/site-packages";
const METADATA_HEAD: &str = "Metadata-Version: 2.1\nName: demo-tool\nVersion: 1.3.0\n";

impl Root {
    /// [`Root::root_read_fixture`] with a venv at [`VENV`]: one project's
    /// `.dist-info` (`demo_tool-1.3.0`, its `METADATA` a header block and a
    /// long description), another project's, and a `lib` entry that is not
    /// a Python's.
    fn file_read_fixture(&mut self) {
        self.root_read_fixture();
        // Review P238: the item's account, `demo`, in root's own account
        // database (uid 1000, and a member of group 0, the namespace's only
        // group, so the group bits apply to it); its home and everything in
        // it its own (`/hook/uid-as`: the namespace maps one uid, so the
        // owner the wrapper compares is a stand-in).
        self.file(
            "/etc/passwd",
            "root:x:0:0:root:/root:/bin/sh\ndemo:x:1000:1000::/home/demo:/bin/sh\n",
            0o644,
        );
        self.file("/etc/group", "root:x:0:demo\ndemo:x:1000:\n", 0o644);
        self.uid_as(&[]);
        self.dir(&format!("{VENV}/lib/other"), 0o755);
        self.dir(&format!("{SITE}/demo_tool-1.3.0.dist-info"), 0o755);
        self.dir(&format!("{SITE}/other_tool-2.0.dist-info"), 0o755);
        self.file(
            &format!("{SITE}/demo_tool-1.3.0.dist-info/METADATA"),
            &format!("{METADATA_HEAD}\nA long description.\nVersion: 9.9.9\n"),
            0o644,
        );
        self.file(
            &format!("{SITE}/other_tool-2.0.dist-info/METADATA"),
            "Name: other-tool\nVersion: 2.0\n",
            0o644,
        );
    }

    /// `/hook/uid-as`: `demo`'s home its own, and `extra` (`<path> <uid>`
    /// lines; the longest matching path wins).
    fn uid_as(&self, extra: &[&str]) {
        let mut t = "/home/demo 1000\n".to_owned();
        for l in extra {
            t.push_str(l);
            t.push('\n');
        }
        self.put("hook/uid-as", &t);
    }

    /// A `file-read` for `demo`: `args` are the form's after the account.
    fn file_read(&self, n: u32, args: &[&str]) -> Outcome {
        let mut a = vec![args[0], "demo"];
        a.extend(&args[1..]);
        outcome(&self.apt_run(&act_msg(&rid(100 + n), "file-read", &a))).clone()
    }

    /// `file-read file` of the install's `VERSION`.
    fn version_read(&self, n: u32) -> Outcome {
        self.file_read(n, &["file", APP, &format!("{APP}/VERSION")])
    }

    fn dist_info_read(&self, n: u32) -> Outcome {
        self.file_read(n, &["dist-info", VENV, VENV, "demo-tool"])
    }
}

/// The bytes a `file-read` gave; `None`: absent.
fn file_bytes(o: &Outcome) -> Option<Vec<u8>> {
    assert!(o.refused.is_none(), "refused: {o:?}");
    assert!(o.complete && !o.changed);
    o.file
        .as_ref()
        .unwrap_or_else(|| panic!("no answer: {o:?}"))
        .bytes()
}

/// PLAN Task 28 Part B2d, second slice: `file-read file` reads the
/// version reader's file as root and gives its bytes, sealed
/// (`read_answer`), and a `dist-info` read the header block of the one
/// matching `METADATA` only (its description, which repeats a `Version:`,
/// is not returned). An absent file, an absent install root, a venv with
/// no such project, are absent, never refused. No program runs.
#[test]
fn file_read_gives_the_files_bytes_and_a_metadata_header_as_root_reads_them() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let o = r.version_read(1);
    assert_eq!(o.file.as_ref().unwrap().path, format!("{APP}/VERSION"));
    assert_eq!(file_bytes(&o).unwrap(), b"1.2.0\n");
    // Changed between two reads: seen.
    r.file(&format!("{APP}/VERSION"), "1.3.0\n", 0o644);
    assert_eq!(file_bytes(&r.version_read(2)).unwrap(), b"1.3.0\n");
    assert_eq!(
        file_bytes(&r.file_read(3, &["file", APP, &format!("{APP}/none")])),
        None
    );
    assert_eq!(
        file_bytes(&r.file_read(4, &["file", APP, &format!("{APP}/lib/none/VERSION")])),
        None
    );
    assert_eq!(
        file_bytes(&r.file_read(5, &["file", "/home/demo/gone", &format!("{APP}/VERSION")])),
        None
    );
    let o = r.dist_info_read(6);
    assert_eq!(o.file.as_ref().unwrap().path, VENV);
    assert_eq!(file_bytes(&o).unwrap(), METADATA_HEAD.as_bytes());
    assert_eq!(
        file_bytes(&r.file_read(7, &["dist-info", VENV, VENV, "absent-tool"])),
        None
    );
    assert_eq!(
        file_bytes(&r.file_read(8, &["dist-info", VENV, "/home/demo/none", "demo-tool"])),
        None
    );
    for prog in [
        "dpkg-query",
        "dpkg-deb",
        "apt-get",
        "dpkg",
        "perl",
        "true",
        "python3",
    ] {
        assert!(r.calls(prog).is_empty(), "{prog} ran");
    }
}

/// PLAN Task 28 Part B2d, second slice: a link at a component above the
/// file (`path_parent_unusable`, never followed); and at the file itself a
/// link, a FIFO (never opened, so never waited on), a device, a mount (a
/// file of the same file system bound over it) or a second hard link each
/// refuse the read (`entry_unsupported`); a file another account owns
/// (`/hook/uid-as`: the namespace maps one uid) refuses it as not the
/// account's own (review P238: `account_access_denied`). Nothing is
/// returned.
#[test]
fn file_read_refuses_links_fifos_devices_mounts_and_another_owners_file() {
    let version = format!("{APP}/VERSION");
    for case in ["parent", "link", "fifo", "device", "mount", "hard", "owner"] {
        let mut r = root_or_skip!();
        r.file_read_fixture();
        let mut code = Refusal::EntryUnsupported;
        let mut at = version.clone();
        match case {
            "parent" => {
                std::fs::rename(r.p("/home/demo"), r.p("/home/real")).unwrap();
                std::os::unix::fs::symlink("/home/real", r.p("/home/demo")).unwrap();
                code = Refusal::PathParentUnusable;
                at = "/home/demo".into();
            }
            "link" => {
                std::fs::remove_file(r.p(&version)).unwrap();
                std::os::unix::fs::symlink("lib/a.txt", r.p(&version)).unwrap();
            }
            "fifo" => {
                std::fs::remove_file(r.p(&version)).unwrap();
                assert!(
                    Command::new("mkfifo")
                        .arg(r.p(&version))
                        .status()
                        .unwrap()
                        .success()
                );
            }
            "device" => r.bind("/dev/null", &version),
            "mount" => {
                r.dir("/srv/other", 0o755);
                r.file("/srv/other/VERSION", "9.9.9\n", 0o644);
                let other = r.p("/srv/other/VERSION").to_str().unwrap().to_owned();
                r.bind(&other, &version);
            }
            "hard" => std::fs::hard_link(r.p(&version), r.p(&format!("{APP}/VERSION.2"))).unwrap(),
            _ => {
                r.uid_as(&[&format!("{version} 0")]);
                code = Refusal::AccountAccessDenied;
            }
        }
        let o = r.version_read(1);
        assert_eq!(refused_with(&o), (code, Some(at)), "{case}");
        assert!(o.file.is_none(), "{case}");
    }
}

/// PLAN Task 28 Part B2d, second slice: beneath a FUSE or network mount
/// (the `/hook/fs-as` stand-in), and at an unresolved automount point (the
/// `/hook/automount` stand-in) above the file, the read is refused there
/// (`file_system_unsupported`), nothing beneath opened; an automount point
/// at the file is a mount point there (`entry_unsupported`).
#[test]
fn file_read_never_reads_through_fuse_network_or_an_automount() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let version = format!("{APP}/VERSION");
    for (n, t) in ["nfs4", "cifs", "fuse.sshfs", "fuseblk.ntfs"]
        .into_iter()
        .enumerate()
    {
        r.put("hook/fs-as", &format!("/home/demo {t}\n"));
        let o = r.version_read(1 + n as u32);
        assert_eq!(
            refused_with(&o),
            (Refusal::FileSystemUnsupported, Some("/home/demo".into())),
            "{t}"
        );
        let o = r.dist_info_read(11 + n as u32);
        assert_eq!(refused_with(&o).0, Refusal::FileSystemUnsupported, "{t}");
    }
    r.put("hook/fs-as", "");
    for (n, (at, code)) in [
        ("/home/demo", Refusal::FileSystemUnsupported),
        (APP, Refusal::FileSystemUnsupported),
        (version.as_str(), Refusal::EntryUnsupported),
    ]
    .into_iter()
    .enumerate()
    {
        r.put("hook/automount", &format!("{at}\n"));
        let o = r.version_read(21 + n as u32);
        assert_eq!(refused_with(&o), (code, Some(at.into())), "{at}");
        assert!(o.file.is_none());
    }
    r.put("hook/automount", &format!("{SITE}\n"));
    assert_eq!(
        refused_with(&r.dist_info_read(31)),
        (Refusal::FileSystemUnsupported, Some(SITE.into()))
    );
    r.put("hook/automount", "");
    assert_eq!(file_bytes(&r.version_read(32)).unwrap(), b"1.2.0\n");
}

/// PLAN Task 28 Part B2d, second slice: the size bound (`/hook/read-limits`
/// `version`, lowered): a file larger refuses the read (`read_limit`), one
/// exactly at it is read; a `METADATA` larger than it is read when its
/// header block ends within it, and refused when it does not; a venv
/// directory of more names than its bound (`names`) refuses it.
#[test]
fn file_read_bounds_refuse_the_read() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    r.put("hook/read-limits", "version 5\n");
    assert_eq!(
        refused_with(&r.version_read(1)),
        (Refusal::ReadLimit, Some(format!("{APP}/VERSION")))
    );
    r.put("hook/read-limits", "version 6\n");
    assert_eq!(file_bytes(&r.version_read(2)).unwrap(), b"1.2.0\n");
    let head = METADATA_HEAD.len();
    r.put("hook/read-limits", &format!("version {}\n", head + 1));
    assert_eq!(
        file_bytes(&r.dist_info_read(3)).unwrap(),
        METADATA_HEAD.as_bytes()
    );
    r.put("hook/read-limits", &format!("version {head}\n"));
    assert_eq!(
        refused_with(&r.dist_info_read(4)),
        (Refusal::ReadLimit, Some(VENV.into()))
    );
    r.put("hook/read-limits", "names 1\n");
    assert_eq!(refused_with(&r.dist_info_read(5)).0, Refusal::ReadLimit);
    r.put("hook/read-limits", "");
    assert_eq!(
        file_bytes(&r.dist_info_read(6)).unwrap(),
        METADATA_HEAD.as_bytes()
    );
}

/// PLAN Task 28 Part B2d, second slice: the `dist-info` read refuses what
/// the account's `pip_metadata` reader cannot read either: two matching
/// `.dist-info` directories (*ambiguous*), a matching name that is a link,
/// a `python3*` entry of `lib` that is a link (`entry_unsupported`), and
/// another account's `METADATA`.
#[test]
fn a_dist_info_read_refuses_what_the_accounts_reader_cannot_tell() {
    for case in ["two", "link", "python", "owner"] {
        let mut r = root_or_skip!();
        r.file_read_fixture();
        let at = match case {
            "two" => {
                r.dir(&format!("{SITE}/demo.tool-1.4.0.dist-info"), 0o755);
                VENV.to_owned()
            }
            "link" => {
                let d = format!("{SITE}/demo_tool-1.3.0.dist-info");
                std::fs::rename(r.p(&d), r.p("/home/demo/elsewhere")).unwrap();
                std::os::unix::fs::symlink("/home/demo/elsewhere", r.p(&d)).unwrap();
                d
            }
            "python" => {
                let p = format!("{VENV}/lib/python3.12");
                std::os::unix::fs::symlink("python3.11", r.p(&p)).unwrap();
                p
            }
            _ => {
                let m = format!("{SITE}/demo_tool-1.3.0.dist-info/METADATA");
                r.uid_as(&[&format!("{m} 0")]);
                m
            }
        };
        let code = if case == "owner" {
            Refusal::AccountAccessDenied
        } else {
            Refusal::EntryUnsupported
        };
        let o = r.dist_info_read(1);
        assert_eq!(refused_with(&o), (code, Some(at)), "{case}");
        assert!(o.file.is_none(), "{case}");
    }
}

// --- Review P246-C4: a held `dist-info` read, its derivation held to the
// denylist it carries ---

impl Root {
    /// `file-read dist-info-held` of [`VENV`]'s `demo-tool`, carrying
    /// `patterns` (the owner's, canonical and sorted).
    fn held_read(&self, n: u32, patterns: &[&str]) -> Outcome {
        let mut a = vec!["dist-info-held", VENV, VENV, "demo-tool"];
        a.extend(patterns);
        self.file_read(n, &a)
    }
}

/// Review P246-C4: the held form reads the one `METADATA` header as the
/// plain form does when nothing it derives is denied (no patterns, or
/// unrelated ones); and each derived path is checked before it is listed,
/// looked at or opened. An owner pattern on `lib`, on a `python3*` entry,
/// on the matching `dist-info` or on any of their components is
/// `read_path_denied`, naming the venv only (the install root is checked
/// too, before it is opened), even where the plain form
/// would have read the file or refused it for another reason: a missing
/// venv (absent), a second `python3*` entry that is a link, a matching
/// `dist-info` that is a link (`entry_unsupported`), another account's
/// `METADATA` (`account_access_denied`); so the denied path was never
/// opened. A denied second Python, beside the one holding the package, is
/// refused too, as the account's read is. The plain form is unchanged.
#[test]
fn p246_c4_a_held_dist_info_read_checks_each_derived_path_before_opening_it() {
    let denied = (Refusal::ReadPathDenied, Some(VENV.to_owned()));
    {
        let mut r = root_or_skip!();
        r.file_read_fixture();
        for (n, p) in [
            (1, &[][..]),
            (2, &["*.bak", "other_tool-2.0.dist-info/metadata"][..]),
        ] {
            let o = r.held_read(n, p);
            assert_eq!(o.file.as_ref().unwrap().path, VENV, "{p:?}");
            assert_eq!(file_bytes(&o).unwrap(), METADATA_HEAD.as_bytes(), "{p:?}");
        }
        for (n, p) in [
            (3, "lib"),
            (4, "venv/lib"),
            (5, "python3.11"),
            (6, "site-packages"),
            (7, "demo_tool-1.3.0.dist-info"),
            (8, "demo_tool-*"),
            (9, "metadata"),
        ] {
            let o = r.held_read(n, &[p]);
            assert_eq!(refused_with(&o), denied.clone(), "{p}");
            assert!(o.file.is_none(), "{p}");
        }
        // A second Python, denied, beside the one holding the package.
        r.dir(&format!("{VENV}/lib/python3.12/site-packages"), 0o755);
        assert_eq!(
            refused_with(&r.held_read(10, &["python3.12"])),
            denied.clone()
        );
        assert_eq!(
            file_bytes(&r.dist_info_read(11)).unwrap(),
            METADATA_HEAD.as_bytes(),
            "the plain form is unchanged"
        );
    }
    // Checked before anything is opened: a venv that is not there.
    {
        let mut r = root_or_skip!();
        r.file_read_fixture();
        let o = r.file_read(
            1,
            &[
                "dist-info-held",
                VENV,
                "/home/demo/none",
                "demo-tool",
                "lib",
            ],
        );
        assert_eq!(
            refused_with(&o),
            (Refusal::ReadPathDenied, Some("/home/demo/none".into()))
        );
        assert_eq!(
            file_bytes(&r.file_read(2, &["dist-info", VENV, "/home/demo/none", "demo-tool"])),
            None
        );
        // The install root too, though the venv named is another.
        let o = r.file_read(
            3,
            &[
                "dist-info-held",
                VENV,
                "/home/demo/none",
                "demo-tool",
                "venv",
            ],
        );
        assert_eq!(
            refused_with(&o),
            (Refusal::ReadPathDenied, Some("/home/demo/none".into()))
        );
    }
    // Before it is looked at or opened: what the plain form refuses for
    // another reason is `read_path_denied` when the path is denied.
    for case in ["python", "link", "owner"] {
        let mut r = root_or_skip!();
        r.file_read_fixture();
        let (pattern, plain) = match case {
            "python" => {
                let p = format!("{VENV}/lib/python3.12");
                std::os::unix::fs::symlink("python3.11", r.p(&p)).unwrap();
                ("python3.12", (Refusal::EntryUnsupported, Some(p)))
            }
            "link" => {
                let d = format!("{SITE}/demo_tool-1.3.0.dist-info");
                std::fs::rename(r.p(&d), r.p("/home/demo/elsewhere")).unwrap();
                std::os::unix::fs::symlink("/home/demo/elsewhere", r.p(&d)).unwrap();
                (
                    "demo_tool-1.3.0.dist-info",
                    (Refusal::EntryUnsupported, Some(d)),
                )
            }
            _ => {
                let m = format!("{SITE}/demo_tool-1.3.0.dist-info/METADATA");
                r.uid_as(&[&format!("{m} 0")]);
                (
                    "demo_tool-1.3.0.dist-info",
                    (Refusal::AccountAccessDenied, Some(m)),
                )
            }
        };
        assert_eq!(refused_with(&r.dist_info_read(1)), plain, "{case}");
        let o = r.held_read(2, &[pattern]);
        assert_eq!(refused_with(&o), denied.clone(), "{case}");
        assert!(o.file.is_none(), "{case}");
    }
}

// --- Review P238: the read is the item's account's, as far as it could
// read itself ---

/// Review P238-C1, the route as written: an earlier administrator's
/// install left a root-owned sibling of the item's install root holding a
/// root-only (0600) `VERSION`. After the backup the item's account, which
/// can write its home, renames its install root aside and the sibling into
/// its name. The read is refused at the install root (not the account's
/// own: `account_access_denied`), and nothing of the root-only file is
/// returned. Before the swap the same read reads the account's file.
#[test]
fn file_read_refuses_an_install_root_swapped_for_a_root_owned_directory() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    r.dir("/home/demo/admin-app", 0o755);
    r.file("/home/demo/admin-app/VERSION", "secret-9.9.9\n", 0o600);
    r.uid_as(&["/home/demo/admin-app 0"]);
    assert_eq!(file_bytes(&r.version_read(1)).unwrap(), b"1.2.0\n");
    std::fs::rename(r.p(APP), r.p("/home/demo/app.aside")).unwrap();
    std::fs::rename(r.p("/home/demo/admin-app"), r.p(APP)).unwrap();
    // The owner root sees at the name now: root's (the stand-in follows
    // the directory, not the name).
    r.uid_as(&[&format!("{APP} 0"), "/home/demo/app.aside 1000"]);
    let o = r.version_read(2);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(APP.into()))
    );
    assert!(o.file.is_none());
    // The account's own install root again, but the root-only file in it
    // (its owner root, its mode 0600): refused at the file.
    r.uid_as(&[&format!("{APP}/VERSION 0")]);
    let o = r.version_read(3);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(format!("{APP}/VERSION")))
    );
    assert!(o.file.is_none());
}

/// Review P238-C1: the account is root's own account database's: a name
/// it does not hold, one it holds twice, or one whose uid is 0 refuses the
/// read (`account_access_denied`, naming `/etc/passwd`), nothing read.
#[test]
fn file_read_takes_the_account_from_roots_own_account_database() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let version = format!("{APP}/VERSION");
    let read_as = |r: &Root, n: u32, account: &str| {
        outcome(&r.apt_run(&act_msg(
            &rid(300 + n),
            "file-read",
            &["file", account, APP, &version],
        )))
        .clone()
    };
    for (n, account) in ["mallory", "root"].into_iter().enumerate() {
        let o = read_as(&r, n as u32, account);
        assert_eq!(
            refused_with(&o),
            (Refusal::AccountAccessDenied, Some("/etc/passwd".into())),
            "{account}"
        );
        assert!(o.file.is_none());
    }
    r.file(
        "/etc/passwd",
        "demo:x:1000:1000::/home/demo:/bin/sh\ndemo:x:1001:1001::/x:/bin/sh\n",
        0o644,
    );
    let o = read_as(&r, 5, "demo");
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some("/etc/passwd".into()))
    );
}

/// Review P238-C2, the benign route as written: the install root is the
/// account's, its reader reads `/home/demo/state/VERSION`, the account's
/// own file, in a root-owned `state` an administrator later made 0700. The
/// account cannot reach it, so neither does the read
/// (`account_access_denied` at `state`, before anything in it is looked
/// at). Likewise a file of the account's that is not readable by it (mode
/// 0000), and, in a venv, a root-owned `lib` it can search but not list
/// (0711).
#[test]
fn file_read_refuses_what_the_account_cannot_reach_through_its_parents() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let state = "/home/demo/state";
    let version = format!("{state}/VERSION");
    r.dir(state, 0o755);
    r.file(&version, "1.2.0\n", 0o644);
    r.uid_as(&[&format!("{state} 0"), &format!("{version} 1000")]);
    let read = |r: &Root, n: u32| r.file_read(n, &["file", APP, &version]);
    assert_eq!(file_bytes(&read(&r, 1)).unwrap(), b"1.2.0\n");
    set_mode(&r.p(state), 0o700);
    let o = read(&r, 2);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(state.into()))
    );
    assert!(o.file.is_none());
    set_mode(&r.p(state), 0o755);
    set_mode(&r.p(&version), 0o000);
    let o = read(&r, 3);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(version.clone()))
    );
    assert!(o.file.is_none());
    let lib = format!("{VENV}/lib");
    r.uid_as(&[&format!("{lib} 0")]);
    set_mode(&r.p(&lib), 0o711);
    let o = r.dist_info_read(4);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(lib.clone()))
    );
    set_mode(&r.p(&lib), 0o755);
    r.uid_as(&[]);
    assert_eq!(
        file_bytes(&r.dist_info_read(5)).unwrap(),
        METADATA_HEAD.as_bytes()
    );
}

/// The access ACL `entries` (tag, permission, id), as the kernel stores it
/// in `system.posix_acl_access`.
fn acl_xattr(entries: &[(u16, u16, u32)]) -> Vec<u8> {
    let mut b = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in entries {
        b.extend(tag.to_le_bytes());
        b.extend(perm.to_le_bytes());
        b.extend(id.to_le_bytes());
    }
    b
}

/// Review P238-C2, an ACL: a root-owned `state` of mode 0755, whose access
/// ACL gives its owning group and that group by name no access, its mask
/// and other entry `r-x` (so its mode bits stay 0755). The account is in
/// that group: the mode bits alone would let it search `state` (its group
/// bits, the mask, `r-x`), but the kernel's ACL check stops at the
/// matching group entries and denies it; so does the read
/// (`account_access_denied` at `state`). Without the ACL the same read
/// reads the file. The ACL is set by the test's own account, outside the
/// namespace, naming that account's group, the namespace's group 0.
#[test]
fn file_read_judges_access_by_the_access_acl_as_the_kernel_does() {
    use std::os::unix::fs::MetadataExt;
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let state = "/home/demo/state";
    let version = format!("{state}/VERSION");
    r.dir(state, 0o755);
    r.file(&version, "1.2.0\n", 0o644);
    r.uid_as(&[&format!("{state} 0"), &format!("{version} 1000")]);
    let read = |r: &Root, n: u32| r.file_read(n, &["file", APP, &version]);
    assert_eq!(file_bytes(&read(&r, 1)).unwrap(), b"1.2.0\n");
    let gid = std::fs::metadata(r.p(state)).unwrap().gid();
    const UNDEF: u32 = u32::MAX;
    let acl = acl_xattr(&[
        (0x01, 7, UNDEF),
        (0x04, 0, UNDEF),
        (0x08, 0, gid),
        (0x10, 5, UNDEF),
        (0x20, 5, UNDEF),
    ]);
    rustix::fs::setxattr(
        r.p(state),
        "system.posix_acl_access",
        &acl,
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap_or_else(|e| {
        panic!("the test root's file system must keep POSIX ACLs for this test: {e}")
    });
    assert_eq!(
        std::fs::metadata(r.p(state)).unwrap().mode() & 0o7777,
        0o755,
        "the mode bits still allow the group"
    );
    let o = read(&r, 2);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(state.into()))
    );
    assert!(o.file.is_none());
    rustix::fs::removexattr(r.p(state), "system.posix_acl_access").unwrap();
    assert_eq!(file_bytes(&read(&r, 3)).unwrap(), b"1.2.0\n");
}

// --- Reviews P239-C1, P241-C1: no group of the account's is assumed ---

impl Root {
    /// `demo` in root's account database with primary group `gid`, and in
    /// `/etc/group` a member of group 0 when `listed`. Since review
    /// P241-C1 the wrapper reads neither group: the namespace's group 0,
    /// which owns every file here, stands for a group whose membership the
    /// account's login may or may not hold, listed or not.
    fn demo_groups(&self, gid: u32, listed: bool) {
        self.file(
            "/etc/passwd",
            &format!("root:x:0:0:root:/root:/bin/sh\ndemo:x:1000:{gid}::/home/demo:/bin/sh\n"),
            0o644,
        );
        let root = if listed {
            "root:x:0:demo\n"
        } else {
            "root:x:0:\n"
        };
        self.file("/etc/group", &format!("{root}demo:x:1000:\n"), 0o644);
    }
}

/// Review P239-C1, the route as written: `demo`'s login may hold a group
/// root's files do not list (the stand-in: the namespace's group 0, which
/// `/etc/group` no longer gives it). An administrator makes the root-owned
/// `state`, of that group, mode 0705: the account, if its login holds the
/// group, cannot search it (its group bits are clear), so the read, which
/// cannot rule that out, is refused (`account_access_denied` at `state`),
/// though the other bits alone would allow it. Its ACL variant: `state`
/// 0755 whose access ACL denies that group by its owning-group and
/// named-group entries, the other entry `r-x`: refused too. With the
/// group bits granting what the other bits grant (0755, no ACL), it reads.
#[test]
fn file_read_refuses_what_an_unlisted_group_of_the_account_could_be_denied() {
    use std::os::unix::fs::MetadataExt;
    let mut r = root_or_skip!();
    r.file_read_fixture();
    r.demo_groups(1000, false);
    let state = "/home/demo/state";
    let version = format!("{state}/VERSION");
    r.dir(state, 0o755);
    r.file(&version, "1.2.0\n", 0o644);
    r.uid_as(&[&format!("{state} 0"), &format!("{version} 1000")]);
    let read = |r: &Root, n: u32| r.file_read(n, &["file", APP, &version]);
    assert_eq!(file_bytes(&read(&r, 1)).unwrap(), b"1.2.0\n");
    set_mode(&r.p(state), 0o705);
    let o = read(&r, 2);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(state.into()))
    );
    assert!(o.file.is_none());
    set_mode(&r.p(state), 0o755);
    let gid = std::fs::metadata(r.p(state)).unwrap().gid();
    const UNDEF: u32 = u32::MAX;
    let acl = acl_xattr(&[
        (0x01, 7, UNDEF),
        (0x04, 0, UNDEF),
        (0x08, 0, gid),
        (0x10, 5, UNDEF),
        (0x20, 5, UNDEF),
    ]);
    rustix::fs::setxattr(
        r.p(state),
        "system.posix_acl_access",
        &acl,
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap_or_else(|e| {
        panic!("the test root's file system must keep POSIX ACLs for this test: {e}")
    });
    assert_eq!(
        std::fs::metadata(r.p(state)).unwrap().mode() & 0o7777,
        0o755
    );
    let o = read(&r, 3);
    assert_eq!(
        refused_with(&o),
        (Refusal::AccountAccessDenied, Some(state.into()))
    );
    assert!(o.file.is_none());
    rustix::fs::removexattr(r.p(state), "system.posix_acl_access").unwrap();
    assert_eq!(file_bytes(&read(&r, 4)).unwrap(), b"1.2.0\n");
}

/// Review P241-C1, the route as written: `/etc/group` lists `demo` in a
/// group (the stand-in: the namespace's group 0), but its login need not
/// hold it (NSS `initgroups` from a directory service omits it). A
/// root-owned `state` of that group, mode 0750, holds the account's own
/// `VERSION`: the kernel would deny the login that lacks the group, so the
/// read, which takes no group from anywhere, is refused
/// (`account_access_denied` at `state`). Listed as its primary group, the
/// same: refused (the cost of deciding without groups).
#[test]
fn file_read_refuses_access_only_a_listed_group_would_give() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    let state = "/home/demo/state";
    let version = format!("{state}/VERSION");
    r.dir(state, 0o750);
    r.file(&version, "1.2.0\n", 0o644);
    r.uid_as(&[&format!("{state} 0"), &format!("{version} 1000")]);
    for (n, (gid, listed)) in [(1000, true), (0, false), (0, true)]
        .into_iter()
        .enumerate()
    {
        r.demo_groups(gid, listed);
        let o = r.file_read(1 + n as u32, &["file", APP, &version]);
        assert_eq!(
            refused_with(&o),
            (Refusal::AccountAccessDenied, Some(state.into())),
            "primary {gid}, listed {listed}"
        );
        assert!(o.file.is_none());
    }
    // Open to all (0755): read.
    set_mode(&r.p(state), 0o755);
    assert_eq!(
        file_bytes(&r.file_read(9, &["file", APP, &version])).unwrap(),
        b"1.2.0\n"
    );
}

/// Reviews P239-C1, P241-C1: the ordinary layouts still read, deciding
/// without any group: `/` and `/home` of mode 0755 (group and other bits
/// both `r-x`); the account's own home of mode 0700 or 0750, its own
/// install root and a directory of its own (the owner's bits, the uid
/// being known); a venv in its home (`dist-info`, through `lib`,
/// `python3.11` and `site-packages`). The cost: a root-owned 0750
/// directory of the account's own primary group is refused.
#[test]
fn file_read_still_reads_ordinary_layouts_without_any_group() {
    let mut r = root_or_skip!();
    r.file_read_fixture();
    r.demo_groups(1000, false);
    assert_eq!(
        std::fs::metadata(r.p("/home"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );
    for (n, home) in [0o700, 0o750, 0o755].into_iter().enumerate() {
        set_mode(&r.p("/home/demo"), home);
        assert_eq!(
            file_bytes(&r.version_read(1 + n as u32)).unwrap(),
            b"1.2.0\n",
            "home {home:o}"
        );
        assert_eq!(
            file_bytes(&r.dist_info_read(11 + n as u32)).unwrap(),
            METADATA_HEAD.as_bytes(),
            "home {home:o}"
        );
    }
    let private = "/home/demo/private";
    let version = format!("{private}/VERSION");
    r.dir(private, 0o700);
    r.file(&version, "1.2.0\n", 0o600);
    assert_eq!(
        file_bytes(&r.file_read(21, &["file", APP, &version])).unwrap(),
        b"1.2.0\n"
    );
    // The cost: a root-owned group-private directory of the account's
    // primary group (the namespace's group 0 made `demo`'s primary group).
    r.demo_groups(0, true);
    let shared = "/home/demo/shared";
    let version = format!("{shared}/VERSION");
    r.dir(shared, 0o750);
    r.file(&version, "1.2.0\n", 0o644);
    r.uid_as(&[&format!("{shared} 0"), &format!("{version} 1000")]);
    assert_eq!(
        refused_with(&r.file_read(22, &["file", APP, &version])),
        (Refusal::AccountAccessDenied, Some(shared.into()))
    );
}

// --- PLAN Task 28b Part 1: Pi's account and the sealed control account ---

/// The desk's login key, synthetic.
const DESK_PUB: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoDemoDemo desk@example";
/// The sealed `authorized_keys`: the key alone, with `restrict`.
const DESK_KEYS: &str = "restrict ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDemoDemoDemo\n";
const CONTROL_HOME: &str = "/home/update-desk";
const PI_HOME: &str = "/home/update-desk-pi";
/// Root's account database with the control account (uid 990), Pi's
/// (991) and the per-user `demo` (1000).
const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\n\
                      update-desk:x:990:990::/home/update-desk:/bin/sh\n\
                      update-desk-pi:x:991:991::/home/update-desk-pi:/bin/sh\n\
                      demo:x:1000:1000::/home/demo:/bin/sh\n";
const ACCOUNTS: &str = "control update-desk\npi update-desk-pi\nuser demo\n";

/// The capability probe's `status` (`ud_root_proto::PROBE_ITEM_ID` where
/// an item id would be), as the desk signs it.
fn probe_status(r: &Root) -> Answer {
    let mut m = msg(Kind::Status, ID);
    m.run_id = ID.into();
    m.item_id = ud_root_proto::PROBE_ITEM_ID.into();
    r.send(&frame(&m))
}

fn sha256_hex(b: &[u8]) -> String {
    ud_root_proto::accounts::sha256_hex(b)
}

impl Root {
    /// What the accounts check reads besides the accounts: root's mount
    /// table (the kernel's, bound in, as the root read's tests do) and,
    /// since the namespace maps one uid, the control account's own
    /// directory's owner as a stand-in (`/hook/uid-as`).
    fn accounts_hooks(&mut self, uid_as: &str) {
        self.dir("/hostproc", 0o755);
        self.bind("/proc", "/hostproc");
        self.put("hook/mountinfo", "/hostproc/self/mountinfo\n");
        self.put("hook/uid-as", uid_as);
    }

    /// A host after a sealing install: root's `/etc/passwd`, the accounts
    /// file, the sealed home, Pi's home.
    fn sealed_fixture(&mut self) {
        self.accounts_hooks("/home/update-desk/.cache/update-desk 990\n");
        self.file("/etc/passwd", PASSWD, 0o644);
        self.write_secret("etc/update-desk/accounts", ACCOUNTS);
        self.dir("/home", 0o755);
        self.dir(PI_HOME, 0o700);
        self.dir(CONTROL_HOME, 0o755);
        self.dir(&format!("{CONTROL_HOME}/.ssh"), 0o755);
        self.file(
            &format!("{CONTROL_HOME}/.ssh/authorized_keys"),
            DESK_KEYS,
            0o644,
        );
        self.dir(&format!("{CONTROL_HOME}/.cache"), 0o755);
        self.dir(&format!("{CONTROL_HOME}/.cache/update-desk"), 0o700);
    }

    /// The host before a sealing install: `update-desk` with a home of its
    /// own (a startup file, an `authorized_keys` of its own) and a shell
    /// that reads startup files; no Pi account; the account tools stubbed
    /// (the namespace maps one uid, so they record what they are asked and
    /// play their part: `useradd` adds the line and the home, `usermod -s`
    /// changes the shell, `setpriv` runs its command, `chown` records).
    fn before_sealing(&mut self) {
        before_install_with(self, true, false, true);
        self.file(
            "/etc/passwd",
            "root:x:0:0:root:/root:/bin/sh\n\
             update-desk:x:990:990::/home/update-desk:/bin/bash\n\
             demo:x:1000:1000::/home/demo:/bin/sh\n",
            0o644,
        );
        self.file(
            "/etc/group",
            "root:x:0:\nupdate-desk:x:990:\ndemo:x:1000:\n",
            0o644,
        );
        self.dir("/home", 0o755);
        self.dir(CONTROL_HOME, 0o755);
        self.file(
            &format!("{CONTROL_HOME}/.profile"),
            "PATH=$HOME/bin:$PATH\n",
            0o644,
        );
        self.dir(&format!("{CONTROL_HOME}/.ssh"), 0o700);
        self.file(
            &format!("{CONTROL_HOME}/.ssh/authorized_keys"),
            "ssh-ed25519 AAAAOld old\n",
            0o600,
        );
        shell_stub(
            self,
            "usr/sbin/useradd",
            "while [ $# -gt 1 ]; do\n\
             case $1 in --home-dir) h=$2; shift ;; --shell) s=$2; shift ;; esac\n\
             shift\n\
             done\n\
             printf '%s:x:991:991::%s:%s\\n' \"$1\" \"$h\" \"$s\" >> /etc/passwd\n\
             mkdir -m 0700 \"$h\"\n",
        );
        self.usermod_stub();
        self.other_account_stubs();
    }

    /// The control account's home in `/etc/passwd` is `home` (review
    /// P264-C1).
    fn control_home(&mut self, home: &str) {
        let passwd = read_text(self, "/etc/passwd").replace(
            "update-desk:x:990:990::/home/update-desk:",
            &format!("update-desk:x:990:990::{home}:"),
        );
        self.file("/etc/passwd", &passwd, 0o644);
    }

    /// `/home` mounted again at `/srv/homes` in the test's namespace
    /// (review P267): one directory under two spellings, both of whose
    /// parents are root's.
    fn homes_alias(&mut self) {
        self.dir("/srv/homes", 0o755);
        let home = self.p("home").to_str().unwrap().to_owned();
        self.bind(&home, "/srv/homes");
    }

    /// Pi's account in `/etc/passwd`, its home `home` (review P265).
    fn pi_home(&mut self, home: &str) {
        let passwd = read_text(self, "/etc/passwd");
        self.file(
            "/etc/passwd",
            &format!("{passwd}update-desk-pi:x:991:991::{home}:/bin/sh\n"),
            0o644,
        );
    }

    /// An archive record of an earlier run, `text`, mode `mode` (review
    /// P264-C1).
    fn archive_record(&mut self, text: &str, mode: u32) {
        self.dir("/var/lib/update-desk", 0o700);
        self.file(ud_root_proto::bundle::ARCHIVE_PENDING, text, mode);
    }

    /// The `usermod -s` stub: rewrites the account's shell.
    fn usermod_stub(&self) {
        shell_stub(
            self,
            "usr/sbin/usermod",
            "[ \"$1\" = -s ] || exit 2\n\
             while IFS= read -r l; do\n\
             case $l in \"$3\":*) printf '%s\\n' \"${l%:*}:$2\" ;; *) printf '%s\\n' \"$l\" ;; esac\n\
             done < /etc/passwd > /etc/passwd.new\n\
             chmod 0644 /etc/passwd.new\n\
             mv /etc/passwd.new /etc/passwd\n",
        );
    }

    /// The `setpriv` and `chown` stubs. The namespace maps one uid, so
    /// `setpriv` runs its command as root here; the snippets' own
    /// permission judgement is tested with real credentials in
    /// `ud_root_proto::bundle`'s tests (review P261-C4).
    fn other_account_stubs(&self) {
        shell_stub(
            self,
            "usr/bin/setpriv",
            "while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n",
        );
        shell_stub(self, "usr/bin/chown", "");
    }

    fn accounts_check(&self) -> ud_root_proto::accounts::AccountsCheck {
        let a = probe_status(self);
        assert_eq!(state(&a), State::Unknown, "{a:?}");
        a.accounts
            .expect("the probe's status carries the accounts check")
    }
}

/// The breach the probe's `status` reports, with its detail.
fn breach_of(
    c: &ud_root_proto::accounts::AccountsCheck,
) -> (Option<ud_root_proto::accounts::Breach>, Option<String>) {
    assert!(c.valid(), "{c:?}");
    (c.breach, c.detail.clone())
}

#[test]
fn install_script_creates_pis_account_and_seals_the_control_account() {
    let mut r = root_or_skip!();
    r.before_sealing();
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let read = |p: &str| std::fs::read_to_string(r.p(p)).unwrap();
    // Pi's account, created with a home of its own and the desk's key.
    assert!(out.contains("account update-desk-pi created"), "{out}");
    assert!(
        read("/etc/passwd").contains("update-desk-pi:x:991:991::/home/update-desk-pi:/bin/sh\n")
    );
    assert_eq!(read("/home/update-desk-pi/.ssh/authorized_keys"), DESK_KEYS);
    assert_eq!(mode_of(&r, "/home/update-desk-pi/.ssh"), 0o700);
    assert_eq!(
        mode_of(&r, "/home/update-desk-pi/.ssh/authorized_keys"),
        0o600
    );
    // The control account: a sealed home, the old one kept aside, its
    // shell /bin/sh.
    assert_eq!(read("/home/update-desk/.ssh/authorized_keys"), DESK_KEYS);
    for (p, m) in [
        (CONTROL_HOME, 0o755),
        ("/home/update-desk/.ssh", 0o755),
        ("/home/update-desk/.ssh/authorized_keys", 0o644),
        ("/home/update-desk/.cache", 0o755),
        ("/home/update-desk/.cache/update-desk", 0o700),
        ("/etc/update-desk/accounts", 0o600),
    ] {
        assert_eq!(mode_of(&r, p), m, "{p}");
    }
    let mut home: Vec<String> = std::fs::read_dir(r.p(CONTROL_HOME))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    home.sort();
    assert_eq!(home, [".cache", ".ssh"]);
    let old: Vec<String> = std::fs::read_dir(r.p("/home"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("update-desk.ud-old-"))
        .collect();
    assert_eq!(old.len(), 1, "{old:?}");
    assert_eq!(
        read(&format!("/home/{}/.profile", old[0])),
        "PATH=$HOME/bin:$PATH\n",
        "the previous home is kept, not deleted"
    );
    // Review P261-C7: kept out of every account's reach but root's.
    assert_eq!(mode_of(&r, &format!("/home/{}", old[0])), 0o700);
    assert!(
        install_log(&r).contains(&format!("chown -- 0:0 /home/{}", old[0])),
        "{:?}",
        install_log(&r)
    );
    assert!(
        out.contains("previous home was moved to /home/update-desk.ud-old-"),
        "{out}"
    );
    assert!(read("/etc/passwd").contains("update-desk:x:990:990::/home/update-desk:/bin/sh\n"));
    assert_eq!(read("/etc/update-desk/accounts"), ACCOUNTS);
    let log = install_log(&r);
    for want in [
        "useradd --system --user-group --create-home --home-dir /home/update-desk-pi --shell \
         /bin/sh update-desk-pi",
        "chown -- 990:990 /home/update-desk/.cache/update-desk",
        "usermod -s /bin/sh update-desk",
        "loginctl enable-linger update-desk",
        "loginctl enable-linger update-desk-pi",
        "loginctl enable-linger demo",
    ] {
        assert!(log.iter().any(|l| l == want), "{want}: {log:?}");
    }
    assert!(log.iter().any(|l| l.starts_with(
        "setpriv --reuid=991 --regid=991 --init-groups --inh-caps=-all --no-new-privs -- \
                 /bin/sh -c "
    )));
    let after = snapshot(&r);
    assert!(
        !after.keys().any(|k| k.ends_with(".ud-new")),
        "nothing left beside its place"
    );
    assert!(
        !after.keys().any(|k| k.contains(".ud-seal.")),
        "no staging directory left"
    );
    // The wrapper finds the accounts separated: the sealed key's hash.
    r.accounts_hooks("/home/update-desk/.cache/update-desk 990\n");
    let c = r.accounts_check();
    assert_eq!(breach_of(&c), (None, None));
    assert_eq!(
        c.authorized_keys_sha256,
        Some(sha256_hex(DESK_KEYS.as_bytes()))
    );
    assert_eq!(
        c.accounts
            .as_ref()
            .map(|a| (a.control.as_str(), a.pi.as_str(), a.users.clone())),
        Some(("update-desk", "update-desk-pi", vec!["demo".to_owned()]))
    );
    // Again: the same state; no account made twice, nothing moved again.
    let before_again = snapshot(&r);
    let n = install_log(&r).len();
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(
        out.contains("home /home/update-desk is already sealed"),
        "{out}"
    );
    assert_eq!(snapshot(&r), before_again);
    assert!(
        !install_log(&r)[n..]
            .iter()
            .any(|l| l.starts_with("useradd") || l.starts_with("usermod")),
        "{:?}",
        install_log(&r)
    );
}

/// PLAN Task 28b Part 1: the script refuses, changing nothing, where the
/// accounts cannot be separated.
#[test]
fn install_script_refuses_accounts_it_cannot_separate_changing_nothing() {
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, &str); 18] = [
        // Review P264-C1: a control home overlapping what the install makes
        // or keeps state in, absent or there, is refused before any change.
        (
            "a control home of the absent state directory",
            |r| r.control_home("/var/lib/update-desk"),
            "update-desk's home, /var/lib/update-desk, overlaps /var/lib/update-desk, which this \
             install writes in",
        ),
        (
            "a control home holding the state directory",
            |r| r.control_home("/var/lib"),
            "update-desk's home, /var/lib, overlaps /var/lib/update-desk",
        ),
        (
            "a control home inside the configuration directory",
            |r| r.control_home("/etc/update-desk/home"),
            "update-desk's home, /etc/update-desk/home, overlaps /etc/update-desk",
        ),
        (
            "a control home in /tmp",
            |r| r.control_home("/tmp/update-desk"),
            "update-desk's home, /tmp/update-desk, overlaps /tmp",
        ),
        // Review P264-C1: a malformed archive record is refused, changing
        // nothing.
        (
            "a record naming another path",
            |r| r.archive_record("/etc\n", 0o600),
            "/var/lib/update-desk/seal-archive names '/etc', which is not an archive of \
             /home/update-desk",
        ),
        (
            "a record with a short stamp",
            |r| r.archive_record("/home/update-desk.ud-old-123\n", 0o600),
            "names '/home/update-desk.ud-old-123', which is not an archive of /home/update-desk",
        ),
        (
            "a record others can read",
            |r| r.archive_record("/home/update-desk.ud-old-20261115000000\n", 0o644),
            "/var/lib/update-desk/seal-archive is not mode 0600",
        ),
        // Review P260-C3: what the account steps need is checked before
        // anything changes.
        (
            "Pi's account without its home",
            |r| {
                let passwd = read_text(r, "/etc/passwd");
                r.file(
                    "/etc/passwd",
                    &format!("{passwd}update-desk-pi:x:991:991::/home/update-desk-pi:/bin/sh\n"),
                    0o644,
                )
            },
            "update-desk-pi's home /home/update-desk-pi cannot take the desk's key",
        ),
        (
            "Pi's account with a file at .ssh",
            |r| {
                let passwd = read_text(r, "/etc/passwd");
                r.file(
                    "/etc/passwd",
                    &format!("{passwd}update-desk-pi:x:991:991::/home/update-desk-pi:/bin/sh\n"),
                    0o644,
                );
                r.dir(PI_HOME, 0o700);
                r.file(&format!("{PI_HOME}/.ssh"), "not a directory\n", 0o600);
            },
            "cannot take the desk's key",
        ),
        (
            "something at Pi's new home",
            |r| r.dir(PI_HOME, 0o755),
            "/home/update-desk-pi is in the way of update-desk-pi's new home",
        ),
        (
            "a group of Pi's account's name",
            |r| r.file("/etc/group", "root:x:0:\nupdate-desk-pi:x:995:\n", 0o644),
            "a group update-desk-pi exists",
        ),
        (
            "the old home's new name taken",
            |r| {
                // A fixed clock, so the name is known: a new file, never
                // the shared `date` the tools link.
                std::fs::remove_file(r.p("usr/bin/date")).unwrap();
                std::fs::write(r.p("usr/bin/date"), "#!/bin/sh\necho 20261115000000\n").unwrap();
                set_mode(&r.p("usr/bin/date"), 0o755);
                r.dir("/home/update-desk.ud-old-20261115000000", 0o700);
            },
            "/home/update-desk.ud-old-20261115000000, where the previous home would go, is in the way",
        ),
        (
            "no control account",
            |r| r.file("/etc/passwd", "root:x:0:0:root:/root:/bin/sh\n", 0o644),
            "update-desk is not in /etc/passwd exactly once",
        ),
        (
            "a control account of uid 0",
            |r| {
                r.file(
                    "/etc/passwd",
                    "root:x:0:0:root:/root:/bin/sh\nupdate-desk:x:0:0::/home/update-desk:/bin/sh\n",
                    0o644,
                )
            },
            "update-desk has uid 0",
        ),
        (
            "a home shared with another account",
            |r| {
                r.file(
                    "/etc/passwd",
                    "root:x:0:0:root:/root:/bin/sh\n\
                     update-desk:x:990:990::/home/update-desk:/bin/sh\n\
                     other:x:992:992::/home/update-desk:/bin/sh\n",
                    0o644,
                )
            },
            "is another account's home too",
        ),
        (
            "a home of /",
            |r| {
                r.file(
                    "/etc/passwd",
                    "root:x:0:0:root:/root:/bin/sh\nupdate-desk:x:990:990::/:/bin/sh\n",
                    0o644,
                )
            },
            "is not an absolute path below /",
        ),
        (
            "a group-writable /home",
            |r| set_mode(&r.p("/home"), 0o775),
            "/home is writable by group or others",
        ),
        (
            "Pi's account with the control account's uid",
            |r| {
                r.file(
                    "/etc/passwd",
                    "root:x:0:0:root:/root:/bin/sh\n\
                     update-desk:x:990:990::/home/update-desk:/bin/sh\n\
                     update-desk-pi:x:990:991::/home/update-desk-pi:/bin/sh\n",
                    0o644,
                )
            },
            "update-desk-pi has update-desk's uid",
        ),
    ];
    refuse_each(&cases);
}

/// Each case's arrangement on a host before sealing: the install refuses
/// with `why`, changes nothing, and runs no tool that changes the host.
/// One refusal case: its name, its arrangement, and what the refusal says.
type RefusalCase<'a> = (&'a str, fn(&mut Root), &'a str);

fn refuse_each(cases: &[RefusalCase<'_>]) {
    for &(what, arrange, why) in cases {
        let mut r = root_or_skip!();
        r.before_sealing();
        arrange(&mut r);
        let before = snapshot(&r);
        let (code, out, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(1), "{what}: {out}\n{err}");
        assert!(err.contains(why), "{what}: {err}");
        assert_eq!(snapshot(&r), before, "{what}: something changed");
        // Only the check run as Pi's account itself, which writes nothing.
        let log = install_log(&r);
        assert!(
            !log.iter().any(|l| {
                [
                    "useradd", "usermod", "chown", "visudo", "loginctl", "apt-get",
                ]
                .iter()
                .any(|t| l.starts_with(t))
            }),
            "{what}: {log:?}"
        );
    }
}

/// Review P265-C1 and C2: Pi's home, the one to be made or an existing one,
/// is held to the same path rule as the control home and every
/// installation directory, and must not overlap the control home: each
/// arrangement is refused with nothing changed.
#[test]
fn install_script_refuses_a_pi_home_it_cannot_place_changing_nothing() {
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, &str); 6] = [
        // Review P265-C1: Pi's home, to be made or there, overlapping the
        // control home, which the seal moves whole.
        (
            "a control home that is Pi's home to be made",
            |r| r.control_home("/home/update-desk-pi"),
            "update-desk-pi's home /home/update-desk-pi and update-desk's home \
             /home/update-desk-pi overlap",
        ),
        (
            "an existing Pi home inside the control home",
            |r| {
                r.dir("/home/update-desk/pi", 0o700);
                r.pi_home("/home/update-desk/pi");
            },
            "update-desk-pi's home /home/update-desk/pi and update-desk's home \
             /home/update-desk overlap",
        ),
        // Review P265-C2: an existing Pi home under the one rule every
        // compared path meets.
        (
            "an existing Pi home spelt with ..",
            |r| {
                r.dir("/var/lib/update-desk/pi-home", 0o700);
                set_mode(&r.p("/var/lib/update-desk"), 0o755);
                r.pi_home("/home/../var/lib/update-desk/pi-home");
            },
            "update-desk-pi's home '/home/../var/lib/update-desk/pi-home' is not a plain path",
        ),
        (
            "an existing Pi home below a linked directory",
            |r| {
                r.dir("/var/lib/pi-real", 0o755);
                r.dir("/var/lib/pi-real/pi", 0o700);
                std::os::unix::fs::symlink("/var/lib/pi-real", r.p("/home/pilink")).unwrap();
                r.pi_home("/home/pilink/pi");
            },
            "/home/pilink is a symbolic link",
        ),
        (
            "an existing Pi home that is a link, spelt with a trailing slash",
            |r| {
                r.dir("/var/lib/pi-real", 0o700);
                std::os::unix::fs::symlink("/var/lib/pi-real", r.p("/home/update-desk-pi"))
                    .unwrap();
                r.pi_home("/home/update-desk-pi/");
            },
            "update-desk-pi's home '/home/update-desk-pi/' is not a plain path",
        ),
        (
            "an existing Pi home that is a link",
            |r| {
                r.dir("/var/lib/pi-real", 0o700);
                std::os::unix::fs::symlink("/var/lib/pi-real", r.p("/home/update-desk-pi"))
                    .unwrap();
                r.pi_home("/home/update-desk-pi");
            },
            "update-desk-pi's home /home/update-desk-pi is not a directory",
        ),
    ];
    refuse_each(&cases);
}

/// Review P267-C1: `/home` is also mounted at `/srv/homes` (a bind mount
/// inside the test's namespace), so two spellings name one place. The
/// preflight compares places by device and inode, absent destinations below
/// an aliased directory included, and refuses each arrangement with
/// nothing changed.
#[test]
fn install_script_refuses_homes_aliased_by_a_bind_mount_changing_nothing() {
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, &str); 3] = [
        (
            "an absent control home that is Pi's home to be made, under another mount",
            |r| {
                r.homes_alias();
                r.control_home("/srv/homes/update-desk-pi");
            },
            "update-desk-pi's home /home/update-desk-pi and update-desk's home \
             /srv/homes/update-desk-pi overlap",
        ),
        (
            "an existing Pi home inside the control home, spelt under another mount",
            |r| {
                r.homes_alias();
                r.control_home("/srv/homes/update-desk");
                r.dir("/home/update-desk/pi", 0o700);
                r.pi_home("/home/update-desk/pi");
            },
            "update-desk-pi's home /home/update-desk/pi and update-desk's home \
             /srv/homes/update-desk overlap",
        ),
        (
            "an absent Pi home inside an absent control home, under another mount",
            |r| {
                r.homes_alias();
                r.control_home("/srv/homes/newcontrol");
                r.pi_home("/home/newcontrol/pi");
            },
            "update-desk-pi's home /home/newcontrol/pi and update-desk's home \
             /srv/homes/newcontrol overlap",
        ),
    ];
    refuse_each(&cases);
}

/// Review P267-C1, the backstop: a destination that appears after the
/// preflight (here `useradd` makes it, standing in for an alias the
/// preflight missed) is never moved into or over. For the sealed home and
/// for the archive alike, the move refuses through the common failure
/// report, the directory there is left as it was, and no staging
/// directory or archive record is left.
#[test]
fn install_script_never_moves_into_a_directory_that_appears() {
    for archive in [false, true] {
        let mut r = root_or_skip!();
        r.before_sealing();
        let target = if archive {
            // A fixed clock, so the archive's name is known.
            std::fs::remove_file(r.p("usr/bin/date")).unwrap();
            std::fs::write(r.p("usr/bin/date"), "#!/bin/sh\necho 20261115000000\n").unwrap();
            set_mode(&r.p("usr/bin/date"), 0o755);
            "/home/update-desk.ud-old-20261115000000"
        } else {
            r.control_home("/home/newcontrol");
            "/home/newcontrol"
        };
        shell_stub(
            &r,
            "usr/sbin/useradd",
            &format!(
                "while [ $# -gt 1 ]; do\n\
                 case $1 in --home-dir) h=$2; shift ;; --shell) s=$2; shift ;; esac\n\
                 shift\n\
                 done\n\
                 printf '%s:x:991:991::%s:%s\\n' \"$1\" \"$h\" \"$s\" >> /etc/passwd\n\
                 mkdir -m 0700 \"$h\"\n\
                 mkdir -m 0700 {target}\n\
                 echo there > {target}/marker\n"
            ),
        );
        let (code, out, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(1), "{archive}: {out}\n{err}");
        assert!(
            err.contains(&format!("{target} exists already, so ")),
            "{archive}: {err}"
        );
        assert!(
            err.contains("nothing is moved into or over an existing path"),
            "{err}"
        );
        let inside: Vec<String> = std::fs::read_dir(r.p(target))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(inside, ["marker"], "{archive}: nothing moved into {target}");
        assert!(
            !home_entries(&r).iter().any(|e| e.starts_with(".ud-seal.")),
            "{archive}: no staging left"
        );
        assert!(
            !r.p(ud_root_proto::bundle::ARCHIVE_PENDING).exists(),
            "{archive}: no record names it"
        );
        assert!(!out.contains("sealed"), "{archive}: {out}");
        if archive {
            assert_eq!(
                read_text(&r, "/home/update-desk/.profile"),
                "PATH=$HOME/bin:$PATH\n",
                "the control home stays where it was"
            );
        }
    }
}

/// Reviews P268, P269: a layout outside the supported one is refused before
/// any change, "unsupported layout; no installation changes made, sealing
/// not performed", P268's two examples included. The mount table and the
/// root's superblock are fixtures (the namespace has no real `/proc` or
/// devices); `stat` of the real paths is the script's own.
#[test]
fn install_script_refuses_an_unsupported_layout_changing_nothing() {
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, &str); 7] = [
        (
            "P268-C1: a part of the control home bind-mounted at /var/lib",
            |r| {
                let dev = root_dev(r);
                let table = format!(
                    "{}\n40 21 {dev} /home/update-desk/payload /var/lib rw - ext4 /dev/udtest-root rw\n",
                    root_line(r, "ext4")
                );
                layout_fixture(r, &table, "ext4");
            },
            "unsupported layout: the file system at / (device",
        ),
        (
            "P268-C2: an ext4 file system with the casefold feature",
            |r| layout_fixture(r, &format!("{}\n", root_line(r, "ext4")), "ext4-casefold"),
            "unsupported layout: the ext4 file system at / has the casefold feature",
        ),
        (
            "a duplicate attachment of the root file system",
            |r| {
                let dev = root_dev(r);
                let table = format!(
                    "{}\n41 21 {dev} / /srv/homes rw - ext4 /dev/udtest-root rw\n",
                    root_line(r, "ext4")
                );
                layout_fixture(r, &table, "ext4");
            },
            "is mounted more than once",
        ),
        (
            "a file system mounted at the control home",
            |r| {
                let table = format!(
                    "{}\n42 21 250:9 / /home/update-desk rw - ext4 /dev/udtest-other rw\n",
                    root_line(r, "ext4")
                );
                layout_fixture(r, &table, "ext4");
            },
            "unsupported layout: a file system is mounted at /home/update-desk, at or below \
             /home/update-desk",
        ),
        (
            "a file system mounted on an installation directory",
            |r| {
                let table = format!(
                    "{}\n43 21 250:9 / /var/lib/update-desk rw - ext4 /dev/udtest-other rw\n",
                    root_line(r, "ext4")
                );
                layout_fixture(r, &table, "ext4");
            },
            "unsupported layout: a file system is mounted at /var/lib/update-desk, at or below \
             /var/lib/update-desk",
        ),
        (
            "an unsupported file system type",
            |r| layout_fixture(r, &format!("{}\n", root_line(r, "btrfs")), "ext4"),
            "unsupported layout: the btrfs file system at / is not ext4, XFS, or tmpfs at /tmp",
        ),
        (
            "an unreadable mount table",
            |r| std::fs::remove_file(r.p("proc/self/mountinfo")).unwrap(),
            "unsupported layout: the mount table /proc/self/mountinfo cannot be read",
        ),
    ];
    refuse_each(&cases);
    // And every refusal says that nothing was changed and nothing sealed.
    let mut r = root_or_skip!();
    r.before_sealing();
    layout_fixture(&r, &format!("{}\n", root_line(&r, "btrfs")), "ext4");
    let (_, _, err) = install(&r, &SOURCES);
    assert!(
        err.contains("; no installation changes made, sealing not performed"),
        "{err}"
    );
}

/// Review P261-C3: replaces `mv` with a stand-in that fails for the
/// argument lists matching the glob patterns in `/stub/mv-fail`, one a
/// line, and runs the real `mv` otherwise (a new file; the shared tool is
/// only renamed beside it).
fn mv_fails_for(r: &Root, patterns: &[&str]) {
    std::fs::rename(r.p("usr/bin/mv"), r.p("usr/bin/mv.real")).unwrap();
    std::fs::write(
        r.p("usr/bin/mv"),
        "#!/bin/sh\n\
         while IFS= read -r pat; do\n\
         case \"$*\" in $pat) exit 1 ;; esac\n\
         done < /stub/mv-fail\n\
         exec /usr/bin/mv.real \"$@\"\n",
    )
    .unwrap();
    set_mode(&r.p("usr/bin/mv"), 0o755);
    std::fs::write(r.p("stub/mv-fail"), patterns.join("\n") + "\n").unwrap();
}

/// Replaces the tool `name` in `/usr/bin` with a stand-in that runs
/// `pre` (a shell fragment that may `exit`) and then the real tool, renamed
/// beside it (review P263; a new file, the shared tool only renamed).
fn wrap_tool(r: &Root, name: &str, pre: &str) {
    let real = format!("usr/bin/{name}.real");
    std::fs::rename(r.p(&format!("usr/bin/{name}")), r.p(&real)).unwrap();
    std::fs::write(
        r.p(&format!("usr/bin/{name}")),
        format!("#!/bin/sh\n{pre}\nexec /{real} \"$@\"\n"),
    )
    .unwrap();
    set_mode(&r.p(&format!("usr/bin/{name}")), 0o755);
}

/// The control account's archived home, by its name under `/home`.
fn archive_of(r: &Root) -> Option<String> {
    home_entries(r)
        .into_iter()
        .find(|e| e.starts_with("update-desk.ud-old-"))
        .map(|e| format!("/home/{e}"))
}

/// Review P263-C1: the swap succeeds but `tool` cannot make the old home
/// root's alone. The run refuses, its record kept; a retry refuses too
/// while the cause stays, although the new home is already sealed; once
/// it is gone, a retry finishes that exact archive, root's, 0700, removes
/// the record and succeeds.
fn archive_retry(tool: &str) {
    let mut r = root_or_skip!();
    r.before_sealing();
    match tool {
        "chown" => shell_stub(
            &r,
            "usr/bin/chown",
            "case \"$*\" in \"-- 0:0 /home/update-desk.ud-old-\"*) [ ! -e /stub/tool-fails ] ;; esac\n",
        ),
        "chmod" => wrap_tool(
            &r,
            "chmod",
            "case \"$*\" in \"0700 -- /home/update-desk.ud-old-\"*) [ ! -e /stub/tool-fails ] || exit 1 ;; esac",
        ),
        _ => unreachable!(),
    }
    std::fs::write(r.p("stub/tool-fails"), "").unwrap();
    let record = ud_root_proto::bundle::ARCHIVE_PENDING;
    for attempt in 1..=2 {
        let (code, out, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(1), "{tool} attempt {attempt}: {out}\n{err}");
        assert!(
            err.contains(&format!("{tool} could not make /home/update-desk.ud-old-")),
            "{tool}: {err}"
        );
        assert!(
            err.contains("the install is not complete until it is"),
            "{err}"
        );
        assert!(!out.contains("done: re-check"), "{tool}: no success: {out}");
        let old = archive_of(&r).expect("the archive");
        assert_eq!(
            read_text(&r, record),
            format!("{old}\n"),
            "the exact archive is recorded"
        );
        assert_eq!(mode_of(&r, &old), 0o755, "{tool}: not yet root's alone");
    }
    assert_eq!(
        read_text(&r, "/home/update-desk/.ssh/authorized_keys"),
        DESK_KEYS
    );
    std::fs::remove_file(r.p("stub/tool-fails")).unwrap();
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{tool}: {out}\n{err}");
    let old = archive_of(&r).unwrap();
    assert!(
        out.contains(&format!("{old} made root's alone (0700)")),
        "{out}"
    );
    assert_eq!(mode_of(&r, &old), 0o700);
    assert!(
        !r.p(record).exists(),
        "the record is removed once it is done"
    );
    assert_eq!(home_entries(&r).len(), 3, "{:?}", home_entries(&r));
}

#[test]
fn install_script_finishes_the_archive_on_a_retry_after_chown_fails() {
    archive_retry("chown");
}

#[test]
fn install_script_finishes_the_archive_on_a_retry_after_chmod_fails() {
    archive_retry("chmod");
}

/// Review P263-C2: the exit handler cannot remove its temporary directory
/// (an `rm` that fails for it). It still reports the failure and the steps
/// done, keeps the run's exit status, and names the directory it kept; and
/// after a success it keeps status 0 and names it too.
#[test]
fn install_script_reports_when_its_cleanup_fails() {
    for failing in [true, false] {
        let mut r = root_or_skip!();
        r.before_sealing();
        wrap_tool(
            &r,
            "rm",
            "case \"$*\" in \"-rf -- /tmp/update-desk-install.\"*) exit 1 ;; esac",
        );
        if failing {
            shell_stub(&r, "usr/sbin/usermod", "exit 1\n");
        }
        let (code, out, err) = install(&r, &SOURCES);
        let kept: Vec<String> = std::fs::read_dir(r.p("tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(
            err.contains(&format!(
                "could not be removed; remove it by hand: /tmp/{}",
                kept[0]
            )),
            "{failing}: {err}"
        );
        if failing {
            assert_eq!(code, Some(1), "{out}\n{err}");
            assert!(
                err.contains("refused: usermod could not set update-desk's shell"),
                "{err}"
            );
            assert!(err.contains("done before this, and kept"), "{err}");
            assert!(err.contains("  - account update-desk-pi created"), "{err}");
        } else {
            assert_eq!(code, Some(0), "{out}\n{err}");
            assert!(out.contains("done: re-check"), "{out}");
        }
    }
}

/// A `cat` stand-in (review P263-C3): given on standard input exactly the
/// bytes of `/stub/cat-fail`, it writes their first four characters and
/// fails, as a write cut short by a full disk would.
fn cat_fails_for(r: &Root, content: &str) {
    std::fs::write(r.p("stub/cat-fail"), content).unwrap();
    wrap_tool(
        r,
        "cat",
        "if [ $# -eq 0 ] && [ -f /stub/cat-fail ]; then\n\
         /usr/bin/cat.real > /stub/cat-buf || exit 1\n\
         if [ \"$(stat -c %s /stub/cat-buf)\" = \"$(stat -c %s /stub/cat-fail)\" ] && \
         [ \"$(/usr/bin/cat.real /stub/cat-buf)\" = \"$(/usr/bin/cat.real /stub/cat-fail)\" ]; then\n\
         /usr/bin/cat.real /stub/cat-buf | cut -c1-4\n\
         exit 1\n\
         fi\n\
         exec /usr/bin/cat.real /stub/cat-buf\n\
         fi",
    );
}

/// Review P263-C3: a write cut short (its `cat` writes a prefix and fails)
/// never replaces the file: the host id there before stays as it was, no
/// draft is left, nothing reports success; and the request key, written
/// first and kept, is named as done on its own.
#[test]
fn install_script_keeps_the_file_when_a_write_is_cut_short() {
    let r = root_or_skip!();
    before_install(&r, true, false);
    r.dir("/etc/update-desk", 0o700);
    r.write_secret("etc/update-desk/host-id", "old-host\n");
    cat_fails_for(&r, &format!("{HOST}\n"));
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains("refused: /etc/update-desk/host-id could not be written"),
        "{err}"
    );
    assert_eq!(
        read_text(&r, "/etc/update-desk/host-id"),
        "old-host\n",
        "unchanged"
    );
    assert!(
        !r.p("etc/update-desk/host-id.ud-new").exists(),
        "no draft left"
    );
    assert!(
        err.contains("  - request key installed at /etc/update-desk/request-key"),
        "{err}"
    );
    assert!(!err.contains("host id installed"), "{err}");
    assert!(!out.contains("done: re-check"), "{out}");
}

/// Review P263-C3: the npm files and the Docker file are steps of their
/// own: a Docker write cut short names the npm files done, leaves the
/// Docker file there before unchanged, and reports no success.
#[test]
fn install_script_records_each_configuration_file() {
    let r = root_or_skip!();
    before_install(&r, true, false);
    r.dir("/etc/update-desk", 0o700);
    r.dir("/etc/update-desk/docker", 0o700);
    r.write_secret("etc/update-desk/docker/config.json", "{}");
    cat_fails_for(&r, ud_root_proto::bundle::DOCKER_CONFIG_BYTES);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains("refused: /etc/update-desk/docker/config.json could not be written"),
        "{err}"
    );
    assert_eq!(read_text(&r, "/etc/update-desk/docker/config.json"), "{}");
    for f in ["npm-user.npmrc", "npm-global.npmrc"] {
        assert!(
            err.contains(&format!(
                "  - npm configuration /etc/update-desk/{f} installed"
            )),
            "{f}: {err}"
        );
    }
    assert!(!err.contains("Docker configuration installed"), "{err}");
    assert!(!out.contains("done: re-check"), "{out}");
}

/// Review P264-C1: the archive record cannot be removed (an `rm` that fails
/// for it), after a rollback put the old home back, and after the archive
/// was made root's alone. Each run refuses with the record kept and names
/// why; the next run, the cause gone, finishes from that record (the
/// archive gone, or already root's: done again, idempotently) and succeeds.
#[test]
fn install_script_recovers_when_the_archive_record_cannot_be_removed() {
    let record = ud_root_proto::bundle::ARCHIVE_PENDING;
    for rolled_back in [true, false] {
        let mut r = root_or_skip!();
        r.before_sealing();
        wrap_tool(
            &r,
            "rm",
            &format!(
                "case \"$*\" in \"-f -- {record}\") [ ! -e /stub/rm-fails ] || exit 1 ;; esac"
            ),
        );
        std::fs::write(r.p("stub/rm-fails"), "").unwrap();
        if rolled_back {
            mv_fails_for(&r, &["-T -- /home/.ud-seal.* /home/update-desk"]);
        }
        let (code, out, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(1), "{rolled_back}: {out}\n{err}");
        assert!(r.p(record).exists(), "{rolled_back}: the record is kept");
        let named = read_text(&r, record);
        if rolled_back {
            assert!(
                err.contains(&format!(
                    "the previous home was put back, but {record} could not be removed"
                )),
                "{err}"
            );
            assert_eq!(
                read_text(&r, "/home/update-desk/.profile"),
                "PATH=$HOME/bin:$PATH\n",
                "the previous home is back"
            );
            assert!(
                !r.p(named.trim_end()).exists(),
                "the archive it names is gone"
            );
            std::fs::write(r.p("stub/mv-fail"), "").unwrap();
        } else {
            assert!(
                err.contains(&format!("{record} could not be removed")),
                "{err}"
            );
            assert_eq!(mode_of(&r, named.trim_end()), 0o700, "contained already");
        }
        std::fs::remove_file(r.p("stub/rm-fails")).unwrap();
        let (code, out, err) = install(&r, &SOURCES);
        assert_eq!(code, Some(0), "{rolled_back}: {out}\n{err}");
        if rolled_back {
            assert!(
                out.contains("the previous home an earlier run kept, is no longer there"),
                "{out}"
            );
        } else {
            assert!(
                out.contains(&format!("{} made root's alone (0700)", named.trim_end())),
                "{out}"
            );
        }
        assert!(
            !r.p(record).exists(),
            "{rolled_back}: the record is removed"
        );
        assert_eq!(
            read_text(&r, "/home/update-desk/.ssh/authorized_keys"),
            DESK_KEYS
        );
        let old = archive_of(&r).unwrap();
        assert_eq!(mode_of(&r, &old), 0o700);
    }
}

fn home_entries(r: &Root) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(r.p("/home"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Review P261-C2: the install's two files given as paths inside the
/// control account's home, which the seal moves away: they were copied,
/// checked, into a directory of root's first, so the install completes,
/// and nothing of that directory is left.
#[test]
fn install_script_keeps_its_inputs_when_they_lie_in_the_moved_home() {
    let mut r = root_or_skip!();
    r.before_sealing();
    r.dir("/home/update-desk/bundle", 0o755);
    for (from, name) in SOURCES.iter().zip(["ud-root", "ud-xfer"]) {
        let to = format!("/home/update-desk/bundle/{name}");
        std::fs::copy(r.p(from), r.p(&to)).unwrap();
        set_mode(&r.p(&to), 0o644);
    }
    let (code, out, err) = install(
        &r,
        &[
            "/home/update-desk/bundle/ud-root",
            "/home/update-desk/bundle/ud-xfer",
        ],
    );
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        std::fs::read(r.p(WRAPPER_PATH)).unwrap(),
        std::fs::read(&master().wrapper).unwrap()
    );
    assert_eq!(std::fs::read(r.p(XFER_PATH)).unwrap(), XFER_BYTES);
    assert!(
        !r.p("/home/update-desk/bundle").exists(),
        "moved with the old home"
    );
    assert_eq!(
        std::fs::read_dir(r.p("tmp")).unwrap().count(),
        0,
        "the inputs' directory is removed"
    );
}

/// Review P261-C3: the sealed home cannot be put in place; the old home
/// is moved back, the staging directory removed, and the steps named are
/// the ones that stayed done.
#[test]
fn install_script_puts_the_old_home_back_when_the_seal_cannot_be_placed() {
    let mut r = root_or_skip!();
    r.before_sealing();
    mv_fails_for(&r, &["-T -- /home/.ud-seal.* /home/update-desk"]);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains(
            "the sealed home could not be put in place, so the previous home was put back"
        ),
        "{err}"
    );
    assert!(
        err.contains("  - the desk's key installed for update-desk-pi"),
        "{err}"
    );
    assert!(
        !err.contains("previous home was moved to"),
        "rolled back: {err}"
    );
    assert_eq!(
        read_text(&r, "/home/update-desk/.profile"),
        "PATH=$HOME/bin:$PATH\n"
    );
    assert_eq!(mode_of(&r, CONTROL_HOME), 0o755, "as it was");
    assert_eq!(
        home_entries(&r),
        ["update-desk", "update-desk-pi"],
        "no staging or old home left"
    );
    assert_eq!(std::fs::read_dir(r.p("tmp")).unwrap().count(), 0);
}

/// Review P261-C3: neither the sealed home nor the old one can be put in
/// place: the message says where the old home is, and nothing else runs.
#[test]
fn install_script_says_where_the_old_home_is_when_the_rollback_fails() {
    let mut r = root_or_skip!();
    r.before_sealing();
    mv_fails_for(
        &r,
        &[
            "-T -- /home/.ud-seal.* /home/update-desk",
            "-T -- /home/update-desk.ud-old-* /home/update-desk",
        ],
    );
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains("nor the previous home put back: it is at /home/update-desk.ud-old-"),
        "{err}"
    );
    let entries = home_entries(&r);
    assert!(!entries.iter().any(|e| e == "update-desk"), "{entries:?}");
    let old: Vec<&String> = entries
        .iter()
        .filter(|e| e.starts_with("update-desk.ud-old-"))
        .collect();
    assert_eq!(old.len(), 1, "{entries:?}");
    assert_eq!(
        read_text(&r, &format!("/home/{}/.profile", old[0])),
        "PATH=$HOME/bin:$PATH\n"
    );
    assert!(
        !entries.iter().any(|e| e.starts_with(".ud-seal.")),
        "{entries:?}"
    );
    assert!(!r.p(WRAPPER_PATH).exists(), "nothing after it ran");
}

/// Review P261-C3: lingering is a step for each account, so a failure for
/// the second names the first as done.
#[test]
fn install_script_records_each_accounts_lingering() {
    let mut r = root_or_skip!();
    r.before_sealing();
    shell_stub(&r, "usr/bin/loginctl", "[ \"$2\" != update-desk-pi ]\n");
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains("refused: loginctl could not enable lingering for update-desk-pi"),
        "{err}"
    );
    assert!(
        err.contains("  - lingering enabled for update-desk\n"),
        "{err}"
    );
    assert!(!err.contains("lingering enabled for demo"), "{err}");
    assert!(err.contains("  - sudoers rule installed at /etc/sudoers.d/update-desk"));
}

/// Review P261-C3: a write that fails never installs a partial file and
/// never reports success: here the accounts file's draft name is taken by
/// a directory, so its draft cannot be made.
#[test]
fn install_script_refuses_a_write_that_fails() {
    let mut r = root_or_skip!();
    r.before_sealing();
    r.dir("/etc/update-desk", 0o700);
    r.dir("/etc/update-desk/accounts.ud-new", 0o700);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(
        err.contains("refused: /etc/update-desk/accounts could not be written"),
        "{err}"
    );
    assert!(!r.p("etc/update-desk/accounts").exists());
    assert!(
        r.p("etc/update-desk/accounts.ud-new").is_dir(),
        "left as found"
    );
    assert!(err.contains("  - sudoers rule installed at /etc/sudoers.d/update-desk"));
    assert!(!out.contains("accounts recorded"), "{out}");
}

fn read_text(r: &Root, inside: &str) -> String {
    std::fs::read_to_string(r.p(inside)).unwrap()
}

/// Review P260-C2: a directory the script did not create is never taken
/// for staging or removed, whatever its name; the sealed home is built in
/// one this run makes exclusively, and none is left behind.
#[test]
fn install_script_never_removes_a_directory_it_did_not_create() {
    let mut r = root_or_skip!();
    r.before_sealing();
    // Owner data, under the name the first build of the seal staged in.
    r.dir("/home/update-desk.ud-new", 0o755);
    r.file("/home/update-desk.ud-new/notes.txt", "keep me\n", 0o644);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        read_text(&r, "/home/update-desk.ud-new/notes.txt"),
        "keep me\n"
    );
    assert_eq!(
        read_text(&r, "/home/update-desk/.ssh/authorized_keys"),
        DESK_KEYS
    );
    let left: Vec<String> = std::fs::read_dir(r.p("/home"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".ud-seal."))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Review P260-C3: a tool that fails after the checks stops the script,
/// which names the steps it had done and kept, removes only its own
/// staging directory, and has changed nothing else yet (the accounts come
/// first); running the command again once the cause is gone completes it.
#[test]
fn install_script_names_the_steps_it_kept_when_a_tool_fails() {
    let mut r = root_or_skip!();
    r.before_sealing();
    shell_stub(&r, "usr/sbin/usermod", "exit 1\n");
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(1), "{out}\n{err}");
    for want in [
        "refused: usermod could not set update-desk's shell",
        "done before this, and kept (nothing is undone):",
        "  - account update-desk-pi created",
        "  - the desk's key installed for update-desk-pi",
        "  - update-desk's home /home/update-desk sealed",
        "fix the cause, then run the command again",
    ] {
        assert!(err.contains(want), "{want}: {err}");
    }
    assert!(
        !r.p(WRAPPER_PATH).exists(),
        "nothing after the accounts ran"
    );
    assert_eq!(
        std::fs::read_dir(r.p("tmp")).unwrap().count(),
        0,
        "the inputs' directory is removed"
    );
    assert!(!r.p("etc/sudoers.d/update-desk").exists());
    assert!(
        !snapshot(&r).keys().any(|k| k.contains(".ud-seal.")),
        "its staging directory is gone"
    );
    // The cause gone, the command completes the rest.
    r.usermod_stub();
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(
        out.contains("home /home/update-desk is already sealed"),
        "{out}"
    );
    assert!(
        read_text(&r, "/etc/passwd").contains("update-desk:x:990:990::/home/update-desk:/bin/sh\n")
    );
    assert_eq!(read_text(&r, "/etc/update-desk/accounts"), ACCOUNTS);
    assert!(r.p(WRAPPER_PATH).exists());
}

/// PLAN Task 28b Part 1: a bundle without the seal (a local host, or a
/// login on ssh's default identity) touches no account and removes an
/// accounts file a sealing bundle left, so the host is not separated.
#[test]
fn install_script_without_a_seal_touches_no_account() {
    let mut r = root_or_skip!();
    r.sealed_fixture();
    before_install(&r, true, false);
    // `sealed_fixture` wrote the accounts file before the bundle's
    // directories were rebuilt; put it back where a sealing install left it.
    std::fs::create_dir_all(r.p("etc/update-desk")).unwrap();
    set_mode(&r.p("etc/update-desk"), 0o700);
    r.write_secret("etc/update-desk/accounts", ACCOUNTS);
    let (code, out, err) = install(&r, &SOURCES);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!r.p("etc/update-desk/accounts").exists());
    assert!(!install_log(&r).iter().any(|l| {
        ["useradd", "usermod", "setpriv", "chown"]
            .iter()
            .any(|t| l.starts_with(t))
    }));
    let c = r.accounts_check();
    assert_eq!(
        breach_of(&c),
        (Some(ud_root_proto::accounts::Breach::NoAccountsFile), None)
    );
}

/// The probe's `status` alone carries the check; any other `status` does
/// not.
#[test]
fn only_the_probes_status_carries_the_accounts_check() {
    let mut r = root_or_skip!();
    r.sealed_fixture();
    assert!(r.status(ID).accounts.is_none());
    let c = r.accounts_check();
    assert_eq!(breach_of(&c), (None, None));
    assert_eq!(
        c.authorized_keys_sha256,
        Some(sha256_hex(DESK_KEYS.as_bytes()))
    );
}

/// PLAN Task 28b's test: a startup file the control account could write,
/// or a home it owns, is refused by root's check, whatever the control
/// login itself would answer (it is never asked).
#[test]
fn control_account_with_writable_startup_file_refused() {
    use ud_root_proto::accounts::Breach;
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, Breach, &str); 5] = [
        (
            "a startup file of its own",
            |r| {
                r.file(&format!("{CONTROL_HOME}/.bashrc"), "cd() { :; }\n", 0o644);
                r.put(
                    "hook/uid-as",
                    "/home/update-desk/.cache/update-desk 990\n/home/update-desk/.bashrc 990\n",
                );
            },
            Breach::Unexpected,
            CONTROL_HOME,
        ),
        (
            "a home of its own",
            |r| {
                r.put(
                    "hook/uid-as",
                    "/home/update-desk 990\n/home/update-desk/.ssh 0\n\
                     /home/update-desk/.cache 0\n/home/update-desk/.cache/update-desk 990\n",
                )
            },
            Breach::NotSealed,
            CONTROL_HOME,
        ),
        (
            "an ~/.ssh/rc",
            |r| r.file(&format!("{CONTROL_HOME}/.ssh/rc"), "true\n", 0o644),
            Breach::Unexpected,
            "/home/update-desk/.ssh",
        ),
        (
            "a group-writable authorized_keys",
            |r| set_mode(&r.p(&format!("{CONTROL_HOME}/.ssh/authorized_keys")), 0o664),
            Breach::NotSealed,
            "/home/update-desk/.ssh/authorized_keys",
        ),
        (
            "a profile root owns but the layout does not name",
            |r| r.file(&format!("{CONTROL_HOME}/.profile"), "PATH=/x\n", 0o644),
            Breach::Unexpected,
            CONTROL_HOME,
        ),
    ];
    for (what, arrange, breach, at) in cases {
        let mut r = root_or_skip!();
        r.sealed_fixture();
        arrange(&mut r);
        let c = r.accounts_check();
        assert_eq!(breach_of(&c), (Some(breach), Some(at.to_owned())), "{what}");
        assert_eq!(c.authorized_keys_sha256, None, "{what}");
    }
}

/// The rest of the check: every way the layout or the accounts can break.
#[test]
fn accounts_check_refuses_what_is_not_separated() {
    use ud_root_proto::accounts::Breach;
    type Arrange = fn(&mut Root);
    let cases: [(&str, Arrange, Breach, Option<&str>); 13] = [
        (
            "no accounts file",
            |r| std::fs::remove_file(r.p("etc/update-desk/accounts")).unwrap(),
            Breach::NoAccountsFile,
            None,
        ),
        (
            "an accounts file others can read",
            |r| set_mode(&r.p("etc/update-desk/accounts"), 0o644),
            Breach::NoAccountsFile,
            None,
        ),
        (
            "Pi's account missing",
            |r| {
                r.file(
                    "/etc/passwd",
                    "root:x:0:0:root:/root:/bin/sh\n\
                     update-desk:x:990:990::/home/update-desk:/bin/sh\n\
                     demo:x:1000:1000::/home/demo:/bin/sh\n",
                    0o644,
                )
            },
            Breach::AccountUnknown,
            Some("update-desk-pi"),
        ),
        (
            "Pi's account sharing the control account's uid",
            |r| {
                r.file(
                    "/etc/passwd",
                    &PASSWD.replace(":991:991:", ":990:991:"),
                    0o644,
                )
            },
            Breach::SharedUid,
            Some("update-desk-pi"),
        ),
        (
            "a per-user account sharing it",
            |r| {
                r.file(
                    "/etc/passwd",
                    &PASSWD.replace(":1000:1000:", ":990:1000:"),
                    0o644,
                )
            },
            Breach::SharedUid,
            Some("demo"),
        ),
        (
            "another shell",
            |r| {
                r.file(
                    "/etc/passwd",
                    &PASSWD.replace("/home/update-desk:/bin/sh", "/home/update-desk:/bin/bash"),
                    0o644,
                )
            },
            Breach::ControlShell,
            None,
        ),
        (
            "Pi's home the control account's",
            |r| {
                r.file(
                    "/etc/passwd",
                    &PASSWD.replace("/home/update-desk-pi:", "/home/update-desk/:"),
                    0o644,
                )
            },
            Breach::ControlHome,
            None,
        ),
        (
            "a home linked elsewhere",
            |r| {
                std::fs::rename(r.p(CONTROL_HOME), r.p("/home/real")).unwrap();
                std::os::unix::fs::symlink("real", r.p(CONTROL_HOME)).unwrap();
            },
            Breach::NotSealed,
            Some(CONTROL_HOME),
        ),
        (
            "a group-writable /home",
            |r| set_mode(&r.p("/home"), 0o775),
            Breach::NotSealed,
            Some("/home"),
        ),
        (
            "a .cache/update-desk root owns",
            |r| r.put("hook/uid-as", "/nothing 1\n"),
            Breach::NotSealed,
            Some("/home/update-desk/.cache/update-desk"),
        ),
        (
            "a .cache/update-desk others can enter",
            |r| set_mode(&r.p(&format!("{CONTROL_HOME}/.cache/update-desk")), 0o755),
            Breach::NotSealed,
            Some("/home/update-desk/.cache/update-desk"),
        ),
        (
            "a second link to authorized_keys",
            |r| {
                std::fs::hard_link(
                    r.p(&format!("{CONTROL_HOME}/.ssh/authorized_keys")),
                    r.p("/home/keys-again"),
                )
                .unwrap()
            },
            Breach::NotSealed,
            Some("/home/update-desk/.ssh/authorized_keys"),
        ),
        (
            "something else in .cache",
            |r| r.dir(&format!("{CONTROL_HOME}/.cache/pip"), 0o755),
            Breach::Unexpected,
            Some("/home/update-desk/.cache"),
        ),
    ];
    for (what, arrange, breach, at) in cases {
        let mut r = root_or_skip!();
        r.sealed_fixture();
        arrange(&mut r);
        let c = r.accounts_check();
        assert_eq!(
            breach_of(&c),
            (Some(breach), at.map(str::to_owned)),
            "{what}"
        );
    }
}

/// A POSIX ACL that names a user on the sealed home is a breach, though
/// the mode bits alone would pass. Where the file system keeps no ACL it
/// fails, unless the extended-attribute skip variable (`skip::XATTR`) is
/// exactly `1`.
#[test]
fn accounts_check_refuses_an_acl_on_the_sealed_home() {
    let mut r = root_or_skip!();
    r.sealed_fixture();
    // USER_OBJ rwx, USER 991 r-x, GROUP_OBJ r-x, MASK r-x, OTHER r-x: the
    // mode stays 0755, so the ACL alone is what the check must see.
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in [
        (0x01u16, 7u16, u32::MAX),
        (0x02, 5, 991),
        (0x04, 5, u32::MAX),
        (0x10, 5, u32::MAX),
        (0x20, 5, u32::MAX),
    ] {
        acl.extend_from_slice(&tag.to_le_bytes());
        acl.extend_from_slice(&perm.to_le_bytes());
        acl.extend_from_slice(&id.to_le_bytes());
    }
    let home = r.p(CONTROL_HOME);
    let set = rustix::fs::setxattr(
        &home,
        "system.posix_acl_access",
        &acl,
        rustix::fs::XattrFlags::empty(),
    );
    if !skip::supported("setting an access ACL", set) {
        // The ACL is the test's only case: a whole test (P280-C1).
        skip::or_fail(
            skip::XATTR,
            "the whole test",
            "this file system keeps no POSIX ACL",
        );
        return;
    }
    let c = r.accounts_check();
    assert_eq!(
        breach_of(&c),
        (
            Some(ud_root_proto::accounts::Breach::NotSealed),
            Some(CONTROL_HOME.to_owned())
        )
    );
}

/// A fixture directory for the scratch tests themselves, in this process's
/// session (review P296-C4): removed when dropped, whatever its test
/// closed in it, and by a later sweep if the process dies first.
struct ScratchFixture(PathBuf);

impl ScratchFixture {
    fn new() -> ScratchFixture {
        let dir = tempfile::Builder::new()
            .prefix("t")
            .tempdir_in(session().dir())
            .unwrap()
            .keep();
        ScratchFixture(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchFixture {
    fn drop(&mut self) {
        let _ = scratch::remove_tree(&self.0);
    }
}

/// Test hygiene (`tests/support/scratch.rs`): a tree whose test closed its
/// directories (mode 0000, or no write permission) is still removed, and
/// a link in it is not followed.
#[test]
fn a_tree_its_test_closed_is_still_removed() {
    let t = ScratchFixture::new();
    let tree = t.path().join("tree");
    let kept = t.path().join("kept");
    std::fs::create_dir_all(tree.join("ro")).unwrap();
    std::fs::write(tree.join("ro/f"), "x").unwrap();
    std::fs::create_dir_all(tree.join("closed/deeper")).unwrap();
    std::fs::write(tree.join("closed/deeper/f"), "x").unwrap();
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("f"), "x").unwrap();
    set_mode(&kept, 0o500);
    std::os::unix::fs::symlink(&kept, tree.join("link")).unwrap();
    set_mode(&tree.join("ro"), 0o500);
    set_mode(&tree.join("closed/deeper"), 0o000);
    set_mode(&tree.join("closed"), 0o000);
    let first = scratch::remove_tree(&tree).unwrap();
    assert!(first.is_some(), "the plain removal fails on a closed tree");
    assert!(!tree.exists());
    // What the link named is untouched, its mode too.
    let m = std::fs::metadata(&kept).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o500);
    assert!(kept.join("f").exists());
    // Nothing to remove is success.
    assert!(scratch::remove_tree(&tree).unwrap().is_none());
}

/// Test hygiene: a new session removes the sessions no process holds (a
/// lock it can take, or an empty one without a lock), however closed
/// their trees are, and keeps those a process holds (a lock it cannot
/// take) and those it cannot show free.
#[test]
fn a_session_removes_what_gone_processes_left() {
    let t = ScratchFixture::new();
    let base = t.path().join("base");
    for d in ["s-gone/r1/closed", "s-unlocked/r2", "s-empty", "s-live/r3"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    std::fs::write(base.join("s-gone/lock"), "").unwrap();
    set_mode(&base.join("s-gone/r1/closed"), 0o000);
    std::fs::File::create(base.join("s-live/lock")).unwrap();
    let live = std::fs::File::open(base.join("s-live/lock")).unwrap();
    live.lock().unwrap();
    let s = scratch::Session::uninherited(&base);
    // `s-gone` (its lock free) and `s-empty` (no lock, nothing in it) are
    // removed; `s-unlocked` (no lock, but not empty) cannot be shown free,
    // so it is kept, as is `s-live` (its lock held).
    assert_eq!((s.swept, s.left, s.live, s.kept), (2, 1, 1, 1));
    assert!(!base.join("s-gone").exists() && !base.join("s-empty").exists());
    assert!(base.join("s-unlocked/r2").exists() && base.join("s-live/r3").exists());
    // The new session is locked for as long as it lives.
    let mine = std::fs::File::open(s.dir().join("lock")).unwrap();
    assert!(matches!(
        mine.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    // A later session keeps both; once that one is gone and the first lock
    // is free, the next removes both and keeps only the first session.
    let temp = scratch::Session::uninherited(&base);
    assert_eq!(temp.live, 2);
    let temp_lock = temp.dir().join("lock");
    drop(temp);
    drop(live);
    // A child another test starts at this moment holds copies of even
    // this process's close-on-exec descriptors until its `exec` closes
    // them: wait until no one holds the two locks just dropped.
    wait_for("the dropped locks", || {
        [&temp_lock, &base.join("s-live/lock")]
            .iter()
            .all(|l| std::fs::File::open(l).is_ok_and(|f| f.try_lock().is_ok()))
    });
    let later = scratch::Session::uninherited(&base);
    assert_eq!((later.swept, later.live), (2, 1));
    assert!(!base.join("s-live").exists() && s.dir().exists());
}

/// A process known by a pidfd (review P300-C3: never by a number that
/// could be another process's by the time it is signalled), killed when
/// dropped.
struct Proc(std::os::fd::OwnedFd);

/// How many times, and how far apart, [`Proc::open`] reads a process's
/// environment for its token.
const ENVIRON_READS: u32 = 50;
const ENVIRON_RETRY: Duration = Duration::from_millis(20);

/// Whether `/proc/<pid>/environ` holds the entry `want`, read now.
fn environ_carries(pid: i32, want: &str) -> bool {
    std::fs::read(format!("/proc/{pid}/environ"))
        .is_ok_and(|e| e.split(|b| *b == 0).any(|v| v == want.as_bytes()))
}

/// Sleeps for `d`; `false`, so a retry loop goes on.
fn pause(d: Duration) -> bool {
    std::thread::sleep(d);
    false
}

impl Proc {
    /// The process numbered `pid`, if it is the one that carries `token`
    /// (`PARENT_TOKEN` in its environment; review P303-C1). The pidfd is
    /// taken first and the token read after: if the number went stale
    /// before, the pidfd is another process's, whose environment lacks the
    /// token, and it is refused without a signal; once it is taken, the
    /// pidfd names one process whatever happens to the number. `None` also
    /// when the process is already gone (the safe side).
    fn open(pid: i32, token: &str) -> Option<Proc> {
        let raw = pid;
        let pid = rustix::process::Pid::from_raw(pid)?;
        let fd = rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).ok()?;
        let want = format!("{PARENT_TOKEN}={token}");
        let carries =
            (0..ENVIRON_READS).any(|_| environ_carries(raw, &want) || pause(ENVIRON_RETRY));
        if carries { Some(Proc(fd)) } else { None }
    }

    fn signal(&self, sig: rustix::process::Signal) {
        let _ = rustix::process::pidfd_send_signal(&self.0, sig);
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.signal(rustix::process::Signal::KILL);
    }
}

/// A child of this process (unreaped, so its pid is its own), killed and
/// reaped when dropped.
struct Reaped(std::process::Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The base and stage of [`scratch_parent`] (set only by the tests below,
/// which run it).
const PARENT_BASE: &str = "UDPI_SCRATCH_PARENT_BASE";
const PARENT_STAGE: &str = "UDPI_SCRATCH_PARENT_STAGE";
const PARENT_MECH: &str = "UDPI_SCRATCH_PARENT_MECH";
const PARENT_FIFO: &str = "UDPI_SCRATCH_PARENT_FIFO";
/// This run's token, in the environment of the parent and of every process
/// it starts (inherited through each `exec`, `unshare` and `bwrap`): what
/// [`Proc::open`] checks a number against.
const PARENT_TOKEN: &str = "UDPI_SCRATCH_PARENT_TOKEN";

/// `sh` and `sleep` at `/bin` in `root`, with the libraries they load at
/// their own paths.
fn shell_root(root: &Path) {
    let copy_in = |from: &Path, to: &Path| {
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from, to).unwrap();
        set_mode(to, 0o755);
    };
    for (name, from) in [("sh", "/bin/sh"), ("sleep", "/bin/sleep")] {
        copy_in(Path::new(from), &root.join("bin").join(name));
        let out = Command::new("ldd").arg(from).output().unwrap();
        for tok in String::from_utf8_lossy(&out.stdout).split_whitespace() {
            if tok.starts_with('/') {
                copy_in(Path::new(tok), &root.join(tok.trim_start_matches('/')));
            }
        }
    }
    set_mode(root, 0o755);
}

/// Not a test of its own: the parent process of the scratch survival
/// tests, which run it as a separate process (this test binary, with
/// `--exact --ignored`) and kill it. With its variables set it makes a real
/// session under the base they name, starts a launcher as any test starts
/// a child (so it inherits the session's descriptor), says where both are,
/// and waits until its standard input closes (so it does not outlive the
/// test). The launcher waits at once, after its `exec` and before it enters
/// any root, to open the test's FIFO for reading (blocked, not stopped: a
/// stopped process in a group its parent's death orphans is sent `SIGHUP`
/// by the kernel); at the stage `in-root`, once the test opens it, it
/// enters a root in the session through the namespace launch these tests
/// use. It runs under `timeout`, so it ends within two minutes whatever
/// happens.
#[test]
#[ignore = "the parent process of the scratch survival tests, which run it"]
fn scratch_parent() {
    let (Ok(base), Ok(stage), Ok(fifo)) = (
        std::env::var(PARENT_BASE),
        std::env::var(PARENT_STAGE),
        std::env::var(PARENT_FIFO),
    ) else {
        return;
    };
    let s = scratch::Session::new(Path::new(&base));
    println!("\nSESSION {}", s.dir().display());
    let mut c = Command::new("timeout");
    c.args(["-s", "KILL", "120", "sh", "-c"]).args([
        "echo \"PID $$\"; read _ < \"$1\"; shift; exec \"$@\"",
        "sh",
        &fifo,
    ]);
    if stage == "in-root" {
        let root = s.dir().join("r1");
        shell_root(&root);
        let r = root.to_str().unwrap();
        let m = match std::env::var(PARENT_MECH).as_deref() {
            Ok("bwrap") => Mech::Bwrap,
            _ => Mech::Unshare,
        };
        match m {
            Mech::Unshare => c.args([
                "unshare",
                "--user",
                "--map-root-user",
                &format!("--root={r}"),
            ]),
            Mech::Bwrap => c.args([
                "bwrap",
                "--unshare-user",
                "--uid",
                "0",
                "--gid",
                "0",
                "--bind",
                r,
                "/",
            ]),
        };
        c.args([
            "/bin/sh",
            "-c",
            "echo \"INNER $$\"; : > /in-root; exec /bin/sleep 60",
        ]);
    } else {
        c.args(["sleep", "60"]);
    }
    // Never waited for: the launcher is to outlive this process, and the
    // test that runs it kills it (it ends within two minutes regardless).
    #[allow(
        clippy::zombie_processes,
        reason = "the launcher must outlive its parent"
    )]
    let _launcher = c
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::io::stdout().flush().unwrap();
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
}

/// Runs [`scratch_parent`] at `stage` under `base`, kills it once its
/// launcher is where the stage puts it, and checks that its session is
/// kept while the launcher lives and removed once it is gone (reviews
/// P296-C3, P300-C1, C2).
fn a_dead_parents_session_is_kept_while_its_launcher_lives(stage: &str, m: Mech) {
    let t = ScratchFixture::new();
    let base = t.path().join("base");
    // The launcher waits to open it; opening it to write lets it go on.
    let fifo = t.path().join("go");
    // This run's own: no other process carries it.
    let token = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let mut parent = Command::new(std::env::current_exe().unwrap());
    parent
        .args(["--exact", "scratch_parent", "--ignored", "--nocapture"])
        .args(["--test-threads", "1"])
        .env(PARENT_BASE, &base)
        .env(PARENT_STAGE, stage)
        .env(PARENT_FIFO, &fifo)
        .env(PARENT_TOKEN, &token)
        .env(
            PARENT_MECH,
            if m == Mech::Bwrap { "bwrap" } else { "unshare" },
        )
        // Held open until the parent is killed: its end ends the parent.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut parent = Reaped(parent.spawn().unwrap());
    let out = parent.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let next = |prefix: &str| loop {
        let l = rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("no `{prefix}` line: {e}"));
        // The harness may print its own text before ours on a line.
        if let Some((_, v)) = l.split_once(prefix) {
            return v.to_owned();
        }
    };
    let dir = PathBuf::from(next("SESSION "));
    let pid: i32 = next("PID ").parse().unwrap();
    let launcher = Proc::open(pid, &token).expect("the launcher, by its token");
    let mut procs = vec![];
    if stage == "in-root" {
        // The launcher is waiting at the FIFO (its reader); a writer that
        // opens it lets it on (opened without blocking: none until then).
        wait_for("the launcher at the FIFO", || {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo)
                .is_ok()
        });
        let inner = next("INNER ").parse().unwrap();
        procs.push(Proc::open(inner, &token).expect("the child, by its token"));
        wait_for("the launcher in the root", || {
            dir.join("r1/in-root").exists()
        });
    }
    // At the stage `pre-root` the launcher stays where it is: after its
    // `exec`, before any root, blocked opening the FIFO.
    procs.push(launcher);
    // The parent is gone; its session is held by the launcher alone.
    drop(parent);
    let s = scratch::Session::uninherited(&base);
    // What the launcher was, if it was not holding the session.
    let seen = || {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let fds: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .map(|d| {
                d.flatten()
                    .filter_map(|e| std::fs::read_link(e.path()).ok())
                    .map(|l| l.display().to_string())
                    .collect()
            })
            .unwrap_or_default();
        format!("launcher {pid}: {stat:?}, descriptors {fds:?}")
    };
    assert_eq!((s.swept, s.live), (0, 1), "{stage}: {}", seen());
    assert!(dir.join("lock").exists(), "{stage}");
    // Once the launcher is gone, a later session removes it.
    drop(procs);
    wait_for("the launcher's end", || {
        std::fs::File::open(dir.join("lock")).is_ok_and(|f| f.try_lock().is_ok())
    });
    let later = scratch::Session::uninherited(&base);
    assert_eq!((later.swept, later.live), (1, 1), "{stage}");
    assert!(!dir.exists(), "{stage}");
}

/// Review P303-C1: a number is taken only from the process that carries
/// the run's token. A process without it (as a stale number's new owner
/// would be) is refused, and is not signalled.
#[test]
fn a_number_is_taken_only_with_its_token() {
    let token = format!("{}-token-test", std::process::id());
    let spawn = |env: Option<&str>| {
        let mut c = Command::new("sleep");
        c.arg("30").stdin(Stdio::null());
        if let Some(t) = env {
            c.env(PARENT_TOKEN, t);
        }
        Reaped(c.spawn().unwrap())
    };
    let pid = |c: &Reaped| i32::try_from(c.0.id()).unwrap();
    let mut other = spawn(None);
    assert!(Proc::open(pid(&other), &token).is_none(), "no token");
    let mut wrong = spawn(Some("another-run"));
    assert!(Proc::open(pid(&wrong), &token).is_none(), "another token");
    // Neither was signalled.
    assert!(other.0.try_wait().unwrap().is_none());
    assert!(wrong.0.try_wait().unwrap().is_none());
    let mut mine = spawn(Some(&token));
    drop(Proc::open(pid(&mine), &token).expect("the token's process"));
    // Taken, then killed when dropped.
    let status = mine.0.wait().unwrap();
    assert!(status.code().is_none(), "{status:?}");
}

/// Review P300-C2: a launcher waiting after its `exec` and before it
/// enters a root keeps its dead parent's session.
#[test]
fn a_dead_parents_session_is_kept_while_its_launcher_waits() {
    a_dead_parents_session_is_kept_while_its_launcher_lives("pre-root", Mech::Unshare);
}

/// Review P296-C3: a child that entered a root in the session keeps its
/// dead parent's session, through each namespace launch that works here
/// (`unshare` and `chroot`, `bwrap`): neither closes the inherited
/// descriptor.
#[test]
fn a_dead_parents_session_is_kept_while_its_child_runs() {
    let ms: Vec<Mech> = [Mech::Unshare, Mech::Bwrap]
        .into_iter()
        .filter(|m| usable(*m))
        .collect();
    if ms.is_empty() {
        skip::or_fail(
            skip::ROOT_NS,
            "the whole root-ns test",
            "user namespaces are unavailable here (neither `unshare --user \
             --map-root-user --mount` nor `bwrap --unshare-user` works)",
        );
        return;
    }
    for m in ms {
        eprintln!("root-ns scratch: a child through {m:?}");
        a_dead_parents_session_is_kept_while_its_launcher_lives("in-root", m);
    }
}

/// Review P296-C1: a socket fixture under a long target directory. A path
/// past the socket name limit (107 bytes) cannot be bound directly; bound
/// through its directory's descriptor, as the fixtures bind theirs, it is.
#[test]
fn a_socket_is_bound_however_long_its_path() {
    use std::os::unix::fs::FileTypeExt;
    let t = ScratchFixture::new();
    let mut dir = t.path().to_path_buf();
    while dir.as_os_str().len() < 160 {
        dir.push("a-long-directory-name");
    }
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("s");
    assert!(
        std::os::unix::net::UnixListener::bind(&p).is_err(),
        "{} is past the limit",
        p.display()
    );
    let _l = scratch::bind_socket(&p);
    assert!(
        std::fs::symlink_metadata(&p)
            .unwrap()
            .file_type()
            .is_socket()
    );
}

/// Test hygiene: this process's session is its own and locked while it
/// lives. Other sessions under the base come and go with other runs, so
/// they are not checked here (review P296-C2); the sweep's rules are
/// checked on fixtures above. With `--nocapture` it reports what this
/// process's sweep saw, and what of these tests' old names is left in the
/// system's temporary directory (they made their roots there before).
#[test]
fn the_session_is_held_and_reports_its_sweep() {
    let s = session();
    let lock = std::fs::File::open(s.dir().join("lock")).unwrap();
    assert!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let base = s.dir().parent().unwrap();
    // The account helper's root-ns tests (`ud-xfer/tests/mounts.rs`) keep
    // their sessions beside these.
    let count = |dir: &Path, prefix: &str| {
        std::fs::read_dir(dir).map_or(0, |d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                .count()
        })
    };
    let tmp = std::env::temp_dir();
    eprintln!(
        "root-ns scratch: at start, {} earlier sessions swept (they still held {} entries), \
         {} held, {} kept as not shown free; {} `ud-xfer` sessions now; in {}: {} \
         `udpi-rootns*`, {} `udpi-xfer-ns*`",
        s.swept,
        s.left,
        s.live,
        s.kept,
        count(&base.with_file_name("udpi-xfer-ns"), "s"),
        tmp.display(),
        count(&tmp, "udpi-rootns"),
        count(&tmp, "udpi-xfer-ns"),
    );
}

/// Review P325-C1 and C2: a restore signed with the restore the desk
/// expects runs when the plan is exactly it, and is refused, before apt's
/// package step and with nothing changed, when the host is otherwise (here
/// the expected set names another installed version).
#[test]
fn an_expected_restore_runs_only_as_expected() {
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    let mut m = restore_msg(ID, &digest);
    m.act.as_mut().unwrap().effect_set = Some(restore_set());
    let o = outcome(&r.apt_run(&m)).clone();
    assert!(o.refused.is_none() && o.changed, "{o:?}");
    assert!(r.dpkg_ran());
    // Review P331-2: the signed set names another installed version of a
    // covered package than the one on disk: a change of the host, found
    // under the lock before any planning (so before any reload):
    // `host_changed`, naming it, and not even simulated.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    r.shows(
        "demo-svc.service",
        &service_block("demo-svc.service").replace("NeedDaemonReload=no", "NeedDaemonReload=yes"),
    );
    let mut m = restore_msg(ID, &digest);
    m.act.as_mut().unwrap().effect_set = Some(effects(&[
        ("demo-new", Some("1.0"), None),
        ("demo-svc", Some("1:1.0-9"), Some("1.0-1")),
    ]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert_eq!(refused_with(&o), (Refusal::HostChanged, None), "{o:?}");
    assert_eq!(o.package.as_deref(), Some("demo-svc"));
    assert!(!o.changed, "{o:?}");
    assert!(!r.dpkg_ran());
    assert!(r.apt_calls().is_empty(), "not planned: {:?}", r.apt_calls());
    no_reload_nor_live(&r, "signed start moved");
    // Every installed state as signed, but another transaction (the signed
    // set leaves out a removal the plan makes): an ordinary solver
    // difference, `effect_set_changed`, after only the simulation.
    let r = root_or_skip!();
    let (digest, _) = r.restore_fixture(SAFE);
    let mut m = restore_msg(ID, &digest);
    m.act.as_mut().unwrap().effect_set =
        Some(effects(&[("demo-svc", Some("1:1.1-1"), Some("1.0-1"))]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert_eq!(refused_with(&o).0, Refusal::EffectSetChanged, "{o:?}");
    assert!(!o.changed, "{o:?}");
    assert!(!r.dpkg_ran());
    assert_eq!(
        r.apt_calls().len(),
        1,
        "only the simulation: {:?}",
        r.apt_calls()
    );
}

/// Review P326-C3: a row Restore carries its whole baseline, an untouched
/// covered package (`demo-lib`) among the restored ones. As planned, it
/// restores. Another updater changes `demo-lib` before the restore: refused
/// before anything is planned. It changes it after the plan, before apt's
/// admission: the hook, under apt's lock, finds it and refuses, so dpkg
/// never runs and nothing changes.
#[test]
fn a_row_restore_holds_its_whole_baseline() {
    use ud_root_proto::message::Expected;
    let baseline = |lib: &str| {
        vec![
            Expected {
                package: "demo-lib".into(),
                version: Some(lib.into()),
                architecture: None,
            },
            Expected {
                package: "demo-new".into(),
                version: Some("1.0".into()),
                architecture: None,
            },
            Expected {
                package: "demo-svc".into(),
                version: Some("1:1.1-1".into()),
                architecture: None,
            },
        ]
    };
    let run = |r: &Root, db_lib: &str, raced: Option<&str>| {
        let (digest, _) = r.restore_fixture(SAFE);
        r.installed("demo-lib", db_lib, &["/usr/lib/demo-lib.so"]);
        r.put_db(
            "stub/dpkg-all",
            &format!("{RUN_DB}demo-lib\t{db_lib}\tii \n"),
        );
        r.put_db(
            "stub/db/restored",
            &format!("{RESTORED_DB}demo-lib\t{db_lib}\tii \n"),
        );
        if let Some(v) = raced {
            r.put_db(
                "stub/dpkg-all.raced",
                &format!("{RUN_DB}demo-lib\t{v}\tii \n"),
            );
            r.put(
                "stub/apt/install.copy",
                "/stub/dpkg-all.raced /stub/dpkg-all\n",
            );
        }
        let mut m = restore_msg(ID, &digest);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(restore_set());
        act.vector = Some(ud_root_proto::message::Vector::covered(baseline("2.0")));
        let o = outcome(&r.apt_run(&m)).clone();
        (o, r.dpkg_ran(), r.apt_calls().len())
    };
    let r = root_or_skip!();
    let (o, ran, _) = run(&r, "2.0", None);
    assert!(o.refused.is_none() && o.changed, "{o:?}");
    assert!(ran);
    let r = root_or_skip!();
    let (o, ran, calls) = run(&r, "2.1", None);
    assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
    assert!(!o.changed && !ran && calls == 0, "{o:?} {calls}");
    let r = root_or_skip!();
    let (o, ran, _) = run(&r, "2.0", Some("2.1"));
    assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
    assert_eq!(o.package.as_deref(), Some("demo-lib"), "{o:?}");
    assert!(!ran, "dpkg never ran");
}

// --- Review P328 (DESIGN 15.2.8): outside package changes between a check
// and an action ---

fn p328_vector(rows: &[(&str, Option<&str>)]) -> ud_root_proto::message::Vector {
    ud_root_proto::message::Vector::covered(
        rows.iter()
            .map(|(p, v)| ud_root_proto::message::Expected {
                package: (*p).into(),
                version: v.map(str::to_owned),
                architecture: None,
            })
            .collect(),
    )
}

/// A unit's restart with a comparison vector: the vector holding, dpkg's
/// frontend lock is taken and the restart runs under it. A vector package
/// at another version, or half-installed at its own, or with an error flag:
/// `host_changed`, naming it, and nothing restarted. The lock held by
/// another process: `apt_locked`, nothing restarted.
#[test]
fn a_unit_step_with_a_vector_compares_under_the_lock() {
    let msg = || {
        let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
        m.act.as_mut().unwrap().vector = Some(p328_vector(&[
            ("demo-gone", None),
            ("demo-svc", Some("1.0-1")),
        ]));
        m
    };
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db(
        "stub/dpkg-all",
        "demo-svc\t1.0-1\tii \ndemo-gone\t0.9\trc \n",
    );
    let o = outcome(&r.apt_run(&msg())).clone();
    assert!(o.changed && o.refused.is_none(), "{o:?}");
    assert!(r.p("stub/service-changed").exists());
    assert!(
        r.out_text(ID)
            .contains("taking dpkg's frontend lock to compare")
    );
    for (db, who) in [
        ("demo-svc\t1.1-1\tii \n", "demo-svc"),
        ("demo-svc\t1.0-1\tiH \n", "demo-svc"),
        ("demo-svc\t1.0-1\tiiR\n", "demo-svc"),
        ("demo-svc\t1.0-1\tit \tdemo-trigger\t\n", "demo-svc"),
        ("demo-svc\t1.0-1\tii \ndemo-gone\t0.9\tii \n", "demo-gone"),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put_db("stub/dpkg-all", db);
        let o = outcome(&r.apt_run(&msg())).clone();
        assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{db}: {o:?}");
        assert_eq!(o.package.as_deref(), Some(who), "{db}");
        assert!(!o.changed && !r.p("stub/service-changed").exists(), "{db}");
    }
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    let _held = hold_lock(&r, "/var/lib/dpkg/lock-frontend");
    let o = outcome(&r.apt_run(&msg())).clone();
    assert_eq!(refused_with(&o).0, Refusal::AptLocked, "{o:?}");
    assert!(!o.changed && !r.p("stub/service-changed").exists());
}

/// A path restore with a comparison vector: the vector holding, it
/// restores; a vector package changed, `host_changed` and nothing
/// restored.
#[test]
fn a_path_restore_with_a_vector_compares_under_the_lock() {
    for (db, holds) in [
        ("demo-svc\t1.0-1\tii \n", true),
        ("demo-svc\t1.2-1\tii \n", false),
    ] {
        let r = root_or_skip!();
        r.path_fixture();
        let b = r.pbackup(ID, None, &FIXTURE_PATHS).backup.unwrap();
        r.path_update();
        let updated: Vec<Vec<Seen>> = FIXTURE_PATHS.iter().map(|p| r.seen(p)).collect();
        r.put_db("stub/dpkg-all", db);
        let mut m = path_restore_msg(ID2, &b.manifest_sha256);
        m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
        let o = outcome(&r.apt_run(&m)).clone();
        if holds {
            assert!(o.changed && o.refused.is_none(), "{o:?}");
        } else {
            assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
            assert!(!o.changed, "{o:?}");
            for (i, p) in FIXTURE_PATHS.iter().enumerate() {
                assert_eq!(r.seen(p), updated[i], "{p}: nothing restored");
            }
        }
    }
}

/// apt's checkpoint (`DPkg::Post-Invoke`) binds dpkg's database under
/// apt's lock after its last dpkg call. Another package manager between
/// apt's exit and the wrapper's lock, changing any package (an outside one
/// here, `demo-second`), or adding a pending trigger: `host_changed`,
/// naming it, before the configure and trigger stage; no trigger run, no
/// configure. Without the drift the same upgrade completes, its trigger
/// processed.
#[test]
fn drift_after_apts_checkpoint_stops_before_the_configure_stage() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert!(r.p("stub/apt/post-invoke.log").exists());
    for (db, who) in [
        (
            TRIG_STEP.replace("demo-second\t1.0\tii ", "demo-second\t1.1\tii "),
            "demo-second",
        ),
        (
            TRIG_STEP.replace(
                "demo-second\t1.0\tii ",
                "demo-second\t1.0\tit \tdemo-trigger2\t",
            ),
            "demo-second",
        ),
        (
            TRIG_STEP.replace("demo-svc\t1:1.1-1\tii ", "demo-svc\t1:1.1-1\tiU "),
            "demo-svc",
        ),
    ] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put_db("stub/db/raced", &db);
        r.put("stub/apt/install.post", "/stub/db/raced /stub/dpkg-all\n");
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::HostChanged, None),
            "{who}: {reply:?}"
        );
        let o = outcome(&reply);
        assert_eq!(o.package.as_deref(), Some(who));
        assert!(o.changed);
        assert!(r.trigger_runs().is_empty(), "{who}");
        assert!(
            !r.calls("dpkg")
                .iter()
                .any(|c| c.0.iter().any(|a| a == "--configure")),
            "{who}: nothing configured"
        );
    }
}

/// The comparison vector after apt's package step, under the wrapper's
/// lock (`AfterPackageStep`): an untouched vector package with a deferred
/// trigger is legitimate (the trigger stage then checks and runs it), and
/// so is an effect package installed or unpacked at its candidate; but an
/// effect package half-installed, or with an error flag, is not, even at
/// its candidate: `host_changed`, no trigger run.
#[test]
fn the_vector_after_the_package_step_takes_only_legitimate_states() {
    let vector = || {
        p328_vector(&[
            ("demo-consumer", Some("2.0-1")),
            ("demo-svc", Some("1.0-1")),
            ("libdemo1", None),
        ])
    };
    let run = |r: &Root| {
        let mut m = upgrade_msg(ID, &["demo-svc"], planned());
        m.act.as_mut().unwrap().vector = Some(vector());
        r.apt_run(&m)
    };
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    let reply = run(&r);
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
    for step in [
        TRIG_STEP.replace("demo-svc\t1:1.1-1\tii ", "demo-svc\t1:1.1-1\tiH "),
        TRIG_STEP.replace("demo-svc\t1:1.1-1\tii ", "demo-svc\t1:1.1-1\tiUR"),
    ] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put_db("stub/db/step", &step);
        let reply = run(&r);
        let o = outcome(&reply);
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            Some(Refusal::HostChanged),
            "{o:?}"
        );
        assert_eq!(o.package.as_deref(), Some("demo-svc"));
        assert!(r.trigger_runs().is_empty());
    }
}

// --- Review P329 ---

/// No daemon-reload and no live check ran (review P329-5).
fn no_reload_nor_live(r: &Root, what: &str) {
    let calls = r.calls("systemctl");
    assert!(
        !calls
            .iter()
            .any(|c| c.0.iter().any(|a| a == "daemon-reload")),
        "{what}: {calls:?}"
    );
    assert!(r.live_shown().is_empty(), "{what}: a live check ran");
}

/// Review P329-3: once the hook accepted, a checkpoint apt did not write
/// (its `Post-Invoke` skipped, or failing before ours as a host hook would)
/// is `host_changed`, terminal, whatever apt's exit; nothing more runs: no
/// configure, no trigger, no reload, no live check. A failed dpkg call with
/// a valid checkpoint stays apt's own failure.
#[test]
fn a_missing_checkpoint_is_terminal_and_a_failed_dpkg_is_not() {
    for flag in ["post-invoke.skip", "post-invoke.fail"] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put(&format!("stub/apt/{flag}"), "");
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (
                Refusal::HostChanged,
                Some(format!("/var/lib/update-desk/requests/{ID}.snapshot"))
            ),
            "{flag}"
        );
        assert!(outcome(&reply).changed && r.dpkg_ran(), "{flag}");
        assert!(r.trigger_runs().is_empty(), "{flag}");
        assert!(
            !r.calls("dpkg")
                .iter()
                .any(|c| c.0.iter().any(|a| a == "--configure")),
            "{flag}"
        );
        no_reload_nor_live(&r, flag);
        assert!(
            r.out_text(ID)
                .contains("apt left no readable checkpoint of dpkg's database"),
            "{flag}"
        );
    }
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put("stub/apt/install.exit", "100");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply).0, Refusal::AptFailed, "{reply:?}");
    assert!(outcome(&reply).changed);
    assert!(r.trigger_runs().is_empty());
}

/// Review P329-4: apt's frontend lock not held by the request's own apt
/// (a host that turned apt's locking off): the hook refuses
/// `lock_not_held` before dpkg runs, and the outcome is not changed.
#[test]
fn the_hook_refuses_without_apts_lock() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put("stub/apt/no-lock", "");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(refusal_of(&reply).0, Refusal::LockNotHeld, "{reply:?}");
    assert!(!outcome(&reply).changed && !r.dpkg_ran());
    no_reload_nor_live(&r, "no lock");
}

/// Review P329-5: an outside change under apt's lock that also makes the
/// transaction differ (another updater installed the planned candidate of
/// `demo-svc`): the vector's difference is the refusal (`host_changed`,
/// naming it), never masked by the transaction's; not changed.
#[test]
fn a_vector_difference_is_not_masked_by_the_transaction() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    r.put_db("stub/dpkg-all.raced", "demo-svc\t1:1.1-1\tii \n");
    r.put(
        "stub/apt/install.copy",
        "/stub/dpkg-all.raced /stub/dpkg-all\n",
    );
    let mut m = upgrade_msg(ID, &["demo-svc"], planned());
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[
        ("demo-svc", Some("1.0-1")),
        ("libdemo1", None),
    ]));
    let reply = r.apt_run(&m);
    let o = outcome(&reply);
    assert_eq!(
        o.refused.as_ref().map(|f| f.code),
        Some(Refusal::HostChanged),
        "{o:?}"
    );
    assert_eq!(o.package.as_deref(), Some("demo-svc"));
    assert!(!o.changed && !r.dpkg_ran());
    no_reload_nor_live(&r, "masked");
}

/// Review P329's evidence case, in the stub: another package manager takes
/// the frontend lock as apt releases it, changes a package and releases it
/// before the wrapper takes it back. The wrapper's lock then succeeds, the
/// comparison with apt's checkpoint finds the change (`host_changed`,
/// naming it), and nothing more runs.
#[test]
fn a_change_between_apts_exit_and_the_relock_is_found() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/outside",
        &TRIG_STEP.replace("demo-second\t1.0\tii ", "demo-second\t1.1\tii "),
    );
    r.put("stub/hold.copy", "/stub/db/outside /stub/dpkg-all\n");
    r.put("stub/apt/hold-after", "0");
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    assert_eq!(
        refusal_of(&reply),
        (Refusal::HostChanged, None),
        "{reply:?}"
    );
    assert_eq!(outcome(&reply).package.as_deref(), Some("demo-second"));
    assert!(
        r.p("stub/released").exists(),
        "the other released the lock first"
    );
    assert!(r.trigger_runs().is_empty());
    assert!(
        !r.calls("dpkg")
            .iter()
            .any(|c| c.0.iter().any(|a| a == "--configure"))
    );
    no_reload_nor_live(&r, "handoff");
    assert!(
        r.out_text(ID)
            .contains("dpkg's database changed between apt's checkpoint and the wrapper's lock")
    );
}

/// Review P329-6: a unit changes while the packages are compared (the
/// package state identical): under the lock, the units the walk judged are
/// read again, the change is found (`unit_view_stale`, the moved property
/// logged with its old and new value), and nothing is restarted. The
/// ruling's (b): the judgement is made again from the walk, which now
/// finds the unit's reboot action and refuses for it; the stale attempt is
/// recorded in `retries`.
#[test]
fn a_unit_change_during_the_package_comparison_is_walked_again() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    r.shows(
        "demo.service.changed",
        &service_block("demo.service").replace("FailureAction=none", "FailureAction=reboot"),
    );
    r.put(
        "stub/dpkg-all.copy",
        "/stub/show/demo.service.changed /stub/show/demo.service\n",
    );
    let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert!(o.valid(), "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::UnitRebootAction, "{o:?}");
    // Review P330-3: every refused attempt, the last one included.
    assert_eq!(
        o.retries,
        [
            Refused {
                code: Refusal::UnitViewStale,
                detail: None
            },
            Refused {
                code: Refusal::UnitRebootAction,
                detail: None
            }
        ]
    );
    assert!(!o.changed && !r.p("stub/service-changed").exists());
    let text = r.out_text(ID);
    assert!(
        text.contains("the view of demo.service changed since the walk (after the package comparison, under the lock)")
    );
    assert!(
        text.contains("demo.service FailureAction: \"none\" -> \"reboot\""),
        "{text}"
    );
    assert!(
        text.contains("judging the action again from the walk (attempt 2 of 4)"),
        "{text}"
    );
}

/// The ruling's (b): a view that moves once under the lock and moves back
/// (a login's session scope coming and going) is judged again from the
/// walk; the second judgement stands and the action is submitted, the
/// first attempt's refusal recorded. A view that keeps moving is refused
/// after four retries, nothing submitted, `unit_view_stale`.
#[test]
fn a_view_that_moved_once_is_judged_again_and_the_action_runs() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    let block = service_block("demo.service");
    r.shows(
        "demo.service.changed",
        &block.replace("\nAfter=\n", "\nAfter=session-5.scope\n"),
    );
    r.shows("demo.service.orig", &block);
    r.put("stub/show-next/unused.service", "");
    r.put(
        "stub/dpkg-all.copy",
        "/stub/show/demo.service.changed /stub/show/demo.service\n/stub/show/demo.service.orig /stub/show-next/demo.service\n",
    );
    let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert!(o.valid() && o.changed && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.retries,
        [Refused {
            code: Refusal::UnitViewStale,
            detail: None
        }]
    );
    assert!(r.p("stub/service-changed").exists());
    assert!(
        r.out_text(ID)
            .contains("demo.service After: +session-5.scope")
    );

    // Always moving: refused after the bound, nothing submitted.
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
    r.put("stub/show-churn", "demo.service");
    let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert!(o.valid(), "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::UnitViewStale, "{o:?}");
    assert_eq!(o.retries.len(), 4, "{o:?}");
    assert!(!o.changed && !r.p("stub/service-changed").exists());
}

/// Review P329-7: the unit action's client failed. With a job still on the
/// unit when the bound runs out: `service_job_unsettled`. With none: the
/// action's own failure (`service_failed`).
#[test]
fn a_failed_unit_action_waits_for_its_jobs() {
    for (jobs, code) in [
        (
            Some("7 demo.service restart running\n"),
            Refusal::ServiceJobUnsettled,
        ),
        (None, Refusal::ServiceFailed),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
        r.put("stub/service-fails", "");
        if let Some(j) = jobs {
            r.put("stub/jobs.after", j);
        }
        let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
        m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(refused_with(&o).0, code, "{jobs:?}: {o:?}");
        assert!(o.changed, "{jobs:?}");
    }
}

/// Review P329-9: an effect package that a later unpack's trigger left
/// triggers-pending at its candidate (`t`) is a legitimate state after the
/// package step; the trigger stage then checks and runs its trigger.
#[test]
fn an_effect_package_with_a_deferred_trigger_is_admitted() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db(
        "stub/db/step",
        &TRIG_STEP.replace(
            "demo-svc\t1:1.1-1\tii ",
            "demo-svc\t1:1.1-1\tit \tdemo-trigger\t",
        ),
    );
    r.put_db("stub/db/done", TRIG_DONE);
    let mut m = upgrade_msg(ID, &["demo-svc"], planned());
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[
        ("demo-svc", Some("1.0-1")),
        ("libdemo1", None),
    ]));
    let reply = r.apt_run(&m);
    let o = outcome(&reply);
    assert!(o.refused.is_none() && o.changed, "{o:?}");
    assert!(
        r.trigger_runs()
            .iter()
            .any(|t| t.contains(&"demo-svc".to_owned())),
        "{:?}",
        r.trigger_runs()
    );
}

/// Review P329-8: a restore with nothing to restore checks the whole
/// backed-up state under dpkg's frontend lock: as backed up, it passes;
/// another package of the vector changed, `host_changed`.
#[test]
fn a_restore_with_nothing_to_do_checks_under_the_lock() {
    for (lib, code) in [("2.0", None), ("2.1", Some(Refusal::HostChanged))] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        // The host already at the backed-up state.
        r.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
        r.installed("demo-lib", lib, &["/usr/lib/demo-lib.so"]);
        r.put_db(
            "stub/dpkg-all",
            &format!("{RESTORED_DB}demo-lib\t{lib}\tii \n"),
        );
        let mut m = restore_msg(ID, &digest);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(Vec::new());
        act.vector = Some(p328_vector(&[
            ("demo-lib", Some("2.0")),
            ("demo-new", None),
            ("demo-svc", Some("1.0-1")),
        ]));
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(o.refused.as_ref().map(|f| f.code), code, "{lib}: {o:?}");
        assert!(!o.changed && !r.dpkg_ran(), "{lib}");
        // Review P330-4: a signed empty set goes straight to the check
        // under the lock, before any planning, whatever the host holds.
        assert!(
            r.out_text(ID)
                .contains("checking the backed-up state under dpkg's frontend lock"),
            "{lib}"
        );
    }
}

// --- Review P330 ---

/// Review P330-4: a restore signed with an empty set branches before any
/// planning: whether the host is as backed up or another package of the
/// vector moved, and with the unit's view stale, the check runs under the
/// lock and nothing reloads systemd or plans.
#[test]
fn an_empty_signed_restore_never_plans_or_reloads() {
    for (lib, code) in [("2.0", None), ("2.1", Some(Refusal::HostChanged))] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.installed("demo-svc", "1.0-1", &[UNIT, "/usr/bin/demo"]);
        r.installed("demo-lib", lib, &["/usr/lib/demo-lib.so"]);
        r.put_db(
            "stub/dpkg-all",
            &format!("{RESTORED_DB}demo-lib\t{lib}\tii \n"),
        );
        r.shows(
            "demo-svc.service",
            &service_block("demo-svc.service")
                .replace("NeedDaemonReload=no", "NeedDaemonReload=yes"),
        );
        let mut m = restore_msg(ID, &digest);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(Vec::new());
        act.vector = Some(p328_vector(&[
            ("demo-lib", Some("2.0")),
            ("demo-new", None),
            ("demo-svc", Some("1.0-1")),
        ]));
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(o.refused.as_ref().map(|f| f.code), code, "{lib}: {o:?}");
        assert!(!o.changed && !r.dpkg_ran(), "{lib}");
        no_reload_nor_live(&r, lib);
        assert!(
            !r.calls("apt-get")
                .iter()
                .any(|c| c.0.iter().any(|a| a == "-s")),
            "{lib}: planned"
        );
    }
}

/// Review P330-5: the acceptance marker unreadable after the hook
/// accepted: `acceptance_unknown`, terminal; the outcome stays *changed*,
/// and no live check or reload follows (the hook's own refusal, apart, is
/// `a_vector_difference_is_not_masked_by_the_transaction`'s).
#[test]
fn an_unreadable_acceptance_marker_is_terminal_uncertainty() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put_db("stub/db/step", TRIG_STEP);
    r.put_db("stub/db/done", TRIG_DONE);
    r.put("hook/acceptance-unavailable", "");
    let mut m = upgrade_msg(ID, &["demo-svc"], planned());
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[
        ("demo-svc", Some("1.0-1")),
        ("libdemo1", None),
    ]));
    let reply = r.apt_run(&m);
    let o = outcome(&reply).clone();
    assert_eq!(refused_with(&o).0, Refusal::AcceptanceUnknown, "{o:?}");
    assert!(o.changed && o.valid(), "{o:?}");
    assert!(r.dpkg_ran(), "the package step ran");
    no_reload_nor_live(&r, "acceptance unknown");
    assert!(r.trigger_runs().is_empty());
}

/// Review P330-7: a covered package dpkg records as absent, but with
/// pending triggers, is not settled absence: a guarded unit action with it
/// in its vector is `host_changed`, nothing restarted.
#[test]
fn an_absent_package_with_trigger_lists_is_not_settled() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put_db(
        "stub/dpkg-all",
        "demo-svc\t1.0-1\tii \ndemo-gone\t\tun \tdemo-trigger\t\n",
    );
    let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
    m.act.as_mut().unwrap().vector = Some(p328_vector(&[
        ("demo-gone", None),
        ("demo-svc", Some("1.0-1")),
    ]));
    let o = outcome(&r.apt_run(&m)).clone();
    assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
    assert_eq!(o.package.as_deref(), Some("demo-gone"));
    assert!(!o.changed && !r.p("stub/service-changed").exists());
}

/// Review P330-2: a unit named by an alias whose canonical unit's job is
/// still running when the action's client fails: the wait watches the
/// canonical `Id` and every name, so it is `service_job_unsettled`, not
/// the client's failure. A job list that cannot be read whole during the
/// wait is unsettled too.
#[test]
fn a_job_under_the_canonical_name_of_an_alias_is_waited_for() {
    for (jobs, code) in [
        (
            "7 demo.service restart running\n",
            Refusal::ServiceJobUnsettled,
        ),
        ("garbage row\n", Refusal::ServiceJobUnsettled),
        ("", Refusal::ServiceFailed),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo-alias.service",
            &service_block("demo.service").replace(
                "Names=demo.service",
                "Names=demo.service demo-alias.service",
            ),
        );
        r.shows(
            "demo.service",
            &service_block("demo.service").replace(
                "Names=demo.service",
                "Names=demo.service demo-alias.service",
            ),
        );
        r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
        r.put("stub/service-fails", "");
        r.put("stub/jobs.after", jobs);
        let mut m = act_msg(ID, "service", &["restart", "demo-alias.service"]);
        m.act.as_mut().unwrap().vector = Some(p328_vector(&[("demo-svc", Some("1.0-1"))]));
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(refused_with(&o).0, code, "{jobs:?}: {o:?}");
        assert!(o.changed, "{jobs:?}");
    }
}

/// Review P330-2: a unit's status names the manager's job on it, which a
/// recovery waits for.
#[test]
fn a_status_read_names_the_units_job() {
    let r = root_or_skip!();
    r.service_fixture();
    r.shows(
        "demo.service",
        &service_block("demo.service").replace("Job=\n", "Job=42\n"),
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.valid() && o.refused.is_none(), "{o:?}");
    assert_eq!(o.service.unwrap().job.as_deref(), Some("42"));
}

/// Review P330's ruling on (c): a later-sorting unit of the walk whose
/// ordering list is only reordered between the walk and the re-read
/// passes, first time; one whose member moved from `After` to `Before` is
/// a moved view (`unit_view_stale`), judged again.
#[test]
fn a_reorder_passes_and_a_direction_change_refuses_on_a_late_unit() {
    let late = |after: &str, before: &str| {
        service_block("zz-late.service")
            .replace("\nAfter=\n", &format!("\nAfter={after}\n"))
            .replace("\nBefore=\n", &format!("\nBefore={before}\n"))
    };
    for (next, stale) in [
        (late("other.service demo.service", ""), false),
        (late("demo.service", "other.service"), true),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace("Wants=\n", "Wants=zz-late.service\n"),
        );
        r.shows("other.service", &service_block("other.service"));
        r.shows("zz-late.service", &late("demo.service other.service", ""));
        r.put("stub/show-next/zz-late.service", &next);
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert!(o.valid(), "{o:?}");
        assert_eq!(
            o.retries.first().map(|f| f.code),
            stale.then_some(Refusal::UnitViewStale),
            "{stale}: {o:?}"
        );
        if !stale {
            assert!(o.refused.is_none() && o.changed, "{o:?}");
        }
    }
}

/// Review P330-3: the judgement's deadline leaves the request room for
/// the action and its job wait; a request with too little left judges
/// nothing new and submits nothing: `unit_query_failed`, the attempt
/// recorded. With room, the action runs.
#[test]
fn a_judgement_without_room_left_submits_nothing() {
    // The room kept: the action (300 s), the job wait (2 s under test)
    // and the margin (30 s), out of the request's 900 s.
    for (elapsed, runs) in [("600", false), ("100", true)] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put("hook/request-elapsed", elapsed);
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert!(o.valid(), "{o:?}");
        assert_eq!(o.refused.is_none(), runs, "{elapsed}: {o:?}");
        assert_eq!(r.p("stub/service-changed").exists(), runs, "{elapsed}");
        if !runs {
            assert_eq!(refused_with(&o).0, Refusal::UnitQueryFailed);
            assert_eq!(
                o.retries,
                [Refused {
                    code: Refusal::UnitQueryFailed,
                    detail: None
                }]
            );
            assert!(r.out_text(ID).contains("the judgement's time ran out"));
        }
    }
}

// --- Review P331 ---

/// Review P331-1: a restart pulls in a helper it wants, with no ordering
/// between them. The wrapper records the walked units (each canonical
/// `Id`) before it submits; and when the action succeeds while the helper's
/// job runs on, it waits for that job too: still there at the bound, the
/// outcome is `service_job_unsettled`. With no job left, the action stands.
#[test]
fn a_successful_action_waits_for_a_helpers_job() {
    for (jobs, code) in [
        (
            "7 demo-helper.service start running\n",
            Some(Refusal::ServiceJobUnsettled),
        ),
        ("", None),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.shows(
            "demo.service",
            &service_block("demo.service").replace("Wants=\n", "Wants=demo-helper.service\n"),
        );
        r.shows("demo-helper.service", &service_block("demo-helper.service"));
        r.put("stub/jobs.after", jobs);
        let o = r.d2b(ID, "service", &["restart", "demo.service"]);
        assert!(o.valid(), "{o:?}");
        assert_eq!(o.refused.as_ref().map(|f| f.code), code, "{jobs:?}: {o:?}");
        assert!(o.changed && r.p("stub/service-changed").exists());
        assert_eq!(
            o.job_units,
            ["demo-helper.service".to_owned(), "demo.service".to_owned()]
        );
    }
}

/// Review P331-1: a unit's status reports every unit the manager has a
/// job on, read from the whole job list.
#[test]
fn a_status_read_names_every_unit_with_a_job() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put(
        "stub/jobs",
        "7 demo-helper.service start running\n9 other.target start waiting\n",
    );
    let o = r.d2b(ID, "service", &["status", "demo.service"]);
    assert!(o.valid() && o.refused.is_none(), "{o:?}");
    assert_eq!(
        o.service.unwrap().active_jobs,
        Some(vec![
            "demo-helper.service".to_owned(),
            "other.target".to_owned()
        ])
    );
}

/// Review P331-5: the deadline is checked again after the durable write,
/// right before the action is spawned. A write that stalls past it: nothing
/// is submitted, the outcome unchanged, `unit_query_failed` recorded.
#[test]
fn a_stalled_write_past_the_deadline_submits_nothing() {
    let r = root_or_skip!();
    r.service_fixture();
    // 900 s less 332 kept for the action, its job wait and the margin,
    // less 565 elapsed: 3 s left for the judgement and the write.
    r.put("hook/request-elapsed", "565");
    r.put("hook/stall-after-outcome", "5");
    let o = r.d2b(ID, "service", &["restart", "demo.service"]);
    assert!(o.valid(), "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::UnitQueryFailed, "{o:?}");
    assert!(!o.changed && !r.p("stub/service-changed").exists(), "{o:?}");
    assert!(r.out_text(ID).contains("the judgement's time ran out"));
}

// --- Review P333 ---

/// Review P333-2: a guarded upgrade whose unit check finds the view stale
/// reloads systemd only under dpkg's frontend lock, right after the whole
/// vector holds again under it. Another package manager moves a covered
/// package after the signed simulation (while apt downloads): the locked
/// comparison finds it, `host_changed`, and the manager is never reloaded.
/// With nothing moved, the one reload runs and the upgrade goes on.
#[test]
fn a_guarded_upgrade_reloads_only_after_a_locked_comparison() {
    let wants = "[Unit]\nWants=demo-dep.service\n[Service]\nExecStart=/usr/bin/demo\n";
    let stale = block("demo-dep.service", &[("NeedDaemonReload", "yes")]);
    let reloads = |r: &Root| {
        r.calls("systemctl")
            .iter()
            .filter(|c| c.0 == ["daemon-reload"])
            .count()
    };
    for drift in [true, false] {
        let r = root_or_skip!();
        r.apt_fixture(wants);
        r.shows("demo-dep.service", &stale);
        r.put(
            "stub/reload/demo-dep.service",
            &block("demo-dep.service", &[]),
        );
        r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
        if drift {
            r.put_db("stub/db/moved", "demo-svc\t1.0-2\tii \n");
            // Beside the archives apt fetches, the moved database.
            let fetched =
                std::fs::read_to_string(r.p("stub/apt/download.copy")).unwrap_or_default();
            r.put(
                "stub/apt/download.copy",
                &format!("{fetched}/stub/db/moved /stub/dpkg-all\n"),
            );
        }
        let mut m = upgrade_msg(ID, &["demo-svc"], planned());
        m.act.as_mut().unwrap().vector = Some(p328_vector(&[
            ("demo-svc", Some("1.0-1")),
            ("libdemo1", None),
        ]));
        let reply = r.apt_run(&m);
        let o = outcome(&reply).clone();
        if drift {
            assert_eq!(refusal_of(&reply), (Refusal::HostChanged, None), "{o:?}");
            assert_eq!(o.package.as_deref(), Some("demo-svc"));
            assert_eq!(reloads(&r), 0, "the manager was reloaded");
            assert!(!r.dpkg_ran());
            assert!(
                r.out_text(ID).contains("no reload, nothing installed"),
                "{}",
                r.out_text(ID)
            );
        } else {
            assert!(o.refused.is_none() && o.changed, "{o:?}");
            assert_eq!(reloads(&r), 1);
        }
    }
}

/// Review P333-3: the submission checks the judgement's own deadline (its
/// retry window) again after the durable write, not only the request's
/// reserve. The window runs out during a stalled write while the request
/// still has room for the action: nothing is submitted.
#[test]
fn a_write_past_the_retry_window_submits_nothing() {
    let r = root_or_skip!();
    r.service_fixture();
    r.put("hook/retry-window", "2");
    r.put("hook/stall-after-outcome", "4");
    let o = r.d2b(ID, "service", &["restart", "demo.service"]);
    assert!(o.valid(), "{o:?}");
    assert_eq!(refused_with(&o).0, Refusal::UnitQueryFailed, "{o:?}");
    assert!(!o.changed && !r.p("stub/service-changed").exists(), "{o:?}");
    assert!(r.out_text(ID).contains("the judgement's time ran out"));
}

// --- Review P335 ---

fn daemon_reloads(r: &Root) -> usize {
    r.calls("systemctl")
        .iter()
        .filter(|c| c.0 == ["daemon-reload"])
        .count()
}

/// The trigger fixture's comparison vector: every package on disk before
/// the upgrade, and the library it brings, absent.
fn trigger_vector() -> ud_root_proto::message::Vector {
    p328_vector(&[
        ("demo-consumer", Some("2.0-1")),
        ("demo-second", Some("1.0")),
        ("demo-svc", Some("1.0-1")),
        ("libdemo1", None),
    ])
}

/// Review P335 (P333-2, path 1): an await-interest package outside the
/// plan, judged right before the package step, whose unit wants a unit
/// outside the transaction with a stale view: its reload runs only under dpkg's frontend lock, right after the
/// whole vector holds under it. Another package manager moves a covered
/// package after the planning (as the recipient's files are read): the
/// locked comparison finds it, `host_changed`, and the manager is never
/// reloaded. With nothing moved, the one reload runs and the step goes on.
/// Both callers: the guarded upgrade, and the non-empty restore after its
/// planning lock is released.
#[test]
fn an_await_recipients_reload_runs_only_after_a_locked_comparison() {
    let wants = "[Unit]\nWants=demo-dep.service\n[Service]\nExecStart=/usr/bin/demo\n";
    let stale_dep = |r: &Root| {
        r.shows(
            "demo-dep.service",
            &block("demo-dep.service", &[("NeedDaemonReload", "yes")]),
        );
        r.put(
            "stub/reload/demo-dep.service",
            &block("demo-dep.service", &[]),
        );
    };
    for drift in [true, false] {
        let r = root_or_skip!();
        r.await_fixture(wants, "Depends");
        stale_dep(&r);
        if drift {
            r.put_db(
                "stub/db/moved",
                &TRIG_BEFORE.replace("demo-second\t1.0\tii ", "demo-second\t1.1\tii "),
            );
            r.put(
                "stub/other/demo-consumer",
                "/stub/db/moved /stub/dpkg-all\n",
            );
        }
        let mut m = upgrade_msg(ID, &["demo-svc"], planned());
        m.act.as_mut().unwrap().vector = Some(trigger_vector());
        let reply = r.apt_run(&m);
        let o = outcome(&reply).clone();
        if drift {
            assert_eq!(refusal_of(&reply), (Refusal::HostChanged, None), "{o:?}");
            assert_eq!(o.package.as_deref(), Some("demo-second"));
            assert_eq!(daemon_reloads(&r), 0, "the manager was reloaded");
            assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
            assert!(
                r.out_text(ID).contains("no reload, nothing changed"),
                "{}",
                r.out_text(ID)
            );
        } else {
            assert!(o.refused.is_none() && o.changed, "{o:?}");
            assert_eq!(daemon_reloads(&r), 1);
        }
    }
    // The restore.
    for drift in [true, false] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.put(CONSUMER_UNIT, wants);
        r.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT]);
        r.interest("demo-trigger", "demo-consumer\n");
        let with_consumer = |db: &str| format!("demo-consumer\t2.0-1\tii \n{db}");
        r.put_db("stub/dpkg-all", &with_consumer(RUN_DB));
        r.put_db("stub/db/restored", &with_consumer(RESTORED_DB));
        stale_dep(&r);
        if drift {
            r.put_db(
                "stub/db/moved",
                &with_consumer(&RUN_DB.replace("demo-new\t1.0\tii ", "demo-new\t1.1\tii ")),
            );
            r.put(
                "stub/other/demo-consumer",
                "/stub/db/moved /stub/dpkg-all\n",
            );
        }
        let mut m = restore_msg(ID, &digest);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(restore_set());
        act.vector = Some(p328_vector(&[
            ("demo-consumer", Some("2.0-1")),
            ("demo-new", Some("1.0")),
            ("demo-svc", Some("1:1.1-1")),
        ]));
        let o = outcome(&r.apt_run(&m)).clone();
        if drift {
            assert_eq!(refused_with(&o), (Refusal::HostChanged, None), "{o:?}");
            assert_eq!(o.package.as_deref(), Some("demo-new"));
            assert_eq!(daemon_reloads(&r), 0, "the manager was reloaded");
            assert!(!o.changed && !r.dpkg_ran(), "{o:?}");
        } else {
            assert!(o.refused.is_none() && o.changed, "{o:?}");
            assert_eq!(daemon_reloads(&r), 1);
        }
    }
}

/// Review P335 (P333-2, path 2): the hook accepted, then a configure-stage
/// script (the trigger run) failed, and a judged unit's view is stale by
/// the live check (another manager changed its definition after the step).
/// The guarded request's live check is only read: no reload, the step's
/// own refusal (`apt_failed`) reported, no parser mismatch. The same
/// request with nothing stale passes its live check as before.
#[test]
fn a_failed_step_never_reloads_for_its_live_check() {
    let unit = "demo-svc.service";
    for stale in [true, false] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put("stub/dpkg-trigger.exit", "1");
        if stale {
            r.put(
                "stub/show-moved",
                &block(unit, &[("NeedDaemonReload", "yes")]),
            );
            r.put(&format!("stub/reload/{unit}"), &block(unit, &[]));
            r.put(
                "stub/dpkg-trigger.1.copy",
                "/stub/db/done /stub/dpkg-all\n/stub/show-moved /stub/show/demo-svc.service\n",
            );
        }
        let mut m = upgrade_msg(ID, &["demo-svc"], planned());
        m.act.as_mut().unwrap().vector = Some(trigger_vector());
        let reply = r.apt_run(&m);
        let o = outcome(&reply).clone();
        assert_eq!(refusal_of(&reply), (Refusal::AptFailed, None), "{o:?}");
        assert!(o.changed && !o.parser_mismatch, "{o:?}");
        assert_eq!(daemon_reloads(&r), 0, "the manager was reloaded");
        assert!(
            r.live_shown().iter().any(|u| u == unit),
            "the live read ran"
        );
        assert_eq!(
            r.out_text(ID).contains("no reload, as the host's state"),
            stale,
            "{}",
            r.out_text(ID)
        );
    }
}

/// Review P335 (new finding 1): another package manager starts waiting for
/// dpkg's frontend lock during the trigger stage. The lock the configure
/// and trigger stage and the post-check ran under is kept through the live
/// check, so it gets the lock only once the request has ended: the upgrade
/// is complete and unrefused (no `apt_locked` after the change). What it
/// then installs (another version) lands after the request.
#[test]
fn the_post_checks_lock_is_kept_through_the_live_check() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    r.put("stub/trigger-hold", "0");
    r.put("stub/hold.spin", "");
    r.put_db(
        "stub/db/outside",
        &TRIG_DONE.replace("demo-svc\t1:1.1-1\tii ", "demo-svc\t1:1.2-1\tii "),
    );
    r.put("stub/hold.copy", "/stub/db/outside /stub/dpkg-all\n");
    let mut m = upgrade_msg(ID, &["demo-svc"], planned());
    m.act.as_mut().unwrap().vector = Some(trigger_vector());
    let reply = r.apt_run(&m);
    let o = outcome(&reply).clone();
    assert!(o.refused.is_none() && o.changed && o.complete, "{o:?}");
    assert!(r.out_text(ID).contains("installed; the live check passed"));
    assert!(r.p("stub/trigger-hold.done").exists());
    wait_for(
        "the other package manager to take and release the lock",
        || r.p("stub/released").exists(),
    );
    assert!(
        std::fs::read_to_string(r.p("stub/dpkg-all"))
            .unwrap()
            .contains("demo-svc\t1:1.2-1\tii "),
        "the other's change, after the request"
    );
}

#[test]
fn apt_upgrade_system_is_the_guarded_upgrade() {
    let wants = "[Unit]\nWants=demo-dep.service\n[Service]\nExecStart=/usr/bin/demo\n";
    let stale = block("demo-dep.service", &[("NeedDaemonReload", "yes")]);
    for drift in [false, true] {
        let r = root_or_skip!();
        r.apt_fixture(wants);
        r.shows("demo-dep.service", &stale);
        r.put(
            "stub/reload/demo-dep.service",
            &block("demo-dep.service", &[]),
        );
        r.put_db("stub/dpkg-all", "demo-svc\t1.0-1\tii \n");
        if drift {
            r.put_db("stub/db/moved", "demo-svc\t1.0-2\tii \n");
            let fetched =
                std::fs::read_to_string(r.p("stub/apt/download.copy")).unwrap_or_default();
            r.put(
                "stub/apt/download.copy",
                &format!("{fetched}/stub/db/moved /stub/dpkg-all\n"),
            );
        }
        let mut m = act_msg(ID, "apt-upgrade-system", &["demo-svc"]);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(planned());
        act.vector = Some(p328_vector(&[
            ("demo-svc", Some("1.0-1")),
            ("libdemo1", None),
        ]));
        let reply = r.apt_run(&m);
        let o = outcome(&reply).clone();
        assert_eq!(o.verb, "apt-upgrade-system");
        if drift {
            assert_eq!(refusal_of(&reply), (Refusal::HostChanged, None), "{o:?}");
            assert_eq!(daemon_reloads(&r), 0, "the manager was reloaded");
            assert!(!r.dpkg_ran());
        } else {
            assert!(o.refused.is_none() && o.changed && o.complete, "{o:?}");
            assert!(r.dpkg_ran());
        }
    }
}

#[test]
fn apt_plan_system_diagnoses_what_it_holds_back() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.apt(
        "simulate",
        "",
        "E: Unable to correct problems, you have held broken packages.\n",
        100,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan-system", &["demo-svc"]));
    assert_eq!(reply.state, State::Ended);
    let o = outcome(&reply).clone();
    assert!(o.valid(), "{o:?}");
    assert_eq!(refusal_of(&reply).0, Refusal::SystemNeedsDecision, "{o:?}");
    assert_eq!(
        o.blocked,
        Some(ud_root_proto::Blocked {
            remove: Vec::new(),
            held_back: vec!["demo-svc".into()],
        })
    );
    let calls = r.calls("apt-get");
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|c| c.1 == apt_env()), "{calls:?}");
    assert!(!o.changed && !r.installed_anything() && !r.dpkg_ran());
    assert!(
        !r.apt_calls()
            .iter()
            .any(|c| c.iter().any(|a| a == "--download-only")),
        "{:?}",
        r.apt_calls()
    );
}

#[test]
fn apt_plan_system_of_a_selection_is_its_plan() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    let reply = r.apt_run(&act_msg(ID, "apt-plan-system", &["demo-svc"]));
    let o = outcome(&reply).clone();
    assert!(o.valid() && o.refused.is_none(), "{o:?}");
    assert_eq!(o.verb, "apt-plan-system");
    assert_eq!(o.effect_set, Some(planned()));
    assert_eq!(
        o.origins
            .as_ref()
            .map(|v| v.iter().map(|x| x.package.clone()).collect::<Vec<_>>()),
        Some(vec!["demo-svc".to_owned()])
    );
    assert!(o.blocked.is_none() && !o.changed);
}

#[test]
fn apt_plan_system_keeps_a_failed_plan_failed() {
    let r = root_or_skip!();
    r.apt_fixture(SAFE);
    r.apt(
        "simulate",
        "",
        "E: The package lists or status file could not be parsed or opened.\n",
        100,
    );
    let reply = r.apt_run(&act_msg(ID, "apt-plan-system", &["demo-svc"]));
    let o = outcome(&reply).clone();
    assert!(o.valid(), "{o:?}");
    assert_eq!(refusal_of(&reply).0, Refusal::AptFailed, "{o:?}");
    assert!(o.blocked.is_none(), "{o:?}");
}

#[test]
fn a_foreign_architectures_instance_leaves_no_vector() {
    for (binary, multiarch) in [("libfoo:i386", true), ("libfoo:amd64", false)] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put_db(
            "stub/dpkg-all",
            &format!("libfoo\t1.0\tii \t\t\t\t{binary}\n"),
        );
        let reply = r.apt_run(&act_msg(ID, "apt-plan-system", &[]));
        let o = outcome(&reply).clone();
        assert!(o.valid(), "{o:?}");
        assert_eq!(
            refusal_of(&reply).0 == Refusal::SystemVectorMultiarch,
            multiarch,
            "{binary}: {o:?}"
        );
    }
}

const REAL_DPKG: [&str; 5] = [
    "dpkg",
    "dpkg-query",
    "dpkg-deb",
    "dpkg-trigger",
    "dpkg-split",
];

macro_rules! real_dpkg_or_skip {
    () => {{
        let r = root_or_skip!();
        for p in REAL_DPKG {
            let p = format!("/usr/bin/{p}");
            if !Path::new(&p).exists() {
                skip::or_fail(skip::DPKG, "the whole test", &format!("{p} is missing"));
                return;
            }
        }
        r.use_real_dpkg();
        r
    }};
}

struct RealDeb<'a> {
    name: &'a str,
    version: &'a str,
    arch: &'a str,
    triggers: &'a str,
    files: &'a [&'a str],
    postinst: &'a str,
}

const REAL_DB: &str =
    "${Package} ${Version} ${db:Status-Abbrev}[${Triggers-Pending}][${Triggers-Awaited}]\\n";
const REAL_TRIGGERED: &str =
    "#!/bin/sh\nset -e\nif [ \"$1\" = triggered ]; then dpkg-trigger demo-cascade; fi\n";
const REAL_SIM: &str = "Inst demo-a [1.0] (1.1 Demo:13/stable [all])\nInst demo-b [1.0] (1.1 Demo:13/stable [all])\nConf demo-a (1.1 Demo:13/stable [all])\nConf demo-b (1.1 Demo:13/stable [all])\n";
const REAL_HOOK: &str = "demo-a 1.0 all none < 1.1 all none /var/cache/apt/archives/demo-a_1.1_all.deb\ndemo-b 1.0 all none < 1.1 all none /var/cache/apt/archives/demo-b_1.1_all.deb\ndemo-a 1.0 all none < 1.1 all none **CONFIGURE**\ndemo-b 1.0 all none < 1.1 all none **CONFIGURE**\n";

impl Root {
    fn install_program(&self, from: &str, inside: &str) {
        let put = |from: &str, inside: &str| {
            let to = self.p(inside);
            self.dirs_for(&to);
            let _ = std::fs::remove_file(&to);
            std::fs::copy(from, &to).unwrap();
            set_mode(&to, 0o755);
        };
        put(from, inside);
        let out = Command::new("ldd").arg(from).output().unwrap();
        for lib in String::from_utf8_lossy(&out.stdout).split_whitespace() {
            if lib.starts_with('/') && !self.p(lib).exists() {
                put(lib, lib);
            }
        }
    }

    fn use_real_dpkg(&self) {
        std::os::unix::fs::symlink("usr/bin", self.p("/bin")).unwrap();
        for d in [
            "var/lib/dpkg/info",
            "var/lib/dpkg/updates",
            "var/log",
            "tmp",
            "stub/pool",
        ] {
            self.dirs_for(&self.p(&format!("{d}/x")));
        }
        self.put("var/lib/dpkg/status", "");
        for p in REAL_DPKG {
            self.install_program(&format!("/usr/bin/{p}"), &format!("/usr/bin/{p}"));
        }
        for p in ["tar", "rm", "diff", "cat", "sh"] {
            self.install_program(&format!("/usr/bin/{p}"), &format!("/usr/bin/{p}"));
        }
        for p in ["ldconfig", "start-stop-daemon"] {
            self.install_program("/usr/bin/true", &format!("/usr/sbin/{p}"));
        }
    }

    fn real_deb(&self, inside: &str, d: &RealDeb<'_>) {
        let src = self.p(&format!("stub/src/{}-{}-{}", d.name, d.version, d.arch));
        let file = |rel: &str, text: &str, mode: u32| {
            let p = src.join(rel);
            self.dirs_for(&p);
            std::fs::write(&p, text).unwrap();
            set_mode(&p, mode);
        };
        file(
            "DEBIAN/control",
            &format!(
                "Package: {}\nVersion: {}\nArchitecture: {}\nMaintainer: Demo <demo@example.invalid>\nDescription: demo\n",
                d.name, d.version, d.arch
            ),
            0o644,
        );
        if !d.triggers.is_empty() {
            file("DEBIAN/triggers", d.triggers, 0o644);
        }
        if !d.postinst.is_empty() {
            file("DEBIAN/postinst", d.postinst, 0o755);
        }
        for f in d.files {
            file(f.trim_start_matches('/'), d.version, 0o644);
        }
        let to = self.p(inside);
        self.dirs_for(&to);
        let out = Command::new("/usr/bin/dpkg-deb")
            .args(["--root-owner-group", "-b"])
            .args([&src, &to])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        set_mode(&to, 0o644);
    }

    fn real(&self, argv: &[&str]) -> String {
        let out = self
            .command(argv, &[("PATH", "/usr/sbin:/usr/bin"), ("LC_ALL", "C")])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{argv:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn real_db(&self) -> Vec<String> {
        self.real(&["/usr/bin/dpkg-query", "-W", "-f", REAL_DB])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn real_fixture(&self) {
        let deb = |name: &str, version: &str, triggers: &str, files: &[&str], postinst: &str| {
            let inside = format!("/stub/pool/{name}_{version}_all.deb");
            self.real_deb(
                &inside,
                &RealDeb {
                    name,
                    version,
                    arch: "all",
                    triggers,
                    files,
                    postinst,
                },
            );
            inside
        };
        let ok = "#!/bin/sh\nexit 0\n";
        let first = [
            deb(
                "demo-man",
                "1.0",
                "interest-noawait /usr/share/man\n",
                &["/usr/share/demo/man"],
                REAL_TRIGGERED,
            ),
            deb(
                "demo-ld",
                "1.0",
                "interest demo-ldconfig\ninterest demo-explicit\n",
                &["/usr/share/demo/ld"],
                ok,
            ),
            deb(
                "demo-second",
                "1.0",
                "interest-noawait demo-cascade\n",
                &["/usr/share/demo/second"],
                ok,
            ),
            deb("demo-out", "1.0", "", &["/usr/share/demo/out"], ""),
            deb("demo-a", "1.0", "", &["/usr/share/demo/a"], ""),
            deb("demo-b", "1.0", "", &["/usr/share/demo/b"], ""),
        ];
        let a = deb(
            "demo-a",
            "1.1",
            "activate demo-ldconfig\n",
            &["/usr/share/demo/a", "/usr/share/man/man1/demo-a.1"],
            "",
        );
        let b = deb(
            "demo-b",
            "1.1",
            "activate demo-explicit\nactivate demo-ldconfig\n",
            &["/usr/share/demo/b", "/usr/share/man/man1/demo-b.1"],
            "#!/bin/sh\nset -e\ndpkg-trigger --by-package=demo-out --await demo-explicit\n",
        );
        let mut argv = vec!["/usr/bin/dpkg", "-i"];
        argv.extend(first.iter().map(String::as_str));
        self.real(&argv);
        assert!(self.real_db().iter().all(|l| l.ends_with("ii [][]")));
        for p in ["demo-a", "demo-b"] {
            let name = format!("{p}_1.0_all.deb");
            std::fs::copy(
                self.p(&format!("/stub/pool/{name}")),
                self.p(&format!("{ARCHIVES}/{name}")),
            )
            .unwrap();
            set_mode(&self.p(&format!("{ARCHIVES}/{name}")), 0o644);
        }
        self.apt("simulate", REAL_SIM, "", 0);
        let to = |p: &str| format!("{ARCHIVES}/{p}_1.1_all.deb");
        self.copies(&[(&a, &to("demo-a")), (&b, &to("demo-b"))]);
        self.hook_in(REAL_HOOK);
        self.real_unpack(&[&to("demo-a"), &to("demo-b")]);
    }

    fn real_unpack(&self, debs: &[&str]) {
        self.put(
            "stub/apt/real-dpkg",
            &format!(
                "--no-triggers\n--force-confdef\n--force-confold\n--auto-deconfigure\n--unpack\n{}\n",
                debs.join("\n")
            ),
        );
    }

    fn real_vector(&self) -> ud_root_proto::message::Vector {
        let rows = self.real_db();
        let rows: Vec<(String, String)> = rows
            .iter()
            .map(|l| {
                let mut w = l.split(' ');
                (w.next().unwrap().to_owned(), w.next().unwrap().to_owned())
            })
            .collect();
        ud_root_proto::message::Vector::covered(
            rows.into_iter()
                .map(|(package, version)| ud_root_proto::message::Expected {
                    package,
                    version: Some(version),
                    architecture: None,
                })
                .collect(),
        )
    }
}

fn real_effects() -> Vec<Effect> {
    effects(&[
        ("demo-a", Some("1.0"), Some("1.1")),
        ("demo-b", Some("1.0"), Some("1.1")),
    ])
}

fn real_upgrade(r: &Root, id: &str) -> Message {
    let mut m = upgrade_msg(id, &["demo-a", "demo-b"], real_effects());
    m.act.as_mut().unwrap().vector = Some(r.real_vector());
    m
}

const REAL_DONE: [&str; 6] = [
    "demo-a 1.1 ii [][]",
    "demo-b 1.1 ii [][]",
    "demo-ld 1.0 ii [][]",
    "demo-man 1.0 ii [][]",
    "demo-out 1.0 ii [][]",
    "demo-second 1.0 ii [][]",
];

#[test]
fn real_dpkg_an_upgrade_that_leaves_triggers_pending_and_awaited_finishes() {
    let r = real_dpkg_or_skip!();
    r.real_fixture();
    let reply = r.apt_run(&real_upgrade(&r, ID));
    let o = outcome(&reply);
    let text = r.out_text(ID);
    assert!(
        o.changed && o.complete && o.refused.is_none(),
        "{o:?}\n{text}"
    );
    assert!(
        text.contains("recorded dpkg's database under apt's lock"),
        "{text}"
    );
    assert!(
        text.contains("processing triggers, round 1: demo-ld demo-man")
            && text.contains("processing triggers, round 2: demo-second"),
        "{text}"
    );
    assert_eq!(r.real_db(), REAL_DONE);
}

#[test]
fn real_dpkg_a_package_left_pending_or_awaiting_before_the_run_refuses_it() {
    for (args, left) in [
        (
            &["--triggers-only", "demo-ld"][..],
            "demo-man 1.0 it [ /usr/share/man][]",
        ),
        (
            &["--triggers-only", "demo-man"][..],
            "demo-ld 1.0 it [ demo-explicit demo-ldconfig][]",
        ),
    ] {
        let r = real_dpkg_or_skip!();
        r.real_fixture();
        r.real(&[
            "/usr/bin/dpkg",
            "--no-triggers",
            "-i",
            "/stub/pool/demo-a_1.1_all.deb",
            "/stub/pool/demo-b_1.1_all.deb",
        ]);
        let mut argv = vec!["/usr/bin/dpkg", "--no-triggers"];
        argv.extend(args);
        r.real(&argv);
        let before = r.real_db();
        let items = |l: &str| {
            let mut v: Vec<char> = l.chars().collect();
            v.sort_unstable();
            v
        };
        assert!(before.iter().any(|l| items(l) == items(left)), "{before:?}");
        let mut m = upgrade_msg(ID, &["demo-a", "demo-b"], real_effects());
        m.act.as_mut().unwrap().vector = None;
        let reply = r.apt_run(&m);
        assert_eq!(refusal_of(&reply).0, Refusal::DpkgPendingWork, "{reply:?}");
        assert!(!outcome(&reply).changed);
        assert!(!r.installed_anything());
        assert_eq!(r.real_db(), before);
    }
}

#[test]
fn real_dpkg_repair_settles_unpacked_pending_and_awaiting_packages() {
    for stage in ["--unpack", "-i"] {
        let r = real_dpkg_or_skip!();
        r.real_fixture();
        r.real(&[
            "/usr/bin/dpkg",
            "--no-triggers",
            stage,
            "/stub/pool/demo-a_1.1_all.deb",
            "/stub/pool/demo-b_1.1_all.deb",
        ]);
        r.apt("simulate", "", "", 0);
        let reply = r.apt_run(&act_msg(ID, "apt-plan-repair", &[]));
        let o = outcome(&reply);
        assert!(o.refused.is_none(), "{o:?}");
        let pending: Vec<String> = o
            .pending
            .clone()
            .unwrap()
            .into_iter()
            .map(|p| format!("{}={}", p.package, p.version))
            .collect();
        let want: &[&str] = if stage == "-i" {
            &[
                "demo-a=1.1",
                "demo-b=1.1",
                "demo-ld=1.0",
                "demo-man=1.0",
                "demo-out=1.0",
            ]
        } else {
            &["demo-a=1.1", "demo-b=1.1", "demo-ld=1.0", "demo-man=1.0"]
        };
        assert_eq!(pending, want, "{stage}");
        let pending: Vec<&str> = pending.iter().map(String::as_str).collect();
        let reply = r.apt_run(&repair_msg(ID2, &pending, Vec::new()));
        let o = outcome(&reply);
        assert!(
            o.changed && o.complete && o.refused.is_none(),
            "{stage}: {o:?}\n{}",
            r.out_text(ID2)
        );
        assert_eq!(r.real_db(), REAL_DONE, "{stage}");
    }
}

#[test]
fn real_dpkg_a_restore_that_leaves_triggers_pending_and_awaited_finishes() {
    let r = real_dpkg_or_skip!();
    r.real_fixture();
    let o = r.backup(ID3, None, &["demo-a", "demo-b"]);
    let report = o.backup.clone().unwrap_or_else(|| panic!("{o:?}"));
    let reply = r.apt_run(&real_upgrade(&r, ID));
    assert!(outcome(&reply).refused.is_none(), "{reply:?}");
    let kept: Vec<String> = report
        .packages
        .iter()
        .map(|p| {
            format!(
                "{BACKUP}/{KEY_HEX}/run-1/{}.deb",
                p.deb.as_ref().unwrap().sha256
            )
        })
        .collect();
    r.apt(
        "simulate",
        "Inst demo-a [1.1] (1.0 local-deb [all])\nInst demo-b [1.1] (1.0 local-deb [all])\nConf demo-a (1.0 local-deb [all])\nConf demo-b (1.0 local-deb [all])\n",
        "",
        0,
    );
    r.hook_in(&format!(
        "demo-a 1.1 all none > 1.0 all none {}\ndemo-b 1.1 all none > 1.0 all none {}\ndemo-a 1.1 all none > 1.0 all none **CONFIGURE**\ndemo-b 1.1 all none > 1.0 all none **CONFIGURE**\n",
        kept[0], kept[1]
    ));
    r.real_unpack(&[&kept[0], &kept[1]]);
    let o = r.restore(ID2, &report.manifest_sha256);
    let text = r.out_text(ID2);
    assert!(
        o.changed && o.complete && o.refused.is_none(),
        "{o:?}\n{text}"
    );
    assert!(
        text.contains("processing triggers, round 1: demo-ld demo-man"),
        "{text}"
    );
    let restored: Vec<String> = REAL_DONE
        .iter()
        .map(|l| l.replace(" 1.1 ", " 1.0 "))
        .collect();
    assert_eq!(r.real_db(), restored);
}

const FOREIGN: &str = "demoarch";

impl Root {
    fn arch_deb(&self, inside: &str, version: &str, arch: &str) {
        self.real_deb(
            inside,
            &RealDeb {
                name: "demo-n",
                version,
                arch,
                triggers: "",
                files: &["/usr/share/demo/n"],
                postinst: "",
            },
        );
    }

    fn arch_fixture(&self, arch: &str) -> String {
        let native = self
            .real(&["/usr/bin/dpkg", "--print-architecture"])
            .trim()
            .to_owned();
        let arch = if arch.is_empty() { &native } else { arch };
        self.arch_deb("/stub/pool/demo-n_1.0.deb", "1.0", arch);
        self.real(&["/usr/bin/dpkg", "-i", "/stub/pool/demo-n_1.0.deb"]);
        assert_eq!(self.real_db(), ["demo-n 1.0 ii [][]"]);
        native
    }

    fn arch_of(&self, inside: &str) -> String {
        self.real(&["/usr/bin/dpkg-deb", "-f", inside, "Architecture"])
            .trim()
            .to_owned()
    }

    fn kept_deb(&self, o: &Outcome) -> (ud_root_proto::DebSource, String) {
        let deb = o
            .backup
            .as_ref()
            .unwrap_or_else(|| panic!("{o:?}"))
            .packages[0]
            .deb
            .clone()
            .unwrap();
        (
            deb.source,
            format!("{BACKUP}/{KEY_HEX}/run-1/{}.deb", deb.sha256),
        )
    }
}

fn no_material(r: &Root, o: &Outcome) {
    assert_eq!(
        (
            o.refused.as_ref().map(|f| f.code),
            o.package.as_deref(),
            o.backup.is_none()
        ),
        (Some(Refusal::NoRestoreMaterial), Some("demo-n"), true),
        "{o:?}"
    );
    assert!(r.names(&format!("{BACKUP}/{KEY_HEX}")).is_empty());
    assert_eq!(r.real_db(), ["demo-n 1.0 ii [][]"]);
}

#[test]
fn real_dpkg_a_cached_archive_of_another_architecture_is_not_kept_and_the_rebuilt_one_restores() {
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    let cached = format!("{ARCHIVES}/demo-n_1.0_{FOREIGN}.deb");
    r.arch_deb(&cached, "1.0", FOREIGN);
    assert_eq!(r.arch_of(&cached), FOREIGN);
    r.put("stub/repack/demo-n", "demo-n_1.0.deb");
    r.arch_deb("/stub/repack/demo-n_1.0.deb", "1.0", &native);
    let o = r.backup(ID3, None, &["demo-n"]);
    let (source, kept) = r.kept_deb(&o);
    assert_eq!(source, ud_root_proto::DebSource::Rebuilt, "{o:?}");
    assert_eq!(r.arch_of(&kept), native);
    let digest = o.backup.unwrap().manifest_sha256;
    let manifest = r.p(&format!("{BACKUP}/{KEY_HEX}/run-1/manifest.json"));
    let m: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(m["debs"][0]["architecture"], native.as_str());

    r.arch_deb("/stub/pool/demo-n_1.1.deb", "1.1", &native);
    r.real(&["/usr/bin/dpkg", "-i", "/stub/pool/demo-n_1.1.deb"]);
    r.apt(
        "simulate",
        &format!(
            "Inst demo-n [1.1] (1.0 local-deb [{native}])\nConf demo-n (1.0 local-deb [{native}])\n"
        ),
        "",
        0,
    );
    r.hook_in(&format!(
        "demo-n 1.1 {native} none > 1.0 {native} none {kept}\ndemo-n 1.1 {native} none > 1.0 {native} none **CONFIGURE**\n"
    ));
    r.real_unpack(&[&kept]);
    let o = r.restore(ID2, &digest);
    assert!(
        o.changed && o.complete && o.refused.is_none(),
        "{o:?}\n{}",
        r.out_text(ID2)
    );
    assert_eq!(r.real_db(), ["demo-n 1.0 ii [][]"]);
    assert_eq!(
        r.real(&[
            "/usr/bin/dpkg-query",
            "-W",
            "-f",
            "${Architecture}",
            "demo-n"
        ]),
        native
    );
}

#[test]
fn real_dpkg_no_archive_of_the_installed_architecture_refuses_the_backup() {
    for installed in ["", "all"] {
        for place in ["cache", "cache as native", "store", "download", "rebuilt"] {
            let r = real_dpkg_or_skip!();
            let native = r.arch_fixture(installed);
            let wrong = if installed == "all" {
                native.as_str()
            } else {
                FOREIGN
            };
            match place {
                "cache" => {
                    r.arch_deb(&format!("{ARCHIVES}/demo-n_1.0_{wrong}.deb"), "1.0", wrong);
                }
                "cache as native" => {
                    let own = if installed == "all" { "all" } else { &native };
                    r.arch_deb(&format!("{ARCHIVES}/demo-n_1.0_{own}.deb"), "1.0", wrong);
                }
                "store" => {
                    let pool = "/stub/pool/other.deb";
                    r.arch_deb(pool, "1.0", wrong);
                    let sha = sha256_of(&r.p(pool));
                    r.put(
                        &format!("{STORE}/{sha}.json"),
                        &serde_json::json!({"package": "demo-n", "version": "1.0", "arch": native, "sha256": sha, "size": std::fs::metadata(r.p(pool)).unwrap().len()}).to_string(),
                    );
                    std::fs::copy(r.p(pool), r.p(&format!("{STORE}/{sha}.deb"))).unwrap();
                    set_mode(&r.p(STORE), 0o700);
                }
                "download" => {
                    r.put("stub/fetch/demo-n=1.0", "demo-n_1.0.deb");
                    r.arch_deb("/stub/fetch/demo-n_1.0.deb", "1.0", wrong);
                }
                _ => {
                    r.put("stub/repack/demo-n", "demo-n_1.0.deb");
                    r.arch_deb("/stub/repack/demo-n_1.0.deb", "1.0", wrong);
                }
            }
            no_material(&r, &r.backup(ID3, None, &["demo-n"]));
        }
    }
}

#[test]
fn real_dpkg_of_several_cached_architectures_the_installed_one_is_kept() {
    for installed in ["", "all"] {
        let r = real_dpkg_or_skip!();
        let native = r.arch_fixture(installed);
        let want = if installed.is_empty() {
            native.as_str()
        } else {
            installed
        };
        for arch in [FOREIGN, "all", "zz-last", native.as_str()] {
            r.arch_deb(&format!("{ARCHIVES}/demo-n_1.0_{arch}.deb"), "1.0", arch);
        }
        let o = r.backup(ID3, None, &["demo-n"]);
        let (source, kept) = r.kept_deb(&o);
        assert_eq!(source, ud_root_proto::DebSource::Cache);
        assert_eq!(r.arch_of(&kept), want);
    }
}

impl Root {
    fn legacy_set(&self, arch: &str) -> String {
        self.kept_set(arch, "")
    }

    fn kept_set(&self, arch: &str, recorded: &str) -> String {
        let recorded = match recorded {
            "" => String::new(),
            a => format!(r#","architecture":"{a}""#),
        };
        let pool = "/stub/pool/kept.deb";
        self.arch_deb(pool, "1.0", arch);
        let sha = sha256_of(&self.p(pool));
        let size = std::fs::metadata(self.p(pool)).unwrap().len();
        let text = kept_manifest("run-1", &[("demo-n", "1.0", &sha, size)], &[])
            .replace(r#","architecture":"amd64""#, &recorded);
        self.manifest_at(KEY_HEX, "run-1", &text);
        let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
        let kept = self.p(&format!("{dir}/{sha}.deb"));
        std::fs::copy(self.p(pool), &kept).unwrap();
        set_mode(&kept, 0o600);
        sha256_of(&self.p(&format!("{dir}/manifest.json")))
    }

    fn arch_install(&self, version: &str, arch: &str) {
        let pool = format!("/stub/pool/by-hand_{version}_{arch}.deb");
        self.arch_deb(&pool, version, arch);
        self.real(&["/usr/bin/dpkg", "-i", &pool]);
    }

    fn restore_signed_empty(&self, id: &str, digest: &str) -> Outcome {
        let mut m = restore_msg(id, digest);
        m.act.as_mut().unwrap().effect_set = Some(Vec::new());
        outcome(&self.apt_run(&m)).clone()
    }
}

#[test]
fn real_dpkg_a_kept_set_of_no_recorded_architecture_is_kept_and_never_used() {
    type Change = fn(&Root, &str);
    let cases: [(&str, Change); 5] = [
        ("as installed", |_, _| ()),
        ("upgraded", |r, native| r.arch_install("1.1", native)),
        ("upgraded, then the kept version by hand", |r, native| {
            r.arch_install("1.1", native);
            r.real(&[
                "/usr/bin/dpkg",
                "--force-downgrade",
                "-i",
                "/stub/pool/kept.deb",
            ]);
        }),
        ("configuration files only", |r, _| {
            r.put("etc/demo-n.conf", "x\n");
            r.real(&["/usr/bin/dpkg", "-r", "demo-n"]);
        }),
        ("purged", |r, _| {
            r.real(&["/usr/bin/dpkg", "-P", "demo-n"]);
        }),
    ];
    for arch in ["", "all"] {
        for (what, change) in &cases {
            let r = real_dpkg_or_skip!();
            let native = r.arch_fixture("");
            let digest = r.legacy_set(if arch.is_empty() { &native } else { arch });
            change(&r, &native);
            let dir = format!("{BACKUP}/{KEY_HEX}/run-1");
            let (before, files) = (r.real_db(), r.names(&dir));
            r.hook_in("");
            r.apt(
                "simulate",
                "Inst demo-n [1.1] (1.0 local-deb [all])\nConf demo-n (1.0 local-deb [all])\n",
                "",
                0,
            );
            for o in [r.restore(ID, &digest), r.restore_signed_empty(ID2, &digest)] {
                let (code, detail) = refused_with(&o);
                assert_eq!(
                    code,
                    Refusal::ArchitectureUnrecorded,
                    "{arch} {what}: {o:?}"
                );
                assert!(detail.unwrap().starts_with(&dir), "{o:?}");
                assert!(!o.changed && !r.installed_anything(), "{arch} {what}");
            }
            for (id, package) in [(ID3, "demo-n"), (ID4, "demo-new")] {
                let o = r.backup(id, Some(&digest), &[package]);
                assert_eq!(
                    (o.refused.map(|f| f.code), o.package.as_deref()),
                    (Some(Refusal::ArchitectureUnrecorded), Some("demo-n")),
                    "{arch} {what} {package}"
                );
            }
            assert_eq!(r.real_db(), before, "{arch} {what}");
            assert_eq!(r.names(&dir), files, "{arch} {what}");
            assert_eq!(
                sha256_of(&r.p(&format!("{dir}/manifest.json"))),
                digest,
                "{arch} {what}"
            );
        }
    }
}

#[test]
fn real_dpkg_an_archive_of_another_architecture_than_recorded_is_not_used() {
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    let digest = r.kept_set("all", &native);
    let o = r.backup(ID3, Some(&digest), &["demo-n"]);
    assert_eq!(
        (o.refused.map(|f| f.code), o.package.as_deref()),
        (Some(Refusal::NoRestoreMaterial), Some("demo-n"))
    );
    for o in [r.restore(ID, &digest), r.restore_signed_empty(ID2, &digest)] {
        assert_eq!(refused_with(&o).0, Refusal::BackupUnusable, "{o:?}");
        assert!(!o.changed && r.apt_calls().is_empty());
    }
}

fn unverified(o: &Outcome, package: &str) {
    assert_eq!(
        (o.refused.as_ref().map(|f| f.code), o.package.as_deref()),
        (Some(Refusal::RestoreUnverified), Some(package)),
        "{o:?}"
    );
}

#[test]
fn real_dpkg_an_empty_restore_confirms_only_the_architecture_kept() {
    for installed in ["", "all"] {
        let r = real_dpkg_or_skip!();
        let native = r.arch_fixture(installed);
        let (own, other) = if installed.is_empty() {
            (native.as_str(), "all")
        } else {
            ("all", native.as_str())
        };
        r.arch_deb(&format!("{ARCHIVES}/demo-n_1.0_{own}.deb"), "1.0", own);
        let digest = r
            .backup(ID3, None, &["demo-n"])
            .backup
            .unwrap()
            .manifest_sha256;
        for (n, o) in [
            r.restore(&nth_id(1), &digest),
            r.restore_signed_empty(&nth_id(2), &digest),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(o.refused.is_none() && !o.changed, "{own} {n}: {o:?}");
            assert_eq!(o.effect_set, Some(Vec::new()));
        }
        r.arch_install("1.0", other);
        assert_eq!(r.real_db(), ["demo-n 1.0 ii [][]"]);
        for o in [
            r.restore(&nth_id(3), &digest),
            r.restore_signed_empty(&nth_id(4), &digest),
        ] {
            unverified(&o, "demo-n");
            assert!(!o.changed && !r.installed_anything(), "{o:?}");
        }
        r.arch_install("1.0", own);
        let o = r.restore_signed_empty(&nth_id(5), &digest);
        assert!(o.refused.is_none(), "put right by hand: {o:?}");
    }
}

#[test]
fn real_dpkg_a_restore_beside_another_architectures_package_changes_nothing() {
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    let deb = |inside: &str, version: &str| {
        r.real_deb(
            inside,
            &RealDeb {
                name: "demo-a",
                version,
                arch: &native,
                triggers: "",
                files: &["/usr/share/demo/a"],
                postinst: "",
            },
        );
    };
    deb(&format!("{ARCHIVES}/demo-a_1.0_{native}.deb"), "1.0");
    deb("/stub/pool/a.deb", "1.1");
    r.arch_deb(
        &format!("{ARCHIVES}/demo-n_1.0_{native}.deb"),
        "1.0",
        &native,
    );
    r.real(&[
        "/usr/bin/dpkg",
        "-i",
        &format!("{ARCHIVES}/demo-a_1.0_{native}.deb"),
    ]);
    let o = r.backup(ID3, None, &["demo-a", "demo-n"]);
    let digest = o.backup.unwrap().manifest_sha256;
    r.real(&["/usr/bin/dpkg", "-i", "/stub/pool/a.deb"]);
    r.arch_install("1.0", "all");
    let before = r.real_db();
    r.apt(
        "simulate",
        &format!(
            "Inst demo-a [1.1] (1.0 local-deb [{native}])\nConf demo-a (1.0 local-deb [{native}])\n"
        ),
        "",
        0,
    );
    let o = r.restore(ID2, &digest);
    unverified(&o, "demo-n");
    assert!(!o.changed && r.apt_calls().is_empty(), "{o:?}");
    assert_eq!(r.real_db(), before);
}

#[test]
fn real_dpkg_a_restore_that_leaves_another_architecture_is_not_confirmed() {
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    r.arch_deb(
        &format!("{ARCHIVES}/demo-n_1.0_{native}.deb"),
        "1.0",
        &native,
    );
    let o = r.backup(ID3, None, &["demo-n"]);
    let (_, kept) = r.kept_deb(&o);
    let digest = o.backup.unwrap().manifest_sha256;
    r.arch_install("1.1", &native);
    r.apt(
        "simulate",
        &format!(
            "Inst demo-n [1.1] (1.0 local-deb [{native}])\nConf demo-n (1.0 local-deb [{native}])\n"
        ),
        "",
        0,
    );
    r.hook_in(&format!(
        "demo-n 1.1 {native} none > 1.0 {native} none {kept}\ndemo-n 1.1 {native} none > 1.0 {native} none **CONFIGURE**\n"
    ));
    r.arch_deb("/stub/pool/other.deb", "1.0", "all");
    r.real_unpack(&["/stub/pool/other.deb"]);
    let o = r.restore(ID2, &digest);
    unverified(&o, "demo-n");
    assert!(o.changed, "{o:?}");
    assert_eq!(r.real_db(), ["demo-n 1.0 ii [][]"]);
}

fn row(package: &str, version: &str, abbrev: &str, arch: &str) -> String {
    format!("{package}\t{version}\t{abbrev}\t\t\t\t{package}\t{arch}\n")
}

#[test]
fn a_backup_reads_the_architecture_with_the_status_it_classifies() {
    let r = root_or_skip!();
    r.put("stub/dpkg-all", &row("demo-b", "2.0", "ii ", "amd64"));
    r.put("stub/later", &row("demo-b", "2.0", "ii ", "all"));
    r.put("stub/dpkg-all.copy", "/stub/later /stub/dpkg-all\n");
    r.cached("demo-b", "2.0", "b");
    let o = r.backup(ID, None, &["demo-b"]);
    assert_eq!(
        o.backup.as_ref().unwrap().packages[0]
            .deb
            .as_ref()
            .unwrap()
            .architecture
            .as_deref(),
        Some("amd64"),
        "{o:?}"
    );
}

#[test]
fn a_backup_of_zero_several_or_residual_instances() {
    let of = |r: Root, rows: &[(&str, &str, &str)]| {
        let db: String = rows
            .iter()
            .map(|(v, abbrev, arch)| row("demo-b", v, abbrev, arch))
            .collect();
        r.put("stub/dpkg-all", &db);
        r.cached("demo-b", "2.0", "b");
        let o = r.backup(ID, None, &["demo-b"]);
        (o, r)
    };
    let deb = |o: &Outcome| o.backup.as_ref().map(|b| b.packages[0].deb.clone());
    let (o, r) = of(
        root_or_skip!(),
        &[("0.9", "rc ", "i386"), ("2.0", "ii ", "amd64")],
    );
    let kept = deb(&o).flatten().unwrap_or_else(|| panic!("{o:?}"));
    assert_eq!(kept.architecture.as_deref(), Some("amd64"));
    let digest = o.backup.unwrap().manifest_sha256;
    let cases = [
        (String::new(), true),
        (row("demo-b", "2.0", "rc ", "i386"), true),
        (row("demo-b", "2.1", "ii ", "i386"), true),
        (row("demo-b", "2.0", "ii ", "i386"), false),
        (
            row("demo-b", "2.0", "ii ", "amd64") + &row("demo-b", "2.0", "ii ", "i386"),
            false,
        ),
    ];
    for (n, (rows, usable)) in (1..).zip(cases) {
        r.put("stub/dpkg-all", &rows);
        let id = nth_id(n);
        let o = r.backup(&id, Some(&digest), &["demo-b"]);
        if usable {
            assert_eq!(o.backup.unwrap().manifest_sha256, digest, "{rows}");
        } else {
            assert_eq!(
                (o.refused.map(|f| f.code), o.package.as_deref()),
                (Some(Refusal::NoRestoreMaterial), Some("demo-b")),
                "{rows}"
            );
        }
    }
    for rows in [
        &[][..],
        &[("0.9", "rc ", "i386")][..],
        &[("0.9", "rc ", "")][..],
    ] {
        let (o, _) = of(root_or_skip!(), rows);
        assert_eq!(deb(&o), Some(None), "{rows:?}: {o:?}");
    }
    for (rows, code) in [
        (
            &[("2.0", "ii ", "amd64"), ("2.0", "ii ", "i386")][..],
            Refusal::NoRestoreMaterial,
        ),
        (&[("2.0", "ii ", "")][..], Refusal::PackageQueryFailed),
        (&[("2.0", "ii ", "all")][..], Refusal::NoRestoreMaterial),
    ] {
        let (o, _) = of(root_or_skip!(), rows);
        assert_eq!(o.refused.as_ref().map(|f| f.code), Some(code), "{rows:?}");
    }
}

#[test]
fn a_vector_holds_only_the_architecture_it_names() {
    let vector = |arch: Option<&str>| {
        let mut v = p328_vector(&[("demo-svc", Some("1.0-1"))]);
        v.covered[0].architecture = arch.map(str::to_owned);
        v
    };
    for (signed, now, holds) in [
        (None, "i386", true),
        (Some("amd64"), "amd64", true),
        (Some("amd64"), "i386", false),
        (Some("amd64"), "all", false),
        (Some("amd64"), "", false),
    ] {
        let r = root_or_skip!();
        r.service_fixture();
        r.put("stub/dpkg-all", &row("demo-svc", "1.0-1", "ii ", now));
        let mut m = act_msg(ID, "service", &["restart", "demo.service"]);
        m.act.as_mut().unwrap().vector = Some(vector(signed));
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(
            r.p("stub/service-changed").exists(),
            holds,
            "{signed:?} {now}: {o:?}"
        );
        if !holds {
            assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
            assert_eq!(o.package.as_deref(), Some("demo-svc"));
        }
    }
    for now in ["amd64", "all"] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        r.put("stub/dpkg-arch", &format!("demo-svc {now}\n"));
        let mut v = p328_vector(&[
            ("demo-consumer", Some("2.0-1")),
            ("demo-svc", Some("1.0-1")),
            ("libdemo1", None),
        ]);
        v.covered[1].architecture = Some("amd64".into());
        let mut m = upgrade_msg(ID, &["demo-svc"], planned());
        m.act.as_mut().unwrap().vector = Some(v);
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(r.dpkg_ran(), now == "amd64", "{o:?}");
        if now == "amd64" {
            assert!(o.refused.is_none(), "{o:?}");
        } else {
            assert_eq!(refused_with(&o).0, Refusal::HostChanged, "{o:?}");
            assert_eq!(o.package.as_deref(), Some("demo-svc"), "{o:?}");
            assert!(!o.changed, "{o:?}");
        }
    }
}

#[test]
fn a_package_of_another_architecture_at_its_version_is_found_at_each_comparison() {
    for (stage, arch, code) in [
        ("hook", "i386", Some(Refusal::HostChanged)),
        ("checkpoint", "i386", Some(Refusal::HostChanged)),
        ("hook", "amd64", None),
        ("checkpoint", "amd64", None),
    ] {
        let r = root_or_skip!();
        let (digest, _) = r.restore_fixture(SAFE);
        r.installed("demo-lib", "2.0", &["/usr/lib/demo-lib.so"]);
        let lib = |arch: &str| row("demo-lib", "2.0", "ii ", arch);
        r.put("stub/dpkg-all", &(db(RUN_DB) + &lib("amd64")));
        r.put("stub/db/restored", &(db(RESTORED_DB) + &lib("amd64")));
        match stage {
            "hook" => {
                r.put("stub/raced", &(db(RUN_DB) + &lib(arch)));
                r.put("stub/apt/install.copy", "/stub/raced /stub/dpkg-all\n");
            }
            _ => {
                r.put("stub/raced", &(db(RESTORED_DB) + &lib(arch)));
                r.put("stub/apt/install.post", "/stub/raced /stub/dpkg-all\n");
            }
        }
        let mut m = restore_msg(ID, &digest);
        let act = m.act.as_mut().unwrap();
        act.effect_set = Some(restore_set());
        let mut v = p328_vector(&[
            ("demo-lib", Some("2.0")),
            ("demo-new", Some("1.0")),
            ("demo-svc", Some("1:1.1-1")),
        ]);
        v.covered[0].architecture = Some("amd64".into());
        act.vector = Some(v);
        let o = outcome(&r.apt_run(&m)).clone();
        assert_eq!(
            o.refused.as_ref().map(|f| f.code),
            code,
            "{stage} {arch}: {o:?}"
        );
        if code.is_some() {
            assert_eq!(o.package.as_deref(), Some("demo-lib"), "{stage}: {o:?}");
            assert_eq!(r.dpkg_ran(), stage == "checkpoint");
        }
    }
}

#[test]
fn real_dpkg_a_kept_archive_replaced_by_another_architectures_is_not_relied_on() {
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    r.arch_deb(
        &format!("{ARCHIVES}/demo-n_1.0_{native}.deb"),
        "1.0",
        &native,
    );
    let o = r.backup(ID3, None, &["demo-n"]);
    let digest = o.backup.as_ref().unwrap().manifest_sha256.clone();
    let again = r.backup(ID, Some(&digest), &["demo-n"]);
    assert_eq!(again.backup.unwrap().manifest_sha256, digest);
    r.arch_deb("/stub/pool/all.deb", "1.0", "all");
    r.real(&["/usr/bin/dpkg", "-i", "/stub/pool/all.deb"]);
    let o = r.backup(ID4, Some(&digest), &["demo-n"]);
    assert_eq!(
        (o.refused.map(|f| f.code), o.package.as_deref()),
        (Some(Refusal::NoRestoreMaterial), Some("demo-n"))
    );
}

#[test]
fn real_dpkg_apt_keep_saves_only_the_installed_architecture() {
    use ud_root_proto::KeepResult::{AlreadySaved, Saved, Unconfirmed};
    let r = real_dpkg_or_skip!();
    let native = r.arch_fixture("");
    r.dirs_for(&r.p(&format!("{STORE}/x")));
    set_mode(&r.p(STORE), 0o700);
    let fetch = |arch: &str| {
        let name = format!("demo-n_1.0_{arch}.deb");
        r.put("stub/fetch/demo-n=1.0", &name);
        r.arch_deb(&format!("/stub/fetch/{name}"), "1.0", arch);
    };
    fetch(FOREIGN);
    let kept = |id: &str| kept_results(&r.keep(id, &["demo-n=1.0"]))[0].1;
    assert_eq!(kept(ID), Unconfirmed);
    let sha = sha256_of(&r.p(&format!("/stub/fetch/demo-n_1.0_{FOREIGN}.deb")));
    let size = std::fs::metadata(r.p(&format!("/stub/fetch/demo-n_1.0_{FOREIGN}.deb")))
        .unwrap()
        .len();
    std::fs::copy(
        r.p(&format!("/stub/fetch/demo-n_1.0_{FOREIGN}.deb")),
        r.p(&format!("{STORE}/{sha}.deb")),
    )
    .unwrap();
    r.put(
        &format!("{STORE}/{sha}.json"),
        &serde_json::json!({"package": "demo-n", "version": "1.0", "arch": FOREIGN, "sha256": sha, "size": size}).to_string(),
    );
    set_mode(&r.p(STORE), 0o700);
    fetch(&native);
    assert_eq!(kept(ID2), Saved, "another architecture's copy is not it");
    assert_eq!(kept(ID3), AlreadySaved);
}

#[test]
fn a_database_that_cannot_be_read_at_the_checkpoint_is_terminal_and_names_what_was_not_read() {
    for (db, interest, detail) in [
        (
            "demo-consumer\t2.0-1\tii \tno-list\n",
            "",
            "/usr/bin/dpkg-query",
        ),
        (
            TRIG_STEP,
            "usr/lib/demo demo-consumer\n",
            "/var/lib/dpkg/triggers/File",
        ),
    ] {
        let r = root_or_skip!();
        r.trigger_fixture(SAFE);
        if interest.is_empty() {
            r.put("stub/db/step", db);
        } else {
            r.put("stub/late-interest", interest);
            r.put(
                "stub/apt/install.after",
                "/stub/db/step /stub/dpkg-all\n/stub/late-interest /var/lib/dpkg/triggers/File\n",
            );
        }
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        assert_eq!(
            refusal_of(&reply),
            (Refusal::HostChanged, Some(detail.to_owned()))
        );
        assert_eq!(outcome(&reply).package, None);
        assert!(outcome(&reply).changed && r.dpkg_ran());
        assert!(r.trigger_runs().is_empty());
        assert!(
            !r.calls("dpkg")
                .iter()
                .any(|c| c.0.iter().any(|a| a == "--configure"))
        );
        no_reload_nor_live(&r, detail);
    }
}

#[test]
fn a_slice_prefix_drop_in_is_live_checked_on_the_loaded_slices_it_applies_to() {
    let r = root_or_skip!();
    r.shows(
        "user-.slice",
        &block(
            "user-.slice",
            &[("LoadState", "error"), ("FragmentPath", "")],
        ),
    );
    let slice = |extra: &[(&str, &str)]| {
        let mut p = vec![("FragmentPath", ""), ("Requires", "user.slice")];
        p.extend(extra);
        block("user-1000.slice", &p)
    };
    r.put("/stub/loaded", "user-1000.slice\nuser.slice\nother.slice\n");
    r.shows("user.slice", &block("user.slice", &[]));
    r.shows("user-1000.slice", &slice(&[]));
    assert_eq!(passed(&r.live(&["user-.slice"]))["shown"], 2);
    let shown = r.live_shown();
    assert!(shown.contains(&"user-1000.slice".to_owned()), "{shown:?}");
    assert!(!shown.contains(&"user-.slice".to_owned()), "{shown:?}");

    r.shows("user-1000.slice", &slice(&[("FailureAction", "reboot")]));
    assert_eq!(code(&r.live(&["user-.slice"])), "unit_reboot_action");
    r.shows("user-1000.slice", &slice(&[("NeedDaemonReload", "yes")]));
    assert_eq!(code(&r.live(&["user-.slice"])), "unit_view_stale");
    r.shows("user-1000.slice", &slice(&[("LoadState", "error")]));
    assert_eq!(code(&r.live(&["user-.slice"])), "unit_load_error");

    r.put("/stub/loaded", "");
    assert_eq!(passed(&r.live(&["user-.slice"]))["shown"], 0);
}

#[test]
fn a_generated_prefix_or_type_drop_in_is_live_checked_on_the_loaded_units_it_applies_to() {
    let bad: &[(&str, &str)] = &[("FailureAction", "reboot")];
    for (dir, unit, names, applies) in [
        ("service.d", "demo-worker.service", "", true),
        ("service.d", "demo-worker.socket", "", false),
        ("demo-.service.d", "demo-worker.service", "", true),
        ("demo-.service.d", "demo-worker@x.service", "", true),
        ("demo-.service.d", "other.service", "", false),
        (
            "demo-.service.d",
            "other.service",
            "demo-alias.service",
            true,
        ),
        (
            "demo-worker-.service.d",
            "demo-worker-a-b.service",
            "",
            true,
        ),
        ("demo-@.service.d", "demo-worker@x.service", "", true),
        ("demo@.service.d", "demo@x.service", "", true),
        ("demo@.service.d", "other@x.service", "demo@x.service", true),
        ("demo@.service.d", "other@x.service", "", false),
        ("demo-.service.wants", "demo-worker.service", "", true),
        ("user-.slice.d", "user-1000.slice", "", true),
        ("slice.d", "user-1000.slice", "", true),
    ] {
        let r = root_or_skip!();
        let file = if dir.ends_with(".d") {
            "50-demo.conf"
        } else {
            "demo-x.target"
        };
        r.put(&format!("/run/systemd/generator/{dir}/{file}"), "");
        r.put("/stub/loaded", &format!("{unit}\nthird.timer\n"));
        let names = format!("{unit} {names}");
        let shown = |extra: &[(&str, &str)]| {
            let mut p = vec![("Names", names.trim()), ("FragmentPath", "")];
            p.extend(extra);
            block(unit, &p)
        };
        r.shows(unit, &shown(&[]));
        assert!(passed(&r.live(&[])).get("shown").is_some(), "{dir} {unit}");
        r.shows(unit, &shown(bad));
        let reply = r.live(&[]);
        if applies {
            assert_eq!(code(&reply), "unit_reboot_action", "{dir} {unit}");
        } else {
            assert!(passed(&reply).get("shown").is_some(), "{dir} {unit}");
        }
        r.shows(unit, &shown(&[("NeedDaemonReload", "yes")]));
        if applies {
            assert_eq!(code(&r.live(&[])), "unit_view_stale", "{dir} {unit}");
        }
        r.put("stub/list-units-fails", "");
        assert_eq!(code(&r.live(&[])), "unit_query_failed", "{dir}");
    }
    let r = root_or_skip!();
    r.put("/run/systemd/generator/demo-.service.d/50-demo.conf", "");
    r.shows("demo-.service", &block("demo-.service", bad));
    assert_eq!(
        code(&r.live(&[])),
        "unit_reboot_action",
        "the literal unit is judged too"
    );
    let r = root_or_skip!();
    r.put("/run/systemd/generator/demo.service.d/50-demo.conf", "");
    r.put("stub/list-units-fails", "");
    assert!(
        passed(&r.live(&[])).get("shown").is_some(),
        "one unit's drop-in needs no list"
    );
}

#[test]
fn a_step_whose_generated_drop_in_changes_a_loaded_service_is_refused_by_the_live_check() {
    for dir in ["service.d", "demo-.service.d"] {
        let r = root_or_skip!();
        r.apt_fixture(SAFE);
        r.put(
            &format!("/run/systemd/generator/{dir}/50-demo.conf"),
            "[Unit]\nDescription=demo\n",
        );
        r.put("/stub/loaded", "demo-worker.service\n");
        let worker = |set: &[(&str, &str)]| {
            let mut p = vec![(
                "FragmentPath",
                "/usr/lib/systemd/system/demo-worker.service",
            )];
            p.extend(set);
            block("demo-worker.service", &p)
        };
        r.shows(
            "demo-worker.service",
            &worker(&[("FailureAction", "reboot")]),
        );
        let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
        let o = outcome(&reply);
        assert_eq!(refusal_of(&reply).0, Refusal::UnitRebootAction, "{dir}");
        assert!(o.changed && o.parser_mismatch, "{o:?}");
        r.shows("demo-worker.service", &worker(&[]));
        let reply = r.apt_run(&upgrade_msg(ID2, &["demo-svc"], planned()));
        let o = outcome(&reply);
        assert!(o.changed && o.refused.is_none(), "{dir}: {o:?}");
    }
}

#[test]
fn a_trigger_recipient_shipping_a_slice_prefix_drop_in_is_processed_and_live_checked() {
    let r = root_or_skip!();
    r.trigger_fixture(SAFE);
    let dropin = "/usr/lib/systemd/system/user-.slice.d/10-defaults.conf";
    r.put(dropin, "[Slice]\nTasksMax=33%\n");
    r.installed("demo-consumer", "2.0-1", &[CONSUMER_UNIT, dropin]);
    r.shows(
        "user-.slice",
        &block(
            "user-.slice",
            &[("LoadState", "error"), ("FragmentPath", "")],
        ),
    );
    let reply = r.apt_run(&upgrade_msg(ID, &["demo-svc"], planned()));
    let o = outcome(&reply);
    assert!(
        o.changed && o.complete && o.refused.is_none() && !o.parser_mismatch,
        "{o:?}"
    );
    assert_eq!(r.trigger_runs(), [strings(&["demo-consumer"])]);
}

#[test]
fn a_status_asked_while_systemd_re_executes_itself_waits_for_its_answer() {
    let r = root_or_skip!();
    assert_eq!(state(&r.act(ID, &[])), State::Started);
    r.put("/stub/show-refused", "3");
    assert_eq!(state(&r.status(ID)), State::Running);
    assert_eq!(
        std::fs::read_to_string(r.p("/stub/show-refused")).unwrap(),
        "0"
    );
    r.put("/stub/show-fails", "");
    assert_eq!(refused(&r.status(ID)), Refusal::UnitQueryFailed);
    std::fs::remove_file(r.p("/stub/show-fails")).unwrap();
    assert_eq!(state(&r.status(ID)), State::Running);
}
