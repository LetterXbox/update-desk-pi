//! The billable connection test (DESIGN 6.7; PLAN Task 18). One launch in
//! connection-test mode, one prompt, one provider request: the launch has
//! no tools, and retries, compaction and cache warming are off (7.3).
//!
//! The 60 s deadline starts when the prompt is sent, after startup; startup
//! has its own deadlines and is never wrapped in a timeout (Task 17). At
//! the deadline the run is aborted, up to 15 s is allowed for it to settle,
//! and the child is shut down. A prompt whose response never came is
//! `uncertain`: the request may have been billed.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;
use ud_core::clock::Clock;
use ud_core::redact::Redactor;
use ud_secrets::ApiKey;
use ud_store::{ConfigRevision, Store};

use crate::launch::{LaunchMode, LaunchPaths};
use crate::providers::Catalog;
use crate::rpc::RpcOptions;
use crate::session::{Session, SessionError, SessionEvent, SessionState};
use crate::startup::{LaunchRequest, StartupError, StartupOptions, launch, preflight};

/// The test's only message.
pub const PROMPT: &str = "Reply with the single word OK.";

/// The longest message shown, in characters, after redaction.
pub const MESSAGE_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy)]
pub struct ConnTestOptions {
    /// From the prompt being sent to the run settling.
    pub deadline: Duration,
    /// After `abort`, for the run to settle before the child is shut down.
    pub abort_wait: Duration,
}

impl Default for ConnTestOptions {
    fn default() -> ConnTestOptions {
        ConnTestOptions {
            deadline: Duration::from_secs(60),
            abort_wait: Duration::from_secs(15),
        }
    }
}

/// Why a test was not started; nothing was launched or sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("Confirm that this request may be billed")]
    NotAcknowledged,
    #[error("Settings changed in another tab; reload")]
    Stale { current: i64 },
    #[error("Nothing is configured yet")]
    NotConfigured,
    #[error("No API key is configured")]
    NoKey,
    #[error("Key not set for this destination")]
    KeyNotSetForDestination,
    #[error("{0}")]
    NotValidated(String),
    #[error("The settings cannot be read")]
    Store,
}

/// Checks a test request before anything runs (DESIGN 6.7, 6.4): the owner
/// acknowledged the cost, `expected_rev` is the current revision, and that
/// revision has a key bound to its destination and a validated provider.
/// Returns the one revision the test runs with.
pub fn admit(
    acknowledge_billable: bool,
    expected_rev: i64,
    store: &Store,
    catalog: &Catalog,
) -> Result<ConfigRevision, Refusal> {
    if !acknowledge_billable {
        return Err(Refusal::NotAcknowledged);
    }
    let cur = store.current_config().map_err(|_| Refusal::Store)?;
    let now = cur.as_ref().map_or(0, |c| c.rev);
    if now != expected_rev {
        return Err(Refusal::Stale { current: now });
    }
    let rev = cur.ok_or(Refusal::NotConfigured)?;
    let cred = rev.credential_ref().ok_or(Refusal::NoKey)?;
    if !cred.bound_here {
        return Err(Refusal::KeyNotSetForDestination);
    }
    match preflight(catalog, &rev.provider_id) {
        Ok(_) => Ok(rev),
        Err(StartupError::NotValidated(why)) => Err(Refusal::NotValidated(why)),
        Err(e) => Err(Refusal::NotValidated(e.to_string())),
    }
}

/// One test. Owned, so it can run in its own task: a test is never
/// cancelled by the request that started it going away.
pub struct ConnTestRequest {
    pub rev: ConfigRevision,
    pub catalog: &'static Catalog,
    pub paths: LaunchPaths,
    pub key: ApiKey,
    pub store: Arc<Store>,
    pub clock: Arc<dyn Clock>,
    pub redactor: Arc<Redactor>,
    pub rpc: RpcOptions,
    pub startup: StartupOptions,
    pub options: ConnTestOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub total: u64,
}

/// The result (DESIGN 6.8): `class` on failure; `current` is whether the
/// test's revision was still current when it finished (6.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<&'static str>,
    pub message: String,
    pub at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_version: Option<String>,
    pub rev: i64,
    pub current: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// How a test ended, before it is described.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Success { usage: Usage },
    Failed { class: &'static str, text: String },
}

impl Ended {
    fn failed(class: &'static str, text: impl Into<String>) -> Ended {
        Ended::Failed {
            class,
            text: text.into(),
        }
    }
}

const NOT_ACKNOWLEDGED: &str =
    "The test message was not acknowledged in time; the request may have been billed";

const UNCERTAIN: &str =
    "Pi stopped after the test message was sent; the request may have been billed";

/// Runs one test with an admitted revision.
pub async fn run(req: ConnTestRequest) -> TestResult {
    run_held(req, None).await
}

/// [`run`], with the deadline held until the session is in `state` and
/// then already passed: for tests of the order in which the deadline and
/// what the session reports are seen (review P55-C1).
#[doc(hidden)]
pub async fn run_with_deadline_at(req: ConnTestRequest, state: SessionState) -> TestResult {
    run_held(req, Some(state)).await
}

async fn run_held(req: ConnTestRequest, hold: Option<SessionState>) -> TestResult {
    let mut rpc = req.rpc.clone();
    rpc.stop_timeout = req.options.abort_wait;
    let launched = launch(LaunchRequest {
        mode: LaunchMode::ConnTest,
        rev: &req.rev,
        catalog: req.catalog,
        paths: &req.paths,
        key: &req.key,
        tools: None,
        update: None,
        redactor: req.redactor.clone(),
        rpc,
        startup: req.startup,
    })
    .await;
    let (ended, version) = match launched {
        Err(e) => (not_started(&e), None),
        Ok(l) => {
            let version = l.started.version.clone();
            (
                drive(Session::start_launch(l), &req.options, hold).await,
                Some(version),
            )
        }
    };
    let at = req.clock.now_utc();
    let current = req
        .store
        .current_config()
        .ok()
        .flatten()
        .is_some_and(|c| c.rev == req.rev.rev);
    let (ok, class, message, usage) = match ended {
        Ended::Success { usage } => (
            true,
            None,
            format!(
                "Provider responded at {} UTC through Pi {} (model {}, {} tokens, configuration rev {}).",
                at.format("%H:%M:%S"),
                version.as_deref().unwrap_or("?"),
                req.rev.model,
                usage.total,
                req.rev.rev
            ),
            Some(usage),
        ),
        Ended::Failed { class, text } => (false, Some(class), text, None),
    };
    TestResult {
        ok,
        class,
        message: scrub(&req.redactor, &message),
        at,
        pi_version: version,
        rev: req.rev.rev,
        current,
        usage,
    }
}

/// A test that could not run because Pi was not found when Update Desk
/// started (DESIGN 6.7): nothing was launched or sent.
pub fn pi_not_found(rev: &ConfigRevision, store: &Store, clock: &dyn Clock) -> TestResult {
    TestResult {
        ok: false,
        class: Some("pi_missing"),
        message: "Pi was not found when Update Desk started; nothing was sent".into(),
        at: clock.now_utc(),
        pi_version: None,
        rev: rev.rev,
        current: store
            .current_config()
            .ok()
            .flatten()
            .is_some_and(|c| c.rev == rev.rev),
        usage: None,
    }
}

/// A launch that did not start: nothing was sent.
fn not_started(e: &StartupError) -> Ended {
    match e {
        StartupError::PiMissing => Ended::failed("pi_missing", "Pi was not found"),
        StartupError::PiVersionUnsupported => Ended::failed(
            "pi_unsupported_version",
            "This Pi version has not been validated with Update Desk",
        ),
        e => Ended::failed(
            "pi_start_failed",
            format!("Pi did not start ({}); nothing was sent", e.class()),
        ),
    }
}

/// Sends the prompt and waits for the run, then ends the session; the
/// launch is torn down when this returns.
async fn drive(
    (session, mut events): (Session, tokio::sync::mpsc::UnboundedReceiver<SessionEvent>),
    o: &ConnTestOptions,
    hold: Option<SessionState>,
) -> Ended {
    let deadline = Instant::now() + o.deadline;
    let ended = match session.send(PROMPT.into()).await {
        // A fresh session is idle; were it not, nothing was sent.
        Err(SessionError::Busy) => {
            Ended::failed("pi_start_failed", "Pi was busy; nothing was sent")
        }
        // Not sent, or cut off while being written.
        Err(SessionError::Stopped) => match stopped(&mut events).await {
            Some("prompt_write_interrupted") => Ended::failed("uncertain", UNCERTAIN),
            c => Ended::failed(
                "pi_start_failed",
                format!(
                    "Pi stopped before the test message was sent ({})",
                    c.unwrap_or("pi_exited")
                ),
            ),
        },
        Ok(run) => {
            // Held: the deadline is ready the first time it is looked at,
            // which a timer, rounded up to its next tick, is not.
            let passed = match hold {
                Some(state) => {
                    let reached = session.watch().wait_for(|s| *s == state).await.is_ok();
                    // A state passed through unseen would test nothing
                    // (review P56-C2).
                    assert!(reached, "the session did not reach {state:?}");
                    true
                }
                None => false,
            };
            let mut last: Option<Value> = None;
            // Once the session has stopped by itself, what it reports is
            // read as if the deadline had not come. Its shutdown is over by
            // then: the `Stopped` event follows with nothing to wait for,
            // and the channel then closes (review P56-C1).
            let mut ended_itself = false;
            loop {
                // The deadline first, so a child that keeps sending events
                // cannot hold it off (review P42-C4).
                tokio::select! {
                    biased;
                    () = async {
                        if !passed {
                            tokio::time::sleep_until(deadline).await;
                        }
                    }, if !ended_itself => {
                        // The session stopped without this test stopping it:
                        // its reason, not the deadline, is the outcome
                        // (review P55-C1).
                        if session.state() == SessionState::Stopped {
                            ended_itself = true;
                            continue;
                        }
                        // Pi's answer to the prompt, as of the deadline.
                        let answered = session.answered(run);
                        // `abort`, then up to `abort_wait` to settle; past
                        // that the session shuts the child down itself.
                        session.stop().await;
                        break if answered {
                            Ended::failed("timeout", format!("No reply within {}; the test was stopped", span(o.deadline)))
                        } else {
                            Ended::failed("uncertain", NOT_ACKNOWLEDGED)
                        };
                    }
                    e = events.recv() => match e {
                        Some(SessionEvent::Run { event, .. }) => {
                            if is_assistant_end(&event) {
                                last = event.get("message").cloned();
                            }
                        }
                        Some(SessionEvent::Settled { aborted: false, .. }) => {
                            // The session passes on a run it heard about
                            // before the prompt's response, also when that
                            // response never comes (review P53-C2).
                            if !session.answered(run) {
                                break Ended::failed("uncertain", NOT_ACKNOWLEDGED);
                            }
                            break judge(last.as_ref());
                        }
                        // Only this test aborts, and only past the deadline.
                        Some(SessionEvent::Settled { aborted: true, .. }) => {
                            break Ended::failed("uncertain", UNCERTAIN);
                        }
                        Some(SessionEvent::NotStarted { .. }) => {
                            break Ended::failed("pi_start_failed", "Pi did not accept the test message; nothing was sent");
                        }
                        Some(SessionEvent::Stopped(r)) if r.class == "prompt_response_timeout" => {
                            break Ended::failed("uncertain", NOT_ACKNOWLEDGED);
                        }
                        Some(SessionEvent::Stopped(_)) | None => break Ended::failed("uncertain", UNCERTAIN),
                        Some(SessionEvent::DialogCancelled { .. }) => {}
                    },
                }
            }
        }
    };
    session.end().await;
    ended
}

/// `60 s`, or `400 ms` for a deadline shorter than a whole second.
fn span(d: Duration) -> String {
    if d.subsec_millis() == 0 {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// The class the session stopped with, once it has.
async fn stopped(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
) -> Option<&'static str> {
    while let Some(e) = events.recv().await {
        if let SessionEvent::Stopped(r) = e {
            return Some(r.class);
        }
    }
    None
}

fn is_assistant_end(e: &Value) -> bool {
    e.get("type").and_then(Value::as_str) == Some("message_end")
        && e.pointer("/message/role").and_then(Value::as_str) == Some("assistant")
}

/// The run settled: success only for a final assistant message with a
/// non-error stop reason and some text (DESIGN 6.7).
fn judge(m: Option<&Value>) -> Ended {
    let Some(m) = m else {
        return Ended::failed("provider_error", "Pi reported no reply from the provider");
    };
    match m.get("stopReason").and_then(Value::as_str) {
        Some("error") => {
            let text = m
                .get("errorMessage")
                .and_then(Value::as_str)
                .unwrap_or("The provider returned an error");
            let (class, text) = classify(text);
            return Ended::Failed { class, text };
        }
        Some("aborted") => return Ended::failed("uncertain", UNCERTAIN),
        _ => {}
    }
    let text: String = m
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect();
    if text.trim().is_empty() {
        return Ended::failed("provider_error", "The provider's reply had no text");
    }
    let n = |k: &str| {
        m.pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Ended::Success {
        usage: Usage {
            input: n("input"),
            output: n("output"),
            total: n("totalTokens"),
        },
    }
}

/// Classifies Pi 1.7.0's `errorMessage` (DESIGN 6.7). Observed forms, with
/// the loopback provider: `<status>: <body>` (Chat Completions) and
/// `<provider> API error (<status>): <body>` (Responses), where the body
/// is the provider's error object as JSON; `Connection error.`, followed
/// by `: ` and the cause, when the address cannot be reached. Returns the
/// class and the text to show: the status and the body's own message where
/// there is one.
pub fn classify(error: &str) -> (&'static str, String) {
    let (status, body) = split_status(error);
    let detail: Option<Value> = body.and_then(|b| serde_json::from_str(b).ok());
    let field = |k: &str| {
        detail.as_ref().and_then(|d| {
            d.get(k)
                .or_else(|| d.pointer(&format!("/error/{k}")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    };
    let code = field("code").unwrap_or_default();
    let class = match (status, code.as_str()) {
        (_, "insufficient_quota") => "quota_exhausted",
        (_, "context_length_exceeded") => "context_full",
        (Some(401 | 403), _) => "auth_rejected",
        (Some(404), _) | (_, "model_not_found") => "model_not_found",
        (Some(429), _) => "rate_limited",
        (Some(_), _) => "provider_error",
        (None, _)
            if error.trim() == "Connection error." || error.starts_with("Connection error.: ") =>
        {
            "network_unreachable"
        }
        (None, _) => "provider_error",
    };
    let text = match (status, field("message")) {
        (Some(s), Some(m)) => format!("HTTP {s}: {m}"),
        _ => error.to_owned(),
    };
    (class, text)
}

/// `(status, body)` from either observed form.
fn split_status(e: &str) -> (Option<u16>, Option<&str>) {
    let num = |s: &str| (s.len() == 3).then(|| s.parse::<u16>().ok()).flatten();
    if let Some((head, body)) = e.split_once(": ")
        && let Some(s) = num(head)
    {
        return (Some(s), Some(body));
    }
    if let Some(i) = e.find("API error (")
        && let Some(rest) = e.get(i + "API error (".len()..)
        && let Some((head, tail)) = rest.split_once(')')
        && let Some(s) = num(head)
    {
        return (Some(s), tail.strip_prefix(": "));
    }
    (None, None)
}

/// A message as shown (DESIGN 6.7): redacted first, then URLs reduced to
/// `scheme://host`, then cut to [`MESSAGE_LIMIT`] characters, so a cut
/// can never leave part of a key that redaction would have caught (review
/// P46).
pub fn scrub(redactor: &Redactor, text: &str) -> String {
    let r = reduce_urls(&redactor.redact(text));
    if r.chars().count() <= MESSAGE_LIMIT {
        return r;
    }
    let mut s: String = r.chars().take(MESSAGE_LIMIT - 1).collect();
    s.push('…');
    s
}

/// Every `http://` or `https://` URL, in any case (review P53-C3),
/// reduced to its scheme and host; the user information, path, query and
/// fragment are dropped.
fn reduce_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        // ASCII lower-casing keeps every byte offset.
        let lower = rest.to_ascii_lowercase();
        let next = ["http://", "https://"]
            .iter()
            .filter_map(|p| lower.find(p).map(|i| (i, p.len())))
            .min_by_key(|(i, _)| *i);
        let Some((i, n)) = next else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..i]);
        let scheme = &rest[i..i + n];
        let after = &rest[i + n..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .unwrap_or(after.len());
        let authority = after[..end].split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or("");
        out.push_str(scheme);
        out.push_str(host);
        rest = &after[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_observed_forms() {
        let cases = [
            (
                r#"401: {"message":"Incorrect API key provided: x.","type":"invalid_request_error","code":"invalid_api_key"}"#,
                "auth_rejected",
                "HTTP 401: Incorrect API key provided: x.",
            ),
            (
                r#"udtest API error (404): {"message":"The model `m` does not exist.","type":"invalid_request_error","code":"model_not_found"}"#,
                "model_not_found",
                "HTTP 404: The model `m` does not exist.",
            ),
            (
                r#"429: {"message":"Rate limit reached","type":"rate_limit_error","code":null}"#,
                "rate_limited",
                "HTTP 429: Rate limit reached",
            ),
            (
                r#"openai API error (429): {"message":"You exceeded your current quota.","type":"rate_limit_error","code":"insufficient_quota"}"#,
                "quota_exhausted",
                "HTTP 429: You exceeded your current quota.",
            ),
            (
                r#"400: {"message":"Too long.","type":"invalid_request_error","code":"context_length_exceeded"}"#,
                "context_full",
                "HTTP 400: Too long.",
            ),
            (
                r#"500: {"message":"Internal","type":"server_error","code":null}"#,
                "provider_error",
                "HTTP 500: Internal",
            ),
            ("403: forbidden", "auth_rejected", "403: forbidden"),
            (
                "Connection error.",
                "network_unreachable",
                "Connection error.",
            ),
            (
                "Connection error.: connect ECONNREFUSED 127.0.0.1:43513",
                "network_unreachable",
                "Connection error.: connect ECONNREFUSED 127.0.0.1:43513",
            ),
            ("Something else", "provider_error", "Something else"),
        ];
        for (input, class, text) in cases {
            assert_eq!(classify(input), (class, text.to_owned()), "{input}");
        }
    }

    #[test]
    fn urls_reduced_to_scheme_and_host() {
        assert_eq!(
            reduce_urls("see https://user:pw@api.example.com:8443/v1/x?k=1#f and http://h/p."),
            "see https://api.example.com:8443 and http://h"
        );
        assert_eq!(reduce_urls("no url"), "no url");
        assert_eq!(
            reduce_urls("HTTPS://api.example/private?request_id=1 HtTp://h/x"),
            "HTTPS://api.example HtTp://h"
        );
    }
}
