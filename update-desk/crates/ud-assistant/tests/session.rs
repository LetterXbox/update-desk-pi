//! The session state machine against `fake_pi` (DESIGN 7.6).

mod common;

use std::time::Duration;

use common::{Fake, quick, until};
use tokio::sync::mpsc::UnboundedReceiver;
use ud_assistant::rpc::{Inbound, RpcOptions};
use ud_assistant::session::{Session, SessionError, SessionEvent, SessionState};

fn start(f: &Fake, flags: &str, opts: RpcOptions) -> (Session, UnboundedReceiver<SessionEvent>) {
    start_env(f, flags, opts, &[])
}

fn start_env(
    f: &Fake,
    flags: &str,
    opts: RpcOptions,
    env: &[(&str, &str)],
) -> (Session, UnboundedReceiver<SessionEvent>) {
    let (client, inbound) = f.spawn(flags, opts, env);
    Session::start(client, inbound)
}

async fn next(rx: &mut UnboundedReceiver<SessionEvent>) -> SessionEvent {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("an event in time")
        .expect("the session is still reporting")
}

/// Events up to and including `Settled` or `Stopped`.
async fn until_end(rx: &mut UnboundedReceiver<SessionEvent>) -> Vec<SessionEvent> {
    let mut out = Vec::new();
    loop {
        let e = next(rx).await;
        let end = matches!(e, SessionEvent::Settled { .. } | SessionEvent::Stopped(_));
        out.push(e);
        if end {
            return out;
        }
    }
}

async fn state(s: &Session, want: SessionState) {
    let mut w = s.watch();
    tokio::time::timeout(Duration::from_secs(10), w.wait_for(|x| *x == want))
        .await
        .unwrap_or_else(|_| panic!("state {want:?} not reached; at {:?}", s.state()))
        .unwrap();
}

#[tokio::test]
async fn run_ends_at_agent_settled_not_agent_end() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "", RpcOptions::default());
    let run = s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    let types: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::Run { event, .. } => event["type"].as_str(),
            _ => None,
        })
        .collect();
    assert_eq!(
        types,
        [
            "agent_start",
            "message_update",
            "agent_end",
            "agent_settled"
        ]
    );
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run,
            aborted: false
        })
    );
    assert_eq!(s.state(), SessionState::Idle);
    // A second message is accepted once settled.
    s.send("again".into()).await.unwrap();
    until_end(&mut rx).await;
}

#[tokio::test]
async fn events_before_prompt_response_attributed() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "settled_before_response", RpcOptions::default());
    let run = s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert!(
        events
            .iter()
            .all(|e| matches!(e, SessionEvent::Run { run: r, .. } | SessionEvent::Settled { run: r, .. } if *r == run)),
        "{events:?}"
    );
    assert_eq!(events.len(), 5);
    state(&s, SessionState::Idle).await;
}

#[tokio::test]
async fn queued_disposition_stops_session() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "queued", quick());
    s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => assert_eq!(r.class, "protocol_queued"),
        e => panic!("{e:?}"),
    }
    assert_eq!(s.state(), SessionState::Stopped);
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
    assert_eq!(s.send("again".into()).await, Err(SessionError::Stopped));
}

#[tokio::test]
async fn nonempty_queue_update_stops_session() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "queue_update", quick());
    s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => assert_eq!(r.class, "protocol_queue_not_empty"),
        e => panic!("{e:?}"),
    }
    assert_eq!(s.state(), SessionState::Stopped);
}

#[tokio::test]
async fn prompt_response_timeout_is_uncertain_no_resend() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "no_prompt_response", quick());
    s.send("hello".into()).await.unwrap();
    let mut w = s.watch();
    let saw_uncertain =
        tokio::spawn(async move { w.wait_for(|x| *x == SessionState::Uncertain).await.is_ok() });
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => {
            assert_eq!(r.class, "prompt_response_timeout");
            assert_eq!(
                r.text,
                "The last message may or may not have been processed"
            );
        }
        e => panic!("{e:?}"),
    }
    assert!(saw_uncertain.await.unwrap());
    // One prompt, then abort; the prompt was never re-sent.
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
}

#[tokio::test]
async fn busy_rejects_second_message_409() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold", quick());
    s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    assert_eq!(s.send("second".into()).await, Err(SessionError::Busy));
    assert_eq!(f.stdin_types(), ["prompt"]);
    s.stop().await;
    until_end(&mut rx).await;
}

#[tokio::test]
async fn stop_sends_abort_and_waits_settled() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold", RpcOptions::default());
    let run = s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled { run, aborted: true })
    );
    assert_eq!(s.state(), SessionState::Idle);
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
    // The session continues.
    s.send("next".into()).await.unwrap();
}

#[tokio::test]
async fn stop_without_settled_shuts_down_after_15s() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold,ignore_abort", quick());
    s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    s.stop().await;
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => {
            assert_eq!(r.class, "stop_not_settled");
            assert_eq!(r.text, "Assistant stopped");
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(s.state(), SessionState::Stopped);
    until(|| f.log().iter().any(|l| l == "eof")).await;
}

/// Gate 0b V5: `abort`'s response comes after `agent_settled`. The run ends
/// at `agent_settled`; the late response is matched by id and dropped, and
/// nothing of it reaches the next run.
#[tokio::test]
async fn abort_response_after_settled_is_discarded() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold", RpcOptions::default());
    let run = s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled { run, aborted: true })
    );
    let run2 = s.send("next".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: run2,
            aborted: true
        })
    );
    assert!(
        events.iter().all(|e| match e {
            SessionEvent::Run { run, .. } | SessionEvent::Settled { run, .. } => *run == run2,
            _ => false,
        }),
        "{events:?}"
    );
    assert_eq!(f.stdin_types(), ["prompt", "abort", "prompt", "abort"]);
}

/// Stop ends the run at `agent_settled` and does not wait for `abort`'s
/// response, which may never come.
#[tokio::test]
async fn stop_does_not_wait_for_abort_response() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold,no_abort_response", quick());
    let run = s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled { run, aborted: true })
    );
    assert_eq!(s.state(), SessionState::Idle);
    // Still idle after the response timeout has passed.
    tokio::time::sleep(quick().response_timeout * 2).await;
    assert_eq!(s.state(), SessionState::Idle);
}

/// Review P40-C3: a `queued` response that arrives during Stop still stops
/// the session.
#[tokio::test]
async fn stop_while_sending_still_refuses_queued() {
    let f = Fake::new();
    let (s, mut rx) = start_env(
        &f,
        "respond_on_abort",
        quick(),
        &[("FAKE_PI_DISPOSITION", "queued")],
    );
    s.send("hello".into()).await.unwrap();
    assert_eq!(s.state(), SessionState::Sending);
    s.stop().await;
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => assert_eq!(r.class, "protocol_queued"),
        e => panic!("{e:?}"),
    }
    assert_eq!(s.state(), SessionState::Stopped);
}

/// A `started` response during Stop: the run is aborted and settles.
#[tokio::test]
async fn stop_while_sending_aborts_started_run() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "respond_on_abort", quick());
    let run = s.send("hello".into()).await.unwrap();
    s.stop().await;
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled { run, aborted: true })
    );
    assert_eq!(s.state(), SessionState::Idle);
}

/// Whether Pi answered a prompt: an accepted or refused prompt was
/// answered, one whose response never came or made no sense was not
/// (review P55-C1).
#[tokio::test]
async fn answered_only_when_pi_answered_the_prompt() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "", quick());
    let run = s.send("hello".into()).await.unwrap();
    until_end(&mut rx).await;
    assert!(s.answered(run));
    assert!(!s.answered(run + 1));

    let f = Fake::new();
    let (s, mut rx) = start(&f, "refuse_prompt", quick());
    let run = s.send("hello".into()).await.unwrap();
    assert!(matches!(
        next(&mut rx).await,
        SessionEvent::NotStarted { .. }
    ));
    assert!(s.answered(run));

    // Answered while Stop waited.
    let f = Fake::new();
    let (s, mut rx) = start(&f, "respond_on_abort", quick());
    let run = s.send("hello".into()).await.unwrap();
    s.stop().await;
    until_end(&mut rx).await;
    assert!(s.answered(run));

    for flags in ["no_prompt_response", "queued", "exit_unanswered"] {
        let f = Fake::new();
        let (s, mut rx) = start(&f, flags, quick());
        let run = s.send("hello".into()).await.unwrap();
        let events = until_end(&mut rx).await;
        assert!(
            matches!(events.last(), Some(SessionEvent::Stopped(_))),
            "{flags}: {events:?}"
        );
        assert!(!s.answered(run), "{flags}");
    }
}

/// Review P40-C4: a message sent while Stop is waiting is refused, not
/// held until the session is idle again.
#[tokio::test]
async fn send_during_stop_is_busy() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold,slow_abort", RpcOptions::default());
    s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    let s = std::sync::Arc::new(s);
    let stopper = {
        let s = s.clone();
        tokio::spawn(async move { s.stop().await })
    };
    until(|| f.stdin_types().len() == 2).await;
    assert_eq!(s.send("second".into()).await, Err(SessionError::Busy));
    stopper.await.unwrap();
    until_end(&mut rx).await;
    assert_eq!(s.state(), SessionState::Idle);
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
}

/// Review P41-C1: a message sent while `abort` itself waits for stdin is
/// refused too, every time (the old race let it through about half the
/// time, so the scenario runs eight times).
#[tokio::test]
async fn send_during_blocked_abort_write_is_busy() {
    for _ in 0..8 {
        let f = Fake::new();
        let (s, mut rx) = start(&f, "hold,big_dialog", RpcOptions::default());
        s.send("first".into()).await.unwrap();
        // The dialog's cancellation now fills stdin while the fake reads none.
        loop {
            if let SessionEvent::DialogCancelled { .. } = next(&mut rx).await {
                break;
            }
        }
        let s = std::sync::Arc::new(s);
        let stopper = {
            let s = s.clone();
            tokio::spawn(async move { s.stop().await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(s.send("second".into()).await, Err(SessionError::Busy));
        stopper.await.unwrap();
        until_end(&mut rx).await;
        assert_eq!(s.state(), SessionState::Idle);
        let prompts = f.stdin_types().iter().filter(|t| *t == "prompt").count();
        assert_eq!(prompts, 1);
    }
}

/// Review P43-C1: a send given up while the command queue is full leaves
/// nothing reserved. Eight Stops fill the queue without the session's task
/// running (one thread); the send is refused at once, and once the Stops
/// are handled a message is accepted.
#[tokio::test]
async fn cancelled_send_leaves_no_reservation() {
    let f = Fake::new();
    let (s, _rx) = start(&f, "", RpcOptions::default());
    for _ in 0..8 {
        tokio::select! {
            biased;
            () = s.stop() => {}
            () = std::future::ready(()) => {}
        }
    }
    let r = tokio::select! {
        biased;
        r = s.send("refused".into()) => Some(r),
        () = std::future::ready(()) => None,
    };
    assert_eq!(r, Some(Err(SessionError::Busy)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.state(), SessionState::Idle);
    assert!(s.send("accepted".into()).await.is_ok());
}

/// End is not held up by a prompt that waits for stdin (the fake reads
/// nothing for 5 s; the write deadline is 15 s). It takes only the
/// shutdown ladder, short here.
#[tokio::test]
async fn end_not_held_up_by_stalled_prompt_write() {
    let f = Fake::new();
    let opts = RpcOptions {
        write_deadline: Duration::from_secs(15),
        ..quick()
    };
    let (s, mut rx) = start_env(&f, "small_stdin", opts, &[("FAKE_PI_STALL_MS", "5000")]);
    until(|| f.log().iter().any(|l| l == "ready")).await;
    let s = std::sync::Arc::new(s);
    let sender = {
        let s = s.clone();
        tokio::spawn(async move { s.send("x".repeat(16 * 1024)).await })
    };
    state(&s, SessionState::Sending).await;
    let t0 = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(3), s.end())
        .await
        .expect("End answered while the prompt waits for stdin");
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert_eq!(sender.await.unwrap(), Err(SessionError::Stopped));
    assert_eq!(s.state(), SessionState::Stopped);
    let events = until_end(&mut rx).await;
    assert!(matches!(events.last(), Some(SessionEvent::Stopped(_))));
}

/// Review P44-C1: End is not held up by the `abort` a `queued` response
/// calls for, when it waits behind a stalled cancellation.
#[tokio::test]
async fn end_not_held_up_by_protocol_abort() {
    let f = Fake::new();
    let (s, _rx) = start(&f, "queued,big_dialog", quick());
    // Written; the `queued` response then calls for `abort`, which waits
    // behind the dialog's 128 KiB cancellation (the fake reads no stdin
    // for 3 s).
    s.send("hello".into()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_ne!(s.state(), SessionState::Stopped);
    // Why it stops was decided before the abort was written (review
    // P58-C5).
    assert_eq!(s.stopping().map(|r| r.class), Some("protocol_queued"));
    tokio::time::timeout(Duration::from_secs(2), s.end())
        .await
        .expect("End answered while the protocol abort waits for stdin");
    assert_eq!(s.state(), SessionState::Stopped);
    assert_eq!(s.stopping().map(|r| r.class), Some("protocol_queued"));
}

/// A Stop sent after a message was submitted is behind it: it aborts that
/// run, never an idle session with the prompt still to come (review
/// P58-C2).
#[tokio::test]
async fn stop_after_submit_aborts_that_run() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold", quick());
    let submitted = s.submit("hello".into()).unwrap();
    assert_eq!(submitted.run, 1);
    s.stop().await;
    assert_eq!(submitted.written().await, Ok(1));
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: 1,
            aborted: true
        })
    );
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
    // The next run is 2.
    assert_eq!(s.submit("again".into()).unwrap().run, 2);
}

/// Review P42-C1: admission is decided when a message is sent. Another
/// thread holding the state's watch lock stalls the session's own task just
/// as it would make the session idle; a message sent meanwhile is still
/// refused at once, because the Stop has not completed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_decided_at_submission() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "hold,slow_abort", RpcOptions::default());
    s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    let s = std::sync::Arc::new(s);
    let stopper = {
        let s = s.clone();
        tokio::spawn(async move { s.stop().await })
    };
    until(|| f.stdin_types().len() == 2).await;
    let w = s.watch();
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _held = w.borrow();
        held_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
    });
    held_rx.recv().unwrap();
    let quick_send = |m: &'static str| {
        let s = s.clone();
        async move { tokio::time::timeout(Duration::from_millis(500), s.send(m.into())).await }
    };
    assert_eq!(quick_send("second").await, Ok(Err(SessionError::Busy)));
    // The run settles now (500 ms after abort); the session's task is
    // stuck publishing it. (A blocked worker also stalls tokio's timers, so
    // this waits on the thread.)
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(quick_send("third").await, Ok(Err(SessionError::Busy)));
    holder.join().unwrap();
    stopper.await.unwrap();
    until_end(&mut rx).await;
    state(&s, SessionState::Idle).await;
    s.send("fourth".into()).await.unwrap();
    until(|| f.stdin_types().iter().filter(|t| *t == "prompt").count() == 2).await;
    // Only "first" and "fourth" were ever written.
    let prompts: Vec<String> = f
        .stdin()
        .iter()
        .filter(|r| r["type"] == "prompt")
        .map(|r| r["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts, ["first", "fourth"]);
}

/// Review P42-C4: Stop's deadline holds while events are waiting. The
/// backlog builds up while `abort` waits for stdin (the session takes no
/// events then); with a 20 ms deadline, the session stops partway through
/// it instead of taking every event first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_deadline_holds_with_events_waiting() {
    const BACKLOG: usize = 300_000;
    let f = Fake::new();
    let opts = RpcOptions {
        stop_timeout: Duration::from_millis(20),
        ..RpcOptions::default()
    };
    let (client, _own) = f.spawn("hold,ignore_abort,big_dialog", opts, &[]);
    // The test supplies the session's events itself.
    let (tx, inbound) = tokio::sync::mpsc::unbounded_channel();
    let (s, mut rx) = Session::start(client, inbound);
    s.send("first".into()).await.unwrap();
    state(&s, SessionState::Running).await;
    let backlog: Vec<Inbound> = (0..BACKLOG)
        .map(|_| Inbound::Event(serde_json::json!({ "type": "message_update" })))
        .collect();
    let s = std::sync::Arc::new(s);
    let stopper = {
        let s = s.clone();
        tokio::spawn(async move { s.stop().await })
    };
    // `abort` now waits behind the 128 KiB cancellation for 300 ms.
    tokio::time::sleep(Duration::from_millis(50)).await;
    for e in backlog {
        tx.send(e).unwrap();
    }
    stopper.await.unwrap();
    let mut taken = 0usize;
    loop {
        match next(&mut rx).await {
            SessionEvent::Run { .. } => taken += 1,
            SessionEvent::Stopped(r) => {
                assert_eq!(r.class, "stop_not_settled");
                break;
            }
            _ => {}
        }
    }
    assert!(taken < BACKLOG, "{taken}");
}

/// The prompt's deadline holds too while events keep coming.
#[tokio::test]
async fn prompt_deadline_holds_under_event_stream() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "no_prompt_response,event_stream", quick());
    let t0 = std::time::Instant::now();
    s.send("first".into()).await.unwrap();
    loop {
        if let SessionEvent::Stopped(r) = next(&mut rx).await {
            assert_eq!(r.class, "prompt_response_timeout");
            break;
        }
    }
    // 600 ms for the prompt, up to 600 ms more for abort and settlement.
    assert!(
        t0.elapsed() < Duration::from_millis(2500),
        "{:?}",
        t0.elapsed()
    );
}

/// Review P40-C6: events that came before the missing response are passed
/// on, and their settlement counts, so the stop does not wait for one.
#[tokio::test]
async fn uncertain_keeps_buffered_settlement() {
    let f = Fake::new();
    let opts = RpcOptions {
        response_timeout: Duration::from_millis(1000),
        ..quick()
    };
    let (s, mut rx) = start(&f, "settle_without_response", opts);
    let t0 = std::time::Instant::now();
    let run = s.send("hello".into()).await.unwrap();
    let mut events = Vec::new();
    loop {
        let e = next(&mut rx).await;
        let end = matches!(e, SessionEvent::Stopped(_));
        events.push(e);
        if end {
            break;
        }
    }
    let elapsed = t0.elapsed();
    assert!(
        events.contains(&SessionEvent::Settled {
            run,
            aborted: false
        }),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(e,
        SessionEvent::Run { event, .. } if event["type"] == "message_update")));
    match events.last() {
        Some(SessionEvent::Stopped(r)) => assert_eq!(r.class, "prompt_response_timeout"),
        e => panic!("{e:?}"),
    }
    // One timeout for the prompt; none more for a settlement already seen.
    assert!(elapsed < Duration::from_millis(1800), "{elapsed:?}");
    assert_eq!(f.stdin_types(), ["prompt", "abort"]);
}

/// Every path above writes only allowlisted records.
#[tokio::test]
async fn stdin_never_receives_bash_or_clear_queue() {
    let allowed = [
        "prompt",
        "abort",
        "get_state",
        "get_available_models",
        "get_session_stats",
        "extension_ui_response",
    ];
    for flags in [
        "",
        "dialogs",
        "hold",
        "queued",
        "no_prompt_response",
        "queue_update",
    ] {
        let f = Fake::new();
        let (s, mut rx) = start(&f, flags, quick());
        let _ = s.send("hello".into()).await;
        if flags == "hold" {
            state(&s, SessionState::Running).await;
            s.stop().await;
        }
        until_end(&mut rx).await;
        s.end().await;
        for t in f.stdin_types() {
            assert!(allowed.contains(&t.as_str()), "{flags}: {t}");
        }
        for r in f.stdin() {
            assert!(r.get("streamingBehavior").is_none(), "{r}");
        }
    }
}

#[tokio::test]
async fn crlf_and_u2028_events_pass_through() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "u2028_crlf", RpcOptions::default());
    s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert!(events.iter().any(|e| matches!(e,
        SessionEvent::Run { event, .. } if event["delta"] == "a\u{2028}b")));
}

#[tokio::test]
async fn unexpected_exit_stops_session() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "exit_on_prompt", quick());
    s.send("first".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    match events.last() {
        Some(SessionEvent::Stopped(r)) => {
            assert_eq!(r.class, "pi_exited");
            assert_eq!(r.text, "Assistant stopped");
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(s.state(), SessionState::Stopped);
}

/// Why a session is stopping is known from when it begins to, and is the
/// first reason: Pi's exit here, not the End that follows (review P57-C6).
#[tokio::test]
async fn stopping_reason_latched() {
    let f = Fake::new();
    let (s, mut rx) = start(&f, "exit_on_prompt", quick());
    assert_eq!(s.stopping(), None);
    s.send("hello".into()).await.unwrap();
    let events = until_end(&mut rx).await;
    assert!(matches!(events.last(), Some(SessionEvent::Stopped(_))));
    assert_eq!(s.stopping().map(|r| r.class), Some("pi_exited"));
    s.end().await;
    assert_eq!(s.stopping().map(|r| r.class), Some("pi_exited"));

    let f = Fake::new();
    let (s, _rx) = start(&f, "", quick());
    s.end().await;
    assert_eq!(s.stopping().map(|r| r.class), Some("session_ended"));
}

/// Giving up on a prompt's response ends in stopping, so that is decided
/// as soon as it starts (review P58-C5).
#[tokio::test]
async fn giving_up_decides_the_stop() {
    let f = Fake::new();
    let (s, _rx) = start(&f, "no_prompt_response,ignore_abort", quick());
    s.send("hello".into()).await.unwrap();
    state(&s, SessionState::Uncertain).await;
    assert_eq!(
        s.stopping().map(|r| r.class),
        Some("prompt_response_timeout")
    );
    state(&s, SessionState::Stopped).await;
}

/// A Stop for a run that has ended stops nothing, even if another run is
/// active by the time it arrives (review P59-C1). Run 2 is held until the
/// Stop has been answered, so it is active throughout (review P60-C1).
#[tokio::test]
async fn late_stop_for_an_ended_run_stops_nothing() {
    let f = Fake::new();
    let release = f.dir.path().join("release");
    let (s, mut rx) = start_env(
        &f,
        "",
        quick(),
        &[("FAKE_PI_RELEASE", release.to_str().unwrap())],
    );
    std::fs::write(release.with_extension("1"), "").unwrap();
    let one = s.send("one".into()).await.unwrap();
    until_end(&mut rx).await;
    let two = s.send("two".into()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), s.stop_run(one))
        .await
        .expect("answered at once, run 2 still held");
    std::fs::write(release.with_extension("2"), "").unwrap();
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run: two,
            aborted: false
        })
    );
    assert_eq!(f.stdin_types(), ["prompt", "prompt"]);
    // A Stop for the active run aborting it is
    // `stop_after_submit_aborts_that_run`.
}

/// A Stop for another run, arriving while a prompt is stuck being
/// written, is answered at once and does not abort the prompt's run
/// (review P59-C1).
#[tokio::test]
async fn stop_for_another_run_during_a_prompt_write_stops_nothing() {
    let f = Fake::new();
    let opts = RpcOptions {
        write_deadline: Duration::from_secs(15),
        ..quick()
    };
    // Stdin is not read until the Stop has been answered (review P60-C1).
    let stall = f.dir.path().join("stall");
    let (s, mut rx) = start_env(
        &f,
        "small_stdin",
        opts,
        &[("FAKE_PI_STALL_FILE", stall.to_str().unwrap())],
    );
    until(|| f.log().iter().any(|l| l == "ready")).await;
    let sent = s.submit("x".repeat(16 * 1024)).unwrap();
    state(&s, SessionState::Sending).await;
    tokio::time::timeout(Duration::from_secs(2), s.stop_run(sent.run + 5))
        .await
        .expect("answered while the prompt waits for stdin");
    std::fs::write(&stall, "").unwrap();
    let run = sent.written().await.unwrap();
    let events = until_end(&mut rx).await;
    assert_eq!(
        events.last(),
        Some(&SessionEvent::Settled {
            run,
            aborted: false
        })
    );
    assert_eq!(f.stdin_types(), ["prompt"]);
}
