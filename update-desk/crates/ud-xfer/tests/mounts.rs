//! root-ns tests of the account helper (review P219-C9): the real program
//! `ud-xfer`, in a user and mount namespace where the test is uid 0, inside
//! a synthetic root the test made (so the namespace sees it owned by its
//! uid 0, the helper's account), with a directory of the same file system
//! bound beneath a kept path: the device numbers agree, the mount ids do
//! not, and the helper must not cross into it.
//!
//! The namespace comes from `unshare --user --map-root-user --mount` with
//! `chroot` where that is allowed, else from `bwrap --unshare-user --uid 0`
//! with the synthetic root bound as `/`, as the wrapper's root-ns tests
//! (`ud-root/tests/root_ns.rs`). Each request is one run of the program in a
//! namespace of its own, so a bind mount is made again for each request that
//! should see it. Where neither works, each test **fails**, unless the root-ns
//! skip variable (`skip::ROOT_NS`) is exactly `1`: then it writes the shared
//! `SKIPPED` line (`tests/support/skip.rs`) and returns. The account's runtime
//! directory, where the item's lock is (review P221-C3), is the synthetic
//! root's `/run/user/0`. A request may also be run as an account without
//! capabilities, with `/proc` mounted ([`Root::call_as`], PLAN Task 28 Part
//! B2b): uid 0 of its namespace with every capability dropped (`bwrap
//! --cap-drop ALL`, or `setpriv` for `unshare`), so a directory of mode 0000 is
//! closed to it as to any account, while the kernel's mount table is there to
//! read.

#![cfg(target_os = "linux")]

// The sweep's counts are read by the wrapper's root-ns tests only.
#[allow(dead_code)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use ud_root_proto::Refusal;
use ud_xfer::proto::{
    Entry, Frame, How, Ident, Msg, Op, PROTOCOL, msg_frame, read_frame, sibling_name, write_data,
};

const RUN: &str = "0123456789abcdef0123456789abcdef";
const ITEM: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const APP: &str = "/srv/demo/app";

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

fn mech() -> Option<Mech> {
    static M: OnceLock<Option<Mech>> = OnceLock::new();
    *M.get_or_init(|| {
        if quiet(Command::new("unshare").args(["--user", "--map-root-user", "--mount", "true"])) {
            return Some(Mech::Unshare);
        }
        if quiet(Command::new("bwrap").args([
            "--unshare-user",
            "--uid",
            "0",
            "--gid",
            "0",
            "--ro-bind",
            "/",
            "/",
            "true",
        ])) {
            return Some(Mech::Bwrap);
        }
        None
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

fn mkdir(p: &Path, mode: u32) {
    std::fs::create_dir_all(p).unwrap();
    set_mode(p, mode);
}

fn write(p: &Path, body: &str, mode: u32) {
    std::fs::write(p, body).unwrap();
    set_mode(p, mode);
}

/// This test process's scratch session (`tests/support/scratch.rs`), under
/// the target's temporary directory: what an earlier run left is removed
/// when it starts.
fn session() -> &'static scratch::Session {
    static S: OnceLock<scratch::Session> = OnceLock::new();
    S.get_or_init(|| {
        scratch::Session::new(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("udpi-xfer-ns"))
    })
}

/// One synthetic root, in the session: the helper at `/ud-xfer` with the
/// libraries it loads (copied, never linked: nothing here is shared with
/// another root), the account's home `/home/demo` and runtime directory
/// `/run/user/0`, the install `/srv/demo/app`, and `/outside`, the
/// directory bound beneath it. Removed when dropped, whatever its test
/// made of its modes.
struct Root {
    root: PathBuf,
    mech: Mech,
}

impl Drop for Root {
    fn drop(&mut self) {
        let test = std::thread::current().name().unwrap_or("?").to_owned();
        match scratch::remove_tree(&self.root) {
            Ok(None) => {}
            Ok(Some(e)) => eprintln!(
                "xfer-ns: {test}: {} was removed once its directories were opened ({e})",
                self.root.display()
            ),
            // Left for the next session's sweep.
            Err(e) => eprintln!(
                "xfer-ns: {test}: {} could not be removed: {e}",
                self.root.display()
            ),
        }
    }
}

impl Root {
    fn new(mech: Mech) -> Root {
        let root = tempfile::Builder::new()
            .prefix("r")
            .tempdir_in(session().dir())
            .unwrap()
            .keep();
        set_mode(&root, 0o755);
        for d in [
            "srv", "srv/demo", "dev", "home", "usr", "usr/lib", "outside", "run", "run/user",
        ] {
            mkdir(&root.join(d), 0o755);
        }
        mkdir(&root.join("home/demo"), 0o700);
        mkdir(&root.join("run/user/0"), 0o700);
        std::os::unix::fs::symlink("usr/lib", root.join("lib")).unwrap();
        let bin = env!("CARGO_BIN_EXE_ud-xfer");
        let r = Root { root, mech };
        r.copy_in(Path::new(bin), "/ud-xfer");
        r
    }

    /// The host's program `from` at `inside`, with the libraries it loads
    /// (copied, never linked).
    fn copy_in(&self, from: &Path, inside: &str) {
        let root = &self.root;
        std::fs::copy(from, self.p(inside)).unwrap();
        set_mode(&self.p(inside), 0o755);
        let out = Command::new("ldd").arg(from).output().unwrap();
        for tok in String::from_utf8_lossy(&out.stdout).split_whitespace() {
            if !tok.starts_with('/') {
                continue;
            }
            let to = root.join(tok.trim_start_matches('/'));
            if to.exists() {
                continue;
            }
            let parent = to.parent().unwrap();
            std::fs::create_dir_all(parent).unwrap();
            let mut p = parent;
            while p != root {
                set_mode(p, 0o755);
                p = p.parent().unwrap();
            }
            std::fs::copy(tok, &to).unwrap();
            set_mode(&to, 0o755);
        }
    }

    fn p(&self, inside: &str) -> PathBuf {
        self.root.join(inside.trim_start_matches('/'))
    }

    /// One request to the helper, `bind` (a directory inside the root, and
    /// where to bind it) made first: its exit status and its answer.
    fn call(&self, bind: Option<(&str, &str)>, req: &[u8]) -> (i32, Vec<Frame>) {
        self.call_as(As::Root, bind, req)
    }

    /// [`Root::call`], the helper run `who`.
    fn call_as(&self, who: As, bind: Option<(&str, &str)>, req: &[u8]) -> (i32, Vec<Frame>) {
        let root = self.root.to_str().unwrap();
        let denied = who == As::Account;
        if denied {
            mkdir(&self.p("/proc"), 0o755);
        }
        let mut c = match self.mech {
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
                if let Some((from, to)) = bind {
                    c.args(["--bind", self.p(from).to_str().unwrap(), to]);
                }
                if denied {
                    c.args(["--unshare-pid", "--proc", "/proc", "--cap-drop", "ALL"]);
                }
                c.args([
                    "--dev",
                    "/dev",
                    "--chdir",
                    "/",
                    "--clearenv",
                    "--setenv",
                    "HOME",
                    "/home/demo",
                    "--",
                    "/ud-xfer",
                ]);
                c
            }
            Mech::Unshare => {
                let mut script =
                    String::from("set -e; r=\"$1\"; shift; mount --rbind /dev \"$r/dev\"; ");
                if let Some((from, to)) = bind {
                    script.push_str(&format!("mount --bind \"$r{from}\" \"$r{to}\"; "));
                }
                if denied {
                    // `setpriv` (copied in with its libraries) drops every
                    // capability once inside the root; the helper then
                    // runs with none.
                    self.copy_in(&setpriv(), "/setpriv");
                    script.push_str("mount --rbind /proc \"$r/proc\"; ");
                    script.push_str(
                        "exec chroot \"$r\" /setpriv --inh-caps=-all --ambient-caps=-all \
                         --bounding-set=-all -- /ud-xfer",
                    );
                } else {
                    script.push_str("exec chroot \"$r\" /ud-xfer");
                }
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
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .env("HOME", "/home/demo");
                c
            }
        };
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = req.to_vec();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        let mut r = &out.stdout[..];
        let mut frames = Vec::new();
        while let Ok(Some(f)) = read_frame(&mut r) {
            frames.push(f);
        }
        assert!(
            matches!(frames.first(), Some(Frame::Msg(Msg::Ready { .. }))),
            "no answer from the helper ({:?}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), frames)
    }
}

/// Who the helper runs as in [`Root::call_as`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum As {
    /// uid 0 of the namespace, with its capabilities (the default).
    Root,
    /// uid 0 with every capability dropped, `/proc` mounted: an account
    /// that a mode-0000 directory is closed to.
    Account,
}

/// The host's `setpriv`, for the `unshare` mechanism's [`As::Account`].
fn setpriv() -> PathBuf {
    ["/usr/bin/setpriv", "/bin/setpriv"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .expect("setpriv is needed to drop the helper's capabilities under unshare")
}

fn hello(op: Op) -> Vec<u8> {
    msg_frame(&Msg::Hello {
        protocol: PROTOCOL.into(),
        op,
        run: RUN.into(),
        item: ITEM.into(),
        wait_ms: 30_000,
    })
}

fn paths_req(op: Op, entries: bool) -> Vec<u8> {
    let mut v = hello(op);
    v.extend(msg_frame(&Msg::Paths {
        paths: vec![APP.into()],
        entries,
    }));
    v.extend(msg_frame(&Msg::End));
    v
}

fn refusal(frames: &[Frame]) -> Option<(Refusal, Option<String>)> {
    frames.iter().find_map(|f| match f {
        Frame::Msg(Msg::Refused { code, detail }) => Some((*code, detail.clone())),
        _ => None,
    })
}

/// The external directory's contents, as the host sees them.
fn outside(r: &Root) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for rel in ["precious.txt", "sub/deep.txt"] {
        let body = std::fs::read_to_string(r.p("/outside").join(rel)).unwrap_or_default();
        v.push((rel.to_owned(), body));
    }
    v
}

/// A directory of the install's own file system bound beneath it is never
/// read, compared or removed through: a backup and a status refuse at the
/// mountpoint (`entry_unsupported`), and a discard of what a restore set
/// aside stops there, the external directory's contents untouched.
#[test]
fn a_bind_mount_beneath_a_path_is_never_crossed() {
    let r = root_or_skip!();
    let app = r.p(APP);
    mkdir(&app, 0o755);
    mkdir(&app.join("bin"), 0o755);
    write(&app.join("bin/tool"), "v1", 0o755);
    mkdir(&app.join("data"), 0o755);
    write(&r.p("/outside/precious.txt"), "keep me", 0o644);
    mkdir(&r.p("/outside/sub"), 0o755);
    write(&r.p("/outside/sub/deep.txt"), "and me", 0o644);
    let before = outside(&r);
    // The same file system: a device check alone would let it through.
    assert_eq!(
        std::fs::metadata(r.p("/outside")).unwrap().dev(),
        std::fs::metadata(&app).unwrap().dev()
    );

    // The backup, before any mount.
    let (code, frames) = r.call(None, &paths_req(Op::Backup, false));
    assert_eq!(code, 0, "{frames:?}");
    let mut entries: Vec<Entry> = Vec::new();
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    let mut bytes = Vec::new();
    for f in &frames {
        match f {
            Frame::Data(b) => bytes.extend(b),
            Frame::Msg(Msg::Hashed { .. }) => blobs.push(std::mem::take(&mut bytes)),
            Frame::Msg(Msg::Entry { entry }) => entries.push(entry.clone()),
            _ => {}
        }
    }
    let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
    assert_eq!(rels, vec!["", "bin", "bin/tool", "data"]);

    // With `/outside` bound at `data`: neither a backup nor a status
    // crosses it.
    let bind = Some(("/outside", "/srv/demo/app/data"));
    let (code, frames) = r.call(bind, &paths_req(Op::Backup, false));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((Refusal::EntryUnsupported, Some("/srv/demo/app/data".into())))
    );
    let (code, frames) = r.call(bind, &paths_req(Op::Status, true));
    assert_eq!(
        code, 2,
        "a mount boundary is not mere unreadable content: {frames:?}"
    );
    assert_eq!(refusal(&frames).unwrap().0, Refusal::EntryUnsupported);
    assert_eq!(outside(&r), before);

    // A restore, no mount: the copy staged, then exchanged; the install
    // set aside is the sibling.
    let mut stage = hello(Op::Stage);
    stage.extend(msg_frame(&Msg::Stage {
        path: APP.into(),
        entries: entries.len() as u64,
    }));
    let mut files = blobs.iter();
    for e in &entries {
        stage.extend(msg_frame(&Msg::Entry { entry: e.clone() }));
        if e.sha256.is_some() {
            write_data(&mut stage, files.next().unwrap()).unwrap();
        }
    }
    stage.extend(msg_frame(&Msg::End));
    let (code, frames) = r.call(None, &stage);
    assert_eq!(code, 0, "{frames:?}");
    let (copy, now): (Ident, Option<Ident>) = frames
        .iter()
        .find_map(|f| match f {
            Frame::Msg(Msg::Staged { copy, now, .. }) => Some((*copy, *now)),
            _ => None,
        })
        .unwrap();
    let mut rename = hello(Op::Rename);
    rename.extend(msg_frame(&Msg::Rename {
        path: APP.into(),
        how: How::Exchange,
        copy: Some(copy),
        planned: now,
        entries: entries.len() as u64,
    }));
    for e in &entries {
        rename.extend(msg_frame(&Msg::Entry { entry: e.clone() }));
    }
    rename.extend(msg_frame(&Msg::End));
    let (code, frames) = r.call(None, &rename);
    assert_eq!(code, 0, "{frames:?}");
    let sib = format!("/srv/demo/{}", sibling_name("app", RUN));
    assert!(r.p(&sib).join("data").is_dir());

    // The discard of the sibling, `/outside` bound beneath it: it stops at
    // the mountpoint, and nothing of `/outside` is removed.
    let mut discard = hello(Op::Discard);
    discard.extend(msg_frame(&Msg::Discard {
        path: APP.into(),
        sibling: now.unwrap(),
    }));
    discard.extend(msg_frame(&Msg::End));
    let sib_data = format!("{sib}/data");
    let (code, frames) = r.call(Some(("/outside", &sib_data)), &discard);
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((Refusal::EntryUnsupported, Some(sib_data.clone())))
    );
    assert_eq!(outside(&r), before, "the external directory is untouched");
    // Without the mount, the discard finishes.
    let (code, frames) = r.call(None, &discard);
    assert_eq!(code, 0, "{frames:?}");
    assert!(!r.p(&sib).exists());
    assert_eq!(outside(&r), before);
}

/// Review P221-C6: a destination whose contents cannot be compared is
/// still checked for mounts everywhere beneath it, on its own: a FIFO
/// sorted before a bound directory, and a directory the account cannot
/// read with a mount inside it, refuse the status (a mount boundary, not
/// unreadable content), so the restore stays blocked. Here the helper is
/// uid 0 of its namespace: where it keeps the capabilities that read a
/// mode-0000 directory, its content walk reaches the mount itself; where
/// it does not, the mount-safety walk checks the mount table (or, without
/// `/proc`, cannot establish safety, `io`). Either way it refuses, and
/// never answers `unreadable`.
#[test]
fn a_mount_behind_what_cannot_be_compared_still_refuses() {
    let r = root_or_skip!();
    let app = r.p(APP);
    mkdir(&app, 0o755);
    write(&app.join("VERSION"), "1", 0o644);
    mkdir(&r.p("/outside/sub"), 0o755);
    write(&r.p("/outside/precious.txt"), "keep me", 0o644);
    write(&r.p("/outside/sub/deep.txt"), "and me", 0o644);
    let before = outside(&r);
    let unreadable = |frames: &[Frame]| {
        frames
            .iter()
            .any(|f| matches!(f, Frame::Msg(Msg::Unreadable { .. })))
    };

    // A FIFO `a`, sorted before the bound directory `z`.
    nix::unistd::mkfifo(
        &app.join("a"),
        nix::sys::stat::Mode::from_bits_truncate(0o600),
    )
    .unwrap();
    mkdir(&app.join("z"), 0o755);
    // Without the mount: the FIFO alone is content that cannot be compared.
    let (code, frames) = r.call(None, &paths_req(Op::Status, true));
    assert_eq!(code, 0, "{frames:?}");
    assert!(unreadable(&frames), "{frames:?}");
    let (code, frames) = r.call(
        Some(("/outside", "/srv/demo/app/z")),
        &paths_req(Op::Status, true),
    );
    assert_eq!(code, 2, "{frames:?}");
    assert!(!unreadable(&frames), "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((Refusal::EntryUnsupported, Some("/srv/demo/app/z".into())))
    );
    std::fs::remove_file(app.join("a")).unwrap();
    std::fs::remove_dir(app.join("z")).unwrap();

    // A directory the account cannot read, a mount inside it.
    mkdir(&app.join("closed/m"), 0o755);
    set_mode(&app.join("closed"), 0o000);
    let (code, frames) = r.call(
        Some(("/outside", "/srv/demo/app/closed/m")),
        &paths_req(Op::Status, true),
    );
    set_mode(&app.join("closed"), 0o755);
    assert_eq!(code, 2, "{frames:?}");
    assert!(!unreadable(&frames), "{frames:?}");
    let (why, _) = refusal(&frames).unwrap();
    assert!(
        matches!(why, Refusal::EntryUnsupported | Refusal::Io),
        "{frames:?}"
    );
    assert_eq!(outside(&r), before, "the external directory is untouched");
}

/// Review P222's note (PLAN Task 28 Part B2b): the mount-safety walk's
/// fallback to the kernel's mount table, actually taken. The helper runs
/// as an account a mode-0000 directory is closed to (no capability), with
/// `/proc` mounted. Without a mount, the status answers `unreadable` for
/// the destination: its content walk could not enter the directory (so the
/// account is denied it), and the mount-safety walk established through
/// `/proc/self/mountinfo` that nothing beneath it is mounted (without the
/// table it would refuse, `io`). With a directory bound inside the closed
/// one, the status refuses at that mount point (`entry_unsupported`), which
/// only the mount table can show it, since the walk cannot enter.
#[test]
fn a_closed_directory_is_checked_for_mounts_through_the_mount_table() {
    let r = root_or_skip!();
    let app = r.p(APP);
    mkdir(&app, 0o755);
    write(&app.join("VERSION"), "1", 0o644);
    mkdir(&app.join("closed/m"), 0o755);
    write(&r.p("/outside/precious.txt"), "keep me", 0o644);
    mkdir(&r.p("/outside/sub"), 0o755);
    write(&r.p("/outside/sub/deep.txt"), "and me", 0o644);
    let before = outside(&r);
    let unreadable = |frames: &[Frame]| {
        frames.iter().find_map(|f| match f {
            Frame::Msg(Msg::Unreadable { code, detail }) => Some((*code, detail.clone())),
            _ => None,
        })
    };
    set_mode(&app.join("closed"), 0o000);
    // No mount: denied, and the mount table read.
    let (code, frames) = r.call_as(As::Account, None, &paths_req(Op::Status, true));
    assert_eq!(code, 0, "{frames:?}");
    assert!(
        unreadable(&frames).is_some(),
        "the account is denied the directory and the mount table showed no mount: {frames:?}"
    );
    assert_eq!(refusal(&frames), None, "{frames:?}");
    // A mount inside the closed directory: found through the mount table.
    let (code, frames) = r.call_as(
        As::Account,
        Some(("/outside", "/srv/demo/app/closed/m")),
        &paths_req(Op::Status, true),
    );
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(unreadable(&frames), None, "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((
            Refusal::EntryUnsupported,
            Some("/srv/demo/app/closed/m".into())
        )),
        "the fallback named the mount point, not io: {frames:?}"
    );
    set_mode(&app.join("closed"), 0o755);
    assert_eq!(outside(&r), before, "the external directory is untouched");
}
