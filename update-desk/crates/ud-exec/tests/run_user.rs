//! sqlite and proc: user-level items, their backups kept on the desk and
//! restored as the account (PLAN Task 28 Part B2; DESIGN 14.5 *Backups*,
//! *Replacing a path*, *As built (PLAN Task 28 Part B2)*). The item runs
//! through `ud_exec::run` over the run fixture's fake host, whose streamed
//! calls are answered by the real account helper (`ud_xfer::host::serve_with`,
//! the program's own code, its runtime directory a temporary directory) on
//! a synthetic install in a temporary directory, as the test's own
//! account, request and answer streamed both ways as a program's are (the
//! helper's admission, review P221-C2). A test may give the helper hooks
//! (`test-hooks`), or make the host's answer hostile. Everything here is
//! synthetic.

#![cfg(target_os = "linux")]
// The run fixture names more than these tests use.
#![allow(dead_code, unused_imports)]

#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::fd::AsFd as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sha2::{Digest, Sha256};
use store_common::{
    CLICK_FP, ClickFixture, card_run, card_run_with, click_fixture, click_local_enrolment,
    click_remote_enrolment, click_wrapper, fetched, open_with_catalog, read, t, v2_card,
};
use ud_adapters::health::HttpAnswer;
use ud_adapters::root::{RunMessage, RunSigner, Scope, SignError, Signed, sign_run_message};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_core::checker::ItemAccount;
use ud_core::click::ClickItem;
use ud_core::clock::{Clock, TestClock};
use ud_core::enrolment::HostCapability;
use ud_core::hosts::HostSpec;
use ud_core::machine::{
    Backup, FileParser, HttpCheck, HttpExpect, InstalledReader, ItemLocks, MachineSections, Update,
};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_core::version::{Constraint, Scheme};
use ud_exec::account_copy::{self, AccountHelper, HELPER_PATH, Reconciled};
use ud_exec::commands::{
    self, CommandAnswer, CommandDeps, CommandResult, LAUNCH_UNIT, READ_OUTPUT, STOP_UNIT,
};
use ud_exec::driver::{
    Brief, Call, DriverReport, Failure, ScriptedDriver, ToolAnswer, UpdateDriver,
};
use ud_exec::prestart::{self as crate_prestart, PreStartDeps};
use ud_exec::run::{
    self, BatchEntry, BatchItem, ItemOutcome, ItemPlan, ItemReads, RunDeps, RunTools, StoredCovered,
};
use ud_root_proto::{Answer, Effect, KeyBytes, Kind, Outcome, Reply, ResultRecord, State, Verb};
use ud_store::{RunClaim, RunStart, Store, StoreError};
use ud_xfer::desk::{Role, RunDir, Sibling, key_dir};
use ud_xfer::host::Config;
use ud_xfer::host::hooks::{Hooks, Point};
use ud_xfer::proto::{
    Entry as KeptEntry, Frame, How, Ident, LOCK_DIR_NAME, Msg, Op, TAG_DATA, Xattr, encode,
    msg_frame, read_frame, sibling_name,
};

include!("run_host/fixture.rs");

/// The release the desk trusts (synthetic).
const HELPER_SHA: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";

fn mkdir(p: &Path, mode: u32) {
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn write(p: &Path, body: &str, mode: u32) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn s(p: &Path) -> String {
    p.to_str().unwrap().to_owned()
}

/// Every name beneath `p`, with its kind and content.
fn listing(p: &Path) -> Vec<String> {
    fn walk(p: &Path, rel: &str, out: &mut Vec<String>) {
        let m = std::fs::symlink_metadata(p).unwrap();
        if m.file_type().is_symlink() {
            out.push(format!(
                "{rel} -> {}",
                std::fs::read_link(p).unwrap().display()
            ));
        } else if m.is_dir() {
            out.push(format!("{rel}/ {:o}", m.permissions().mode() & 0o7777));
            let mut names: Vec<_> = std::fs::read_dir(p)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            for n in names {
                walk(&p.join(&n), &format!("{rel}/{n}"), out);
            }
        } else {
            out.push(format!(
                "{rel} {:o} = {}",
                m.permissions().mode() & 0o7777,
                std::fs::read_to_string(p).unwrap()
            ));
        }
    }
    let mut out = Vec::new();
    walk(p, "", &mut out);
    out
}

/// What the helper was asked, in order: `backup`, `status`, `stage`,
/// `rename <how>`, `discard`.
type Asked = Arc<Mutex<Vec<String>>>;

/// Faults the streamed calls meet.
#[derive(Default)]
struct Faults {
    /// The first rename happens, but its answer is lost.
    lose_rename_answer: bool,
    /// Every call after the first rename fails (the host unreachable).
    down_after_rename: bool,
    renamed: bool,
    /// After the first rename, the item's lock is held as by a helper
    /// still running (review P219-C2), until the test drops it.
    hold_lock_after_rename: bool,
    held: Option<nix::fcntl::Flock<std::fs::File>>,
    /// The backup's answer streams a file no entry names (review P219-C4).
    stray_blob: bool,
    /// The backup's answer is a path with this many entries, each with
    /// this many bytes of attribute hex (review P219-C4).
    flood: Option<(usize, usize)>,
    /// The stage's answer names a path that was not asked (review P219-C6).
    extra_staged: Option<String>,
    /// The owner's Stop is stored during the first discard (review
    /// P219-C7).
    stop_on_discard: bool,
    /// A rename's answer is `busy` without `locked` (review P221-C2): the
    /// bytes the desk sent after its `hello` are kept here.
    deny_rename: Option<Vec<u8>>,
    /// The exec probes (empty requests, review P223-C1) the helper got.
    probes: usize,
    /// The probe's program cannot execute: what `sh` over SSH answers for a
    /// file without execute permission or on a `noexec` mount (status 126,
    /// nothing on standard output). A stand-in: the fake host has no file
    /// system of its own.
    probe_cannot_exec: bool,
    /// The owner's Stop is stored while the exec probe runs (review P224's
    /// note).
    stop_on_probe: bool,
    /// PLAN Task 28 Part B2d, the forged-answer routes: the backup's answer
    /// streams the first file with one byte changed and its hash to match,
    /// so the copy the desk keeps is not what is on disk; and, once the
    /// restore's `status` after its rename has answered (the helper's last
    /// word, `restored`), this file is written with this content, as the
    /// account's login could before the desk looks.
    forge_backup_copy: bool,
    tamper_after_restored: Option<(PathBuf, String)>,
    /// The wrapper's `path-read` refuses with this code and path from the
    /// restore's on (a mount made inside the tree after the backup).
    refuse_read_after_rename: Option<(&'static str, String)>,
    /// Once the helper has answered this request (`backup`, `stage`…), the
    /// host's recorded machine id stops being current; the length of the
    /// model's `sent_as` then is kept here.
    invalidate_after: Option<&'static str>,
    invalidated_after: Option<usize>,
}

/// A user-level item, `demo-agent` as the host's own account, installed
/// at `<tmp>/root/app` (its version in `VERSION`), with a user unit.
struct UserFx {
    fx: Fx,
    _tmp: tempfile::TempDir,
    root: PathBuf,
    app: PathBuf,
    /// The account's runtime directory on the fake host: the item's lock
    /// is there.
    runtime: PathBuf,
    /// The helper's test hooks, given to the transport [`host`] makes.
    hooks: Option<Arc<Hooks>>,
    asked: Asked,
    faults: Arc<Mutex<Faults>>,
}

fn user_fx() -> UserFx {
    user_fx_on(Some(OTHER_MACHINE))
}

fn user_fx_on(machine: Option<&str>) -> UserFx {
    let mut fx = fx();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    mkdir(&root, 0o755);
    let runtime = tmp.path().join("runtime");
    mkdir(&runtime, 0o700);
    let app = root.join("app");
    mkdir(&app.join("bin"), 0o755);
    mkdir(&app.join("lib"), 0o750);
    mkdir(&app, 0o755);
    write(&app.join("VERSION"), "1.2.0", 0o644);
    write(&app.join("bin/tool"), "v1", 0o755);
    write(&app.join("lib/a.txt"), "alpha", 0o640);
    symlink("bin/tool", app.join("current")).unwrap();
    fx.user_level_on("alice", machine);
    fx.sections.update = Update::SelfUpdate {
        install_root: s(&app),
    };
    // PLAN Task 28 Part B2d, second slice: the card reads `VERSION` (a
    // `file_version` reader beneath the enrolled root `<tmp>/root`), the
    // file the wrapper's `file-read` reads as root.
    fx.sections.installed = InstalledReader::FileVersion {
        root: s(&root),
        path: "app/VERSION".into(),
        parser: FileParser::FirstLine,
    };
    fx.sections.health.unit = Some("demo-user.service".into());
    fx.sections.health.http = None;
    fx.sections.backup = Backup {
        paths: Vec::new(),
        stop_unit: true,
    };
    fx.model.lock().unwrap().helper_sha = Some(HELPER_SHA.into());
    UserFx {
        fx,
        _tmp: tmp,
        root,
        app,
        runtime,
        hooks: None,
        asked: Arc::new(Mutex::new(Vec::new())),
        faults: Arc::new(Mutex::new(Faults::default())),
    }
}

/// The installed version, as the card's reader would read it: `VERSION`
/// in the install root.
fn read_version(app: &Path) -> Option<String> {
    std::fs::read_to_string(app.join("VERSION")).ok()
}

/// What one streamed request asks.
fn asked(input: &[u8]) -> String {
    let mut r = input;
    let mut op = None;
    let mut how = None;
    while let Ok(Some(f)) = read_frame(&mut r) {
        match f {
            Frame::Msg(Msg::Hello { op: o, .. }) => op = Some(o),
            Frame::Msg(Msg::Rename { how: h, .. }) => how = Some(h),
            _ => {}
        }
    }
    match (op, how) {
        (Some(Op::Rename), Some(h)) => format!("rename {h:?}").to_lowercase(),
        (Some(o), _) => format!("{o:?}").to_lowercase(),
        _ => "?".into(),
    }
}

/// The frames of an answer.
fn frames_of(out: &[u8]) -> Vec<Frame> {
    let mut r = out;
    let mut v = Vec::new();
    while let Ok(Some(f)) = read_frame(&mut r) {
        v.push(f);
    }
    v
}

/// An answer's bytes.
fn bytes_of(frames: &[Frame]) -> Vec<u8> {
    let mut v = Vec::new();
    for f in frames {
        match f {
            Frame::Msg(m) => v.extend(msg_frame(m)),
            Frame::Data(b) => v.extend(encode(TAG_DATA, b)),
        }
    }
    v
}

/// The item's lock file on the fake host.
fn lock_file(u: &UserFx) -> PathBuf {
    u.runtime.join(LOCK_DIR_NAME).join(format!(
        "{}.lock",
        key_dir(&u.fx.items[1].item_key).unwrap()
    ))
}

/// What a reader gave, kept.
struct Tee<R> {
    r: R,
    seen: Vec<u8>,
}

impl<R: Read> Read for Tee<R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(b)?;
        self.seen.extend_from_slice(&b[..n]);
        Ok(n)
    }
}

/// An answer written frame by frame, each passed through `edit` on its way.
struct Edit<'w, F> {
    w: &'w mut dyn Write,
    buf: Vec<u8>,
    edit: F,
}

impl<F: FnMut(Frame) -> Vec<Frame>> Write for Edit<'_, F> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        while self.buf.len() >= 5 {
            let len = u32::from_be_bytes(self.buf[1..5].try_into().unwrap()) as usize;
            if self.buf.len() < 5 + len {
                break;
            }
            let raw: Vec<u8> = self.buf.drain(..5 + len).collect();
            let f = read_frame(&mut &raw[..]).unwrap().unwrap();
            self.w.write_all(&bytes_of(&(self.edit)(f)))?;
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.w.flush()
    }
}

/// The fake host, its streamed calls answered by the real helper, as a
/// program: its request read as the desk writes it, its answer reaching the
/// desk as it is written. A helper that panics (a test's hook ending it) is
/// a program that died: its lock released, its answer cut.
fn host(u: &UserFx) -> FakeTransport {
    let model = u.fx.model.clone();
    let app = u.app.clone();
    let log = u.asked.clone();
    let faults = u.faults.clone();
    let cfg = Config {
        hooks: u.hooks.clone(),
        ..Config::at_runtime(&s(&u.runtime))
    };
    let store_path = u.fx.f.dir.path().join("desk.db");
    let lock = lock_file(u);
    fake_host(u.fx.model.clone()).with_stream_handler(move |_, argv, input, output| {
        assert_eq!(argv, [HELPER_PATH.to_owned()]);
        // The request's `hello`, read first, then given back.
        let mut peek = Tee {
            r: &mut *input,
            seen: Vec::new(),
        };
        let op = match read_frame(&mut peek) {
            Ok(Some(Frame::Msg(Msg::Hello { op, .. }))) => Some(op),
            _ => None,
        };
        let head = peek.seen;
        // The exec probe: no request at all (review P223-C1).
        if head.is_empty() {
            let mut f = faults.lock().unwrap();
            f.probes += 1;
            if f.probe_cannot_exec {
                return Ok(126);
            }
            if f.stop_on_probe {
                store_stop(&store_path);
            }
            drop(f);
            return Ok(ud_xfer::host::serve_with(&cfg, input, output));
        }
        let mut tee = Tee {
            r: (&head[..]).chain(&mut *input),
            seen: Vec::new(),
        };
        let (flood, stray, extra, deny) = {
            let f = faults.lock().unwrap();
            if f.down_after_rename && f.renamed {
                log.lock().unwrap().push(asked(&head));
                return Err(TransportError::Connect("the host is unreachable".into()));
            }
            (
                f.flood,
                f.stray_blob,
                f.extra_staged.clone(),
                f.deny_rename.is_some(),
            )
        };
        if op == Some(Op::Rename) && deny {
            // Busy, never `locked`: whatever the desk sends is kept.
            let mut out = msg_frame(&Msg::Ready {
                protocol: ud_xfer::proto::PROTOCOL.into(),
                version: "0".into(),
            });
            out.extend(msg_frame(&Msg::Busy));
            output.write_all(&out).unwrap();
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            faults.lock().unwrap().deny_rename = Some(rest);
            log.lock().unwrap().push(asked(&head));
            return Ok(2);
        }
        let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if op == Some(Op::Backup) && faults.lock().unwrap().forge_backup_copy {
                // The first file's bytes changed, its hash and its entry's
                // made to match: a copy the desk accepts, not what is on
                // disk.
                let hex = |b: &[u8]| -> String {
                    Sha256::digest(b)
                        .iter()
                        .map(|x| format!("{x:02x}"))
                        .collect()
                };
                let mut forged: Option<(String, String)> = None;
                let mut w = Edit {
                    w: &mut *output,
                    buf: Vec::new(),
                    edit: |f: Frame| match f {
                        Frame::Data(mut b) if forged.is_none() && !b.is_empty() => {
                            let orig = hex(&b);
                            b[0] ^= 1;
                            forged = Some((orig, hex(&b)));
                            vec![Frame::Data(b)]
                        }
                        Frame::Msg(Msg::Hashed { sha256 })
                            if forged.as_ref().is_some_and(|(o, _)| *o == sha256) =>
                        {
                            let new = forged.as_ref().unwrap().1.clone();
                            vec![Frame::Msg(Msg::Hashed { sha256: new })]
                        }
                        Frame::Msg(Msg::Entry { mut entry })
                            if forged
                                .as_ref()
                                .is_some_and(|(o, _)| entry.sha256.as_deref() == Some(o)) =>
                        {
                            entry.sha256 = forged.as_ref().map(|(_, n)| n.clone());
                            vec![Frame::Msg(Msg::Entry { entry })]
                        }
                        f => vec![f],
                    },
                };
                ud_xfer::host::serve_with(&cfg, &mut tee, &mut w)
            } else if op == Some(Op::Backup) && (flood.is_some() || stray) {
                let mut out = Vec::new();
                let code = ud_xfer::host::serve_with(&cfg, &mut tee, &mut out);
                let (code, out) = hostile_backup(code, out, flood, stray);
                output.write_all(&out).unwrap();
                code
            } else if op == Some(Op::Stage)
                && let Some(other) = extra
            {
                // A path not asked for, after the first one staged.
                let mut once = true;
                let mut w = Edit {
                    w: &mut *output,
                    buf: Vec::new(),
                    edit: |f: Frame| match f {
                        Frame::Msg(Msg::Staged { copy, now, .. }) if once => {
                            once = false;
                            let extra = Msg::Staged {
                                path: other.clone(),
                                copy,
                                now,
                            };
                            vec![f, Frame::Msg(extra)]
                        }
                        f => vec![f],
                    },
                };
                ud_xfer::host::serve_with(&cfg, &mut tee, &mut w)
            } else {
                ud_xfer::host::serve_with(&cfg, &mut tee, &mut *output)
            }
        }));
        let what = asked(&tee.seen);
        log.lock().unwrap().push(what.clone());
        // PLAN Task 28 Part B2d: after the helper's last word.
        let (tamper, refuse) = {
            let mut f = faults.lock().unwrap();
            match what.as_str() {
                "status" if f.renamed => (f.tamper_after_restored.take(), None),
                w if w.starts_with("rename") => (None, f.refuse_read_after_rename.take()),
                _ => (None, None),
            }
        };
        if let Some((p, c)) = tamper {
            std::fs::write(p, c).unwrap();
        }
        if let Some(r) = refuse {
            model.lock().unwrap().read_refusal = Some(r);
        }
        model.lock().unwrap().installed = read_version(&app);
        let Ok(code) = served else {
            return Err(TransportError::Io("the helper died".into()));
        };
        let mut f = faults.lock().unwrap();
        if f.invalidate_after == Some(what.as_str()) && f.invalidated_after.is_none() {
            machine_not_current(&store_path);
            f.invalidated_after = Some(model.lock().unwrap().sent_as.len());
        }
        if what == "discard" && f.stop_on_discard {
            f.stop_on_discard = false;
            store_stop(&store_path);
        }
        if what.starts_with("rename") && !f.renamed {
            f.renamed = true;
            if f.hold_lock_after_rename {
                let file = std::fs::File::open(&lock).unwrap();
                f.held = Some(
                    nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusiveNonblock)
                        .map_err(|(_, e)| e)
                        .unwrap(),
                );
            }
            if f.lose_rename_answer || f.down_after_rename {
                return Err(TransportError::Io("the connection was lost".into()));
            }
        }
        Ok(code)
    })
}

/// A hostile backup answer made of the helper's `out`: a path flooded with
/// entries (`flood`: how many, and how many bytes of attribute hex each),
/// or a file streamed that no entry names, just after the path's first
/// message (`stray`).
fn hostile_backup(
    code: i32,
    out: Vec<u8>,
    flood: Option<(usize, usize)>,
    stray: bool,
) -> (i32, Vec<u8>) {
    if let Some((n, hex)) = flood {
        let mut frames = frames_of(&out);
        frames.truncate(2);
        let mut out = bytes_of(&frames);
        let mut e = frames_entry();
        if hex > 0 {
            e.xattrs = vec![Xattr {
                name: "user.x".into(),
                value: "ab".repeat(hex / 2),
            }];
        }
        let one = msg_frame(&Msg::Entry { entry: e });
        for _ in 0..n {
            out.extend_from_slice(&one);
        }
        out.extend(msg_frame(&Msg::Done));
        return (0, out);
    }
    if !stray {
        return (code, out);
    }
    let mut frames = frames_of(&out);
    let at = frames
        .iter()
        .position(|f| matches!(f, Frame::Msg(Msg::Path { .. })))
        .unwrap();
    let sha: String = Sha256::digest(b"stray")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    frames.insert(at + 1, Frame::Data(b"stray".to_vec()));
    frames.insert(at + 2, Frame::Msg(Msg::Hashed { sha256: sha }));
    (code, bytes_of(&frames))
}

/// A small entry, for a flooded answer.
fn frames_entry() -> KeptEntry {
    KeptEntry {
        rel: String::new(),
        kind: ud_root_proto::PathKind::Directory,
        mode: 0o755,
        uid: 1000,
        gid: 1000,
        mtime: 1,
        mtime_nsec: 0,
        size: None,
        sha256: None,
        target: None,
        xattrs: Vec::new(),
    }
}

/// Pi's update: one account command, `demo-update`, which runs `change`
/// on the install and reports.
fn updating(u: &UserFx, change: impl Fn(&Path, &mut Model) + Send + Sync + 'static) {
    let app = u.app.clone();
    u.fx.model.lock().unwrap().on_host = Box::new(move |m, cmd| {
        if cmd == "demo-update" {
            change(&app, m);
            m.installed = read_version(&app);
        }
        (0, "done\n".into())
    });
}

fn driver() -> ScriptedDriver {
    ScriptedDriver {
        update: vec![Call::host("u1", "demo-update")],
        report: DriverReport {
            outcome: "updated".into(),
            summary: "updated the install".into(),
        },
        ..ScriptedDriver::default()
    }
}

async fn run_user(
    u: &UserFx,
    transport: &FakeTransport,
    helper: Option<&AccountHelper>,
) -> run::ItemRun {
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let d = RunDeps {
        cmd: u.fx.cmd(transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: helper,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = driver();
    run::run_item(&d, &plan, RUN, &mut driver).await.unwrap()
}

fn helper() -> AccountHelper {
    AccountHelper {
        sha256: HELPER_SHA.into(),
    }
}

/// The run's directory in the desk's store.
fn kept(u: &UserFx) -> Option<RunDir> {
    let (base, _) = u.fx.store().user_backups().unwrap();
    RunDir::open(base.as_fd(), &u.fx.items[1].item_key, RUN).unwrap()
}

/// The names in `root` beside the install (a sibling, a probe's file).
fn beside(u: &UserFx) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(&u.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "app")
        .collect();
    v.sort();
    v
}

/// The backup is streamed to the desk's state (owner-only), with the
/// manifest; nothing is kept on the host; the user unit is stopped for
/// the copy and started again, then verified, all as the account.
#[tokio::test]
async fn user_level_backup_kept_on_desk() {
    let u = user_fx();
    u.fx.start();
    let before = listing(&u.app);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    // The backup: one request, before Pi's command.
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(asked, vec!["backup"]);
    let d = kept(&u).expect("the run's backup is on the desk");
    let (m, sha) = d.read_manifest().unwrap().unwrap();
    assert_eq!(m.account, "alice");
    assert_eq!(m.paths.len(), 1);
    assert_eq!(m.paths[0].path, s(&u.app));
    let rels: Vec<&str> = m.paths[0].entries.iter().map(|e| e.rel.as_str()).collect();
    assert_eq!(
        rels,
        vec![
            "",
            "VERSION",
            "bin",
            "bin/tool",
            "current",
            "lib",
            "lib/a.txt"
        ]
    );
    d.check_blobs(&m).unwrap();
    // The run's covered set is that manifest.
    let covered =
        u.fx.steps()
            .into_iter()
            .rfind(|(k, _)| k == "covered")
            .unwrap()
            .1;
    assert_eq!(covered["manifest_sha256"], json!(sha));
    assert_eq!(covered["paths"][0]["path"], json!(s(&u.app)));
    // Owner-only on the desk.
    let (_, path) = u.fx.store().user_backups().unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // Nothing beside the install on the host; the install as Pi left it.
    assert!(beside(&u).is_empty(), "{:?}", beside(&u));
    assert_ne!(listing(&u.app), before);
    // The user unit, as the account: stopped, started, then read.
    let calls = u.fx.model.lock().unwrap().user_systemctl.clone();
    assert_eq!(
        calls,
        vec![
            "stop -- demo-user.service",
            "start -- demo-user.service",
            "show --property=ActiveState,SubState -- demo-user.service",
        ]
    );
    // PLAN Task 28 Part B2d: the only wrapper verbs are the root read after
    // the helper's `done`, which matched, and (the second slice) the
    // version sample's read of `VERSION`; nothing as root changes anything.
    // The class (owner decision 50) came from the snapshot alone.
    assert_eq!(
        u.fx.verbs(),
        vec![
            format!("path-read {}", s(&u.app)),
            format!(
                "file-read file alice {} {}",
                s(&u.app),
                s(&u.app.join("VERSION"))
            ),
        ]
    );
    let steps = u.fx.steps();
    let class = steps
        .iter()
        .find_map(|(k, v)| (k == "backup").then(|| v.get("root_read")).flatten())
        .unwrap();
    assert_eq!(class["mode"], json!("required"));
    let (_, detail) = ended(&r);
    assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
}

/// The update removed the install: the restore renames the copy in with
/// `RENAME_NOREPLACE`, and the item ends restored.
#[tokio::test]
async fn restore_into_entry_now_absent_uses_noreplace() {
    let u = user_fx();
    u.fx.start();
    let before = listing(&u.app);
    updating(&u, |app, _| std::fs::remove_dir_all(app).unwrap());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let asked = u.asked.lock().unwrap().clone();
    assert!(asked.contains(&"rename put".to_owned()), "{asked:?}");
    assert!(!asked.iter().any(|a| a == "rename exchange"), "{asked:?}");
    assert_eq!(listing(&u.app), before);
    assert!(beside(&u).is_empty(), "{:?}", beside(&u));
    let rec = kept(&u).unwrap().read_record().unwrap();
    assert!(rec.pending.is_none() && rec.siblings.is_empty(), "{rec:?}");
}

/// The user-level half of `restore_removes_added_files_and_undoes_type_change`:
/// one exchange puts the whole entry back (a file the update added gone, a
/// directory the update made a file a directory again), and what it set
/// aside is discarded once the restore is confirmed. The user unit that
/// does not run after the update is what failed verification.
#[tokio::test]
async fn user_level_restore_removes_added_files_and_undoes_type_change() {
    let u = user_fx();
    u.fx.start();
    let before = listing(&u.app);
    updating(&u, |app, m| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        write(&app.join("added.txt"), "new", 0o644);
        std::fs::remove_dir_all(app.join("bin")).unwrap();
        write(&app.join("bin"), "a file now", 0o644);
        m.user_unit = ("activating".into(), "auto-restart".into());
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{r:?}");
    assert!(
        detail.contains("the unit demo-user.service is activating (auto-restart)"),
        "{detail}"
    );
    assert_eq!(listing(&u.app), before);
    assert!(beside(&u).is_empty(), "discarded: {:?}", beside(&u));
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(
        asked,
        vec![
            "backup",
            "status",
            "stage",
            "rename exchange",
            "status",
            "discard"
        ]
    );
}

/// The user-level half of `restore_refuses_symlinked_parent`: a parent
/// that is now a link fails the restore before anything changes; the item
/// ends not restored, quarantined, and the link's target is untouched.
#[tokio::test]
async fn user_level_restore_refuses_symlinked_parent() {
    let u = user_fx();
    u.fx.start();
    let root = u.root.clone();
    updating(&u, move |app, _| {
        write(&app.join("VERSION"), "1.2.5", 0o644);
        let elsewhere = root.parent().unwrap().join("elsewhere");
        std::fs::rename(&root, &elsewhere).unwrap();
        symlink(&elsewhere, &root).unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(r.host_unknown);
    assert!(detail.contains("path_parent_unusable"), "{detail}");
    let asked = u.asked.lock().unwrap().clone();
    assert!(
        !asked
            .iter()
            .any(|a| a == "stage" || a.starts_with("rename")),
        "{asked:?}"
    );
    let elsewhere = u.root.parent().unwrap().join("elsewhere");
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("app/VERSION")).unwrap(),
        "1.2.5"
    );
}

/// A rename whose answer is lost is settled through the read-only
/// `status`, by inode, and not sent again; a desk that could not settle it
/// (the host gone after the rename, as after a crash) leaves it journalled
/// on the desk, and the reconciliation later finds it done, renaming
/// nothing.
#[tokio::test]
async fn rename_fallback_journal_repairs_after_crash() {
    // The answer lost; the host still there.
    let u = user_fx();
    u.fx.start();
    let before = listing(&u.app);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    u.faults.lock().unwrap().lose_rename_answer = true;
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|a| a.starts_with("rename")).count(),
        1,
        "{asked:?}"
    );
    assert_eq!(listing(&u.app), before);
    assert!(beside(&u).is_empty(), "{:?}", beside(&u));

    // The host gone right after the rename: the journal stays.
    let u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    u.faults.lock().unwrap().down_after_rename = true;
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(detail.contains("journal stays"), "{detail}");
    let rec = kept(&u).unwrap().read_record().unwrap();
    let p = rec.pending.clone().expect("the rename is journalled");
    assert_eq!(
        (p.path.as_str(), p.how, p.uncertain),
        (s(&u.app).as_str(), How::Exchange, false)
    );
    // Later (the desk restarted, the host back), the owner's continuation
    // reconciles first: the rename had happened.
    u.faults.lock().unwrap().down_after_rename = false;
    let renames = |u: &UserFx| {
        u.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.starts_with("rename"))
            .count()
    };
    let sent = renames(&u);
    let login = commands::login_for(&u.fx.remote, "update-desk").unwrap();
    let found = account_copy::reconcile(
        u.fx.store(),
        &transport,
        login,
        &u.fx.env,
        &u.fx.items[1].item_key,
        RUN,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(found, Reconciled::Done(s(&u.app)));
    assert_eq!(renames(&u), sent, "nothing renamed again");
    let rec = kept(&u).unwrap().read_record().unwrap();
    assert!(rec.pending.is_none());
    let sib = &rec.siblings[&s(&u.app)];
    assert_eq!(sib.role, Role::Replaced);
    assert!(u.root.join(sibling_name("app", RUN)).exists());
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
}

/// Without the helper's release, or with another release installed, a
/// user-level item ends before anything runs, and nothing is kept: the
/// installed helper is checked before the health unit is stopped (PLAN
/// Task 28 Part B2b), so the unit is never touched either.
#[tokio::test]
async fn user_level_item_without_the_trusted_helper_does_not_start() {
    for case in 0..3 {
        let u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        match case {
            0 => {}
            1 => u.fx.model.lock().unwrap().helper_sha = None,
            _ => u.fx.model.lock().unwrap().helper_sha = Some("ab".repeat(32)),
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, (case != 0).then(helper).as_ref()).await;
        assert_eq!(
            u.faults.lock().unwrap().probes,
            0,
            "case {case}: no exec probe"
        );
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::BACKUP_FAILED, "case {case}: {r:?}");
        assert!(detail.contains("account helper"), "case {case}: {detail}");
        assert!(detail.starts_with("not started"), "case {case}: {detail}");
        if case == 0 {
            assert!(detail.contains("ud-xfer"), "says how: {detail}");
        }
        assert!(u.asked.lock().unwrap().is_empty(), "case {case}");
        assert!(
            u.fx.model.lock().unwrap().user_systemctl.is_empty(),
            "case {case}: the unit was touched"
        );
        assert!(kept(&u).is_none(), "case {case}");
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
        assert!(holds(&u.fx).is_empty(), "case {case}");
    }
}

/// The run's restore record, as the desk keeps it.
fn record(u: &UserFx) -> ud_xfer::desk::Record {
    kept(u).unwrap().read_record().unwrap()
}

fn renames(u: &UserFx) -> usize {
    u.asked
        .lock()
        .unwrap()
        .iter()
        .filter(|a| a.starts_with("rename"))
        .count()
}

/// Review P219-C1: a rename the helper made, but whose result it could not
/// read, or whose parent it could not sync, is not a refusal: the journal
/// stays, nothing more is sent, the item ends not restored; the owner's
/// reconciliation later finds the rename done.
#[tokio::test]
async fn a_failure_after_the_rename_keeps_its_journal() {
    for point in [Point::AfterRename, Point::BeforeSync] {
        let mut u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
        u.hooks = Some(Arc::new(Hooks {
            at: Box::new(move |p, _| p == point),
            limits: None,
        }));
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{point:?}: {r:?}");
        assert!(detail.contains("journal stays"), "{point:?}: {detail}");
        let rec = record(&u);
        let p = rec.pending.clone().expect("the rename stays journalled");
        assert_eq!((p.how, p.uncertain), (How::Exchange, false), "{point:?}");
        let asked = u.asked.lock().unwrap().clone();
        assert_eq!(renames(&u), 1, "{asked:?}");
        assert!(!asked.iter().any(|a| a == "discard"), "{asked:?}");
        // The owner's reconciliation, the helper without its fault.
        u.hooks = None;
        let transport = host(&u);
        let login = commands::login_for(&u.fx.remote, "update-desk").unwrap();
        let found = account_copy::reconcile(
            u.fx.store(),
            &transport,
            login,
            &u.fx.env,
            &u.fx.items[1].item_key,
            RUN,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(found, Reconciled::Done(s(&u.app)), "{point:?}");
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    }
}

/// Review P219-C2: a rename whose answer is lost, while a helper of the
/// item still holds its lock on the host: the `status` that would settle
/// it is busy, so nothing is concluded; the journal stays, the item ends
/// not restored. Once the lock is free, the reconciliation settles it.
#[tokio::test]
async fn a_busy_status_settles_nothing() {
    let u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    {
        let mut f = u.faults.lock().unwrap();
        f.lose_rename_answer = true;
        f.hold_lock_after_rename = true;
    }
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(r.host_unknown);
    assert!(detail.contains("still running"), "{detail}");
    let rec = record(&u);
    let p = rec.pending.clone().expect("the rename stays journalled");
    assert!(
        !p.uncertain,
        "busy is not uncertain: a later status may settle it"
    );
    let asked = u.asked.lock().unwrap().clone();
    assert!(!asked.iter().any(|a| a == "discard"), "{asked:?}");
    assert_eq!(renames(&u), 1);
    // The other helper ends; the reconciliation settles it.
    u.faults.lock().unwrap().held = None;
    let login = commands::login_for(&u.fx.remote, "update-desk").unwrap();
    let found = account_copy::reconcile(
        u.fx.store(),
        &transport,
        login,
        &u.fx.env,
        &u.fx.items[1].item_key,
        RUN,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(found, Reconciled::Done(s(&u.app)));
    assert_eq!(renames(&u), 1, "nothing renamed again");
}

/// Review P219-C4: a hostile backup answer keeps nothing on the desk: a
/// file streamed that no entry names; more entries than a backup may hold;
/// more metadata than it may hold.
#[tokio::test]
async fn hostile_backup_answers_keep_nothing() {
    for case in 0..3 {
        let u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        {
            let mut f = u.faults.lock().unwrap();
            match case {
                0 => f.stray_blob = true,
                1 => f.flood = Some((100_001, 0)),
                _ => f.flood = Some((400, 120 * 1024)),
            }
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::BACKUP_FAILED, "case {case}: {r:?}");
        let why = match case {
            0 => "are not the files its entries name",
            _ => "larger than its bounds",
        };
        assert!(detail.contains(why), "case {case}: {detail}");
        assert!(
            kept(&u).is_none(),
            "case {case}: the run's directory removed"
        );
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    }
}

/// Review P219-C6: a stage answer naming a path that was not asked is
/// refused; nothing it named reaches the record, and nothing is discarded
/// for it.
#[tokio::test]
async fn an_unsolicited_stage_result_is_refused() {
    let u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    let other = s(&u.root.join("other"));
    u.faults.lock().unwrap().extra_staged = Some(other.clone());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(detail.contains("not asked for"), "{detail}");
    let rec = record(&u);
    assert!(
        rec.siblings.keys().all(|p| *p == s(&u.app)),
        "only the manifest's path: {rec:?}"
    );
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(renames(&u), 0, "{asked:?}");
    assert!(!asked.iter().any(|a| a == "discard"), "{asked:?}");
}

/// Review P219-C6: a restore record naming a path beyond the run's
/// manifest is refused before anything is sent.
#[tokio::test]
async fn a_record_beyond_the_manifest_refuses_the_restore() {
    let u = user_fx();
    u.fx.start();
    let (base, _) = u.fx.store().user_backups().unwrap();
    let key = u.fx.items[1].item_key.clone();
    let elsewhere = s(&u.root.join("elsewhere"));
    updating(&u, move |app, _| {
        write(&app.join("VERSION"), "1.2.5", 0o644);
        let d = RunDir::open(base.as_fd(), &key, RUN).unwrap().unwrap();
        let mut rec = d.read_record().unwrap();
        rec.siblings.insert(
            elsewhere.clone(),
            Sibling {
                role: Role::Replaced,
                ident: Some(Ident {
                    dev_major: 0,
                    dev_minor: 1,
                    ino: 2,
                }),
            },
        );
        d.write_record(&rec).unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(detail.contains("beyond the run's manifest"), "{detail}");
    assert_eq!(u.asked.lock().unwrap().clone(), vec!["backup"]);
}

/// Review P219-C7: the owner's Stop during the awaited release check: no
/// helper request is sent, the backup's probe included, and the item ends
/// stopped before anything changed.
#[tokio::test]
async fn a_stop_during_the_release_check_sends_nothing() {
    let mut u = user_fx();
    u.fx.start();
    u.fx.sections.backup.stop_unit = false;
    {
        let mut m = u.fx.model.lock().unwrap();
        m.store_path = Some(u.fx.f.dir.path().join("desk.db"));
        m.stop_on_helper_check = true;
    }
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::STOPPED, "{r:?}");
    assert!(u.asked.lock().unwrap().is_empty());
    assert!(kept(&u).is_none());
    assert!(beside(&u).is_empty(), "no probe ran: {:?}", beside(&u));
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
}

/// Review P224's note: the owner's Stop while the exec probe runs (the
/// probe itself passes): nothing more is sent, neither the health unit's
/// stop nor the backup's request, and the item ends *stopped* before
/// anything changed, its lock released.
#[tokio::test]
async fn a_stop_during_the_exec_probe_sends_nothing_more() {
    let u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    u.faults.lock().unwrap().stop_on_probe = true;
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::STOPPED, "{r:?}");
    assert_eq!(u.faults.lock().unwrap().probes, 1);
    assert!(
        u.fx.model.lock().unwrap().user_systemctl.is_empty(),
        "the unit was touched"
    );
    assert!(u.asked.lock().unwrap().is_empty());
    assert!(kept(&u).is_none());
    assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    assert!(holds(&u.fx).is_empty());
}

/// Review P219-C7: a Stop during the first of two discards: the second is
/// never sent, and what it would have removed stays recorded.
#[tokio::test]
async fn a_stop_between_two_discards_sends_no_more() {
    let mut u = user_fx();
    u.fx.start();
    let data = u.root.join("data");
    mkdir(&data, 0o755);
    write(&data.join("state.txt"), "kept", 0o644);
    u.fx.sections.backup.paths = vec![s(&data)];
    updating(&u, |app, m| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        write(
            &app.parent().unwrap().join("data/state.txt"),
            "changed",
            0o644,
        );
        m.user_unit = ("activating".into(), "auto-restart".into());
    });
    u.faults.lock().unwrap().stop_on_discard = true;
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|a| *a == "discard").count(),
        1,
        "{asked:?}"
    );
    let rec = record(&u);
    assert_eq!(
        rec.siblings.len(),
        1,
        "one set aside still recorded: {rec:?}"
    );
    let aside: Vec<String> = beside(&u)
        .into_iter()
        .filter(|n| n.contains(".ud-restore-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
}

/// Review P219-C8: an update that leaves entries the desk cannot compare
/// (a FIFO, a hard link) does not block the rollback: the destination is
/// identified and exchanged whole, the restore confirmed, and what it set
/// aside discarded.
#[tokio::test]
async fn a_destination_that_cannot_be_compared_is_restored() {
    let u = user_fx();
    u.fx.start();
    let before = listing(&u.app);
    updating(&u, |app, m| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        nix::unistd::mkfifo(
            &app.join("pipe"),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .unwrap();
        std::fs::hard_link(app.join("lib/a.txt"), app.join("lib/b.txt")).unwrap();
        m.user_unit = ("activating".into(), "auto-restart".into());
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(listing(&u.app), before);
    assert!(beside(&u).is_empty(), "discarded: {:?}", beside(&u));
    let asked = u.asked.lock().unwrap().clone();
    assert!(asked.contains(&"rename exchange".to_owned()), "{asked:?}");
}

/// Review P221-C1: a rename whose answer is lost after a fault past
/// `renameat2` (what it left could not be read; its parent could not be
/// synced), or whose helper died between the rename and its sync, is
/// settled through a `status` that syncs the parent under the item's lock:
/// done only once that sync succeeded (the restore then goes on), else
/// unsettled: the journal kept, neither cleared nor uncertain, the item not
/// restored, nothing more sent.
#[tokio::test]
async fn a_lost_answer_after_the_rename_is_settled_only_durably() {
    for fault in ["lookup", "sync", "death"] {
        for status_syncs in [true, false] {
            let case = format!("{fault}, status syncs: {status_syncs}");
            let mut u = user_fx();
            u.fx.start();
            updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
            let renamed = Arc::new(AtomicBool::new(false));
            let synced = Arc::new(AtomicUsize::new(0));
            let (r, n) = (renamed.clone(), synced.clone());
            u.hooks = Some(Arc::new(Hooks {
                at: Box::new(move |p, _| match p {
                    Point::AfterRename => {
                        r.store(true, Ordering::SeqCst);
                        fault == "lookup"
                    }
                    Point::BeforeSync if fault == "death" => {
                        panic!("the helper dies between its rename and its parent's sync")
                    }
                    Point::BeforeSync => fault == "sync",
                    Point::StatusSync if r.load(Ordering::SeqCst) => {
                        n.fetch_add(1, Ordering::SeqCst);
                        !status_syncs
                    }
                    _ => false,
                }),
                limits: None,
            }));
            u.faults.lock().unwrap().lose_rename_answer = true;
            let transport = host(&u);
            let r = run_user(&u, &transport, Some(&helper())).await;
            let (outcome, detail) = ended(&r);
            assert!(renamed.load(Ordering::SeqCst), "{case}");
            assert!(
                synced.load(Ordering::SeqCst) >= 1,
                "{case}: a status synced after it"
            );
            assert_eq!(renames(&u), 1, "{case}: never sent again");
            let rec = record(&u);
            if status_syncs {
                assert_eq!(outcome, run::FAILED_RESTORED, "{case}: {r:?}");
                assert!(rec.pending.is_none(), "{case}: {rec:?}");
                assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"), "{case}");
            } else {
                assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{case}: {r:?}");
                assert!(r.host_unknown, "{case}: quarantined");
                assert!(detail.contains("could not be settled"), "{case}: {detail}");
                let p = rec.pending.clone().expect("the rename stays journalled");
                assert_eq!((p.how, p.uncertain), (How::Exchange, false), "{case}");
                let asked = u.asked.lock().unwrap().clone();
                assert!(!asked.iter().any(|a| a == "discard"), "{case}: {asked:?}");
            }
        }
    }
}

/// What the owner's reconciliation of run `RUN` finds now, through
/// `transport`.
async fn reconcile_now(u: &UserFx, transport: &FakeTransport) -> Reconciled {
    let login = commands::login_for(&u.fx.remote, "update-desk").unwrap();
    account_copy::reconcile(
        u.fx.store(),
        transport,
        login,
        &u.fx.env,
        &u.fx.items[1].item_key,
        RUN,
        Duration::from_secs(5),
    )
    .await
    .unwrap()
}

/// Moves the install at `app` aside and puts a new directory there, as
/// another process could between the helper's look and the desk's.
fn replace_install(app: &Path) {
    std::fs::rename(app, app.with_file_name("app.elsewhere")).unwrap();
    mkdir(app, 0o755);
}

/// Audit gap (Task 28c Part D, batch 2), the lost answer's `NotDone`
/// route: the helper dies just before its `renameat2`, so the desk loses
/// the answer and the rename was never made. The `status` that settles it
/// finds the destination and the copy as planned before the rename: the
/// journal is cleared, the copy discarded by inode, nothing renamed again,
/// and the item ends not restored, saying the rename had not happened.
#[tokio::test]
async fn a_lost_rename_answer_found_not_done_drops_its_copy() {
    let mut u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    let died = Arc::new(AtomicBool::new(false));
    let d = died.clone();
    u.hooks = Some(Arc::new(Hooks {
        at: Box::new(move |p, _| {
            if p == Point::BeforeRename && !d.swap(true, Ordering::SeqCst) {
                panic!("the helper dies before its rename");
            }
            false
        }),
        limits: None,
    }));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert!(died.load(Ordering::SeqCst), "the helper reached its rename");
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(
        detail.contains(&format!(
            "{} was not put back: the helper's answer was lost",
            s(&u.app)
        )) && detail.contains("and the rename had not happened"),
        "{detail}"
    );
    assert!(r.host_unknown, "not restored: quarantined");
    let rec = record(&u);
    assert!(rec.pending.is_none(), "the journal cleared: {rec:?}");
    assert!(rec.siblings.is_empty(), "the copy dropped: {rec:?}");
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(renames(&u), 1, "{asked:?}");
    assert!(asked.iter().any(|a| a == "discard"), "{asked:?}");
    assert!(beside(&u).is_empty(), "{:?}", beside(&u));
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.5"));
}

/// Audit gap (Task 28c Part D, batch 2), the `Uncertain` routes: the
/// rename was made, but the destination then holds neither the copy nor
/// the entry planned, so what is there cannot be stated. Either the
/// helper's own check after its rename says so (`uncertain`), or, its
/// answer lost, the `status` that settles it finds it. The journal stays,
/// marked uncertain; nothing is discarded or renamed again; the item ends
/// not restored, quarantined. The owner's later reconciliation answers
/// `Uncertain` from the journal, sending nothing to the host.
#[tokio::test]
async fn an_uncertain_rename_stays_journalled_for_the_owner() {
    for lost in [false, true] {
        let mut u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
        let app = u.app.clone();
        let renamed = Arc::new(AtomicBool::new(false));
        let swapped = Arc::new(AtomicBool::new(false));
        let (r2, s2) = (renamed.clone(), swapped.clone());
        u.hooks = Some(Arc::new(Hooks {
            at: Box::new(move |p, _| {
                // Just after the rename (the helper's own check), or before
                // the settling `status` takes the lock (its answer lost).
                let now = if lost {
                    p == Point::BeforeLock && r2.load(Ordering::SeqCst)
                } else {
                    p == Point::AfterRename
                };
                if p == Point::AfterRename {
                    r2.store(true, Ordering::SeqCst);
                }
                if now && !s2.swap(true, Ordering::SeqCst) {
                    replace_install(&app);
                }
                false
            }),
            limits: None,
        }));
        u.faults.lock().unwrap().lose_rename_answer = lost;
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        assert!(swapped.load(Ordering::SeqCst), "lost {lost}: replaced");
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "lost {lost}: {r:?}");
        let want = if lost {
            format!(
                "the rename of {} could not be settled; the owner must look",
                s(&u.app)
            )
        } else {
            format!(
                "the rename of {} left something else than planned; the owner must look",
                s(&u.app)
            )
        };
        assert!(detail.contains(&want), "lost {lost}: {detail}");
        assert!(r.host_unknown, "lost {lost}: quarantined");
        let p = record(&u).pending.expect("the rename stays journalled");
        assert_eq!(
            (p.path.as_str(), p.how, p.uncertain),
            (s(&u.app).as_str(), How::Exchange, true),
            "lost {lost}"
        );
        let asked = u.asked.lock().unwrap().clone();
        assert_eq!(renames(&u), 1, "lost {lost}: {asked:?}");
        assert!(
            !asked.iter().any(|a| a == "discard"),
            "lost {lost}: {asked:?}"
        );
        let sent = asked.len();
        assert_eq!(
            reconcile_now(&u, &transport).await,
            Reconciled::Uncertain(s(&u.app)),
            "lost {lost}"
        );
        assert_eq!(
            u.asked.lock().unwrap().len(),
            sent,
            "lost {lost}: nothing sent"
        );
        assert!(
            record(&u).pending.is_some_and(|p| p.uncertain),
            "lost {lost}"
        );
    }
}

/// Review P221-C2: the desk sends a mutating request's body only once the
/// helper has answered `locked`. A rename answered `busy` without it is
/// sent nothing past its `hello`; its journal stays, the item not
/// restored.
#[tokio::test]
async fn a_rename_never_admitted_is_sent_only_its_hello() {
    let u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(r.host_unknown, "quarantined");
    assert!(detail.contains("journal stays"), "{detail}");
    let asked = u.asked.lock().unwrap().clone();
    assert!(
        asked.contains(&"rename".to_owned()),
        "a rename asked, its body never sent: {asked:?}"
    );
    let rest = u.faults.lock().unwrap().deny_rename.clone().unwrap();
    assert!(
        rest.is_empty(),
        "nothing sent after the hello: {} bytes",
        rest.len()
    );
    let p = record(&u).pending.expect("the rename stays journalled");
    assert_eq!(
        (p.path.as_str(), p.how, p.uncertain),
        (s(&u.app).as_str(), How::Exchange, false)
    );
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.5"));
}

/// Review P221-C3: a stage whose item's lock comes to name another file
/// while it works is unsettled: the copies it built stay, recorded by inode
/// on the desk, and nothing more is sent.
#[tokio::test]
async fn a_stage_whose_lock_was_replaced_leaves_its_copies_recorded() {
    let mut u = user_fx();
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.2.5", 0o644));
    let lock = lock_file(&u);
    u.hooks = Some(Arc::new(Hooks {
        at: Box::new(move |p, _| {
            if p == Point::StageNameFree {
                std::fs::rename(&lock, lock.with_extension("old")).unwrap();
                write(&lock, "", 0o600);
            }
            false
        }),
        limits: None,
    }));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(r.host_unknown, "quarantined");
    assert!(detail.contains("stay recorded"), "{detail}");
    let rec = record(&u);
    let sib = &rec.siblings[&s(&u.app)];
    assert_eq!(sib.role, Role::Copy);
    assert!(sib.ident.is_some(), "recorded by inode: {rec:?}");
    let asked = u.asked.lock().unwrap().clone();
    assert_eq!(renames(&u), 0, "{asked:?}");
    assert!(!asked.iter().any(|a| a == "discard"), "{asked:?}");
    assert!(u.root.join(sibling_name("app", RUN)).exists());
}

/// Review P223-C1: the trusted bytes that cannot execute as the account
/// (here the fake host's stand-in for a file without execute permission
/// and for a `noexec` mount: `sh` answers status 126 with nothing on
/// standard output, as it does for both) pass the hash check but not the
/// exec probe that follows it, so the item ends *not started* before the
/// health unit is touched: no unit action at all, no backup request,
/// nothing kept, the install as it was. A helper that runs passes the
/// probe, which itself sends no request (`backup` is the first).
#[tokio::test]
async fn a_helper_that_cannot_execute_does_not_start_the_item() {
    for cannot in [true, false] {
        let u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        u.faults.lock().unwrap().probe_cannot_exec = cannot;
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(u.faults.lock().unwrap().probes, 1, "{cannot}: one probe");
        if !cannot {
            assert_eq!(outcome, run::UPDATED, "{r:?}");
            assert_eq!(u.asked.lock().unwrap().clone(), vec!["backup"]);
            continue;
        }
        assert_eq!(outcome, run::BACKUP_FAILED, "{r:?}");
        assert!(detail.starts_with("not started"), "{detail}");
        assert!(detail.contains("did not run as the account"), "{detail}");
        assert!(detail.contains("status Some(126)"), "{detail}");
        assert!(
            u.fx.model.lock().unwrap().user_systemctl.is_empty(),
            "the unit was touched"
        );
        assert!(u.asked.lock().unwrap().is_empty());
        assert!(kept(&u).is_none());
        assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
        assert!(holds(&u.fx).is_empty());
    }
}

// --- PLAN Task 28 Part B2d: the root read (owner decision 49) ---

/// The root reads' requests, as the wrapper got them: their verbs.
fn root_reads(u: &UserFx) -> Vec<String> {
    u.fx.verbs()
        .into_iter()
        .filter(|v| v.starts_with("path-"))
        .map(|v| v.split(' ').next().unwrap().to_owned())
        .collect()
}

/// The `root_read` records of the run's steps of `kind`.
fn read_steps(u: &UserFx, kind: &str) -> Vec<serde_json::Value> {
    u.fx.steps()
        .into_iter()
        .filter(|(k, _)| k == kind)
        .filter_map(|(_, v)| v.get("root_read").cloned())
        .collect()
}

/// A failed update, so the item is restored.
fn failing_update(u: &UserFx) {
    updating(u, |app, m| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        write(&app.join("added.txt"), "new", 0o644);
        m.user_unit = ("failed".into(), "failed".into());
    });
}

/// The item as `alice`, a user-level account that is not the host's
/// dedicated one (`update-desk`): the click's snapshot and the plan name
/// her, and her run is started.
fn as_alice(u: &mut UserFx) {
    start_as(u, true, false);
}

/// Starts item `i2`'s run, as `alice` when `alice`, and with the owner's
/// host setting *user files are on network storage* frozen in the click's
/// snapshot when `ticked` (owner decision 50).
fn start_as(u: &mut UserFx, alice: bool, ticked: bool) {
    if alice {
        u.fx.items[1].account = "alice".into();
        u.fx.account = ItemAccount::User("alice".into());
    }
    u.fx.items[1].user_files_on_network = ticked;
    let mut items = u.fx.f.items();
    items[1] = u.fx.items[1].clone();
    u.fx.store()
        .insert_click_snapshot(&ud_core::click::ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items,
        })
        .unwrap();
    assert_eq!(
        u.fx.store()
            .claim_run("pb-1", "i2", RUN, &[], &*u.fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        u.fx.store()
            .start_run(RUN, chrono::Duration::hours(1), &*u.fx.clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
}

/// Owner decision 49, Blocker B: a user-level item of `alice` is backed up
/// and restored as `alice`, but its root reads go as the host's dedicated
/// account, through that account's login, the ledger's rows naming it; the
/// restore is *restored* on the matching read. The follower's login for a
/// row is the row's account's: the item's own, or the dedicated one, and no
/// other.
#[tokio::test]
async fn a_user_level_restore_is_restored_on_a_matching_root_read_through_the_control_login() {
    let mut u = user_fx();
    as_alice(&mut u);
    let before = listing(&u.app);
    failing_update(&u);
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(listing(&u.app), before);
    assert_eq!(root_reads(&u), ["path-read", "path-read"]);
    let logins = u.fx.model.lock().unwrap().wrapper_logins.clone();
    assert_eq!(
        logins.iter().filter(|(v, _)| v == "path-read").count(),
        2,
        "{logins:?}"
    );
    // The version's root reads too (PLAN Task 28 Part B2d, second slice).
    assert!(logins.iter().any(|(v, _)| v == "file-read"), "{logins:?}");
    for (verb, login) in &logins {
        assert_eq!(login.as_deref(), Some("update-desk"), "{verb}");
    }
    let rows = u.fx.store().run_commands(RUN).unwrap();
    for c in &rows {
        let want = match c.kind {
            ud_store::CommandKind::Root => "update-desk",
            ud_store::CommandKind::Host => "alice",
        };
        assert_eq!(c.account, want, "{c:?}");
    }
    assert_eq!(read_steps(&u, "backup")[1]["matched"], json!(true));
    assert_eq!(read_steps(&u, "restore")[0]["matched"], json!(true));
    // What was set aside is discarded: the restore was concluded.
    assert!(beside(&u).is_empty(), "{:?}", beside(&u));
    // The follower's logins.
    let store = u.fx.store();
    let item = &u.fx.items[1];
    let login = |acct: &str| commands::login_of_row(store, "pb-1", item, &u.fx.remote, acct);
    let user_of = |h: &HostSpec| match &h.transport {
        ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
        ud_core::hosts::Transport::Local => String::new(),
    };
    assert_eq!(
        user_of(&login("update-desk").unwrap().unwrap()),
        "update-desk"
    );
    assert_eq!(user_of(&login("alice").unwrap().unwrap()), "alice");
    assert!(login("mallory").unwrap().is_err());
}

/// The forged-answer route of a restore: the helper's genuine restore is
/// followed, after its last answer, by the account writing the updated
/// version back (as its login could, before the desk looks). The root read
/// differs from the desk's copy: *failed, not restored*, the lock
/// quarantined, what was set aside left for the owner; never *restored*.
#[tokio::test]
async fn a_helper_that_answers_restored_while_the_files_differ_is_not_restored() {
    let u = user_fx();
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().tamper_after_restored = Some((u.app.join("VERSION"), "1.3.0".into()));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(detail.contains("not confirmed as root"), "{detail}");
    assert!(r.host_unknown);
    assert_eq!(
        holds(&u.fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert_eq!(read_steps(&u, "restore")[0]["matched"], json!(false));
    assert!(!u.asked.lock().unwrap().iter().any(|a| a == "discard"));
}

/// A restore whose root read is refused (a mount made inside the tree after
/// the backup: `entry_unsupported`), or whose answer cannot be verified (a
/// rewritten reply), is never *restored*: the first ends *failed, not
/// restored* and quarantined, the second uncertain and quarantined.
#[tokio::test]
async fn a_refused_or_unverified_restore_read_is_never_restored() {
    for unverified in [false, true] {
        let u = user_fx();
        u.fx.start();
        failing_update(&u);
        if unverified {
            u.fx.model.lock().unwrap().forge = Some(Box::new(|m, _, line| {
                let reads = m
                    .verbs
                    .iter()
                    .filter(|v| v.starts_with("path-read"))
                    .count();
                (reads >= 2 && line.contains("\"reads\"")).then(|| {
                    (
                        0,
                        rewritten(line, |v| {
                            v["answer"]["reply"]["outcome"]["reads"][0]["entries"] = json!(1);
                        }),
                    )
                })
            }));
        } else {
            u.faults.lock().unwrap().refuse_read_after_rename =
                Some(("entry_unsupported", format!("{}/lib", s(&u.app))));
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let run = u.fx.store().run(RUN).unwrap().unwrap();
        assert_ne!(run.outcome.as_deref(), Some(run::FAILED_RESTORED), "{r:?}");
        if unverified {
            assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
            assert_eq!(run.state, "uncertain");
        } else {
            let (outcome, detail) = ended(&r);
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
            assert!(detail.contains("entry_unsupported"), "{detail}");
        }
        assert!(r.host_unknown);
        assert_eq!(
            holds(&u.fx),
            vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())],
            "{unverified}"
        );
    }
}

/// The same three for the backup: a forged copy (the helper's `done` with
/// one file's bytes changed and its hash to match: the desk's copy is not
/// what is on disk), a refused read, and an unverified one. None makes the
/// backup good; Pi is never asked and nothing of the update runs: the first
/// two end *not started: backup failed*, the desk keeping no copy; the
/// third, an answer the desk cannot verify, is uncertain and quarantined,
/// as every unverified answer to a signed request is (review P226-C1).
#[tokio::test]
async fn a_backup_is_good_only_on_a_matching_root_read() {
    for case in ["forged", "refused", "unverified"] {
        let u = user_fx();
        u.fx.start();
        let before = listing(&u.app);
        failing_update(&u);
        match case {
            "forged" => u.faults.lock().unwrap().forge_backup_copy = true,
            "refused" => {
                u.fx.model.lock().unwrap().read_refusal = Some(("read_limit", s(&u.app)));
            }
            _ => {
                u.fx.model.lock().unwrap().forge = Some(Box::new(|_, _, line| {
                    line.contains("\"reads\"").then(|| {
                        (
                            0,
                            rewritten(line, |v| {
                                v["answer"]["reply"]["outcome"]["reads"][0]["size"] = json!(0);
                            }),
                        )
                    })
                }));
            }
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        // Nothing of the update ran.
        let cmds = u.fx.model.lock().unwrap().host_commands.clone();
        assert!(!cmds.iter().any(|c| c == "demo-update"), "{case}: {cmds:?}");
        assert_eq!(listing(&u.app), before, "{case}");
        assert_eq!(root_reads(&u), ["path-read"], "{case}: {r:?}");
        if case == "unverified" {
            assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
        } else {
            let (outcome, detail) = ended(&r);
            assert_eq!(outcome, run::BACKUP_FAILED, "{case}: {r:?}");
            assert!(detail.contains("not confirmed as root"), "{case}: {detail}");
            assert!(kept(&u).is_none(), "{case}: the desk keeps no copy");
            assert!(holds(&u.fx).is_empty(), "{case}");
        }
    }
}

/// Owner decisions 49 and 50: a host whose snapshot's capability record
/// has no working wrapper (no systemd, none installed, not the trusted
/// release): no root read, the item concluded on the account's evidence
/// as before (*updated*, or *failed, restored*), the result labelled, and
/// the label kept as the run's evidence (review P234-C4).
#[tokio::test]
async fn without_a_working_wrapper_the_result_is_labelled_the_accounts_evidence() {
    for case in ["no-systemd", "no-wrapper", "untrusted"] {
        for failing in [false, true] {
            let mut u = user_fx();
            match case {
                "no-systemd" => u.fx.cap.systemd = false,
                "no-wrapper" => u.fx.cap.wrapper = None,
                _ => u.fx.cap.wrapper_trusted = false,
            }
            u.fx.start();
            if failing {
                failing_update(&u);
            } else {
                updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
            }
            let transport = host(&u);
            let r = run_user(&u, &transport, Some(&helper())).await;
            let (outcome, detail) = ended(&r);
            let want = if failing {
                run::FAILED_RESTORED
            } else {
                run::UPDATED
            };
            assert_eq!(outcome, want, "{case}: {r:?}");
            assert!(
                detail.contains(run::ACCOUNT_EVIDENCE_LABEL),
                "{case}: {detail}"
            );
            assert!(root_reads(&u).is_empty(), "{case}");
            assert_eq!(
                read_steps(&u, "backup")[0]["mode"],
                json!("account_evidence"),
                "{case}"
            );
            assert!(
                u.fx.steps().iter().any(|(k, v)| k == "backup"
                    && v["evidence_label"]
                        .as_str()
                        .is_some_and(|l| l.contains(run::ACCOUNT_EVIDENCE_LABEL))),
                "{case}"
            );
        }
    }
}

/// The wrapper's refusals of the read a host's paths can meet: a network
/// or FUSE file system (stand-ins: the wrapper's sealed refusal, as the
/// root-ns tests show it gives), an unmounted automount, a nested mount.
fn read_refusals(u: &UserFx) -> Vec<(&'static str, &'static str, String)> {
    vec![
        ("network", "file_system_unsupported", s(&u.root)),
        ("fuse", "file_system_unsupported", s(&u.app)),
        ("automount", "file_system_unsupported", s(&u.root)),
        (
            "nested-mount",
            "entry_unsupported",
            format!("{}/lib", s(&u.app)),
        ),
    ]
}

/// Owner decision 50, the host setting off (the default): the root read is
/// required, and each refusal fails, never falls back: at the backup
/// *not started: backup failed*, nothing run; at the restore *failed, not
/// restored*, quarantined. Nothing is labelled the account's evidence.
#[tokio::test]
async fn setting_off_every_refusal_fails_at_backup_and_at_restore() {
    for at_restore in [false, true] {
        for n in 0..4 {
            let u = user_fx();
            let (case, code, path) = read_refusals(&u)[n].clone();
            if at_restore {
                u.faults.lock().unwrap().refuse_read_after_rename = Some((code, path));
            } else {
                u.fx.model.lock().unwrap().read_refusal = Some((code, path));
            }
            u.fx.start();
            failing_update(&u);
            let transport = host(&u);
            let r = run_user(&u, &transport, Some(&helper())).await;
            let (outcome, detail) = ended(&r);
            let want = if at_restore {
                run::FAILED_NOT_RESTORED
            } else {
                run::BACKUP_FAILED
            };
            assert_eq!(outcome, want, "{case} {at_restore}: {r:?}");
            assert!(detail.contains(code), "{case}: {detail}");
            assert!(
                !detail.contains(run::ACCOUNT_EVIDENCE_LABEL),
                "{case}: {detail}"
            );
            assert_eq!(read_steps(&u, "backup")[0]["mode"], json!("required"));
            let cmds = u.fx.model.lock().unwrap().host_commands.clone();
            assert_eq!(
                cmds.iter().any(|c| c == "demo-update"),
                at_restore,
                "{case}"
            );
            if at_restore {
                assert_eq!(
                    holds(&u.fx),
                    vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
                );
            }
        }
    }
}

/// Owner decision 50, the host ticked *user files are on network storage*
/// (frozen in the click's snapshot): a refusal of the read falls back to
/// the account's own evidence, labelled, at the backup (the update runs and
/// is *updated*) and at the restore (*failed, restored*); a match
/// confirms, unlabelled; a mismatch still fails, root having seen other
/// files; and a failure that is not a refusal of the read itself (the
/// wrapper's own `insecure_path`) fails too (**designer's call**).
#[tokio::test]
async fn setting_on_a_refusal_is_labelled_a_match_confirms_a_mismatch_fails() {
    // Refusals.
    for at_restore in [false, true] {
        for n in 0..4 {
            let mut u = user_fx();
            let (case, code, path) = read_refusals(&u)[n].clone();
            if at_restore {
                u.faults.lock().unwrap().refuse_read_after_rename = Some((code, path));
                failing_update(&u);
            } else {
                u.fx.model.lock().unwrap().read_refusal = Some((code, path));
                updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
            }
            start_as(&mut u, false, true);
            let transport = host(&u);
            let r = run_user(&u, &transport, Some(&helper())).await;
            let (outcome, detail) = ended(&r);
            let want = if at_restore {
                run::FAILED_RESTORED
            } else {
                run::UPDATED
            };
            assert_eq!(outcome, want, "{case} {at_restore}: {r:?}");
            assert!(
                detail.contains(run::ACCOUNT_EVIDENCE_LABEL) && detail.contains(code),
                "{case}: {detail}"
            );
            assert_eq!(
                read_steps(&u, "backup")[0]["mode"],
                json!("network_storage")
            );
        }
    }
    // A match, updated and restored: confirmed, unlabelled.
    for failing in [false, true] {
        let mut u = user_fx();
        if failing {
            failing_update(&u);
        } else {
            updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        }
        start_as(&mut u, false, true);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        let want = if failing {
            run::FAILED_RESTORED
        } else {
            run::UPDATED
        };
        assert_eq!(outcome, want, "{r:?}");
        assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
        assert_eq!(read_steps(&u, "backup")[1]["matched"], json!(true));
    }
    // A mismatch: at the backup (a forged copy) and at the restore (the
    // account writes the updated file back after the helper's `restored`).
    for at_restore in [false, true] {
        let mut u = user_fx();
        failing_update(&u);
        if at_restore {
            u.faults.lock().unwrap().tamper_after_restored =
                Some((u.app.join("VERSION"), "1.3.0".into()));
        } else {
            u.faults.lock().unwrap().forge_backup_copy = true;
        }
        start_as(&mut u, false, true);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        let want = if at_restore {
            run::FAILED_NOT_RESTORED
        } else {
            run::BACKUP_FAILED
        };
        assert_eq!(outcome, want, "{at_restore}: {r:?}");
        assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
    }
    // Not a refusal of the read itself.
    let mut u = user_fx();
    u.fx.model.lock().unwrap().read_refusal =
        Some(("insecure_path", "/usr/local/libexec/update-desk".into()));
    failing_update(&u);
    start_as(&mut u, false, true);
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::BACKUP_FAILED, "{r:?}");
    assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
}

/// The brief's signer-and-gate check, through the real path
/// (`root_read_command`, the run gate `under_current_run`, the signer's
/// `within_snapshot`): a read naming a path outside the snapshot item's
/// own (`Scope::item_paths`), or for a scope that is not a user-level
/// item's, is never signed (`not_signed`), and nothing reaches the
/// wrapper; the item's own path is read. Only the read takes the
/// control login.
#[tokio::test]
async fn the_signer_and_gate_sign_a_read_of_the_items_own_paths_alone() {
    let mut u = user_fx();
    as_alice(&mut u);
    let transport = host(&u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let d = u.fx.cmd(&transport);
    let rd = commands::RootDeps { signer: &signer };
    let item = &u.fx.items[1];
    let t = commands::RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item,
        host: &u.fx.remote,
        systemd: true,
        not_after: None,
        held: None,
    };
    let own = vec![s(&u.app)];
    let user = ItemAccount::User("alice".into());
    let system = ItemAccount::Root("update-desk".into());
    let scope = |account: &'static ItemAccount| Scope {
        context: ud_adapters::root::Context::Run { run_id: RUN, item },
        update: &u.fx.sections.update,
        capability: &u.fx.cap,
        installed: &[],
        covered: None,
        account_homes: Some(&u.fx.homes),
        upstream: Some(&u.fx.sections.upstream),
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: Some(account),
        item_paths: &own,
        reader: None,
    };
    let user: &'static ItemAccount = Box::leak(Box::new(user));
    let system: &'static ItemAccount = Box::leak(Box::new(system));
    let state = |a: CommandAnswer| match a {
        CommandAnswer::Finished { result, .. } => match *result {
            CommandResult::Root(r) => (r.state.clone(), r.outcome.clone()),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let other = s(&u.root.join("other"));
    for (n, (paths, sc)) in [
        (vec![other.clone()], scope(user)),
        (vec![s(&u.app), other.clone()], scope(user)),
        (own.clone(), scope(system)),
    ]
    .into_iter()
    .enumerate()
    {
        let a =
            commands::root_read_command(&d, &rd, &t, &sc, &format!("t{n}"), Verb::PathRead(paths))
                .await
                .unwrap();
        assert_eq!(state(a).0, "not_signed", "{n}");
    }
    assert!(u.fx.verbs().is_empty(), "{:?}", u.fx.verbs());
    // Another verb never takes the control login.
    let a = commands::root_read_command(
        &d,
        &rd,
        &t,
        &scope(user),
        "t8",
        Verb::DebInstalled(vec!["demo-agent".into()]),
    )
    .await
    .unwrap();
    assert!(matches!(a, CommandAnswer::Invalid(_)), "{a:?}");
    // The item's own path is read, as root, through the dedicated login.
    let a =
        commands::root_read_command(&d, &rd, &t, &scope(user), "t9", Verb::PathRead(own.clone()))
            .await
            .unwrap();
    let (st, outcome) = state(a);
    assert_eq!(st, "ended");
    let reads = outcome.unwrap().reads.clone().unwrap();
    assert_eq!(reads[0].path, s(&u.app));
    let logins = u.fx.model.lock().unwrap().wrapper_logins.clone();
    assert_eq!(
        logins,
        [("path-read".to_owned(), Some("update-desk".to_owned()))]
    );
}

// --- PLAN Task 28 review P233 ---

/// Review P233's note: a user-level item on a path resting on the
/// account's evidence says so however it ends: stopped by the owner after
/// the change, or uncertain (a command of Pi's that never ends), in what
/// the run returns and in the run's stored detail the page shows.
#[tokio::test]
async fn stopped_and_uncertain_ends_of_a_labelled_item_say_so() {
    for case in ["stopped", "uncertain"] {
        let mut u = user_fx();
        u.fx.cap.wrapper = None;
        u.fx.start();
        let store_path = u.fx.f.dir.path().join("desk.db");
        u.fx.model.lock().unwrap().on_host = Box::new(move |_, cmd| {
            if cmd != "demo-update" {
                return (0, String::new());
            }
            if case == "stopped" {
                store_stop(&store_path);
                (0, "done\n".into())
            } else {
                (-1, String::new())
            }
        });
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let shown = match &r.outcome {
            ItemOutcome::Ended { outcome, detail } => {
                assert_eq!(outcome, run::STOPPED_AFTER_CHANGE, "{case}: {r:?}");
                detail.clone()
            }
            ItemOutcome::Uncertain { reason } => {
                assert_eq!(case, "uncertain", "{r:?}");
                reason.clone()
            }
        };
        assert!(
            shown.contains(run::ACCOUNT_EVIDENCE_LABEL),
            "{case}: {shown}"
        );
        let stored =
            u.fx.store()
                .run(RUN)
                .unwrap()
                .unwrap()
                .detail
                .unwrap_or_default();
        assert!(
            stored.contains(run::ACCOUNT_EVIDENCE_LABEL),
            "{case}: {stored}"
        );
    }
}

// --- PLAN Task 28 review P235 ---

/// Review P235-C1: on a ticked host, a `path-read` whose step wrote its
/// outcome and then exited abnormally (status 9, as a failed outcome
/// directory sync leaves it) is a wrapper failure, never the read's own
/// answer: after writing a refusal it does not fall back (*not started:
/// backup failed*, unlabelled), and after writing a matching record it
/// does not confirm (the same). With the ordinary exits (1 after a
/// refusal, 0 after a match) the fallback and the confirmation hold, as
/// `setting_on_a_refusal_is_labelled_a_match_confirms_a_mismatch_fails`
/// shows.
#[tokio::test]
async fn an_abnormal_exit_after_the_reads_outcome_neither_falls_back_nor_confirms() {
    for refused in [true, false] {
        let mut u = user_fx();
        {
            let mut m = u.fx.model.lock().unwrap();
            if refused {
                m.read_refusal = Some(("file_system_unsupported", s(&u.root)));
            }
            m.abnormal_exit = Some(("path-read".into(), "9".into()));
        }
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        start_as(&mut u, false, true);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::BACKUP_FAILED, "{refused}: {r:?}");
        assert!(
            !detail.contains(run::ACCOUNT_EVIDENCE_LABEL),
            "{refused}: {detail}"
        );
        let step = &read_steps(&u, "backup")[1];
        assert_eq!(step["read"], json!(false), "{refused}: {step}");
        assert!(step.get("fell_back").is_none(), "{refused}: {step}");
        let cmds = u.fx.model.lock().unwrap().host_commands.clone();
        assert!(!cmds.iter().any(|c| c == "demo-update"), "{refused}");
    }
}

/// Review P236-C1: the desk's side of a refusal whose result record is
/// true but was not made durable (`record-result`'s directory sync failed
/// after its rename: the root-ns test
/// `a_record_whose_directory_sync_failed_is_served_as_written`). `status`
/// serves that true record, *ended*, `exit-code`, `exited`, 1, with the
/// read's refusal: a ticked host falls back on it, labelled, as on any
/// refusal; an unticked one fails (*not started: backup failed*). Had the
/// state reverted (a crash before the sync landed), the request reads
/// *interrupted*: the run is uncertain on either host, never a fallback
/// and never a confirmation, even though (review P237's note) its `status`
/// still serves the refusal the step wrote, as the real wrapper's can.
#[tokio::test]
async fn a_true_refusal_record_falls_back_only_when_ticked_and_a_reverted_one_is_uncertain() {
    for ticked in [true, false] {
        for reverted in [false, true] {
            let mut u = user_fx();
            {
                let mut m = u.fx.model.lock().unwrap();
                m.read_refusal = Some(("file_system_unsupported", s(&u.root)));
                if reverted {
                    m.interrupted_verb = Some("path-read".into());
                }
            }
            updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
            start_as(&mut u, false, ticked);
            let transport = host(&u);
            let r = run_user(&u, &transport, Some(&helper())).await;
            let case = format!("ticked {ticked}, reverted {reverted}");
            if reverted {
                assert!(
                    matches!(&r.outcome, ItemOutcome::Uncertain { .. }),
                    "{case}: {r:?}"
                );
                assert!(
                    !read_steps(&u, "backup")
                        .iter()
                        .any(|v| v.get("fell_back").is_some() || v.get("matched").is_some()),
                    "{case}"
                );
                // The reverted request kept the outcome its step wrote,
                // its sealed refusal, and was served with it.
                assert!(
                    u.fx.model
                        .lock()
                        .unwrap()
                        .requests
                        .values()
                        .any(|(st, o, _)| {
                            *st == State::Interrupted
                                && o.as_ref().is_some_and(|o| {
                                    o["verb"] == "path-read"
                                        && o["refused"]["code"] == "file_system_unsupported"
                                })
                        }),
                    "{case}: the surviving outcome"
                );
                continue;
            }
            let (outcome, detail) = ended(&r);
            if ticked {
                assert_eq!(outcome, run::UPDATED, "{case}: {r:?}");
                assert!(detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{case}");
            } else {
                assert_eq!(outcome, run::BACKUP_FAILED, "{case}: {r:?}");
                assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{case}");
            }
        }
    }
}

// --- PLAN Task 28 Part B2d, second slice: a user-level item's version
// read as root ---

/// [`run_user`], asked to confirm *already up to date* first when
/// `confirm` (the pre-start check found the item at the target by the
/// account's read: `prestart`'s `user_version`).
async fn run_user_confirming(u: &UserFx, transport: &FakeTransport, confirm: bool) -> run::ItemRun {
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let helper = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&helper),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = driver();
    run::run_item_confirming(&d, &plan, RUN, &mut driver, confirm)
        .await
        .unwrap()
}

/// The version reads as root the run made: `file-read`'s, each with the
/// login its `act` came through.
fn version_reads(u: &UserFx) -> Vec<(String, Option<String>)> {
    u.fx.model
        .lock()
        .unwrap()
        .wrapper_logins
        .iter()
        .filter(|(v, _)| v == "file-read")
        .cloned()
        .collect()
}

/// Every verification failure the run recorded.
fn verify_failures(u: &UserFx) -> Vec<String> {
    u.fx.steps()
        .into_iter()
        .filter(|(k, _)| k == "verify")
        .flat_map(|(_, v)| {
            v["failures"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| f.as_str().map(str::to_owned))
        })
        .collect()
}

/// The `version_read` class the run recorded (from the snapshot alone).
fn version_class(u: &UserFx) -> serde_json::Value {
    u.fx.steps()
        .into_iter()
        .find_map(|(k, v)| {
            (k == "backup")
                .then(|| v.get("version_read").cloned())
                .flatten()
        })
        .unwrap_or_default()
}

/// PLAN Task 28 Part B2d, second slice: a user-level item (as `alice`)
/// whose card reads `VERSION` is *updated* only when the reader's file,
/// read as root (`file-read`, through the host's dedicated account's login,
/// the ledger's rows naming it), meets the target and the account's own
/// read agrees. Nothing says *the account's own evidence*.
#[tokio::test]
async fn a_user_level_version_is_updated_only_on_a_root_read_that_agrees() {
    let mut u = user_fx();
    as_alice(&mut u);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{r:?}");
    assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
    let reads = version_reads(&u);
    assert!(!reads.is_empty());
    for (_, login) in &reads {
        assert_eq!(login.as_deref(), Some("update-desk"));
    }
    assert!(
        // The read is alice's, the item's account (review P238).
        u.fx.verbs().contains(&format!(
            "file-read file alice {} {}",
            s(&u.app),
            s(&u.app.join("VERSION"))
        )),
        "{:?}",
        u.fx.verbs()
    );
    for c in u.fx.store().run_commands(RUN).unwrap() {
        if c.kind == ud_store::CommandKind::Root {
            assert_eq!(c.account, "update-desk", "{c:?}");
        }
    }
    assert_eq!(version_class(&u)["mode"], json!("required"));
    assert!(verify_failures(&u).is_empty(), "{:?}", verify_failures(&u));
}

/// PLAN Task 28 Part B2d, second slice, the forged route: Pi's update
/// changes nothing, and a shell function in the account's login answers
/// the target for every read of the version, while `VERSION` still says
/// the old one. The root read sees 1.2.0: the check fails (the version
/// below the target, and the two reads disagree), toward fix and restore,
/// never *updated*; the restore's confirmation fails the same way
/// (*failed, not restored*, quarantined), since the account still forges.
#[tokio::test]
async fn a_forged_account_version_is_never_updated() {
    let mut u = user_fx();
    as_alice(&mut u);
    u.fx.model.lock().unwrap().forged_read = Some(Some("1.3.0".into()));
    updating(&u, |_, _| {});
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, _) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{r:?}");
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    let f = verify_failures(&u);
    assert!(
        f.iter()
            .any(|x| x.contains("read as root") && x.contains("older than the target 1.3.0")),
        "{f:?}"
    );
    // Owner decision 53: the disagreement is said without either value.
    assert!(f.iter().any(|x| x.contains("disagree")), "{f:?}");
    assert!(
        !f.iter()
            .any(|x| x.contains("(1.3.0)") || x.contains("(1.2.0)")),
        "{f:?}"
    );
    assert_eq!(
        holds(&u.fx),
        vec![("demo-remote/machine".to_owned(), "quarantined".to_owned())]
    );
}

/// PLAN Task 28 Part B2d, second slice: a restore's confirmation needs the
/// version read as root to be the version before the run. With the
/// reader's file in the item's paths, the restore puts it back: *failed,
/// restored*. With the reader's file outside them (`state/VERSION`, which
/// the update moved on and no restore puts back), the account's read says
/// 1.2.0 (it reads the install's `VERSION`) but root reads 1.3.0: *failed,
/// not restored*, quarantined.
#[tokio::test]
async fn a_restore_is_confirmed_only_on_the_root_read_version_before_the_run() {
    for outside in [false, true] {
        let mut u = user_fx();
        if outside {
            mkdir(&u.root.join("state"), 0o755);
            write(&u.root.join("state/VERSION"), "1.2.0", 0o644);
            u.fx.sections.installed = InstalledReader::FileVersion {
                root: s(&u.root),
                path: "state/VERSION".into(),
                parser: FileParser::FirstLine,
            };
        }
        u.fx.start();
        let state = u.root.join("state/VERSION");
        updating(&u, move |app, m| {
            write(&app.join("VERSION"), "1.3.0", 0o644);
            if outside {
                write(&state, "1.3.0", 0o644);
            }
            m.user_unit = ("failed".into(), "failed".into());
        });
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
        if outside {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
            assert!(
                detail.contains("read as root")
                    && detail.contains("not the version before the run"),
                "{detail}"
            );
        } else {
            assert_eq!(outcome, run::FAILED_RESTORED, "{r:?}");
        }
        // The restore's confirmation read the version as root too.
        assert!(version_reads(&u).len() >= 2, "{outside}");
    }
}

/// PLAN Task 28 Part B2d, second slice: a reader root cannot confirm
/// without running a program (`registry_version`, run as the account) is
/// labelled from the snapshot's reader kind alone, before the run: no
/// `file-read` is sent, the item's paths are still confirmed as root, and
/// its *updated* says it rests on the account's own evidence, the label
/// recorded for a restart.
#[tokio::test]
async fn a_registry_version_item_is_labelled_from_the_snapshot() {
    let mut u = user_fx();
    u.fx.sections.installed =
        InstalledReader::Template(ud_core::templates::Template::RegistryVersion {
            program: "demo".into(),
            path: None,
        });
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{r:?}");
    assert!(
        detail.contains(run::ACCOUNT_EVIDENCE_LABEL) && detail.contains("registry_version"),
        "{detail}"
    );
    assert!(version_reads(&u).is_empty());
    assert_eq!(root_reads(&u), ["path-read"]);
    assert_eq!(read_steps(&u, "backup")[0]["mode"], json!("required"));
    assert_eq!(version_class(&u)["mode"], json!("account_evidence"));
    assert!(
        u.fx.steps().iter().any(|(_, v)| v["evidence_label"]
            .as_str()
            .is_some_and(|l| l.contains("registry_version"))),
        "the label is recorded"
    );
    // The pre-start check's class, from the same snapshot.
    let reads = Reads(u.fx.model.clone());
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    assert!(matches!(
        run::user_up_to_date(&plan, &Ok(None)),
        Some(Err(l)) if l.contains("registry_version")
    ));
    let file = user_fx();
    let plan = ItemPlan {
        sections: &file.fx.sections,
        account: &file.fx.account,
        ..plan
    };
    assert_eq!(run::user_up_to_date(&plan, &Ok(None)), Some(Ok(())));
}

/// PLAN Task 28 Part B2d, second slice, decision 50: the wrapper refuses
/// the version read (a network file system's sealed refusal). Unticked,
/// that fails the check, at the update and at the restore's confirmation:
/// *failed, not restored*. Ticked, the account's read decides, labelled:
/// *updated, on the account's own evidence*, the label recorded. A
/// refusal whose step then failed (exit 9, reviews P235, P236) never falls
/// back. Review P238: the wrapper's `account_access_denied` (the account
/// could not read the file itself, as root's account database and the
/// path's modes and ACLs say) is such a refusal too.
#[tokio::test]
async fn a_refused_version_read_falls_back_labelled_only_when_ticked() {
    for (ticked, abnormal, code) in [
        (false, false, "file_system_unsupported"),
        (true, false, "file_system_unsupported"),
        (true, true, "file_system_unsupported"),
        (false, false, "account_access_denied"),
        (true, false, "account_access_denied"),
    ] {
        let mut u = user_fx();
        {
            let mut m = u.fx.model.lock().unwrap();
            m.file_read_refusal = Some((code, s(&u.root)));
            if abnormal {
                m.abnormal_exit = Some(("file-read".into(), "9".into()));
            }
        }
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        start_as(&mut u, false, ticked);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let case = format!("ticked {ticked}, abnormal {abnormal}, {code}");
        let (outcome, detail) = ended(&r);
        if ticked && !abnormal {
            assert_eq!(outcome, run::UPDATED, "{case}: {r:?}");
            assert!(
                detail.contains(run::ACCOUNT_EVIDENCE_LABEL)
                    && detail.contains("refused the read of the item's version"),
                "{case}: {detail}"
            );
            assert!(
                u.fx.steps().iter().any(|(_, v)| v["evidence_label"]
                    .as_str()
                    .is_some_and(|l| l.contains("the item's version"))),
                "{case}"
            );
        } else {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{case}: {r:?}");
            assert!(
                detail.contains("could not be read as root"),
                "{case}: {detail}"
            );
            assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{case}");
        }
    }
}

/// PLAN Task 28 Part B2d, second slice: a version read whose answer the
/// desk cannot verify (a rewritten reply, its seal kept: the dedicated
/// account's login answering the target) is no answer: the run ends
/// uncertain, quarantined, never *updated*.
#[tokio::test]
async fn an_unverified_version_read_ends_uncertain() {
    let u = user_fx();
    u.fx.start();
    u.fx.model.lock().unwrap().forge = Some(Box::new(|_, _, line| {
        line.contains("\"file\":{").then(|| {
            (
                0,
                rewritten(line, |v| {
                    v["answer"]["reply"]["outcome"]["file"]["hex"] = json!("312e332e30");
                }),
            )
        })
    }));
    updating(&u, |_, _| {});
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    let run = u.fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_ne!(run.outcome.as_deref(), Some(run::UPDATED));
    assert!(r.host_unknown);
}

/// PLAN Task 28 Part B2d, second slice, *already up to date* (as review
/// P226's block for system items): the pre-start check found the item at
/// the target by the account's read, so the run confirms it first, before
/// any backup. `VERSION` read as root at the target and the account
/// agreeing: *already up to date*, confirmed. The account forging the
/// target over `VERSION`'s 1.2.0: *not started*, nothing having run, the
/// lock released. On a ticked host a refused read leaves the account's
/// read to decide: *already up to date*, labelled.
#[tokio::test]
async fn already_up_to_date_is_confirmed_by_the_root_read_or_not_started() {
    for case in ["confirmed", "forged", "ticked"] {
        let mut u = user_fx();
        match case {
            "confirmed" => {
                write(&u.app.join("VERSION"), "1.3.0", 0o644);
                u.fx.model.lock().unwrap().installed = Some("1.3.0".into());
            }
            "forged" => u.fx.model.lock().unwrap().forged_read = Some(Some("1.3.0".into())),
            _ => {
                let mut m = u.fx.model.lock().unwrap();
                m.installed = Some("1.3.0".into());
                m.forged_read = Some(Some("1.3.0".into()));
                m.file_read_refusal = Some(("file_system_unsupported", s(&u.root)));
            }
        }
        start_as(&mut u, false, case == "ticked");
        let transport = host(&u);
        let r = run_user_confirming(&u, &transport, true).await;
        let (outcome, detail) = ended(&r);
        match case {
            "confirmed" => {
                assert_eq!(outcome, crate_prestart::ALREADY_UP_TO_DATE, "{r:?}");
                assert!(detail.contains("confirmed by the root wrapper"), "{detail}");
                assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
            }
            "forged" => {
                assert_eq!(outcome, crate_prestart::NOT_STARTED, "{r:?}");
                assert!(detail.contains("does not confirm"), "{detail}");
            }
            _ => {
                assert_eq!(outcome, crate_prestart::ALREADY_UP_TO_DATE, "{r:?}");
                assert!(
                    detail.contains(run::ACCOUNT_EVIDENCE_LABEL)
                        && detail.contains("on the account's read"),
                    "{detail}"
                );
            }
        }
        // Nothing of the update, the backup or the helper ran.
        assert!(u.asked.lock().unwrap().is_empty(), "{case}");
        assert!(root_reads(&u).is_empty(), "{case}");
        assert_eq!(version_reads(&u).len(), 1, "{case}");
        assert!(holds(&u.fx).is_empty(), "{case}: the lock is released");
    }
}

/// Review P238-C2, the desk's side: once the account's own read of the
/// version has failed (here: its reader answers an error, as a reader
/// denied its file would), the sample fails on that alone and the desk
/// asks root for nothing: no `file-read` is sent, after the update or at
/// the restore's confirmation, and the item is never *updated*.
#[tokio::test]
async fn no_root_version_read_follows_a_failed_account_read() {
    let u = user_fx();
    u.fx.start();
    u.fx.model.lock().unwrap().account_read_error = Some("permission denied".into());
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, _) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{r:?}");
    assert!(version_reads(&u).is_empty(), "{:?}", u.fx.verbs());
    assert!(
        !u.fx.verbs().iter().any(|v| v.starts_with("file-read")),
        "{:?}",
        u.fx.verbs()
    );
    assert!(
        verify_failures(&u)
            .iter()
            .any(|f| f.contains("permission denied")),
        "{:?}",
        verify_failures(&u)
    );
}

// --- audit A-M6: a user-level health unit's listener, read as the account ---

/// The user unit's control group, as `/proc/<pid>/cgroup` shows it.
const USER_UNIT_CGROUP: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/demo-user.service\n";

/// The item's health gains an `http` check on port 8080, and the account's
/// `ss` shows process 4242 listening there, in `cgroup`.
fn user_http(u: &mut UserFx, cgroup: &str) {
    u.fx.sections.health.http = Some(HttpCheck {
        port: 8080,
        path: "/health".into(),
        expect: HttpExpect {
            statuses: vec![200],
            body_contains: Some("ok".into()),
        },
    });
    let mut m = u.fx.model.lock().unwrap();
    m.user_ss = "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* users:((\"demo\",pid=4242,fd=3))\n".into();
    m.user_cgroups.insert(4242, cgroup.into());
}

/// Audit A-M6: a user-level item whose health has an `http` check, which
/// step 7 accepted on the account's own listener facts, is verified on the
/// same facts read as the account during the run, and ends *updated*.
/// Before the fix the run had no listener report for a user unit, so every
/// sample failed (*could not be read*) and the restore failed the same way.
#[tokio::test]
async fn a_m6_a_user_level_http_item_is_verified_by_the_accounts_listener() {
    let mut u = user_fx();
    user_http(&mut u, USER_UNIT_CGROUP);
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let m = u.fx.model.lock().unwrap();
    assert!(m.user_ss_reads > 0, "the listener was read as the account");
    assert!(
        m.http_calls
            .iter()
            .any(|(_, port, path)| *port == 8080 && path == "/health"),
        "{:?}",
        m.http_calls
    );
}

/// Audit A-M6: a failed update of such an item is restored, and the
/// restore's verification passes on the account's listener: *failed,
/// restored*, nothing quarantined (before the fix: *failed, not restored*
/// and quarantined, whatever the host's state).
#[tokio::test]
async fn a_m6_a_failed_user_level_http_item_is_restored_not_quarantined() {
    let mut u = user_fx();
    user_http(&mut u, USER_UNIT_CGROUP);
    u.fx.start();
    failing_update(&u);
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert!(!r.host_unknown, "{r:?}");
    assert!(holds(&u.fx).is_empty(), "{:?}", holds(&u.fx));
}

/// Audit A-M6: the port held by a process of another unit (or none of the
/// account's) does not verify the item: each sample fails with the
/// listener's reason, as a system unit's does, and the run is never
/// *updated*.
#[tokio::test]
async fn a_m6_a_port_held_outside_the_user_unit_does_not_verify() {
    let mut u = user_fx();
    user_http(
        &mut u,
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/other.service\n",
    );
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_ne!(ended(&r).0, run::UPDATED, "{r:?}");
    let steps = u.fx.steps();
    let said = steps
        .iter()
        .filter(|(k, _)| k.starts_with("verify"))
        .any(|(_, v)| {
            v.to_string()
                .contains("the health unit does not listen on TCP port 8080")
        });
    assert!(said, "{steps:?}");
}

// --- review P246-C4: a pip item's root read, held to the owner's patterns ---

/// The owner's denylist patterns for the item's host.
fn set_patterns(u: &UserFx, patterns: &[&str]) {
    u.fx.store()
        .set_discovery_host(&ud_store::DiscoveryHost {
            host_id: u.fx.items[1].host_id.clone(),
            enabled: true,
            roots: vec![],
            denylist: patterns.iter().map(|p| (*p).to_owned()).collect(),
        })
        .unwrap();
}

/// The item as a pip package, `demo-tool` in a venv (the install), its
/// card's reader `pip_metadata`: an assistant's card (the fixture's), on a
/// host whose owner patterns are `patterns`.
fn pip_fx(patterns: &[&str]) -> UserFx {
    let mut u = user_fx();
    let venv = s(&u.app);
    u.fx.sections.update = Update::Pip {
        package: "demo-tool".into(),
        venv: venv.clone(),
    };
    u.fx.sections.installed = InstalledReader::PipMetadata {
        venv,
        package: "demo-tool".into(),
    };
    set_patterns(&u, patterns);
    u
}

/// The `file-read` verbs the wrapper was sent.
fn file_reads(u: &UserFx) -> Vec<String> {
    u.fx.verbs()
        .into_iter()
        .filter(|v| v.starts_with("file-read"))
        .collect()
}

/// Review P246-C4: an assistant `pip_metadata` item's version is read as
/// root again, by the held form carrying the owner's patterns for the
/// host, canonical (lower-cased, without `/` at the ends, sorted, each
/// once), so the wrapper holds its own derivation to them; the result is
/// not labelled. Before the fix no root read was sent, and the result was
/// labelled on the account's own evidence.
#[tokio::test]
async fn p246_c4_an_assistant_pip_item_is_read_as_root_holding_the_owners_patterns() {
    let u = pip_fx(&["/Private/", "demo_tool-9.9.dist-info", "private"]);
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{r:?}");
    assert!(!detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
    let venv = s(&u.app);
    let reads = file_reads(&u);
    assert!(!reads.is_empty());
    for v in &reads {
        assert_eq!(
            v,
            &format!(
                "file-read dist-info-held alice {venv} {venv} demo-tool \
                 demo_tool-9.9.dist-info private"
            )
        );
    }
}

/// Review P246-C4 (and P244-C5's rule): each held read carries the owner's
/// patterns as they stand at that read, as the account's read uses them,
/// not a copy taken when the run was taken up.
#[tokio::test]
async fn p246_c4_each_held_read_carries_the_patterns_as_they_stand() {
    let u = pip_fx(&["first"]);
    u.fx.start();
    let db = u.fx.f.dir.path().join("desk.db");
    let host_id = u.fx.items[1].host_id.clone();
    updating(&u, move |app, _| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE discovery_hosts SET denylist = ?1 WHERE host_id = ?2",
                rusqlite::params!["[\"second\"]", host_id],
            )
            .unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let reads = file_reads(&u);
    assert!(!reads.is_empty());
    assert!(
        reads.iter().all(|v| v.ends_with(" demo-tool second")),
        "{reads:?}"
    );
}

/// Review P246-C4: owner patterns the held read cannot carry (more than a
/// message's arguments allow) send no root read: the version rests on the
/// account's own evidence, labelled with why, never a refused read that
/// would fail the item and quarantine it.
#[tokio::test]
async fn p246_c4_patterns_the_read_cannot_carry_leave_the_accounts_evidence_labelled() {
    let many: Vec<String> = (0..=ud_root_proto::rootread::MAX_HELD_PATTERNS)
        .map(|i| format!("p{i}"))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let u = pip_fx(&many);
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{r:?}");
    assert!(detail.contains(run::ACCOUNT_EVIDENCE_LABEL), "{detail}");
    assert!(
        detail.contains(ud_adapters::root::PIP_PATTERNS_UNCARRIED),
        "{detail}"
    );
    assert!(file_reads(&u).is_empty(), "{:?}", file_reads(&u));
    assert!(holds(&u.fx).is_empty());
}

/// Review P246-C4: the wrapper's `read_path_denied` (its derivation met a
/// path the owner denies, which only a forged account answer reaches: here
/// the account's read is forged to say the update's version) fails the
/// check even on a host the owner marked *user files are on network
/// storage*: it is not one of the read refusals that fall back to the
/// account's read.
#[tokio::test]
async fn p246_c4_a_denied_derived_path_fails_even_on_a_ticked_host() {
    let mut u = pip_fx(&["demo_tool-1.3.0.dist-info"]);
    start_as(&mut u, false, true);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    {
        let mut m = u.fx.model.lock().unwrap();
        m.forged_read = Some(Some("1.3.0".into()));
        m.file_read_refusal = Some(("read_path_denied", s(&u.app)));
    }
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{r:?}");
    assert!(!detail.contains("on network storage"), "{detail}");
    let steps = u.fx.steps();
    assert!(
        steps
            .iter()
            .filter(|(k, _)| k.starts_with("verify"))
            .any(|(_, v)| v.to_string().contains("could not be read as root")),
        "{steps:?}"
    );
    assert!(
        !steps
            .iter()
            .any(|(_, v)| v["version_read"]["fell_back"] == json!(true)),
        "{steps:?}"
    );
}

/// Review P246-C4: which form a card's root read takes, from the snapshot's
/// catalog revision: an assistant's card (the fixture's) is held to the
/// host's owner patterns; the same card as the owner's (a section the
/// owner's) is not held, as its account read is not; a card whose author
/// cannot be read (no such revision) is held, as the click's account read
/// is.
#[test]
fn p246_c4_an_owners_card_is_read_unheld_any_other_held() {
    let u = user_fx();
    set_patterns(&u, &["private"]);
    let store = u.fx.store();
    let mut item = u.fx.items[1].clone();
    assert_eq!(
        run::reader_patterns(store, &item).unwrap(),
        Some(vec!["private".to_owned()])
    );
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let id = format!("id = \"{}\"", item.record_id);
    let before = src.records.len();
    src.records.retain(|r| !r.contains(&id));
    assert_eq!(src.records.len() + 1, before, "{id}");
    let owners = store_common::v2_card(&item.record_id, &item.host_id, "demo-agent").replacen(
        "source = \"assistant\"",
        "source = \"owner\"",
        1,
    );
    assert!(owners.contains("source = \"owner\""), "{owners}");
    src.records.push(owners);
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    item.catalog_rev = store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    assert_eq!(run::reader_patterns(store, &item).unwrap(), None);
    item.catalog_rev += 1000;
    assert_eq!(
        run::reader_patterns(store, &item).unwrap(),
        Some(vec!["private".to_owned()])
    );
}

// --- review P271-C1: the owner's Stop inside the listener read ---

/// [`user_http`] with two processes of the unit listening on the port
/// (4242 and 4243), so the read asks two control groups, and the owner's
/// Stop written through the store's file.
fn user_http_two(u: &mut UserFx) {
    user_http(u, USER_UNIT_CGROUP);
    let db = u.fx.f.dir.path().join("desk.db");
    let mut m = u.fx.model.lock().unwrap();
    m.user_ss = "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* \
                 users:((\"demo\",pid=4242,fd=3),(\"demo\",pid=4243,fd=3))\n"
        .into();
    m.user_cgroups.insert(4243, USER_UNIT_CGROUP.into());
    m.store_path = Some(db);
}

/// Review P271-C1: the owner clicks Stop while the account's `ss` runs.
/// No control-group read starts after it, the sample's `http` fetch is not
/// made, and the run ends as a Stop after the change ends: *stopped*, the
/// lock quarantined. Before the fix the reader went on to read both control
/// groups and the sample went on to its fetch.
#[tokio::test]
async fn p271_c1_a_stop_during_ss_starts_no_further_listener_read() {
    let mut u = user_fx();
    user_http_two(&mut u);
    u.fx.model.lock().unwrap().stop_on_ss = true;
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert_stopped_quarantined(&u, &r);
    let m = u.fx.model.lock().unwrap();
    assert_eq!(m.user_ss_reads, 1);
    assert!(m.user_cgroup_reads.is_empty(), "{:?}", m.user_cgroup_reads);
    assert!(m.http_calls.is_empty(), "{:?}", m.http_calls);
}

/// Review P271-C1: the owner clicks Stop while the first of two
/// control-group reads runs. The second is never started, nor the fetch,
/// and the run ends as a Stop after the change ends. Before the fix the
/// second read was sent.
#[tokio::test]
async fn p271_c1_a_stop_between_cgroup_reads_starts_no_further_read() {
    let mut u = user_fx();
    user_http_two(&mut u);
    u.fx.model.lock().unwrap().stop_on_cgroup_read = Some(1);
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert_stopped_quarantined(&u, &r);
    let m = u.fx.model.lock().unwrap();
    assert_eq!(m.user_ss_reads, 1);
    assert_eq!(m.user_cgroup_reads, vec![4242]);
    assert!(m.http_calls.is_empty(), "{:?}", m.http_calls);
}

/// Review P271-C1: without a Stop, the same read asks both control groups
/// (so the two tests above observe the Stop, not a shorter read), and the
/// item is verified.
#[tokio::test]
async fn p271_c1_without_a_stop_both_cgroups_are_read() {
    let mut u = user_fx();
    user_http_two(&mut u);
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let m = u.fx.model.lock().unwrap();
    assert_eq!(&m.user_cgroup_reads[..2], &[4242, 4243]);
}

// --- review P272-C1: no `http` fetch after a Stop ---

/// A Stop after the change: the host's state unknown and the item's lock
/// quarantined (review P272-C1).
fn assert_stopped_quarantined(u: &UserFx, r: &run::ItemRun) {
    assert_eq!(ended(r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert!(r.host_unknown, "{r:?}");
    assert_eq!(
        holds(&u.fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// The item updated, its health an `http` check whose listener read is
/// set up by `set`, then run; the run's outcome.
async fn stopped_listener_run(set: impl FnOnce(&mut Model)) -> (UserFx, run::ItemRun) {
    let mut u = user_fx();
    user_http_two(&mut u);
    set(&mut u.fx.model.lock().unwrap());
    u.fx.start();
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    (u, r)
}

/// Review P272-C1: the owner clicks Stop while the last of the two
/// control-group reads runs. The reader has nothing more to send, and the
/// `http` fetch does not start: the run ends stopped after the change, its
/// lock quarantined. Before the fix the fetch was made.
#[tokio::test]
async fn p272_c1_a_stop_during_the_last_cgroup_read_starts_no_fetch() {
    let (u, r) = stopped_listener_run(|m| m.stop_on_cgroup_read = Some(2)).await;
    assert_stopped_quarantined(&u, &r);
    let m = u.fx.model.lock().unwrap();
    assert_eq!(m.user_cgroup_reads, vec![4242, 4243]);
    assert!(m.http_calls.is_empty(), "{:?}", m.http_calls);
}

/// Review P272-C1: the owner clicks Stop while an `ss` runs that then
/// fails (exit 1): the listener evidence is missing, and still no fetch
/// starts.
#[tokio::test]
async fn p272_c1_a_stop_during_a_failed_ss_starts_no_fetch() {
    let (u, r) = stopped_listener_run(|m| {
        m.stop_on_ss = true;
        m.user_ss_code = 1;
    })
    .await;
    assert_stopped_quarantined(&u, &r);
    let m = u.fx.model.lock().unwrap();
    assert_eq!(m.user_ss_reads, 1);
    assert!(m.user_cgroup_reads.is_empty(), "{:?}", m.user_cgroup_reads);
    assert!(m.http_calls.is_empty(), "{:?}", m.http_calls);
}

/// Review P272-C1: the owner clicks Stop while an `ss` runs that shows no
/// process on the port, so no control-group read follows; still no fetch
/// starts.
#[tokio::test]
async fn p272_c1_a_stop_during_ss_with_no_matching_pid_starts_no_fetch() {
    let (u, r) = stopped_listener_run(|m| {
        m.stop_on_ss = true;
        m.user_ss =
            "LISTEN 0 4096 127.0.0.1:9090 0.0.0.0:* users:((\"demo\",pid=4242,fd=3))\n".into();
    })
    .await;
    assert_stopped_quarantined(&u, &r);
    let m = u.fx.model.lock().unwrap();
    assert_eq!(m.user_ss_reads, 1);
    assert!(m.user_cgroup_reads.is_empty(), "{:?}", m.user_cgroup_reads);
    assert!(m.http_calls.is_empty(), "{:?}", m.http_calls);
}

// --- review P273-C1: no request of the account's version read after a Stop ---

/// What [`StackReads`]' fake host was asked, in order: `hash` (the read
/// helper's check), `list <path>` and `read <path>` (a helper request,
/// by its first operation), `stat` (a search request) and `version`
/// (the registered version program).
type StackCalls = Arc<Mutex<Vec<String>>>;

/// The account's version read through the product's reader stack
/// (`ud_adapters::checker::installed_now_admitted`, as `serve`'s reads
/// make it), on a fake host of its own: its staged read helper answers each
/// request with the read contract's own code (`ud_read::serve`) on the
/// test's files, or, for `stat`, from a synthetic root where
/// `/usr/bin/node` is a root-owned executable; `/usr/bin/node --version`
/// prints `v1.3.0`. The owner's Stop is stored during call `stop_at`
/// (from 1). Every other read is the fixture's.
struct StackReads {
    inner: Reads,
    sections: MachineSections,
    transport: FakeTransport,
    http: ud_adapters::checker_fetch::CheckerHttp,
    /// The installed fetch: a fixture, or (review P274-C1) the desk's own
    /// client.
    fetch: Box<dyn ud_adapters::fetch::HttpFetch>,
    endpoints: ud_adapters::upstream::Endpoints,
    env: FixedEnv,
}

/// The synthetic helper's hash (and the staged helper's).
const STACK_HELPER_SHA: &str = "abababababababababababababababababababababababababababababababab";

fn stack_staged() -> ud_adapters::helper::StagedHelper {
    ud_adapters::helper::StagedHelper {
        platform: ud_adapters::helper::Platform::LinuxX86_64,
        sha256: STACK_HELPER_SHA.into(),
        path: "/home/demo/.cache/update-desk/helper/abab/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
    }
}

fn stack_reads(u: &UserFx, calls: &StackCalls, stop_at: Option<usize>) -> StackReads {
    use ud_read::{Entry, Failure, Kind, Op, OpResult, Outcome, PROTOCOL, Request, Response, Time};
    let db = u.fx.f.dir.path().join("desk.db");
    let note = {
        let calls = calls.clone();
        move |what: String| {
            let mut c = calls.lock().unwrap();
            c.push(what);
            if stop_at == Some(c.len()) {
                store_stop(&db);
            }
        }
    };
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
    let stat = move |path: &str| match path {
        "" | "usr" | "usr/local" | "usr/local/bin" | "usr/bin" | "bin" => {
            OpResult::Ok(Outcome::Entry(entry(path, Kind::Dir)))
        }
        "usr/bin/node" => OpResult::Ok(Outcome::Entry(entry(path, Kind::File))),
        _ => OpResult::Err(Failure::NotFound),
    };
    let on_run = note.clone();
    let transport = FakeTransport::new(move |_, argv| {
        if argv == ["/usr/bin/node", "--version"] {
            on_run("version".into());
            return out(0, "v1.3.0\n");
        }
        assert_eq!(
            argv.first().map(String::as_str),
            Some("sha256sum"),
            "{argv:?}"
        );
        on_run("hash".into());
        out(0, &format!("{STACK_HELPER_SHA}  x\n"))
    })
    .with_input_handler(move |_, _, input| {
        let req: Request = serde_json::from_slice(input).unwrap();
        note(match req.ops.first() {
            Some(Op::Enumerate { path, .. }) => format!("list {path}"),
            Some(Op::Read { path, .. }) => format!("read {path}"),
            Some(Op::Stat { .. }) => "stat".into(),
            other => format!("{other:?}"),
        });
        let resp = if req.root == "/" {
            Response {
                protocol: PROTOCOL,
                refused: None,
                results: req
                    .ops
                    .iter()
                    .map(|op| match op {
                        Op::Stat { path } => stat(path),
                        _ => OpResult::Err(Failure::NotFound),
                    })
                    .collect(),
            }
        } else {
            ud_read::serve(&req)
        };
        out(0, &serde_json::to_string(&resp).unwrap())
    });
    StackReads {
        inner: Reads(u.fx.model.clone()),
        sections: u.fx.sections.clone(),
        transport,
        http: ud_adapters::checker_fetch::CheckerHttp::new().unwrap(),
        fetch: Box::new(ud_adapters::fetch::FixtureFetch::new()),
        endpoints: ud_adapters::upstream::Endpoints::default(),
        env: FixedEnv::standard(Some("/home/demo")),
    }
}

impl StackReads {
    /// The account's version read through `login`, its helper `staged`.
    async fn read_with(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        staged: Option<ud_adapters::helper::StagedHelper>,
    ) -> Result<Option<String>, String> {
        use ud_core::checker::InstalledOutcome;
        let redact = |s: &str| s.to_owned();
        let deps = ud_adapters::checker::CheckerDeps {
            transport: &self.transport,
            upstream: &self.http,
            installed_fetch: self.fetch.as_ref(),
            endpoints: &self.endpoints,
            env: &self.env,
            timeout: Duration::from_secs(5),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let target = ud_adapters::checker::CheckTarget {
            host: login,
            staged,
            logins: Vec::new(),
            account_staged: Vec::new(),
            account_context: true,
            account_machine: Default::default(),
        };
        let read = ud_adapters::checker::installed_now_admitted(
            &deps,
            &target,
            &self.sections,
            None,
            admit,
            None,
        )
        .await
        .ok_or("the read was stopped")?;
        match read.outcome {
            InstalledOutcome::Version { version } => Ok(Some(version)),
            InstalledOutcome::NotInstalled => Ok(None),
            InstalledOutcome::Failed { class } => Err(class),
        }
    }
}

#[async_trait::async_trait]
impl ItemReads for StackReads {
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        _binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        self.read_with(login, admit, Some(stack_staged())).await
    }
    async fn packages(&self) -> Result<BTreeMap<String, String>, String> {
        self.inner.packages().await
    }
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        self.inner.http_get(address, port, path).await
    }
}

/// `demo-tool`'s `.dist-info` in the venv `app` at `version`, the only one.
fn dist_info(app: &Path, version: &str) {
    mkdir(&app.join("lib/python3.12"), 0o755);
    let sp = app.join("lib/python3.12/site-packages");
    mkdir(&sp, 0o755);
    for e in std::fs::read_dir(&sp).unwrap() {
        std::fs::remove_dir_all(e.unwrap().path()).unwrap();
    }
    let d = sp.join(format!("demo_tool-{version}.dist-info"));
    mkdir(&d, 0o755);
    write(
        &d.join("METADATA"),
        &format!("Metadata-Version: 2.1\nName: demo-tool\nVersion: {version}\n\n"),
        0o644,
    );
}

/// The item as [`pip_fx`]'s, its venv holding `demo-tool` 1.2.0, which
/// Pi's update makes 1.3.0.
fn stack_pip_fx() -> UserFx {
    let u = pip_fx(&[]);
    dist_info(&u.app, "1.2.0");
    u
}

/// The item read by a registry reader (`node`, found at `/usr/bin/node`),
/// with no health unit (so nothing after the version read checks the
/// Stop in the sample: review P273-C1's distinction between a stopped
/// read and a failed one).
fn stack_registry_fx() -> UserFx {
    let mut u = user_fx();
    u.fx.sections.installed =
        InstalledReader::Template(ud_core::templates::Template::RegistryVersion {
            program: "node".into(),
            path: None,
        });
    u.fx.sections.health.unit = None;
    u.fx.sections.backup.stop_unit = false;
    u
}

/// Runs the item updated by Pi to 1.3.0 (its `VERSION`, and its venv's
/// `.dist-info` when it has one), the account's version read through
/// [`StackReads`], with one verification sample; the run and the reads'
/// calls.
async fn run_stack(u: &UserFx, stop_at: Option<usize>) -> (run::ItemRun, Vec<String>) {
    run_stack_with(u, stop_at, None).await
}

/// [`run_stack`], the reads' installed fetch `fetch` when given.
async fn run_stack_with(
    u: &UserFx,
    stop_at: Option<usize>,
    fetch: Option<Box<dyn ud_adapters::fetch::HttpFetch>>,
) -> (run::ItemRun, Vec<String>) {
    u.fx.start();
    let venv = u.app.join("lib/python3.12").exists();
    updating(u, move |app, _| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        if venv {
            dist_info(app, "1.3.0");
        }
    });
    let calls: StackCalls = Arc::new(Mutex::new(Vec::new()));
    let mut reads = stack_reads(u, &calls, stop_at);
    if let Some(f) = fetch {
        reads.fetch = f;
    }
    let transport = host(u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let helper = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 1,
        account_helper: Some(&helper),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = driver();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let calls = calls.lock().unwrap().clone();
    (r, calls)
}

/// [`StackReads`] with the helper the product's selection
/// ([`ud_exec::run::read_helper_for`]) picks from the fixture's store for
/// each read's binding. `hold` runs once, at the first read of the run
/// (after its identity check), before the selection.
struct BoundReads<'a> {
    stack: StackReads,
    store: &'a Store,
    card: HostSpec,
    hold: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
}

#[async_trait::async_trait]
impl ItemReads for BoundReads<'_> {
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        let hold = self.hold.lock().unwrap().take();
        if let Some(hold) = hold {
            hold();
        }
        let staged =
            ud_exec::run::read_helper_for(self.store, "demo-remote", &self.card, login, binding)?;
        self.stack.read_with(login, admit, staged).await
    }
    async fn packages(&self) -> Result<BTreeMap<String, String>, String> {
        self.stack.packages().await
    }
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        self.stack.http_get(address, port, path).await
    }
}

/// DESIGN 15.2.4: a run is held between its identity check and its first
/// version read while the host is re-imaged, keeping its SSH key. The
/// store refuses to record the new machine id while the run is open, so
/// the test writes it beneath the store, then stages the account's helper
/// on the new machine. The run holds to the machine its check accepted:
/// no request reaches the new machine's helper, the verification fails
/// with the refusal, and the restore is refused too, so the item ends
/// *failed, not restored* rather than *updated*.
#[tokio::test]
async fn a_run_reads_only_through_the_helper_bound_to_the_machine_it_checked() {
    const SECOND_ID: &str = "fedcba9876543210fedcba9876543210";
    let u = stack_pip_fx();
    let store = u.fx.store();
    let card = u.fx.remote.clone();
    let row = |dir: &str| ud_store::ReadHelper {
        host: "demo-remote".into(),
        platform: "linux-x86_64".into(),
        sha256: STACK_HELPER_SHA.into(),
        path: format!("/home/alice/.cache/update-desk/helper/{dir}/ud-read-helper"),
        hash_program: "sha256sum".into(),
        staged_at: t(1),
    };
    let stage = move |dir: &str| {
        let checked = store.account_binding(&remote_card()).unwrap();
        assert!(
            store
                .publish_staging(
                    &remote_card(),
                    &ud_store::StagePublication {
                        control: &row("control"),
                        accounts: &[("alice".to_owned(), Some(row(dir)))],
                        checked: &checked,
                    },
                )
                .unwrap()
        );
    };
    stage("first");
    assert_eq!(
        store.account_binding(&card).unwrap().machine.as_deref(),
        Some(OTHER_MACHINE)
    );
    u.fx.start();
    updating(&u, |app, _| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        dist_info(app, "1.3.0");
    });
    let calls: StackCalls = Arc::new(Mutex::new(Vec::new()));
    let model = u.fx.model.clone();
    let second = ud_core::identity::machine_id_sha256(SECOND_ID).unwrap();
    let db = u.fx.f.dir.path().join("desk.db");
    let reads = BoundReads {
        stack: stack_reads(&u, &calls, None),
        store,
        card: card.clone(),
        hold: Mutex::new(Some(Box::new(move || {
            model.lock().unwrap().machine_id = Some(SECOND_ID.into());
            let refused = store
                .record_host_machine("demo-remote", None, Some(&second), t(20))
                .unwrap_err();
            assert!(refused.to_string().contains("unresolved"), "{refused}");
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute(
                    "UPDATE host_machines SET machine_id_sha256 = ?1 WHERE host_id = 'demo-remote'",
                    [&second],
                )
                .unwrap();
            assert_eq!(
                store.current_machine_id("demo-remote").unwrap(),
                Some(second)
            );
            stage("second");
        }))),
    };
    let transport = host(&u);
    let signer = GateSigner {
        store,
        clock: u.fx.clock.clone(),
    };
    let helper = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 1,
        account_helper: Some(&helper),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &card,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = driver();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let through = |dir: &str| {
        reads
            .stack
            .transport
            .calls()
            .iter()
            .filter(|(_, argv)| argv.iter().any(|a| a.contains(&format!("/{dir}/"))))
            .count()
    };
    assert_eq!(through("second"), 0, "{:?}", reads.stack.transport.calls());
    assert!(reads.hold.lock().unwrap().is_none(), "the run never read");
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains(run::HELPER_UNBOUND), "{detail}");
    assert!(detail.contains(run::MACHINE_MOVED), "{detail}");
}

/// `pip_metadata`'s calls through the read helper, in order.
const PIP_CALLS: [&str; 6] = [
    "hash",
    "list lib",
    "hash",
    "list lib/python3.12/site-packages",
    "hash",
    "read lib/python3.12/site-packages/demo_tool-1.3.0.dist-info/METADATA",
];

/// Review P273-C1: without a Stop, the verification's version read of a
/// `pip_metadata` item sends its three requests through the read helper,
/// each after the helper's hash check, and the item is verified *updated*
/// (so the tests below observe the Stop, not a shorter read).
#[tokio::test]
async fn p273_c1_without_a_stop_the_metadata_read_sends_every_request() {
    let u = stack_pip_fx();
    let (r, calls) = run_stack(&u, None).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(calls, PIP_CALLS);
}

/// Review P273-C1: the owner clicks Stop while the verification lists the
/// venv's `lib/` for `pip_metadata`. Nothing more is sent (no hash check,
/// no `site-packages` listing, no `METADATA` read), and the run ends
/// stopped after the change: the host's state unknown, the lock
/// quarantined. Before the fix the read went on to the end.
#[tokio::test]
async fn p273_c1_a_stop_during_the_first_listing_sends_no_further_request() {
    let u = stack_pip_fx();
    let (r, calls) = run_stack(&u, Some(2)).await;
    assert_stopped_quarantined(&u, &r);
    assert_eq!(calls, PIP_CALLS[..2]);
}

/// Review P273-C1: the owner clicks Stop during the `site-packages`
/// listing: the `METADATA` read is not sent.
#[tokio::test]
async fn p273_c1_a_stop_between_the_listings_and_the_metadata_reads_no_metadata() {
    let u = stack_pip_fx();
    let (r, calls) = run_stack(&u, Some(4)).await;
    assert_stopped_quarantined(&u, &r);
    assert_eq!(calls, PIP_CALLS[..4]);
}

/// Review P273-C1: the owner clicks Stop during the read helper's hash
/// check: the request it checked for is not sent.
#[tokio::test]
async fn p273_c1_a_stop_during_the_helpers_hash_check_sends_no_request() {
    let u = stack_pip_fx();
    let (r, calls) = run_stack(&u, Some(3)).await;
    assert_stopped_quarantined(&u, &r);
    assert_eq!(calls, PIP_CALLS[..3]);
}

/// Review P273-C1: without a Stop, a registry reader's version read
/// searches its fixed path through the read helper, then runs the version
/// program once, last; the item is verified *updated*.
#[tokio::test]
async fn p273_c1_without_a_stop_the_registry_reader_runs_its_version_program() {
    let u = stack_registry_fx();
    let (r, calls) = run_stack(&u, None).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(calls.last().map(String::as_str), Some("version"));
    assert_eq!(calls.iter().filter(|c| *c == "version").count(), 1);
    assert!(
        calls.iter().filter(|c| *c == "stat").count() >= 2,
        "{calls:?}"
    );
}

/// Review P273-C1: the owner clicks Stop during the registry reader's
/// first search request. No further search request and no version
/// program are sent; the run ends stopped after the change, the host's
/// state unknown, the lock quarantined. And the Stop is the run's own
/// outcome, not a failed version read: no verification is recorded (with
/// one sample and nothing after the read to check the Stop, a refusal
/// taken as missing evidence would be recorded as the verification's
/// failure, and the run would go on toward a fix).
#[tokio::test]
async fn p273_c1_a_stop_during_the_program_search_runs_no_version_program() {
    let u = stack_registry_fx();
    let (r, calls) = run_stack(&u, Some(2)).await;
    assert_stopped_quarantined(&u, &r);
    assert_eq!(calls, ["hash", "stat"]);
    assert!(
        !u.fx.steps().iter().any(|(k, _)| k == "verify"),
        "{:?}",
        u.fx.steps()
    );
}

// --- review P274-C1: no redirect hop of the version fetch after a Stop ---

/// A loopback HTTP server for an `http_json_version` reader: `/v1`
/// redirects (302, same origin) to `/v2`, which answers
/// `{"version":"1.3.0"}`. With `stop`, the owner's Stop is stored in
/// `db` before the redirect is sent. The paths it was asked, in order.
async fn version_server(db: PathBuf, stop: bool) -> (String, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = listener.accept().await else {
                return;
            };
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&req).into_owned();
            let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
            seen.lock().unwrap().push(path.clone());
            let answer = if path == "/v1" {
                if stop {
                    store_stop(&db);
                }
                "HTTP/1.1 302 Found\r\nLocation: /v2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                let body = "{\"version\":\"1.3.0\"}";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = c.write_all(answer.as_bytes()).await;
            let _ = c.shutdown().await;
        }
    });
    (base, asked)
}

/// The item read by an `http_json_version` reader of [`version_server`]'s
/// `/v1` (pointer `/version`), with no health unit, so nothing after the
/// version read checks the Stop in the sample; and the paths the server
/// was asked.
async fn stack_http_fx(stop: bool) -> (UserFx, Arc<Mutex<Vec<String>>>) {
    let mut u = user_fx();
    let (base, asked) = version_server(u.fx.f.dir.path().join("desk.db"), stop).await;
    u.fx.sections.installed =
        InstalledReader::Template(ud_core::templates::Template::HttpJsonVersion {
            url: format!("{base}/v1"),
            pointer: "/version".into(),
        });
    u.fx.sections.health.unit = None;
    u.fx.sections.backup.stop_unit = false;
    (u, asked)
}

/// Review P274-C1: without a Stop, the version fetch through the desk's
/// own client follows the same-origin redirect and the item is verified
/// *updated* (so the test below observes the Stop, not a shorter fetch).
#[tokio::test]
async fn p274_c1_without_a_stop_the_version_fetch_follows_its_redirect() {
    let (u, asked) = stack_http_fx(false).await;
    let fetch = Box::new(ud_adapters::fetch::ReqwestFetch::new().unwrap());
    let (r, _) = run_stack_with(&u, None, Some(fetch)).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(asked.lock().unwrap().clone(), ["/v1", "/v2"]);
}

/// Review P274-C1: the owner's Stop is stored while the version fetch
/// waits for `/v1`'s answer, before the server sends its same-origin
/// redirect. No request reaches `/v2`: the hop is admitted first, and
/// refused. The run ends stopped after the change, the host's state
/// unknown, the lock quarantined, and no verification is recorded (the
/// refusal is the run's stopped outcome, not a failed read). Before the
/// fix the desk's client followed the redirect itself.
#[tokio::test]
async fn p274_c1_a_stop_before_a_redirect_sends_no_request_to_its_target() {
    let (u, asked) = stack_http_fx(true).await;
    let fetch = Box::new(ud_adapters::fetch::ReqwestFetch::new().unwrap());
    let (r, _) = run_stack_with(&u, None, Some(fetch)).await;
    assert_stopped_quarantined(&u, &r);
    assert_eq!(asked.lock().unwrap().clone(), ["/v1"]);
    assert!(
        !u.fx.steps().iter().any(|(k, _)| k == "verify"),
        "{:?}",
        u.fx.steps()
    );
}

fn refused_before_anything(u: &UserFx, r: &run::ItemRun) -> String {
    let (outcome, detail) = ended(r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{r:?}");
    assert!(detail.starts_with("not started"), "{detail}");
    assert!(u.asked.lock().unwrap().is_empty(), "{detail}");
    assert!(
        u.fx.model.lock().unwrap().host_commands.is_empty(),
        "{detail}"
    );
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    assert!(holds(&u.fx).is_empty(), "{detail}");
    detail.to_owned()
}

#[tokio::test]
async fn uid_collision_refused() {
    type Change = fn(&mut Model);
    let cases: [(&str, Change); 5] = [
        ("resolves to uid 0", |m| {
            m.passwd.insert("alice".into(), 0);
        }),
        ("shares uid 990 with the control account", |m| {
            m.passwd.insert("alice".into(), 990);
        }),
        ("shares uid 991 with Pi's account", |m| {
            m.passwd.insert("alice".into(), 991);
        }),
        ("shares uid 1001 with carol", |m| {
            m.passwd.insert("carol".into(), 1001);
        }),
        ("reported uid 1002", |m| m.reported_uid = Some(1002)),
    ];
    for (why, change) in cases {
        let u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        change(&mut u.fx.model.lock().unwrap());
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let detail = refused_before_anything(&u, &r);
        assert!(detail.contains("the account alice is refused"), "{detail}");
        assert!(detail.contains(why), "{why}: {detail}");
    }
}

#[tokio::test]
async fn an_account_method_runs_only_on_a_machine_known_to_be_another() {
    let own = ud_store::desk_machine_id().expect("the desk's machine id");
    let cases = [
        (
            Some(own.as_str()),
            Some("the host is the desk's own machine"),
        ),
        (
            None,
            Some("the desk cannot establish that the host is not its own machine"),
        ),
        (Some(OTHER_MACHINE), None),
    ];
    for (machine, refused) in cases {
        let u = user_fx_on(machine);
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let uid_read = transport.calls().iter().any(|(_, a)| a == &["id", "-u"]);
        match refused {
            Some(why) => {
                let detail = refused_before_anything(&u, &r);
                assert!(detail.contains(why), "{machine:?}: {detail}");
                assert!(!uid_read, "{:?}", transport.calls());
            }
            None => {
                assert_ne!(ended(&r).0, ud_exec::prestart::NOT_STARTED, "{r:?}");
                assert!(uid_read, "{:?}", transport.calls());
            }
        }
    }
}

/// Astra P349 (PLAN Task 33 Batch 6): a machine re-imaged with its SSH key
/// kept still answers with the key the desk trusts, and the desk's recorded
/// machine id says *different*. The id is read again at the account action:
/// the desk's own id, an unreadable one, or one other than the recorded id
/// refuses the item before its uid is read; the recorded id lets it run.
#[tokio::test]
async fn a_reimaged_machine_that_kept_its_key_runs_no_account_action() {
    let own = std::fs::read_to_string("/etc/machine-id").expect("the desk's machine id");
    let cases = [
        (
            Some(own.trim().to_owned()),
            Some("the host answers with the desk's own machine id"),
        ),
        (
            None,
            Some("could not be read again before the account action"),
        ),
        (
            Some("fedcba9876543210fedcba9876543210".to_owned()),
            Some("no longer the one the desk recorded"),
        ),
        (Some(OTHER_MACHINE_ID.to_owned()), None),
    ];
    for (answers, refused) in cases {
        let u = user_fx();
        u.fx.model.lock().unwrap().machine_id = answers.clone();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let calls = transport.calls();
        let uid_read = calls.iter().any(|(_, a)| a == &["id", "-u"]);
        assert!(
            calls.iter().any(|(_, a)| a == &["cat", "/etc/machine-id"]),
            "{calls:?}"
        );
        match refused {
            Some(why) => {
                let detail = refused_before_anything(&u, &r);
                assert!(detail.contains(why), "{answers:?}: {detail}");
                assert!(!uid_read, "{calls:?}");
            }
            None => {
                assert_ne!(ended(&r).0, ud_exec::prestart::NOT_STARTED, "{r:?}");
                assert!(uid_read, "{calls:?}");
            }
        }
    }
}

/// The batch's entries for item `i2` of click `pb-1`, taken up through the
/// normal entry point (`run_batch`, its pre-start check first) over
/// `transport`.
async fn batch_user(u: &UserFx, transport: &FakeTransport) -> Vec<(String, BatchEntry)> {
    batch_user_with(u, transport, &Reads(u.fx.model.clone())).await
}

/// The fixture's reads, each read a request that asks its admission
/// first: refused, it reads nothing. With a store's file, the host's
/// machine id stops being current while the admitted request is pending.
struct AdmittedReads(Reads, Option<PathBuf>);

#[async_trait::async_trait]
impl ItemReads for AdmittedReads {
    async fn installed(
        &self,
        login: &HostSpec,
        admit: &ud_exec::run::Admit<'_>,
        binding: ud_exec::run::ReadBinding<'_>,
    ) -> Result<Option<String>, String> {
        if !admit() {
            return Err(ud_adapters::admission::NOT_ADMITTED.into());
        }
        if let Some(db) = &self.1 {
            machine_not_current(db);
        }
        self.0.installed(login, admit, binding).await
    }
    async fn packages(&self) -> Result<BTreeMap<String, String>, String> {
        self.0.packages().await
    }
    async fn http_get(&self, address: &str, port: u16, path: &str) -> Result<HttpAnswer, String> {
        self.0.http_get(address, port, path).await
    }
}

/// [`batch_user`] with the item's reads `reads`.
async fn batch_user_with(
    u: &UserFx,
    transport: &FakeTransport,
    reads: &dyn ItemReads,
) -> Vec<(String, BatchEntry)> {
    u.fx.store()
        .insert_click_snapshot(&ud_core::click::ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-pb-1".into(),
            created_at: t(10),
            items: u.fx.items.clone(),
        })
        .unwrap();
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let helper = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&helper),
    };
    let pre = PreStartDeps {
        store: u.fx.store(),
        transport,
        env: &u.fx.env,
        clock: &*u.fx.clock,
        call_timeout: Duration::from_secs(5),
        budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
    };
    let locks = ItemLocks {
        host: "demo-remote".into(),
        account: "alice".into(),
        resources: Vec::new(),
    };
    let items = [BatchItem {
        plan: ItemPlan {
            batch_id: "pb-1",
            item: &u.fx.items[1],
            host: &u.fx.remote,
            systemd: true,
            sections: &u.fx.sections,
            account: &u.fx.account,
            capability: &u.fx.cap,
            account_homes: Some(&u.fx.homes),
            reads,
        },
        locks: &locks,
        scheme: Scheme::Debian,
        probe: None,
    }];
    let mut driver = driver();
    run::run_batch(&d, &pre, &items, &mut driver).await.unwrap()
}

/// The pre-start check of an account's item sends
/// nothing through the account's login before the host's machine is
/// checked through the control login. An item already at its target on
/// the account's own evidence (a `registry_version` reader), on a host
/// whose machine is the desk's own, unknown, answers with the desk's id,
/// cannot be read, or answers with another id than the recorded one, ends
/// *not started*, with no request as the account and no *already up to
/// date*. On the recorded machine it ends *already up to date*, the
/// control login's read of the machine id first.
#[tokio::test]
async fn a_prestart_sends_nothing_as_the_account_before_the_machine_is_checked() {
    let own = std::fs::read_to_string("/etc/machine-id").expect("the desk's machine id");
    let own_sha = ud_store::desk_machine_id().expect("the desk's machine id");
    let cases: [(Option<&str>, Option<String>, Option<&str>); 6] = [
        (
            Some(own_sha.as_str()),
            Some(OTHER_MACHINE_ID.to_owned()),
            Some("the host is the desk's own machine"),
        ),
        (
            None,
            Some(OTHER_MACHINE_ID.to_owned()),
            Some("the desk cannot establish that the host is not its own machine"),
        ),
        (
            Some(OTHER_MACHINE),
            Some(own.trim().to_owned()),
            Some("the host answers with the desk's own machine id"),
        ),
        (
            Some(OTHER_MACHINE),
            None,
            Some("could not be read again before the account action"),
        ),
        (
            Some(OTHER_MACHINE),
            Some("fedcba9876543210fedcba9876543210".to_owned()),
            Some("no longer the one the desk recorded"),
        ),
        (Some(OTHER_MACHINE), Some(OTHER_MACHINE_ID.to_owned()), None),
    ];
    for (recorded, answers, refused) in cases {
        let mut u = user_fx_on(recorded);
        u.fx.sections.installed =
            InstalledReader::Template(ud_core::templates::Template::RegistryVersion {
                program: "demo".into(),
                path: None,
            });
        {
            let mut m = u.fx.model.lock().unwrap();
            m.machine_id = answers.clone();
            m.installed = Some("1.3.0".into());
        }
        let transport = host(&u);
        let out = batch_user(&u, &transport).await;
        let model = u.fx.model.lock().unwrap();
        let as_alice: Vec<&Vec<String>> = model
            .sent_as
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        let read_as_alice = model
            .installed_logins
            .iter()
            .filter(|l| matches!(&l.transport, ud_core::hosts::Transport::Ssh { user, .. } if user == "alice"))
            .count();
        let [(_, entry)] = out.as_slice() else {
            panic!("{out:?}")
        };
        let BatchEntry::NotStarted {
            outcome, detail, ..
        } = entry
        else {
            panic!("{recorded:?} {answers:?}: {entry:?}")
        };
        match refused {
            Some(why) => {
                assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
                assert!(detail.contains(why), "{answers:?}: {detail}");
                assert!(as_alice.is_empty(), "{answers:?}: {as_alice:?}");
                assert_eq!(read_as_alice, 0, "{answers:?}");
            }
            None => {
                assert_eq!(outcome, ud_exec::prestart::ALREADY_UP_TO_DATE, "{detail}");
                assert_eq!(read_as_alice, 1);
                let first_alice = model
                    .sent_as
                    .iter()
                    .position(|(user, _)| user == "alice")
                    .expect("the account's login was used");
                let control_read = model
                    .sent_as
                    .iter()
                    .position(|(user, argv)| {
                        user == "update-desk" && argv == &["cat", "/etc/machine-id"]
                    })
                    .expect("the control login read the machine id");
                assert!(control_read < first_alice, "{:?}", model.sent_as);
            }
        }
        assert!(holds(&u.fx).is_empty(), "{detail}");
    }
    // The binding the check accepted is lost while the control login's read
    // of the machine id is pending, while the account's login says which
    // account it is, or while the installed read's last request is pending:
    // nothing more is sent or read through the account's login, no answer
    // read meanwhile is used, and the item ends *not started*, never
    // *already up to date*.
    for leg in ["machine read", "login check", "installed read"] {
        let mut u = user_fx_on(Some(OTHER_MACHINE));
        u.fx.sections.installed =
            InstalledReader::Template(ud_core::templates::Template::RegistryVersion {
                program: "demo".into(),
                path: None,
            });
        {
            let mut m = u.fx.model.lock().unwrap();
            m.machine_id = Some(OTHER_MACHINE_ID.to_owned());
            m.installed = Some("1.3.0".into());
            m.store_path = Some(u.fx.f.dir.path().join("desk.db"));
            m.invalidate_on = match leg {
                "machine read" => Some(("update-desk".into(), "/etc/machine-id".into())),
                "login check" => Some(("alice".into(), "-un".into())),
                _ => None,
            };
        }
        let transport = host(&u);
        let db = u.fx.f.dir.path().join("desk.db");
        let reads = AdmittedReads(
            Reads(u.fx.model.clone()),
            (leg == "installed read").then_some(db),
        );
        let out = batch_user_with(&u, &transport, &reads).await;
        let model = u.fx.model.lock().unwrap();
        if leg == "installed read" {
            assert_eq!(model.installed_logins.len(), 1, "{leg}");
        } else {
            let from = model.invalidated_at.expect("the binding was lost") + 1;
            let later: Vec<&Vec<String>> = model.sent_as[from..]
                .iter()
                .filter(|(user, _)| user == "alice")
                .map(|(_, argv)| argv)
                .collect();
            assert!(later.is_empty(), "{leg}: {later:?}");
            assert!(model.installed_logins.is_empty(), "{leg}");
        }
        let [(_, entry)] = out.as_slice() else {
            panic!("{out:?}")
        };
        let BatchEntry::NotStarted {
            outcome, detail, ..
        } = entry
        else {
            panic!("{leg}: {entry:?}")
        };
        assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{leg}: {detail}");
        assert!(
            (detail.contains("nothing") || detail.contains("not used"))
                && detail.contains(run::MACHINE_MOVED),
            "{leg}: {detail}"
        );
        if leg == "machine read" {
            assert!(
                !model.sent_as.iter().any(|(user, _)| user == "alice"),
                "{:?}",
                model.sent_as
            );
        }
        assert!(holds(&u.fx).is_empty(), "{leg}: {detail}");
    }
}

async fn recover_user(u: &UserFx, transport: &FakeTransport, recovery: i64) -> run::ItemRun {
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let helper = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&helper),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    run::recover_item(&d, &plan, RUN, recovery).await.unwrap()
}

#[tokio::test]
async fn an_account_restore_runs_only_on_a_machine_known_to_be_another() {
    let own = ud_store::desk_machine_id().expect("the desk's machine id");
    for (machine, why) in [
        (Some(own), "the host is the desk's own machine"),
        (
            None,
            "the desk cannot establish that the host is not its own machine",
        ),
    ] {
        let mut u = user_fx();
        npm_card(&mut u);
        npm_item(&mut u);
        u.fx.start();
        failing_update(&u);
        u.faults.lock().unwrap().tamper_after_restored =
            Some((u.app.join("VERSION"), "1.3.0".into()));
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
        let h =
            u.fx.store()
                .active_holds()
                .unwrap()
                .into_iter()
                .find(|h| h.state == "quarantined")
                .unwrap();
        let taken =
            u.fx.store()
                .take_over(
                    h.hold_id,
                    h.quarantine_gen.unwrap(),
                    ud_store::RecoveryKind::Restore,
                    u.fx.clock.now_utc(),
                )
                .unwrap();
        assert!(
            matches!(&taken, ud_store::TakenOver::Restore { recovery: 1, .. }),
            "{taken:?}"
        );
        rusqlite::Connection::open(u.fx.f.dir.path().join("desk.db"))
            .unwrap()
            .execute(
                "UPDATE host_machines SET machine_id_sha256 = ?1 WHERE host_id = 'demo-remote'",
                [machine.as_deref()],
            )
            .unwrap();
        let sent = transport.calls().len();
        let asked = u.asked.lock().unwrap().len();
        let r = recover_user(&u, &transport, 1).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
        assert!(detail.contains(why), "{detail}");
        assert!(detail.contains("no Restore request was sent"), "{detail}");
        assert_eq!(transport.calls().len(), sent, "{:?}", transport.calls());
        assert_eq!(u.asked.lock().unwrap().len(), asked);
    }
}

/// Records run `RUN`'s covered set again beneath the store, as `detail`
/// (an SQL expression over the latest one's `detail_json`): a backup record
/// as an earlier build kept it. The store's own rule that only a running
/// run's record is written is dropped from this test's database for it.
fn legacy_covered(db: &Path, detail: &str) {
    let c = rusqlite::Connection::open(db).unwrap();
    c.execute("DROP TRIGGER IF EXISTS run_steps_while_running", [])
        .unwrap();
    c.execute(
        &format!(
            "INSERT INTO run_steps(run_id, seq, kind, detail_json, at)
             SELECT run_id, (SELECT max(seq) + 1 FROM run_steps WHERE run_id = ?1), kind,
                 {detail}, at
             FROM run_steps WHERE run_id = ?1 AND kind = 'covered' ORDER BY seq DESC LIMIT 1"
        ),
        [RUN],
    )
    .unwrap();
}

/// An account's backup kept on the desk records
/// the machine the run accepted when it took it, and is put back only
/// there. The owner's Restore of a backup taken from another machine than
/// the host's current one, or of one whose record names none (an earlier
/// build's), is neither offered nor accepted, and a recovery already
/// reopened sends nothing through the account's login and ends with the
/// reason. The same machine is restored.
#[tokio::test]
async fn an_account_backup_is_restored_only_on_the_machine_it_was_taken_from() {
    const SECOND_ID: &str = "fedcba9876543210fedcba9876543210";
    for case in ["same", "other", "legacy"] {
        let u = command_fx(true);
        u.fx.model.lock().unwrap().command_exit = 3;
        updating(&u, |_, _| {});
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
        u.fx.store()
            .withdraw_approval(
                "demo-tool",
                ud_core::approval::Kind::Command,
                u.fx.clock.now_utc(),
            )
            .unwrap();
        let covered: serde_json::Value =
            serde_json::from_str(&u.fx.store().run_covered(RUN).unwrap().unwrap()).unwrap();
        assert_eq!(covered["source_machine"], json!(OTHER_MACHINE), "{covered}");
        let db = u.fx.f.dir.path().join("desk.db");
        let change = |case: &str| match case {
            "other" => {
                let second = ud_core::identity::machine_id_sha256(SECOND_ID).unwrap();
                rusqlite::Connection::open(&db)
                    .unwrap()
                    .execute(
                        "UPDATE host_machines SET machine_id_sha256 = ?1 WHERE host_id = 'demo-remote'",
                        [&second],
                    )
                    .unwrap();
                u.fx.model.lock().unwrap().machine_id = Some(SECOND_ID.into());
            }
            "legacy" => {
                legacy_covered(&db, "json_remove(detail_json, '$.source_machine')");
            }
            _ => {}
        };
        let why = match case {
            "other" => Some(ud_store::BACKUP_OTHER_SOURCE),
            "legacy" => Some(ud_store::BACKUP_NO_SOURCE),
            _ => None,
        };
        let h =
            u.fx.store()
                .active_holds()
                .unwrap()
                .into_iter()
                .find(|h| h.state == "quarantined")
                .unwrap();
        change(case);
        assert_eq!(
            u.fx.store().restore_refusal(RUN).unwrap().as_deref(),
            why,
            "{case}"
        );
        let refused = u.fx.store().take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            u.fx.clock.now_utc(),
        );
        match why {
            Some(why) => assert!(
                matches!(&refused, Err(ud_store::LiftError::NotRecoverable(w)) if w == why),
                "{case}: {refused:?}"
            ),
            None => assert!(
                matches!(
                    &refused,
                    Ok(ud_store::TakenOver::Restore { recovery: 1, .. })
                ),
                "{refused:?}"
            ),
        }
        if why.is_some() {
            if case == "other" {
                rusqlite::Connection::open(&db)
                    .unwrap()
                    .execute(
                        "UPDATE host_machines SET machine_id_sha256 = ?1 WHERE host_id = 'demo-remote'",
                        [OTHER_MACHINE],
                    )
                    .unwrap();
            } else {
                legacy_covered(
                    &db,
                    &format!("json_set(detail_json, '$.source_machine', '{OTHER_MACHINE}')"),
                );
            }
            u.fx.model.lock().unwrap().machine_id = Some(OTHER_MACHINE_ID.into());
            assert_eq!(u.fx.store().restore_refusal(RUN).unwrap(), None, "{case}");
            u.fx.store()
                .take_over(
                    h.hold_id,
                    h.quarantine_gen.unwrap(),
                    ud_store::RecoveryKind::Restore,
                    u.fx.clock.now_utc(),
                )
                .unwrap();
            change(case);
        }
        let alice = |u: &UserFx| {
            u.fx.model
                .lock()
                .unwrap()
                .sent_as
                .iter()
                .filter(|(user, _)| user == "alice")
                .count()
        };
        let (sent, asked) = (alice(&u), u.asked.lock().unwrap().len());
        let r = recover_user(&u, &transport, 1).await;
        let (outcome, detail) = ended(&r);
        match why {
            Some(why) => {
                assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
                assert!(detail.contains(why), "{case}: {detail}");
                assert_eq!(alice(&u), sent, "{case}");
                assert_eq!(u.asked.lock().unwrap().len(), asked, "{case}");
            }
            None => {
                assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
                assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
                let again: serde_json::Value =
                    serde_json::from_str(&u.fx.store().run_covered(RUN).unwrap().unwrap()).unwrap();
                assert_eq!(again["source_machine"], json!(OTHER_MACHINE), "{again}");
            }
        }
    }
}

#[tokio::test]
async fn an_account_restore_of_an_unbuilt_kind_is_neither_shown_nor_accepted() {
    let u = user_fx();
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().tamper_after_restored = Some((u.app.join("VERSION"), "1.3.0".into()));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let shown = u.fx.store().restore_refusal(&r.run_id).unwrap();
    assert!(
        shown
            .as_deref()
            .is_some_and(|w| w.contains("Restore of an account's apt item is not built")),
        "{shown:?}"
    );
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    let taken = u.fx.store().take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        u.fx.clock.now_utc(),
    );
    assert!(
        matches!(&taken, Err(ud_store::LiftError::NotRecoverable(w)) if w.contains("not built")),
        "{taken:?}"
    );
    assert_eq!(
        holds(&u.fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

fn npm_item(u: &mut UserFx) -> ud_core::npm_origin::NpmOrigin {
    let prefix = s(&u.root);
    let package = u.root.join("lib/node_modules/demo-tool");
    for dir in ["lib", "lib/node_modules", "lib/node_modules/demo-tool"] {
        mkdir(&u.root.join(dir), 0o755);
    }
    write(
        &package.join("package.json"),
        r#"{"name":"demo-tool","version":"1.2.0"}"#,
        0o644,
    );
    u.fx.sections.update = Update::Npm {
        package: "demo-tool".into(),
        prefix: prefix.clone(),
    };
    if u.fx
        .store()
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .record("demo-tool")
        .is_none()
    {
        npm_card(u);
    }
    let store = u.fx.store();
    let record = store.current_catalog().unwrap().unwrap().1;
    let record = record.record("demo-tool").unwrap();
    let approval = store
        .approve_on_card(
            &ud_core::approval::Binding {
                record_id: "demo-tool".into(),
                card_sha256: ud_core::click::card_sha256(record),
                host_id: "demo-remote".into(),
                enrolment_rev: store.host_enrolment("demo-remote").unwrap().unwrap().rev,
                account: "alice".into(),
            },
            &ud_core::approval::Inputs::Origin {
                package: "demo-tool".into(),
                prefix: prefix.clone(),
                registry: "http://registry.example/".into(),
            },
            t(1),
        )
        .unwrap();
    let origin = ud_core::npm_origin::NpmOrigin {
        package: "demo-tool".into(),
        registry: "http://registry.example/".into(),
        approval: Some(approval.frozen()),
    };
    u.fx.items[1].npm_origin = Some(origin.clone());
    origin
}

/// DESIGN 15.2.3 (PLAN Task 33 Batch 6): the executor checks the approval
/// the click froze before anything runs. Withdrawn after the click, it ends
/// the item *changed since the click*, with nothing run or kept.
#[tokio::test]
async fn a_withdrawn_origin_approval_stops_the_run() {
    let mut u = user_fx();
    npm_item(&mut u);
    u.fx.start();
    assert!(
        u.fx.store()
            .withdraw_approval("demo-tool", ud_core::approval::Kind::Origin, t(2))
            .unwrap()
    );
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{detail}");
    assert!(
        detail.contains("the owner withdrew the approval"),
        "{detail}"
    );
    assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
    assert!(u.asked.lock().unwrap().is_empty());
    assert!(kept(&u).is_none());
}

#[tokio::test]
async fn npm_registry_change_stops() {
    for changed in [true, false] {
        let mut u = user_fx();
        npm_item(&mut u);
        u.fx.start();
        if changed {
            u.fx.model.lock().unwrap().npm_registry = "http://elsewhere.example\n".into();
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        if changed {
            assert_eq!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{r:?}");
            assert!(
                detail.contains("origin changed since the click"),
                "{detail}"
            );
            assert!(detail.contains("nothing was run"), "{detail}");
            assert!(u.asked.lock().unwrap().is_empty(), "{detail}");
            assert!(
                u.fx.model.lock().unwrap().host_commands.is_empty(),
                "{detail}"
            );
            assert!(holds(&u.fx).is_empty(), "{detail}");
        } else {
            assert_ne!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{r:?}");
        }
    }
}

/// Every request through the account's login after the run's identity
/// check carries the identity it accepted. A probe that leaves the host's
/// recorded machine id no longer current after that check refuses the
/// item at the account's next request, and an answer that returns after
/// the loss is not used: during the identity check's last read (the first
/// origin read is refused), during the first origin read, during the read
/// of the installed manifest (the candidate's document after it), during
/// the helper's release check (its exec probe and the backup), or during
/// the backup's answer. Nothing more is sent through the account's login,
/// and nothing is installed.
#[tokio::test]
async fn an_account_operation_after_a_lost_machine_binding_sends_nothing() {
    for case in ["identity", "origin", "manifest", "release", "backup"] {
        let mut u = user_fx();
        npm_item(&mut u);
        u.fx.sections.backup.stop_unit = case != "backup";
        u.fx.start();
        {
            let mut m = u.fx.model.lock().unwrap();
            m.store_path = Some(u.fx.f.dir.path().join("desk.db"));
            m.invalidate_on = match case {
                "identity" => Some(("update-desk".into(), "passwd".into())),
                "origin" => Some(("alice".into(), ud_adapters::checker::NPM_CONFIG_GET.into())),
                "manifest" => Some((
                    "alice".into(),
                    format!("{}/lib/node_modules/demo-tool/package.json", s(&u.root)),
                )),
                "release" => Some(("alice".into(), HELPER_PATH.into())),
                _ => None,
            };
        }
        u.faults.lock().unwrap().invalidate_after = (case == "backup").then_some("backup");
        let transport = host(&u);
        let reads = Reads(u.fx.model.clone());
        let signer = GateSigner {
            store: u.fx.store(),
            clock: u.fx.clock.clone(),
        };
        let h = helper();
        let d = RunDeps {
            cmd: u.fx.cmd(&transport),
            signer: &signer,
            verify_poll: Duration::from_millis(1),
            verify_rounds: 2,
            account_helper: Some(&h),
        };
        let plan = ItemPlan {
            batch_id: "pb-1",
            item: &u.fx.items[1],
            host: &u.fx.remote,
            systemd: true,
            sections: &u.fx.sections,
            account: &u.fx.account,
            capability: &u.fx.cap,
            account_homes: Some(&u.fx.homes),
            reads: &reads,
        };
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
        let (outcome, detail) = ended(&r);
        let m = u.fx.model.lock().unwrap();
        let from = if case == "backup" {
            u.faults.lock().unwrap().invalidated_after
        } else {
            m.invalidated_at.map(|i| i + 1)
        }
        .expect("the binding was lost during the run");
        let later: Vec<&Vec<String>> = m.sent_as[from..]
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        assert!(later.is_empty(), "{case}: {later:?}");
        assert!(m.host_commands.is_empty(), "{:?}", m.host_commands);
        assert!(
            (detail.contains(commands::NEXT_REQUEST_WITHHELD) || detail.contains("not used"))
                && detail.contains(run::MACHINE_MOVED),
            "{case}: {detail}"
        );
        let asked = u.asked.lock().unwrap().clone();
        match case {
            "identity" | "origin" => {
                assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
                assert!(detail.contains("npm origin"), "{detail}");
            }
            _ => assert_eq!(outcome, run::BACKUP_FAILED, "{case}: {detail}"),
        }
        if case == "backup" {
            assert_eq!(asked, ["backup"]);
        } else {
            assert!(asked.is_empty(), "{case}: {asked:?}");
        }
        if case == "release" {
            assert_eq!(u.faults.lock().unwrap().probes, 0);
        }
        if case == "identity" {
            assert!(
                !m.sent_as.iter().any(|(user, argv)| user == "alice"
                    && argv
                        .iter()
                        .any(|a| a == ud_adapters::checker::NPM_CONFIG_GET)),
                "{:?}",
                m.sent_as
            );
        }
        assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    }
}

/// A restore is held to the run's binding between its requests. Lost once
/// the helper has staged the copies, no rename and no discard follows (the
/// copies stay recorded for the owner), nothing more goes through the
/// account's login, and the item is not restored. Lost during the first of
/// two discards once the restore was confirmed, the first's answer is not
/// used, the second discard is never sent, and both stay recorded.
#[tokio::test]
async fn a_restore_sends_nothing_through_the_account_once_its_binding_is_lost() {
    for leg in ["stage", "discard"] {
        let mut u = user_fx();
        u.fx.start();
        let data = u.root.join("data");
        mkdir(&data, 0o755);
        write(&data.join("state.txt"), "kept", 0o644);
        u.fx.sections.backup.paths = vec![s(&data)];
        updating(&u, |app, m| {
            write(&app.join("VERSION"), "1.3.0", 0o644);
            write(
                &app.parent().unwrap().join("data/state.txt"),
                "changed",
                0o644,
            );
            m.user_unit = ("activating".into(), "auto-restart".into());
        });
        u.faults.lock().unwrap().invalidate_after = Some(leg);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        let from = u
            .faults
            .lock()
            .unwrap()
            .invalidated_after
            .expect("the binding was lost during the restore");
        let m = u.fx.model.lock().unwrap();
        let later: Vec<&Vec<String>> = m.sent_as[from..]
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        assert!(later.is_empty(), "{leg}: {later:?}");
        assert!(
            (detail.contains(commands::NEXT_REQUEST_WITHHELD) || detail.contains("not used"))
                && detail.contains(run::MACHINE_MOVED),
            "{leg}: {detail}"
        );
        let asked = u.asked.lock().unwrap().clone();
        let at = asked.iter().position(|a| a == leg).expect("asked");
        let rec = record(&u);
        assert!(rec.pending.is_none(), "{leg}: {rec:?}");
        if leg == "stage" {
            assert!(
                !asked[at..]
                    .iter()
                    .any(|a| a.starts_with("rename") || a == "discard"),
                "{asked:?}"
            );
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
            assert_eq!(rec.siblings.len(), 2, "both copies recorded: {rec:?}");
            assert_eq!(read_version(&u.app).as_deref(), Some("1.3.0"));
        } else {
            assert_eq!(
                asked.iter().filter(|a| *a == "discard").count(),
                1,
                "{asked:?}"
            );
            assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
            assert!(detail.contains("Cleanup was not confirmed"), "{detail}");
            assert!(!detail.contains("still on the host"), "{detail}");
            assert_eq!(
                rec.siblings.len(),
                2,
                "both set aside still recorded, the first discard's answer unused: {rec:?}"
            );
            assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
        }
    }
}

/// The binding is lost while the verification's last request through the
/// account's login is pending: the user unit's state, or the approved
/// `command` check of an item with no unit. Its answer is not used, the
/// verification does not pass, and the item is not *updated*.
#[tokio::test]
async fn a_verification_read_that_returns_after_a_lost_binding_is_not_used() {
    for leg in ["unit state", "command check"] {
        let mut u = user_fx();
        if leg == "command check" {
            npm_card_with(
                &mut u,
                json!({ "command": { "argv": ["/srv/demo/check"] } }),
            );
            npm_item(&mut u);
            u.fx.sections.health.command = Some(ud_core::machine::CommandCheck {
                argv: vec!["/srv/demo/check".into()],
            });
            u.fx.sections.health.unit = None;
            u.fx.sections.backup.stop_unit = false;
            let approval = approve_command(&u);
            u.fx.items[1].command_approval = Some(approval.frozen());
        }
        u.fx.start();
        let arg = match leg {
            "unit state" => "--property=ActiveState,SubState",
            _ => "-k",
        };
        u.fx.model.lock().unwrap().store_path = Some(u.fx.f.dir.path().join("desk.db"));
        updating(&u, move |app, m| {
            write(&app.join("VERSION"), "1.3.0", 0o644);
            m.invalidate_on = Some(("alice".into(), arg.into()));
        });
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert!(
            u.fx.model.lock().unwrap().invalidated_at.is_some(),
            "{leg}: the binding was lost"
        );
        assert_ne!(outcome, run::UPDATED, "{leg}: {detail}");
        assert!(detail.contains(run::MACHINE_MOVED), "{leg}: {detail}");
    }
}

/// A scoped package's registry read falls back to the account's default
/// registry with a second request. That request is held to the run's
/// binding as the first is: lost while the first is pending, the second is
/// never sent, the read fails, and the loss is kept.
#[tokio::test]
async fn the_npm_registry_fallback_is_held_to_the_runs_binding() {
    for lost in [false, true] {
        let u = user_fx();
        u.fx.start();
        let db = u.fx.f.dir.path().join("desk.db");
        let sent = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = sent.clone();
        let t = FakeTransport::new(move |_, argv| {
            let key = argv.last().cloned().unwrap_or_default();
            seen.lock().unwrap().push(key.clone());
            if key.starts_with('@') {
                if lost {
                    machine_not_current(&db);
                }
                return out(0, "undefined\n");
            }
            out(0, "https://registry.example/\n")
        });
        let tx = ud_exec::held::HeldTransport::new(
            &t,
            u.fx.store(),
            "pb-1",
            &u.fx.items[1],
            &u.fx.remote,
            Some("alice"),
        );
        tx.decided(OTHER_MACHINE);
        let login = u.fx.remote.login_as("alice").unwrap();
        let r = ud_adapters::checker::npm_registry_read(
            &tx,
            &u.fx.env,
            Duration::from_secs(5),
            &login,
            "@demo/tool",
            "/srv/demo",
        )
        .await;
        let sent = sent.lock().unwrap().clone();
        if lost {
            assert_eq!(sent, ["@demo:registry"]);
            let why = r.unwrap_err();
            assert!(why.contains(run::MACHINE_MOVED), "{why}");
            assert_eq!(tx.lost(), Some(run::MACHINE_MOVED));
        } else {
            assert_eq!(sent, ["@demo:registry", "registry"]);
            assert_eq!(r.unwrap().as_deref(), Some("https://registry.example/"));
            assert_eq!(tx.lost(), None);
        }
    }
}

/// The machine id another machine than the fixture's reads as.
const ANOTHER_MACHINE_ID: &str = "fedcba9876543210fedcba9876543210";

/// Once the install command is admitted, its follower is held to the
/// identity the run accepted. A machine binding lost when the command is
/// launched or at its first poll, or moved to another machine when it is
/// launched, sends nothing more through the account's login, a stop
/// included: the run is uncertain, never *updated*. With the binding kept,
/// the command is polled as the account and the item is updated.
#[tokio::test]
async fn an_account_command_is_followed_only_while_the_runs_identity_holds() {
    let poll = commands::poll_unit_script();
    for case in ["kept", "lost at launch", "lost at poll", "moved at launch"] {
        let mut u = user_fx();
        npm_item(&mut u);
        let modules = u.root.join("lib/node_modules");
        write(
            &modules.join("demo-tool/package.json"),
            r#"{"name":"demo-tool","version":"1.2.0","bin":"cli.js"}"#,
            0o644,
        );
        mkdir(&u.root.join("bin"), 0o755);
        symlink(
            "../lib/node_modules/demo-tool/cli.js",
            u.root.join("bin/demo-tool"),
        )
        .unwrap();
        u.fx.start();
        let db = u.fx.f.dir.path().join("desk.db");
        let app = u.app.clone();
        let moved = case == "moved at launch";
        let another = ud_core::identity::machine_id_sha256(ANOTHER_MACHINE_ID).unwrap();
        {
            let mut m = u.fx.model.lock().unwrap();
            m.store_path = Some(db.clone());
            m.invalidate_on = match case {
                "lost at launch" => Some(("alice".into(), LAUNCH_UNIT.into())),
                "lost at poll" => Some(("alice".into(), poll.clone())),
                _ => None,
            };
            let db = db.clone();
            m.on_host = Box::new(move |m, cmd| {
                if cmd.contains(" npm install ") {
                    write(&app.join("VERSION"), "1.3.0", 0o644);
                    m.installed = Some("1.3.0".into());
                    if moved {
                        rusqlite::Connection::open(&db)
                            .unwrap()
                            .execute(
                                "UPDATE host_machines SET machine_id_sha256 = ?1
                                 WHERE host_id = 'demo-remote'",
                                [&another],
                            )
                            .unwrap();
                        m.invalidated_at = Some(m.sent_as.len() - 1);
                    }
                }
                (0, "added 1 package\n".into())
            });
        }
        let transport = host(&u);
        let signer = GateSigner {
            store: u.fx.store(),
            clock: u.fx.clock.clone(),
        };
        let reads = Reads(u.fx.model.clone());
        let h = helper();
        let d = RunDeps {
            cmd: u.fx.cmd(&transport),
            signer: &signer,
            verify_poll: Duration::from_millis(1),
            verify_rounds: 2,
            account_helper: Some(&h),
        };
        let plan = ItemPlan {
            batch_id: "pb-1",
            item: &u.fx.items[1],
            host: &u.fx.remote,
            systemd: true,
            sections: &u.fx.sections,
            account: &u.fx.account,
            capability: &u.fx.cap,
            account_homes: Some(&u.fx.homes),
            reads: &reads,
        };
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
        let m = u.fx.model.lock().unwrap();
        assert_eq!(m.host_commands.len(), 1, "{case}: {:?}", m.host_commands);
        let launched = m
            .sent_as
            .iter()
            .position(|(_, argv)| argv.iter().any(|a| a == LAUNCH_UNIT))
            .expect("the install command was launched");
        if case == "kept" {
            let (outcome, detail) = ended(&r);
            assert_eq!(outcome, run::UPDATED, "{detail}");
            assert!(
                m.sent_as[launched + 1..]
                    .iter()
                    .any(|(user, argv)| user == "alice" && argv.contains(&poll)),
                "{:?}",
                m.sent_as
            );
            continue;
        }
        let from = m.invalidated_at.expect("the binding was lost") + 1;
        let later: Vec<&Vec<String>> = m.sent_as[from..]
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        assert!(later.is_empty(), "{case}: {later:?}");
        match &r.outcome {
            ItemOutcome::Uncertain { reason } => assert!(
                reason.contains(commands::NEXT_REQUEST_WITHHELD)
                    && reason.contains(run::MACHINE_MOVED),
                "{case}: {reason}"
            ),
            other => panic!("{case}: {other:?}"),
        }
        let host_commands: Vec<String> =
            u.fx.store()
                .run_commands(RUN)
                .unwrap()
                .into_iter()
                .filter(|c| c.kind == ud_store::CommandKind::Host)
                .map(|c| c.state)
                .collect();
        assert_eq!(host_commands, [ud_store::CMD_UNCERTAIN], "{case}");
    }
}

/// How the desk reaches the host after a restart, in these tests: the fake
/// host, and nothing read.
struct AgainHosts(Arc<dyn ud_adapters::transport::Transport>);

impl ud_exec::dispatch::RunHosts for AgainHosts {
    fn pinned(
        &self,
        _: &HostSpec,
        _: &ClickItem,
    ) -> Result<Arc<dyn ud_adapters::transport::Transport>, String> {
        Ok(self.0.clone())
    }

    fn reads(
        &self,
        _: Arc<dyn ud_adapters::transport::Transport>,
        _: &HostSpec,
        _: &ClickItem,
        _: &ud_core::machine::MachineSections,
    ) -> Arc<dyn ItemReads> {
        panic!("a follower after a restart reads nothing for the item")
    }
}

/// The fake host, its control login's read of the machine id answering
/// only after `delay` on the desk's clock: within a shorter timeout, the
/// clock moves by that timeout and the read times out, as the SSH
/// transport's own timeout ends it.
struct SilentMachineRead {
    inner: FakeTransport,
    clock: Arc<TestClock>,
    delay: Duration,
}

#[async_trait::async_trait]
impl ud_adapters::transport::Transport for SilentMachineRead {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        if argv == ["cat", "/etc/machine-id"] {
            self.clock.advance(self.delay.min(timeout));
            if self.delay > timeout {
                return Err(TransportError::Timeout);
            }
        }
        self.inner.run(dest, argv, env, limit, timeout).await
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
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }
    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: ud_adapters::transport::StreamIo,
        timeout: Duration,
    ) -> Result<ud_adapters::transport::StreamExit, TransportError> {
        self.inner.run_stream(dest, argv, env, io, timeout).await
    }
}

/// The fake host, one of its calls (`slow`) silent as the SSH transport's
/// can be outside the command's own timer: `setup` spent first, whatever
/// the timeout (the master's lock and setup), then the supplied timeout
/// spent by each of `attempts` (an attach that fails, then the direct
/// login), and the call times out. Time is spent awaiting, in steps, the
/// desk's clock moved by each step once it has passed; `entered` counts
/// the slow calls begun.
struct SlowControlLogin {
    inner: FakeTransport,
    clock: Arc<TestClock>,
    setup: Duration,
    attempts: u32,
    slow: Slow,
    entered: Arc<AtomicUsize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slow {
    MachineRead,
    AccountPoll,
    RootSend,
}

impl SlowControlLogin {
    async fn spend(&self, mut d: Duration) {
        while !d.is_zero() {
            let step = d.min(Duration::from_millis(10));
            tokio::time::sleep(step).await;
            self.clock.advance(step);
            d -= step;
        }
    }

    async fn silent(&self, timeout: Duration) -> TransportError {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.spend(self.setup).await;
        for _ in 0..self.attempts {
            self.spend(timeout).await;
        }
        TransportError::Timeout
    }
}

#[async_trait::async_trait]
impl ud_adapters::transport::Transport for SlowControlLogin {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        let slow = match self.slow {
            Slow::MachineRead => argv == ["cat", "/etc/machine-id"],
            Slow::AccountPoll => argv.contains(&commands::poll_unit_script()),
            Slow::RootSend => false,
        };
        if slow {
            return Err(self.silent(timeout).await);
        }
        self.inner.run(dest, argv, env, limit, timeout).await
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
        if self.slow == Slow::RootSend {
            return Err(self.silent(timeout).await);
        }
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }
    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: ud_adapters::transport::StreamIo,
        timeout: Duration,
    ) -> Result<ud_adapters::transport::StreamExit, TransportError> {
        self.inner.run_stream(dest, argv, env, io, timeout).await
    }
}

/// A desk restart in the middle of a command through an account's login:
/// its follower comes back only after a fresh control-side machine decision
/// finds the machine the run backed up from, and is held to it. Another
/// machine id on the host, a binding lost before the restart or at the
/// first poll after it, or a run that records no machine it backed up
/// from, sends nothing more through the account's login, and the command
/// is uncertain. With the machine found, the command is polled as the
/// account and finished, the control login's read first. The control
/// login's read is held to the follower's own bound: a command whose bound
/// already passed sends nothing at all, and a control login that does not
/// answer leaves the command uncertain by its bound. The catalog's card for
/// the host is made the fixture's, with its login for `alice`, beneath the
/// store, which would clear the host's enrolment for a changed card.
#[tokio::test]
async fn an_account_command_is_followed_again_only_on_the_machine_its_run_accepted() {
    for case in [
        "kept",
        "another id",
        "lost",
        "lost at poll",
        "no source",
        "expired",
        "slow",
    ] {
        follow_again_case(case).await;
    }
}

/// The control login's read after a restart is bounded as a whole by the
/// follower's bound, not only by the timeout the transport is given: with
/// 300 ms left, a master that takes 2 s to open before the command's timer
/// starts, or an attach that fails after the supplied timeout and a direct
/// login that spends it again, leaves the command uncertain at or before
/// its bound, nothing sent through the account's login.
#[tokio::test(start_paused = true)]
async fn a_restarts_machine_read_ends_by_the_followers_bound_whatever_its_login_waits_for() {
    for case in ["master setup", "fallback"] {
        follow_again_case(case).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_restarted_followers_poll_behind_a_slow_master_ends_by_its_bound() {
    follow_again_case("poll master setup").await;
}

#[tokio::test(start_paused = true)]
async fn a_restarted_followers_poll_through_a_direct_fallback_ends_by_its_bound() {
    follow_again_case("poll fallback").await;
}

#[tokio::test(start_paused = true)]
async fn a_restarted_followers_root_send_behind_a_slow_master_ends_by_its_bound() {
    follow_again_case("root master setup").await;
}

#[tokio::test(start_paused = true)]
async fn a_restarted_followers_root_send_through_a_direct_fallback_ends_by_its_bound() {
    follow_again_case("root fallback").await;
}

async fn follow_again_case(case: &str) {
    let poll = commands::poll_unit_script();
    {
        let u = user_fx();
        let store = u.fx.store();
        let (rev, cat) = store.current_catalog().unwrap().unwrap();
        let mut src = cat.to_sources();
        src.hosts =
            "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n\n\
                     [[host]]\nid = \"demo-remote\"\nname = \"demo-remote\"\ntransport = \"ssh\"\n\
                     user = \"update-desk\"\nhost = \"demo-remote.example\"\nport = 22\n\n\
                     [[host.account]]\nuser = \"alice\"\n"
                .into();
        ud_core::catalog::Catalog::from_sources(
            &src,
            &ud_core::templates::ProbeRegistry::builtin(),
        )
        .unwrap();
        let db = u.fx.f.dir.path().join("desk.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute("DROP TRIGGER catalog_revs_no_update", [])
            .unwrap();
        c.execute(
            "UPDATE catalog_revs SET sources = ?1 WHERE rev = ?2",
            (serde_json::to_string(&src).unwrap(), rev),
        )
        .unwrap();
        assert_eq!(
            store
                .current_catalog()
                .unwrap()
                .unwrap()
                .1
                .host("demo-remote"),
            Some(&u.fx.remote)
        );
        u.fx.start();
        if case != "no source" {
            let covered = json!({
                "manifest_sha256": "ab".repeat(32),
                "packages": {},
                "paths": [],
                "source_machine": OTHER_MACHINE,
            });
            store
                .record_run_step(RUN, ud_store::STEP_COVERED, &covered.to_string(), t(21))
                .unwrap();
        }
        let item = &u.fx.items[1];
        let id = format!("{:032x}", 0xc0ffee);
        let root = case.starts_with("root ");
        let account = if root { "update-desk" } else { "alice" };
        let login = commands::login_for(&u.fx.remote, account).unwrap();
        let to = commands::destination_of(&login).unwrap();
        let call = ud_store::CommandCall {
            run_id: RUN,
            batch_id: "pb-1",
            item,
            send_to: to.send_to(&login.id),
            tool_call_id: "c1",
            kind: if root {
                ud_store::CommandKind::Root
            } else {
                ud_store::CommandKind::Host
            },
            request_json: if root {
                "{\"verb\":\"apt-refresh\",\"args\":[]}"
            } else {
                "{\"command\":\"true\"}"
            },
            limit: chrono::Duration::minutes(15),
            not_after: None,
        };
        let admitted = store
            .admit_command_as(&call, &id, &*u.fx.clock, root.then_some("update-desk"))
            .unwrap();
        assert!(
            matches!(admitted, ud_store::CommandAdmission::Admitted { .. }),
            "{admitted:?}"
        );
        {
            let mut m = u.fx.model.lock().unwrap();
            m.store_path = Some(db.clone());
            m.cmds.insert(id.clone(), (0, "done\n".into()));
            match case {
                "another id" => m.machine_id = Some(ANOTHER_MACHINE_ID.into()),
                "lost at poll" => m.invalidate_on = Some(("alice".into(), poll.clone())),
                _ => {}
            }
        }
        if case == "lost" {
            machine_not_current(&db);
        }
        let now = u.fx.clock.now_utc();
        let bound = match case {
            "expired" => Some(now - chrono::Duration::seconds(1)),
            "kept" | "another id" | "lost" | "lost at poll" | "no source" => None,
            _ => Some(now + chrono::Duration::milliseconds(300)),
        };
        if let Some(by) = bound {
            store.command_recovery(&id, by).unwrap();
        }
        let entered = Arc::new(AtomicUsize::new(0));
        let slow = |slow: Slow, setup: u64, attempts: u32| {
            Arc::new(SlowControlLogin {
                inner: host(&u),
                clock: u.fx.clock.clone(),
                setup: Duration::from_secs(setup),
                attempts,
                slow,
                entered: entered.clone(),
            })
        };
        let transport: Arc<dyn ud_adapters::transport::Transport> = match case {
            "slow" => Arc::new(SilentMachineRead {
                inner: host(&u),
                clock: u.fx.clock.clone(),
                delay: Duration::from_secs(10),
            }),
            "master setup" => slow(Slow::MachineRead, 2, 1),
            "fallback" => slow(Slow::MachineRead, 0, 2),
            "poll master setup" => slow(Slow::AccountPoll, 2, 1),
            "poll fallback" => slow(Slow::AccountPoll, 0, 2),
            "root master setup" => slow(Slow::RootSend, 2, 1),
            "root fallback" => slow(Slow::RootSend, 0, 2),
            _ => Arc::new(host(&u)),
        };
        let hosts = AgainHosts(transport);
        let signer = GateSigner {
            store,
            clock: u.fx.clock.clone(),
        };
        let d = ud_exec::dispatch::DispatchDeps {
            store,
            hosts: &hosts,
            env: &u.fx.env,
            clock: &*u.fx.clock,
            redactor: u.fx.redactor.clone(),
            signer: &signer,
            probe: &ProbeKey,
            timing: ud_exec::dispatch::Timing {
                poll: Duration::from_millis(1),
                call_timeout: Duration::from_secs(5),
                settle_polls: 3,
                unreachable_grace: Duration::from_secs(300),
                verify_poll: Duration::from_millis(1),
                verify_rounds: 2,
            },
        };
        let row = store.command(&id).unwrap().unwrap();
        let a = ud_exec::dispatch::follow_again(&d, &row).await.unwrap();
        let m = u.fx.model.lock().unwrap();
        let alice: Vec<&Vec<String>> = m
            .sent_as
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        if case == "kept" {
            assert!(matches!(a, CommandAnswer::Finished { .. }), "{a:?}");
            assert!(alice.iter().any(|argv| argv.contains(&poll)), "{alice:?}");
            let read = m.sent_as.iter().position(|(user, argv)| {
                user == "update-desk" && argv[..] == ["cat", "/etc/machine-id"]
            });
            let first = m.sent_as.iter().position(|(user, _)| user == "alice");
            assert!(read.is_some() && read < first, "{:?}", m.sent_as);
            return;
        }
        let follower_call = case.starts_with("poll ") || root;
        if follower_call {
            assert_eq!(entered.load(Ordering::SeqCst), 1, "{case}: its slow call");
            assert!(alice.is_empty(), "{case}: {alice:?}");
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. }
                    if reason.contains("bound")),
                "{case}: {a:?}"
            );
        }
        let allowed = usize::from(case == "lost at poll");
        assert_eq!(alice.len(), allowed, "{case}: {alice:?}");
        match &a {
            _ if follower_call => {}
            CommandAnswer::Uncertain { reason, .. } if case == "expired" => {
                assert!(reason.contains("nothing was sent"), "{reason}");
                assert!(m.sent_as.is_empty(), "{:?}", m.sent_as);
            }
            CommandAnswer::Uncertain { reason, .. } if case == "lost at poll" => assert!(
                reason.contains(commands::NEXT_REQUEST_WITHHELD),
                "{case}: {reason}"
            ),
            CommandAnswer::Uncertain { reason, .. } => assert!(
                reason.contains("nothing was sent through the account's login"),
                "{case}: {reason}"
            ),
            other => panic!("{case}: {other:?}"),
        }
        if let Some(by) = bound.filter(|_| case != "expired") {
            assert!(
                u.fx.clock.now_utc() <= by,
                "{case}: uncertain past the bound"
            );
        }
        assert_eq!(
            store.command(&id).unwrap().unwrap().state,
            ud_store::CMD_UNCERTAIN,
            "{case}"
        );
    }
}

#[tokio::test]
async fn an_account_npm_item_is_updated_by_the_desks_driver() {
    let mut u = user_fx();
    npm_item(&mut u);
    let modules = u.root.join("lib/node_modules");
    mkdir(&u.root.join("lib"), 0o755);
    mkdir(&modules, 0o755);
    mkdir(&modules.join("demo-tool"), 0o755);
    write(
        &modules.join("demo-tool/package.json"),
        r#"{"name":"demo-tool","version":"1.2.0","bin":"cli.js"}"#,
        0o644,
    );
    mkdir(&u.root.join("bin"), 0o755);
    symlink(
        "../lib/node_modules/demo-tool/cli.js",
        u.root.join("bin/demo-tool"),
    )
    .unwrap();
    symlink(
        "../lib/node_modules/other-tool/cli.js",
        u.root.join("bin/other-tool"),
    )
    .unwrap();
    u.fx.start();
    let app = u.app.clone();
    u.fx.model.lock().unwrap().on_host = Box::new(move |m, cmd| {
        if cmd.contains(" npm install ") {
            write(&app.join("VERSION"), "1.3.0", 0o644);
            m.installed = Some("1.3.0".into());
        }
        (0, "added 1 package\n".into())
    });
    let transport = host(&u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let h = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&h),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    let cmds = u.fx.model.lock().unwrap().host_commands.clone();
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    assert!(
        cmds[0].contains(
            "/usr/bin/env -i HOME=\"$HOME\" PATH=/usr/bin:/bin LC_ALL=C npm install --global"
        ),
        "{}",
        cmds[0]
    );
    assert!(
        cmds[0].contains("--registry 'http://registry.example/'"),
        "{}",
        cmds[0]
    );
    assert!(
        cmds[0].contains("--userconfig \"$d/user.npmrc\" --globalconfig \"$d/global.npmrc\"")
            && !cmds[0].contains("/dev/null"),
        "{}",
        cmds[0]
    );
    assert!(
        cmds[0].ends_with("-- 'demo-tool@1.3.0'; exit $?")
            && cmds[0].contains("trap '/usr/bin/rm -rf \"$d\"' EXIT;"),
        "{}",
        cmds[0]
    );
    assert_eq!(
        u.asked.lock().unwrap().first().map(String::as_str),
        Some("backup")
    );
    let (m, _) = kept(&u).unwrap().read_manifest().unwrap().unwrap();
    let mut paths: Vec<String> = m.paths.iter().map(|p| p.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            s(&u.root.join("bin/demo-tool")),
            s(&modules.join("demo-tool")),
        ]
    );
    assert_eq!(
        u.fx.model.lock().unwrap().npm_documents,
        ["http://registry.example/demo-tool/1.3.0"]
    );
    assert!(holds(&u.fx).is_empty());
}

#[tokio::test]
async fn a_target_the_frozen_registry_lacks_fails_and_is_restored() {
    let mut u = user_fx();
    npm_item(&mut u);
    let modules = u.root.join("lib/node_modules");
    mkdir(&u.root.join("lib"), 0o755);
    mkdir(&modules, 0o755);
    mkdir(&modules.join("demo-tool"), 0o755);
    write(
        &modules.join("demo-tool/package.json"),
        r#"{"name":"demo-tool","version":"1.2.0"}"#,
        0o644,
    );
    mkdir(&u.root.join("bin"), 0o755);
    u.fx.start();
    u.fx.model.lock().unwrap().on_host = Box::new(move |_, cmd| {
        if cmd.contains(" npm install ") {
            return (
                1,
                "npm error notarget No matching version found for demo-tool@1.3.0\n".into(),
            );
        }
        (0, String::new())
    });
    let transport = host(&u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let h = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&h),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    let cmds = u.fx.model.lock().unwrap().host_commands.clone();
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    assert!(
        cmds[0].ends_with("-- 'demo-tool@1.3.0'; exit $?")
            && cmds[0].contains("trap '/usr/bin/rm -rf \"$d\"' EXIT;"),
        "{}",
        cmds[0]
    );
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    assert_eq!(
        std::fs::read_to_string(modules.join("demo-tool/package.json")).unwrap(),
        r#"{"name":"demo-tool","version":"1.2.0"}"#
    );
    assert!(holds(&u.fx).is_empty(), "{:?}", holds(&u.fx));
}

/// What the checker observed of the account npm item whose prefix is
/// `prefix`: `alice`'s, its identity accepted, its registry read.
fn npm_facts(prefix: &str) -> ud_core::checker::HostFacts {
    use ud_core::checker::{AccountFact, HostFacts, PathFact, PathKind};
    HostFacts {
        acquired: true,
        paths: Some(vec![PathFact {
            path: prefix.into(),
            kind: PathKind::Dir,
            uid: Some(1001),
            mode: Some(0o755),
            target: None,
        }]),
        accounts: Some(vec![
            AccountFact {
                name: "update-desk".into(),
                uid: 990,
            },
            AccountFact {
                name: "alice".into(),
                uid: 1001,
            },
        ]),
        item_identity: Some(Ok(())),
        npm_origin: Some(Ok(ud_core::npm_origin::NpmOrigin {
            package: "demo-tool".into(),
            registry: "http://registry.example/".into(),
            approval: None,
        })),
        ..HostFacts::default()
    }
}

fn npm_card(u: &mut UserFx) {
    npm_card_with(u, json!({}));
}

fn npm_card_with(u: &mut UserFx, health: serde_json::Value) {
    let store = u.fx.store();
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    let sections: serde_json::Map<String, serde_json::Value> = serde_json::from_value(json!({
        "installed": { "template": "dpkg_version", "package": "demo-tool" },
        "upstream": { "adapter": "npm_registry", "package": "demo-tool", "scheme": "semver", "channel": "latest" },
        "update": { "kind": "npm", "package": "demo-tool", "prefix": s(&u.root) },
        "health": health,
        "backup": {},
    }))
    .unwrap();
    src.records.push(
        ud_core::checker::assistant_card(
            "demo-tool",
            "demo-tool",
            "demo-remote",
            &sections,
            None,
            &[],
            t(0),
        )
        .unwrap(),
    );
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    let rev = store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    let r = cat.record("demo-tool").unwrap();
    let result = ud_core::checker::CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict: ud_core::checker::Verdict::Accepted,
        steps: Vec::new(),
    };
    let run = card_run_with(
        store,
        "demo-tool",
        Some(1),
        read("1.2.0"),
        fetched("1.3.0"),
        &result,
        Some(npm_facts(&s(&u.root))),
        t(2),
    );
    let run = store.card_check(run).unwrap().unwrap();
    let item = &mut u.fx.items[1];
    item.installed.observation = run.installed_obs.unwrap();
    item.upstream.observation = run.upstream_obs.unwrap();
    item.record_id = "demo-tool".into();
    item.catalog_rev = rev;
    item.card_sha256 = ud_core::click::card_sha256(r);
    item.item_key = r.machine.as_ref().unwrap().identity(&r.host).key();
}

/// The owner's approval of `demo-tool`'s command check, as the page shows
/// the card now.
fn approve_command(u: &UserFx) -> ud_core::approval::Approval {
    let store = u.fx.store();
    let record = store.current_catalog().unwrap().unwrap().1;
    let record = record.record("demo-tool").unwrap();
    store
        .approve_on_card(
            &ud_core::approval::Binding {
                record_id: "demo-tool".into(),
                card_sha256: ud_core::click::card_sha256(record),
                host_id: "demo-remote".into(),
                enrolment_rev: store.host_enrolment("demo-remote").unwrap().unwrap().rev,
                account: "alice".into(),
            },
            &ud_core::approval::Inputs::Command {
                argv: vec!["/srv/demo/check".into()],
            },
            t(1),
        )
        .unwrap()
}

/// A click freezes the approval of its card's
/// command check. Withdrawn while the click waits and approved again for
/// the same argv, the new approval is not the click's: the item ends
/// *changed since the click*, nothing run, no check run.
#[tokio::test]
async fn a_queued_click_does_not_run_on_a_command_approval_given_after_it() {
    let u = command_fx(true);
    assert!(
        u.fx.store()
            .withdraw_approval("demo-tool", ud_core::approval::Kind::Command, t(2))
            .unwrap()
    );
    let again = approve_command(&u);
    assert_ne!(Some(again.frozen()), u.fx.items[1].command_approval);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(detail.contains("withdrew"), "{detail}");
    assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
    assert!(u.fx.model.lock().unwrap().command_checks.is_empty());
}

/// An account npm item whose card has a `command` check, approved when
/// `approve`, its run started.
fn command_fx(approve: bool) -> UserFx {
    let mut u = user_fx();
    npm_card_with(
        &mut u,
        json!({ "command": { "argv": ["/srv/demo/check"] } }),
    );
    npm_item(&mut u);
    u.fx.sections.health.command = Some(ud_core::machine::CommandCheck {
        argv: vec!["/srv/demo/check".into()],
    });
    if approve {
        let approval = approve_command(&u);
        u.fx.items[1].command_approval = Some(approval.frozen());
    }
    u.fx.start();
    u
}

/// DESIGN 15.2.3 and 15.2.7: an approved `command` check runs as the
/// account, bounded on the host, in every verification sample, only under
/// the live approval of exactly its argv. Withdrawn before the run, the item
/// ends *changed since the click* with nothing run. Withdrawn during the
/// update, the check is skipped, which is not a pass: the verification
/// fails with *approval lapsed*. The run's own restore then confirms with
/// no command run, on the restored paths and the version read, naming the
/// check skipped. A check that exits non-zero fails it with its
/// status, never its output.
#[tokio::test]
async fn an_approved_command_check_runs_only_under_its_live_approval() {
    let bounded: Vec<String> = ["timeout", "-k", "2", "10", "/srv/demo/check"]
        .map(str::to_owned)
        .to_vec();
    let setup = command_fx;
    let checks = |u: &UserFx| u.fx.model.lock().unwrap().command_checks.clone();

    let u = setup(true);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let ran = checks(&u);
    assert!(
        !ran.is_empty() && ran.iter().all(|a| *a == bounded),
        "{ran:?}"
    );

    let u = setup(false);
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(detail.contains("approval lapsed"), "{detail}");
    assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
    assert!(checks(&u).is_empty());

    let u = setup(true);
    let db = u.fx.f.dir.path().join("desk.db");
    updating(&u, move |app, _| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE card_approvals SET withdrawn_at = '2026-10-22T10:00:30.000000Z'
                 WHERE kind = 'command' AND withdrawn_at IS NULL",
                [],
            )
            .unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.starts_with("verification failed (the command check was skipped: approval lapsed"),
        "{detail}"
    );
    assert!(checks(&u).is_empty());

    let u = setup(true);
    let db = u.fx.f.dir.path().join("desk.db");
    updating(&u, move |_, _| {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE card_approvals SET withdrawn_at = '2026-10-22T10:00:30.000000Z'
                 WHERE kind = 'command' AND withdrawn_at IS NULL",
                [],
            )
            .unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(
        detail.contains("restored")
            && detail
                .matches("the command check was skipped: approval lapsed")
                .count()
                == 2,
        "{detail}"
    );
    assert!(checks(&u).is_empty());

    let u = setup(true);
    u.fx.model.lock().unwrap().command_exit = 3;
    updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.contains("exited with status 3") && !detail.contains("own output"),
        "{detail}"
    );
}

/// A user-level item's failed update is captured with the host's facts
/// read as root through the control login. The item's own account has no
/// sudo, so nothing of the wrapper's is sent through its login.
#[tokio::test]
async fn a_user_level_items_capture_reads_the_host_through_the_control_login() {
    let mut u = user_fx();
    npm_item(&mut u);
    let modules = u.root.join("lib/node_modules");
    mkdir(&u.root.join("lib"), 0o755);
    mkdir(&modules, 0o755);
    mkdir(&modules.join("demo-tool"), 0o755);
    write(
        &modules.join("demo-tool/package.json"),
        r#"{"name":"demo-tool","version":"1.2.0","bin":"cli.js"}"#,
        0o644,
    );
    mkdir(&u.root.join("bin"), 0o755);
    symlink(
        "../lib/node_modules/demo-tool/cli.js",
        u.root.join("bin/demo-tool"),
    )
    .unwrap();
    u.fx.start();
    let app = u.app.clone();
    u.fx.model.lock().unwrap().on_host = Box::new(move |m, cmd| {
        if cmd.contains(" npm install ") {
            write(&app.join("VERSION"), "1.2.9", 0o644);
            m.installed = Some("1.2.9".into());
        }
        (0, "added 1 package\n".into())
    });
    let transport = host(&u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let h = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&h),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let (outcome, detail) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{detail}");
    let logins = u.fx.model.lock().unwrap().wrapper_logins.clone();
    assert!(logins.iter().any(|(v, _)| v == "host-facts"), "{logins:?}");
    for (verb, login) in &logins {
        assert_eq!(login.as_deref(), Some("update-desk"), "{verb}: {logins:?}");
    }
    let saved =
        u.fx.steps()
            .into_iter()
            .find(|(k, d)| k == "capture" && d["phase"] == "saved")
            .map(|(_, d)| d)
            .unwrap_or_else(|| panic!("no capture saved: {detail}"));
    let host = saved["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["part"] == "host")
        .cloned()
        .unwrap();
    assert_eq!(host["state"], "collected", "{saved}");
}

/// DESIGN 15.2.3: once a `command` check's approval lapsed, the owner's
/// Restore still confirms.
/// Its confirmation runs no command, rests on the restored paths and the
/// version read, and names the check skipped.
#[tokio::test]
async fn an_owner_restore_after_the_command_approval_lapsed_is_confirmed_without_it() {
    let u = command_fx(true);
    u.fx.model.lock().unwrap().command_exit = 3;
    updating(&u, |_, _| {});
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("exited with status 3"), "{detail}");
    u.fx.store()
        .withdraw_approval(
            "demo-tool",
            ud_core::approval::Kind::Command,
            u.fx.clock.now_utc(),
        )
        .unwrap();
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    u.fx.store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            u.fx.clock.now_utc(),
        )
        .unwrap();
    let ran = u.fx.model.lock().unwrap().command_checks.len();
    let r = recover_user(&u, &transport, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(
        detail.contains("the command check was skipped") && detail.contains("approval lapsed"),
        "{detail}"
    );
    assert_eq!(u.fx.model.lock().unwrap().command_checks.len(), ran);
    assert_eq!(read_version(&u.app).as_deref(), Some("1.2.0"));
    let verify = u.fx.steps().into_iter().rev().find(|(k, _)| k == "verify");
    let skipped = verify.and_then(|(_, v)| v["skipped"].as_str().map(str::to_owned));
    assert!(
        skipped.is_some_and(|s| s.contains("approval lapsed")),
        "{:?}",
        u.fx.steps()
    );
}

#[tokio::test]
async fn an_account_npm_restore_is_shown_and_accepted_by_the_one_decision() {
    let mut u = user_fx();
    npm_card(&mut u);
    npm_item(&mut u);
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().tamper_after_restored = Some((u.app.join("VERSION"), "1.3.0".into()));
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    assert_eq!(u.fx.store().restore_refusal(&r.run_id).unwrap(), None);
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    let taken = u.fx.store().take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        u.fx.clock.now_utc(),
    );
    assert!(
        matches!(&taken, Ok(ud_store::TakenOver::Restore { .. })),
        "{taken:?}"
    );
}

#[tokio::test]
async fn an_account_npm_restore_puts_back_the_packages_bin_links_and_no_others() {
    for owner_restore in [false, true] {
        let mut u = user_fx();
        npm_card(&mut u);
        npm_item(&mut u);
        let modules = u.root.join("lib/node_modules");
        let bin = u.root.join("bin");
        write(
            &modules.join("demo-tool/package.json"),
            r#"{"name":"demo-tool","version":"1.2.0","bin":{"demo":"cli.js","demo-old":"old.js"}}"#,
            0o644,
        );
        mkdir(&bin, 0o755);
        for (link, to) in [
            ("demo", "demo-tool/cli.js"),
            ("demo-old", "demo-tool/old.js"),
            ("other", "other-tool/cli.js"),
        ] {
            symlink(format!("../lib/node_modules/{to}"), bin.join(link)).unwrap();
        }
        u.fx.model.lock().unwrap().npm_document = Some(
            r#"{"name":"demo-tool","version":"1.3.0","bin":{"demo":"cli.js","demo-new":"new.js"}}"#
                .into(),
        );
        u.fx.start();
        updating(&u, |app, m| {
            let root = app.parent().unwrap();
            let bin = root.join("bin");
            write(
                &root.join("lib/node_modules/demo-tool/package.json"),
                r#"{"name":"demo-tool","version":"1.3.0","bin":{"demo":"cli.js","demo-new":"new.js"}}"#,
                0o644,
            );
            std::fs::remove_file(bin.join("demo-old")).unwrap();
            symlink("../lib/node_modules/demo-tool/new.js", bin.join("demo-new")).unwrap();
            std::fs::remove_file(bin.join("other")).unwrap();
            symlink("../lib/node_modules/other-tool/v2.js", bin.join("other")).unwrap();
            symlink("../lib/node_modules/later-tool/cli.js", bin.join("later")).unwrap();
            m.user_unit = ("failed".into(), "failed".into());
        });
        if owner_restore {
            u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let r = if owner_restore {
            assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
            u.faults.lock().unwrap().deny_rename = None;
            let h =
                u.fx.store()
                    .active_holds()
                    .unwrap()
                    .into_iter()
                    .find(|h| h.state == "quarantined")
                    .unwrap();
            u.fx.store()
                .take_over(
                    h.hold_id,
                    h.quarantine_gen.unwrap(),
                    ud_store::RecoveryKind::Restore,
                    u.fx.clock.now_utc(),
                )
                .unwrap();
            recover_user(&u, &transport, 1).await
        } else {
            r
        };
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_RESTORED, "{owner_restore}: {detail}");
        let (m, _) = kept(&u).unwrap().read_manifest().unwrap().unwrap();
        let mut paths: Vec<String> = m.paths.iter().map(|p| p.path.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec![
                s(&bin.join("demo")),
                s(&bin.join("demo-new")),
                s(&bin.join("demo-old")),
                s(&modules.join("demo-tool")),
            ]
        );
        let link = |name: &str| {
            std::fs::read_link(bin.join(name))
                .ok()
                .map(|t| t.to_str().unwrap().to_owned())
        };
        assert_eq!(
            link("demo").as_deref(),
            Some("../lib/node_modules/demo-tool/cli.js")
        );
        assert_eq!(
            link("demo-old").as_deref(),
            Some("../lib/node_modules/demo-tool/old.js")
        );
        assert_eq!(link("demo-new"), None);
        assert_eq!(
            link("other").as_deref(),
            Some("../lib/node_modules/other-tool/v2.js")
        );
        assert_eq!(
            link("later").as_deref(),
            Some("../lib/node_modules/later-tool/cli.js")
        );
        assert!(
            std::fs::read_to_string(modules.join("demo-tool/package.json"))
                .unwrap()
                .contains(r#""version":"1.2.0""#)
        );
    }
}

#[tokio::test]
async fn a_candidate_the_frozen_registry_does_not_list_is_not_started() {
    let mut u = user_fx();
    npm_item(&mut u);
    u.fx.start();
    {
        let mut m = u.fx.model.lock().unwrap();
        m.npm_document_code = 3;
        m.npm_document = Some(String::new());
    }
    let transport = host(&u);
    let signer = GateSigner {
        store: u.fx.store(),
        clock: u.fx.clock.clone(),
    };
    let reads = Reads(u.fx.model.clone());
    let h = helper();
    let d = RunDeps {
        cmd: u.fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: Some(&h),
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &u.fx.items[1],
        host: &u.fx.remote,
        systemd: true,
        sections: &u.fx.sections,
        account: &u.fx.account,
        capability: &u.fx.cap,
        account_homes: Some(&u.fx.homes),
        reads: &reads,
    };
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run::run_item(&d, &plan, RUN, &mut driver).await.unwrap();
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::BACKUP_FAILED, "{detail}");
    assert!(
        detail.contains(
            "the registry's document of demo-tool@1.3.0 could not be read from \
             http://registry.example/"
        ),
        "{detail}"
    );
    assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
    assert!(u.asked.lock().unwrap().is_empty());
    assert!(holds(&u.fx).is_empty(), "{:?}", holds(&u.fx));
}

#[tokio::test]
async fn a_machine_id_a_probe_could_not_read_stops_account_methods_until_it_is_read() {
    let unknown = "the desk cannot establish that the host is not its own machine";
    for rebound in [false, true] {
        let u = user_fx();
        u.fx.start();
        updating(&u, |app, _| write(&app.join("VERSION"), "1.3.0", 0o644));
        let store = u.fx.store();
        store
            .record_probed_machine("demo-remote", None, None, u.fx.clock.now_utc())
            .unwrap();
        if rebound {
            store
                .record_probed_machine(
                    "demo-remote",
                    None,
                    Some(OTHER_MACHINE),
                    u.fx.clock.now_utc(),
                )
                .unwrap();
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        if rebound {
            assert_ne!(ended(&r).0, ud_exec::prestart::NOT_STARTED, "{r:?}");
        } else {
            let detail = refused_before_anything(&u, &r);
            assert!(detail.contains(unknown), "{detail}");
        }
    }
    let mut u = user_fx();
    npm_card(&mut u);
    npm_item(&mut u);
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    u.faults.lock().unwrap().deny_rename = None;
    let take = |u: &UserFx| {
        let h =
            u.fx.store()
                .active_holds()
                .unwrap()
                .into_iter()
                .find(|h| h.state == "quarantined")
                .unwrap();
        match u
            .fx
            .store()
            .take_over(
                h.hold_id,
                h.quarantine_gen.unwrap(),
                ud_store::RecoveryKind::Restore,
                u.fx.clock.now_utc(),
            )
            .unwrap()
        {
            ud_store::TakenOver::Restore { recovery, .. } => recovery,
            other => panic!("{other:?}"),
        }
    };
    let recovery = take(&u);
    u.fx.store()
        .record_probed_machine("demo-remote", None, None, u.fx.clock.now_utc())
        .unwrap();
    let sent = transport.calls().len();
    let r = recover_user(&u, &transport, recovery).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains(unknown) && detail.contains("no Restore request was sent"),
        "{detail}"
    );
    assert_eq!(transport.calls().len(), sent, "{:?}", transport.calls());
    u.fx.store()
        .record_probed_machine(
            "demo-remote",
            None,
            Some(OTHER_MACHINE),
            u.fx.clock.now_utc(),
        )
        .unwrap();
    let recovery = take(&u);
    let r = recover_user(&u, &transport, recovery).await;
    let (outcome, detail) = ended(&r);
    assert!(!detail.contains(unknown), "{detail}");
    assert!(transport.calls().len() > sent, "{outcome}: {detail}");
}

/// Review P348 finding 4 (PLAN Task 33 Batch 6): the run's own restore
/// checks the desk's kept manifest before any service action. A manifest
/// whose digest is not the run's covered set's is refused with no stop,
/// start, stage or rename sent, and the failure names it.
#[tokio::test]
async fn a_runs_own_restore_of_a_changed_manifest_touches_no_service() {
    let u = user_fx();
    u.fx.start();
    let (_, base) = u.fx.store().user_backups().unwrap();
    let manifest = base
        .join(ud_xfer::desk::key_dir(&u.fx.items[1].item_key).unwrap())
        .join(RUN)
        .join(ud_xfer::desk::MANIFEST);
    let at_update = Arc::new(AtomicUsize::new(0));
    let seen = at_update.clone();
    updating(&u, move |app, m| {
        write(&app.join("VERSION"), "1.3.0", 0o644);
        m.user_unit = ("failed".into(), "failed".into());
        seen.store(m.user_systemctl.len(), Ordering::SeqCst);
        let mut text = std::fs::read(&manifest).unwrap();
        text.extend_from_slice(b" ");
        let mode = std::fs::metadata(&manifest).unwrap().permissions();
        let mut w = mode.clone();
        w.set_mode(0o600);
        std::fs::set_permissions(&manifest, w).unwrap();
        std::fs::write(&manifest, text).unwrap();
        std::fs::set_permissions(&manifest, mode).unwrap();
    });
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("nothing was restored and no service was stopped"),
        "{detail}"
    );
    assert_eq!(u.asked.lock().unwrap().clone(), vec!["backup"]);
    let unit_actions: Vec<String> = u.fx.model.lock().unwrap().user_systemctl
        [at_update.load(Ordering::SeqCst)..]
        .iter()
        .filter(|c| c.contains("stop") || c.contains("start"))
        .cloned()
        .collect();
    assert!(unit_actions.is_empty(), "{unit_actions:?}");
}

#[tokio::test]
async fn an_owner_restore_of_a_whole_bin_backup_puts_nothing_back() {
    let mut u = user_fx();
    npm_card(&mut u);
    npm_item(&mut u);
    u.fx.sections.health.unit = Some("demo-user.service".into());
    let bin = u.root.join("bin");
    mkdir(&bin, 0o755);
    symlink("../lib/node_modules/other-tool/cli.js", bin.join("other")).unwrap();
    u.fx.sections.backup.paths = vec![s(&bin)];
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let (m, _) = kept(&u).unwrap().read_manifest().unwrap().unwrap();
    assert!(m.paths.iter().any(|k| k.path == s(&bin)), "{m:?}");
    u.faults.lock().unwrap().deny_rename = None;
    u.fx.sections.backup.paths = Vec::new();
    symlink("../lib/node_modules/later-tool/cli.js", bin.join("later")).unwrap();
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    u.fx.store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            u.fx.clock.now_utc(),
        )
        .unwrap();
    let renames = |u: &UserFx| {
        u.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.starts_with("rename"))
            .count()
    };
    let before = renames(&u);
    let asked = u.asked.lock().unwrap().len();
    let units = u.fx.model.lock().unwrap().user_systemctl.len();
    let r = recover_user(&u, &transport, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("a backup of a whole bin directory"),
        "{detail}"
    );
    assert_eq!(renames(&u), before, "{:?}", u.asked.lock().unwrap());
    assert_eq!(
        u.asked.lock().unwrap().len(),
        asked,
        "{:?}",
        u.asked.lock().unwrap()
    );
    assert_eq!(
        u.fx.model.lock().unwrap().user_systemctl[units..],
        [] as [String; 0],
        "the unit was touched"
    );
    assert_eq!(
        std::fs::read_link(bin.join("later")).unwrap(),
        std::path::PathBuf::from("../lib/node_modules/later-tool/cli.js")
    );
}

/// The coordinator's ruling on Batch 6 (review P348 finding 3): the
/// candidate's bin links come from the frozen registry's document for
/// exactly the target version, never from `npm view`'s display. A string
/// `bin` is one link named after the package; a table is its keys, those
/// that look like a person (`name`, `trustedPublisher`) included. A
/// document for another version or package, or none, ends the item *backup
/// failed* before anything is installed.
#[tokio::test]
async fn a_candidates_bin_links_come_from_the_registrys_version_document() {
    let backup_names = |u: &UserFx| -> Option<serde_json::Value> {
        u.fx.store()
            .run_steps(RUN)
            .unwrap()
            .into_iter()
            .filter(|s| s.kind == ud_store::STEP_BACKUP)
            .map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).unwrap())
            .find(|v| v["phase"] == "begun")
            .map(|v| v["npm_bins"]["candidate"].clone())
    };
    for (doc, names) in [
        (
            r#"{"name":"demo-tool","version":"1.3.0","bin":"cli.js"}"#,
            json!(["demo-tool"]),
        ),
        (
            r#"{"name":"demo-tool","version":"1.3.0","bin":{"name":"cli.js","trustedPublisher":"tp.js"}}"#,
            json!(["name", "trustedPublisher"]),
        ),
    ] {
        let mut u = user_fx();
        npm_item(&mut u);
        mkdir(&u.root.join("bin"), 0o755);
        u.fx.model.lock().unwrap().npm_document = Some(doc.into());
        u.fx.start();
        failing_update(&u);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        assert_ne!(ended(&r).0, run::BACKUP_FAILED, "{doc}: {r:?}");
        assert_eq!(backup_names(&u), Some(names), "{doc}");
        assert_eq!(
            u.fx.model.lock().unwrap().npm_documents,
            ["http://registry.example/demo-tool/1.3.0"]
        );
    }
    for doc in [
        r#"{"name":"demo-tool","version":"1.2.9","bin":"cli.js"}"#,
        r#"{"name":"other-tool","version":"1.3.0"}"#,
        r#"{"name":"demo-tool"}"#,
        "\"demo-tool\"",
        "",
    ] {
        let mut u = user_fx();
        npm_item(&mut u);
        mkdir(&u.root.join("bin"), 0o755);
        u.fx.model.lock().unwrap().npm_document = Some(doc.into());
        u.fx.start();
        failing_update(&u);
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::BACKUP_FAILED, "{doc}: {detail}");
        assert!(
            detail.contains("is not that version's manifest"),
            "{doc}: {detail}"
        );
        assert!(u.fx.model.lock().unwrap().host_commands.is_empty());
        assert!(kept(&u).is_none_or(|d| d.read_manifest().unwrap().is_none()));
    }
}

/// DESIGN 15.2.10 safeguard 4: the
/// registry's document is the registry's word, not the tarball's. After the
/// install, the installed manifest's bin names are read as the account;
/// a name whose link the backup does not hold ends the item *changed beyond
/// the backup*, restored, with the link named, whether or not the version
/// moved (the fake's version file is outside the npm backup, so a moved
/// version is not put back: *failed, not restored*). Names all within the
/// backup let the run end updated.
#[tokio::test]
async fn an_installed_bin_the_backup_does_not_hold_is_changed_beyond_it() {
    let beyond = |u: &UserFx| -> Vec<serde_json::Value> {
        u.fx.store()
            .run_steps(RUN)
            .unwrap()
            .into_iter()
            .filter(|s| s.kind == ud_store::STEP_BEYOND_BACKUP)
            .map(|s| serde_json::from_str::<serde_json::Value>(&s.detail_json).unwrap())
            .filter(|v| v.get("npm_bins").is_some())
            .collect()
    };
    for (bin, stray, moved) in [
        (
            r#"{"demo-tool":"cli.js","stray-tool":"stray.js"}"#,
            true,
            true,
        ),
        (
            r#"{"demo-tool":"cli.js","stray-tool":"stray.js"}"#,
            true,
            false,
        ),
        (r#""cli.js""#, false, true),
    ] {
        let mut u = user_fx();
        npm_item(&mut u);
        mkdir(&u.root.join("bin"), 0o755);
        u.fx.model.lock().unwrap().npm_document =
            Some(r#"{"name":"demo-tool","version":"1.3.0","bin":"cli.js"}"#.into());
        u.fx.start();
        let manifest = u.root.join("lib/node_modules/demo-tool/package.json");
        let text = format!(r#"{{"name":"demo-tool","version":"1.3.0","bin":{bin}}}"#);
        updating(&u, move |app, _| {
            if moved {
                write(&app.join("VERSION"), "1.3.0", 0o644);
            }
            write(&manifest, &text, 0o644);
        });
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        let (outcome, detail) = ended(&r);
        let steps = beyond(&u);
        assert_eq!(steps.len(), 1, "{bin}: {steps:?}");
        if stray {
            let expected = if moved {
                run::FAILED_NOT_RESTORED
            } else {
                run::FAILED_RESTORED
            };
            assert_eq!(outcome, expected, "{detail}");
            let link = format!("{}/bin/stray-tool", s(&u.root));
            assert!(
                detail.contains("changed beyond the backup") && detail.contains(&link),
                "{detail}"
            );
            assert_eq!(steps[0]["outside"], json!([link]));
        } else {
            assert_eq!(outcome, run::UPDATED, "{detail}");
            assert_eq!(steps[0]["outside"], json!([]));
        }
    }
}

#[tokio::test]
async fn an_owner_restore_confirms_its_paths_as_the_clicks_enrolment_says() {
    let mut u = user_fx();
    npm_card(&mut u);
    npm_item(&mut u);
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    u.faults.lock().unwrap().deny_rename = None;
    let mut now = click_remote_enrolment(30);
    now.capability.wrapper = None;
    now.capability.wrapper_trusted = false;
    u.fx.store().record_host_enrolment(&now).unwrap();
    let current = u.fx.store().host_enrolment("demo-remote").unwrap().unwrap();
    assert!(current.enrolment.capability.wrapper.is_none());
    let setup = ud_exec::dispatch::item_setup(u.fx.store(), &u.fx.items[1])
        .unwrap()
        .unwrap();
    assert!(setup.capability.wrapper.is_some() && setup.capability.wrapper_trusted);
    u.fx.cap = setup.capability.clone();
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    u.fx.store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            u.fx.clock.now_utc(),
        )
        .unwrap();
    let r = recover_user(&u, &transport, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("the root read failed"), "{detail}");
    let modes: Vec<serde_json::Value> =
        u.fx.steps()
            .into_iter()
            .filter(|(k, _)| k == "restore")
            .filter_map(|(_, v)| v.get("root_read").and_then(|r| r.get("mode")).cloned())
            .collect();
    assert_eq!(modes, vec![json!("required")], "{:?}", u.fx.steps());
}

/// Review P348 (PLAN Task 33 Batch 6, the re-image): the owner's Restore
/// of an account item reads `/etc/machine-id` again first. A host that
/// now answers with another id, its key kept, gets nothing sent: no unit
/// action, no rename, and the Restore ends with the reason.
#[tokio::test]
async fn an_owner_restore_on_a_reimaged_machine_sends_nothing() {
    let mut u = user_fx();
    npm_card(&mut u);
    npm_item(&mut u);
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().deny_rename = Some(b"not yet asked".to_vec());
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    u.faults.lock().unwrap().deny_rename = None;
    let h =
        u.fx.store()
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
    u.fx.store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            u.fx.clock.now_utc(),
        )
        .unwrap();
    u.fx.model.lock().unwrap().machine_id = Some("fedcba9876543210fedcba9876543210".into());
    let asked = u.asked.lock().unwrap().len();
    let systemctl = u.fx.model.lock().unwrap().user_systemctl.len();
    let r = recover_user(&u, &transport, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("no longer the one the desk recorded")
            && detail.contains("no Restore request was sent"),
        "{detail}"
    );
    assert_eq!(u.asked.lock().unwrap().len(), asked);
    assert_eq!(u.fx.model.lock().unwrap().user_systemctl.len(), systemctl);
}

#[test]
fn a_scoped_packages_npm_reads_and_install_use_the_frozen_registry_whatever_the_project_says() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let project = dir.path().join("project");
    mkdir(&bin, 0o755);
    mkdir(&project, 0o755);
    write(
        &project.join(".npmrc"),
        "@demo:registry=http://project.example/\n",
        0o644,
    );
    write(
        &bin.join("npm"),
        "#!/bin/sh\n\
         global=0; registry=; scoped=\n\
         for a in \"$@\"; do case \"$a\" in --global) global=1;; --@demo:registry=*) scoped=${a#*=};; esac; done\n\
         prev=; for a in \"$@\"; do [ \"$prev\" = --registry ] && registry=$a; prev=$a; done\n\
         if [ -z \"$scoped\" ] && [ $global = 0 ] && [ -f .npmrc ]; then scoped=$(sed -n 's/^@demo:registry=//p' .npmrc); fi\n\
         echo \"cwd=$(pwd) effective=${scoped:-$registry}\"\n",
        0o755,
    );
    let frozen = "http://registry.example/";
    let fake = |script: &str| {
        script.replace(
            "PATH=/usr/bin:/bin",
            &format!("PATH={}:/usr/bin:/bin", bin.display()),
        )
    };
    let run = |argv: &[&str]| {
        let o = std::process::Command::new("/bin/sh")
            .args(argv)
            .current_dir(&project)
            .env("HOME", dir.path())
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        String::from_utf8(o.stdout).unwrap()
    };
    write(
        &bin.join("node"),
        "#!/bin/sh\necho \"cwd=$(pwd) url=$3\"\n",
        0o755,
    );
    let document = fake(ud_exec::driver::NPM_VERSION_DOCUMENT);
    let url = "http://registry.example/@demo%2ftool/1.0.0";
    let install = fake(&ud_exec::driver::npm_install_command(
        "/srv/demo/npm",
        frozen,
        "@demo/tool",
        "1.0.0",
    ));
    let install = run(&["-c", &install]);
    assert!(
        install.contains(&format!("effective={frozen}")),
        "{install}"
    );
    let read = run(&["-c", &document, "sh", url]);
    assert!(read.contains(&format!("url={url}")), "{read}");
    for out in [&install, &read] {
        assert!(
            !out.contains(&format!("cwd={}", project.display())),
            "{out}"
        );
    }
}

/// Review P348 finding 4 (PLAN Task 33 Batch 6, II(b)): a health unit
/// that does not start after a restore that already failed is reported
/// beside that failure, not hidden behind it.
#[tokio::test]
async fn a_restart_that_fails_after_a_failed_restore_is_reported_beside_it() {
    let u = user_fx();
    u.fx.start();
    failing_update(&u);
    u.faults.lock().unwrap().refuse_read_after_rename = Some(("entry_unsupported", s(&u.app)));
    u.fx.model.lock().unwrap().user_starts_ok = Some(1);
    let transport = host(&u);
    let r = run_user(&u, &transport, Some(&helper())).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    let restart = "the health unit did not start after the restore";
    let at = detail.find(restart).unwrap_or_else(|| panic!("{detail}"));
    assert!(
        detail[..at].contains("not confirmed"),
        "the earlier failure first: {detail}"
    );
}

#[tokio::test]
async fn an_owner_restore_after_an_unconfirmed_one_retries_only_an_unchanged_destination() {
    for changed in [false, true] {
        let mut u = user_fx();
        npm_card(&mut u);
        npm_item(&mut u);
        let package = u.root.join("lib/node_modules/demo-tool");
        u.fx.start();
        updating(&u, |app, m| {
            write(
                &app.parent()
                    .unwrap()
                    .join("lib/node_modules/demo-tool/package.json"),
                r#"{"name":"demo-tool","version":"1.3.0"}"#,
                0o644,
            );
            m.user_unit = ("failed".into(), "failed".into());
        });
        if changed {
            u.faults.lock().unwrap().tamper_after_restored =
                Some((package.join("package.json"), "{}".into()));
        } else {
            u.faults.lock().unwrap().refuse_read_after_rename =
                Some(("entry_unsupported", s(&package)));
        }
        let transport = host(&u);
        let r = run_user(&u, &transport, Some(&helper())).await;
        assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
        u.fx.model.lock().unwrap().read_refusal = None;
        let h =
            u.fx.store()
                .active_holds()
                .unwrap()
                .into_iter()
                .find(|h| h.state == "quarantined")
                .unwrap();
        u.fx.store()
            .take_over(
                h.hold_id,
                h.quarantine_gen.unwrap(),
                ud_store::RecoveryKind::Restore,
                u.fx.clock.now_utc(),
            )
            .unwrap();
        let r = recover_user(&u, &transport, 1).await;
        let (outcome, detail) = ended(&r);
        if changed {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
            assert!(detail.contains("replaced_entry"), "{detail}");
        } else {
            assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
        }
    }
}
