//! sqlite and proc: the command ledger and the desk side of Pi's commands
//! (PLAN Task 28 Part A; DESIGN 14.5 *Locks* and *Commands*, 14.1 item 6,
//! 5.7). The calls are driven through the executor's API over a fake host
//! that answers the launcher, poll, stop and output scripts as systemd or
//! a `setsid` session would, and as the root wrapper answers `act`,
//! `status` and `cancel`. Pi's tools reach the same functions in Part C.

#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use store_common::{CLICK_FP, ClickFixture, click_fixture, click_remote_enrolment, t};
use ud_adapters::root::{
    RunMessage, RunSigner, Scope, SignError, Signed, sign_run_message, under_current_run,
};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, Transport, TransportError};
use ud_core::click::ClickItem;
use ud_core::clock::{Clock, TestClock};
use ud_core::enrolment::HostCapability;
use ud_core::hosts::HostSpec;
use ud_core::machine::{ItemLocks, Update};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_core::version::Scheme;
use ud_exec::commands::{
    self, CommandAnswer, CommandDeps, CommandResult, LAUNCH_SESSION, LAUNCH_UNIT, READ_OUTPUT,
    RootDeps, RunTarget, STOP_SESSION, STOP_UNIT,
};
use ud_exec::prestart::{
    self, ALREADY_UP_TO_DATE, CHANGED_SINCE_CLICK, ItemTarget, NOT_STARTED, PreStartDeps, Taken,
};
use ud_root_proto::{Answer, KeyBytes, Kind, Reply, ResultRecord, State, Verb, WrapperId};
use ud_store::{CommandRefusal, HostKey, RunClaim, RunStart, SendTo, Store};

const KEY: [u8; 32] = [7; 32];
const LOCK_LOCAL: &str = "demo-local/machine";

// ---------------------------------------------------------------------------
// The fake host.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Launch,
    Poll,
    Stop,
    Output,
    Whoami,
    Other,
}

fn op(argv: &[String]) -> (Op, String) {
    if argv == ["id", "-un"] {
        return (Op::Whoami, String::new());
    }
    let script = argv.get(2).map(String::as_str).unwrap_or_default();
    let id = argv.get(4).cloned().unwrap_or_default();
    let o = if script == LAUNCH_UNIT || script == LAUNCH_SESSION {
        Op::Launch
    } else if script == commands::poll_unit_script() || script == commands::poll_session_script() {
        Op::Poll
    } else if script == STOP_UNIT || script == STOP_SESSION {
        Op::Stop
    } else if script == READ_OUTPUT {
        Op::Output
    } else {
        Op::Other
    };
    (o, id)
}

fn out(code: i32, stdout: &str) -> Result<CmdOutput, TransportError> {
    Ok(CmdOutput {
        code: Some(code),
        stdout: stdout.into(),
        stderr: String::new(),
        program_path: None,
    })
}

/// One command on the fake host.
#[derive(Debug, Clone)]
struct Cmd {
    /// systemd: the unit is loaded and active.
    active: bool,
    /// systemd: once inactive, its control group still holds processes,
    /// and its active state then reads so.
    cgroup_left: Option<&'static str>,
    result: Option<(String, String, String)>,
    output: String,
    /// Without systemd: processes in the command's group.
    procs: u64,
    dir: bool,
}

type OnPoll = dyn Fn(u32) + Send + Sync;
type OnLaunch = dyn Fn(&str) + Send + Sync;

/// What a test makes the host do.
struct Script {
    systemd: bool,
    /// After this many polls the command exits with this result.
    exit_after: Option<(u32, (String, String, String))>,
    output: String,
    /// Polls (1-based) that fail as if the connection dropped.
    unreachable: Vec<u32>,
    /// The launch call fails as if the connection dropped after it ran.
    launch_lost: bool,
    /// A stop ends the command (with this result), or leaves it running.
    stop_ends: Option<(String, String, String)>,
    /// Without systemd: processes left after the command exits, until a
    /// stop (if `stop_ends` is set).
    leftover: u64,
    /// Called at each poll, with its number.
    on_poll: Option<Box<OnPoll>>,
    /// Called at launch with the command id.
    on_launch: Option<Box<OnLaunch>>,
    /// systemd: the unit's active state when it exits with processes left
    /// in its control group (`leftover`): `inactive` or `failed`.
    exit_state: &'static str,
    /// Every stop call fails as if the connection dropped.
    stop_fails: bool,
    /// The first reading after the command exits does not show its result
    /// yet (the result is written as it ends).
    result_late: bool,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            systemd: true,
            exit_after: Some((1, success())),
            output: "done\n".into(),
            unreachable: Vec::new(),
            launch_lost: false,
            stop_ends: Some(("timeout".into(), "killed".into(), "TERM".into())),
            leftover: 0,
            on_poll: None,
            on_launch: None,
            exit_state: "failed",
            stop_fails: false,
            result_late: false,
        }
    }
}

fn success() -> (String, String, String) {
    ("success".into(), "exited".into(), "0".into())
}

#[derive(Default)]
struct Host {
    cmds: BTreeMap<String, Cmd>,
    polls: u32,
    calls: Vec<(Op, String)>,
}

type Shared = Arc<Mutex<Host>>;

/// What the real poll scripts print: the unit or the session first, then
/// the files.
fn reading(c: &Cmd, systemd: bool, hide_result: bool) -> String {
    let mut s = String::new();
    if systemd {
        if c.active {
            s += "LoadState=loaded\nActiveState=active\nSubState=running\n\
                  ControlGroup=/user.slice/app.slice/ud-cmd.service\n";
        } else if let Some(state) = c.cgroup_left {
            s += &format!(
                "LoadState=loaded\nActiveState={state}\nSubState={state}\n\
                 ControlGroup=/user.slice/app.slice/ud-cmd.service\n"
            );
        } else {
            s += "LoadState=not-found\nActiveState=inactive\nSubState=dead\nControlGroup=\n";
        }
        s += "unit=ok\n";
    } else {
        s += &format!("pid=4242\nprocs={}\n", c.procs);
    }
    s += &format!(
        "dir={}\noutput={}\n",
        if c.dir { "yes" } else { "no" },
        if c.dir { "yes" } else { "no" }
    );
    if let Some((r, code, status)) = c.result.as_ref().filter(|_| !hide_result) {
        s += &format!("result_service={r}\nresult_code={code}\nresult_status={status}\n");
    }
    s + "end=1\n"
}

fn fake_host(script: Script) -> (FakeTransport, Shared) {
    let host: Shared = Arc::default();
    let h = host.clone();
    let t = FakeTransport::new(move |_, argv| {
        let (o, id) = op(argv);
        let mut s = h.lock().unwrap();
        s.calls.push((o, id.clone()));
        match o {
            Op::Whoami => out(0, "update-desk\n"),
            Op::Launch => {
                if let Some(f) = &script.on_launch {
                    f(&id);
                }
                s.cmds.insert(
                    id,
                    Cmd {
                        active: true,
                        cgroup_left: None,
                        result: None,
                        output: script.output.clone(),
                        procs: 1,
                        dir: true,
                    },
                );
                if script.launch_lost {
                    Err(TransportError::Connect("connection reset".into()))
                } else {
                    out(0, if script.systemd { "" } else { "started\n" })
                }
            }
            Op::Poll => {
                s.polls += 1;
                let n = s.polls;
                if let Some(f) = &script.on_poll {
                    f(n);
                }
                if script.unreachable.contains(&n) {
                    return Err(TransportError::Connect("connection reset".into()));
                }
                let c = s.cmds.get_mut(&id).expect("polled an unknown command");
                let mut hide = false;
                if let Some((after, r)) = &script.exit_after
                    && n >= *after
                    && c.result.is_none()
                    && c.active
                {
                    c.result = Some(r.clone());
                    c.active = false;
                    c.procs = script.leftover;
                    if script.leftover > 0 {
                        c.cgroup_left = Some(script.exit_state);
                    }
                    hide = script.result_late;
                }
                let c = c.clone();
                out(0, &reading(&c, script.systemd, hide))
            }
            Op::Stop if script.stop_fails => {
                Err(TransportError::Connect("connection reset".into()))
            }
            Op::Stop => {
                if let Some(c) = s.cmds.get_mut(&id)
                    && let Some(r) = &script.stop_ends
                {
                    // systemd's `ExecStopPost` still writes the result; a
                    // killed session's shell writes none.
                    if c.result.is_none() && script.systemd {
                        c.result = Some(r.clone());
                    }
                    c.active = false;
                    c.cgroup_left = None;
                    c.procs = 0;
                }
                out(0, "end=1\n")
            }
            Op::Output => {
                // `head -c <bytes>`.
                let c = s.cmds.get(&id).expect("output of an unknown command");
                let n: usize = argv[5].parse().unwrap();
                let b = c.output.as_bytes();
                out(0, &String::from_utf8_lossy(&b[..b.len().min(n)]))
            }
            Op::Other => Err(TransportError::Refused("unexpected".into())),
        }
    });
    (t, host)
}

fn count(h: &Shared, o: Op) -> usize {
    h.lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(x, _)| *x == o)
        .count()
}

// ---------------------------------------------------------------------------
// The run.

struct Fx {
    f: ClickFixture,
    clock: Arc<TestClock>,
    items: Vec<ClickItem>,
    local: HostSpec,
    /// `demo-remote`'s card: its dedicated login `update-desk` and a
    /// per-user login for `alice`, at the snapshot's destination.
    remote: HostSpec,
    env: FixedEnv,
    redactor: Arc<Redactor>,
}

/// A saved secret of the tests (synthetic).
const SECRET: &str = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";

fn remote_card(address: &str, port: u32, user: &str) -> HostSpec {
    HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        user,
        address,
        Some(port),
        None,
    )
    .unwrap()
    .with_accounts(&[("alice", None)])
    .unwrap()
}

fn fx() -> Fx {
    let f = click_fixture();
    // The recorded host key the desk's `known_hosts` is built from.
    f.store
        .set_host_key(
            "demo-remote",
            &HostKey {
                fingerprint: CLICK_FP.into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(0),
            },
        )
        .unwrap();
    let items = f.items();
    let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
    redactor.add(SecretMatcher::new("hunter2-demo-password"));
    redactor.add(SecretMatcher::new(SECRET));
    Fx {
        f,
        clock: Arc::new(TestClock::new(t(20))),
        items,
        local: HostSpec::local("demo-local", "demo-local").unwrap(),
        remote: remote_card("demo-remote.example", 22, "update-desk"),
        env: FixedEnv::standard(Some("/home/demo")),
        redactor,
    }
}

impl Fx {
    fn store(&self) -> &Store {
        &self.f.store
    }

    fn deps<'a>(&'a self, transport: &'a dyn Transport) -> CommandDeps<'a> {
        CommandDeps {
            store: &self.f.store,
            transport,
            env: &self.env,
            clock: &*self.clock,
            redactor: self.redactor.clone(),
            poll: Duration::from_millis(1),
            call_timeout: Duration::from_secs(5),
            limit: commands::COMMAND_LIMIT,
            settle_polls: 3,
            unreachable_grace: Duration::from_secs(300),
        }
    }

    /// Claims and starts item `n` (0: `i1`, 1: `i2`) of `batch` directly.
    fn start(&self, batch: &str, n: usize, run_id: &str) {
        assert_eq!(
            self.store()
                .claim_run(batch, &self.items[n].item_id, run_id, &[], &*self.clock)
                .unwrap(),
            RunClaim::Claimed
        );
        assert!(matches!(
            self.store()
                .start_run(run_id, chrono::Duration::hours(1), &*self.clock)
                .unwrap(),
            RunStart::Started { .. }
        ));
    }

    fn target<'a>(&'a self, run_id: &'a str, batch: &'a str, systemd: bool) -> RunTarget<'a> {
        RunTarget {
            run_id,
            batch_id: batch,
            item: &self.items[0],
            host: &self.local,
            systemd,
            not_after: None,
            held: None,
        }
    }
}

const RUN: &str = "0123456789abcdef0123456789abcdef";
const RUN_B: &str = "1123456789abcdef0123456789abcdef";

fn host_result(a: &CommandAnswer) -> &commands::HostResult {
    match a {
        CommandAnswer::Finished { result, .. } => match &**result {
            CommandResult::Host(h) => h,
            other => panic!("not an account command: {other:?}"),
        },
        other => panic!("not a finished account command: {other:?}"),
    }
}

fn db(fx: &Fx) -> rusqlite::Connection {
    rusqlite::Connection::open(fx.f.dir.path().join("desk.db")).unwrap()
}

// ---------------------------------------------------------------------------
// Account commands.

#[tokio::test]
async fn ledger_record_written_before_command_runs() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let path = fx.f.dir.path().join("desk.db");
    let seen: Arc<Mutex<Option<(String, String, String)>>> = Arc::default();
    let s = seen.clone();
    let (transport, host) = fake_host(Script {
        on_launch: Some(Box::new(move |id| {
            // Another connection, as another process would read it.
            let c = rusqlite::Connection::open(&path).unwrap();
            *s.lock().unwrap() = c
                .query_row(
                    "SELECT tool_call_id, state, kind FROM run_commands WHERE command_id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok();
        })),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(
        &d,
        &fx.target(RUN, "pb-1", true),
        "call-1",
        "apt-cache policy",
    )
    .await
    .unwrap();
    assert!(host_result(&a).succeeded(), "{a:?}");
    assert_eq!(
        seen.lock().unwrap().clone(),
        Some(("call-1".into(), "running".into(), "host".into())),
        "the row was committed, with the tool-call id, before the launcher was sent"
    );
    // The launcher's exact argv, and the finished row.
    let launch = transport
        .calls()
        .into_iter()
        .find(|(_, a)| a.get(2).map(String::as_str) == Some(LAUNCH_UNIT))
        .unwrap()
        .1;
    let rows = fx.store().run_commands(RUN).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        launch,
        commands::launch_argv(
            true,
            &rows[0].command_id,
            "apt-cache policy",
            commands::COMMAND_LIMIT
        )
    );
    assert_eq!(launch[5], "apt-cache policy");
    assert_eq!(launch[6], "900");
    assert_eq!(rows[0].state, "finished");
    assert_eq!(count(&host, Op::Launch), 1);
}

#[tokio::test]
async fn repeated_tool_call_id_not_rerun() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, host) = fake_host(Script::default());
    let d = fx.deps(&transport);
    let tg = fx.target(RUN, "pb-1", true);
    let first = commands::host_command(&d, &tg, "call-1", "true")
        .await
        .unwrap();
    let again = commands::host_command(&d, &tg, "call-1", "true")
        .await
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(count(&host, Op::Launch), 1, "never run again");
    // The same tool-call id for another command is refused, and not run.
    let other = commands::host_command(&d, &tg, "call-1", "false")
        .await
        .unwrap();
    assert_eq!(
        other,
        CommandAnswer::Refused(CommandRefusal::ToolCallReused)
    );
    assert_eq!(count(&host, Op::Launch), 1);
    assert_eq!(fx.store().run_commands(RUN).unwrap().len(), 1);
}

#[tokio::test]
async fn second_concurrent_command_refused() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let r = release.clone();
    let (transport, host) = fake_host(Script {
        // Exits only once released.
        exit_after: Some((u32::MAX, success())),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let tg = fx.target(RUN, "pb-1", true);
    let h2 = host.clone();
    let second = async {
        while count(&h2, Op::Launch) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let b = commands::host_command(&d, &tg, "call-2", "true")
            .await
            .unwrap();
        // Let the first exit.
        {
            let mut s = h2.lock().unwrap();
            let id = s.cmds.keys().next().unwrap().clone();
            let c = s.cmds.get_mut(&id).unwrap();
            c.result = Some(success());
            c.active = false;
        }
        r.store(true, std::sync::atomic::Ordering::SeqCst);
        b
    };
    let (a, b) = tokio::join!(commands::host_command(&d, &tg, "call-1", "sleep 5"), second);
    assert!(release.load(std::sync::atomic::Ordering::SeqCst));
    assert!(matches!(
        b,
        CommandAnswer::Refused(CommandRefusal::Busy { .. })
    ));
    assert!(host_result(&a.unwrap()).succeeded());
    assert_eq!(count(&host, Op::Launch), 1, "the second was never sent");
    assert_eq!(fx.store().run_commands(RUN).unwrap().len(), 1);
}

#[tokio::test]
async fn command_outside_run_or_other_host_refused() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    let (transport, host) = fake_host(Script::default());
    let d = fx.deps(&transport);
    // No run yet.
    let tg = fx.target(RUN, "pb-1", true);
    assert_eq!(
        commands::host_command(&d, &tg, "c1", "true").await.unwrap(),
        CommandAnswer::Refused(CommandRefusal::NoRun)
    );
    // Claimed but not started (its pre-start checks have not passed).
    fx.store()
        .claim_run("pb-1", "i1", RUN, &[], &*fx.clock)
        .unwrap();
    assert_eq!(
        commands::host_command(&d, &tg, "c1", "true").await.unwrap(),
        CommandAnswer::Refused(CommandRefusal::OutsideRun {
            state: "claimed".into()
        })
    );
    fx.store()
        .start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
        .unwrap();
    // The run of another item, and the item on another host.
    let other_item = RunTarget {
        item: &fx.items[1],
        host: &fx.remote,
        ..tg
    };
    assert_eq!(
        commands::host_command(&d, &other_item, "c1", "true")
            .await
            .unwrap(),
        CommandAnswer::Refused(CommandRefusal::NoRun)
    );
    let mut moved = fx.items[0].clone();
    moved.host_id = "demo-remote".into();
    let other_host = RunTarget {
        item: &moved,
        host: &fx.remote,
        ..tg
    };
    assert_eq!(
        commands::host_command(&d, &other_host, "c1", "true")
            .await
            .unwrap(),
        CommandAnswer::Refused(CommandRefusal::OtherHost)
    );
    let mut as_other = fx.items[0].clone();
    as_other.account = "alice".into();
    let other_account = RunTarget {
        item: &as_other,
        ..tg
    };
    assert_eq!(
        commands::host_command(&d, &other_account, "c1", "true")
            .await
            .unwrap(),
        CommandAnswer::Refused(CommandRefusal::OtherAccount)
    );
    // Ended.
    assert!(fx.store().end_run(RUN, "done", "test", t(30)).unwrap());
    assert_eq!(
        commands::host_command(&d, &tg, "c1", "true").await.unwrap(),
        CommandAnswer::Refused(CommandRefusal::OutsideRun {
            state: "ended".into()
        })
    );
    assert!(transport.calls().is_empty(), "nothing was sent");
    assert_eq!(count(&host, Op::Launch), 0);
    assert!(fx.store().run_commands(RUN).unwrap().is_empty());
}

#[tokio::test]
async fn timeout_stops_command_and_checks_completion() {
    for systemd in [true, false] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let clock = fx.clock.clone();
        let (transport, host) = fake_host(Script {
            systemd,
            exit_after: None,
            on_poll: Some(Box::new(move |n| {
                if n == 2 {
                    clock.advance(Duration::from_secs(16 * 60));
                }
            })),
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", systemd), "c1", "sleep 3600")
            .await
            .unwrap();
        let h = host_result(&a);
        assert_eq!(h.stopped.as_deref(), Some("timeout"), "systemd {systemd}");
        // systemd's result for a stopped unit; a killed session's own.
        assert_eq!(
            h.service_result,
            if systemd { "timeout" } else { "killed" },
            "systemd {systemd}"
        );
        assert!(!h.succeeded());
        // The stop was followed by a poll that found the unit gone with its
        // result (or the session empty), and only then was the output read.
        let calls: Vec<Op> = host.lock().unwrap().calls.iter().map(|c| c.0).collect();
        let stop = calls.iter().position(|o| *o == Op::Stop).unwrap();
        assert!(calls[stop + 1..].contains(&Op::Poll), "{calls:?}");
        assert_eq!(calls.last(), Some(&Op::Output), "{calls:?}");
        assert_eq!(count(&host, Op::Stop), 1);
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "running");
    }
}

#[tokio::test]
async fn background_child_detected_on_normal_exit() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, host) = fake_host(Script {
        systemd: false,
        leftover: 1,
        stop_ends: Some(("unused".into(), "x".into(), "x".into())),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(
        &d,
        &fx.target(RUN, "pb-1", false),
        "c1",
        "daemon --background",
    )
    .await
    .unwrap();
    let h = host_result(&a);
    assert!(h.succeeded(), "{h:?}");
    assert_eq!(h.background.as_deref(), Some("stopped"));
    assert_eq!(count(&host, Op::Stop), 1, "the group was stopped once");
    // The setsid launcher was used.
    assert!(
        transport
            .calls()
            .iter()
            .any(|(_, a)| a.get(2).map(String::as_str) == Some(LAUNCH_SESSION))
    );
    assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "running");
}

#[tokio::test]
async fn surviving_process_makes_item_uncertain_no_restore() {
    for systemd in [true, false] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.f.click("pb-2", t(11));
        fx.start("pb-1", 0, RUN);
        let clock = fx.clock.clone();
        let (transport, host) = fake_host(Script {
            systemd,
            exit_after: None,
            // A stop leaves the unit, or the session's processes, running.
            stop_ends: None,
            on_poll: Some(Box::new(move |n| {
                if n == 1 {
                    clock.advance(Duration::from_secs(16 * 60));
                }
            })),
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let tg = fx.target(RUN, "pb-1", systemd);
        let a = commands::host_command(&d, &tg, "c1", "sleep 3600")
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("remain")),
            "systemd {systemd}: {a:?}"
        );
        assert!(count(&host, Op::Stop) >= 1);
        // The item is uncertain; it keeps its lock, quarantined, and
        // nothing more is admitted or ended (no fix and no restore).
        let run = fx.store().run(RUN).unwrap().unwrap();
        assert_eq!(run.state, "uncertain", "systemd {systemd}");
        let holds = fx.store().active_holds().unwrap();
        assert_eq!(holds.len(), 1);
        assert_eq!(
            (holds[0].resource.as_str(), holds[0].state.as_str()),
            (LOCK_LOCAL, "quarantined")
        );
        assert_eq!(holds[0].quarantine_gen, Some(1), "the resource's first");
        assert_eq!(
            commands::host_command(&d, &tg, "c2", "true").await.unwrap(),
            CommandAnswer::Refused(CommandRefusal::OutsideRun {
                state: "uncertain".into()
            })
        );
        assert!(!fx.store().end_run(RUN, "restored", "no", t(40)).unwrap());
        // The repeated call reads as uncertain.
        assert!(matches!(
            commands::host_command(&d, &tg, "c1", "sleep 3600")
                .await
                .unwrap(),
            CommandAnswer::Uncertain { .. }
        ));
        assert_eq!(count(&host, Op::Launch), 1);
    }
}

#[tokio::test]
async fn failed_account_command_reaches_fix_with_its_result() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, _) = fake_host(Script {
        exit_after: Some((2, ("exit-code".into(), "exited".into(), "100".into()))),
        output: "E: Unable to locate package demo-daemon\npassword hunter2-demo-password\n".into(),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(
        &d,
        &fx.target(RUN, "pb-1", true),
        "c1",
        "apt-get install demo-daemon",
    )
    .await
    .unwrap();
    let h = host_result(&a);
    assert!(!h.succeeded());
    assert_eq!(
        (
            h.service_result.as_str(),
            h.exit_code.as_deref(),
            h.exit_status.as_deref()
        ),
        ("exit-code", Some("exited"), Some("100"))
    );
    assert_eq!(
        h.output, "E: Unable to locate package demo-daemon\npassword [REDACTED]\n",
        "the output is delivered, redacted"
    );
    // The ledger holds the same result: what the fix step is given.
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    let stored: CommandResult = serde_json::from_str(row.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(stored, CommandResult::Host(h.clone()));
    // The run stays running: the result goes on to the fix (Part B).
    assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "running");
}

#[tokio::test]
async fn lost_connection_result_read_from_files() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, host) = fake_host(Script {
        launch_lost: true,
        unreachable: vec![1, 2, 3],
        exit_after: Some((4, success())),
        output: "upgraded\n".into(),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "true")
        .await
        .unwrap();
    let h = host_result(&a);
    assert!(h.succeeded());
    assert_eq!(h.output, "upgraded\n");
    assert_eq!(count(&host, Op::Launch), 1, "not launched again");
    assert!(count(&host, Op::Poll) >= 4);
}

// ---------------------------------------------------------------------------
// Taking up an item: locks and pre-start checks.

fn locks(host: &str) -> ItemLocks {
    ItemLocks {
        host: host.into(),
        account: "update-desk".into(),
        resources: Vec::new(),
    }
}

fn pre<'a>(fx: &'a Fx, transport: &'a FakeTransport) -> PreStartDeps<'a> {
    PreStartDeps {
        store: &fx.f.store,
        transport,
        env: &fx.env,
        clock: &*fx.clock,
        call_timeout: Duration::from_secs(5),
        budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
    }
}

#[tokio::test]
async fn same_account_item_in_other_batch_waits() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.f.click("pb-2", t(11));
    let (transport, _) = fake_host(Script::default());
    let d = pre(&fx, &transport);
    let lk = locks("demo-local");
    let target = |batch| ItemTarget {
        batch_id: batch,
        item: &fx.items[0],
        host: &fx.local,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    let first = prestart::take_item(&d, &target("pb-1"), |_, _| async {
        Ok(Some("3.4.0".into()))
    })
    .await
    .unwrap();
    let Taken::Started { run_id, .. } = first else {
        panic!("{first:?}")
    };
    let calls = transport.calls().len();
    let read = std::sync::atomic::AtomicBool::new(false);
    let waiting = prestart::take_item(&d, &target("pb-2"), |_, _| async {
        read.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(Some("3.4.0".into()))
    })
    .await
    .unwrap();
    assert_eq!(
        waiting,
        Taken::Waiting {
            resource: LOCK_LOCAL.into(),
            quarantined: false
        }
    );
    assert!(!read.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        transport.calls().len(),
        calls,
        "the waiting item sent nothing"
    );
    assert!(fx.store().item_run("pb-2", "i1").unwrap().is_none());
    // Another account's item on another host does not wait.
    let lr = locks("demo-remote");
    let other = ItemTarget {
        batch_id: "pb-2",
        item: &fx.items[1],
        host: &fx.remote,
        locks: &lr,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    assert!(matches!(
        prestart::take_item(&d, &other, |_, _| async { Ok(Some("1.2.0".into())) })
            .await
            .unwrap(),
        Taken::Started { .. }
    ));
    // Once the first ends, the waiting one starts.
    assert!(fx.store().end_run(&run_id, "done", "test", t(30)).unwrap());
    assert!(matches!(
        prestart::take_item(&d, &target("pb-2"), |_, _| async {
            Ok(Some("3.4.0".into()))
        })
        .await
        .unwrap(),
        Taken::Started { .. }
    ));
}

/// Review P218-C3: an item a restart caught *claimed* (owner decision 46)
/// that is past its 6 hours when it is taken up again ends *expired, not
/// started* under its own run id, and that is the id returned: no other
/// run is made, and nothing is sent.
#[tokio::test]
async fn a_resumed_item_past_its_hours_ends_under_its_own_run_id() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    let lk = locks("demo-local");
    assert_eq!(
        fx.store()
            .claim_run("pb-1", "i1", RUN, &lk.resource_keys(), &*fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    fx.store().recover_interrupted_runs(t(21)).unwrap();
    assert!(fx.store().run_resumes(RUN).unwrap());
    fx.clock.set_wall(t(10) + chrono::Duration::hours(6));
    let (transport, _) = fake_host(Script::default());
    let d = pre(&fx, &transport);
    let target = ItemTarget {
        batch_id: "pb-1",
        item: &fx.items[0],
        host: &fx.local,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("3.4.0".into())) })
        .await
        .unwrap();
    let Taken::Ended {
        run_id, outcome, ..
    } = &r
    else {
        panic!("{r:?}")
    };
    assert_eq!(
        (run_id.as_str(), outcome.as_str()),
        (RUN, ud_store::EXPIRED_NOT_STARTED)
    );
    assert_eq!(
        fx.store().item_run("pb-1", "i1").unwrap().unwrap().run_id,
        RUN
    );
    assert_eq!(
        fx.store().run(run_id).unwrap().unwrap().outcome.as_deref(),
        Some(ud_store::EXPIRED_NOT_STARTED)
    );
    assert!(transport.calls().is_empty(), "nothing sent");
}

#[tokio::test]
async fn changed_since_click_and_expired_not_started() {
    let fx = fx();
    let (transport, _) = fake_host(Script::default());
    let d = pre(&fx, &transport);
    let lk = locks("demo-local");
    let mut n = 0;
    let mut take = async |installed: Option<&str>| {
        n += 1;
        let batch = format!("pb-{n}");
        fx.f.click(&batch, t(10));
        let target = ItemTarget {
            batch_id: &batch,
            item: &fx.items[0],
            host: &fx.local,
            locks: &lk,
            scheme: Scheme::Debian,
            wrapper: None,
            user_version: None,
            user_account: false,
        };
        let v = installed.map(str::to_owned);
        let r = prestart::take_item(&d, &target, |_, _| async { Ok(v) })
            .await
            .unwrap();
        (batch, r)
    };
    let ended = |r: &Taken| match r {
        Taken::Ended { outcome, .. } => outcome.clone(),
        other => panic!("{other:?}"),
    };
    // Unchanged: it starts; end it so the lock is free again.
    let (_, r) = take(Some("3.4.0")).await;
    let Taken::Started { run_id, .. } = r else {
        panic!("{r:?}")
    };
    fx.store().end_run(&run_id, "done", "test", t(30)).unwrap();
    // Another version below the target, and not installed: changed.
    let (b, r) = take(Some("3.4.1")).await;
    assert_eq!(ended(&r), CHANGED_SINCE_CLICK);
    let run = fx.store().item_run(&b, "i1").unwrap().unwrap();
    assert_eq!(run.state, "ended");
    // Review P244-C2: the text names neither the value read nor the
    // click's.
    let detail = run.detail.unwrap();
    assert!(
        !detail.contains("3.4.1") && !detail.contains("3.4.0"),
        "{detail}"
    );
    assert!(detail.contains("changed since the click"), "{detail}");
    let (_, r) = take(None).await;
    assert_eq!(ended(&r), CHANGED_SINCE_CLICK);
    // The target or newer: already up to date.
    let (_, r) = take(Some("3.5.0")).await;
    assert_eq!(ended(&r), ALREADY_UP_TO_DATE);
    let (_, r) = take(Some("3.6.0")).await;
    assert_eq!(ended(&r), ALREADY_UP_TO_DATE);
    // Six hours after the click: expired, nothing asked of the host.
    let before = transport.calls().len();
    fx.clock.advance(Duration::from_secs(6 * 3600));
    let (_, r) = take(Some("3.4.0")).await;
    assert_eq!(ended(&r), ud_store::EXPIRED_NOT_STARTED);
    assert_eq!(transport.calls().len(), before);
    // No lock is left held, and no command was ever admitted.
    assert!(fx.store().active_holds().unwrap().is_empty());
}

/// PLAN Task 28 Part B2d, second slice: a user-level item whose reader's
/// file root reads is never ended *already up to date* on the account's
/// read: it starts, asked to confirm it first; one whose version rests on
/// the account's own evidence ends there, saying so (the label). Below
/// the target, both start.
#[tokio::test]
async fn a_user_level_item_up_to_date_waits_for_the_root_read_or_is_labelled() {
    let fx = fx();
    let (transport, _) = fake_host(Script::default());
    let d = pre(&fx, &transport);
    let lk = locks("demo-local");
    let label = "on the account's own evidence, not confirmed as root: a reason";
    for (n, (class, installed)) in [
        (Ok(()), "3.5.0"),
        (Err(label.to_owned()), "3.5.0"),
        (Ok(()), "3.4.0"),
        (Err(label.to_owned()), "3.4.0"),
    ]
    .into_iter()
    .enumerate()
    {
        let batch = format!("pb-{}", n + 1);
        fx.f.click(&batch, t(10));
        let target = ItemTarget {
            batch_id: &batch,
            item: &fx.items[0],
            host: &fx.local,
            locks: &lk,
            scheme: Scheme::Debian,
            wrapper: None,
            user_version: Some(class.clone()),
            user_account: false,
        };
        let v = Some(installed.to_owned());
        let r = prestart::take_item(&d, &target, |_, _| async { Ok(v) })
            .await
            .unwrap();
        match (&class, installed, &r) {
            (
                Ok(()),
                "3.5.0",
                Taken::Started {
                    run_id,
                    confirm_up_to_date,
                    ..
                },
            ) => {
                assert!(*confirm_up_to_date, "{r:?}");
                fx.store().end_run(run_id, "done", "test", t(30)).unwrap();
            }
            (
                Err(_),
                "3.5.0",
                Taken::Ended {
                    outcome, detail, ..
                },
            ) => {
                assert_eq!(outcome, ALREADY_UP_TO_DATE);
                assert!(detail.contains(label), "{detail}");
            }
            (
                _,
                "3.4.0",
                Taken::Started {
                    run_id,
                    confirm_up_to_date,
                    ..
                },
            ) => {
                assert!(!*confirm_up_to_date, "{r:?}");
                fx.store().end_run(run_id, "done", "test", t(30)).unwrap();
            }
            _ => panic!("{class:?} {installed}: {r:?}"),
        }
    }
}

#[tokio::test]
async fn host_key_account_or_wrapper_difference_fails_before_any_command() {
    let fx = fx();
    let lk = locks("demo-remote");
    // A host key that is not the snapshot's.
    let refuse = FakeTransport::new(|_, _| Err(TransportError::HostKey));
    let d = pre(&fx, &refuse);
    fx.f.click("pb-1", t(10));
    let target = ItemTarget {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("host key")),
        "{r:?}"
    );
    // Another account answers.
    let other = FakeTransport::new(|_, _| out(0, "alice\n"));
    let d = pre(&fx, &other);
    fx.f.click("pb-2", t(10));
    let target = ItemTarget {
        batch_id: "pb-2",
        ..target
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("another account")),
        "{r:?}"
    );
    // The wrapper's SHA-256 differs from the snapshot's.
    let wrapper =
        FakeTransport::new(|_, _| out(0, "update-desk\n")).with_input_handler(|_, _, input| {
            answer(input, State::Unknown, Some("cd".repeat(32)), None)
        });
    let d = pre(&fx, &wrapper);
    fx.f.click("pb-3", t(10));
    let probe = ProbeKey;
    let target = ItemTarget {
        batch_id: "pb-3",
        wrapper: Some(prestart::WrapperCheck {
            signer: &probe,
            redactor: redactor(),
        }),
        ..target
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("wrapper")),
        "{r:?}"
    );
    // Review P226-C1: an older wrapper, the click's own bytes but not
    // sealing its answers (exit 0, the snapshot's SHA-256 in it), is not
    // read: not started, saying to run the install command again.
    let older =
        FakeTransport::new(|_, _| out(0, "update-desk\n")).with_input_handler(|_, _, input| {
            let mut plain = answer(input, State::Unknown, Some("ab".repeat(32)), None).unwrap();
            let line = plain.stdout.trim_end().to_owned();
            let body = &line[ud_root_proto::REPLY_PROTOCOL.len() + 66..];
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            plain.stdout = format!("{}\n", v["answer"]);
            Ok(plain)
        });
    let d = pre(&fx, &older);
    fx.f.click("pb-5", t(10));
    let target = ItemTarget {
        batch_id: "pb-5",
        ..target
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("run the install command again")),
        "{r:?}"
    );
    // With the snapshot's wrapper, it starts.
    let same =
        FakeTransport::new(|_, _| out(0, "update-desk\n")).with_input_handler(|_, _, input| {
            answer(input, State::Unknown, Some("ab".repeat(32)), None)
        });
    let d = pre(&fx, &same);
    fx.f.click("pb-4", t(10));
    let target = ItemTarget {
        batch_id: "pb-4",
        ..target
    };
    assert!(matches!(
        prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
            .await
            .unwrap(),
        Taken::Started { .. }
    ));
}

// ---------------------------------------------------------------------------
// Root commands, through the run gate.

fn redactor() -> Arc<Redactor> {
    Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)))
}

struct ProbeKey;

impl ud_adapters::capability::ProbeSigner for ProbeKey {
    fn sign_probe(
        &self,
        host_id: &str,
        id: &ud_adapters::root::RequestId,
    ) -> Option<Result<Signed, SignError>> {
        Some(ud_adapters::root::sign_probe_status(
            &KeyBytes(KEY),
            id,
            host_id,
            chrono::Utc::now(),
        ))
    }
}

/// The application's run gate over the fixture's store, with a test key.
struct GateSigner<'a> {
    store: &'a Store,
    clock: Arc<TestClock>,
}

impl RunSigner for GateSigner<'_> {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError> {
        under_current_run(self.store, scope, &msg, || {
            sign_run_message(&KeyBytes(KEY), &msg, scope, self.clock.now_utc())
        })
    }
}

/// The wrapper's answer to the message in `frame`, sealed for it as the
/// wrapper seals it (review P226-C1).
fn sealed(frame: &[u8], a: &Answer) -> Result<CmdOutput, TransportError> {
    let line = ud_root_proto::seal::seal_for(frame, &KEY, a).unwrap();
    out(0, &format!("{}\n", String::from_utf8(line).unwrap()))
}

fn answer(
    frame: &[u8],
    state: State,
    sha256: Option<String>,
    result: Option<ResultRecord>,
) -> Result<CmdOutput, TransportError> {
    let id = ud_root_proto::decode(frame, &KEY).unwrap().request_id;
    let a = Answer {
        wrapper: WrapperId {
            version: "1.0.0".into(),
            sha256,
        },
        test_hooks: false,
        accounts: None,
        separation: None,
        reply: Some(Reply {
            request_id: id,
            state,
            cancel_requested: false,
            submit_failed: false,
            result,
            output: None,
            outcome: None,
            nonce: None,
        }),
        refused: None,
    };
    sealed(frame, &a)
}

/// The claim nonce the fake wrappers answer an `act` with (review P229).
const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

/// The wrapper's sealed *claimed* answer to the `act` in `frame`, with
/// [`NONCE`] (review P229).
fn claimed(frame: &[u8]) -> Result<CmdOutput, TransportError> {
    let id = ud_root_proto::decode(frame, &KEY).unwrap().request_id;
    let a = Answer {
        wrapper: WrapperId {
            version: "1.0.0".into(),
            sha256: None,
        },
        test_hooks: false,
        accounts: None,
        separation: None,
        reply: Some(Reply {
            request_id: id,
            state: State::Claimed,
            cancel_requested: false,
            submit_failed: false,
            result: None,
            output: None,
            outcome: None,
            nonce: Some(NONCE.into()),
        }),
        refused: None,
    };
    sealed(frame, &a)
}

fn ended(service: &str) -> Option<ResultRecord> {
    Some(ResultRecord {
        service_result: service.into(),
        exit_code: Some("exited".into()),
        exit_status: Some("0".into()),
    })
}

/// A fake wrapper: `act` answers *claimed*, its `go` *started* (review
/// P229); each `status` and `cancel` is
/// answered by `next`, given the kind and how many came before, with a
/// short output file.
fn fake_wrapper(
    next: impl Fn(Kind, u32) -> (State, Option<ResultRecord>) + Send + Sync + 'static,
    on_act: impl Fn(&str) + Send + Sync + 'static,
) -> (FakeTransport, Arc<Mutex<Vec<Kind>>>) {
    wrapper(
        Box::new(move |k, n| {
            let (state, result) = next(k, n);
            Some((state, result, Some(b"applied\n".to_vec())))
        }),
        Box::new(on_act),
    )
}

fn apt_update() -> Update {
    Update::Apt {
        packages: vec!["demo-agent".into()],
    }
}

fn remote_scope<'a>(
    item: &'a ClickItem,
    run_id: &'a str,
    update: &'a Update,
    cap: &'a HostCapability,
) -> Scope<'a> {
    Scope {
        context: ud_adapters::root::Context::Run { run_id, item },
        update,
        capability: cap,
        installed: &[],
        covered: None,
        account_homes: None,
        upstream: None,
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    }
}

fn root_result(a: &CommandAnswer) -> &commands::RootResult {
    match a {
        CommandAnswer::Finished { result, .. } => match &**result {
            CommandResult::Root(r) => r,
            other => panic!("not a root command: {other:?}"),
        },
        other => panic!("not a finished root command: {other:?}"),
    }
}

#[tokio::test]
async fn root_command_ledger_first_then_signed_status_and_cancel_on_timeout() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let path = fx.f.dir.path().join("desk.db");
    let at_act: Arc<Mutex<Option<String>>> = Arc::default();
    let seen_act = at_act.clone();
    let clock = fx.clock.clone();
    let (transport, kinds) = fake_wrapper(
        move |k, n| match (k, n) {
            (Kind::Status, 1) => (State::Running, None),
            (Kind::Status, 2) => {
                clock.advance(Duration::from_secs(16 * 60));
                (State::Running, None)
            }
            (Kind::Cancel, _) => (State::StoppedAfterStart, ended("timeout")),
            _ => (State::Running, None),
        },
        move |id| {
            let c = rusqlite::Connection::open(&path).unwrap();
            *seen_act.lock().unwrap() = c
                .query_row(
                    "SELECT state FROM run_commands WHERE command_id = ?1 AND kind = 'root'",
                    [id],
                    |r| r.get(0),
                )
                .ok();
        },
    );
    let d = fx.deps(&transport);
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let rd = RootDeps { signer: &signer };
    let tg = RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        not_after: None,
        held: None,
    };
    let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
    let scope = remote_scope(&fx.items[1], RUN, &update, &cap);
    let a = commands::root_command(&d, &rd, &tg, &scope, "r1", Verb::AptRefresh, None, None)
        .await
        .unwrap();
    let r = root_result(&a);
    assert_eq!(r.state, "stopped_after_start");
    assert_eq!(r.stopped.as_deref(), Some("timeout"));
    assert_eq!(
        at_act.lock().unwrap().as_deref(),
        Some("running"),
        "the root command was in the ledger, by its request id, before the act"
    );
    assert_eq!(
        *kinds.lock().unwrap(),
        vec![
            Kind::Act,
            Kind::Go,
            Kind::Status,
            Kind::Status,
            Kind::Cancel
        ]
    );
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(row.state, "finished");
    assert_eq!(row.kind, ud_store::CommandKind::Root);
}

#[tokio::test]
async fn root_request_running_past_its_deadline_or_interrupted_is_uncertain() {
    for interrupted in [false, true] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let clock = fx.clock.clone();
        let (transport, _) = fake_wrapper(
            move |k, n| {
                if interrupted {
                    return (State::Interrupted, None);
                }
                if n == 1 {
                    clock.advance(Duration::from_secs(16 * 60));
                }
                let _ = k;
                // A cancel that cannot stop it: still running.
                (State::Running, None)
            },
            |_| {},
        );
        let d = fx.deps(&transport);
        let signer = GateSigner {
            store: fx.store(),
            clock: fx.clock.clone(),
        };
        let rd = RootDeps { signer: &signer };
        let tg = RunTarget {
            run_id: RUN,
            batch_id: "pb-1",
            item: &fx.items[1],
            host: &fx.remote,
            systemd: true,
            not_after: None,
            held: None,
        };
        let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
        let scope = remote_scope(&fx.items[1], RUN, &update, &cap);
        let a = commands::root_command(&d, &rd, &tg, &scope, "r1", Verb::AptRefresh, None, None)
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Uncertain { .. }),
            "interrupted {interrupted}: {a:?}"
        );
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
        assert_eq!(fx.store().active_holds().unwrap()[0].state, "quarantined");
    }
}

/// A root request whose every poll fails to reach the host ends uncertain
/// once its bound passes, and the reason says how the polls failed.
#[tokio::test]
async fn a_root_request_whose_polls_fail_names_how_they_failed() {
    let fx = fx();
    let clock = fx.clock.clone();
    let (a, kinds) = root_with_output(
        &fx,
        Box::new(move |_, _| {
            clock.advance(Duration::from_secs(60));
            None
        }),
    )
    .await;
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. }
            if reason.contains("could not be reached to establish whether the root request finished")
                && reason.contains("could not be reached (connect)")),
        "{a:?}"
    );
    assert!(kinds.contains(&Kind::Status), "{kinds:?}");
    assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
}

#[tokio::test]
async fn run_gate_signs_only_admitted_commands_of_a_running_run() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
    let item = &fx.items[1];
    let scope = remote_scope(item, RUN, &update, &cap);
    let req = |id: &str, verb: Verb| ud_adapters::root::ActRequest {
        id: ud_adapters::root::RequestId::parse(id).unwrap(),
        verb,
        effect_set: None,
        approval_id: None,
        origins: None,
        vector: None,
    };
    let refresh = req("aa000000000000000000000000000001", Verb::AptRefresh);
    let gate = |r: Result<Signed, SignError>| match r {
        Err(SignError::RunGate(why)) => why,
        other => panic!("{other:?}"),
    };
    // No run.
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &scope)).contains("unknown"));
    // Claimed, not started; then running, but nothing admitted.
    fx.store()
        .claim_run("pb-1", "i2", RUN, &[], &*fx.clock)
        .unwrap();
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &scope)).contains("no root command"));
    fx.store()
        .start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
        .unwrap();
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &scope)).contains("no root command"));
    // Admitted: exactly that request signs; another verb under its id
    // does not, nor does the same id under another item's scope.
    let admit = |id: &str, r: &ud_adapters::root::ActRequest, tool: &str| {
        let json = ud_adapters::root::ledger_request(r);
        fx.store()
            .admit_command_as(
                &ud_store::CommandCall {
                    run_id: RUN,
                    batch_id: "pb-1",
                    item,
                    send_to: SendTo {
                        host_id: "demo-remote",
                        destination: &item.destination,
                        login: Some("update-desk"),
                        login_key_id: &item.login_key_id,
                    },
                    tool_call_id: tool,
                    kind: ud_store::CommandKind::Root,
                    request_json: &json,
                    limit: chrono::Duration::minutes(15),
                    not_after: None,
                },
                id,
                &*fx.clock,
                None,
            )
            .unwrap()
    };
    admit("aa000000000000000000000000000001", &refresh, "r1");
    let deadline = fx
        .store()
        .command("aa000000000000000000000000000001")
        .unwrap()
        .unwrap()
        .deadline_at;
    // Review P229: no `go` before its `act` was signed.
    let go = RunMessage::Go {
        id: &refresh.id,
        nonce: NONCE,
        not_after: deadline,
    };
    assert!(gate(signer.sign_run(go, &scope)).contains("act was never signed"));
    let signed = signer.sign_run(RunMessage::Act(&refresh), &scope).unwrap();
    assert_eq!(signed.kind, Kind::Act);
    // A `go` that would outlive the command's deadline is refused.
    let beyond = RunMessage::Go {
        id: &refresh.id,
        nonce: NONCE,
        not_after: deadline + chrono::Duration::seconds(1),
    };
    assert!(gate(signer.sign_run(beyond, &scope)).contains("outlive"));
    // Its one `go`, recorded with its own expiry, capped (review P230-C1)
    // at the command's deadline; never a second.
    let started = signer.sign_run(go, &scope).unwrap();
    assert_eq!(started.kind, Kind::Go);
    assert_eq!(
        started.expires_at,
        (fx.clock.now_utc().timestamp() + 900).min(deadline.timestamp())
    );
    assert!(gate(signer.sign_run(go, &scope)).contains("go was signed already"));
    let bad = RunMessage::Go {
        id: &refresh.id,
        nonce: "not a nonce",
        not_after: deadline,
    };
    assert!(matches!(
        signer.sign_run(bad, &scope),
        Err(SignError::RunGate(_) | SignError::Invalid(_))
    ));
    let plan = req(
        "aa000000000000000000000000000001",
        Verb::AptPlan(vec!["demo-agent".into()]),
    );
    assert!(gate(signer.sign_run(RunMessage::Act(&plan), &scope)).contains("not the command"));
    let mut moved = item.clone();
    moved.target_version = "9.9.9".into();
    let other = remote_scope(&moved, RUN, &update, &cap);
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &other)).contains("click snapshot"));
    // A host command's id is not a root command.
    fx.store()
        .finish_command("aa000000000000000000000000000001", "{}", t(30))
        .unwrap();
    // Finished: no second act; a status still signs.
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &scope)).contains("not running"));
    let id = refresh.id.clone();
    assert!(
        signer
            .sign_run(
                RunMessage::Status {
                    id: &id,
                    output_from: None
                },
                &scope
            )
            .is_ok()
    );
    // Review P230-C1, the run gate's own rule, whatever the signer asks:
    // a `go` signed with its full 15 minutes, or too near the deadline, is
    // refused and not recorded.
    let third = req("aa000000000000000000000000000003", Verb::AptRefresh);
    admit("aa000000000000000000000000000003", &third, "r3");
    signer.sign_run(RunMessage::Act(&third), &scope).unwrap();
    let deadline3 = fx
        .store()
        .command("aa000000000000000000000000000003")
        .unwrap()
        .unwrap()
        .deadline_at;
    let go3 = RunMessage::Go {
        id: &third.id,
        nonce: NONCE,
        not_after: deadline3,
    };
    // A minute on, a full 15-minute `go` would outlive the deadline.
    fx.clock.advance(Duration::from_secs(60));
    let full = ud_adapters::root::under_current_run(fx.store(), &scope, &go3, || {
        ud_adapters::root::sign_go(
            &KeyBytes(KEY),
            &third.id,
            NONCE,
            deadline3 + chrono::Duration::hours(1),
            &scope,
            fx.clock.now_utc(),
        )
    });
    assert!(gate(full).contains("deadline leaves no time"));
    fx.clock.advance(Duration::from_secs(
        14 * 60 - ud_root_proto::GO_MIN_LIFETIME_SECS as u64 + 1,
    ));
    assert!(matches!(
        signer.sign_run(go3, &scope),
        Err(SignError::PastDeadline)
    ));
    let c = db(&fx);
    let gos: i64 = c
        .query_row(
            "SELECT count(*) FROM signed_gos WHERE command_id = 'aa000000000000000000000000000003'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(gos, 0, "no go recorded for the late command");
    fx.store()
        .finish_command("aa000000000000000000000000000003", "{}", t(30))
        .unwrap();
    // Uncertain: status and cancel sign, no act does.
    let second = req("aa000000000000000000000000000002", Verb::AptRefresh);
    admit("aa000000000000000000000000000002", &second, "r2");
    fx.store()
        .command_uncertain("aa000000000000000000000000000002", "test", t(31))
        .unwrap();
    assert!(gate(signer.sign_run(RunMessage::Act(&second), &scope)).contains("not running"));
    let id2 = second.id.clone();
    // Nor a `go` (review P229): it starts the request.
    let go2 = RunMessage::Go {
        id: &id2,
        nonce: NONCE,
        not_after: deadline,
    };
    assert!(gate(signer.sign_run(go2, &scope)).contains("not running"));
    for msg in [
        RunMessage::Status {
            id: &id2,
            output_from: None,
        },
        RunMessage::Cancel {
            id: &id2,
            output_from: None,
        },
    ] {
        assert!(signer.sign_run(msg, &scope).is_ok());
    }
    // A newer enrolment record makes the scope stale, before the run gate.
    let mut e = click_remote_enrolment(40);
    e.capability.clock_offset_ms = 500;
    e.exploration_roots.push("/srv/example".into());
    assert_eq!(fx.store().record_host_enrolment(&e).unwrap(), 2);
    assert!(matches!(
        signer.sign_run(
            RunMessage::Status {
                id: &id2,
                output_from: None
            },
            &scope
        ),
        Err(SignError::StaleHostScope(_))
    ));
    // A check's scope is never a run's.
    let check = Scope {
        context: ud_adapters::root::Context::Check {
            check_id: "c1",
            host_id: "demo-remote",
            record_id: "demo-agent",
            enrolment_rev: 2,
        },
        ..remote_scope(item, RUN, &update, &cap)
    };
    assert!(gate(signer.sign_run(RunMessage::Act(&refresh), &check)).contains("not a run"));
}

// ---------------------------------------------------------------------------
// The 5.7 invariants, on the ledger.

use ud_store::faults::{FileFault, FileWatch};

/// Runs one account command on its own thread and runtime, while the test
/// thread holds or fails the ledger's commit.
fn run_on_thread(fx: &Fx, transport: &FakeTransport, tool: &'static str) -> bool {
    std::thread::scope(|s| {
        s.spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let d = fx.deps(transport);
                commands::host_command(&d, &fx.target(RUN, "pb-1", true), tool, "true")
                    .await
                    .is_ok()
            })
        })
        .join()
        .unwrap()
    })
}

#[test]
fn ledger_dispatch_waits_for_commit() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, host) = fake_host(Script::default());
    let w = FileWatch::new(fx.f.dir.path(), b"call-held-commit", FileFault::HoldSync);
    std::thread::scope(|s| {
        let h = s.spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let d = fx.deps(&transport);
                commands::host_command(
                    &d,
                    &fx.target(RUN, "pb-1", true),
                    "call-held-commit",
                    "true",
                )
                .await
                .unwrap()
            })
        });
        assert!(
            w.wait_held(Duration::from_secs(60)),
            "the commit was reached"
        );
        // Held: the row is not committed, and nothing reached the host.
        assert!(transport.calls().is_empty());
        let n: i64 = db(&fx)
            .query_row("SELECT count(*) FROM run_commands", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        w.release();
        let a = h.join().unwrap();
        assert!(host_result(&a).succeeded());
    });
    assert_eq!(count(&host, Op::Launch), 1);
    assert_eq!(fx.store().run_commands(RUN).unwrap().len(), 1);
}

#[test]
fn ledger_failed_commit_sends_nothing() {
    for fault in [FileFault::FailWrite, FileFault::FailSync] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let (transport, _) = fake_host(Script::default());
        let w = FileWatch::new(fx.f.dir.path(), b"call-failed-commit", fault);
        let ok = run_on_thread(&fx, &transport, "call-failed-commit");
        assert_eq!(w.injected(), 1, "{fault:?}: the fault was reached");
        assert!(!ok, "{fault:?}: the failure was reported");
        assert!(transport.calls().is_empty(), "{fault:?}: nothing was sent");
        drop(w);
        let n: i64 = db(&fx)
            .query_row("SELECT count(*) FROM run_commands", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{fault:?}");
    }
}

#[tokio::test]
async fn ledger_quarantine_survives_restart() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.f.click("pb-2", t(11));
    fx.start("pb-1", 0, RUN);
    // The unit is gone without a result file: uncertain.
    let lost = FakeTransport::new(|_, argv| {
        let (o, _) = op(argv);
        match o {
            Op::Launch => out(0, ""),
            Op::Poll => out(
                0,
                "LoadState=not-found\nActiveState=inactive\nSubState=dead\nControlGroup=\n\
                 unit=ok\ndir=yes\noutput=yes\nend=1\n",
            ),
            _ => out(0, "end=1\n"),
        }
    });
    let a = commands::host_command(&fx.deps(&lost), &fx.target(RUN, "pb-1", true), "c1", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("without a result")),
        "{a:?}"
    );
    let Fx {
        f: ClickFixture { dir, store, .. },
        clock,
        items,
        ..
    } = fx;
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    let holds = store.active_holds().unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(
        (holds[0].resource.as_str(), holds[0].state.as_str()),
        (LOCK_LOCAL, "quarantined")
    );
    assert_eq!(store.run(RUN).unwrap().unwrap().state, "uncertain");
    // After the restart: the same account's item in another batch waits,
    // and the uncertain run admits nothing.
    assert_eq!(
        store.claim_run("pb-2", "i1", RUN_B, &[], &*clock).unwrap(),
        RunClaim::Waiting {
            resource: LOCK_LOCAL.into(),
            quarantined: true
        }
    );
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &items[0],
        send_to: SendTo {
            host_id: "demo-local",
            destination: &items[0].destination,
            login: None,
            login_key_id: &items[0].login_key_id,
        },
        tool_call_id: "c2",
        kind: ud_store::CommandKind::Host,
        request_json: "{}",
        limit: chrono::Duration::minutes(15),
        not_after: None,
    };
    assert_eq!(
        store
            .admit_command_as(&call, "bb000000000000000000000000000001", &*clock, None)
            .unwrap(),
        ud_store::CommandAdmission::Refused(CommandRefusal::OutsideRun {
            state: "uncertain".into()
        })
    );
}

// ---------------------------------------------------------------------------
// Review P202-C2: where a command goes.

fn target_on<'a>(fx: &'a Fx, host: &'a HostSpec) -> RunTarget<'a> {
    RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        host,
        systemd: true,
        not_after: None,
        held: None,
    }
}

/// Changing only `RunTarget::host` (another address, port, host, an SSH
/// login for another account, a local card) is refused before anything is
/// written or sent; so is a host whose current record no longer holds the
/// click's host key or destination. The card itself runs as the item's
/// account, derived from it.
#[tokio::test]
async fn command_to_another_destination_than_the_click_refused_before_anything_is_sent() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (transport, host) = fake_host(Script::default());
    let d = fx.deps(&transport);
    let other_host = HostSpec::ssh(
        "demo-local",
        "demo-local",
        "update-desk",
        "demo-remote.example",
        Some(22),
        None,
    )
    .unwrap();
    let alice_login = fx.remote.login_as("alice").unwrap();
    let cards = [
        (remote_card("other.example", 22, "update-desk"), "address"),
        (
            remote_card("demo-remote.example", 2222, "update-desk"),
            "port",
        ),
        (alice_login, "an SSH login for another account"),
        (
            HostSpec::ssh(
                "demo-remote",
                "demo-remote",
                "alice",
                "demo-remote.example",
                Some(22),
                None,
            )
            .unwrap(),
            "a card whose only login is another account",
        ),
        (other_host, "another host"),
        (
            HostSpec::local("demo-remote", "demo-remote").unwrap(),
            "a local card",
        ),
    ];
    for (card, what) in &cards {
        let a = commands::host_command(&d, &target_on(&fx, card), "c1", "true")
            .await
            .unwrap();
        assert!(
            matches!(
                &a,
                CommandAnswer::Refused(
                    CommandRefusal::OtherDestination(_) | CommandRefusal::OtherHost
                )
            ),
            "{what}: {a:?}"
        );
    }
    assert!(transport.calls().is_empty(), "nothing was sent");
    assert!(fx.store().run_commands(RUN).unwrap().is_empty());
    // The card: the command runs as its `update-desk` login.
    let a = commands::host_command(&d, &target_on(&fx, &fx.remote), "c1", "true")
        .await
        .unwrap();
    assert!(host_result(&a).succeeded(), "{a:?}");
    assert!(transport.calls().iter().all(|(h, _)| h == "demo-remote"));
    // The host's recorded key is re-enrolled: refused.
    let key = |fp: &str| HostKey {
        fingerprint: fp.into(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(30),
    };
    fx.store()
        .set_host_key(
            "demo-remote",
            &key("SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"),
        )
        .unwrap();
    let a = commands::host_command(&d, &target_on(&fx, &fx.remote), "c2", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
            if why.contains("host key")),
        "{a:?}"
    );
    fx.store()
        .set_host_key("demo-remote", &key(CLICK_FP))
        .unwrap();
    // A newer enrolment record with another destination: refused.
    let mut e = click_remote_enrolment(40);
    e.destination = ud_core::enrolment::Destination::Ssh {
        address: "demo-remote.example".into(),
        port: 2222,
    };
    fx.store().record_host_enrolment(&e).unwrap();
    let a = commands::host_command(&d, &target_on(&fx, &fx.remote), "c3", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
            if why.contains("current record")),
        "{a:?}"
    );
    assert_eq!(count(&host, Op::Launch), 1);
    assert_eq!(fx.store().run_commands(RUN).unwrap().len(), 1);
}

/// The pre-start checks derive their login the same way, and a card that
/// does not reach the click's destination ends the item before anything
/// is sent.
#[tokio::test]
async fn prestart_checks_the_destination_before_it_sends() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    let (transport, _) = fake_host(Script::default());
    let d = pre(&fx, &transport);
    let lk = locks("demo-remote");
    let card = remote_card("demo-remote.example", 2222, "update-desk");
    let target = ItemTarget {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &card,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("destination")),
        "{r:?}"
    );
    assert!(transport.calls().is_empty());
    assert!(fx.store().active_holds().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Reviews P202-C3, C5, C6, C8 through the fake host.

/// Review P202-C3: an inactive or failed unit with a result file whose
/// control group still holds a process is not finished; the desk waits,
/// bounded, and the item becomes uncertain without its output being read.
#[tokio::test]
async fn inactive_or_failed_unit_with_a_surviving_process_is_uncertain() {
    for state in ["inactive", "failed"] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let clock = fx.clock.clone();
        let (transport, host) = fake_host(Script {
            exit_after: Some((1, ("exit-code".into(), "exited".into(), "1".into()))),
            leftover: 1,
            exit_state: state,
            stop_ends: None,
            on_poll: Some(Box::new(move |n| {
                if n == 3 {
                    clock.advance(Duration::from_secs(6 * 60));
                }
            })),
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "make")
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("remain")),
            "{state}: {a:?}"
        );
        assert_eq!(count(&host, Op::Output), 0, "{state}: not finished");
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
    }
}

/// Review P202-C5: the reading that first sees the unit gone, or the
/// session empty, may not show the result yet; the next does, and the
/// command finishes normally.
#[tokio::test]
async fn result_written_as_the_command_ends_is_not_uncertain() {
    for systemd in [true, false] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let (transport, host) = fake_host(Script {
            systemd,
            result_late: true,
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", systemd), "c1", "true")
            .await
            .unwrap();
        assert!(host_result(&a).succeeded(), "systemd {systemd}: {a:?}");
        assert!(count(&host, Op::Poll) >= 2);
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "running");
    }
}

/// Review P202-C6: polls keep answering that the command runs while every
/// stop fails; the desk does not poll forever. Likewise a session whose
/// leftover processes cannot be stopped.
#[tokio::test]
async fn failing_stops_with_successful_polls_end_uncertain() {
    for systemd in [true, false] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let clock = fx.clock.clone();
        let (transport, host) = fake_host(Script {
            systemd,
            exit_after: None,
            stop_fails: true,
            on_poll: Some(Box::new(move |n| match n {
                1 => clock.advance(Duration::from_secs(16 * 60)),
                3 => clock.advance(Duration::from_secs(6 * 60)),
                _ => {}
            })),
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", systemd), "c1", "sleep 3600")
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Uncertain { .. }),
            "systemd {systemd}: {a:?}"
        );
        assert!(count(&host, Op::Stop) >= 2, "the stop was retried");
        assert!(count(&host, Op::Poll) <= 6, "bounded");
    }
    // Leftover processes of a session that exited, with failing stops.
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let clock = fx.clock.clone();
    let (transport, host) = fake_host(Script {
        systemd: false,
        leftover: 1,
        stop_fails: true,
        on_poll: Some(Box::new(move |n| {
            if n == 2 {
                clock.advance(Duration::from_secs(6 * 60));
            }
        })),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", false), "c1", "daemon")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("remains")),
        "{a:?}"
    );
    assert!(count(&host, Op::Stop) >= 1);
}

/// Review P202-C8: the output is redacted by its saved keys' spans before
/// it is cut, and a cut output withholds the redactor's holdback before
/// the cut, so no prefix of a secret crossing the limit is kept.
#[tokio::test]
async fn account_output_cut_never_shows_a_secret_crossing_the_limit() {
    let limit = commands::COMMAND_OUTPUT_LIMIT;
    for before_cut in [1, 6, 20, 31, 40, 300] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let output = format!(
            "{}{SECRET}\n{}",
            "a".repeat(limit - before_cut),
            "b".repeat(1000)
        );
        let (transport, _) = fake_host(Script {
            output,
            ..Script::default()
        });
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "cat log")
            .await
            .unwrap();
        let h = host_result(&a);
        assert!(h.output_truncated, "{before_cut}");
        assert!(!h.output.contains(&SECRET[..4]), "{before_cut}");
        assert!(h.output_withheld_bytes > 0, "{before_cut}");
        assert!(h.output.len() <= limit, "{before_cut}");
        let stored = &fx.store().run_commands(RUN).unwrap()[0];
        assert!(
            !stored
                .result_json
                .as_deref()
                .unwrap()
                .contains(&SECRET[..4])
        );
    }
    // Not cut: the whole output, the secret redacted, nothing withheld.
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (transport, _) = fake_host(Script {
        output: format!("token {SECRET} end\n"),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "cat log")
        .await
        .unwrap();
    let h = host_result(&a);
    assert_eq!(h.output, "token [REDACTED] end\n");
    assert!(!h.output_truncated);
    assert_eq!(h.output_withheld_bytes, 0);
}

// ---------------------------------------------------------------------------
// Reviews P202-C3, C4, C5: the real poll scripts, run by `sh` under a
// temporary home, with stand-in programs first on the `PATH`.

struct Sandbox {
    dir: tempfile::TempDir,
}

const SANDBOX_ID: &str = "00112233445566778899aabbccddeeff";

impl Sandbox {
    fn new() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        Sandbox { dir }
    }

    fn home(&self) -> std::path::PathBuf {
        self.dir.path().join("home")
    }

    /// The command's directory, with its output file.
    fn cmd_dir(&self) -> std::path::PathBuf {
        let d = self.home().join(commands::STATE_DIR).join(SANDBOX_ID);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("output"), "out\n").unwrap();
        d
    }

    fn result(&self) {
        std::fs::write(self.cmd_dir().join("result"), "success\nexited\n0\n").unwrap();
    }

    /// A stand-in program `name` running `body` under `/bin/sh`.
    fn tool(&self, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.dir.path().join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn untool(&self, name: &str) {
        let _ = std::fs::remove_file(self.dir.path().join("bin").join(name));
    }

    /// Runs `argv` (`sh -c <script> sh ...`) as the transport would.
    fn run(&self, argv: &[String]) -> String {
        let out = std::process::Command::new("/bin/sh")
            .args(&argv[1..])
            .env_clear()
            .env("HOME", self.home())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display()),
            )
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    fn poll(&self, systemd: bool) -> Option<commands::Reading> {
        commands::read_poll(
            &self.run(&commands::poll_argv(systemd, SANDBOX_ID)),
            systemd,
        )
    }
}

/// Review P202-C3: the unit is gone only when not loaded, or inactive or
/// failed with an empty control group; `systemctl` failing, or leaving out
/// a property, concludes nothing.
#[test]
fn unit_poll_requires_an_empty_control_group() {
    let sb = Sandbox::new();
    sb.result();
    let show = |props: &str| format!("printf '{props}'");
    for (body, gone) in [
        (
            show(
                "LoadState=loaded\\nActiveState=failed\\nSubState=failed\\nControlGroup=/user.slice/ud-cmd.service\\n",
            ),
            Some(false),
        ),
        (
            show(
                "LoadState=loaded\\nActiveState=inactive\\nSubState=dead\\nControlGroup=/user.slice/ud-cmd.service\\n",
            ),
            Some(false),
        ),
        (
            show(
                "LoadState=loaded\\nActiveState=active\\nSubState=running\\nControlGroup=/user.slice/ud-cmd.service\\n",
            ),
            Some(false),
        ),
        (
            show("LoadState=loaded\\nActiveState=failed\\nSubState=failed\\nControlGroup=\\n"),
            Some(true),
        ),
        (
            show("LoadState=not-found\\nActiveState=inactive\\nSubState=dead\\nControlGroup=\\n"),
            Some(true),
        ),
        (
            show("LoadState=loaded\\nActiveState=inactive\\nSubState=dead\\n"),
            None,
        ),
        (
            "printf 'LoadState=loaded\\nActiveState=inactive\\nControlGroup=\\n'; exit 1"
                .to_owned(),
            None,
        ),
        ("exit 1".to_owned(), None),
    ] {
        sb.tool("systemctl", &body);
        let r = sb.poll(true).expect(&body);
        assert_eq!(r.gone, gone, "{body}");
        assert!(r.result.is_some() && r.dir && r.output, "{body}");
    }
}

/// Review P202-C4: a process count is published only from a listing that
/// succeeded and parsed; a failing `ps` (even one that printed a listing),
/// a garbled listing, an empty one, or a failing `awk`, reads as not
/// established.
#[test]
fn session_poll_counts_only_from_a_listing_that_succeeded() {
    let sb = Sandbox::new();
    let d = sb.cmd_dir();
    sb.result();
    std::fs::write(d.join("pid"), "4242").unwrap();
    for (ps, procs) in [
        ("printf '  4242\\n 4242\\n   1\\n'", Some(2)),
        ("printf '   1\\n  77\\n'", Some(0)),
        ("printf '  4242\\n'; exit 1", None),
        ("exit 1", None),
        ("printf 'abc\\n'", None),
        ("printf '4242 x\\n'", None),
        ("printf ''", None),
    ] {
        sb.tool("ps", ps);
        let r = sb.poll(false).expect(ps);
        assert_eq!(r.procs, procs, "{ps}");
        assert!(r.result.is_some(), "{ps}");
    }
    sb.tool("ps", "printf '  4242\\n'");
    sb.tool("awk", "exit 2");
    assert_eq!(sb.poll(false).unwrap().procs, None, "a failing awk");
    sb.untool("awk");
    // The host's own `ps`: a live process group, then one with no process.
    sb.untool("ps");
    let mut child = {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .process_group(0)
            .spawn()
            .unwrap()
    };
    std::fs::write(d.join("pid"), child.id().to_string()).unwrap();
    let live = sb.poll(false).unwrap().procs;
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(live.is_some_and(|n| n >= 1), "{live:?}");
    std::fs::write(d.join("pid"), "999999999").unwrap();
    assert_eq!(sb.poll(false).unwrap().procs, Some(0));
}

/// Review P202-C5: each script reads the unit or the session before the
/// files, so a result written just before that read is seen in the same
/// poll (a stand-in `systemctl` or `ps` writes it, then answers that the
/// command is gone).
#[test]
fn poll_scripts_read_the_unit_or_session_before_the_files() {
    let sb = Sandbox::new();
    let d = sb.cmd_dir();
    let write_result = format!(
        "printf 'success\\nexited\\n0\\n' > '{}'",
        d.join("result").display()
    );
    sb.tool(
        "systemctl",
        &format!(
            "{write_result}\nprintf 'LoadState=not-found\\nActiveState=inactive\\nSubState=dead\\nControlGroup=\\n'"
        ),
    );
    let out = sb.run(&commands::poll_argv(true, SANDBOX_ID));
    assert!(
        out.find("unit=ok").unwrap() < out.find("dir=").unwrap(),
        "{out}"
    );
    let r = commands::read_poll(&out, true).unwrap();
    assert_eq!(r.gone, Some(true));
    assert_eq!(
        r.result,
        Some(("success".into(), Some("exited".into()), Some("0".into())))
    );
    std::fs::remove_file(d.join("result")).unwrap();
    std::fs::write(d.join("pid"), "4242").unwrap();
    sb.tool("ps", &format!("{write_result}\nprintf '   1\\n'"));
    let r = sb.poll(false).unwrap();
    assert_eq!(r.procs, Some(0));
    assert_eq!(
        r.result,
        Some(("success".into(), Some("exited".into()), Some("0".into())))
    );
}

/// Review P202-C4, end to end: a session whose process listing keeps
/// failing is never taken for empty; the desk stops it at its deadline and
/// the item becomes uncertain, bounded.
#[tokio::test]
async fn failing_process_listing_through_the_real_script_ends_uncertain() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let sb = Arc::new(Sandbox::new());
    sb.tool("ps", "printf '  999999999\\n'; exit 1");
    let polls = Arc::new(Mutex::new(0u32));
    let (s, p, clock) = (sb.clone(), polls.clone(), fx.clock.clone());
    let transport = FakeTransport::new(move |_, argv| {
        let (o, id) = op(argv);
        match o {
            Op::Launch => {
                // As the launcher would leave it once the command exited.
                let d = s.home().join(commands::STATE_DIR).join(&id);
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("output"), "done\n").unwrap();
                std::fs::write(d.join("pid"), "999999999").unwrap();
                std::fs::write(d.join("result"), "success\nexited\n0\n").unwrap();
                out(0, "started\n")
            }
            Op::Poll => {
                let mut n = p.lock().unwrap();
                *n += 1;
                match *n {
                    1 => clock.advance(Duration::from_secs(16 * 60)),
                    3 => clock.advance(Duration::from_secs(6 * 60)),
                    _ => {}
                }
                out(0, &s.run(argv))
            }
            Op::Stop => out(0, "end=1\n"),
            Op::Output => out(0, &s.run(argv)),
            _ => Err(TransportError::Refused("unexpected".into())),
        }
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", false), "c1", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("established")),
        "{a:?}"
    );
    assert!(*polls.lock().unwrap() <= 6);
    // With the host's own `ps` and no process left in the group, the same
    // command, in another fixture, finishes, its output read by the real
    // script.
    sb.untool("ps");
    let again = crate::fx();
    again.f.click("pb-1", t(10));
    again.start("pb-1", 0, RUN);
    let d = again.deps(&transport);
    let a = commands::host_command(&d, &again.target(RUN, "pb-1", false), "c1", "true")
        .await
        .unwrap();
    let h = host_result(&a);
    assert!(h.succeeded(), "{h:?}");
    assert_eq!(h.output, "done\n");
}

// ---------------------------------------------------------------------------
// Review P202-C7: a root command's output.

/// A wrapper with an output file: `next(kind, n)` answers the n-th
/// `status` or `cancel` (`None`: the connection drops) with a state, a
/// result and the file's content then (`None`: no file).
type RootNext =
    dyn Fn(Kind, u32) -> Option<(State, Option<ResultRecord>, Option<Vec<u8>>)> + Send + Sync;

type OnAct = dyn Fn(&str) + Send + Sync;

fn wrapper(next: Box<RootNext>, on_act: Box<OnAct>) -> (FakeTransport, Arc<Mutex<Vec<Kind>>>) {
    let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
    let s = seen.clone();
    let n = Arc::new(Mutex::new(0u32));
    let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
        .with_input_handler(move |_, argv, input| {
            assert_eq!(argv, ud_adapters::root::sudo_argv());
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            s.lock().unwrap().push(m.kind);
            // Review P229: the `act` claims, its `go` starts.
            if m.kind == Kind::Act {
                on_act(&m.request_id);
                return claimed(input);
            }
            if m.kind == Kind::Go {
                assert_eq!(m.nonce.as_deref(), Some(NONCE));
                return answer(input, State::Started, None, None);
            }
            let mut c = n.lock().unwrap();
            *c += 1;
            let Some((state, result, file)) = next(m.kind, *c) else {
                return Err(TransportError::Connect("connection reset".into()));
            };
            let output = m.output_from.zip(file).map(|(from, f)| {
                let start = (from as usize).min(f.len());
                let end = f.len().min(start + ud_root_proto::MAX_OUTPUT_BYTES);
                ud_root_proto::Output {
                    from,
                    bytes: ud_root_proto::message::hex_encode(&f[start..end]),
                    total: f.len() as u64,
                }
            });
            let a = Answer {
                wrapper: WrapperId {
                    version: "1.0.0".into(),
                    sha256: Some("ab".repeat(32)),
                },
                test_hooks: false,
                accounts: None,
                separation: None,
                reply: Some(Reply {
                    request_id: m.request_id.clone(),
                    state,
                    cancel_requested: false,
                    submit_failed: false,
                    result,
                    output,
                    outcome: None,
                    nonce: None,
                }),
                refused: None,
            };
            sealed(input, &a)
        });
    (t, seen)
}

/// Runs one root command of item `i2` against `next`.
async fn root_with_output(fx: &Fx, next: Box<RootNext>) -> (CommandAnswer, Vec<Kind>) {
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (transport, kinds) = wrapper(next, Box::new(|_| {}));
    let d = fx.deps(&transport);
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let rd = RootDeps { signer: &signer };
    let tg = RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        not_after: None,
        held: None,
    };
    let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
    let scope = remote_scope(&fx.items[1], RUN, &update, &cap);
    let a = commands::root_command(&d, &rd, &tg, &scope, "r1", Verb::AptRefresh, None, None)
        .await
        .unwrap();
    let k = kinds.lock().unwrap().clone();
    (a, k)
}

fn lines(bytes: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(bytes + 16);
    let mut i = 0;
    while v.len() < bytes {
        v.extend_from_slice(format!("line {i:06}\n").as_bytes());
        i += 1;
    }
    v.truncate(bytes);
    v
}

/// The first terminal answer carries one chunk; the desk asks for the rest
/// before it records the command, and records what it withheld.
#[tokio::test]
async fn root_output_is_read_in_full_before_the_command_is_recorded() {
    let fx = fx();
    let file = lines(100 * 1024);
    let f = file.clone();
    let (a, kinds) = root_with_output(
        &fx,
        Box::new(move |_, _| Some((State::Ended, ended("success"), Some(f.clone())))),
    )
    .await;
    let r = root_result(&a);
    assert_eq!(r.state, "ended");
    assert!(!r.output_truncated);
    assert_eq!(r.output_bytes, Some(file.len() as u64));
    assert_eq!(r.output.len() + r.output_withheld_bytes, file.len());
    assert!(r.output_withheld_bytes > 0, "the redactor's holdback");
    assert!(file.starts_with(r.output.as_bytes()));
    assert!(
        kinds.iter().filter(|k| **k == Kind::Status).count() >= 2,
        "{kinds:?}"
    );
}

/// Output past the command's limit, accumulating over running polls: the
/// desk receives 256 KiB, asks for no more, and marks it truncated.
#[tokio::test]
async fn root_output_past_the_limit_is_kept_to_it_and_marked() {
    let fx = fx();
    let file = lines(300 * 1024);
    let f = file.clone();
    let (a, kinds) = root_with_output(
        &fx,
        Box::new(move |_, n| {
            let state = if n < 8 { State::Running } else { State::Ended };
            Some((state, ended("success"), Some(f.clone())))
        }),
    )
    .await;
    let r = root_result(&a);
    assert!(r.output_truncated, "{r:?}");
    assert_eq!(r.output_bytes, Some(file.len() as u64));
    assert_eq!(
        r.output.len() + r.output_withheld_bytes,
        commands::COMMAND_OUTPUT_LIMIT
    );
    assert!(kinds.len() >= 9, "{kinds:?}");
}

/// A started request with no output file, output that stops continuing
/// what the desk holds, or a host that stops answering while the rest is
/// read, is uncertain; a request cancelled before it started needs none.
#[tokio::test]
async fn root_output_missing_discontinuous_or_unread_is_uncertain() {
    let cases: Vec<(&str, Box<RootNext>)> = vec![
        (
            "missing",
            Box::new(|_, _| Some((State::Ended, ended("success"), None))),
        ),
        (
            "does not continue",
            Box::new(|_, n| {
                let mut f = lines(100 * 1024);
                // Inside the overlap the desk asks for again.
                if n > 1 {
                    f[65_000] = b'#';
                }
                let state = if n == 1 { State::Running } else { State::Ended };
                Some((state, ended("success"), Some(f)))
            }),
        ),
        (
            "reached",
            Box::new(|_, n| {
                (n == 1).then(|| (State::Ended, ended("success"), Some(lines(100 * 1024))))
            }),
        ),
    ];
    for (why, next) in cases {
        let fx = fx();
        let (a, _) = root_with_output(&fx, next).await;
        assert!(
            matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains(why)),
            "{why}: {a:?}"
        );
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
    }
    let fx = fx();
    let (a, _) = root_with_output(
        &fx,
        Box::new(|_, _| Some((State::CancelledBeforeStart, None, None))),
    )
    .await;
    assert_eq!(root_result(&a).state, "cancelled_before_start");
}

// ---------------------------------------------------------------------------
// Review P204.

/// Review P204-C1: a running reply reports an existing, empty output
/// file; the file then disappears before the terminal reply. The command
/// must not finish without its required output file. An empty file that
/// is still there at the end finishes it.
#[tokio::test]
async fn root_empty_output_file_that_disappears_is_uncertain() {
    let fx = fx();
    let (a, _) = root_with_output(
        &fx,
        Box::new(|_, n| {
            Some(if n == 1 {
                (State::Running, None, Some(Vec::new()))
            } else {
                (State::Ended, ended("success"), None)
            })
        }),
    )
    .await;
    assert!(matches!(&a, CommandAnswer::Uncertain { .. }), "{a:?}");
    assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
    // The empty file still there at the end.
    let fx = self::fx();
    let (a, _) = root_with_output(
        &fx,
        Box::new(|_, n| {
            Some(if n == 1 {
                (State::Running, None, Some(Vec::new()))
            } else {
                (State::Ended, ended("success"), Some(Vec::new()))
            })
        }),
    )
    .await;
    let r = root_result(&a);
    assert_eq!((r.state.as_str(), r.output.as_str()), ("ended", ""));
    assert_eq!(r.output_bytes, Some(0));
}

/// A synthetic OpenSSH public key line (not a real key).
fn synthetic_pub(blob_b64: &str) -> String {
    format!("ssh-ed25519 {blob_b64} demo@example.invalid\n")
}

/// Item `i2` of `items` in batch `pb-1`'s run, sent through `host`.
fn on_card<'a>(items: &'a [ClickItem], host: &'a HostSpec) -> RunTarget<'a> {
    RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &items[1],
        host,
        systemd: true,
        not_after: None,
        held: None,
    }
}

/// Review P204-C2: only the identity file of the card's login changes;
/// address, port, account and host id stay. The login's key id is
/// derived as the capability probe derives it and must be the click's,
/// at admission and before the pre-start checks send anything.
#[tokio::test]
async fn identity_only_substitution_refused_before_anything_is_sent() {
    let fx = fx();
    let keys = tempfile::Builder::new()
        .prefix("udpi-keys")
        .tempdir()
        .unwrap();
    let card = |name: &str, blob: &str| {
        std::fs::write(keys.path().join(format!("{name}.pub")), synthetic_pub(blob)).unwrap();
        // A stand-in private key file (review P206-C2): never read.
        std::fs::write(keys.path().join(name), "synthetic\n").unwrap();
        HostSpec::ssh(
            "demo-remote",
            "demo-remote",
            "update-desk",
            "demo-remote.example",
            Some(22),
            Some(keys.path().join(name).to_str().unwrap()),
        )
        .unwrap()
        .with_accounts(&[("alice", None)])
        .unwrap()
    };
    // Base64 of "synthetic-key-a" and "synthetic-key-b".
    let card_a = card("id_a", "c3ludGhldGljLWtleS1h");
    let card_b = card("id_b", "c3ludGhldGljLWtleS1i");
    let key_a = ud_adapters::capability::login_key_id(&card_a).unwrap();
    let key_b = ud_adapters::capability::login_key_id(&card_b).unwrap();
    assert_ne!(key_a, key_b);
    // The host enrolled with key A for its dedicated account, and a click
    // that saw it.
    let mut e = click_remote_enrolment(5);
    for a in &mut e.accounts {
        if a.name == "update-desk" {
            a.login_key_id = key_a.clone();
        }
    }
    let rev = fx.store().record_host_enrolment(&e).unwrap();
    let mut items = fx.items.clone();
    items[1].login_key_id = key_a.clone();
    items[1].enrolment_rev = rev;
    for batch in ["pb-1", "pb-2"] {
        fx.store()
            .insert_click_snapshot(&ud_core::click::ClickSnapshot {
                batch_id: batch.into(),
                click_id: format!("click-{batch}"),
                created_at: t(10),
                items: items.clone(),
            })
            .unwrap();
    }
    fx.start("pb-1", 1, RUN);
    let (transport, host) = fake_host(Script::default());
    let d = fx.deps(&transport);
    for (c, what) in [
        (&card_b, "another identity"),
        (&fx.remote, "the default identity"),
    ] {
        let a = commands::host_command(&d, &on_card(&items, c), "c1", "true")
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
                if why.contains("identity key")),
            "{what}: {a:?}"
        );
    }
    // A missing public key is refused too, naming no path.
    let gone = HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        Some(keys.path().join("id_missing").to_str().unwrap()),
    )
    .unwrap();
    let a = commands::host_command(&d, &on_card(&items, &gone), "c1", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
            if !why.contains("id_missing")),
        "{a:?}"
    );
    assert!(transport.calls().is_empty(), "nothing was sent");
    assert!(fx.store().run_commands(RUN).unwrap().is_empty());
    // The click's identity runs.
    let a = commands::host_command(&d, &on_card(&items, &card_a), "c1", "true")
        .await
        .unwrap();
    assert!(host_result(&a).succeeded(), "{a:?}");
    assert_eq!(count(&host, Op::Launch), 1);
    // The pre-start checks of another click of the item (its run ended,
    // so the account's lock is free): another identity ends the item
    // before anything is sent.
    assert!(fx.store().end_run(RUN, "done", "test", t(30)).unwrap());
    let before = transport.calls().len();
    let pd = pre(&fx, &transport);
    let lk = locks("demo-remote");
    let target = ItemTarget {
        batch_id: "pb-2",
        item: &items[1],
        host: &card_b,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    let r = prestart::take_item(&pd, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("identity key")),
        "{r:?}"
    );
    assert_eq!(transport.calls().len(), before);
}

/// Which call a [`Stalling`] transport sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Host(Op),
    Root(Kind),
}

type Stall = dyn Fn(Seen, u32) -> Option<Duration> + Send + Sync;

/// A transport whose chosen calls stall (review P204-C3): a stalled call
/// moves the desk's clock on by its stall, or by the timeout it was given
/// if that is shorter, and then fails as timed out (or, stalled less than
/// its timeout, answers as `inner` does). Every call's timeout is kept.
/// A [`Stalling::late`] transport instead answers every chosen call as
/// `inner` does after moving the clock on by its whole stall, past its
/// timeout too: a scheduler suspension or a forward clock step (review
/// P206-C1).
struct Stalling {
    inner: FakeTransport,
    clock: Arc<TestClock>,
    stall: Box<Stall>,
    seen: Mutex<Vec<(Seen, Duration)>>,
    late: bool,
}

impl Stalling {
    fn new(inner: FakeTransport, clock: Arc<TestClock>, stall: Box<Stall>) -> Stalling {
        Stalling {
            inner,
            clock,
            stall,
            seen: Mutex::default(),
            late: false,
        }
    }

    fn late(inner: FakeTransport, clock: Arc<TestClock>, stall: Box<Stall>) -> Stalling {
        Stalling {
            late: true,
            ..Stalling::new(inner, clock, stall)
        }
    }

    /// Whether the call should fail; the clock moved on.
    fn delay(&self, s: Seen, timeout: Duration) -> bool {
        let n = {
            let mut v = self.seen.lock().unwrap();
            v.push((s, timeout));
            v.iter().filter(|(x, _)| *x == s).count() as u32
        };
        match (self.stall)(s, n) {
            Some(d) if self.late => {
                self.clock.advance(d);
                false
            }
            Some(d) if d >= timeout => {
                self.clock.advance(timeout);
                true
            }
            Some(d) => {
                self.clock.advance(d);
                false
            }
            None => false,
        }
    }

    fn seen(&self) -> Vec<(Seen, Duration)> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Transport for Stalling {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        if self.delay(Seen::Host(op(argv).0), timeout) {
            return Err(TransportError::Timeout);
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
        let kind = ud_root_proto::decode(input, &KEY).unwrap().kind;
        if self.delay(Seen::Root(kind), timeout) {
            return Err(TransportError::Timeout);
        }
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }
}

/// Item `i2`'s root command through `transport`, with `settle_polls`.
async fn root_through(fx: &Fx, transport: &dyn Transport, settle_polls: u32) -> CommandAnswer {
    let mut d = fx.deps(transport);
    d.settle_polls = settle_polls;
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let rd = RootDeps { signer: &signer };
    let tg = RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        not_after: None,
        held: None,
    };
    let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
    let scope = remote_scope(&fx.items[1], RUN, &update, &cap);
    commands::root_command(&d, &rd, &tg, &scope, "r1", Verb::AptRefresh, None, None)
        .await
        .unwrap()
}

/// Review P204-C3: a `cancel` that stalls (the wrapper's `systemctl stop`
/// waits) is given only what is left of the bound, not its own 420 s;
/// once it returns past the bound nothing more is sent, and the command
/// is uncertain. The ledger keeps the bound for a follower started again.
#[tokio::test]
async fn stalled_root_cancel_is_cut_to_the_bound_and_nothing_follows() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let clock = fx.clock.clone();
    let (inner, _) = fake_wrapper(
        move |k, n| {
            if (k, n) == (Kind::Status, 1) {
                clock.advance(Duration::from_secs(16 * 60));
            }
            (State::Running, None)
        },
        |_| {},
    );
    let transport = Stalling::new(
        inner,
        fx.clock.clone(),
        Box::new(|s, _| (s == Seen::Root(Kind::Cancel)).then_some(Duration::from_secs(420))),
    );
    let a = root_through(&fx, &transport, 3).await;
    // The stalled cancel's answer came back past the bound, so it is not
    // read (review P208): the reason is the bound, with what the last
    // answer within it showed.
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. }
            if reason.contains("bound") && reason.contains("still reads running")),
        "{a:?}"
    );
    let seen = transport.seen();
    // The deadline is 15 minutes after admission (t(20)); the status
    // returned 16 minutes in; the bound is the deadline and 5 minutes.
    assert_eq!(
        seen,
        vec![
            (Seen::Root(Kind::Act), Duration::from_secs(120)),
            (Seen::Root(Kind::Go), Duration::from_secs(120)),
            (Seen::Root(Kind::Status), Duration::from_secs(120)),
            (Seen::Root(Kind::Cancel), Duration::from_secs(4 * 60)),
        ],
        "one cancel, cut to what was left, and nothing after it"
    );
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(row.state, "uncertain");
    assert_eq!(
        row.recover_by,
        Some(t(20) + chrono::Duration::minutes(20)),
        "the bound is in the ledger"
    );
}

/// Review P204-C3: a terminal answer whose output is read slowly. The
/// rest of the output is read only within the grace from the terminal
/// answer, each `status` cut to what is left, however many retries the
/// settle polls would allow; then the command is uncertain.
#[tokio::test]
async fn slow_root_output_drain_is_bounded_by_time() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let file = lines(300 * 1024);
    let (inner, _) = wrapper(
        Box::new(move |_, _| Some((State::Ended, ended("success"), Some(file.clone())))),
        Box::new(|_| {}),
    );
    // Every `status` after the first takes 100 s.
    let transport = Stalling::new(
        inner,
        fx.clock.clone(),
        Box::new(|s, n| {
            (s == Seen::Root(Kind::Status) && n > 1).then_some(Duration::from_secs(100))
        }),
    );
    let a = root_through(&fx, &transport, 50).await;
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let statuses: Vec<Duration> = transport
        .seen()
        .into_iter()
        .filter(|(s, _)| *s == Seen::Root(Kind::Status))
        .map(|(_, d)| d)
        .collect();
    // The first answer at t(20); then 100 s, 100 s, and the last cut to
    // the 100 s left of the 5 minutes, which it used up.
    assert_eq!(
        statuses,
        vec![
            Duration::from_secs(120),
            Duration::from_secs(120),
            Duration::from_secs(120),
            Duration::from_secs(100),
        ]
    );
    assert_eq!(fx.clock.now_utc(), t(20) + chrono::Duration::minutes(5));
}

/// Review P204-C3 for an account command: a stop that stalls is cut to
/// what is left of the bound, and no poll follows it once the bound has
/// passed.
#[tokio::test]
async fn stalled_account_stop_is_cut_to_the_bound_and_nothing_follows() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let clock = fx.clock.clone();
    let (inner, _) = fake_host(Script {
        exit_after: None,
        on_poll: Some(Box::new(move |n| {
            if n == 1 {
                clock.advance(Duration::from_secs(16 * 60));
            }
        })),
        ..Script::default()
    });
    let transport = Stalling::new(
        inner,
        fx.clock.clone(),
        Box::new(|s, _| (s == Seen::Host(Op::Stop)).then_some(Duration::from_secs(3600))),
    );
    let mut d = fx.deps(&transport);
    d.call_timeout = Duration::from_secs(420);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "sleep 3600")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let seen = transport.seen();
    assert_eq!(
        seen.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
        vec![
            Seen::Host(Op::Launch),
            Seen::Host(Op::Poll),
            Seen::Host(Op::Stop)
        ],
        "nothing after the stalled stop"
    );
    assert_eq!(seen[2].1, Duration::from_secs(4 * 60));
}

/// P204's note on P202-C6: the bound is kept in the ledger, from a
/// Stop's stored time (the store's own test checks that it only moves
/// earlier).
#[tokio::test]
async fn recovery_bound_from_a_stop_is_kept_in_the_ledger() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let clock = fx.clock.clone();
    let path = fx.f.dir.path().join("desk.db");
    let (transport, _) = fake_host(Script {
        exit_after: None,
        stop_fails: true,
        on_poll: Some(Box::new(move |n| {
            if n == 2 {
                // The owner's Stop, a minute in, written by another
                // connection, as another process would write it.
                clock.advance(Duration::from_secs(60));
                let at = clock
                    .now_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
                rusqlite::Connection::open(&path)
                    .unwrap()
                    .execute(
                        "UPDATE item_runs SET stop_requested_at = ?1 WHERE run_id = ?2",
                        rusqlite::params![at, RUN],
                    )
                    .unwrap();
            }
            if n == 4 {
                clock.advance(Duration::from_secs(10 * 60));
            }
        })),
        ..Script::default()
    });
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "sleep 3600")
        .await
        .unwrap();
    assert!(matches!(&a, CommandAnswer::Uncertain { .. }), "{a:?}");
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    let stop_at = fx.store().run(RUN).unwrap().unwrap().stop_requested_at;
    assert_eq!(stop_at, Some(t(80)));
    assert_eq!(
        row.recover_by,
        Some(t(80) + chrono::Duration::minutes(5)),
        "the Stop's stored time and the grace"
    );
}

/// A synthetic saved key with characters of two, three and two bytes in
/// UTF-8 (P204's note on P202-C8).
const MB_SECRET: &str = "P\u{e4}55w\u{f6}rd-\u{43a}\u{43b}\u{44e}\u{447}-\u{5bc6}\u{94a5}-Zx9Qk";

/// The key as written, every UTF-8 byte percent-encoded, and every UTF-16
/// unit as a JSON `\uXXXX` escape: none holds a `.`.
fn mb_forms() -> Vec<(&'static str, String)> {
    let percent: String = MB_SECRET.bytes().map(|b| format!("%{b:02X}")).collect();
    let json: String = MB_SECRET
        .encode_utf16()
        .map(|u| format!("\\u{u:04x}"))
        .collect();
    vec![
        ("raw", MB_SECRET.to_owned()),
        ("percent", percent),
        ("json", json),
    ]
}

/// Nothing but the `.` filler and redaction markers.
fn only_filler(text: &str) -> bool {
    text.replace("[REDACTED]", "").chars().all(|c| c == '.')
}

/// P204's note on P202-C8, through the commands: a multibyte key, as
/// written and encoded, crossing an account command's output limit (the
/// cut, for some offsets, inside one of its characters), a root output's
/// first chunk end, and the root output's limit, never shows a byte of
/// itself.
#[tokio::test]
async fn multibyte_and_encoded_secrets_never_show_across_cuts() {
    let limit = commands::COMMAND_OUTPUT_LIMIT;
    for (what, form) in mb_forms() {
        for k in [1, 2, 3, 6, form.len() - 1] {
            // An account command's output.
            let fx = fx();
            fx.redactor.add(SecretMatcher::new(MB_SECRET));
            fx.f.click("pb-1", t(10));
            fx.start("pb-1", 0, RUN);
            let output = format!("{}{form}{}", ".".repeat(limit - k), ".".repeat(100));
            let (transport, _) = fake_host(Script {
                output,
                ..Script::default()
            });
            let d = fx.deps(&transport);
            let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "cat log")
                .await
                .unwrap();
            let h = host_result(&a);
            assert!(h.output_truncated, "{what} {k}");
            assert!(only_filler(&h.output), "{what} {k}");
            assert!(h.output.len() >= limit / 2, "{what} {k}");
            // A root command's output, across its first chunk's end and
            // across its limit.
            for (at, cut) in [(ud_root_proto::MAX_OUTPUT_BYTES, false), (limit, true)] {
                let fx = self::fx();
                fx.redactor.add(SecretMatcher::new(MB_SECRET));
                let file = format!("{}{form}{}", ".".repeat(at - k), ".".repeat(2000)).into_bytes();
                let (a, _) = root_with_output(
                    &fx,
                    Box::new(move |_, _| {
                        Some((State::Ended, ended("success"), Some(file.clone())))
                    }),
                )
                .await;
                let r = root_result(&a);
                assert_eq!(r.output_truncated, cut, "{what} {k} {at}");
                assert!(only_filler(&r.output), "{what} {k} {at}");
                assert_eq!(r.output.contains("[REDACTED]"), !cut, "{what} {k} {at}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Review P206.

/// Review P206-C2: the clicked login's explicit identity A has lost its
/// private key file, but `A.pub` is still beside it, so A's key id is
/// still derived. `ssh -i A` would then drop A and offer its default
/// identities; the desk refuses before anything is written or sent, at
/// admission and before the pre-start checks. A directory in the private
/// key's place is refused too; the file put back, the command runs. (The
/// SSH argv itself is checked in `ud-adapters/tests/ssh.rs`:
/// `explicit_identity_cannot_fall_back_to_a_default_one`.)
#[tokio::test]
async fn missing_private_key_beside_its_public_key_is_refused_before_anything_is_sent() {
    let fx = fx();
    let keys = tempfile::Builder::new()
        .prefix("udpi-keys")
        .tempdir()
        .unwrap();
    let private = keys.path().join("id_a");
    // Base64 of "synthetic-key-a"; no private key file yet.
    std::fs::write(
        keys.path().join("id_a.pub"),
        synthetic_pub("c3ludGhldGljLWtleS1h"),
    )
    .unwrap();
    let card_a = HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        Some(private.to_str().unwrap()),
    )
    .unwrap()
    .with_accounts(&[("alice", None)])
    .unwrap();
    let key_a = ud_adapters::capability::login_key_id(&card_a).unwrap();
    let mut e = click_remote_enrolment(5);
    for a in &mut e.accounts {
        if a.name == "update-desk" {
            a.login_key_id = key_a.clone();
        }
    }
    let rev = fx.store().record_host_enrolment(&e).unwrap();
    let mut items = fx.items.clone();
    items[1].login_key_id = key_a.clone();
    items[1].enrolment_rev = rev;
    for batch in ["pb-1", "pb-2", "pb-3"] {
        fx.store()
            .insert_click_snapshot(&ud_core::click::ClickSnapshot {
                batch_id: batch.into(),
                click_id: format!("click-{batch}"),
                created_at: t(10),
                items: items.clone(),
            })
            .unwrap();
    }
    fx.start("pb-1", 1, RUN);
    let (transport, host) = fake_host(Script::default());
    let d = fx.deps(&transport);
    let refused = |a: &CommandAnswer| {
        matches!(a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
            if why.contains("private key") && !why.contains("id_a"))
    };
    // Missing, then a directory in its place.
    for _ in 0..2 {
        let a = commands::host_command(&d, &on_card(&items, &card_a), "c1", "true")
            .await
            .unwrap();
        assert!(refused(&a), "{a:?}");
        std::fs::create_dir(&private).ok();
    }
    assert!(transport.calls().is_empty(), "nothing was sent");
    assert!(fx.store().run_commands(RUN).unwrap().is_empty());
    // The pre-start checks of another click refuse it before they send.
    let pd = pre(&fx, &transport);
    let lk = locks("demo-remote");
    let target = ItemTarget {
        batch_id: "pb-2",
        item: &items[1],
        host: &card_a,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: None,
        user_version: None,
        user_account: false,
    };
    // `pb-1`'s run holds the account's lock: end it first.
    assert!(fx.store().end_run(RUN, "done", "test", t(30)).unwrap());
    let r = prestart::take_item(&pd, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(&r, Taken::Ended { outcome, detail, .. }
            if outcome == NOT_STARTED && detail.contains("private key")),
        "{r:?}"
    );
    assert!(transport.calls().is_empty(), "nothing was sent");
    // The private key file back (a stand-in, never read): it runs.
    std::fs::remove_dir(&private).unwrap();
    std::fs::write(&private, "synthetic\n").unwrap();
    fx.start("pb-3", 1, RUN_B);
    let tg = RunTarget {
        run_id: RUN_B,
        batch_id: "pb-3",
        ..on_card(&items, &card_a)
    };
    let a = commands::host_command(&d, &tg, "c1", "true").await.unwrap();
    assert!(host_result(&a).succeeded(), "{a:?}");
    assert_eq!(count(&host, Op::Launch), 1);
}

/// Review P206-C1: a root `status` that returns terminal, with its whole
/// output, after the bound (a scheduler suspension, a forward clock step)
/// is not accepted: the command is uncertain and nothing more is sent.
/// Returned just before the bound, it finishes.
#[tokio::test]
async fn late_terminal_root_status_is_uncertain() {
    // Admitted at t(20): the deadline is 15 minutes on, the bound 5 after.
    for (late, finishes) in [(1201, false), (1199, true)] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let (inner, _) = fake_wrapper(|_, _| (State::Ended, ended("success")), |_| {});
        let transport = Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(move |s, n| {
                (s == Seen::Root(Kind::Status) && n == 1).then_some(Duration::from_secs(late))
            }),
        );
        let a = root_through(&fx, &transport, 3).await;
        let kinds: Vec<Seen> = transport.seen().into_iter().map(|(s, _)| s).collect();
        assert_eq!(
            kinds,
            vec![
                Seen::Root(Kind::Act),
                Seen::Root(Kind::Go),
                Seen::Root(Kind::Status)
            ],
            "{late}: nothing after the terminal status"
        );
        if finishes {
            let r = root_result(&a);
            assert_eq!((r.state.as_str(), r.output_bytes), ("ended", Some(8)));
        } else {
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{late}: {a:?}"
            );
            assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
        }
    }
}

/// Review P206-C1: the drain's last `status`, which completes the output,
/// returns past the bound: the command is uncertain, not finished, and
/// nothing follows. Returned just before it, the command finishes.
#[tokio::test]
async fn late_final_drain_chunk_is_uncertain() {
    // The terminal answer at t(20) carries the first 64 KiB: the bound is
    // 5 minutes on; the second `status` completes the output.
    for (late, finishes) in [(301, false), (299, true)] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let file = lines(100 * 1024);
        let (inner, _) = wrapper(
            Box::new(move |_, _| Some((State::Ended, ended("success"), Some(file.clone())))),
            Box::new(|_| {}),
        );
        let transport = Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(move |s, n| {
                (s == Seen::Root(Kind::Status) && n == 2).then_some(Duration::from_secs(late))
            }),
        );
        let a = root_through(&fx, &transport, 3).await;
        let kinds: Vec<Seen> = transport.seen().into_iter().map(|(s, _)| s).collect();
        assert_eq!(
            kinds,
            vec![
                Seen::Root(Kind::Act),
                Seen::Root(Kind::Go),
                Seen::Root(Kind::Status),
                Seen::Root(Kind::Status)
            ],
            "{late}"
        );
        if finishes {
            let r = root_result(&a);
            assert_eq!(r.output_bytes, Some(100 * 1024));
            assert!(!r.output_truncated);
        } else {
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{late}: {a:?}"
            );
        }
    }
}

/// Review P206-C1 for an account command: the output read returns, with
/// the whole output, past the bound that the finished reading started:
/// the command is uncertain. Returned just before it, it finishes.
#[tokio::test]
async fn late_account_output_read_is_uncertain() {
    for (late, finishes) in [(301, false), (299, true)] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let (inner, _) = fake_host(Script::default());
        let transport = Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(move |s, _| {
                (s == Seen::Host(Op::Output)).then_some(Duration::from_secs(late))
            }),
        );
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "true")
            .await
            .unwrap();
        let ops: Vec<Seen> = transport.seen().into_iter().map(|(s, _)| s).collect();
        assert_eq!(
            ops,
            vec![
                Seen::Host(Op::Launch),
                Seen::Host(Op::Poll),
                Seen::Host(Op::Output)
            ],
            "{late}"
        );
        if finishes {
            assert_eq!(host_result(&a).output, "done\n");
        } else {
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{late}: {a:?}"
            );
            assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
        }
    }
}

/// A transport that stores the owner's Stop, through the store, while the
/// first call of kind `on` is on its way (reviews P206-C3, P208), then
/// answers as `inner` does.
struct StopDuring<'a> {
    inner: Stalling,
    store: &'a Store,
    at: chrono::DateTime<chrono::Utc>,
    on: Seen,
    stopped: Mutex<bool>,
}

impl StopDuring<'_> {
    fn reached(&self, s: Seen) {
        if s == self.on && !std::mem::replace(&mut *self.stopped.lock().unwrap(), true) {
            assert!(
                self.store
                    .request_run_stop(RUN, self.at, chrono::Duration::minutes(5))
                    .unwrap()
            );
        }
    }
}

#[async_trait::async_trait]
impl Transport for StopDuring<'_> {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.reached(Seen::Host(op(argv).0));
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
        self.reached(Seen::Root(ud_root_proto::decode(input, &KEY).unwrap().kind));
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }
}

/// Review P206-C3: a `status` starts at t(20); the owner stops the run a
/// second later; the reply, terminal with the first part of the output,
/// arrives at t(119); the rest is read slowly. The bound is the Stop's
/// time and the grace, t(321), not the reply's (t(419)): the ledger holds
/// exactly it, each later `status` gets only what is left of it, nothing
/// is sent after it, and the command is uncertain.
#[tokio::test]
async fn stop_during_a_terminal_status_bounds_the_slow_drain() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let file = lines(300 * 1024);
    let (inner, _) = wrapper(
        Box::new(move |_, _| Some((State::Ended, ended("success"), Some(file.clone())))),
        Box::new(|_| {}),
    );
    // The first `status` takes 99 s, every later one 100 s.
    let transport = StopDuring {
        inner: Stalling::new(
            inner,
            fx.clock.clone(),
            Box::new(|s, n| match s {
                Seen::Root(Kind::Status) if n == 1 => Some(Duration::from_secs(99)),
                Seen::Root(Kind::Status) => Some(Duration::from_secs(100)),
                _ => None,
            }),
        ),
        store: fx.store(),
        at: t(21),
        on: Seen::Root(Kind::Status),
        stopped: Mutex::new(false),
    };
    let a = root_through(&fx, &transport, 50).await;
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let bound = t(21) + chrono::Duration::minutes(5);
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(row.state, "uncertain");
    assert_eq!(row.recover_by, Some(bound), "the Stop's time and the grace");
    let seen = transport.inner.seen();
    // The act; the terminal status (120 s); then the drain: at t(119)
    // 202 s are left (the client's 120 s), at t(219) 102 s, at t(319) 2 s,
    // which the stall uses up. Nothing after.
    assert_eq!(
        seen,
        vec![
            (Seen::Root(Kind::Act), Duration::from_secs(120)),
            (Seen::Root(Kind::Go), Duration::from_secs(120)),
            (Seen::Root(Kind::Status), Duration::from_secs(120)),
            (Seen::Root(Kind::Status), Duration::from_secs(120)),
            (Seen::Root(Kind::Status), Duration::from_secs(102)),
            (Seen::Root(Kind::Status), Duration::from_secs(2)),
        ]
    );
    assert_eq!(fx.clock.now_utc(), bound);
}

// ---------------------------------------------------------------------------
// Review P208: the one bounded call.

/// Item `i2`'s root command through `transport`, signed by `signer`.
async fn root_signed(
    fx: &Fx,
    transport: &dyn Transport,
    signer: &dyn RunSigner,
    settle_polls: u32,
) -> CommandAnswer {
    let mut d = fx.deps(transport);
    d.settle_polls = settle_polls;
    let rd = RootDeps { signer };
    let tg = RunTarget {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        not_after: None,
        held: None,
    };
    let (update, cap) = (apt_update(), click_remote_enrolment(0).capability);
    let scope = remote_scope(&fx.items[1], RUN, &update, &cap);
    commands::root_command(&d, &rd, &tg, &scope, "r1", Verb::AptRefresh, None, None)
        .await
        .unwrap()
}

type Events = Arc<Mutex<Vec<String>>>;

/// Records, in `ev`, each time this thread reaches one of the bounded
/// call's failpoints, until `done` is set. `#[tokio::test]` runs on the
/// test's own thread, so the follower reaches them there.
fn record_bound(ev: &Events, done: &Arc<AtomicBool>) {
    for name in [
        commands::BOUND_CHECKED,
        commands::BOUND_ACCEPTED,
        commands::BOUND_SLEPT,
    ] {
        arm(name, ev.clone(), done.clone());
    }
}

fn arm(name: &'static str, ev: Events, done: Arc<AtomicBool>) {
    ud_store::faults::on_failpoint(name, move || {
        if done.load(Ordering::SeqCst) {
            return;
        }
        ev.lock().unwrap().push(name.to_owned());
        arm(name, ev, done);
    });
}

/// A transport that records each call it is given in `ev`.
struct Logged<T> {
    inner: T,
    ev: Events,
}

#[async_trait::async_trait]
impl<T: Transport> Transport for Logged<T> {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.ev
            .lock()
            .unwrap()
            .push(format!("host:{:?}", op(argv).0));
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
        let kind = ud_root_proto::decode(input, &KEY).unwrap().kind;
        self.ev.lock().unwrap().push(format!("root:{kind:?}"));
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }
}

/// A signer that records each signature it is asked for in `ev`.
struct LoggedSigner<'a> {
    inner: &'a dyn RunSigner,
    ev: Events,
}

impl RunSigner for LoggedSigner<'_> {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError> {
        self.ev.lock().unwrap().push("sign".into());
        self.inner.sign_run(msg, scope)
    }
}

fn is_bound_event(e: &str) -> bool {
    [
        commands::BOUND_CHECKED,
        commands::BOUND_ACCEPTED,
        commands::BOUND_SLEPT,
    ]
    .contains(&e)
}

/// Every call (a host call, a wrapper call, a signature, a wait) sits
/// alone between a check before it and a check after it: nothing the
/// follower awaited bypassed the bound.
fn assert_bracketed(ev: &[String]) {
    assert!(!ev.is_empty());
    assert_eq!(ev.len() % 3, 0, "{ev:#?}");
    for (n, c) in ev.chunks(3).enumerate() {
        assert_eq!(c[0], commands::BOUND_CHECKED, "call {n}: {ev:#?}");
        assert!(
            c[1] == commands::BOUND_SLEPT || !is_bound_event(&c[1]),
            "call {n}: {ev:#?}"
        );
        assert_eq!(c[2], commands::BOUND_ACCEPTED, "call {n}: {ev:#?}");
    }
}

/// Review P208: in a scripted account command (launch, polls, a stop at
/// its deadline, the output read) and a scripted root command (`act`,
/// `status`, `cancel` at its deadline, the output drained), every host
/// call, wrapper call, signature and wait went through the bounded call,
/// each between a check of the bound before it and one after it.
#[tokio::test]
async fn every_call_of_a_scripted_follow_goes_through_the_bounded_call() {
    // An account command, stopped at its deadline.
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (ev, done) = (Events::default(), Arc::new(AtomicBool::new(false)));
    record_bound(&ev, &done);
    let clock = fx.clock.clone();
    let (inner, _) = fake_host(Script {
        exit_after: None,
        on_poll: Some(Box::new(move |n| {
            if n == 1 {
                clock.advance(Duration::from_secs(16 * 60));
            }
        })),
        ..Script::default()
    });
    let transport = Logged {
        inner,
        ev: ev.clone(),
    };
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "sleep 3600")
        .await
        .unwrap();
    assert_eq!(host_result(&a).stopped.as_deref(), Some("timeout"));
    done.store(true, Ordering::SeqCst);
    let events = ev.lock().unwrap().clone();
    assert_bracketed(&events);
    for e in [
        "host:Launch",
        "host:Poll",
        "host:Stop",
        "host:Output",
        commands::BOUND_SLEPT,
    ] {
        assert!(events.iter().any(|x| x == e), "{e}: {events:#?}");
    }

    // A root command, cancelled at its deadline, its output drained.
    let fx = crate::fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (ev, done) = (Events::default(), Arc::new(AtomicBool::new(false)));
    record_bound(&ev, &done);
    let (clock, cancel) = (fx.clock.clone(), Arc::new(AtomicBool::new(false)));
    let file = lines(300 * 1024);
    let (inner, _) = wrapper(
        Box::new(move |k, n| {
            if k == Kind::Cancel {
                cancel.store(true, Ordering::SeqCst);
            }
            if cancel.load(Ordering::SeqCst) {
                return Some((
                    State::StoppedAfterStart,
                    ended("timeout"),
                    Some(file.clone()),
                ));
            }
            if n == 2 {
                clock.advance(Duration::from_secs(16 * 60));
            }
            Some((State::Running, None, Some(file.clone())))
        }),
        Box::new(|_| {}),
    );
    let transport = Logged {
        inner,
        ev: ev.clone(),
    };
    let gate = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let signer = LoggedSigner {
        inner: &gate,
        ev: ev.clone(),
    };
    let a = root_signed(&fx, &transport, &signer, 3).await;
    let r = root_result(&a);
    assert_eq!(
        (r.state.as_str(), r.stopped.as_deref()),
        ("stopped_after_start", Some("timeout"))
    );
    done.store(true, Ordering::SeqCst);
    let events = ev.lock().unwrap().clone();
    assert_bracketed(&events);
    for e in ["sign", "root:Act", "root:Status", "root:Cancel"] {
        assert!(events.iter().any(|x| x == e), "{e}: {events:#?}");
    }
    // The drain asked for the rest after the cancel.
    let after_cancel = events.iter().skip_while(|e| *e != "root:Cancel");
    assert!(
        after_cancel.into_iter().any(|e| e == "root:Status"),
        "{events:#?}"
    );
}

/// Review P208-C1: a launcher's *not started* answer that returns past
/// the bound (admission at t(20): the deadline 15 minutes on, the bound 5
/// after) is not used: the unit may exist, so the command is uncertain.
/// Returned just before the bound, it finishes *not started*.
#[tokio::test]
async fn late_not_started_launch_answer_is_uncertain() {
    for (late, finishes) in [(1201, false), (1199, true)] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 0, RUN);
        let inner = FakeTransport::new(|_, argv| match op(argv).0 {
            Op::Launch => out(97, "ud-cmd-not-started:setsid\n"),
            _ => Err(TransportError::Refused("unexpected".into())),
        });
        let transport = Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(move |s, _| {
                (s == Seen::Host(Op::Launch)).then_some(Duration::from_secs(late))
            }),
        );
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &fx.target(RUN, "pb-1", false), "c1", "true")
            .await
            .unwrap();
        let ops: Vec<Seen> = transport.seen().into_iter().map(|(s, _)| s).collect();
        assert_eq!(ops, vec![Seen::Host(Op::Launch)], "{late}");
        if finishes {
            assert_eq!(host_result(&a).not_started.as_deref(), Some("setsid"));
        } else {
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{late}: {a:?}"
            );
            assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
        }
    }
}

/// A wrapper that refuses every message, as it refuses before it claims
/// an id (a sealed refusal: review P226-C1).
fn refusing_wrapper() -> FakeTransport {
    FakeTransport::new(|_, _| Err(TransportError::Refused("no".into()))).with_input_handler(
        |_, _, input| {
            let a = Answer {
                wrapper: WrapperId {
                    version: "1.0.0".into(),
                    sha256: None,
                },
                test_hooks: false,
                accounts: None,
                separation: None,
                reply: None,
                refused: Some(ud_root_proto::Refused {
                    code: ud_root_proto::Refusal::InsecurePath,
                    detail: None,
                }),
            };
            sealed(input, &a)
        },
    )
}

/// Review P208-C1: the wrapper's refusal of the `act`, returned past the
/// bound, is not used: the command is uncertain, and nothing follows.
/// Returned just before it, it is no proof that nothing ran either (review
/// P227-C1): the follower, its deadline come, sends `cancel`, which this
/// wrapper refuses too, so the command is uncertain, never *refused*.
#[tokio::test]
async fn late_root_refusal_is_uncertain() {
    for (late, followed) in [(1201, false), (1199, true)] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let transport = Stalling::late(
            refusing_wrapper(),
            fx.clock.clone(),
            Box::new(move |s, _| (s == Seen::Root(Kind::Act)).then_some(Duration::from_secs(late))),
        );
        let a = root_through(&fx, &transport, 3).await;
        let kinds: Vec<Seen> = transport.seen().into_iter().map(|(s, _)| s).collect();
        if followed {
            assert_eq!(
                kinds,
                vec![Seen::Root(Kind::Act), Seen::Root(Kind::Cancel)],
                "{late}"
            );
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. }
                    if reason.contains("cannot be used")),
                "{late}: {a:?}"
            );
        } else {
            assert_eq!(kinds, vec![Seen::Root(Kind::Act)], "{late}");
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{late}: {a:?}"
            );
        }
        assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
    }
}

/// Review P208-C1, C2: the owner stops the run at t(21), while the first
/// call (the `act`, or the launch) is on its way; its answer comes back at
/// t(321), the Stop's time and the grace. The answer is not used, nothing
/// is sent after it, and the ledger holds the Stop's bound.
#[tokio::test]
async fn stop_during_the_initial_call_bounds_its_answer() {
    let bound = t(21) + chrono::Duration::minutes(5);
    // The root command's `act`, answered *started*.
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (inner, _) = fake_wrapper(|_, _| (State::Running, None), |_| {});
    let transport = StopDuring {
        inner: Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(|s, _| (s == Seen::Root(Kind::Act)).then_some(Duration::from_secs(301))),
        ),
        store: fx.store(),
        at: t(21),
        on: Seen::Root(Kind::Act),
        stopped: Mutex::new(false),
    };
    let a = root_through(&fx, &transport, 3).await;
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let kinds: Vec<Seen> = transport.inner.seen().into_iter().map(|(s, _)| s).collect();
    assert_eq!(kinds, vec![Seen::Root(Kind::Act)]);
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(
        (row.state.as_str(), row.recover_by),
        ("uncertain", Some(bound))
    );

    // The account command's launch.
    let fx = crate::fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (inner, host) = fake_host(Script::default());
    let transport = StopDuring {
        inner: Stalling::late(
            inner,
            fx.clock.clone(),
            Box::new(|s, _| (s == Seen::Host(Op::Launch)).then_some(Duration::from_secs(301))),
        ),
        store: fx.store(),
        at: t(21),
        on: Seen::Host(Op::Launch),
        stopped: Mutex::new(false),
    };
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "true")
        .await
        .unwrap();
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    assert_eq!(count(&host, Op::Launch), 1);
    assert_eq!(
        host.lock().unwrap().calls.len(),
        1,
        "nothing after the launch"
    );
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(
        (row.state.as_str(), row.recover_by),
        ("uncertain", Some(bound))
    );
}

/// A run signer that, asked for its first `status`, stores the owner's
/// Stop at t(21) and then takes until `until` to sign (the store's write
/// lock held by another writer, a suspension).
struct StopWhileSigning<'a> {
    inner: GateSigner<'a>,
    until: chrono::DateTime<chrono::Utc>,
    done: Mutex<bool>,
}

impl RunSigner for StopWhileSigning<'_> {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError> {
        if matches!(msg, RunMessage::Status { .. })
            && !std::mem::replace(&mut *self.done.lock().unwrap(), true)
        {
            assert!(
                self.inner
                    .store
                    .request_run_stop(RUN, t(21), chrono::Duration::minutes(5))
                    .unwrap()
            );
            let now = self.inner.clock.now_utc();
            self.inner
                .clock
                .advance((self.until - now).to_std().unwrap());
        }
        self.inner.sign_run(msg, scope)
    }
}

/// Review P208-C2: the follower read no Stop and began to sign a
/// `status`; the owner stops the run at t(21) while it signs. Signing
/// returns past the Stop's bound, t(321): the `status` is not sent. When
/// signing returns 2 s before it, the `status` gets only those 2 s, and
/// the `cancel` the Stop calls for follows within them.
#[tokio::test]
async fn stop_during_signing_is_read_before_the_send_is_timed() {
    let bound = t(21) + chrono::Duration::minutes(5);
    for (until, sent) in [
        (bound + chrono::Duration::seconds(1), false),
        (t(319), true),
    ] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let (inner, _) = fake_wrapper(
            |k, _| match k {
                Kind::Cancel => (State::StoppedAfterStart, ended("timeout")),
                _ => (State::Running, None),
            },
            |_| {},
        );
        let transport = Stalling::new(inner, fx.clock.clone(), Box::new(|_, _| None));
        let signer = StopWhileSigning {
            inner: GateSigner {
                store: fx.store(),
                clock: fx.clock.clone(),
            },
            until,
            done: Mutex::new(false),
        };
        let a = root_signed(&fx, &transport, &signer, 3).await;
        let row = &fx.store().run_commands(RUN).unwrap()[0];
        assert_eq!(row.recover_by, Some(bound), "{sent}");
        if sent {
            let r = root_result(&a);
            assert_eq!(r.stopped.as_deref(), Some("stop"));
            assert_eq!(
                transport.seen(),
                vec![
                    (Seen::Root(Kind::Act), Duration::from_secs(120)),
                    (Seen::Root(Kind::Go), Duration::from_secs(120)),
                    (Seen::Root(Kind::Status), Duration::from_secs(2)),
                    (Seen::Root(Kind::Cancel), Duration::from_secs(2)),
                ]
            );
        } else {
            assert!(
                matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
                "{a:?}"
            );
            assert_eq!(
                transport.seen(),
                vec![
                    (Seen::Root(Kind::Act), Duration::from_secs(120)),
                    (Seen::Root(Kind::Go), Duration::from_secs(120))
                ],
                "the status was signed, never sent"
            );
        }
    }
}

/// Review P208-C2: the owner stops the run at t(21) during a poll (a root
/// `status`, an account command's poll) that comes back, still running, at
/// t(322), past the Stop's bound but long before the deadline's. The reply
/// is not used: no wait, signature or call follows it, and the command is
/// uncertain.
#[tokio::test]
async fn late_nonterminal_reply_after_a_stop_is_followed_by_nothing() {
    let late = Duration::from_secs(302);
    // A root `status`.
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (ev, done) = (Events::default(), Arc::new(AtomicBool::new(false)));
    record_bound(&ev, &done);
    let (inner, _) = fake_wrapper(|_, _| (State::Running, None), |_| {});
    let transport = Logged {
        inner: StopDuring {
            inner: Stalling::late(
                inner,
                fx.clock.clone(),
                Box::new(move |s, n| (s == Seen::Root(Kind::Status) && n == 1).then_some(late)),
            ),
            store: fx.store(),
            at: t(21),
            on: Seen::Root(Kind::Status),
            stopped: Mutex::new(false),
        },
        ev: ev.clone(),
    };
    let gate = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let signer = LoggedSigner {
        inner: &gate,
        ev: ev.clone(),
    };
    let a = root_signed(&fx, &transport, &signer, 3).await;
    done.store(true, Ordering::SeqCst);
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let kinds: Vec<Seen> = transport
        .inner
        .inner
        .seen()
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    assert_eq!(
        kinds,
        vec![
            Seen::Root(Kind::Act),
            Seen::Root(Kind::Go),
            Seen::Root(Kind::Status)
        ]
    );
    let events = ev.lock().unwrap().clone();
    let (last, before) = events.split_last().unwrap();
    assert_eq!(
        last, "root:Status",
        "nothing after the late reply: {events:#?}"
    );
    assert_eq!(
        before.last().map(String::as_str),
        Some(commands::BOUND_CHECKED)
    );
    assert_bracketed(&before[..before.len() - 1]);
    let row = &fx.store().run_commands(RUN).unwrap()[0];
    assert_eq!(row.recover_by, Some(t(21) + chrono::Duration::minutes(5)));

    // An account command's poll.
    let fx = crate::fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 0, RUN);
    let (ev, done) = (Events::default(), Arc::new(AtomicBool::new(false)));
    record_bound(&ev, &done);
    let (inner, _) = fake_host(Script {
        exit_after: None,
        ..Script::default()
    });
    let transport = Logged {
        inner: StopDuring {
            inner: Stalling::late(
                inner,
                fx.clock.clone(),
                Box::new(move |s, n| (s == Seen::Host(Op::Poll) && n == 1).then_some(late)),
            ),
            store: fx.store(),
            at: t(21),
            on: Seen::Host(Op::Poll),
            stopped: Mutex::new(false),
        },
        ev: ev.clone(),
    };
    let d = fx.deps(&transport);
    let a = commands::host_command(&d, &fx.target(RUN, "pb-1", true), "c1", "sleep 3600")
        .await
        .unwrap();
    done.store(true, Ordering::SeqCst);
    assert!(
        matches!(&a, CommandAnswer::Uncertain { reason, .. } if reason.contains("bound")),
        "{a:?}"
    );
    let ops: Vec<Seen> = transport
        .inner
        .inner
        .seen()
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    assert_eq!(ops, vec![Seen::Host(Op::Launch), Seen::Host(Op::Poll)]);
    let events = ev.lock().unwrap().clone();
    let (last, before) = events.split_last().unwrap();
    assert_eq!(
        last, "host:Poll",
        "nothing after the late reading: {events:#?}"
    );
    assert_eq!(
        before.last().map(String::as_str),
        Some(commands::BOUND_CHECKED)
    );
    assert_bracketed(&before[..before.len() - 1]);
}

/// Review P208's note on P206-C2: an explicit identity whose path the SSH
/// transport would refuse to pass (white space, `%`) is refused where the
/// destination is checked, before the ledger: no row is written and
/// nothing is sent. The reason names no path.
#[tokio::test]
async fn unsafe_identity_path_is_refused_before_the_ledger() {
    for dir in ["with space", "pct%h"] {
        let fx = fx();
        let keys = tempfile::Builder::new()
            .prefix("udpi-keys")
            .tempdir()
            .unwrap();
        let sub = keys.path().join(dir);
        std::fs::create_dir(&sub).unwrap();
        let private = sub.join("id_a");
        std::fs::write(&private, "synthetic\n").unwrap();
        std::fs::write(sub.join("id_a.pub"), synthetic_pub("c3ludGhldGljLWtleS1h")).unwrap();
        let card = HostSpec::ssh(
            "demo-remote",
            "demo-remote",
            "update-desk",
            "demo-remote.example",
            Some(22),
            Some(private.to_str().unwrap()),
        )
        .unwrap()
        .with_accounts(&[("alice", None)])
        .unwrap();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let (transport, _) = fake_host(Script::default());
        let d = fx.deps(&transport);
        let a = commands::host_command(&d, &on_card(&fx.items, &card), "c1", "true")
            .await
            .unwrap();
        assert!(
            matches!(&a, CommandAnswer::Refused(CommandRefusal::OtherDestination(why))
                if why.contains("cannot be given to ssh") && !why.contains(dir)),
            "{dir}: {a:?}"
        );
        assert!(transport.calls().is_empty(), "{dir}: nothing was sent");
        assert!(fx.store().run_commands(RUN).unwrap().is_empty(), "{dir}");
        let checked = commands::checked_login(fx.store(), "pb-1", &fx.items[1], &card).unwrap();
        assert!(checked.is_err(), "{dir}");
    }
}

/// Runs `f` on its own thread; if it has not returned within 10 s, a
/// writer is opened on the FIFO `fifo` to release it, and the test fails.
fn without_waiting<T: Send + 'static>(
    fifo: &std::path::Path,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    use std::os::unix::fs::OpenOptionsExt as _;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(v) => v,
        Err(_) => {
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(nix::libc::O_NONBLOCK)
                .open(fifo);
            panic!("the identity check waited on a FIFO");
        }
    }
}

/// Review P208-C3: a FIFO in the private key file's place, with a regular
/// public key beside it, is refused at once, not waited on, as are a
/// missing file and a directory; so is a FIFO in the public key's place.
/// A regular file passes.
#[test]
fn identity_in_a_fifo_is_refused_without_waiting() {
    let keys = tempfile::Builder::new()
        .prefix("udpi-keys")
        .tempdir()
        .unwrap();
    let private = keys.path().join("id_a");
    let public = keys.path().join("id_a.pub");
    std::fs::write(&public, synthetic_pub("c3ludGhldGljLWtleS1h")).unwrap();
    let login = HostSpec::ssh(
        "demo-remote",
        "demo-remote",
        "update-desk",
        "demo-remote.example",
        Some(22),
        Some(private.to_str().unwrap()),
    )
    .unwrap();
    let refused = |r: &Result<commands::LoginTo, String>| matches!(r, Err(why) if why.contains("private key") && !why.contains("id_a"));
    // Missing.
    assert!(refused(&commands::destination_of(&login)));
    // A directory.
    std::fs::create_dir(&private).unwrap();
    assert!(refused(&commands::destination_of(&login)));
    std::fs::remove_dir(&private).unwrap();
    // A FIFO.
    nix::unistd::mkfifo(&private, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let l = login.clone();
    let r = without_waiting(&private, move || commands::destination_of(&l));
    assert!(refused(&r), "{r:?}");
    // A regular file.
    std::fs::remove_file(&private).unwrap();
    std::fs::write(&private, "synthetic\n").unwrap();
    assert!(commands::destination_of(&login).is_ok());
    // A FIFO in the public key's place.
    std::fs::remove_file(&public).unwrap();
    nix::unistd::mkfifo(&public, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let l = login.clone();
    let r = without_waiting(&public, move || commands::destination_of(&l));
    assert!(
        matches!(&r, Err(why) if why.contains("public key") && !why.contains("id_a")),
        "{r:?}"
    );
}

/// Rewrites the wrapper's answers to the kinds in `kinds` on their way
/// back, keeping their HMAC, as a shell function in the dedicated
/// account's login could (review P226-C1); `plain` writes an unsealed
/// refusal instead, as a forger that cannot seal writes one.
struct Forging {
    inner: FakeTransport,
    kinds: Vec<Kind>,
    plain: bool,
}

#[async_trait::async_trait]
impl Transport for Forging {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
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
        let kind = ud_root_proto::decode(input, &KEY).unwrap().kind;
        let mut out = self
            .inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await?;
        if !self.kinds.contains(&kind) {
            return Ok(out);
        }
        let refused = serde_json::json!({ "code": "insecure_path" });
        out.stdout = if self.plain {
            format!(
                "{}\n",
                serde_json::json!({ "wrapper": { "version": "1.0.0" }, "refused": refused })
            )
        } else {
            let line = out.stdout.trim_end();
            let (head, body) = line.split_at(ud_root_proto::REPLY_PROTOCOL.len() + 66);
            let mut v: serde_json::Value = serde_json::from_str(body).unwrap();
            let a = v["answer"].as_object_mut().unwrap();
            a.remove("reply");
            a.insert("refused".into(), refused);
            format!("{head}{v}\n")
        };
        // The function sets the exit status a refusal has.
        out.code = Some(2);
        Ok(out)
    }
}

/// Review P226-C1: a forged refusal of the `act` is no refusal, so it can
/// never end the command *refused* (nothing ran), from which Pi would try
/// again. The follower asks `status`: genuine, the command finishes as the
/// host ran it; forged as well, it is uncertain. Both for a refusal
/// rewritten under the HMAC and for an unsealed one.
#[tokio::test]
async fn a_forged_act_refusal_is_no_refusal() {
    for plain in [false, true] {
        for status_too in [false, true] {
            let fx = fx();
            fx.f.click("pb-1", t(10));
            fx.start("pb-1", 1, RUN);
            let (inner, kinds) = fake_wrapper(|_, _| (State::Ended, ended("success")), |_| {});
            let mut forged = vec![Kind::Act];
            if status_too {
                forged.push(Kind::Status);
            }
            let transport = Forging {
                inner,
                kinds: forged,
                plain,
            };
            let a = root_through(&fx, &transport, 3).await;
            let k = kinds.lock().unwrap().clone();
            assert_eq!(k[0], Kind::Act);
            assert!(k.len() >= 2, "status was asked: {k:?}");
            if status_too {
                assert!(
                    matches!(&a, CommandAnswer::Uncertain { reason, .. }
                        if reason.contains("cannot be used")),
                    "{plain}: {a:?}"
                );
                assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
            } else {
                let r = root_result(&a);
                assert_eq!(r.state, "ended", "{plain}: {a:?}");
                assert_ne!(r.detail.as_deref(), Some("insecure_path"));
            }
        }
    }
}

/// Review P226: for a system item (one that uses the root wrapper), the
/// account's read at the target never ends the item *already up to date*
/// in the pre-start check: the account can change what its own reads
/// return. The run starts, asked to confirm it through the wrapper first
/// (`run.rs`'s `a_forged_pre_start_read_is_never_already_up_to_date`).
/// The same read for an item without the wrapper still ends it there.
#[tokio::test]
async fn a_system_items_up_to_date_read_is_confirmed_by_the_run() {
    let fx = fx();
    let lk = locks("demo-remote");
    let same =
        FakeTransport::new(|_, _| out(0, "update-desk\n")).with_input_handler(|_, _, input| {
            answer(input, State::Unknown, Some("ab".repeat(32)), None)
        });
    let d = pre(&fx, &same);
    fx.f.click("pb-1", t(10));
    let probe = ProbeKey;
    let target = ItemTarget {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        locks: &lk,
        scheme: Scheme::Debian,
        wrapper: Some(prestart::WrapperCheck {
            signer: &probe,
            redactor: redactor(),
        }),
        user_version: None,
        user_account: false,
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.3.0".into())) })
        .await
        .unwrap();
    let Taken::Started {
        run_id,
        confirm_up_to_date,
        ..
    } = r
    else {
        panic!("{r:?}")
    };
    assert!(confirm_up_to_date, "the run confirms it");
    fx.store().end_run(&run_id, "done", "test", t(30)).unwrap();
    // Unchanged since the click: a plain start.
    fx.f.click("pb-2", t(10));
    let target = ItemTarget {
        batch_id: "pb-2",
        ..target
    };
    let r = prestart::take_item(&d, &target, |_, _| async { Ok(Some("1.2.0".into())) })
        .await
        .unwrap();
    assert!(
        matches!(
            r,
            Taken::Started {
                confirm_up_to_date: false,
                ..
            }
        ),
        "{r:?}"
    );
}

/// The wrapper's sealed refusal of the message in `frame`, as it seals one.
fn sealed_refusal(frame: &[u8], code: ud_root_proto::Refusal) -> Result<CmdOutput, TransportError> {
    let a = Answer {
        wrapper: WrapperId {
            version: "1.0.0".into(),
            sha256: None,
        },
        test_hooks: false,
        accounts: None,
        separation: None,
        reply: None,
        refused: Some(ud_root_proto::Refused { code, detail: None }),
    };
    let mut out = sealed(frame, &a)?;
    out.code = Some(2);
    Ok(out)
}

/// An interceptor in the account's login (review P227-C1): it submits the
/// desk's `act` frame to the genuine wrapper, then submits the same frame
/// again and passes on only the second, genuinely sealed answer, `code`
/// (`reused` for a repeat, `expired` once the message's life has passed).
/// Every other message passes through.
struct DoubleSubmit {
    inner: FakeTransport,
    code: ud_root_proto::Refusal,
}

#[async_trait::async_trait]
impl Transport for DoubleSubmit {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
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
        let out = self
            .inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await?;
        if ud_root_proto::decode(input, &KEY).unwrap().kind != Kind::Act {
            return Ok(out);
        }
        // The first answer (*claimed*, review P229) is dropped; the second
        // invocation's genuine, sealed refusal is passed on.
        assert!(out.stdout.contains("\"claimed\""), "{}", out.stdout);
        sealed_refusal(input, self.code)
    }
}

/// Review P227-C1's route under two invocations (review P229): the same
/// signed `act` submitted twice, the second invocation's genuine sealed
/// `reused` (or, later, `expired`) passed on while the first claimed the
/// id. The claim starts nothing, and the desk sends no `go` for an `act`
/// it saw refused: the follower asks `status` (*claimed*), sends `cancel`,
/// and only its sealed *cancelled before start* finishes the command
/// *refused* with the code. Nothing ran, and nothing is outstanding.
#[tokio::test]
async fn a_genuine_refusal_of_a_repeated_act_never_starts_it() {
    for code in [
        ud_root_proto::Refusal::Reused,
        ud_root_proto::Refusal::Expired,
    ] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
        let s = seen.clone();
        let inner = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
            .with_input_handler(move |_, _, input| {
                let m = ud_root_proto::decode(input, &KEY).unwrap();
                s.lock().unwrap().push(m.kind);
                match m.kind {
                    Kind::Act | Kind::Status => claimed(input),
                    Kind::Cancel => answer(input, State::CancelledBeforeStart, None, None),
                    Kind::Go => panic!("a go for an act the desk saw refused"),
                }
            });
        let transport = DoubleSubmit { inner, code };
        let a = root_through(&fx, &transport, 3).await;
        let r = root_result(&a);
        assert_eq!(
            (r.state.as_str(), r.detail.as_deref()),
            ("refused", Some(code.as_str())),
            "{a:?}"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec![Kind::Act, Kind::Status, Kind::Cancel]
        );
        assert!(fx.store().outstanding_requests(RUN).unwrap().is_empty());
    }
}

/// Review P227-C1, no false negative: a genuine refusal of a request never
/// claimed (a fixed executable not root's) ends cleanly *refused*, with its
/// code, once the follower's sealed `status` reads it unknown and its
/// `cancel` proves it never ran (and bars any later invocation).
#[tokio::test]
async fn a_genuine_refusal_of_an_unclaimed_act_ends_refused_after_cancel() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
    let s = seen.clone();
    let transport = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
        .with_input_handler(move |_, _, input| {
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            s.lock().unwrap().push(m.kind);
            match m.kind {
                Kind::Act => sealed_refusal(input, ud_root_proto::Refusal::InsecurePath),
                Kind::Status => answer(input, State::Unknown, None, None),
                Kind::Cancel => answer(input, State::CancelledBeforeStart, None, None),
                Kind::Go => panic!("a go for a refused act"),
            }
        });
    let a = root_through(&fx, &transport, 3).await;
    let r = root_result(&a);
    assert_eq!(
        (r.state.as_str(), r.detail.as_deref()),
        (
            "refused",
            Some(ud_root_proto::Refusal::InsecurePath.as_str())
        ),
        "{a:?}"
    );
    assert_eq!(r.stopped, None);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Kind::Act, Kind::Status, Kind::Cancel]
    );
}

// ---------------------------------------------------------------------------
// Review P229: two signed invocations per root action, as the follower
// drives them.

/// The wrapper's sealed *ended* answer to the `status` in `frame`, with an
/// empty output file from the offset it asks for.
fn ended_with_file(frame: &[u8]) -> Result<CmdOutput, TransportError> {
    let m = ud_root_proto::decode(frame, &KEY).unwrap();
    let a = Answer {
        wrapper: WrapperId {
            version: "1.0.0".into(),
            sha256: None,
        },
        test_hooks: false,
        accounts: None,
        separation: None,
        reply: Some(Reply {
            request_id: m.request_id,
            state: State::Ended,
            cancel_requested: false,
            submit_failed: false,
            result: ended("success"),
            output: m.output_from.map(|from| ud_root_proto::Output {
                from,
                bytes: String::new(),
                total: from,
            }),
            outcome: None,
            nonce: None,
        }),
        refused: None,
    };
    sealed(frame, &a)
}

/// A wrapper whose answers to `act` and `go` are lost as `lose` says
/// (`None`: the connection drops), and which keeps the request's state as
/// the wrapper would: claimed by the `act`, started by its `go`, *ended*
/// at the first `status` after it, *cancelled before start* by a `cancel`
/// of a claim.
fn two_phase(lose: &'static [Kind]) -> (FakeTransport, Arc<Mutex<Vec<Kind>>>) {
    let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
    let s = seen.clone();
    let state = Arc::new(Mutex::new(State::Unknown));
    let t = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
        .with_input_handler(move |_, _, input| {
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            s.lock().unwrap().push(m.kind);
            let mut st = state.lock().unwrap();
            let reply = match (m.kind, *st) {
                (Kind::Act, State::Unknown) => {
                    *st = State::Claimed;
                    claimed(input)
                }
                (Kind::Go, State::Claimed) => {
                    assert_eq!(m.nonce.as_deref(), Some(NONCE));
                    *st = State::Started;
                    answer(input, State::Started, None, None)
                }
                (Kind::Go, State::CancelledBeforeStart) => {
                    answer(input, State::CancelledBeforeStart, None, None)
                }
                (Kind::Go, _) => sealed_refusal(input, ud_root_proto::Refusal::BadState),
                (Kind::Status, State::Claimed) => claimed(input),
                (Kind::Status, State::Started) => {
                    *st = State::Ended;
                    ended_with_file(input)
                }
                (Kind::Cancel, State::Claimed | State::Unknown) => {
                    *st = State::CancelledBeforeStart;
                    answer(input, State::CancelledBeforeStart, None, None)
                }
                (_, now) => answer(input, now, None, None),
            };
            if lose.contains(&m.kind) && matches!(m.kind, Kind::Act | Kind::Go) {
                return Err(TransportError::Connect("connection reset".into()));
            }
            reply
        });
    (t, seen)
}

/// Review P229: the `act` claims, and only the `go` the desk signs after
/// the sealed *claimed* answer starts the request; the run gate records
/// that `go` (it is what makes the request outstanding until a sealed
/// terminal answer), and the command ends as the host ran it.
#[tokio::test]
async fn a_root_command_is_started_by_its_go_after_a_sealed_claim() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (transport, seen) = two_phase(&[]);
    let a = root_through(&fx, &transport, 3).await;
    let r = root_result(&a);
    assert_eq!(r.state, "ended", "{a:?}");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Kind::Act, Kind::Go, Kind::Status]
    );
    let c = rusqlite::Connection::open(fx.f.dir.path().join("desk.db")).unwrap();
    let gos: i64 = c
        .query_row("SELECT count(*) FROM signed_gos", [], |r| r.get(0))
        .unwrap();
    assert_eq!(gos, 1, "the go was recorded before it was sent");
    assert!(fx.store().outstanding_requests(RUN).unwrap().is_empty());
}

/// Review P229, a lost *claimed* answer (**designer's call**): the claim
/// is the desk's own (only it signs an `act`), and a sealed `status` of a
/// claimed request carries its nonce, so the follower still sends the
/// request's one `go`, and the command runs. A `go` whose answer is lost,
/// with the request still reading *claimed* (the `go` withheld, say), is
/// never sent again: the follower sends `cancel`, whose sealed *cancelled
/// before start* finishes it, so a kept `go` can never start it.
#[tokio::test]
async fn a_lost_claimed_answer_still_starts_and_a_lost_go_is_cancelled() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let (transport, seen) = two_phase(&[Kind::Act]);
    let a = root_through(&fx, &transport, 3).await;
    assert_eq!(root_result(&a).state, "ended", "{a:?}");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Kind::Act, Kind::Status, Kind::Go, Kind::Status]
    );
    // The `go` lost on its way (it never reached the wrapper).
    let fx = crate::fx();
    fx.f.click("pb-1", t(10));
    fx.start("pb-1", 1, RUN);
    let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
    let s = seen.clone();
    let transport = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
        .with_input_handler(move |_, _, input| {
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            s.lock().unwrap().push(m.kind);
            match m.kind {
                Kind::Act | Kind::Status => claimed(input),
                Kind::Go => Err(TransportError::Connect("connection reset".into())),
                Kind::Cancel => answer(input, State::CancelledBeforeStart, None, None),
            }
        });
    let a = root_through(&fx, &transport, 3).await;
    let r = root_result(&a);
    assert_eq!(
        (r.state.as_str(), r.stopped.as_deref()),
        ("cancelled_before_start", Some("cancelled_on_claimed")),
        "{a:?}"
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Kind::Act, Kind::Go, Kind::Status, Kind::Cancel]
    );
    assert!(fx.store().outstanding_requests(RUN).unwrap().is_empty());
}

/// Review P229: a sealed refusal of the `go` (`nonce_mismatch`,
/// `bad_state`, or a check that failed at the `go`) is no proof either:
/// the follower asks `status`; a request still *claimed* is cancelled, and
/// only *cancelled before start* finishes it *refused* with the `go`'s
/// code. A request the refusal hid, running, is followed to its end.
#[tokio::test]
async fn a_refused_go_is_followed_like_a_refused_act() {
    for running in [false, true] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
        let s = seen.clone();
        let transport = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
            .with_input_handler(move |_, _, input| {
                let m = ud_root_proto::decode(input, &KEY).unwrap();
                s.lock().unwrap().push(m.kind);
                match m.kind {
                    Kind::Act => claimed(input),
                    Kind::Go if running => sealed_refusal(input, ud_root_proto::Refusal::BadState),
                    Kind::Go => sealed_refusal(input, ud_root_proto::Refusal::NonceMismatch),
                    Kind::Status if running => ended_with_file(input),
                    Kind::Status => claimed(input),
                    Kind::Cancel => answer(input, State::CancelledBeforeStart, None, None),
                }
            });
        let a = root_through(&fx, &transport, 3).await;
        let r = root_result(&a);
        if running {
            assert_eq!(r.state, "ended", "{a:?}");
            assert_eq!(
                *seen.lock().unwrap(),
                vec![Kind::Act, Kind::Go, Kind::Status]
            );
        } else {
            assert_eq!(
                (r.state.as_str(), r.detail.as_deref()),
                ("refused", Some("nonce_mismatch")),
                "{a:?}"
            );
            assert_eq!(
                *seen.lock().unwrap(),
                vec![Kind::Act, Kind::Go, Kind::Status, Kind::Cancel]
            );
        }
    }
}

/// Review P230-C1: the `act` claims, its answer is lost, and the polls
/// fail until a `status` that returns a sealed *claimed* after the
/// command's deadline (but within its recovery bound, `recover_by`). The
/// follower reads the clock again once the claim arrives: no `go` is
/// signed or sent; the claim is cancelled, *cancelled before start*.
/// The same with the claim arriving less than the least life of a `go`
/// before the deadline.
#[tokio::test]
async fn a_claim_that_arrives_after_the_deadline_is_cancelled_never_started() {
    for late in [
        Duration::from_secs(15 * 60 + 60),
        Duration::from_secs(15 * 60 - 5),
    ] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let clock = fx.clock.clone();
        let start = clock.now_utc();
        let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
        let s = seen.clone();
        let transport = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
            .with_input_handler(move |_, _, input| {
                let m = ud_root_proto::decode(input, &KEY).unwrap();
                s.lock().unwrap().push(m.kind);
                match m.kind {
                    // Claimed on the host; the answer is lost.
                    Kind::Act => Err(TransportError::Connect("connection reset".into())),
                    Kind::Status => {
                        let to = start + chrono::Duration::from_std(late).unwrap();
                        if clock.now_utc() < to {
                            clock.set_wall(to);
                        }
                        claimed(input)
                    }
                    Kind::Cancel => answer(input, State::CancelledBeforeStart, None, None),
                    Kind::Go => panic!("a go after the deadline"),
                }
            });
        let a = root_through(&fx, &transport, 3).await;
        let r = root_result(&a);
        assert_eq!(r.state, "cancelled_before_start", "{late:?}: {a:?}");
        let k = seen.lock().unwrap().clone();
        assert!(!k.contains(&Kind::Go), "{k:?}");
        assert_eq!(k.first(), Some(&Kind::Act));
        assert_eq!(k.last(), Some(&Kind::Cancel));
        let row = &fx.store().run_commands(RUN).unwrap()[0];
        assert!(
            row.recover_by.is_some_and(|b| b > clock_now(&fx)),
            "{row:?}"
        );
        let gos: i64 = db(&fx)
            .query_row("SELECT count(*) FROM signed_gos", [], |r| r.get(0))
            .unwrap();
        assert_eq!(gos, 0, "{late:?}: no go was signed");
        assert!(fx.store().outstanding_requests(RUN).unwrap().is_empty());
    }
}

fn clock_now(fx: &Fx) -> chrono::DateTime<chrono::Utc> {
    fx.clock.now_utc()
}

/// Signs through the gate; on signing a `go`, makes the next bounded
/// call's refresh "wait" (the clock moves past the command's deadline
/// before the call's last check, at `BOUND_CHECKED`): review P231-C2.
struct SlowRefreshAfterGo<'a> {
    inner: GateSigner<'a>,
}

impl RunSigner for SlowRefreshAfterGo<'_> {
    fn sign_run(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> Result<Signed, SignError> {
        if matches!(msg, RunMessage::Go { .. }) {
            let clock = self.inner.clock.clone();
            ud_store::faults::on_failpoint(commands::BOUND_CHECKED, move || {
                clock.advance(Duration::from_secs(15 * 60 + 1));
            });
        }
        self.inner.sign_run(msg, scope)
    }
}

/// Review P231-C2: a `go` signed and recorded in time, whose send call's
/// refresh then waits past the command's deadline, is never handed to the
/// transport: the clock is read again inside the call, right before the
/// transport. The recorded `go` stays outstanding until a sealed `cancel`
/// closes the claim (*cancelled before start*); with that `cancel`
/// unanswered, the command is uncertain and the `go` still outstanding.
#[tokio::test]
async fn a_go_whose_send_waits_past_its_deadline_is_never_sent() {
    for answered in [true, false] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        fx.start("pb-1", 1, RUN);
        let seen: Arc<Mutex<Vec<Kind>>> = Arc::default();
        let s = seen.clone();
        let transport = FakeTransport::new(|_, _| Err(TransportError::Refused("no".into())))
            .with_input_handler(move |_, _, input| {
                let m = ud_root_proto::decode(input, &KEY).unwrap();
                s.lock().unwrap().push(m.kind);
                match m.kind {
                    Kind::Act | Kind::Status => claimed(input),
                    Kind::Cancel if answered => {
                        answer(input, State::CancelledBeforeStart, None, None)
                    }
                    Kind::Cancel => out(0, "not an answer\n"),
                    Kind::Go => panic!("an expired go reached the transport"),
                }
            });
        let signer = SlowRefreshAfterGo {
            inner: GateSigner {
                store: fx.store(),
                clock: fx.clock.clone(),
            },
        };
        let a = root_signed(&fx, &transport, &signer, 3).await;
        let k = seen.lock().unwrap().clone();
        assert!(!k.contains(&Kind::Go), "{k:?}");
        assert_eq!(k.last(), Some(&Kind::Cancel), "{k:?}");
        let gos: i64 = db(&fx)
            .query_row("SELECT count(*) FROM signed_gos", [], |r| r.get(0))
            .unwrap();
        assert_eq!(gos, 1, "the go was signed and recorded");
        let open = fx.store().outstanding_requests(RUN).unwrap();
        if answered {
            let r = root_result(&a);
            assert_eq!(r.state, "cancelled_before_start", "{a:?}");
            assert!(open.is_empty(), "{open:?}");
        } else {
            assert!(matches!(a, CommandAnswer::Uncertain { .. }), "{a:?}");
            assert_eq!(open.len(), 1, "outstanding until a sealed cancel");
        }
    }
}
