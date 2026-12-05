//! proc: the account helper's exec probe (review P223-C1;
//! `ud_exec::account_copy::exec_probe`) on real processes, through the
//! local transport, as the test's own account. The program probed is a
//! stand-in for the helper: a shell script that writes exactly what the
//! helper answers an empty request (`ready` naming `ud-xfer/1`, then a
//! `bad_message` refusal, status 1), its frames made by the protocol's own
//! encoder; the helper's own answer to an empty request is checked through
//! its code in `run_user.rs`. A `noexec` mount is stood in for by the same
//! bytes without execute permission (`execve` refuses both with `EACCES`,
//! and `sh` answers both with status 126); a real one, made in a user and
//! mount namespace (`bwrap`), is tried too where the environment lets a
//! namespace remount. Everything is synthetic.

#![cfg(target_os = "linux")]

#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use ud_adapters::transport::{FixedEnv, LocalTransport};
use ud_core::hosts::HostSpec;
use ud_exec::account_copy::exec_probe;
use ud_root_proto::Refusal;
use ud_xfer::proto::{Msg, PROTOCOL, VERSION, msg_frame};

fn set_mode(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Puts the program `body` at `path` with `mode`, written by another
/// process (`install`), never by this one. A file this process held open
/// for writing could not be executed reliably: a child another test thread
/// forks meanwhile inherits that descriptor until its own `exec` closes it
/// (close-on-exec), and while it is open `execve` of the file fails with
/// `ETXTBSY` ("Text file busy"). This process writes only the source, a
/// sibling that is never executed, and removes it afterwards.
fn install_program(path: &Path, body: &str, mode: u32) {
    let name = path.file_name().unwrap().to_str().unwrap();
    let src = path.with_file_name(format!(".{name}.src"));
    std::fs::write(&src, body).unwrap();
    let ok = Command::new("install")
        .arg("-m")
        .arg(format!("{mode:o}"))
        .arg(&src)
        .arg(path)
        .stdin(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "install {}", path.display());
    std::fs::remove_file(&src).unwrap();
}

/// A directory with the stand-in helper `ud-xfer` (mode `mode`) and the
/// answer it writes.
fn stand_in(mode: u32) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    set_mode(d.path(), 0o755);
    let mut answer = msg_frame(&Msg::Ready {
        protocol: PROTOCOL.into(),
        version: VERSION.into(),
    });
    answer.extend(msg_frame(&Msg::Refused {
        code: Refusal::BadMessage,
        detail: None,
    }));
    let frames = d.path().join("answer.bin");
    std::fs::write(&frames, answer).unwrap();
    set_mode(&frames, 0o644);
    let helper = d.path().join("ud-xfer");
    install_program(
        &helper,
        &format!(
            "#!/bin/sh\ncat > /dev/null\ncat '{}'\nexit 1\n",
            frames.display()
        ),
        mode,
    );
    (d, helper)
}

/// A directory with a stand-in `ud-xfer` that discards its input, counting
/// its bytes into `input.count`, writes `answer`, then runs `tail` (shell).
fn answering(answer: &[u8], tail: &str) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    set_mode(d.path(), 0o755);
    let frames = d.path().join("answer.bin");
    std::fs::write(&frames, answer).unwrap();
    set_mode(&frames, 0o644);
    let helper = d.path().join("ud-xfer");
    install_program(
        &helper,
        &format!(
            "#!/bin/sh\nwc -c > '{}'\ncat '{}'\n{tail}\n",
            d.path().join("input.count").display(),
            frames.display()
        ),
        0o755,
    );
    (d, helper)
}

fn ready(protocol: &str) -> Vec<u8> {
    msg_frame(&Msg::Ready {
        protocol: protocol.into(),
        version: VERSION.into(),
    })
}

fn bad_message() -> Vec<u8> {
    msg_frame(&Msg::Refused {
        code: Refusal::BadMessage,
        detail: None,
    })
}

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

async fn probe(program: &Path) -> Result<(), String> {
    probe_within(program, Duration::from_secs(30)).await
}

async fn probe_within(program: &Path, timeout: Duration) -> Result<(), String> {
    exec_probe(
        &LocalTransport,
        &local(),
        &FixedEnv::standard(None),
        program.to_str().unwrap(),
        timeout,
    )
    .await
}

/// Review P224's note: only exactly the helper's answer to an empty
/// request passes, `ready` naming `ud-xfer/1`, then the `bad_message`
/// refusal, with status 1, and the probe writes nothing to the program. An
/// extra frame, a missing one, the two the other way round, another
/// protocol, another refusal, or another status, each fails.
#[tokio::test]
async fn the_probe_passes_only_the_helpers_exact_answer() {
    let mut exact = ready(PROTOCOL);
    exact.extend(bad_message());
    let (d, helper) = answering(&exact, "exit 1");
    probe(&helper).await.unwrap();
    let sent = std::fs::read_to_string(d.path().join("input.count")).unwrap();
    assert_eq!(sent.trim(), "0", "the probe sent the program something");
    let other_refusal = msg_frame(&Msg::Refused {
        code: Refusal::Io,
        detail: None,
    });
    let cases: [(&str, Vec<u8>, &str); 7] = [
        (
            "extra frame",
            [exact.clone(), bad_message()].concat(),
            "exit 1",
        ),
        ("only ready", ready(PROTOCOL), "exit 1"),
        ("only the refusal", bad_message(), "exit 1"),
        (
            "reversed",
            [bad_message(), ready(PROTOCOL)].concat(),
            "exit 1",
        ),
        (
            "another protocol",
            [ready("ud-xfer/2"), bad_message()].concat(),
            "exit 1",
        ),
        (
            "another refusal",
            [ready(PROTOCOL), other_refusal].concat(),
            "exit 1",
        ),
        ("another status", exact.clone(), "exit 0"),
    ];
    for (case, answer, tail) in cases {
        let (_d, helper) = answering(&answer, tail);
        let e = probe(&helper).await.unwrap_err();
        assert!(
            e.contains("did not answer as the helper does"),
            "{case}: {e}"
        );
        assert!(e.contains("did not run as the account"), "{case}: {e}");
    }
    // A frame cut short is not an answer either.
    let (_d, helper) = answering(&exact[..exact.len() - 3], "exit 1");
    let e = probe(&helper).await.unwrap_err();
    assert!(e.contains("ended inside a frame"), "{e}");
}

/// Review P224's note: output past the probe's limit (64 KiB) fails it,
/// whether inside one frame larger than that or after the exact answer; the
/// program is stopped, not read to its end.
#[tokio::test]
async fn the_probe_refuses_output_past_its_limit() {
    // One JSON frame announcing 200 KiB, which the frame bound allows.
    let mut big = vec![ud_xfer::proto::TAG_JSON];
    big.extend((200u32 * 1024).to_be_bytes());
    let (_d, helper) = answering(&big, "head -c 204800 /dev/zero; exit 1");
    let e = probe(&helper).await.unwrap_err();
    assert!(e.contains("output exceeded the limit"), "{e}");
    let mut exact = ready(PROTOCOL);
    exact.extend(bad_message());
    let (_d, helper) = answering(&exact, "head -c 204800 /dev/zero; exit 1");
    let e = probe(&helper).await.unwrap_err();
    assert!(e.contains("did not run as the account"), "{e}");
}

/// Review P224's note: a program that does not end within the probe's time
/// fails it, even after the exact answer, and its process is stopped.
#[tokio::test]
async fn the_probe_times_out_and_stops_the_program() {
    let mut exact = ready(PROTOCOL);
    exact.extend(bad_message());
    let (d, helper) = answering(&exact, "echo $$ > \"$(dirname \"$0\")/pid\"\nexec sleep 60");
    let started = std::time::Instant::now();
    let e = probe_within(&helper, Duration::from_secs(1))
        .await
        .unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(30));
    let pid = std::fs::read_to_string(d.path().join("pid")).unwrap();
    let stat = PathBuf::from(format!("/proc/{}/stat", pid.trim()));
    // Gone, or a zombie that no longer runs, within 5 seconds.
    let gone = (0..50).any(|_| {
        let running = std::fs::read_to_string(&stat).is_ok_and(|s| !s.contains(") Z "));
        if running {
            std::thread::sleep(Duration::from_millis(100));
        }
        !running
    });
    assert!(gone, "the probed program still runs");
}

/// An executable helper answering as the helper does passes; the same
/// bytes without execute permission do not, and the reason says so.
#[tokio::test]
async fn the_probe_runs_the_helper_and_refuses_one_without_execute_permission() {
    let (_d, helper) = stand_in(0o755);
    probe(&helper).await.unwrap();
    let (_d, helper) = stand_in(0o644);
    let e = probe(&helper).await.unwrap_err();
    assert!(e.contains("did not run as the account"), "{e}");
    assert!(e.contains("executable"), "{e}");
}

/// A program that is not the helper (it answers nothing, or something
/// else) does not pass either.
#[tokio::test]
async fn the_probe_refuses_a_program_that_does_not_answer_as_the_helper() {
    let d = tempfile::tempdir().unwrap();
    set_mode(d.path(), 0o755);
    for (name, body) in [
        ("silent", "#!/bin/sh\nexit 0\n"),
        ("chatty", "#!/bin/sh\necho hello\nexit 1\n"),
    ] {
        let p = d.path().join(name);
        install_program(&p, body, 0o755);
        let e = probe(&p).await.unwrap_err();
        assert!(e.contains("did not run as the account"), "{name}: {e}");
    }
}

/// A launcher at `dir/name` that `exec`s `target` through `sh`, as the
/// SSH transport's remote command does; `noexec`: in a user and mount
/// namespace with its capabilities (`bwrap --cap-add ALL`: they are dropped
/// by default), after binding `target`'s directory over itself and
/// remounting it `noexec`.
fn launcher(dir: &Path, name: &str, target: &Path, noexec: Option<(&str, &Path)>) -> PathBuf {
    let p = dir.join(name);
    let t = target.to_str().unwrap();
    let body = match noexec {
        None => format!("#!/bin/sh\nexec /bin/sh -c 'exec \"$1\"' sh '{t}'\n"),
        Some((mount, ready)) => {
            let d = target.parent().unwrap().to_str().unwrap();
            let ready = ready.to_str().unwrap();
            format!(
                "#!/bin/sh\nexec bwrap --unshare-user --uid 0 --gid 0 --cap-add ALL --bind / / \
                 --dev /dev -- /bin/sh -c '{mount} --bind \"{d}\" \"{d}\" && {mount} -o \
                 remount,bind,noexec \"{d}\" && : > \"{ready}\" && exec \"$1\"' sh '{t}'\n"
            )
        }
    };
    install_program(&p, &body, 0o755);
    p
}

/// The variables naming the noexec probe child's fixture and its record.
const PROBE_TARGET: &str = "UD_NOEXEC_PROBE_TARGET";
const PROBE_RECORD: &str = "UD_NOEXEC_PROBE_RECORD";

/// Not a test of its own: the noexec probe's child (review P282 B1 to B3),
/// which [`noexec_probe`] runs as this test executable inside a user and
/// mount namespace made by `bwrap`. It does nothing without the probe's
/// two variables. It records each operation once that operation has
/// returned, one line each, in the record file: `entered uid=<uid>`; the
/// fixture's bind mount onto itself, `bind ok` or `bind errno=<n>`; its
/// remount `MS_REMOUNT | MS_BIND | MS_NOEXEC` (the real case's
/// `mount -o remount,bind,noexec`), `remount ok` or `remount errno=<n>`;
/// and `done`.
#[test]
#[ignore = "the noexec probe's child, run in a user and mount namespace by the probe"]
fn noexec_probe_child() {
    use nix::mount::{MsFlags, mount};
    use std::io::Write as _;
    let (Some(target), Some(record)) = (
        std::env::var_os(PROBE_TARGET),
        std::env::var_os(PROBE_RECORD),
    ) else {
        return;
    };
    let mut rec = std::fs::File::create(&record).unwrap();
    let mut put = |line: String| {
        writeln!(rec, "{line}").unwrap();
        rec.sync_all().unwrap();
    };
    put(format!("entered uid={}", nix::unistd::getuid()));
    let bind = mount(
        Some(target.as_os_str()),
        target.as_os_str(),
        None::<&str>,
        MsFlags::MS_BIND,
        None::<&str>,
    );
    match bind {
        Ok(()) => put("bind ok".into()),
        Err(e) => {
            put(format!("bind errno={}", e as i32));
            put("done".into());
            return;
        }
    }
    let remount = mount(
        None::<&str>,
        target.as_os_str(),
        None::<&str>,
        MsFlags::MS_REMOUNT | MsFlags::MS_BIND | MsFlags::MS_NOEXEC,
        None::<&str>,
    );
    match remount {
        Ok(()) => put("remount ok".into()),
        Err(e) => put(format!("remount errno={}", e as i32)),
    }
    put("done".into());
}

/// What the noexec probe established.
#[derive(Debug, PartialEq, Eq)]
enum Noexec {
    /// The fixture was bound and remounted `noexec`: the real case runs.
    Works,
    /// The remount's own `mount(2)` returned `EPERM` or `EACCES` (the
    /// errno): the one result that allows an automatic report.
    Refused(i32),
    /// A stage before the remount failed (running `bwrap`, entering the
    /// namespace, the bind mount): the case runs, or the test fails, unless
    /// the noexec skip variable (`skip::NOEXEC`) is exactly `1`.
    NotPrepared(String),
}

/// How `bwrap` ended, for [`classify_noexec`].
#[derive(Debug)]
enum Spawn {
    /// It could not be started, with the error's kind and text.
    Failed(std::io::ErrorKind, String),
    /// It exited with this status code (`None`: killed by a signal).
    Exited(Option<i32>),
}

/// The probe's verdict from how `bwrap` ended and the child's record
/// (`None`: no record file): a pure function, so every branch is tested
/// with fixtures. `Err` is a failure of the test: an errno other than
/// `EPERM` or `EACCES` from the remount, an abnormal exit, or a missing,
/// malformed or contradictory record. Standard error is never read here.
fn classify_noexec(spawn: Spawn, record: Option<&str>) -> Result<Noexec, String> {
    const EPERM: i32 = 1;
    const EACCES: i32 = 13;
    let status = match spawn {
        Spawn::Failed(std::io::ErrorKind::NotFound, _) => {
            return Ok(Noexec::NotPrepared("bwrap is not installed".into()));
        }
        Spawn::Failed(_, e) => return Ok(Noexec::NotPrepared(format!("bwrap did not run: {e}"))),
        Spawn::Exited(status) => status,
    };
    let lines: Vec<&str> = record.unwrap_or("").lines().collect();
    let Some(first) = lines.first() else {
        return match status {
            Some(0) => Err("bwrap succeeded but the probe recorded nothing".into()),
            Some(n) => Ok(Noexec::NotPrepared(format!(
                "no user and mount namespace was entered (bwrap exited {n}, the probe never ran)"
            ))),
            None => Err("bwrap was killed by a signal before the probe ran".into()),
        };
    };
    if *first != "entered uid=0" {
        return Err(format!(
            "the probe's first record is {first:?}, not `entered uid=0`"
        ));
    }
    if lines.last() != Some(&"done") {
        return Err(format!("the probe's record is incomplete: {lines:?}"));
    }
    if status != Some(0) {
        return Err(format!(
            "the probe recorded {lines:?} but exited {status:?}"
        ));
    }
    let errno = |line: &str, stage: &str| -> Result<i32, String> {
        line.strip_prefix(stage)
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| format!("a malformed record line {line:?}"))
    };
    match &lines[1..] {
        ["bind ok", "remount ok", "done"] => Ok(Noexec::Works),
        ["bind ok", remount, "done"] => match errno(remount, "remount errno=")? {
            n @ (EPERM | EACCES) => Ok(Noexec::Refused(n)),
            n => Err(format!(
                "the noexec remount failed with errno {n}, which is not a permission refusal"
            )),
        },
        [bind, "done"] => {
            let n = errno(bind, "bind errno=")?;
            Ok(Noexec::NotPrepared(format!(
                "the fixture's bind mount failed with errno {n}"
            )))
        }
        other => Err(format!("a malformed probe record: {other:?}")),
    }
}

/// Runs the noexec probe: this test executable's [`noexec_probe_child`] in
/// a user and mount namespace (`bwrap`, with every capability), on a fresh
/// fixture directory.
fn noexec_probe() -> Result<Noexec, String> {
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let target = d.path().join("fixture");
    std::fs::create_dir(&target).unwrap();
    set_mode(&target, 0o755);
    let record = d.path().join("record");
    let exe = std::env::current_exe().unwrap();
    let run = Command::new("bwrap")
        .args([
            "--unshare-user",
            "--uid",
            "0",
            "--gid",
            "0",
            "--cap-add",
            "ALL",
            "--bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--",
        ])
        .arg(&exe)
        .args([
            "--exact",
            "noexec_probe_child",
            "--ignored",
            "--test-threads",
            "1",
        ])
        .env(PROBE_TARGET, &target)
        .env(PROBE_RECORD, &record)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let spawn = match &run {
        Ok(out) => Spawn::Exited(out.status.code()),
        Err(e) => Spawn::Failed(e.kind(), e.to_string()),
    };
    let text = std::fs::read_to_string(&record).ok();
    classify_noexec(spawn, text.as_deref()).map_err(|e| {
        let diag = run
            .as_ref()
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default();
        format!(
            "{e} (bwrap's standard error, a diagnostic only: {})",
            diag.trim()
        )
    })
}

#[test]
fn noexec_probe_stages_are_told_apart() {
    use std::io::ErrorKind;
    let ex = |code| Spawn::Exited(Some(code));
    let rec = |lines: &[&str]| lines.join("\n") + "\n";
    let ok = |s: Spawn, r: Option<&str>| classify_noexec(s, r).unwrap();
    // Running the tool.
    assert!(matches!(
        ok(Spawn::Failed(ErrorKind::NotFound, "x".into()), None),
        Noexec::NotPrepared(_)
    ));
    assert!(matches!(
        ok(Spawn::Failed(ErrorKind::PermissionDenied, "x".into()), None),
        Noexec::NotPrepared(_)
    ));
    // Entering the namespace: no record, and bwrap's own failure.
    assert!(matches!(ok(ex(1), None), Noexec::NotPrepared(_)));
    assert!(
        classify_noexec(ex(0), None).is_err(),
        "success with no record"
    );
    assert!(
        classify_noexec(Spawn::Exited(None), None).is_err(),
        "a signal"
    );
    // The bind mount: any errno is a preparation failure, never a refusal.
    for errno in [1, 13, 22] {
        let r = rec(&["entered uid=0", &format!("bind errno={errno}"), "done"]);
        assert!(matches!(ok(ex(0), Some(&r)), Noexec::NotPrepared(_)), "{r}");
    }
    // The remount: EPERM and EACCES only.
    for (errno, refused) in [(1, true), (13, true), (22, false), (38, false), (95, false)] {
        let r = rec(&[
            "entered uid=0",
            "bind ok",
            &format!("remount errno={errno}"),
            "done",
        ]);
        let got = classify_noexec(ex(0), Some(&r));
        if refused {
            assert_eq!(got, Ok(Noexec::Refused(errno)));
        } else {
            assert!(got.is_err(), "errno {errno}: {got:?}");
        }
    }
    let works = rec(&["entered uid=0", "bind ok", "remount ok", "done"]);
    assert_eq!(classify_noexec(ex(0), Some(&works)), Ok(Noexec::Works));
    // Malformed, incomplete or contradictory records fail.
    for bad in [
        rec(&["entered uid=1000", "bind ok", "remount ok", "done"]),
        rec(&["entered uid=0", "bind ok", "remount ok"]),
        rec(&["entered uid=0", "bind ok", "remount errno=x", "done"]),
        rec(&["entered uid=0", "remount ok", "done"]),
        rec(&["entered uid=0", "bind ok", "remount ok", "extra", "done"]),
        "garbage\n".to_owned(),
    ] {
        assert!(classify_noexec(ex(0), Some(&bad)).is_err(), "{bad}");
    }
    assert!(
        classify_noexec(ex(101), Some(&works)).is_err(),
        "a record with a failed exit"
    );
}

/// A helper `sh` cannot execute, as the SSH transport reaches it (`sh -c
/// exec`): the probe's refusal is `sh`'s status 126, with nothing on
/// standard output. Always with the stand-in for a `noexec` mount: the
/// stand-in's trusted bytes without execute permission, which `execve`
/// refuses with the same `EACCES` a `noexec` mount gives; the same bytes
/// executable pass. Then the executable stand-in on a real `noexec` bind
/// mount, after [`noexec_probe`] (review P282 B1 to B3): where the
/// namespace's remount is refused with `EPERM` or `EACCES`, that case is
/// reported skipped; where an earlier stage fails (running `bwrap`, the
/// namespace, the bind mount), the test fails unless the noexec skip
/// variable (`skip::NOEXEC`) is exactly `1`; any other result fails it.
#[tokio::test]
async fn the_probe_refuses_a_helper_sh_cannot_execute_or_on_a_noexec_mount() {
    let launchers = tempfile::tempdir().unwrap();
    set_mode(launchers.path(), 0o755);
    let (_x, runs) = stand_in(0o755);
    let (_n, closed) = stand_in(0o644);
    probe(&launcher(launchers.path(), "runs", &runs, None))
        .await
        .unwrap();
    let e = probe(&launcher(launchers.path(), "closed", &closed, None))
        .await
        .unwrap_err();
    assert!(e.contains("answered nothing, status Some(126)"), "{e}");
    assert!(e.contains("executable"), "{e}");
    match noexec_probe().unwrap_or_else(|e| panic!("the noexec probe: {e}")) {
        Noexec::Works => {}
        Noexec::Refused(errno) => {
            skip::report(
                "the real noexec mount case (its stand-in ran)",
                &format!(
                    "the namespace's noexec remount was refused with errno {errno} (EPERM or \
                     EACCES)"
                ),
            );
            return;
        }
        Noexec::NotPrepared(why) => {
            skip::or_fail(
                skip::NOEXEC,
                "the real noexec mount case (its stand-in ran)",
                &why,
            );
            return;
        }
    }
    let mount = ["/usr/bin/mount", "/bin/mount"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("the probe's mounts worked, but no mount program is installed");
    // Status 126 must come from executing the helper after the mounts were
    // made, not from a set-up command: the launcher writes `ready` only
    // once both have succeeded, just before it executes the helper.
    let ready = launchers.path().join("ready");
    let e = probe(&launcher(
        launchers.path(),
        "noexec",
        &runs,
        Some((mount, &ready)),
    ))
    .await
    .unwrap_err();
    assert!(
        ready.exists(),
        "the mounts were not made before the status: {e}"
    );
    assert!(e.contains("answered nothing, status Some(126)"), "{e}");
}
