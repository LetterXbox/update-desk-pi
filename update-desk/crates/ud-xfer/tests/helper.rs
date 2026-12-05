//! The account helper on a real file system, as the test's own account
//! (DESIGN 14.5 *As built (PLAN Task 28 Part B2)*): each request through
//! `host::serve_with` (or `serve_fd`, polling a pipe), the same code the
//! program runs, its runtime directory (where the item's lock is) a
//! temporary directory. Every directory is made with an explicit mode (a
//! build host's umask may differ). The test hooks (`test-hooks`) pause a
//! request or make one of its steps fail.

#![cfg(target_os = "linux")]

#[path = "../../../tests/support/reopen.rs"]
mod reopen;
#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ud_root_proto::{PathKind, Refusal};
use ud_xfer::host::hooks::{Hooks, Point};
use ud_xfer::host::{Config, serve_fd, serve_with};
use ud_xfer::proto::{
    Budget, Entry, Frame, How, Ident, LOCK_DIR_NAME, MAX_BACKUP_BYTES, MAX_META_BYTES,
    MAX_PATH_ENTRIES, Msg, Op, PROTOCOL, msg_frame, read_frame, sibling_name, write_data,
};

const RUN: &str = "0123456789abcdef0123456789abcdef";
/// The item every request names, but those of the tests that hold its
/// lock on purpose ([`ITEM2`]).
const ITEM: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const ITEM2: &str = "2222222222222222222222222222222222222222222222222222222222222222";
/// How long an ordinary request waits for the item's lock: other tests'
/// requests hold it briefly.
const WAIT_MS: u64 = 30_000;

thread_local! {
    /// The account's runtime directory for this test's requests: its
    /// fixture's private `runtime` (mode 0700), where the helper makes
    /// `update-desk-xfer`; removed with the fixture.
    static RUNTIME: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// This test's runtime directory (its fixture made it).
fn runtime() -> String {
    RUNTIME
        .with(|h| h.borrow().clone())
        .expect("the test's fixture gives it a runtime directory")
}

/// The item's lock file, for `item`.
fn lock_path(item: &str) -> PathBuf {
    Path::new(&runtime())
        .join(LOCK_DIR_NAME)
        .join(format!("{item}.lock"))
}

/// A configuration whose hook is `at`.
fn hooked(at: impl Fn(Point, &str) -> bool + Send + Sync + 'static) -> Config {
    Config {
        hooks: Some(Arc::new(Hooks {
            at: Box::new(at),
            limits: None,
        })),
        ..Config::at_runtime(&runtime())
    }
}

/// A configuration with lower bounds.
fn limited(limits: Budget) -> Config {
    Config {
        hooks: Some(Arc::new(Hooks {
            at: Box::new(|_, _| false),
            limits: Some(limits),
        })),
        ..Config::at_runtime(&runtime())
    }
}

/// Replaces the lock file `lock`, as another process of the account could:
/// the held one renamed away, a new one at its name (review P221-C3).
fn replace_lock(lock: &Path) {
    std::fs::rename(lock, lock.with_extension("old")).unwrap();
    write(lock, "", 0o600);
}

fn mkdir(p: &Path, mode: u32) {
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn write(p: &Path, body: &str, mode: u32) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A synthetic install: `<tmp>/root/app` with a tool, a library file and
/// a link; the account's runtime directory `<tmp>/runtime`.
struct Fixture {
    t: tempfile::TempDir,
    root: PathBuf,
    app: PathBuf,
}

fn fixture() -> Fixture {
    let t = tempfile::tempdir().unwrap();
    std::fs::set_permissions(t.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let runtime = t.path().join("runtime");
    mkdir(&runtime, 0o700);
    RUNTIME.with(|h| *h.borrow_mut() = Some(s(&runtime)));
    let root = t.path().join("root");
    mkdir(&root, 0o755);
    let app = root.join("app");
    mkdir(&app.join("bin"), 0o755);
    mkdir(&app.join("lib"), 0o750);
    mkdir(&app, 0o755);
    write(&app.join("bin/tool"), "v1", 0o755);
    write(&app.join("lib/a.txt"), "alpha", 0o640);
    symlink("bin/tool", app.join("current")).unwrap();
    Fixture { t, root, app }
}

fn s(p: &Path) -> String {
    p.to_str().unwrap().to_owned()
}

fn hello(op: Op) -> Vec<u8> {
    msg_frame(&Msg::Hello {
        protocol: PROTOCOL.into(),
        op,
        run: RUN.into(),
        item: ITEM.into(),
        wait_ms: WAIT_MS,
    })
}

/// `req` with its item and its wait for the lock replaced.
fn retag(req: &[u8], item: &str, wait_ms: u64) -> Vec<u8> {
    let mut r = req;
    let Some(Frame::Msg(Msg::Hello {
        protocol, op, run, ..
    })) = read_frame(&mut r).unwrap()
    else {
        panic!("not a request");
    };
    let mut v = msg_frame(&Msg::Hello {
        protocol,
        op,
        run,
        item: item.into(),
        wait_ms,
    });
    v.extend_from_slice(r);
    v
}

/// Serves one request: its exit status and its answer's frames. Without
/// a fixture there is no runtime directory, so no lock can be had.
fn call(req: &[u8]) -> (i32, Vec<Frame>) {
    match RUNTIME.with(|h| h.borrow().clone()) {
        Some(h) => call_with(&Config::at_runtime(&h), req),
        None => call_with(&Config::default(), req),
    }
}

/// [`call`] with `cfg`.
fn call_with(cfg: &Config, req: &[u8]) -> (i32, Vec<Frame>) {
    let mut out = Vec::new();
    let code = serve_with(cfg, &mut &req[..], &mut out);
    (code, frames_of(&out))
}

/// An answer's frames, checked to begin with `ready`.
fn frames_of(out: &[u8]) -> Vec<Frame> {
    let mut r = out;
    let mut frames = Vec::new();
    while let Some(f) = read_frame(&mut r).unwrap() {
        frames.push(f);
    }
    assert!(
        matches!(&frames[0], Frame::Msg(Msg::Ready { protocol, .. }) if protocol == PROTOCOL),
        "{frames:?}"
    );
    frames
}

/// A request's `hello` frame and its body, apart.
fn split_req(req: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut r = req;
    read_frame(&mut r).unwrap().unwrap();
    let n = req.len() - r.len();
    (req[..n].to_vec(), req[n..].to_vec())
}

fn refusal(frames: &[Frame]) -> Option<(Refusal, Option<String>)> {
    frames.iter().find_map(|f| match f {
        Frame::Msg(Msg::Refused { code, detail }) => Some((*code, detail.clone())),
        _ => None,
    })
}

fn paths_req(op: Op, paths: &[String], entries: bool) -> Vec<u8> {
    let mut v = hello(op);
    v.extend(msg_frame(&Msg::Paths {
        paths: paths.to_vec(),
        entries,
    }));
    v.extend(msg_frame(&Msg::End));
    v
}

/// What a backup kept: each path's entries, and the contents by SHA-256.
struct Kept {
    entries: BTreeMap<String, Vec<Entry>>,
    blobs: BTreeMap<String, Vec<u8>>,
}

fn backup(paths: &[String]) -> Kept {
    let (code, frames) = call(&paths_req(Op::Backup, paths, false));
    assert_eq!(code, 0, "{frames:?}");
    let mut kept = Kept {
        entries: BTreeMap::new(),
        blobs: BTreeMap::new(),
    };
    let mut current = String::new();
    let mut bytes = Vec::new();
    for f in frames {
        match f {
            Frame::Data(b) => bytes.extend(b),
            Frame::Msg(Msg::Hashed { sha256 }) => {
                kept.blobs.insert(sha256, std::mem::take(&mut bytes));
            }
            Frame::Msg(Msg::Path { path, .. }) => {
                kept.entries.insert(path.clone(), Vec::new());
                current = path;
            }
            Frame::Msg(Msg::Entry { entry }) => kept.entries.get_mut(&current).unwrap().push(entry),
            _ => {}
        }
    }
    kept
}

fn stage_req(kept: &Kept, paths: &[String]) -> Vec<u8> {
    let mut v = hello(Op::Stage);
    for p in paths {
        let entries = &kept.entries[p];
        v.extend(msg_frame(&Msg::Stage {
            path: p.clone(),
            entries: entries.len() as u64,
        }));
        for e in entries {
            v.extend(msg_frame(&Msg::Entry { entry: e.clone() }));
            if let Some(sha) = &e.sha256 {
                write_data(&mut v, &kept.blobs[sha]).unwrap();
            }
        }
    }
    v.extend(msg_frame(&Msg::End));
    v
}

/// Stages the copies: each path's copy and what its destination holds.
fn stage(kept: &Kept, paths: &[String]) -> BTreeMap<String, (Ident, Option<Ident>)> {
    let (code, frames) = call(&stage_req(kept, paths));
    assert_eq!(code, 0, "{frames:?}");
    frames
        .into_iter()
        .filter_map(|f| match f {
            Frame::Msg(Msg::Staged { path, copy, now }) => Some((path, (copy, now))),
            _ => None,
        })
        .collect()
}

fn rename_req(
    path: &str,
    how: How,
    copy: Option<Ident>,
    planned: Option<Ident>,
    entries: &[Entry],
) -> Vec<u8> {
    let mut v = hello(Op::Rename);
    v.extend(msg_frame(&Msg::Rename {
        path: path.into(),
        how,
        copy,
        planned,
        entries: entries.len() as u64,
    }));
    for e in entries {
        v.extend(msg_frame(&Msg::Entry { entry: e.clone() }));
    }
    v.extend(msg_frame(&Msg::End));
    v
}

/// What `status` says of one path: destination, sibling, entries.
fn status(path: &str) -> (Option<Ident>, Option<Ident>, Vec<Entry>) {
    let (code, frames) = call(&paths_req(Op::Status, &[path.to_owned()], true));
    assert_eq!(code, 0, "{frames:?}");
    let mut out = (None, None, Vec::new());
    for f in frames {
        match f {
            Frame::Msg(Msg::Path { dest, sibling, .. }) => {
                out.0 = dest;
                out.1 = sibling;
            }
            Frame::Msg(Msg::Entry { entry }) => out.2.push(entry),
            _ => {}
        }
    }
    out
}

fn discard_req(path: &str, sibling: Ident) -> Vec<u8> {
    let mut v = hello(Op::Discard);
    v.extend(msg_frame(&Msg::Discard {
        path: path.into(),
        sibling,
    }));
    v.extend(msg_frame(&Msg::End));
    v
}

/// Every name beneath `p`, sorted, with its kind and content.
fn listing(p: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(p: &Path, rel: &str, out: &mut Vec<String>) {
        let m = std::fs::symlink_metadata(p).unwrap();
        if m.file_type().is_symlink() {
            out.push(format!(
                "{rel} -> {}",
                std::fs::read_link(p).unwrap().display()
            ));
        } else if m.is_dir() {
            out.push(format!("{rel}/"));
            let mut names: Vec<_> = std::fs::read_dir(p)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            for n in names {
                walk(&p.join(&n), &format!("{rel}/{n}"), out);
            }
        } else {
            out.push(format!("{rel} = {}", std::fs::read_to_string(p).unwrap()));
        }
    }
    walk(p, "", &mut out);
    out
}

#[test]
fn backup_streams_each_file_once_with_its_entries_and_leaves_nothing() {
    let f = fixture();
    let path = s(&f.app);
    let before = listing(&f.root);
    let kept = backup(std::slice::from_ref(&path));
    let entries = &kept.entries[&path];
    let rels: Vec<(&str, PathKind)> = entries.iter().map(|e| (e.rel.as_str(), e.kind)).collect();
    assert_eq!(
        rels,
        vec![
            ("", PathKind::Directory),
            ("bin", PathKind::Directory),
            ("bin/tool", PathKind::File),
            ("current", PathKind::Symlink),
            ("lib", PathKind::Directory),
            ("lib/a.txt", PathKind::File),
        ]
    );
    let tool = &entries[2];
    assert_eq!((tool.mode, tool.size), (0o755, Some(2)));
    assert_eq!(kept.blobs[tool.sha256.as_ref().unwrap()], b"v1");
    assert_eq!(entries[3].target.as_deref(), Some("bin/tool"));
    assert_eq!(entries[4].mode, 0o750);
    // Nothing is left on the host: the probe removed its own files.
    assert_eq!(listing(&f.root), before);
}

#[test]
fn stage_and_one_exchange_put_the_whole_entry_back() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    // The update: a file added, one changed, a directory now a file.
    write(&f.app.join("new.txt"), "added", 0o644);
    write(&f.app.join("lib/a.txt"), "changed", 0o600);
    std::fs::remove_dir_all(f.app.join("bin")).unwrap();
    write(&f.app.join("bin"), "not a directory", 0o644);
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    let (dest, sibling, _) = status(&path);
    assert_eq!((dest, sibling), (now, Some(copy)));
    let (code, frames) = call(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        now,
        &kept.entries[&path],
    ));
    assert_eq!(code, 0, "{frames:?}");
    assert!(frames.contains(&Frame::Msg(Msg::Renamed { path: path.clone() })));
    // The path reads exactly as kept; the replaced entry is the sibling.
    let (dest, sibling, entries) = status(&path);
    assert_eq!((dest, sibling), (Some(copy), now));
    assert_eq!(entries, kept.entries[&path]);
    let sib = f.root.join(sibling_name("app", RUN));
    assert!(sib.join("new.txt").exists());
    // Discarding removes the replaced entry, only by its inode.
    let (code, frames) = call(&discard_req(&path, copy));
    assert_eq!(code, 2, "a different inode is not removed");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::ReplacedEntry);
    let (code, _) = call(&discard_req(&path, now.unwrap()));
    assert_eq!(code, 0);
    assert!(!sib.exists());
    assert_eq!(listing(&f.app), {
        let g = fixture();
        listing(&g.app)
    });
}

#[test]
fn an_entry_now_absent_is_put_back_with_noreplace() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    std::fs::remove_dir_all(&f.app).unwrap();
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    assert_eq!(now, None);
    // An exchange is refused for what is absent: the planned entry is not
    // there (nothing renamed).
    let (code, frames) = call(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        Some(copy),
        &kept.entries[&path],
    ));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::DestinationChanged);
    let (code, frames) = call(&rename_req(
        &path,
        How::Put,
        Some(copy),
        None,
        &kept.entries[&path],
    ));
    assert_eq!(code, 0, "{frames:?}");
    let (dest, sibling, entries) = status(&path);
    assert_eq!((dest, sibling), (Some(copy), None));
    assert_eq!(entries, kept.entries[&path]);
}

#[test]
fn a_path_absent_before_is_moved_aside() {
    let f = fixture();
    let path = s(&f.root.join("extra"));
    let kept = backup(std::slice::from_ref(&path));
    assert!(kept.entries[&path].is_empty(), "absent: no entries");
    mkdir(&f.root.join("extra"), 0o755);
    let (dest, _, _) = status(&path);
    let (code, frames) = call(&rename_req(&path, How::Remove, None, dest, &[]));
    assert_eq!(code, 0, "{frames:?}");
    assert!(!f.root.join("extra").exists());
    assert!(f.root.join(sibling_name("extra", RUN)).is_dir());
}

#[test]
fn a_changed_destination_or_copy_is_refused_before_the_rename() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    write(&f.app.join("new.txt"), "added", 0o644);
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    // The destination replaced between the stage and the rename.
    std::fs::rename(&f.app, f.root.join("moved")).unwrap();
    mkdir(&f.app, 0o755);
    let (code, frames) = call(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        now,
        &kept.entries[&path],
    ));
    assert_eq!(code, 2);
    assert_eq!(
        refusal(&frames),
        Some((Refusal::DestinationChanged, Some(path.clone())))
    );
    assert!(
        f.app.read_dir().unwrap().next().is_none(),
        "nothing renamed"
    );
    // The copy changed after its stage: never used.
    let sib = f.root.join(sibling_name("app", RUN));
    std::fs::set_permissions(&sib, std::fs::Permissions::from_mode(0o700)).unwrap();
    write(&sib.join("lib/a.txt"), "tampered", 0o640);
    let (dest, _, _) = status(&path);
    let (code, frames) = call(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        dest,
        &kept.entries[&path],
    ));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::RestoreUnverified);
}

#[test]
fn a_symlinked_or_shared_parent_is_refused() {
    let f = fixture();
    let path = s(&f.app);
    // A parent now a link.
    let real = f.root.parent().unwrap().join("real");
    std::fs::rename(&f.root, &real).unwrap();
    symlink(&real, &f.root).unwrap();
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&path), false));
    assert_eq!(code, 2);
    assert_eq!(
        refusal(&frames),
        Some((Refusal::PathParentUnusable, Some(s(&f.root))))
    );
    let (code, frames) = call(&paths_req(Op::Status, std::slice::from_ref(&path), true));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::PathParentUnusable);
    // A parent others may write in.
    std::fs::remove_file(&f.root).unwrap();
    std::fs::rename(&real, &f.root).unwrap();
    std::fs::set_permissions(&f.root, std::fs::Permissions::from_mode(0o775)).unwrap();
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&path), false));
    assert_eq!(code, 2);
    let root = s(&f.root);
    assert_eq!(
        refusal(&frames),
        Some((
            Refusal::PathParentUnusable,
            Some(format!("{root}: chmod g-w {root}"))
        ))
    );
}

/// An access ACL naming another user, with read, write and search.
fn named_user_acl(dir: &Path, uid: u32) {
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in [
        (0x01u16, 7u16, u32::MAX),
        (0x02, 7, uid),
        (0x04, 5, u32::MAX),
        (0x10, 7, u32::MAX),
        (0x20, 5, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(perm.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    rustix::fs::setxattr(
        dir,
        "system.posix_acl_access",
        &acl,
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
}

/// A parent or an ancestor another account may write in is refused,
/// whatever its group: writable by its group (the account's own primary
/// group, as Debian's umask 0002 leaves it, included), by others, or by a
/// named user through an access ACL. The refusal names the first such
/// directory and its one-line fix, and the fix makes it usable.
#[test]
fn a_parent_another_account_may_write_in_is_refused_with_its_fix() {
    use std::os::unix::fs::MetadataExt as _;
    let f = fixture();
    let path = s(&f.app);
    let root = s(&f.root);
    let req = paths_req(Op::Backup, std::slice::from_ref(&path), false);
    let mode = |p: &Path, m: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    };
    let refused = |want: String| {
        let (code, frames) = call(&req);
        assert_eq!(code, 2, "{want}: {frames:?}");
        assert_eq!(
            refusal(&frames),
            Some((Refusal::PathParentUnusable, Some(want.clone()))),
            "{want}"
        );
    };
    assert_eq!(
        std::fs::metadata(&f.root).unwrap().gid(),
        nix::unistd::getegid().as_raw(),
        "the parent's group is the account's own"
    );
    for (m, who) in [(0o775, "g"), (0o757, "o"), (0o777, "go")] {
        mode(&f.root, m);
        refused(format!("{root}: chmod {who}-w {root}"));
    }
    mode(&f.root, 0o755);
    let other = if nix::unistd::geteuid().as_raw() == 60_001 {
        60_002
    } else {
        60_001
    };
    named_user_acl(&f.root, other);
    let acl_mode = std::fs::metadata(&f.root).unwrap().mode() & 0o777;
    assert_eq!(acl_mode, 0o775, "the ACL's mask is the group bits");
    refused(format!("{root}: chmod g-w {root}"));
    mode(&f.root, acl_mode & !0o020);
    let (code, frames) = call(&req);
    assert_eq!(code, 0, "after chmod g-w, the ACL kept: {frames:?}");
    mode(&f.app, 0o775);
    let inner = format!("{path}/lib/a.txt");
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&inner), false));
    assert_eq!(code, 2);
    assert_eq!(
        refusal(&frames),
        Some((
            Refusal::PathParentUnusable,
            Some(format!("{path}: chmod g-w {path}"))
        )),
        "an ancestor of the account's"
    );
    mode(&f.app, 0o755);
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&inner), false));
    assert_eq!(code, 0, "{frames:?}");
}

#[test]
fn unsupported_entries_and_an_occupied_sibling_are_refused() {
    let f = fixture();
    let path = s(&f.app);
    std::fs::hard_link(f.app.join("lib/a.txt"), f.app.join("lib/b.txt")).unwrap();
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&path), false));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::EntryUnsupported);
    std::fs::remove_file(f.app.join("lib/b.txt")).unwrap();
    nix::unistd::mkfifo(
        &f.app.join("pipe"),
        nix::sys::stat::Mode::from_bits_truncate(0o600),
    )
    .unwrap();
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&path), false));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::EntryUnsupported);
    std::fs::remove_file(f.app.join("pipe")).unwrap();
    // A `.ssh` beneath the path.
    mkdir(&f.app.join(".ssh"), 0o700);
    let (code, frames) = call(&paths_req(Op::Backup, std::slice::from_ref(&path), false));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::PathRefused);
    std::fs::remove_dir(f.app.join(".ssh")).unwrap();
    let kept = backup(std::slice::from_ref(&path));
    // Something at the sibling's name the desk did not make.
    let sib = f.root.join(sibling_name("app", RUN));
    write(&sib, "someone's", 0o644);
    let (code, frames) = call(&stage_req(&kept, std::slice::from_ref(&path)));
    assert_eq!(code, 2);
    assert_eq!(
        refusal(&frames),
        Some((Refusal::StagingEntry, Some(s(&sib))))
    );
    assert_eq!(std::fs::read_to_string(&sib).unwrap(), "someone's");
}

#[test]
fn a_stage_whose_bytes_do_not_match_removes_its_copy() {
    let f = fixture();
    let path = s(&f.app);
    let mut kept = backup(std::slice::from_ref(&path));
    for b in kept.blobs.values_mut() {
        if b == b"alpha" {
            *b = b"alphx".to_vec();
        }
    }
    let (code, frames) = call(&stage_req(&kept, std::slice::from_ref(&path)));
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BackupUnusable);
    assert!(!f.root.join(sibling_name("app", RUN)).exists());
}

#[test]
fn a_request_it_cannot_read_is_refused() {
    let mut v = msg_frame(&Msg::Hello {
        protocol: "ud-xfer/0".into(),
        op: Op::Status,
        run: RUN.into(),
        item: ITEM.into(),
        wait_ms: WAIT_MS,
    });
    v.extend(msg_frame(&Msg::End));
    let (code, frames) = call(&v);
    assert_eq!(code, 1);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BadMessage);
    let (code, _) = call(b"not frames");
    assert_eq!(code, 1);
    let mut v = hello(Op::Backup);
    v.extend(msg_frame(&Msg::Paths {
        paths: vec!["/srv/b".into(), "/srv/a".into()],
        entries: false,
    }));
    v.extend(msg_frame(&Msg::End));
    let (code, frames) = call(&v);
    assert_eq!(code, 2);
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BadArgument);
}

#[test]
fn a_request_must_name_its_item_and_a_bounded_wait() {
    let path = "/srv/demo/app".to_owned();
    let req = paths_req(Op::Status, std::slice::from_ref(&path), false);
    for (item, wait) in [("not-an-item", WAIT_MS), (ITEM, 10 * 60 * 1000 + 1)] {
        let (code, frames) = call(&retag(&req, item, wait));
        assert_eq!(code, 1, "{frames:?}");
        assert_eq!(refusal(&frames).unwrap().0, Refusal::BadMessage);
    }
    // The lock is not had without a runtime directory to keep it in.
    let mut out = Vec::new();
    let code = serve_with(&Config::default(), &mut &req[..], &mut out);
    assert_eq!(code, 2);
}

/// Review P219-C1: once `renameat2` succeeded, a failure to read what it
/// left, or to sync the parent, is `unsettled`, never a refusal (which
/// would tell the desk that nothing was renamed): the rename stands.
#[test]
fn failures_after_the_rename_are_unsettled_not_refused() {
    for point in [Point::AfterRename, Point::BeforeSync] {
        let f = fixture();
        let path = s(&f.app);
        let kept = backup(std::slice::from_ref(&path));
        write(&f.app.join("new.txt"), "added", 0o644);
        let staged = stage(&kept, std::slice::from_ref(&path));
        let (copy, now) = staged[&path];
        let cfg = hooked(move |p, _| p == point);
        let (code, frames) = call_with(
            &cfg,
            &rename_req(&path, How::Exchange, Some(copy), now, &kept.entries[&path]),
        );
        assert_eq!(code, 2, "{point:?}: {frames:?}");
        assert!(refusal(&frames).is_none(), "{point:?}: {frames:?}");
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, Frame::Msg(Msg::Unsettled { path: p, .. }) if *p == path)),
            "{point:?}: {frames:?}"
        );
        // The rename was made: the copy is the path, the entry it replaced
        // the sibling.
        let (dest, sibling, entries) = status(&path);
        assert_eq!((dest, sibling), (Some(copy), now), "{point:?}");
        assert_eq!(entries, kept.entries[&path]);
    }
}

/// Review P219-C2: a rename paused before `renameat2`, or after it and
/// before the parent's sync, holds the item's lock; a `status` racing it
/// is busy (it reads nothing it could settle on), and reads the result
/// once the rename has finished. `flock` belongs to the open file
/// description, so the two requests of this one process contend as two
/// helpers would.
#[test]
fn a_status_racing_a_paused_rename_is_busy_until_it_ends() {
    for point in [Point::BeforeRename, Point::BeforeSync] {
        let f = fixture();
        let path = s(&f.app);
        let kept = backup(std::slice::from_ref(&path));
        write(&f.app.join("new.txt"), "added", 0o644);
        let staged = stage(&kept, std::slice::from_ref(&path));
        let (copy, now) = staged[&path];
        let (paused_tx, paused) = mpsc::channel::<()>();
        let (go, go_rx) = mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let paused_tx = Mutex::new(paused_tx);
        let cfg = hooked(move |p, _| {
            if p == point {
                paused_tx.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
            }
            false
        });
        let req = retag(
            &rename_req(&path, How::Exchange, Some(copy), now, &kept.entries[&path]),
            ITEM2,
            WAIT_MS,
        );
        let renaming = std::thread::spawn(move || call_with(&cfg, &req));
        paused.recv_timeout(Duration::from_secs(30)).unwrap();
        let ask = retag(
            &paths_req(Op::Status, std::slice::from_ref(&path), false),
            ITEM2,
            200,
        );
        let (code, frames) = call(&ask);
        assert_eq!(code, 2, "{point:?}: {frames:?}");
        assert!(frames.contains(&Frame::Msg(Msg::Busy)), "{frames:?}");
        assert!(
            !frames
                .iter()
                .any(|f| matches!(f, Frame::Msg(Msg::Path { .. }))),
            "a busy status says nothing of the path: {frames:?}"
        );
        // A discard racing it waits as well.
        let (code, frames) = call(&retag(&discard_req(&path, copy), ITEM2, 200));
        assert_eq!(code, 2, "{frames:?}");
        assert!(frames.contains(&Frame::Msg(Msg::Busy)), "{frames:?}");
        go.send(()).unwrap();
        let (code, frames) = renaming.join().unwrap();
        assert_eq!(code, 0, "{point:?}: {frames:?}");
        // The lock released: the status is final, and reads it done.
        let (code, frames) = call(&retag(&ask, ITEM2, WAIT_MS));
        assert_eq!(code, 0, "{frames:?}");
        let found = frames.iter().find_map(|f| match f {
            Frame::Msg(Msg::Path { dest, sibling, .. }) => Some((*dest, *sibling)),
            _ => None,
        });
        assert_eq!(found, Some((Some(copy), now)), "{point:?}");
    }
}

/// Review P219-C3: a name another process takes after the stage found it
/// free is never adopted, nor removed: only what this request created is
/// cleaned up, by the inode its creation gave.
#[test]
fn a_name_taken_after_its_check_is_never_removed() {
    let f = fixture();
    let app = s(&f.app);
    let single = f.root.join("single.txt");
    write(&single, "one file", 0o644);
    let single = s(&single);
    let paths = vec![app.clone(), single.clone()];
    let kept = backup(&paths);
    let taken = f.root.join(sibling_name("single.txt", RUN));
    let at = taken.clone();
    let wanted = single.clone();
    let cfg = hooked(move |p, path| {
        if p == Point::StageNameFree && path == wanted {
            // Another process of the account, between the check and the
            // creation.
            mkdir(&at, 0o755);
            write(&at.join("precious"), "keep me", 0o644);
        }
        false
    });
    let (code, frames) = call_with(&cfg, &stage_req(&kept, &paths));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((Refusal::StagingEntry, Some(s(&taken))))
    );
    assert_eq!(
        std::fs::read_to_string(taken.join("precious")).unwrap(),
        "keep me"
    );
    // The first path's copy, which this request made, is removed.
    assert!(!f.root.join(sibling_name("app", RUN)).exists());
}

/// Review P219-C4, C5: a stage's entries, their metadata and its files'
/// bytes are bounded for the whole request, not per path; a rename's
/// entries likewise. A refused stage leaves no copy.
#[test]
fn a_stage_and_a_rename_are_bounded_per_request() {
    let f = fixture();
    let other = f.root.join("other");
    mkdir(&other, 0o755);
    write(&other.join("x"), "x", 0o644);
    write(&other.join("y"), "y", 0o644);
    let paths = vec![s(&f.app), s(&other)];
    let kept = backup(&paths);
    assert_eq!(
        (kept.entries[&paths[0]].len(), kept.entries[&paths[1]].len()),
        (6, 3)
    );
    let full = Budget {
        entries: MAX_PATH_ENTRIES,
        meta: MAX_META_BYTES,
        bytes: MAX_BACKUP_BYTES,
    };
    let left = |f: &Fixture| {
        ["app", "other"]
            .iter()
            .filter(|n| f.root.join(sibling_name(n, RUN)).exists())
            .count()
    };
    // Each path within 8 entries, the request not.
    let cfg = limited(Budget { entries: 8, ..full });
    let (code, frames) = call_with(&cfg, &stage_req(&kept, &paths));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BackupLimit);
    assert_eq!(left(&f), 0);
    // 9 bytes of files in all (2 + 5 + 1 + 1), 8 allowed.
    let cfg = limited(Budget { bytes: 8, ..full });
    let (code, frames) = call_with(&cfg, &stage_req(&kept, &paths));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BackupLimit);
    assert_eq!(left(&f), 0);
    // The metadata of a few entries.
    let cfg = limited(Budget { meta: 600, ..full });
    let (code, frames) = call_with(&cfg, &stage_req(&kept, &paths));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BackupLimit);
    assert_eq!(left(&f), 0);
    // Within the bounds, it is built.
    let staged = stage(&kept, &paths);
    let (copy, now) = staged[&paths[0]];
    // A rename's entries beyond its bound: nothing renamed.
    let cfg = limited(Budget { entries: 3, ..full });
    let (code, frames) = call_with(
        &cfg,
        &rename_req(
            &paths[0],
            How::Exchange,
            Some(copy),
            now,
            &kept.entries[&paths[0]],
        ),
    );
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BackupLimit);
    let (dest, sibling, _) = status(&paths[0]);
    assert_eq!((dest, sibling), (now, Some(copy)));
}

/// Review P219-C8: a destination whose contents cannot be compared (a
/// FIFO, a socket, a hard link, an unreadable file or directory) is still
/// identified by `status`, which says it cannot read it, and is replaced
/// whole; what it set aside is then discarded. Each cause on its own
/// (review P221's note), so none hides another.
#[test]
fn a_destination_that_cannot_be_compared_is_still_replaced() {
    for cause in [
        "fifo",
        "socket",
        "hard link",
        "closed file",
        "closed directory",
    ] {
        let f = fixture();
        let path = s(&f.app);
        let kept = backup(std::slice::from_ref(&path));
        let mut _sock = None;
        // A closed directory is opened again however the case ends, where
        // the exchange may have moved it too, so the fixture can be removed.
        let mut _open = Vec::new();
        match cause {
            "fifo" => nix::unistd::mkfifo(
                &f.app.join("pipe"),
                nix::sys::stat::Mode::from_bits_truncate(0o600),
            )
            .unwrap(),
            "socket" => {
                _sock = Some(std::os::unix::net::UnixListener::bind(f.app.join("sock")).unwrap());
            }
            "hard link" => {
                std::fs::hard_link(f.app.join("lib/a.txt"), f.app.join("lib/b.txt")).unwrap();
            }
            "closed file" => write(&f.app.join("closed.txt"), "secret", 0o000),
            _ => {
                mkdir(&f.app.join("closed"), 0o755);
                write(&f.app.join("closed/inside"), "x", 0o644);
                _open.push(reopen::Reopen {
                    path: f.root.join(sibling_name("app", RUN)).join("closed"),
                    mode: 0o755,
                });
                _open.push(reopen::Reopen::close(f.app.join("closed"), 0o000, 0o755));
            }
        }
        let (code, frames) = call(&paths_req(Op::Status, std::slice::from_ref(&path), true));
        assert_eq!(code, 0, "{cause}: {frames:?}");
        let dest = frames.iter().find_map(|f| match f {
            Frame::Msg(Msg::Path { dest, .. }) => Some(*dest),
            _ => None,
        });
        let dest = dest.flatten().expect("the destination is identified");
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, Frame::Msg(Msg::Unreadable { .. }))),
            "{cause}: {frames:?}"
        );
        assert!(
            !frames
                .iter()
                .any(|f| matches!(f, Frame::Msg(Msg::Entry { .. }))),
            "{cause}: no entries in place of what cannot be compared: {frames:?}"
        );
        let staged = stage(&kept, std::slice::from_ref(&path));
        let (copy, now) = staged[&path];
        assert_eq!(now, Some(dest), "{cause}");
        let (code, frames) = call(&rename_req(
            &path,
            How::Exchange,
            Some(copy),
            now,
            &kept.entries[&path],
        ));
        assert_eq!(code, 0, "{cause}: {frames:?}");
        let (_, _, entries) = status(&path);
        assert_eq!(entries, kept.entries[&path], "{cause}");
        let (code, frames) = call(&discard_req(&path, dest));
        assert_eq!(code, 0, "{cause}: {frames:?}");
        assert!(!f.root.join(sibling_name("app", RUN)).exists(), "{cause}");
    }
}

/// The kept attributes round-trip where the test's file system has them
/// (review P219's note): `user.*` attributes, an access ACL, a directory's
/// default ACL and the access ACL its child inherited, a supplementary
/// group; and an ACL the restored entries would inherit from the parent
/// now is not kept on them. What the file system (`ENOTSUP`) or the
/// account lacks is reported skipped; any other error setting an
/// attribute fails the test.
#[test]
fn kept_attributes_round_trip() {
    use rustix::fs::XattrFlags;
    let f = fixture();
    let path = s(&f.app);
    let uid = nix::unistd::geteuid().as_raw();
    let notice = |what: &str| skip::report(what, "the file system or the account lacks it");
    // Whatever is skipped, the plain entries are still kept and put back,
    // so the test still checks something real.
    let set = |p: &Path, name: &str, value: &[u8]| -> bool {
        let what = format!("setting {name} on {}", p.display());
        let ok = skip::supported(
            &what,
            rustix::fs::lsetxattr(p, name, value, XattrFlags::empty()),
        );
        if !ok {
            notice(&format!("{name} on {}", p.display()));
        }
        ok
    };
    // ACL entries: (tag, perm, id); undefined ids for the owner's entries.
    let acl = |entries: &[(u16, u16, u32)]| {
        let mut v = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            v.extend(tag.to_le_bytes());
            v.extend(perm.to_le_bytes());
            v.extend(id.to_le_bytes());
        }
        v
    };
    const ANY: u32 = u32::MAX;
    let (user_obj, user, group_obj, mask, other) = (0x01, 0x02, 0x04, 0x10, 0x20);
    let mut expect: Vec<(&str, &str)> = Vec::new();
    if set(&f.app.join("bin/tool"), "user.demo", b"tool") {
        expect.push(("bin/tool", "user.demo"));
    }
    if set(&f.app.join("lib"), "user.dir", b"lib") {
        expect.push(("lib", "user.dir"));
    }
    let access = acl(&[
        (user_obj, 6, ANY),
        (user, 4, uid),
        (group_obj, 4, ANY),
        (mask, 4, ANY),
        (other, 0, ANY),
    ]);
    if set(&f.app.join("lib/a.txt"), "system.posix_acl_access", &access) {
        expect.push(("lib/a.txt", "system.posix_acl_access"));
    }
    let default = acl(&[
        (user_obj, 7, ANY),
        (user, 5, uid),
        (group_obj, 5, ANY),
        (mask, 5, ANY),
        (other, 5, ANY),
    ]);
    mkdir(&f.app.join("shared"), 0o755);
    if set(&f.app.join("shared"), "system.posix_acl_default", &default) {
        expect.push(("shared", "system.posix_acl_default"));
        // Made after: it inherits an access ACL.
        write(&f.app.join("shared/child.txt"), "inherits", 0o644);
        expect.push(("shared/child.txt", "system.posix_acl_access"));
    }
    let me = nix::unistd::getegid();
    let other_group = nix::unistd::getgroups()
        .unwrap_or_default()
        .into_iter()
        .find(|g| *g != me);
    match other_group {
        Some(g) => nix::unistd::chown(&f.app.join("lib/a.txt"), None, Some(g)).unwrap(),
        None => notice("a supplementary group (the account has one group)"),
    }
    let kept = backup(std::slice::from_ref(&path));
    let entries = &kept.entries[&path];
    for (rel, name) in &expect {
        let e = entries.iter().find(|e| e.rel == *rel).unwrap();
        assert!(
            e.xattrs.iter().any(|x| x.name == *name),
            "{rel} keeps {name}: {e:?}"
        );
    }
    if let Some(g) = other_group {
        let e = entries.iter().find(|e| e.rel == "lib/a.txt").unwrap();
        assert_eq!(e.gid, g.as_raw());
    }
    // The parent now passes a default ACL on to what is made in it: the
    // restored entries must not keep it.
    if !set(&f.root, "system.posix_acl_default", &default) {
        notice("an inherited ACL at the restore");
    }
    std::fs::set_permissions(&f.app, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&f.app).unwrap();
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    let (code, frames) = call(&rename_req(&path, How::Put, Some(copy), now, entries));
    assert_eq!(code, 0, "{frames:?}");
    let (_, _, restored) = status(&path);
    assert_eq!(&restored, entries);
}

/// A request whose answer is read after it ends: its exit status and its
/// answer's frames.
type Answered = (i32, Vec<Frame>);

/// `cfg`'s request read from `r` (a pipe the test writes) on a thread.
fn served_from(cfg: Config, mut r: std::io::PipeReader) -> std::thread::JoinHandle<Answered> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let code = serve_with(&cfg, &mut r, &mut out);
        (code, frames_of(&out))
    })
}

/// Review P221-C2: a rename paused before it takes the item's lock (a
/// removal, which needs no copy), whose desk then lost its connection. The
/// desk sends a mutating request's body only after `locked`, so it sent
/// only the `hello`: a `status` that takes the lock reads the namespace as
/// it was, and the paused helper, once it resumes, finds no body and
/// changes nothing.
#[test]
fn a_rename_paused_before_its_lock_changes_nothing_once_its_connection_is_lost() {
    let f = fixture();
    let extra = f.root.join("extra");
    let path = s(&extra);
    let kept = backup(std::slice::from_ref(&path));
    assert!(kept.entries[&path].is_empty(), "absent before the run");
    mkdir(&extra, 0o755);
    write(&extra.join("made.txt"), "by the update", 0o644);
    let (dest, _, _) = status(&path);
    assert!(dest.is_some());
    let (paused_tx, paused) = mpsc::channel::<()>();
    let (go, go_rx) = mpsc::channel::<()>();
    let (paused_tx, go_rx) = (Mutex::new(paused_tx), Mutex::new(go_rx));
    let cfg = hooked(move |p, _| {
        if p == Point::BeforeLock {
            paused_tx.lock().unwrap().send(()).unwrap();
            go_rx.lock().unwrap().recv().unwrap();
        }
        false
    });
    let (hello, _body) = split_req(&rename_req(&path, How::Remove, None, dest, &[]));
    let (r, mut w) = std::io::pipe().unwrap();
    w.write_all(&hello).unwrap();
    let renaming = served_from(cfg, r);
    paused.recv_timeout(Duration::from_secs(30)).unwrap();
    // The connection is lost before `locked`: the body was never sent.
    drop(w);
    // The status the desk settles with has the lock: the path as it was.
    let (now, sibling, _) = status(&path);
    assert_eq!((now, sibling), (dest, None));
    go.send(()).unwrap();
    let (code, frames) = renaming.join().unwrap();
    assert_eq!(code, 1, "{frames:?}");
    assert!(frames.contains(&Frame::Msg(Msg::Locked)), "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::BadMessage);
    assert_eq!(
        std::fs::read_to_string(extra.join("made.txt")).unwrap(),
        "by the update",
        "nothing removed"
    );
    assert!(!f.root.join(sibling_name("extra", RUN)).exists());
    let (now, sibling, _) = status(&path);
    assert_eq!((now, sibling), (dest, None));
}

/// Review P221-C2: the helper's own deadline. A body that begins later
/// than `body_wait` after `locked` changes nothing (`expired`); and with
/// its input polled, as the program's is, a helper whose body never comes
/// gives the lock up, its input still open.
#[test]
fn a_body_after_the_helpers_wait_changes_nothing() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    write(&f.app.join("new.txt"), "added", 0o644);
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    let (hello, body) = split_req(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        now,
        &kept.entries[&path],
    ));
    let quick = || Config {
        body_wait: Duration::from_millis(200),
        ..Config::at_runtime(&runtime())
    };
    // The body sent late.
    let (r, mut w) = std::io::pipe().unwrap();
    w.write_all(&hello).unwrap();
    let late = served_from(quick(), r);
    std::thread::sleep(Duration::from_millis(800));
    w.write_all(&body).unwrap();
    drop(w);
    let (code, frames) = late.join().unwrap();
    assert_eq!(code, 2, "{frames:?}");
    assert!(frames.contains(&Frame::Msg(Msg::Locked)), "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::Expired);
    let (dest, sibling, _) = status(&path);
    assert_eq!((dest, sibling), (now, Some(copy)), "nothing renamed");
    // No body, the input left open: the poll gives up, the lock is free.
    let (mut r, mut w) = std::io::pipe().unwrap();
    w.write_all(&hello).unwrap();
    let cfg = quick();
    let waiting = std::thread::spawn(move || {
        let mut out = Vec::new();
        let code = serve_fd(&cfg, &mut r, &mut out);
        (code, frames_of(&out))
    });
    let (code, frames) = waiting.join().unwrap();
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::Expired);
    let ask = retag(
        &paths_req(Op::Status, std::slice::from_ref(&path), false),
        ITEM,
        0,
    );
    let (code, frames) = call(&ask);
    assert_eq!(code, 0, "the lock was given up: {frames:?}");
    drop(w);
    let (dest, sibling, _) = status(&path);
    assert_eq!((dest, sibling), (now, Some(copy)), "nothing renamed");
}

/// Review P222's note (PLAN Task 28 Part B2b): the body deadline bounds
/// the wait for the body to *begin*. A first frame that has begun but not
/// ended by then keeps the helper reading it, past the deadline, holding
/// the item's lock: meanwhile a `status` answers `busy`, so nothing is
/// concluded from it. Once the frame ends, the deadline is checked: the
/// request is `expired`, nothing renamed, and the lock free again.
#[test]
fn a_partial_first_frame_past_the_deadline_keeps_the_lock() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    write(&f.app.join("new.txt"), "added", 0o644);
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    let (hello, body) = split_req(&rename_req(
        &path,
        How::Exchange,
        Some(copy),
        now,
        &kept.entries[&path],
    ));
    let wait = Duration::from_millis(200);
    let cfg = Config {
        body_wait: wait,
        ..Config::at_runtime(&runtime())
    };
    let (mut r, mut w) = std::io::pipe().unwrap();
    let (mut answer, mut out) = std::io::pipe().unwrap();
    // The `hello`, and three bytes of the body's first frame's header.
    w.write_all(&hello).unwrap();
    w.write_all(&body[..3]).unwrap();
    let helper = std::thread::spawn(move || serve_fd(&cfg, &mut r, &mut out));
    // The helper holds the lock once it has said `locked`.
    let mut seen = Vec::new();
    while !seen.contains(&Frame::Msg(Msg::Locked)) {
        match read_frame(&mut answer).unwrap() {
            Some(f) => seen.push(f),
            None => panic!("the helper ended before `locked`: {seen:?}"),
        }
    }
    let locked_at = std::time::Instant::now();
    // Past the deadline, the frame still partial: a status is busy.
    std::thread::sleep(wait * 4);
    let ask = retag(
        &paths_req(Op::Status, std::slice::from_ref(&path), false),
        ITEM,
        0,
    );
    let (code, frames) = call(&ask);
    assert_eq!(code, 2, "{frames:?}");
    assert!(frames.contains(&Frame::Msg(Msg::Busy)), "{frames:?}");
    assert!(!helper.is_finished(), "still reading the partial frame");
    // The frame completed: expired, nothing renamed.
    assert!(locked_at.elapsed() > wait);
    w.write_all(&body[3..]).unwrap();
    drop(w);
    let code = helper.join().unwrap();
    while let Some(f) = read_frame(&mut answer).unwrap() {
        seen.push(f);
    }
    assert_eq!(code, 2, "{seen:?}");
    assert_eq!(refusal(&seen).unwrap().0, Refusal::Expired, "{seen:?}");
    assert!(!seen.contains(&Frame::Msg(Msg::Done)), "{seen:?}");
    let (dest, sibling, _) = status(&path);
    assert_eq!((dest, sibling), (now, Some(copy)), "nothing renamed");
    let (code, frames) = call(&ask);
    assert_eq!(code, 0, "the lock is free again: {frames:?}");
}

/// Review P221-C3: the item's lock is in the account's runtime directory,
/// which no request may name, lie within or contain (`path_refused`); a
/// runtime directory that is missing, or not the account's own 0700,
/// refuses before anything is done, a backup included, so the item does
/// not start.
#[test]
fn the_runtime_directory_holds_the_lock_and_is_never_a_target() {
    let f = fixture();
    let rt = PathBuf::from(runtime());
    let path = s(&f.app);
    let (code, frames) = call(&paths_req(Op::Status, std::slice::from_ref(&path), false));
    assert_eq!(code, 0, "{frames:?}");
    assert!(lock_path(ITEM).is_file());
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&rt.join(LOCK_DIR_NAME)), 0o700);
    for p in [
        rt.join(LOCK_DIR_NAME),
        rt.join("x/y"),
        rt.clone(),
        f.t.path().to_path_buf(),
    ] {
        let p = s(&p);
        for op in [Op::Backup, Op::Status] {
            let (code, frames) = call(&paths_req(op, std::slice::from_ref(&p), false));
            assert_eq!(code, 2, "{op:?} {p}: {frames:?}");
            assert_eq!(
                refusal(&frames),
                Some((Refusal::PathRefused, Some(p.clone()))),
                "{op:?} {p}"
            );
        }
        let mut stage = hello(Op::Stage);
        stage.extend(msg_frame(&Msg::Stage {
            path: p.clone(),
            entries: 1,
        }));
        stage.extend(msg_frame(&Msg::End));
        let some = Ident {
            dev_major: 0,
            dev_minor: 1,
            ino: 2,
        };
        for req in [stage, discard_req(&p, some)] {
            let (code, frames) = call(&req);
            assert_eq!(code, 2, "{p}: {frames:?}");
            assert_eq!(
                refusal(&frames),
                Some((Refusal::PathRefused, Some(p.clone()))),
                "{p}"
            );
        }
    }
    // A runtime directory missing (the account does not linger), or not
    // the account's own 0700: the backup refuses, nothing probed.
    let before = listing(&f.root);
    let backup_req = paths_req(Op::Backup, std::slice::from_ref(&path), false);
    let missing = s(&rt.join("missing"));
    let (code, frames) = call_with(&Config::at_runtime(&missing), &backup_req);
    assert_eq!(code, 2, "{frames:?}");
    let (why, detail) = refusal(&frames).unwrap();
    assert_eq!(why, Refusal::PathParentUnusable);
    assert!(detail.unwrap().contains("lingering"), "{frames:?}");
    std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o750)).unwrap();
    let (code, frames) = call(&backup_req);
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(refusal(&frames).unwrap().0, Refusal::PathParentUnusable);
    std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(listing(&f.root), before);
}

/// Review P221-C3: a lock whose path comes to name another file while a
/// request holds it makes the request's answer `unsettled`, never done: a
/// rename (made, but not said done) and a status (nothing it read may be
/// concluded from).
#[test]
fn a_lock_replaced_while_held_is_unsettled() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    write(&f.app.join("new.txt"), "added", 0o644);
    let staged = stage(&kept, std::slice::from_ref(&path));
    let (copy, now) = staged[&path];
    let lock = lock_path(ITEM);
    let at = lock.clone();
    let cfg = hooked(move |p, _| {
        if p == Point::BeforeSync {
            replace_lock(&at);
        }
        false
    });
    let (code, frames) = call_with(
        &cfg,
        &rename_req(&path, How::Exchange, Some(copy), now, &kept.entries[&path]),
    );
    assert_eq!(code, 2, "{frames:?}");
    assert!(
        frames.iter().any(|f| matches!(f,
            Frame::Msg(Msg::Unsettled { path: p, detail }) if *p == path && detail.contains("lock"))),
        "{frames:?}"
    );
    assert!(
        !frames
            .iter()
            .any(|f| matches!(f, Frame::Msg(Msg::Renamed { .. }))),
        "{frames:?}"
    );
    let (dest, sibling, _) = status(&path);
    assert_eq!((dest, sibling), (Some(copy), now), "the rename was made");
    let at = lock.clone();
    let cfg = hooked(move |p, _| {
        if p == Point::StatusSync {
            replace_lock(&at);
        }
        false
    });
    let (code, frames) = call_with(
        &cfg,
        &paths_req(Op::Status, std::slice::from_ref(&path), false),
    );
    assert_eq!(code, 2, "{frames:?}");
    assert!(
        frames
            .iter()
            .any(|f| matches!(f, Frame::Msg(Msg::Unsettled { .. }))),
        "{frames:?}"
    );
    assert!(!frames.contains(&Frame::Msg(Msg::Done)), "{frames:?}");
}

/// Review P221-C4: a directory another process of the account puts at the
/// copy's name between its `mkdirat` and its opening is not adopted: the
/// stage refuses (`staging_entry`) and leaves it, and what it holds, alone.
#[test]
fn a_directory_put_at_the_copys_name_after_its_creation_is_left_alone() {
    let f = fixture();
    let path = s(&f.app);
    let kept = backup(std::slice::from_ref(&path));
    let sib = f.root.join(sibling_name("app", RUN));
    let aside = f.root.join("made-by-the-stage");
    let (at, to) = (sib.clone(), aside.clone());
    let cfg = hooked(move |p, _| {
        if p == Point::TopMade {
            std::fs::rename(&at, &to).unwrap();
            mkdir(&at, 0o755);
            write(&at.join("precious"), "keep me", 0o644);
        }
        false
    });
    let (code, frames) = call_with(&cfg, &stage_req(&kept, std::slice::from_ref(&path)));
    assert_eq!(code, 2, "{frames:?}");
    assert_eq!(
        refusal(&frames),
        Some((Refusal::StagingEntry, Some(s(&sib))))
    );
    assert_eq!(
        std::fs::read_to_string(sib.join("precious")).unwrap(),
        "keep me"
    );
    assert!(
        aside.is_dir(),
        "what the stage made, set aside, is not sought"
    );
}

/// Review P221-C1: a status syncs each path's parent, under the lock,
/// before it says anything of it; one it cannot sync is `unsettled`, so
/// nothing it read is concluded from.
#[test]
fn a_status_syncs_each_parent_or_is_unsettled() {
    let f = fixture();
    let path = s(&f.app);
    let req = paths_req(Op::Status, std::slice::from_ref(&path), false);
    let (code, frames) = call_with(&hooked(|p, _| p == Point::StatusSync), &req);
    assert_eq!(code, 2, "{frames:?}");
    assert!(
        frames.iter().any(|f| matches!(f,
            Frame::Msg(Msg::Unsettled { path: p, detail }) if *p == path && detail.contains("synced"))),
        "{frames:?}"
    );
    assert!(
        !frames
            .iter()
            .any(|f| matches!(f, Frame::Msg(Msg::Path { .. }))),
        "nothing said of the path: {frames:?}"
    );
    let synced = Arc::new(AtomicBool::new(false));
    let seen = synced.clone();
    let cfg = hooked(move |p, _| {
        if p == Point::StatusSync {
            seen.store(true, Ordering::SeqCst);
        }
        false
    });
    let (code, frames) = call_with(&cfg, &req);
    assert_eq!(code, 0, "{frames:?}");
    assert!(synced.load(Ordering::SeqCst));
}
