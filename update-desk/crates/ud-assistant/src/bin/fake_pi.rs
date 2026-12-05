//! A scripted stand-in for `pi --mode rpc`, for tests only. It answers the
//! RPC commands the client sends the way Pi 1.7.0 does (gate 0b V5), and
//! `FAKE_PI_FLAGS` (comma-separated) bends that:
//!
//! - `settled_before_response`: a prompt's whole run, `agent_settled`
//!   included, is printed before the prompt's response.
//! - `hold`: a started run waits for `abort`.
//! - `ignore_abort`: `abort` gets no response and settles nothing.
//! - `no_prompt_response`: a prompt gets no response and starts no run.
//! - `queued`: a prompt is answered `disposition: "queued"`.
//! - `queue_update`: a started run reports a non-empty queue.
//! - `reverse`: `get_state` is answered only after the next command, and
//!   after that command's own response.
//! - `dialogs`: at start, a `select` dialog `d1`, a `notify` `n1`, then
//!   `d1` again.
//! - `oversized`: a prompt is answered with a record over 4 MiB.
//! - `u2028_crlf`: events carry U+2028 in a string and end with CRLF.
//! - `stderr_noise`: at start, stderr gets `FAKE_PI_SECRET`, a response-
//!   shaped line, and more than 256 KiB of filler.
//! - `ignore_term`: SIGTERM and the end of stdin are logged and ignored.
//! - `exit_on_prompt`: a started run exits the process.
//! - `exit_unanswered`: a prompt exits the process before any response.
//! - `refuse_prompt`: a prompt is refused (`success: false`).
//! - `no_abort_response`: `abort` settles the run but is never answered.
//! - `stderr_straddle`: stderr gets `FAKE_PI_PAD` bytes of filler, then
//!   `FAKE_PI_SECRET`, then more filler.
//! - `stderr_invalid`: stderr gets 64 bytes that are not UTF-8.
//! - `dialog_flood`: at start, `FAKE_PI_DIALOGS` `select` dialogs with
//!   16 KiB ids, then a `marker` event; stdin is not read for
//!   `FAKE_PI_STALL_MS`.
//! - `respond_on_abort`: a prompt's response is held until `abort`, then
//!   given with `FAKE_PI_DISPOSITION` (default `started`).
//! - `slow_abort`: `abort` settles the run after 500 ms.
//! - `spawn_child`: at start, `/bin/sleep 60` runs in the same process
//!   group; its pid is logged as `child <pid>`.
//! - `settle_without_response`: a prompt's run settles, but the prompt gets
//!   no response.
//! - `big_dialog`: a held run also asks a dialog with a 128 KiB id and
//!   reads no stdin for 300 ms, so its cancellation blocks stdin; halfway
//!   through, the run settles by itself. With `queued`, the dialog comes
//!   before the `queued` response, and stdin is not read for 3 s after.
//! - `stderr_split`: stderr gets an invalid byte, then `FAKE_PI_SECRET` in
//!   two writes split at byte `FAKE_PI_SPLIT`.
//! - `event_stream`: a prompt starts `message_update` events back to back
//!   for 3 s, whatever else happens.
//! - `detached_stderr`: at start, a shell outside the process group keeps
//!   stderr open, writes `late-tail` to it after 1 s, and exits.
//! - `small_stdin`: stdin's pipe is shrunk to 4 KiB (then `ready` is
//!   logged) and not read for `FAKE_PI_STALL_MS`.
//!
//! - `exit_at_start`: prints an `Error:` line on stderr and exits 1.
//! - `stdout_garbage`: at start, prints a line on stdout that is not JSON.
//! - `no_state_response`: `get_state` is never answered.
//! - `state_then_garbage`: `get_state` is answered, and a line that is not
//!   JSON follows in the same write.
//! - `no_handshake`: no handshake, even with `UD_TOOL_SOCKET` set.
//! - `auth_credential`: `auth.json` gets a saved key instead of `{}`.
//! - `late_write`: at the end of stdin, waits 300 ms, then writes `late` in
//!   the agent directory and logs `late ok` or `late failed`.
//! - `version_fails`, `version_hangs`: `--version` exits 1, or never exits.
//! - `FAKE_PI_STATE_MODEL`, `FAKE_PI_STATE_PROVIDER`: the model or provider
//!   `get_state` reports instead.
//! - `FAKE_PI_FIRST_PROMPT`: `refused` (`success: false`) or `handled`
//!   (no run) for the process's first prompt; later prompts as usual.
//! - `FAKE_PI_MESSAGE`: a run reports this assistant message (JSON) in a
//!   `message_end`, with `{KEY}` replaced by the key Pi was given.
//! - `FAKE_PI_RUN_MS`: a run starts this many milliseconds after its
//!   prompt; stdin is not read meanwhile.
//! - `FAKE_PI_EXIT_AFTER_SETTLE`: the process exits once a run has
//!   settled.
//! - `FAKE_PI_DELTAS`: a run streams these strings (a JSON array) as Pi
//!   1.7.0 does: `message_start`, a `message_update` with a `text_delta`
//!   for each, then a `message_end` with their text (unless
//!   `FAKE_PI_MESSAGE` is set). `{KEY}` is replaced as above.
//!   `FAKE_PI_REPEAT` streams the list that many times; `FAKE_PI_SPLIT`
//!   re-cuts its text into deltas of that many characters.
//! - `FAKE_PI_DELTA_MS`: a pause before each streamed delta.
//! - `FAKE_PI_RELEASE`: run `n` (counting from 1) starts only once the
//!   file `<FAKE_PI_RELEASE>.<n>` exists; stdin is not read meanwhile.
//! - `FAKE_PI_STALL_FILE`: with `small_stdin`, stdin is not read until this
//!   file exists.
//! - `FAKE_PI_HANDSHAKE_MS`: logs `handshake waiting`, then waits this
//!   long before the extension's handshake.
//! - `FAKE_PI_STALL_PROMPT_MS`: after answering `get_state`, stdin is not
//!   read for this long (with `small_stdin`, a large prompt's write
//!   stalls).
//! - `FAKE_PI_CALL`: a run calls this tool over the launch's tool socket,
//!   as the extension does (`{"tool": name, "args": {...}}`), with the
//!   request id `call_<n>` for its n-th call, logs `call <status line>
//!   <body>` and reports a `tool_execution_start` for it.
//! - `FAKE_PI_TOOL`: a run reports a `tool_execution_start` with this
//!   tool name and `FAKE_PI_TOOL_ARGS` (JSON) as its arguments.
//! - `FAKE_PI_SCRIPT` (PLAN Task 28 Part C): the model's tool calls, as a
//!   file of JSON `{"<item>": [<run>, …]}`. The item is the prompt's first
//!   line, `Item: <item>`; its n-th prompt plays its n-th run, counting the
//!   runs `FAKE_PI_LOG` already has for it (so a Pi launched again for the
//!   item goes on where the last one stopped), either a list of calls or
//!   `{"calls": [...], "hold": true}` or `{"calls": [...], "exit": true}`.
//!   Each call (`{"tool", "args", "id"?}`, the id `call_<n>` when absent)
//!   is made over the tool socket, in order, each after the previous one's
//!   answer, and logged as `call <id> <status line> <body>`. A run then
//!   settles, with `hold` waits for `abort`, or with `exit` exits the
//!   process without settling. A prompt beyond the script makes no call.
//!
//! Launched as Update Desk launches Pi (DESIGN 7.3), it also behaves like
//! Pi there: `--version` prints `FAKE_PI_VERSION` (default `1.7.0`) and logs
//! `version {…}` (its home, agent directory, working directory and
//! variable names); otherwise it logs `start {…}` (its arguments, working
//! directory and environment), writes `{}` to `auth.json` in
//! `PI_CODING_AGENT_DIR`, makes the extension's handshake on
//! `UD_TOOL_SOCKET` with `FAKE_PI_TOOLS` (comma-separated; default all of
//! Update Desk's tools, or the update mode's when `UD_TOOL_MODE=update`)
//! and logs `handshake <status>`, and `get_state` reports the
//! `--provider` and `--model` it was given.
//!
//! Every `FAKE_PI_*` setting is read from the environment or, since that
//! launch clears it, from `fake_pi.env` (`NAME=VALUE` lines) beside the path
//! it was started by.
//!
//! Every stdin line, `eof` and `term` are appended to `FAKE_PI_LOG`.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

#[derive(Clone)]
struct Out {
    stdout: Arc<Mutex<tokio::io::Stdout>>,
    crlf: bool,
}

impl Out {
    async fn line(&self, v: &Value) {
        let mut s = serde_json::to_string(v).expect("json");
        s.push_str(if self.crlf { "\r\n" } else { "\n" });
        let mut o = self.stdout.lock().await;
        let _ = o.write_all(s.as_bytes()).await;
        let _ = o.flush().await;
    }

    async fn raw(&self, bytes: &[u8]) {
        let mut o = self.stdout.lock().await;
        let _ = o.write_all(bytes).await;
        let _ = o.flush().await;
    }
}

/// A `FAKE_PI_*` setting: the environment, else `fake_pi.env` beside
/// `argv[0]`.
fn conf(name: &str) -> Result<String, ()> {
    static FILE: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    if let Ok(v) = std::env::var(name) {
        return Ok(v);
    }
    FILE.get_or_init(|| {
        let Some(a0) = std::env::args_os().next() else {
            return Vec::new();
        };
        std::fs::read_to_string(std::path::Path::new(&a0).with_file_name("fake_pi.env"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    })
    .iter()
    .find(|(k, _)| k == name)
    .map(|(_, v)| v.clone())
    .ok_or(())
}

/// The environment, sorted by name (test keys are synthetic).
fn env_json() -> Value {
    // Lossy, as Node reads it.
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| (lossy(&k), lossy(&v)))
        .collect();
    env.sort();
    Value::Object(
        env.into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect(),
    )
}

fn lossy(s: &std::ffi::OsStr) -> String {
    s.to_string_lossy().into_owned()
}

/// The value after `flag` in the arguments.
fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// The extension's handshake, as `tools.ts` makes it: a POST over the
/// socket with the token. Returns the status line.
fn handshake(socket: &str, token: &str, tools: &[String]) -> String {
    use std::io::{BufRead, BufReader};
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket) else {
        return "connect failed".into();
    };
    let body = json!({ "active_tools": tools }).to_string();
    let req = format!(
        "POST /handshake HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if s.write_all(req.as_bytes()).is_err() {
        return "write failed".into();
    }
    let mut line = String::new();
    let _ = BufReader::new(s).read_line(&mut line);
    line.trim().to_owned()
}

/// One tool call over the tool socket, as `tools.ts` makes it: the
/// status line and the body.
fn tool_call(socket: &str, token: &str, tool: &str, args: &Value) -> String {
    use std::io::Read;
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket) else {
        return "connect failed".into();
    };
    // Each call its own id, as Pi's tool calls have: `call_1`, `call_2`, …
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let body = json!({ "tool": tool, "args": args, "request_id": format!("call_{n}") }).to_string();
    let req = format!(
        "POST /tools/{tool} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if s.write_all(req.as_bytes()).is_err() {
        return "write failed".into();
    }
    let mut all = String::new();
    let _ = s.read_to_string(&mut all);
    let status = all.lines().next().unwrap_or_default().trim().to_owned();
    let body = all.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    format!("{status} {body}")
}

/// One tool call with a given request id, as [`tool_call`] makes it.
fn tool_call_as(socket: &str, token: &str, tool: &str, args: &Value, id: &str) -> String {
    use std::io::Read;
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket) else {
        return "connect failed".into();
    };
    let body = json!({ "tool": tool, "args": args, "request_id": id }).to_string();
    let req = format!(
        "POST /tools/{tool} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if s.write_all(req.as_bytes()).is_err() {
        return "write failed".into();
    }
    let mut all = String::new();
    let _ = s.read_to_string(&mut all);
    let status = all.lines().next().unwrap_or_default().trim().to_owned();
    let body = all.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    format!("{status} {body}")
}

/// Plays the script's next run for the prompt's item (`FAKE_PI_SCRIPT`).
/// Returns whether the run holds until `abort`.
async fn scripted(out: &Out, path: &str, prompt: &str) -> bool {
    static PLAYED: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let item = prompt
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("Item: "))
        .unwrap_or_default()
        .trim()
        .to_owned();
    // The item's runs so far, this process's and earlier launches' (the
    // log), whichever knows more.
    let logged = conf("FAKE_PI_LOG")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or(0, |l| {
            l.lines()
                .filter(|x| {
                    x.strip_prefix("run ")
                        .and_then(|r| r.rsplit_once(' '))
                        .is_some_and(|(i, _)| i == item)
                })
                .count()
        });
    let n = {
        let mut p = PLAYED.lock().unwrap_or_else(|e| e.into_inner());
        match p.iter_mut().find(|(i, _)| *i == item) {
            Some((_, n)) => {
                *n = (*n + 1).max(logged);
                *n
            }
            None => {
                p.push((item.clone(), logged));
                logged
            }
        }
    };
    let script: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_default())
        .unwrap_or_default();
    let run = script[&item][n].clone();
    let flag = |name: &str| run.get(name).and_then(Value::as_bool) == Some(true);
    let (calls, hold, exit) = match &run {
        Value::Array(c) => (c.clone(), false, false),
        Value::Object(o) => (
            o.get("calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            flag("hold"),
            flag("exit"),
        ),
        _ => (Vec::new(), false, false),
    };
    log(&format!("run {item} {n}"));
    out.line(&json!({ "type": "agent_start" })).await;
    let socket = std::env::var_os("UD_TOOL_SOCKET").map(|s| lossy(&s));
    let token = std::env::var("UD_TOOL_TOKEN").ok();
    for c in calls {
        let tool = c["tool"].as_str().unwrap_or_default().to_owned();
        let id = c["id"].as_str().map(str::to_owned).unwrap_or_else(|| {
            format!(
                "call_{}",
                CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
            )
        });
        out.line(&json!({ "type": "tool_execution_start", "toolCallId": id,
            "toolName": tool, "args": c["args"] }))
            .await;
        let answer = match (&socket, &token) {
            (Some(s), Some(t)) => {
                let (s, t, tool, args, id) = (
                    s.clone(),
                    t.clone(),
                    tool.clone(),
                    c["args"].clone(),
                    id.clone(),
                );
                // Blocking I/O off the runtime's thread, so stdin's reader
                // is not held up meanwhile.
                tokio::task::spawn_blocking(move || tool_call_as(&s, &t, &tool, &args, &id))
                    .await
                    .unwrap_or_else(|_| "call failed".into())
            }
            _ => "no tool socket".into(),
        };
        log(&format!("call {id} {answer}"));
    }
    if exit {
        log(&format!("exit {item} {n}"));
        std::process::exit(0);
    }
    if !hold {
        out.line(&json!({ "type": "agent_end", "messages": [] }))
            .await;
        out.line(&json!({ "type": "agent_settled", "aborted": false }))
            .await;
    }
    hold
}

fn log(line: &str) {
    if let Ok(p) = conf("FAKE_PI_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
    {
        // One write, so launches sharing a log do not interleave.
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

fn response(id: &Value, command: &str, data: Value) -> Value {
    json!({ "id": id, "type": "response", "command": command, "success": true, "data": data })
}

/// Waits until `path` exists.
async fn until_file(path: &str) {
    while !std::path::Path::new(path).exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn run_events(out: &Out, text: &str, settle: bool) {
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if let Ok(prefix) = conf("FAKE_PI_RELEASE") {
        let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        until_file(&format!("{prefix}.{n}")).await;
    }
    if let Ok(ms) = conf("FAKE_PI_RUN_MS") {
        tokio::time::sleep(Duration::from_millis(ms.parse().unwrap_or(0))).await;
    }
    out.line(&json!({ "type": "agent_start" })).await;
    out.line(&json!({ "type": "message_update", "delta": text }))
        .await;
    // The key Pi was given, as a provider might echo it.
    let key = std::env::vars_os()
        .find(|(k, _)| k.to_string_lossy().ends_with("_API_KEY"))
        .map(|(_, v)| lossy(&v))
        .unwrap_or_default();
    if let Ok(c) = conf("FAKE_PI_CALL") {
        let c: Value = serde_json::from_str(&c).expect("FAKE_PI_CALL");
        let tool = c["tool"].as_str().expect("tool").to_owned();
        let answer = match (
            std::env::var_os("UD_TOOL_SOCKET").map(|s| lossy(&s)),
            std::env::var("UD_TOOL_TOKEN"),
        ) {
            (Some(socket), Ok(token)) => tool_call(&socket, &token, &tool, &c["args"]),
            _ => "no tool socket".into(),
        };
        log(&format!("call {answer}"));
        out.line(
            &json!({ "type": "tool_execution_start", "toolCallId": "call_1",
            "toolName": tool, "args": c["args"] }),
        )
        .await;
    }
    if let Ok(name) = conf("FAKE_PI_TOOL") {
        let args: Value = conf("FAKE_PI_TOOL_ARGS")
            .map(|a| serde_json::from_str(&a.replace("{KEY}", &key)).expect("FAKE_PI_TOOL_ARGS"))
            .unwrap_or(json!({}));
        out.line(
            &json!({ "type": "tool_execution_start", "toolCallId": "call_1",
            "toolName": name, "args": args }),
        )
        .await;
    }
    let mut streamed = None;
    if let Ok(d) = conf("FAKE_PI_DELTAS") {
        let mut deltas: Vec<String> =
            serde_json::from_str(&d.replace("{KEY}", &key)).expect("FAKE_PI_DELTAS");
        if let Ok(n) = conf("FAKE_PI_SPLIT") {
            let n: usize = n.parse().expect("FAKE_PI_SPLIT");
            let all: Vec<char> = deltas.concat().chars().collect();
            deltas = all.chunks(n).map(|c| c.iter().collect()).collect();
        }
        let repeat: usize = conf("FAKE_PI_REPEAT").map_or(1, |n| n.parse().unwrap_or(1));
        out.line(&json!({ "type": "message_start",
            "message": { "role": "assistant", "content": [] } }))
            .await;
        let mut all = String::new();
        let pause: Option<u64> = conf("FAKE_PI_DELTA_MS").ok().and_then(|m| m.parse().ok());
        for _ in 0..repeat {
            for d in &deltas {
                if let Some(ms) = pause {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                all.push_str(d);
                out.line(&json!({ "type": "message_update",
                    "assistantMessageEvent": { "type": "text_delta", "contentIndex": 0, "delta": d } }))
                    .await;
            }
        }
        streamed = Some(all);
    }
    if let Ok(m) = conf("FAKE_PI_MESSAGE") {
        let m: Value = serde_json::from_str(&m.replace("{KEY}", &key)).expect("FAKE_PI_MESSAGE");
        out.line(&json!({ "type": "message_end", "message": m }))
            .await;
    } else if let Some(text) = streamed {
        out.line(&json!({ "type": "message_end", "message": {
            "role": "assistant", "content": [{ "type": "text", "text": text }],
            "stopReason": "stop" } }))
            .await;
    }
    out.line(&json!({ "type": "agent_end", "messages": [] }))
        .await;
    if settle {
        out.line(&json!({ "type": "agent_settled", "aborted": false }))
            .await;
        if conf("FAKE_PI_EXIT_AFTER_SETTLE").is_ok() {
            std::process::exit(0);
        }
    }
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn main() {
    let flags: Vec<String> = conf("FAKE_PI_FLAGS")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let has = |f: &str| flags.iter().any(|x| x == f);
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| lossy(&a)).collect();
    if args.iter().any(|a| a == "--version") {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let names: Vec<String> = env_json().as_object().unwrap().keys().cloned().collect();
        log(&format!(
            "version {}",
            json!({
                "pid": std::process::id(),
                "home": var("HOME"),
                "agent": var("PI_CODING_AGENT_DIR"),
                "cwd": std::env::current_dir().unwrap_or_default(),
                "env": names,
            })
        ));
        if has("version_fails") {
            std::process::exit(1);
        }
        if has("version_hangs") {
            std::thread::sleep(Duration::from_secs(60));
        }
        println!(
            "{}",
            conf("FAKE_PI_VERSION").unwrap_or_else(|_| "1.7.0".into())
        );
        return;
    }
    let agent_dir = std::env::var("PI_CODING_AGENT_DIR").ok();
    if agent_dir.is_some() {
        log(&format!(
            "start {}",
            json!({
                "argv": args,
                "pid": std::process::id(),
                "cwd": std::env::current_dir().unwrap_or_default(),
                "env": env_json(),
            })
        ));
    }
    if has("exit_at_start") {
        eprintln!("Error: synthetic startup failure");
        std::process::exit(1);
    }
    if let Some(a) = &agent_dir {
        let auth = std::path::Path::new(a).join("auth.json");
        let body = if has("auth_credential") {
            r#"{"openai":{"type":"api_key","key":"sk-synthetic-saved-key"}}"#
        } else {
            "{}"
        };
        let _ = std::fs::write(auth, body);
    }
    let provider = conf("FAKE_PI_STATE_PROVIDER")
        .ok()
        .or_else(|| arg_after(&args, "--provider"));
    let model = conf("FAKE_PI_STATE_MODEL")
        .ok()
        .or_else(|| arg_after(&args, "--model"))
        .unwrap_or_else(|| "fake-model".into());
    // The socket's path is read lossily, as Node reads it (review P51).
    if let (Some(socket), Ok(token)) = (
        std::env::var_os("UD_TOOL_SOCKET").map(|s| lossy(&s)),
        std::env::var("UD_TOOL_TOKEN"),
    ) && !has("no_handshake")
    {
        let tools: Vec<String> = match conf("FAKE_PI_TOOLS") {
            Ok(t) => t
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            // As the extension registers them: the update mode's tools
            // when `UD_TOOL_MODE` says so.
            Err(()) if std::env::var("UD_TOOL_MODE").as_deref() == Ok("update") => {
                ud_assistant::update_tools::UPDATE_TOOLS
                    .iter()
                    .map(|t| (*t).to_owned())
                    .collect()
            }
            Err(()) => ud_assistant::tools::TOOLS
                .iter()
                .map(|t| (*t).to_owned())
                .collect(),
        };
        if let Ok(ms) = conf("FAKE_PI_HANDSHAKE_MS") {
            log("handshake waiting");
            tokio::time::sleep(Duration::from_millis(ms.parse().unwrap_or(0))).await;
        }
        log(&format!("handshake {}", handshake(&socket, &token, &tools)));
    }
    if has("stdout_garbage") {
        let mut o = std::io::stdout();
        let _ = writeln!(o, "Error: synthetic output that is not JSON");
        let _ = o.flush();
    }
    let out = Out {
        stdout: Arc::new(Mutex::new(tokio::io::stdout())),
        crlf: has("u2028_crlf"),
    };
    let ignore_term = has("ignore_term");
    if ignore_term {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler");
        tokio::spawn(async move {
            while term.recv().await.is_some() {
                log("term");
            }
        });
    }
    if has("stderr_noise") {
        let secret = conf("FAKE_PI_SECRET").unwrap_or_default();
        let mut e = std::io::stderr();
        let _ = writeln!(e, "diagnostic with {secret} in it");
        let _ = writeln!(
            e,
            r#"{{"id":"ud-1","type":"response","command":"get_state","success":true,"data":{{"from":"stderr"}}}}"#
        );
        let filler = "x".repeat(1024);
        for _ in 0..400 {
            let _ = writeln!(e, "{filler}");
        }
    }
    if has("stderr_straddle") {
        let secret = conf("FAKE_PI_SECRET").unwrap_or_default();
        let pad: usize = conf("FAKE_PI_PAD")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        let mut e = std::io::stderr();
        let _ = e.write_all("p".repeat(pad).as_bytes());
        let _ = e.write_all(secret.as_bytes());
        let _ = e.write_all("q".repeat(4096).as_bytes());
        let _ = e.flush();
    }
    if has("stderr_split") {
        let secret = conf("FAKE_PI_SECRET").unwrap_or_default();
        let at: usize = conf("FAKE_PI_SPLIT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        let mut e = std::io::stderr();
        let _ = e.write_all(&[0xff]);
        let _ = e.write_all(&secret.as_bytes()[..at]);
        let _ = e.flush();
        std::thread::sleep(Duration::from_millis(200));
        let _ = e.write_all(&secret.as_bytes()[at..]);
        let _ = e.flush();
    }
    if has("detached_stderr") {
        use std::os::unix::process::CommandExt;
        // Waited for by nobody: it stands for something outside the
        // group holding stderr.
        #[allow(clippy::zombie_processes)]
        let _ = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 1; echo late-tail >&2"])
            .process_group(0)
            .spawn()
            .expect("sh");
    }
    if has("stderr_invalid") {
        let _ = std::io::stderr().write_all(&[0xff; 64]);
    }
    if has("spawn_child") {
        // Deliberately never waited for: it stands for a descendant Pi
        // leaves behind, which the client must end.
        #[allow(clippy::zombie_processes)]
        let c = std::process::Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .expect("sleep");
        log(&format!("child {}", c.id()));
    }
    if has("dialog_flood") {
        let n: usize = conf("FAKE_PI_DIALOGS")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(40);
        for i in 0..n {
            let id = format!("{i}-{}", "i".repeat(16 * 1024));
            out.line(&json!({ "type": "extension_ui_request", "id": id, "method": "select", "title": "t" }))
                .await;
        }
        out.line(&json!({ "type": "marker" })).await;
        let ms: u64 = conf("FAKE_PI_STALL_MS")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    if has("dialogs") {
        for (id, method) in [("d1", "select"), ("n1", "notify"), ("d1", "select")] {
            out.line(&json!({ "type": "extension_ui_request", "id": id, "method": method, "title": "t" }))
                .await;
        }
    }

    if has("small_stdin") {
        match nix::fcntl::fcntl(std::io::stdin(), nix::fcntl::FcntlArg::F_SETPIPE_SZ(4096)) {
            Ok(_) => log("ready"),
            Err(e) => log(&format!("pipe size not set: {e}")),
        }
        let ms: u64 = conf("FAKE_PI_STALL_MS")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(ms)).await;
        if let Ok(f) = conf("FAKE_PI_STALL_FILE") {
            until_file(&f).await;
        }
    }
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut running = false;
    let mut held_state: Option<Value> = None;
    let mut held_prompt: Option<Value> = None;
    let mut prompts = 0u32;
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            _ => break,
        };
        log(&format!("in {line}"));
        let Ok(cmd) = serde_json::from_str::<Value>(&line) else {
            out.line(&json!({ "type": "response", "command": "parse", "success": false, "error": "Failed to parse command" })).await;
            continue;
        };
        let id = cmd.get("id").cloned().unwrap_or(Value::Null);
        let kind = cmd.get("type").and_then(Value::as_str).unwrap_or_default();
        match kind {
            "prompt" => {
                if has("event_stream") {
                    let out = out.clone();
                    tokio::spawn(async move {
                        // Back to back, for 3 s: the client always has
                        // another event waiting.
                        let end = std::time::Instant::now() + Duration::from_secs(3);
                        let batch = "{\"type\":\"message_update\",\"delta\":\".\"}\n".repeat(256);
                        while std::time::Instant::now() < end {
                            out.raw(batch.as_bytes()).await;
                        }
                    });
                }
                if has("oversized") {
                    let mut big = vec![b'"'; 5 * 1024 * 1024];
                    big.push(b'\n');
                    out.raw(&big).await;
                    continue;
                }
                if has("no_prompt_response") {
                    continue;
                }
                if has("exit_unanswered") {
                    std::process::exit(0);
                }
                if has("refuse_prompt") {
                    out.line(&json!({ "id": id, "type": "response", "command": "prompt", "success": false,
                        "error": "Refused." }))
                        .await;
                    continue;
                }
                prompts += 1;
                match conf("FAKE_PI_FIRST_PROMPT")
                    .ok()
                    .filter(|_| prompts == 1)
                    .as_deref()
                {
                    Some("refused") => {
                        out.line(&json!({ "id": id, "type": "response", "command": "prompt",
                            "success": false, "error": "Refused." }))
                            .await;
                        continue;
                    }
                    Some("handled") => {
                        out.line(&response(
                            &id,
                            "prompt",
                            json!({ "disposition": "handled" }),
                        ))
                        .await;
                        continue;
                    }
                    _ => {}
                }
                if has("settle_without_response") {
                    run_events(&out, "hello", true).await;
                    continue;
                }
                if has("respond_on_abort") {
                    held_prompt = Some(id);
                    continue;
                }
                if running {
                    out.line(&json!({ "id": id, "type": "response", "command": "prompt", "success": false,
                        "error": "Agent is already processing." }))
                        .await;
                    continue;
                }
                if has("queued") {
                    if has("big_dialog") {
                        let did = "b".repeat(128 * 1024);
                        out.line(&json!({ "type": "extension_ui_request", "id": did, "method": "confirm", "title": "t" }))
                            .await;
                    }
                    out.line(&response(&id, "prompt", json!({ "disposition": "queued" })))
                        .await;
                    if has("big_dialog") {
                        tokio::time::sleep(Duration::from_millis(3000)).await;
                    }
                    continue;
                }
                if let Ok(path) = conf("FAKE_PI_SCRIPT") {
                    out.line(&response(
                        &id,
                        "prompt",
                        json!({ "disposition": "started" }),
                    ))
                    .await;
                    let message = cmd
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    running = scripted(&out, &path, &message).await;
                    continue;
                }
                let text = if has("u2028_crlf") {
                    "a\u{2028}b"
                } else {
                    "hello"
                };
                if has("settled_before_response") {
                    run_events(&out, text, true).await;
                    out.line(&response(
                        &id,
                        "prompt",
                        json!({ "disposition": "started" }),
                    ))
                    .await;
                    continue;
                }
                out.line(&response(
                    &id,
                    "prompt",
                    json!({ "disposition": "started" }),
                ))
                .await;
                if has("queue_update") {
                    out.line(&json!({ "type": "agent_start" })).await;
                    out.line(
                        &json!({ "type": "queue_update", "steering": ["more"], "followUp": [] }),
                    )
                    .await;
                    running = true;
                    continue;
                }
                if has("exit_on_prompt") {
                    out.line(&json!({ "type": "agent_start" })).await;
                    std::process::exit(0);
                }
                if has("hold") {
                    out.line(&json!({ "type": "agent_start" })).await;
                    running = true;
                    if has("big_dialog") {
                        let id = "b".repeat(128 * 1024);
                        out.line(&json!({ "type": "extension_ui_request", "id": id, "method": "confirm", "title": "t" }))
                            .await;
                        // The run ends by itself while stdin is still
                        // unread, so its settlement is waiting when the
                        // client's `abort` finally goes through.
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        out.line(&json!({ "type": "agent_end", "messages": [] }))
                            .await;
                        out.line(&json!({ "type": "agent_settled", "aborted": false }))
                            .await;
                        running = false;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    continue;
                }
                run_events(&out, text, true).await;
            }
            "abort" => {
                if has("ignore_abort") {
                    continue;
                }
                if let Some(p) = held_prompt.take() {
                    let d = conf("FAKE_PI_DISPOSITION").unwrap_or_else(|_| "started".into());
                    out.line(&response(&p, "prompt", json!({ "disposition": d })))
                        .await;
                    running = d == "started";
                }
                if has("slow_abort") {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                if running {
                    running = false;
                    out.line(&json!({ "type": "agent_end", "messages": [] }))
                        .await;
                    out.line(&json!({ "type": "agent_settled", "aborted": true }))
                        .await;
                }
                // Gate 0b V5: the response comes after `agent_settled`.
                if !has("no_abort_response") {
                    out.line(&response(&id, "abort", json!({}))).await;
                }
            }
            "get_state" if has("reverse") => {
                held_state = Some(id);
            }
            "get_state" if has("no_state_response") => {}
            "get_state" if has("state_then_garbage") => {
                let m = json!({ "provider": provider, "id": model });
                let mut b = serde_json::to_vec(&response(&id, "get_state", json!({ "model": m })))
                    .expect("json");
                b.extend_from_slice(b"\nnot json\n");
                out.raw(&b).await;
            }
            "get_state" => {
                let m = match &provider {
                    Some(p) => json!({ "provider": p, "id": model }),
                    None => json!({ "id": model }),
                };
                out.line(&response(&id, "get_state", json!({ "model": m })))
                    .await;
                if let Ok(ms) = conf("FAKE_PI_STALL_PROMPT_MS") {
                    log("stalling");
                    tokio::time::sleep(Duration::from_millis(ms.parse().unwrap_or(0))).await;
                }
            }
            "get_available_models" | "get_session_stats" => {
                out.line(&response(&id, kind, json!({ "for": kind }))).await;
                if let Some(held) = held_state.take() {
                    out.line(&response(&held, "get_state", json!({ "for": "get_state" })))
                        .await;
                }
            }
            "extension_ui_response" => {}
            other => {
                out.line(
                    &json!({ "id": id, "type": "response", "command": other, "success": false,
                    "error": "unknown command" }),
                )
                .await;
            }
        }
    }
    log("eof");
    if has("late_write")
        && let Some(a) = &agent_dir
    {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let ok = std::fs::write(std::path::Path::new(a).join("late"), "late").is_ok();
        log(if ok { "late ok" } else { "late failed" });
    }
    if ignore_term {
        // Keep running until killed.
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }
}
