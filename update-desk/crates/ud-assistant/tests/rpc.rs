//! The RPC client against `fake_pi` (DESIGN 7.5, 7.6).

mod common;

use std::os::unix::process::ExitStatusExt;
use std::time::Duration;

use common::{Fake, quick, until};
use ud_assistant::rpc::{Closed, Inbound, Outgoing, RpcError, RpcOptions};
use ud_core::redact::SecretMatcher;

async fn closed(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Inbound>) -> Closed {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
        {
            Some(Inbound::Closed(c)) => return c,
            Some(_) => {}
            None => panic!("ended without Closed"),
        }
    }
}

#[tokio::test]
async fn oversized_record_kills_with_class() {
    let f = Fake::new();
    let (mut client, mut rx) = f.spawn("oversized", quick(), &[]);
    let prompt = client
        .send(Outgoing::Prompt {
            message: "hi".into(),
        })
        .await
        .unwrap()
        .unwrap();
    let c = closed(&mut rx).await;
    assert_eq!(c, Closed::RecordTooLarge);
    assert_eq!(c.class(), "protocol_record_too_large");
    // The waiting command learns the child is gone, and the child was
    // killed rather than left running.
    assert!(prompt.await.is_err());
    let status = client.shutdown().await.unwrap();
    assert_eq!(status.signal(), Some(9));
}

#[tokio::test]
async fn responses_correlated_out_of_order() {
    let f = Fake::new();
    let (client, _rx) = f.spawn("reverse", RpcOptions::default(), &[]);
    let (state, stats) = tokio::join!(
        client.call(Outgoing::GetState),
        client.call(Outgoing::GetSessionStats)
    );
    let (state, stats) = (state.unwrap(), stats.unwrap());
    assert_eq!(state.command, "get_state");
    assert_eq!(state.data["for"], "get_state");
    assert_eq!(stats.command, "get_session_stats");
    assert_eq!(stats.data["for"], "get_session_stats");
    // The fake answered get_session_stats first.
    let types = f.stdin_types();
    assert_eq!(types, ["get_state", "get_session_stats"]);
}

#[tokio::test]
async fn extension_dialog_auto_cancelled() {
    let f = Fake::new();
    let (_client, mut rx) = f.spawn("dialogs", quick(), &[]);
    let got = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        got,
        Inbound::DialogCancelled {
            method: "select".into()
        }
    );
    until(|| f.stdin().len() == 1).await;
    assert_eq!(
        f.stdin()[0],
        serde_json::json!({ "type": "extension_ui_response", "id": "d1", "cancelled": true })
    );
}

/// A cancellation goes only to a dialog that is pending: not to a
/// fire-and-forget request, and not twice to the same id.
#[tokio::test]
async fn ui_response_only_cancel_for_pending_id() {
    let f = Fake::new();
    let (client, _rx) = f.spawn("dialogs", RpcOptions::default(), &[]);
    // A response follows the three requests on stdout, so once it is in,
    // the reader has handled them; stdin is written in order, so once a
    // second command is answered, the fake has read every cancellation.
    client.call(Outgoing::GetState).await.unwrap();
    client.call(Outgoing::GetSessionStats).await.unwrap();
    let stdin = f.stdin();
    let cancels: Vec<_> = stdin
        .iter()
        .filter(|r| r["type"] == "extension_ui_response")
        .collect();
    assert_eq!(cancels.len(), 1, "{stdin:?}");
    assert_eq!(cancels[0]["id"], "d1");
    assert!(stdin.iter().all(|r| r["id"] != "n1"));
}

#[tokio::test]
async fn stderr_capped_redacted_not_parsed() {
    let f = Fake::new();
    let secret = "syntheticStderrSecret42";
    f.redactor.add(SecretMatcher::new(secret));
    let (client, _rx) = f.spawn(
        "stderr_noise",
        RpcOptions::default(),
        &[("FAKE_PI_SECRET", secret)],
    );
    // `ud-1` is the id of this first command; the fake printed a response
    // for it on stderr, which must not answer it.
    let r = client.call(Outgoing::GetState).await.unwrap();
    assert_eq!(r.data["model"]["id"], "fake-model");
    until(|| client.stderr().dropped > 0).await;
    let log = client.stderr();
    assert!(!log.text.contains(secret));
    assert!(log.text.contains("diagnostic with [REDACTED] in it"));
    assert!(log.text.len() <= 256 * 1024 + 64, "{}", log.text.len());
    assert!(log.dropped > 0);
}

#[tokio::test]
async fn stdin_close_then_term_then_kill() {
    let f = Fake::new();
    let (mut client, _rx) = f.spawn("ignore_term", quick(), &[]);
    // Let it install its handler.
    client.call(Outgoing::GetState).await.unwrap();
    let status = client.shutdown().await.unwrap();
    assert_eq!(status.signal(), Some(9));
    let log = f.log();
    let eof = log.iter().position(|l| l == "eof").expect("stdin closed");
    let term = log.iter().position(|l| l == "term").expect("SIGTERM sent");
    assert!(eof < term, "{log:?}");
    // Without `ignore_term`, closing stdin is enough.
    let f = Fake::new();
    let (mut client, _rx) = f.spawn("", quick(), &[]);
    let status = client.shutdown().await.unwrap();
    assert_eq!(status.code(), Some(0));
    assert!(!f.log().iter().any(|l| l == "term"));
    // Reaped: the ID is no longer ours, and nothing signals it (review
    // P42-C3).
    assert!(!client.kill());
}

#[tokio::test]
async fn call_times_out() {
    let f = Fake::new();
    let (client, _rx) = f.spawn("no_prompt_response", quick(), &[]);
    let r = client
        .call(Outgoing::Prompt {
            message: "hi".into(),
        })
        .await;
    assert_eq!(r, Err(RpcError::Timeout));
}

/// Review P40-C1: a key across the stderr cap is still redacted; nothing of
/// it is kept.
#[tokio::test]
async fn stderr_key_across_cap_never_shown() {
    let f = Fake::new();
    let secret = "syntheticStraddleSecret42";
    f.redactor.add(SecretMatcher::new(secret));
    let opts = RpcOptions {
        stderr_cap: 1024,
        ..quick()
    };
    let (mut client, _rx) = f.spawn(
        "stderr_straddle",
        opts,
        &[("FAKE_PI_SECRET", secret), ("FAKE_PI_PAD", "1000")],
    );
    // Shutdown returns once stderr is drained.
    client.shutdown().await;
    let log = client.stderr();
    assert!(log.dropped > 0);
    for n in 8..=secret.len() {
        assert!(!log.text.contains(&secret[..n]), "prefix {n}: {}", log.text);
    }
    assert!(log.text.len() <= 1024);
}

/// Review P40-C7: the cap bounds the text kept, not the bytes read.
#[tokio::test]
async fn stderr_cap_bounds_kept_text() {
    let f = Fake::new();
    let opts = RpcOptions {
        stderr_cap: 32,
        ..quick()
    };
    let (mut client, _rx) = f.spawn("stderr_invalid", opts, &[]);
    client.shutdown().await;
    let log = client.stderr();
    assert!(log.dropped > 0);
    assert!(log.text.len() <= 32, "{}", log.text.len());
    assert!(log.text.starts_with('\u{fffd}'));
}

async fn next_inbound(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Inbound>) -> Inbound {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

/// Review P40-C2: stdout is read while stdin is stalled (the fake reads no
/// stdin for 3 s while its dialogs' cancellations fill the pipe).
#[tokio::test]
async fn reader_not_blocked_by_stalled_stdin() {
    let f = Fake::new();
    let (_client, mut rx) = f.spawn(
        "dialog_flood",
        quick(),
        &[("FAKE_PI_DIALOGS", "40"), ("FAKE_PI_STALL_MS", "3000")],
    );
    let t0 = std::time::Instant::now();
    loop {
        match next_inbound(&mut rx).await {
            Inbound::Event(e) if e["type"] == "marker" => break,
            Inbound::DialogCancelled { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(
        t0.elapsed() < Duration::from_millis(2000),
        "{:?}",
        t0.elapsed()
    );
}

/// More dialogs waiting than `MAX_QUEUED_CANCELS` is a flood: the child is
/// killed rather than the reader waiting.
#[tokio::test]
async fn dialog_flood_kills_child() {
    let f = Fake::new();
    let (mut client, mut rx) = f.spawn(
        "dialog_flood",
        quick(),
        &[("FAKE_PI_DIALOGS", "100"), ("FAKE_PI_STALL_MS", "3000")],
    );
    let t0 = std::time::Instant::now();
    assert_eq!(closed(&mut rx).await, Closed::DialogFlood);
    // At once: not after the fake reads stdin again (3 s) or a write times
    // out (5 s), which is what a reader waiting for the writer would see.
    assert!(
        t0.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t0.elapsed()
    );
    assert_eq!(Closed::DialogFlood.class(), "protocol_dialog_flood");
    let status = client.shutdown().await.unwrap();
    assert_eq!(status.signal(), Some(9));
}

/// Running (not a zombie) is what matters: the kernel's own reaping of an
/// orphan is not ours to wait for.
fn alive(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            s.rsplit(')')
                .next()
                .map(|r| !r.trim_start().starts_with('Z'))
        })
        .unwrap_or(false)
}

async fn child_pid(f: &Fake) -> String {
    until(|| f.log().iter().any(|l| l.starts_with("child "))).await;
    f.log()
        .iter()
        .find_map(|l| l.strip_prefix("child "))
        .unwrap()
        .to_owned()
}

/// Review P40-C5: shutdown and drop also end the child's descendants.
#[tokio::test]
async fn process_group_ends_with_shutdown_and_drop() {
    let f = Fake::new();
    let (mut client, _rx) = f.spawn("spawn_child", quick(), &[]);
    let pid = child_pid(&f).await;
    assert!(alive(&pid));
    client.shutdown().await;
    until(|| !alive(&pid)).await;

    let f = Fake::new();
    let (client, _rx) = f.spawn("spawn_child", quick(), &[]);
    let pid = child_pid(&f).await;
    drop(client);
    until(|| !alive(&pid)).await;
}

/// The default cap, with a key starting just before it.
#[tokio::test]
async fn stderr_key_across_default_cap() {
    let f = Fake::new();
    let secret = "syntheticDefaultCapSecret42";
    f.redactor.add(SecretMatcher::new(secret));
    let pad = (256 * 1024 - 10).to_string();
    let (mut client, _rx) = f.spawn(
        "stderr_straddle",
        quick(),
        &[("FAKE_PI_SECRET", secret), ("FAKE_PI_PAD", &pad)],
    );
    client.shutdown().await;
    let log = client.stderr();
    assert!(log.dropped > 0);
    assert_eq!(log.text.len(), 256 * 1024);
    for n in 8..=secret.len() {
        assert!(!log.text.contains(&secret[..n]), "prefix {n}");
    }
}

/// Review P41-C2: an invalid byte, then a key whose first character is
/// split across writes: the key is still redacted.
#[tokio::test]
async fn stderr_invalid_byte_then_split_key() {
    let f = Fake::new();
    let secret = "synthetic钥匙Secret42";
    f.redactor.add(SecretMatcher::new(secret));
    // Inside the first byte sequence of 钥.
    let split = ("synthetic".len() + 1).to_string();
    // A descendant keeps stderr open until shutdown ends the group, so
    // only shutdown's drain makes the text complete.
    let (mut client, _rx) = f.spawn(
        "stderr_split,spawn_child",
        quick(),
        &[("FAKE_PI_SECRET", secret), ("FAKE_PI_SPLIT", &split)],
    );
    client.shutdown().await;
    let log = client.stderr();
    assert_eq!(log.text, "\u{fffd}[REDACTED]");
}

/// Review P42-C5: when something outside the group holds stderr open,
/// shutdown stops reading it, says so, and nothing is added later.
#[tokio::test]
async fn stderr_reader_stopped_when_held_open() {
    let f = Fake::new();
    let (mut client, _rx) = f.spawn("detached_stderr", quick(), &[]);
    client.call(Outgoing::GetState).await.unwrap();
    client.shutdown().await;
    let log = client.stderr();
    assert!(!log.complete);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(client.stderr(), log);
}

/// A normal shutdown reads stderr to its end.
#[tokio::test]
async fn stderr_complete_after_shutdown() {
    let f = Fake::new();
    let (mut client, _rx) = f.spawn("", quick(), &[]);
    client.shutdown().await;
    assert!(client.stderr().complete);
}

/// Review P43-C2: a record cut off after its JSON but before its LF must
/// not be completed by EOF. The fake's stdin pipe holds exactly the JSON;
/// the client kills it before closing stdin, so it never reads the record.
#[tokio::test]
async fn interrupted_write_kills_before_eof() {
    let f = Fake::new();
    let opts = RpcOptions {
        write_deadline: Duration::from_millis(300),
        ..quick()
    };
    let (mut client, _rx) = f.spawn("small_stdin", opts, &[("FAKE_PI_STALL_MS", "1500")]);
    let base =
        serde_json::to_vec(&serde_json::json!({ "id": "ud-1", "type": "prompt", "message": "" }))
            .unwrap()
            .len();
    let message = "x".repeat(4096 - base);
    until(|| f.log().iter().any(|l| l == "ready")).await;
    let r = client.send(Outgoing::Prompt { message }).await;
    assert_eq!(r.err(), Some(RpcError::Interrupted));
    // Past the fake's stall: had it lived, it would have read the record.
    tokio::time::sleep(Duration::from_millis(1800)).await;
    assert!(f.stdin().is_empty(), "{:?}", f.log());
    let status = client.shutdown().await.unwrap();
    assert_eq!(status.signal(), Some(9));
}

/// Review P44-C2: a send given up while its record is queued leaves no
/// response entry behind. A large prompt blocks the writer (the fake reads
/// nothing for 2 s); eight sends queued behind it are dropped.
#[tokio::test]
async fn dropped_sends_leave_no_pending_responses() {
    let f = Fake::new();
    let (client, _rx) = f.spawn(
        "small_stdin",
        RpcOptions::default(),
        &[("FAKE_PI_STALL_MS", "2000")],
    );
    until(|| f.log().iter().any(|l| l == "ready")).await;
    let client = std::sync::Arc::new(client);
    let big = {
        let c = client.clone();
        tokio::spawn(async move {
            c.send(Outgoing::Prompt {
                message: "x".repeat(16 * 1024),
            })
            .await
            .map(|_| ())
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    for _ in 0..8 {
        tokio::select! {
            biased;
            _ = client.send(Outgoing::GetState) => {}
            () = std::future::ready(()) => {}
        }
    }
    assert_eq!(big.await.unwrap(), Ok(()));
    // The writer has moved past the dropped records.
    client.call(Outgoing::GetSessionStats).await.unwrap();
    until(|| client.pending_responses() == 0).await;
    let types = f.stdin_types();
    assert_eq!(types, ["prompt", "get_session_stats"], "{types:?}");
}
