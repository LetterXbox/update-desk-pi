//! The assistant panel (DESIGN 7.6, 7.7, 9.4, 11; PLAN Task 19) with
//! `fake_pi` as Pi: the outbound guard, the transcript, the event stream's
//! redaction and bounds, and how a session stops.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use ud_assistant::launch::LaunchPaths;
use ud_store::Role;
use ud_web::{AssistantLaunch, Gates, PanelOptions};

const KEY: &str = "sk-test-0123456789abcdefWXYZ";
const KEY2: &str = "sk-test-zyxwvutsrqponmlkABCD";
const REDACTED: &str = "[REDACTED]";

/// `fake_pi` as `<dir>/bin/pi`, with its settings beside it.
struct Pi {
    dir: tempfile::TempDir,
}

impl Pi {
    fn new(flags: &str, extra: &[(&str, &str)]) -> Pi {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let mut conf = format!(
            "FAKE_PI_LOG={}\nFAKE_PI_FLAGS={flags}\n",
            dir.path().join("fake.log").display()
        );
        for (k, v) in extra {
            conf.push_str(&format!("{k}={v}\n"));
        }
        std::fs::write(bin.join("fake_pi.env"), conf).unwrap();
        Pi { dir }
    }

    fn launch(&self) -> AssistantLaunch {
        AssistantLaunch::new(LaunchPaths {
            state_dir: "launch-state".into(),
            pi: self.dir.path().join("bin/pi"),
            node_dir: Some("/usr/bin".into()),
            extension: extension(),
        })
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("fake.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Children started (not `--version`).
    fn started(&self) -> usize {
        self.log()
            .iter()
            .filter(|l| l.starts_with("start "))
            .count()
    }

    /// Prompts written to any child's stdin.
    fn prompts(&self) -> Vec<String> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("in "))
            .filter(|l| l.contains(r#""type":"prompt""#))
            .map(str::to_owned)
            .collect()
    }
}

/// The extension the product ships.
fn extension() -> PathBuf {
    std::fs::canonicalize(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assistant/pi-extension/index.ts"),
    )
    .unwrap()
}

struct Owner {
    app: App,
    c: reqwest::Client,
    csrf: String,
}

/// An owner with a configured provider and `KEY` (revision 1).
async fn owner(pi: Option<&Pi>, panel: Option<PanelOptions>) -> Owner {
    let o = unconfigured(pi, panel).await;
    configure(&o).await;
    o
}

async fn unconfigured(pi: Option<&Pi>, panel: Option<PanelOptions>) -> Owner {
    let app = start(Options {
        assistant: pi.map(Pi::launch),
        panel,
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    Owner {
        csrf: csrf_of(&html),
        app,
        c,
    }
}

async fn configure(o: &Owner) {
    let (s, v, _) = o
        .call(
            Method::POST,
            "/api/settings/assistant/configure",
            json!({
                "expected_rev": 0,
                "provider": "openai-compatible",
                "model": "demo-model",
                "base_url": "https://llm.example/v1",
                "api_key": KEY,
            }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
}

impl Owner {
    async fn call(&self, m: Method, path: &str, body: Value) -> (u16, Value, String) {
        call(&self.app, &self.c, &self.csrf, m, path, body).await
    }

    async fn say(&self, text: &str) -> (u16, Value, String) {
        self.call(
            Method::POST,
            "/api/assistant/message",
            json!({ "text": text }),
        )
        .await
    }

    async fn rows(&self) -> Vec<(Role, String)> {
        let s = &self.app.store;
        match s.latest_conversation().unwrap() {
            None => Vec::new(),
            Some(c) => s
                .transcript(c.id)
                .unwrap()
                .into_iter()
                .map(|r| (r.role, r.text))
                .collect(),
        }
    }

    /// Waits until the latest conversation has `n` rows from `role`.
    async fn wait_rows(&self, role: Role, n: usize) -> Vec<(Role, String)> {
        for _ in 0..200 {
            let rows = self.rows().await;
            if rows.iter().filter(|(r, _)| *r == role).count() >= n {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{n} {role:?} rows not reached: {:?}", self.rows().await);
    }

    async fn wait_ended(&self) -> ud_store::Conversation {
        for _ in 0..200 {
            let c = self.app.store.latest_conversation().unwrap().unwrap();
            if c.ended_at.is_some() {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the conversation did not end");
    }

    /// Every launch directory gone.
    fn torn_down(&self) -> bool {
        let d = self.app.dir.path().join("launch-state/pi-launch");
        std::fs::read_dir(&d).map_or(true, |mut e| e.next().is_none())
    }

    async fn wait_torn_down(&self) {
        for _ in 0..200 {
            if self.torn_down() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the launch was not torn down");
    }
}

fn reply(text: &str) -> String {
    json!({ "role": "assistant", "content": [{ "type": "text", "text": text }], "stopReason": "stop" })
        .to_string()
}

#[tokio::test]
async fn message_with_current_or_retired_key_refused_not_sent() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    let refused = |(s, v, text): (u16, Value, String), key: &str| {
        assert_eq!(
            (s, v["error"].as_str()),
            (
                422,
                Some("This message contains a saved API key and was not sent")
            )
        );
        assert!(!text.contains(key), "the refusal quotes nothing");
    };
    refused(o.say(&format!("please use {KEY} for this")).await, KEY);
    // A JSON-escaped spelling is the same key.
    let escaped: String = KEY
        .chars()
        .map(|c| format!("\\u{:04x}", c as u32))
        .collect();
    refused(o.say(&escaped).await, KEY);
    // Replaced: the old key is retired, and still refused.
    let (s, v, _) = o
        .call(
            Method::PUT,
            "/api/settings/assistant/key",
            json!({ "expected_rev": 1, "api_key": KEY2 }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    refused(o.say(&format!("old one: {KEY}")).await, KEY);
    refused(o.say(&format!("new one: {KEY2}")).await, KEY2);
    assert_eq!(pi.started(), 0, "nothing was launched");
    assert!(pi.prompts().is_empty());
    assert!(o.rows().await.is_empty(), "nothing was recorded");
}

#[tokio::test]
async fn key_shaped_text_requires_confirmation() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    let text = "the token is sk-abcdefghijklmnopqrstuv";
    let (s, v, body) = o.say(text).await;
    assert_eq!(s, 422);
    assert_eq!(v["needs_confirmation"], true);
    assert!(!body.contains("abcdefghijklmnopqrstuv"));
    assert_eq!(pi.started(), 0);
    let (s, v, _) = o
        .call(
            Method::POST,
            "/api/assistant/message",
            json!({ "text": text, "confirm_key_shaped": true }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let rows = o.wait_rows(Role::Assistant, 1).await;
    assert_eq!(pi.prompts().len(), 1, "sent once confirmed");
    let user = rows.iter().find(|(r, _)| *r == Role::User).unwrap();
    assert!(
        user.1.contains(REDACTED) && !user.1.contains("abcdefghijklmnopqrstuv"),
        "{user:?}"
    );
}

/// Reads an SSE response until `done` says so; returns the raw text.
async fn read_sse(r: &mut reqwest::Response, done: impl Fn(&str) -> bool) -> String {
    let mut all = String::new();
    while !done(&all) {
        let chunk = tokio::time::timeout(Duration::from_secs(10), r.chunk())
            .await
            .expect("events in time")
            .unwrap()
            .expect("the stream is open");
        all.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    all
}

/// The `data:` payloads of an SSE text.
fn events(sse: &str) -> Vec<Value> {
    sse.lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .filter_map(|d| serde_json::from_str(d).ok())
        .collect()
}

async fn open_stream(o: &Owner) -> reqwest::Response {
    let before = o.app.state.assistant_connections();
    let r =
        o.c.get(format!("{}/api/assistant/stream", o.app.base))
            .send()
            .await
            .unwrap();
    assert_eq!(r.status(), 200);
    while o.app.state.assistant_connections() <= before {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r
}

#[tokio::test]
async fn sse_redacts_split_secret() {
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_DELTAS", r#"["before {KEY} after"]"#),
            ("FAKE_PI_SPLIT", "3"),
        ],
    );
    let o = owner(Some(&pi), None).await;
    let mut stream = open_stream(&o).await;
    let (s, v, _) = o.say("hello").await;
    assert_eq!(s, 200, "{v}");
    let raw = read_sse(&mut stream, |t| {
        events(t)
            .iter()
            .any(|e| e["t"] == "row" && e["role"] == "assistant")
    })
    .await;
    let deltas: String = events(&raw)
        .iter()
        .filter(|e| e["t"] == "delta")
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(deltas, format!("before {REDACTED} after"));
    // No piece of the key, in any event.
    let key: Vec<char> = KEY.chars().collect();
    for w in key.windows(5) {
        let w: String = w.iter().collect();
        assert!(!raw.contains(&w), "{w:?} in {raw}");
    }
    let row = events(&raw)
        .into_iter()
        .find(|e| e["t"] == "row" && e["role"] == "assistant")
        .unwrap();
    assert_eq!(row["text"], format!("before {REDACTED} after"));
    // The new conversation is announced before its first row, and every
    // event is numbered in order (review P58-C4).
    let all = events(&raw);
    let first_row = all.iter().position(|e| e["t"] == "row").unwrap();
    let announced = all.iter().position(|e| e["t"] == "conversation").unwrap();
    assert!(announced < first_row);
    assert_eq!(
        all[announced]["conversation"],
        all[first_row]["conversation"]
    );
    let seqs: Vec<u64> = all.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
}

/// A connection whose browser reads nothing: the response headers, then
/// a receive buffer of a few kilobytes that is never drained.
async fn stalled_stream(o: &Owner) -> tokio::net::TcpStream {
    // A login gives this raw connection a session of its own.
    let r = login(&o.app, &client(), PASSWORD).await;
    let cookie = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .collect::<Vec<_>>()
        .join("; ");
    assert!(!cookie.is_empty());
    let addr: std::net::SocketAddr = o.app.base.trim_start_matches("http://").parse().unwrap();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut s = socket.connect(addr).await.unwrap();
    let before = o.app.state.assistant_connections();
    s.write_all(
        format!(
            "GET /api/assistant/stream HTTP/1.1\r\nHost: {addr}\r\nCookie: {cookie}\r\n\
             Accept: text/event-stream\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut head = Vec::new();
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut b = [0u8; 1];
        s.read_exact(&mut b).await.unwrap();
        head.push(b[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    while o.app.state.assistant_connections() <= before {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    s
}

/// 8 MB of reply in 4,000-character deltas, one every millisecond or so,
/// then a short final message. On the build host a stalled loopback
/// connection with a 4 KiB receive buffer absorbs about 1.8 MB, so the
/// stalled browser's queue (DESIGN's 256 events or 1 MiB) fills long
/// before the run ends. Every event is far below the byte bound, so a reset
/// can only come from that backlog (review P57-C8), while a browser that
/// reads keeps up easily.
fn flood() -> Pi {
    Pi::new(
        "",
        &[
            ("FAKE_PI_DELTAS", &format!("[\"{}\"]", "x".repeat(4000))),
            ("FAKE_PI_REPEAT", "2000"),
            ("FAKE_PI_DELTA_MS", "1"),
            ("FAKE_PI_MESSAGE", &reply("done")),
        ],
    )
}

/// Reads a stream to the assistant's row; returns how much delta text it
/// carried and whether it was reset.
async fn drain(mut r: reqwest::Response) -> (usize, bool) {
    let mut pending = String::new();
    let mut deltas = 0;
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(30), r.chunk())
            .await
            .expect("events in time")
            .unwrap();
        let Some(chunk) = chunk else {
            return (deltas, false);
        };
        pending.push_str(std::str::from_utf8(&chunk).unwrap());
        while let Some(i) = pending.find("\n\n") {
            let block: String = pending.drain(..i + 2).collect();
            if block.contains("event: reset") {
                return (deltas, true);
            }
            for e in events(&block) {
                if e["t"] == "delta" {
                    deltas += e["text"].as_str().unwrap().len();
                }
                if e["t"] == "row" && e["role"] == "assistant" {
                    return (deltas, false);
                }
            }
        }
    }
}

#[tokio::test]
async fn blocked_sse_consumer_disconnected_reader_not_blocked() {
    let pi = flood();
    let o = owner(Some(&pi), None).await;
    let reading = tokio::spawn(drain(open_stream(&o).await));
    let mut stalled = stalled_stream(&o).await;
    assert_eq!(o.app.state.assistant_connections(), 2);
    let (s, v, _) = o.say("go").await;
    assert_eq!(s, 200, "{v}");
    // The stalled browser is reset while the run is still going.
    while o.app.state.assistant_connections() > 1 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        !o.rows().await.iter().any(|(r, _)| *r == Role::Assistant),
        "reset before the reply was complete"
    );
    // The reading browser got everything, unreset, and the run ended.
    let (deltas, reset) = reading.await.unwrap();
    assert!(!reset);
    assert_eq!(deltas, 8_000_000);
    o.wait_rows(Role::Assistant, 1).await;
    // What the stalled browser gets, once it reads, ends with a reset.
    read_to_reset(&mut stalled).await;
}

/// Reads a stalled connection until its reset.
async fn read_to_reset(stalled: &mut tokio::net::TcpStream) {
    let mut got = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    while !String::from_utf8_lossy(&got).contains("event: reset") {
        let n = tokio::time::timeout(Duration::from_secs(10), stalled.read(&mut buf))
            .await
            .expect("the reset in time")
            .unwrap();
        assert!(n > 0, "closed without a reset");
        got.extend_from_slice(&buf[..n]);
    }
    assert!(String::from_utf8_lossy(&got).contains("data: stream reset"));
}

#[tokio::test]
async fn disconnected_consumer_reloads_from_transcript() {
    let pi = flood();
    let o = owner(Some(&pi), None).await;
    let mut stalled = stalled_stream(&o).await;
    o.say("go").await;
    o.wait_rows(Role::Assistant, 1).await;
    read_to_reset(&mut stalled).await;
    // What the browser loads after its reset: every row, the panel's
    // phase, and where the events it reflects end.
    let (s, t) = page(&o.app, &o.c, "/api/assistant/transcript").await;
    assert_eq!(s, 200);
    let t: Value = serde_json::from_str(&t).unwrap();
    let roles: Vec<&str> = t["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["notice", "user", "assistant", "notice"]);
    assert_eq!(t["rows"][2]["text"], "done");
    assert_eq!(t["ended"], false);
    assert_eq!(t["phase"], "idle");
    assert!(t["seq"].as_u64().unwrap() > 2000);
}

#[tokio::test]
async fn transcript_rows_redacted() {
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("the key is {KEY}, see")),
            ("FAKE_PI_TOOL", "ud_inventory"),
            (
                "FAKE_PI_TOOL_ARGS",
                r#"{"record_id":"demo-node","note":"{KEY}"}"#,
            ),
        ],
    );
    let o = owner(Some(&pi), None).await;
    o.say("hello").await;
    let rows = o.wait_rows(Role::Assistant, 1).await;
    let tool = rows.iter().find(|(r, _)| *r == Role::Tool).unwrap();
    assert!(tool.1.starts_with("ud_inventory(") && tool.1.contains("demo-node"));
    let assistant = rows.iter().find(|(r, _)| *r == Role::Assistant).unwrap();
    assert_eq!(assistant.1, format!("the key is {REDACTED}, see"));
    for (_, text) in &rows {
        assert!(
            !text.contains(KEY) && !text.contains("0123456789abcdef"),
            "{text}"
        );
    }
    let (_, t) = page(&o.app, &o.c, "/api/assistant/transcript").await;
    assert!(!t.contains(KEY) && t.contains(REDACTED));
}

#[tokio::test]
async fn panel_not_configured_without_key() {
    let pi = Pi::new("", &[]);
    let o = unconfigured(Some(&pi), None).await;
    let (_, html) = page(&o.app, &o.c, "/").await;
    assert!(html.contains("The assistant is not configured."), "{html}");
    assert!(!html.contains(r#"id="a-form""#));
    let (s, v, _) = o.say("hello").await;
    assert_eq!(
        (s, v["error"].as_str()),
        (422, Some("The assistant is not configured"))
    );
    // Configured, then the key deleted: not configured again.
    configure(&o).await;
    let (_, html) = page(&o.app, &o.c, "/settings").await;
    assert!(html.contains(r#"id="a-form""#) && html.contains("Assistant · demo-model"));
    let (s, v, _) = o
        .call(
            Method::DELETE,
            "/api/settings/assistant/key",
            json!({ "expected_rev": 1 }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (_, html) = page(&o.app, &o.c, "/batches").await;
    assert!(html.contains("The assistant is not configured."));
    let (s, _, _) = o.say("hello").await;
    assert_eq!(s, 422);
    assert_eq!(pi.started(), 0);
}

#[tokio::test]
async fn provider_disclosure_once() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    let disclosure = "Messages and the data the assistant reads are sent to";
    // Shown before a session, above the composer.
    let (_, html) = page(&o.app, &o.c, "/").await;
    assert!(html.contains(disclosure));
    o.say("one").await;
    o.wait_rows(Role::Assistant, 1).await;
    o.say("two").await;
    let rows = o.wait_rows(Role::Assistant, 2).await;
    let disclosed: Vec<_> = rows
        .iter()
        .filter(|(_, t)| t.contains(disclosure))
        .collect();
    assert_eq!(disclosed.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, Role::Notice, "first");
    // A new session states it again.
    let (s, v, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(true)));
    o.say("three").await;
    let rows = o.wait_rows(Role::Assistant, 1).await;
    assert!(rows[0].1.contains(disclosure), "{rows:?}");
}

#[tokio::test]
async fn disclosure_says_several_requests() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    let (_, html) = page(&o.app, &o.c, "/").await;
    assert!(
        html.contains(
            "Messages and the data the assistant reads are sent to OpenAI-compatible endpoint \
             (Chat Completions) at https://llm.example. A reply can take several requests."
        ),
        "{html}"
    );
    o.say("one").await;
    let rows = o.wait_rows(Role::Assistant, 1).await;
    assert!(rows[0].1.ends_with("A reply can take several requests."));
}

#[tokio::test]
async fn idle_session_stopped() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(
        Some(&pi),
        Some(PanelOptions {
            idle: Duration::from_millis(600),
            ..PanelOptions::default()
        }),
    )
    .await;
    o.say("one").await;
    o.wait_rows(Role::Assistant, 1).await;
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("idle"));
    let rows = o.rows().await;
    assert_eq!(
        rows.last().unwrap().1,
        "Session ended after 600 ms without a message"
    );
    o.wait_torn_down().await;
    // The next message starts another conversation.
    o.say("two").await;
    let next = o.app.store.latest_conversation().unwrap().unwrap();
    assert!(next.id > c.id);
}

#[tokio::test]
async fn settings_change_stops_session() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    o.wait_rows(Role::Assistant, 1).await;
    let first = o.app.store.latest_conversation().unwrap().unwrap();
    assert_eq!(first.config_rev, 1);
    let (s, v, _) = o
        .call(
            Method::PUT,
            "/api/settings/assistant",
            json!({
                "expected_rev": 1,
                "provider": "openai-compatible",
                "model": "other-model",
                "base_url": "https://llm.example/v1",
            }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let c = o.wait_ended().await;
    assert_eq!(
        (c.id, c.end_reason.as_deref()),
        (first.id, Some("settings_changed"))
    );
    o.wait_torn_down().await;
    o.say("two").await;
    let next = o.app.store.latest_conversation().unwrap().unwrap();
    assert_eq!(next.config_rev, 2);
}

#[tokio::test]
async fn stop_run_keeps_session_idle() {
    let pi = Pi::new("hold", &[]);
    let o = owner(Some(&pi), None).await;
    let (s, _, _) = o.say("one").await;
    assert_eq!(s, 200);
    // Busy while the run is held.
    let (s, v, _) = o.say("two").await;
    assert_eq!((s, v["error"].as_str()), (409, Some("Assistant is busy")));
    let users = o
        .rows()
        .await
        .iter()
        .filter(|(r, _)| *r == Role::User)
        .count();
    assert_eq!(users, 1, "a refused message is not recorded");
    let (s, v, _) = o.call(Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!((s, v["stopped"].as_bool()), (200, Some(true)));
    let c = o.app.store.latest_conversation().unwrap().unwrap();
    assert_eq!(c.ended_at, None, "the session goes on");
    assert!(
        o.rows()
            .await
            .iter()
            .any(|(_, t)| t == "Run stopped by the owner")
    );
    assert!(pi.log().iter().any(|l| l.contains(r#""type":"abort""#)));
    // Stop with no run active still answers, and says so.
    let (s, v, _) = o.call(Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!((s, v["stopped"].as_bool()), (200, Some(true)));
    assert_eq!(
        o.rows().await.last().unwrap().1,
        "Stop pressed with no run active"
    );
    // The same session takes the next message.
    let (s, v, _) = o.say("three").await;
    assert_eq!((s, v["conversation"].as_i64()), (200, Some(c.id)));
    assert_eq!(pi.started(), 1);
}

#[tokio::test]
async fn stop_without_supervision_affects_no_batch() {
    let pi = Pi::new("hold", &[]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    // A batch delegated to some other launch.
    let raw = rusqlite::Connection::open(o.app.dir.path().join("state/desk.db")).unwrap();
    raw.execute(
        "INSERT INTO batch_delegations (batch_id, launch_id, bound_at) \
         VALUES ('batch-1', 'another-launch', '2026-10-28T00:00:00.000000Z')",
        [],
    )
    .unwrap();
    let batches = |raw: &rusqlite::Connection| -> i64 {
        raw.query_row("SELECT count(*) FROM batches", [], |r| r.get(0))
            .unwrap()
    };
    let before = batches(&raw);
    let (s, _, _) = o.call(Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!(s, 200);
    let (s, _, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(
        o.app
            .store
            .delegation("batch-1")
            .unwrap()
            .filter(|(_, revoked)| !revoked)
            .map(|(launch, _)| launch)
            .as_deref(),
        Some("another-launch")
    );
    assert_eq!(batches(&raw), before);
    let revoked: i64 = raw
        .query_row(
            "SELECT count(*) FROM batch_delegations WHERE revoked_at IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(revoked, 0);
}

#[tokio::test]
async fn context_full_offers_new_conversation() {
    let error = json!({
        "role": "assistant",
        "content": [],
        "stopReason": "error",
        "errorMessage": r#"400: {"error":{"message":"This model's maximum context length is 8192 tokens","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
    })
    .to_string();
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &error)]);
    let o = owner(Some(&pi), None).await;
    let mut stream = open_stream(&o).await;
    o.say("one").await;
    let raw = read_sse(&mut stream, |t| {
        events(t).iter().any(|e| e["t"] == "context_full")
    })
    .await;
    assert!(events(&raw).iter().any(|e| {
        e["t"] == "row"
            && e["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Start a new conversation")
    }));
    let first = o.app.store.latest_conversation().unwrap().unwrap();
    // The panel's button ends the session; the next message starts anew.
    let (_, html) = page(&o.app, &o.c, "/").await;
    assert!(html.contains("Start a new conversation"));
    let (s, _, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!(s, 200);
    o.say("two").await;
    let next = o.app.store.latest_conversation().unwrap().unwrap();
    assert!(next.id > first.id);
}

#[tokio::test]
async fn pi_exit_ends_the_conversation() {
    let pi = Pi::new("exit_on_prompt", &[]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("pi_exited"));
    assert_eq!(o.rows().await.last().unwrap().1, "Assistant stopped");
    // Stop finds no session to stop, and records nothing.
    let rows = o.rows().await.len();
    let (s, v, _) = o.call(Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!((s, v["stopped"].as_bool()), (200, Some(false)));
    assert_eq!(o.rows().await.len(), rows);
    o.wait_torn_down().await;
    // The next message starts a new session.
    let (s, v, _) = o.say("two").await;
    assert_eq!(s, 200, "{v}");
    assert!(v["conversation"].as_i64().unwrap() > c.id);
    assert_eq!(pi.started(), 2);
}

#[tokio::test]
async fn missing_extension_said() {
    let pi = Pi::new("", &[]);
    let mut launch = pi.launch();
    launch.paths.extension = PathBuf::new();
    let app = start(Options {
        assistant: Some(launch),
        ..Options::default()
    })
    .await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/").await;
    let o = Owner {
        csrf: csrf_of(&html),
        app,
        c,
    };
    configure(&o).await;
    let (s, v, _) = o.say("one").await;
    assert_eq!(s, 503);
    assert!(v["error"].as_str().unwrap().contains("--pi-extension"));
    assert_eq!(pi.started(), 0);
    assert_eq!(o.app.store.latest_conversation().unwrap(), None);
}

#[tokio::test]
async fn settled_run_reports_requests_and_usage() {
    let with = json!({ "role": "assistant", "content": [{ "type": "text", "text": "OK" }],
        "stopReason": "stop", "usage": { "totalTokens": 42 } })
    .to_string();
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &with)]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    let rows = o.wait_rows(Role::Assistant, 1).await;
    let rows = if rows.last().unwrap().1.starts_with("Reply took") {
        rows
    } else {
        tokio::time::sleep(Duration::from_millis(200)).await;
        o.rows().await
    };
    assert_eq!(
        rows.last().unwrap().1,
        "Reply took 1 provider request, 42 tokens"
    );
    // Without usage, it says so.
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    for _ in 0..100 {
        if o.rows().await.last().unwrap().1.starts_with("Reply took") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        o.rows().await.last().unwrap().1,
        "Reply took 1 provider request; the provider did not report all token usage"
    );
}

#[tokio::test]
async fn snapshot_keeps_an_ended_conversation() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    o.wait_rows(Role::Assistant, 1).await;
    o.call(Method::POST, "/api/assistant/end", json!({})).await;
    let (_, t) = page(&o.app, &o.c, "/api/assistant/transcript").await;
    let t: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(
        (t["ended"].as_bool(), t["phase"].as_str()),
        (Some(true), Some("none"))
    );
    let texts: Vec<&str> = t["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    assert!(texts.contains(&"OK"));
    assert_eq!(texts.last(), Some(&"Session ended by the owner"));
}

/// A message while Stop waits is refused at once, and never sent after
/// (review P57-C2).
#[tokio::test]
async fn message_during_stop_refused_at_once() {
    let pi = Pi::new("hold,slow_abort", &[]);
    let o = owner(Some(&pi), None).await;
    o.say("one").await;
    let stopping = {
        let (c, csrf, app_base, h) = (
            o.c.clone(),
            o.csrf.clone(),
            o.app.base.clone(),
            same_origin(&o.app),
        );
        tokio::spawn(async move {
            c.post(format!("{app_base}/api/assistant/stop"))
                .headers(h)
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap()
                .status()
        })
    };
    // Stop is waiting on the slow abort.
    for _ in 0..100 {
        if pi.log().iter().any(|l| l.contains(r#""type":"abort""#)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let t = std::time::Instant::now();
    let (s, v, _) = o.say("two").await;
    assert_eq!((s, v["error"].as_str()), (409, Some("Assistant is busy")));
    assert!(
        t.elapsed() < Duration::from_millis(300),
        "refused, not held"
    );
    assert_eq!(stopping.await.unwrap(), 200);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(pi.prompts().len(), 1, "the refused message was never sent");
    let (s, _, _) = o.say("three").await;
    assert_eq!(s, 200);
}

/// End reaches a session whose prompt is stuck being written (review
/// P57-C2).
#[tokio::test]
async fn end_reaches_a_stalled_write() {
    let pi = Pi::new("small_stdin", &[("FAKE_PI_STALL_PROMPT_MS", "20000")]);
    let o = owner(Some(&pi), None).await;
    let big = "y".repeat(50_000);
    let sending = {
        let (c, csrf, app_base, h) = (
            o.c.clone(),
            o.csrf.clone(),
            o.app.base.clone(),
            same_origin(&o.app),
        );
        tokio::spawn(async move {
            c.post(format!("{app_base}/api/assistant/message"))
                .headers(h)
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body(json!({ "text": big }).to_string())
                .send()
                .await
                .unwrap()
                .status()
        })
    };
    for _ in 0..200 {
        if pi.log().iter().any(|l| l == "stalling") && o.rows().await.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let t = std::time::Instant::now();
    let (s, v, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(true)));
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("owner_ended"));
    assert_eq!(sending.await.unwrap(), 503);
    o.wait_torn_down().await;
}

/// A revision saved while a session starts: the message is not sent to
/// the old configuration (review P57-C1).
#[tokio::test]
async fn settings_change_during_startup_not_sent() {
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_HANDSHAKE_MS", "1500"),
            ("FAKE_PI_MESSAGE", &reply("OK")),
        ],
    );
    let o = owner(Some(&pi), None).await;
    let sending = {
        let (c, csrf, app_base, h) = (
            o.c.clone(),
            o.csrf.clone(),
            o.app.base.clone(),
            same_origin(&o.app),
        );
        tokio::spawn(async move {
            let r = c
                .post(format!("{app_base}/api/assistant/message"))
                .headers(h)
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body(json!({ "text": "one" }).to_string())
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        })
    };
    while !pi.log().iter().any(|l| l == "handshake waiting") {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (s, v, _) = o
        .call(
            Method::PUT,
            "/api/settings/assistant",
            json!({
                "expected_rev": 1,
                "provider": "openai-compatible",
                "model": "other-model",
                "base_url": "https://llm.example/v1",
            }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = sending.await.unwrap();
    assert_eq!(s, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("settings changed"));
    assert!(pi.prompts().is_empty());
    assert_eq!(o.app.store.latest_conversation().unwrap(), None);
    o.wait_torn_down().await;
    // The next message uses the new revision.
    let (s, _, _) = o.say("two").await;
    assert_eq!(s, 200);
    assert_eq!(
        o.app
            .store
            .latest_conversation()
            .unwrap()
            .unwrap()
            .config_rev,
        2
    );
}

/// Messages sent around the idle deadline: one that was admitted is never
/// cut off as idle (review P57-C5). Timing varies, so the check is an
/// invariant over many tries: an idle end never follows a message that has
/// no reply.
#[tokio::test]
async fn idle_deadline_never_cuts_an_admitted_message() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let idle = Duration::from_millis(120);
    let o = owner(
        Some(&pi),
        Some(PanelOptions {
            idle,
            ..PanelOptions::default()
        }),
    )
    .await;
    let mut admitted = 0;
    for i in 0..20u64 {
        let (s, v, _) = o.say("ping").await;
        // Refused while the idle end is under way: never admitted.
        if s == 409 {
            assert_eq!(v["error"], "Assistant is busy");
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(s, 200, "{v}");
        admitted += 1;
        let c = v["conversation"].as_i64().unwrap();
        // Its reply comes, in the same conversation.
        for _ in 0..200 {
            let rows = o.app.store.transcript(c).unwrap();
            if rows
                .last()
                .is_some_and(|r| r.text.starts_with("Reply took"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let rows = o.app.store.transcript(c).unwrap();
        let last_user = rows.iter().rposition(|r| r.role == Role::User).unwrap();
        assert!(
            rows[last_user..].iter().any(|r| r.role == Role::Assistant),
            "try {i}: {rows:?}"
        );
        // Around the deadline, a little before or after.
        tokio::time::sleep(idle - Duration::from_millis(10) + Duration::from_millis(i % 4 * 7))
            .await;
    }
    assert!(admitted >= 10, "{admitted}");
}

/// A session that began stopping by itself keeps its own reason, even if
/// End comes during its shutdown (review P57-C6).
#[tokio::test]
async fn self_stop_keeps_its_reason() {
    let pi = Pi::new("queue_update,late_write", &[]);
    let o = owner(Some(&pi), None).await;
    let (s, _, _) = o.say("one").await;
    assert_eq!(s, 200);
    // The session stops on the queue; Pi takes 300 ms to exit.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (s, v, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(false)));
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("protocol_queue_not_empty"));
    o.wait_torn_down().await;
}

/// Waits until something is held at `point`; a gate never reached fails
/// promptly.
async fn reach(gates: &Gates, point: &'static str) {
    tokio::time::timeout(Duration::from_secs(10), gates.reached(point))
        .await
        .unwrap_or_else(|_| panic!("{point} not reached"));
}

/// A panel whose test gates this test holds.
fn gated() -> (Gates, PanelOptions) {
    let gates = Gates::default();
    (
        gates.clone(),
        PanelOptions {
            gates,
            ..PanelOptions::default()
        },
    )
}

async fn phase(o: &Owner) -> String {
    let (_, t) = page(&o.app, &o.c, "/api/assistant/transcript").await;
    let t: Value = serde_json::from_str(&t).unwrap();
    t["phase"].as_str().unwrap().to_owned()
}

async fn wait_phase(o: &Owner, want: &str) {
    for _ in 0..200 {
        if phase(o).await == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("phase {want} not reached: {}", phase(o).await);
}

fn spawn_say(o: &Owner, text: &str) -> tokio::task::JoinHandle<(u16, Value)> {
    let (c, csrf, base, h) = (
        o.c.clone(),
        o.csrf.clone(),
        o.app.base.clone(),
        same_origin(&o.app),
    );
    let body = json!({ "text": text }).to_string();
    tokio::spawn(async move {
        let r = c
            .post(format!("{base}/api/assistant/message"))
            .headers(h)
            .header("x-ud-csrf", csrf)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    })
}

async fn change_settings(o: &Owner, expected_rev: i64) {
    let (s, v, _) = o
        .call(
            Method::PUT,
            "/api/settings/assistant",
            json!({
                "expected_rev": expected_rev,
                "provider": "openai-compatible",
                "model": format!("model-{expected_rev}"),
                "base_url": "https://llm.example/v1",
            }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
}

/// A revision saved after a message read the configuration but before it
/// was admitted to an idle session: refused, never sent (review P58-C3).
#[tokio::test]
async fn revision_before_admission_refused() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    o.say("one").await;
    wait_phase(&o, "idle").await;
    gates.close(Gates::BEFORE_CLAIM);
    // The session's own watcher waits too, so the message meets the idle
    // session with the old revision.
    gates.close(Gates::WATCH_REVISION);
    let sending = spawn_say(&o, "two");
    reach(&gates, Gates::BEFORE_CLAIM).await;
    change_settings(&o, 1).await;
    reach(&gates, Gates::WATCH_REVISION).await;
    gates.open(Gates::BEFORE_CLAIM);
    let (s, v) = sending.await.unwrap();
    assert_eq!(s, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("settings changed"));
    assert_eq!(pi.prompts().len(), 1, "never sent");
    // Then the watcher ends the session.
    gates.open(Gates::WATCH_REVISION);
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("settings_changed"));
}

/// The same while a session starts: the launch is not kept (review
/// P58-C3).
#[tokio::test]
async fn revision_before_install_refused() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    gates.close(Gates::BEFORE_INSTALL);
    let sending = spawn_say(&o, "one");
    reach(&gates, Gates::BEFORE_INSTALL).await;
    change_settings(&o, 1).await;
    gates.open(Gates::BEFORE_INSTALL);
    let (s, v) = sending.await.unwrap();
    assert_eq!(s, 409, "{v}");
    assert!(pi.prompts().is_empty());
    assert_eq!(o.app.store.latest_conversation().unwrap(), None);
    o.wait_torn_down().await;
    assert_eq!(phase(&o).await, "none");
}

/// After Stop, the panel is idle only once the stopped run's end is passed
/// on; until then a message is refused, and the next run is not taken for
/// idle (review P58-C1).
#[tokio::test]
async fn stopped_run_ends_before_the_next_is_admitted() {
    let pi = Pi::new("hold", &[]);
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    o.say("one").await;
    gates.close(Gates::PUMP_SETTLED);
    let (s, _, _) = o.call(Method::POST, "/api/assistant/stop", json!({})).await;
    assert_eq!(s, 200);
    reach(&gates, Gates::PUMP_SETTLED).await;
    assert_eq!(phase(&o).await, "stopping");
    let (s, v, _) = o.say("two").await;
    assert_eq!((s, v["error"].as_str()), (409, Some("Assistant is busy")));
    gates.open(Gates::PUMP_SETTLED);
    wait_phase(&o, "idle").await;
    let (s, _, _) = o.say("three").await;
    assert_eq!(s, 200);
    // Held: it stays running.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(phase(&o).await, "running");
    assert_eq!(pi.prompts().len(), 2);
}

/// An ended session's stop, passed on after a new session started, leaves
/// the new one alone (review P57-C4), even when the old conversation is
/// old enough to be removed as the new one starts: its id is not reused
/// (review P59-C2).
#[tokio::test]
async fn old_session_stop_leaves_the_new_one() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let (gates, panel) = gated();
    let panel = PanelOptions {
        // Everything ended is old enough to be removed.
        retention: chrono::Duration::seconds(-1),
        ..panel
    };
    let o = owner(Some(&pi), Some(panel)).await;
    let (_, v, _) = o.say("one").await;
    let first = v["conversation"].as_i64().unwrap();
    wait_phase(&o, "idle").await;
    gates.close(Gates::PUMP_STOPPED);
    gates.close(Gates::PUMP_DONE);
    let (s, v, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(true)));
    reach(&gates, Gates::PUMP_STOPPED).await;
    let (s, v, _) = o.say("two").await;
    assert_eq!(s, 200, "{v}");
    let second = v["conversation"].as_i64().unwrap();
    assert!(second > first, "{second} after {first}");
    wait_phase(&o, "idle").await;
    // The old pump passes on its stop, and is done.
    gates.open(Gates::PUMP_STOPPED);
    reach(&gates, Gates::PUMP_DONE).await;
    gates.open(Gates::PUMP_DONE);
    assert_eq!(phase(&o).await, "idle");
    let c = o.app.store.latest_conversation().unwrap().unwrap();
    assert_eq!((c.id, c.ended_at), (second, None));
    let rows = o.app.store.transcript(second).unwrap();
    assert!(!rows.iter().any(|r| r.text.contains("ended")), "{rows:?}");
    let (s, v, _) = o.say("three").await;
    assert_eq!((s, v["conversation"].as_i64()), (200, Some(second)));
}

/// A Stop held after its claim while its run ends by itself, and the next
/// run starts: the Stop stops nothing (review P59-C1). Each run is held by
/// the fake until the test releases it, so run 1 is active when Stop
/// claims it and run 2 is active when the Stop reaches the session (review
/// P60-C1).
#[tokio::test]
async fn late_stop_does_not_abort_the_next_run() {
    let releases = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let release = releases.path().join("release");
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_RELEASE", release.to_str().unwrap()),
            ("FAKE_PI_MESSAGE", &reply("OK")),
        ],
    );
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    o.say("one").await;
    gates.close(Gates::STOP_AFTER_CLAIM);
    let stopping = {
        let (c, csrf, base, h) = (
            o.c.clone(),
            o.csrf.clone(),
            o.app.base.clone(),
            same_origin(&o.app),
        );
        tokio::spawn(async move {
            c.post(format!("{base}/api/assistant/stop"))
                .headers(h)
                .header("x-ud-csrf", csrf)
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap()
                .status()
        })
    };
    reach(&gates, Gates::STOP_AFTER_CLAIM).await;
    // Run 1 ends by itself; run 2 starts and is held.
    std::fs::write(release.with_extension("1"), "").unwrap();
    wait_phase(&o, "idle").await;
    let (s, v, _) = o.say("two").await;
    assert_eq!(s, 200, "{v}");
    gates.open(Gates::STOP_AFTER_CLAIM);
    // Answered while run 2 is still held: it aborted nothing (an abort
    // would wait for run 2 to settle).
    let status = tokio::time::timeout(Duration::from_secs(5), stopping)
        .await
        .expect("Stop answered while run 2 is held")
        .unwrap();
    assert_eq!(status, 200);
    std::fs::write(release.with_extension("2"), "").unwrap();
    o.wait_rows(Role::Assistant, 2).await;
    assert!(
        !pi.log().iter().any(|l| l.contains(r#""type":"abort""#)),
        "nothing aborted"
    );
}

/// End while the abort a protocol failure calls for is stuck: the
/// session's own reason stands (review P58-C5).
#[tokio::test]
async fn end_during_protocol_abort_keeps_its_reason() {
    let pi = Pi::new("queued,big_dialog", &[]);
    let o = owner(Some(&pi), None).await;
    let (s, v, _) = o.say("one").await;
    assert_eq!(s, 200, "{v}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, v, _) = o.call(Method::POST, "/api/assistant/end", json!({})).await;
    assert_eq!((s, v["ended"].as_bool()), (200, Some(false)));
    let c = o.wait_ended().await;
    assert_eq!(c.end_reason.as_deref(), Some("protocol_queued"));
    o.wait_torn_down().await;
}

/// Reads a stream to its end; the raw text it sent.
async fn read_to_end(r: &mut reqwest::Response) -> String {
    let mut all = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(10), r.chunk())
        .await
        .expect("the stream ended in time")
        .unwrap()
    {
        all.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    all
}

async fn open_stream_for(app: &App, c: &reqwest::Client) -> reqwest::Response {
    let before = app.state.assistant_connections();
    let r = c
        .get(format!("{}/api/assistant/stream", app.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    while app.state.assistant_connections() <= before {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r
}

/// Review P124-C2: without a password, browser B has the panel's stream
/// open; A turns a password on, which ends B's session. The next event
/// reaches A's panel but not B, whose stream ends.
#[tokio::test]
async fn stream_ends_when_its_session_ends() {
    let pi = Pi::new("", &[]);
    let app = start(Options {
        assistant: Some(pi.launch()),
        ..Options::default()
    })
    .await;
    // The provider is configured with a password (owner decision 52),
    // which `update-desk auth reset` then removes.
    let owner = owner_client(&app).await;
    let (_, html) = page(&app, &owner, "/").await;
    let o = Owner {
        csrf: csrf_of(&html),
        app,
        c: owner,
    };
    configure(&o).await;
    o.app.store.reset_password().unwrap();
    let a = open_client(&o.app).await;
    let b = open_client(&o.app).await;
    let o = Owner { c: a, ..o };
    let mut stream_b = open_stream_for(&o.app, &b).await;
    assert_eq!(
        set_password(&o.app, &o.c, PASSWORD, PASSWORD)
            .await
            .status(),
        200
    );
    let (_, html) = page(&o.app, &o.c, "/").await;
    let o = Owner {
        csrf: csrf_of(&html),
        ..o
    };
    let mut stream_a = open_stream_for(&o.app, &o.c).await;
    let (s, v, _) = o.say("hello").await;
    assert_eq!(s, 200, "{v}");
    // A's panel gets events …
    let raw = read_sse(&mut stream_a, |t| !events(t).is_empty()).await;
    assert!(!events(&raw).is_empty());
    // … B gets nothing more, and its stream ends.
    let rest = read_to_end(&mut stream_b).await;
    assert!(!rest.contains("data:"), "{rest}");
    assert_eq!(o.app.state.assistant_connections(), 1);
}

/// An idle stream checks its session at each keep-alive, so it ends even
/// when nothing is published.
#[tokio::test]
async fn idle_stream_ends_when_its_session_ends() {
    let app = start(Options {
        panel: Some(PanelOptions {
            keep_alive: Duration::from_millis(50),
            ..PanelOptions::default()
        }),
        ..Options::default()
    })
    .await;
    let a = open_client(&app).await;
    let b = open_client(&app).await;
    let mut stream_b = open_stream_for(&app, &b).await;
    // A keep-alive while the session lives.
    let first = read_sse(&mut stream_b, |t| t.contains(':')).await;
    assert!(!first.contains("data:"), "{first}");
    assert_eq!(
        set_password(&app, &a, PASSWORD, PASSWORD).await.status(),
        200
    );
    let rest = read_to_end(&mut stream_b).await;
    assert!(!rest.contains("data:"), "{rest}");
    assert_eq!(app.state.assistant_connections(), 0);
}

/// Discovery on `demo-local` switched on, under a root of its own.
async fn enable_discovery(o: &Owner) -> tempfile::TempDir {
    let root = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let (s, v, _) = o
        .call(
            Method::PUT,
            "/api/discovery/hosts/demo-local",
            json!({ "destination": shown_destination(&o.app, "demo-local"), "enabled": true, "roots": [root.path().to_str().unwrap()] }),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    root
}

async fn discover(o: &Owner, body: Value) -> (u16, Value) {
    let mut body = body;
    if body.get("destination").is_none() {
        body["destination"] = json!(shown_destination(&o.app, "demo-local"));
    }
    let (s, v, _) = o.call(Method::POST, "/api/discovery/sessions", body).await;
    (s, v)
}

fn discovery_sessions(o: &Owner) -> Vec<ud_store::DiscoverySession> {
    o.app.store.discovery_sessions("demo-local", 20).unwrap()
}

/// One click on Discover, with no assistant running: the assistant
/// starts, the session is opened in its launch, and the owner's message
/// naming the session reaches Pi, whose tool call in that launch is
/// admitted. The owner copies nothing (owner feedback, 2026-12-02).
#[tokio::test]
async fn discover_starts_the_assistant_and_hands_it_the_session() {
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("OK")),
            ("FAKE_PI_CALL", EXPLORE_SESSION_1),
            // As a provider's round trip: the run's tool call comes after
            // Pi's acceptance has been read.
            ("FAKE_PI_RUN_MS", "300"),
        ],
    );
    let o = owner(Some(&pi), None).await;
    let _root = enable_discovery(&o).await;
    let (s, v) = discover(
        &o,
        json!({ "host_id": "demo-local", "request": "find the plugin manager" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["session_id"], 1, "{v}");
    let conversation = o.app.store.latest_conversation().unwrap().unwrap();
    assert_eq!(v["conversation"], conversation.id);
    let session = o.app.store.discovery_session(1).unwrap().unwrap();
    assert_eq!(session.launch_id, Some(conversation.launch_id));
    assert_eq!(session.request.as_deref(), Some("find the plugin manager"));
    let rows = o.wait_rows(Role::User, 1).await;
    let (_, sent) = rows.iter().find(|(r, _)| *r == Role::User).unwrap();
    assert!(
        sent.contains("Discover host demo-local in discovery session 1.")
            && sent.contains("The owner's request: find the plugin manager")
            && sent.contains("ud_record_suggest"),
        "{sent}"
    );
    // Eval 5 (2026-12-03): a directed request asks for its own items only.
    assert!(
        sent.contains("suggest a record card with ud_record_suggest for what the request asks for, and nothing else")
            && !sent.contains("for each app"),
        "{sent}"
    );
    let prompts = pi.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("discovery session 1"), "{prompts:?}");
    let answer = {
        let mut answer = None;
        for _ in 0..200 {
            answer = pi
                .log()
                .iter()
                .find_map(|l| l.strip_prefix("call ").map(str::to_owned));
            if answer.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        answer.expect("Pi's tool call")
    };
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("find the plugin manager"), "{answer}");
    // Idle: the next Discover goes to the same launch and conversation,
    // as a full survey.
    wait_phase(&o, "idle").await;
    let (s, v) = discover(&o, json!({ "host_id": "demo-local" })).await;
    assert_eq!(s, 200, "{v}");
    let second = v["session_id"].as_i64().unwrap();
    assert_eq!(v["conversation"], conversation.id);
    assert_eq!(
        o.app
            .store
            .discovery_session(second)
            .unwrap()
            .unwrap()
            .launch_id,
        session.launch_id
    );
    let rows = o.wait_rows(Role::User, 2).await;
    assert!(
        rows.iter().any(|(r, t)| *r == Role::User
            && t.contains(&format!("discovery session {second}. A full survey."))),
        "{rows:?}"
    );
    assert_eq!(pi.started(), 1);
}

/// A Discover the assistant does not take opens no session: not
/// configured, a key in the request, a key-shaped request until confirmed,
/// or the assistant busy.
#[tokio::test]
async fn refused_discover_opens_no_session() {
    let pi = Pi::new(
        "",
        &[
            ("FAKE_PI_MESSAGE", &reply("OK")),
            ("FAKE_PI_RUN_MS", "3000"),
        ],
    );
    let o = unconfigured(Some(&pi), None).await;
    let _root = enable_discovery(&o).await;
    let (s, v) = discover(&o, json!({ "host_id": "demo-local" })).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (422, Some("The assistant is not configured"))
    );
    configure(&o).await;
    let (s, v) = discover(
        &o,
        json!({ "host_id": "demo-local", "request": format!("use {KEY}") }),
    )
    .await;
    assert_eq!(s, 422, "{v}");
    assert!(!v.to_string().contains(KEY));
    let (s, v) = discover(
        &o,
        json!({ "host_id": "demo-local", "request": format!("use {KEY2}") }),
    )
    .await;
    assert_eq!(
        (s, v["needs_confirmation"].as_bool()),
        (422, Some(true)),
        "{v}"
    );
    assert!(discovery_sessions(&o).is_empty());
    assert!(pi.prompts().is_empty());
    assert_eq!(pi.started(), 0);
    let (s, v) = discover(
        &o,
        json!({ "host_id": "demo-local", "request": format!("use {KEY2}"),
            "confirm_key_shaped": true }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    // Its run takes 3 s: the assistant is busy.
    let (s, v) = discover(&o, json!({ "host_id": "demo-local" })).await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(discovery_sessions(&o).len(), 1);
    assert_eq!(pi.prompts().len(), 1);
}

/// A revision saved while Discover starts the assistant: the launch is not
/// kept and no session is opened (review P58-C3).
#[tokio::test]
async fn discover_with_revision_before_install_opens_no_session() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    let _root = enable_discovery(&o).await;
    gates.close(Gates::BEFORE_INSTALL);
    let (c, csrf, base, h) = (
        o.c.clone(),
        o.csrf.clone(),
        o.app.base.clone(),
        same_origin(&o.app),
    );
    let dest = shown_destination(&o.app, "demo-local");
    let sending = tokio::spawn(async move {
        let r = c
            .post(format!("{base}/api/discovery/sessions"))
            .headers(h)
            .header("x-ud-csrf", csrf)
            .header("content-type", "application/json")
            .body(json!({ "host_id": "demo-local", "destination": dest }).to_string())
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    });
    reach(&gates, Gates::BEFORE_INSTALL).await;
    change_settings(&o, 1).await;
    gates.open(Gates::BEFORE_INSTALL);
    let (s, v) = sending.await.unwrap();
    assert_eq!(s, 409, "{v}");
    assert!(discovery_sessions(&o).is_empty());
    assert!(pi.prompts().is_empty());
    o.wait_torn_down().await;
}

/// The call `FAKE_PI_CALL` makes on session 1, as `ud_host_explore`.
const EXPLORE_SESSION_1: &str =
    r#"{"tool":"ud_host_explore","args":{"session_id":1,"op":"session"}}"#;

/// Waits for Pi's `n`-th tool call answer.
async fn call_answer(pi: &Pi, n: usize) -> String {
    for _ in 0..200 {
        let answers: Vec<String> = pi
            .log()
            .iter()
            .filter_map(|l| l.strip_prefix("call ").map(str::to_owned))
            .collect();
        if answers.len() >= n {
            return answers[n - 1].clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no tool call {n}: {:?}", pi.log());
}

/// Pi refuses the prompt naming the session, or handles it without a run:
/// the owner is told, the session is closed and was never given to the
/// launch, and a later turn in the same launch cannot use it (review
/// P369-1).
#[tokio::test]
async fn discover_pi_does_not_take_leaves_no_usable_session() {
    for first in ["refused", "handled"] {
        let pi = Pi::new(
            "",
            &[
                ("FAKE_PI_MESSAGE", &reply("OK")),
                ("FAKE_PI_FIRST_PROMPT", first),
                ("FAKE_PI_CALL", EXPLORE_SESSION_1),
            ],
        );
        let o = owner(Some(&pi), None).await;
        let _root = enable_discovery(&o).await;
        let (s, v) = discover(&o, json!({ "host_id": "demo-local" })).await;
        assert_eq!(s, 409, "{first}: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("did not take the discovery request"),
            "{first}: {v}"
        );
        assert!(v.get("session_id").is_none(), "{first}: {v}");
        let session = o.app.store.discovery_session(1).unwrap().unwrap();
        assert!(session.ended_at.is_some(), "{first}: still open");
        assert_eq!(session.launch_id, None, "{first}");
        let rows = o.wait_rows(Role::Notice, 2).await;
        assert!(
            rows.iter()
                .any(|(r, t)| *r == Role::Notice && t == "The assistant did not accept the message"),
            "{first}: {rows:?}"
        );
        wait_phase(&o, "idle").await;
        let (s, v, _) = o.say("go on").await;
        assert_eq!(s, 200, "{first}: {v}");
        let answer = call_answer(&pi, 1).await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{first}: {answer}");
        assert!(o.app.store.discovery_log(1).unwrap().is_empty(), "{first}");
        assert_eq!(pi.started(), 1, "{first}");
    }
}

/// Discovery switched off for the host while Discover starts the
/// assistant: no session is opened and nothing is sent (review P369-2).
#[tokio::test]
async fn discover_with_host_disabled_before_install_opens_no_session() {
    let pi = Pi::new("", &[("FAKE_PI_MESSAGE", &reply("OK"))]);
    let (gates, panel) = gated();
    let o = owner(Some(&pi), Some(panel)).await;
    let _root = enable_discovery(&o).await;
    gates.close(Gates::BEFORE_INSTALL);
    let (c, csrf, base, h) = (
        o.c.clone(),
        o.csrf.clone(),
        o.app.base.clone(),
        same_origin(&o.app),
    );
    let dest = shown_destination(&o.app, "demo-local");
    let sending = tokio::spawn(async move {
        let r = c
            .post(format!("{base}/api/discovery/sessions"))
            .headers(h)
            .header("x-ud-csrf", csrf)
            .header("content-type", "application/json")
            .body(json!({ "host_id": "demo-local", "destination": dest }).to_string())
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    });
    reach(&gates, Gates::BEFORE_INSTALL).await;
    let mut host = o.app.store.discovery_host("demo-local").unwrap().unwrap();
    host.enabled = false;
    o.app.store.set_discovery_host(&host).unwrap();
    gates.open(Gates::BEFORE_INSTALL);
    let (s, v) = sending.await.unwrap();
    assert_eq!(
        (s, v["error"].as_str()),
        (422, Some("Enable discovery for this host first"))
    );
    assert!(discovery_sessions(&o).is_empty());
    assert!(pi.prompts().is_empty());
}
