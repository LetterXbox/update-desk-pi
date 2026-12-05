//! Owner authentication (DESIGN 9.1, 14.13): the three modes (no
//! password, the default; an Argon2id password turned on in Settings with
//! the one-time setup code; a trusted proxy), session cookies, login
//! throttling and recent-auth. Without a password the desk is for viewing
//! only (owner decision 52): [`view_only_gate`] refuses every change but a
//! short list, and nothing counts as recent authentication.

use std::fmt::Write as _;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::Json;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

use crate::body::{SecretForm, SecretJson};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ud_store::{OpenSession, Session};

use crate::errors::WebError;
use crate::view;
use crate::{AppState, csrf};

pub const SESSION_IDLE_HOURS: i64 = 12;
pub const RECENT_AUTH_MINUTES: i64 = 10;
pub const MIN_PASSWORD_CHARS: usize = 12;
/// Consecutive failures before login is throttled.
pub const FREE_LOGIN_FAILURES: u32 = 5;
pub const MAX_LOCKOUT_SECS: i64 = 15 * 60;
/// Automatic sessions without a password (DESIGN 14.13; designer's call):
/// at most this many new ones a minute …
pub const NEW_SESSIONS_PER_MINUTE: u32 = 30;
/// … and none while this many sessions are live.
pub const MAX_LIVE_SESSIONS: usize = 1000;
/// How long the one-time setup code lasts (owner decision 62).
pub const SETUP_CODE_MINUTES: i64 = 30;
/// The setup code's random bytes (**designer's call**: 128 bits, as 32
/// hex characters, since every wrong code counts in the login throttle).
const SETUP_CODE_BYTES: usize = 16;
/// The refusal class of a change refused without a password (owner
/// decision 52).
pub const PASSWORD_REQUIRED: &str = "password_required";
/// What a change refused without a password says (owner decision 52).
pub const VIEW_ONLY: &str = "This desk has no password, so it is for viewing only. To run \
updates or change settings, turn on a password in Settings with the one-time setup code from \
the desk's startup output, or sign in through a trusted proxy (--auth proxy).";
const TOO_MANY_NEW: &str = "Too many new sessions. Try again in a minute.";
const TOO_MANY_OPEN: &str =
    "Too many sessions. Unused sessions expire after 12 hours of inactivity.";

pub(crate) fn random_hex(bytes: usize) -> Result<String, WebError> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| WebError::Internal(e.to_string()))?;
    let mut s = String::with_capacity(bytes * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    Ok(s)
}

pub(crate) fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How the owner signs in (DESIGN 14.13). There is no stored flag: a
/// trusted proxy configured at start is *proxy*; otherwise a stored
/// password hash is *password*, and its absence *no password*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Open,
    Password,
    Proxy,
}

pub(crate) fn mode(state: &AppState) -> Result<Mode, WebError> {
    if state.0.proxy.is_some() {
        Ok(Mode::Proxy)
    } else if state.0.store.owner_exists()? {
        Ok(Mode::Password)
    } else {
        Ok(Mode::Open)
    }
}

fn cookie_name(secure: bool) -> &'static str {
    if secure {
        "__Host-ud_session"
    } else {
        "ud_session"
    }
}

fn session_cookie(state: &AppState, value: &str) -> HeaderValue {
    let secure = state.0.config.secure_cookies;
    let mut c = format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Strict",
        cookie_name(secure)
    );
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).expect("cookie is ASCII")
}

fn clear_cookie(state: &AppState) -> HeaderValue {
    let secure = state.0.config.secure_cookies;
    let mut c = format!(
        "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        cookie_name(secure)
    );
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).expect("cookie is ASCII")
}

/// Starts a session after the password was checked against
/// `verified_hash`, and returns its cookie; `None` if the stored password
/// is no longer that one.
fn start_password_session(
    state: &AppState,
    verified_hash: &str,
) -> Result<Option<HeaderValue>, WebError> {
    let id = random_hex(32)?;
    let csrf_token = random_hex(32)?;
    let now = state.0.clock.now_utc();
    let made = state.0.store.create_password_session(
        &sha256_hex(&id),
        &csrf_token,
        now,
        now - Duration::hours(SESSION_IDLE_HOURS),
        verified_hash,
    )?;
    Ok(made.then(|| session_cookie(state, &id)))
}

/// Starts a session for a request a trusted proxy authenticated (DESIGN
/// 9.5), sweeping idle ones first, and returns its cookie. Its stored
/// `auth_at` is the epoch; proxy mode itself counts as recent
/// authentication (DESIGN 14.7).
pub(crate) fn start_proxy_session(state: &AppState) -> Result<HeaderValue, WebError> {
    let id = random_hex(32)?;
    let csrf_token = random_hex(32)?;
    let now = state.0.clock.now_utc();
    state.0.store.create_proxy_session(
        &sha256_hex(&id),
        &csrf_token,
        now,
        now - Duration::hours(SESSION_IDLE_HOURS),
    )?;
    Ok(session_cookie(state, &id))
}

/// Starts a session for a browser in no-password mode (DESIGN 14.13),
/// sweeping idle ones first; with the cookie when one was made.
fn start_open_session(state: &AppState) -> Result<(OpenSession, Option<HeaderValue>), WebError> {
    let id = random_hex(32)?;
    let csrf_token = random_hex(32)?;
    let now = state.0.clock.now_utc();
    let made = state.0.store.create_open_session(
        &sha256_hex(&id),
        &csrf_token,
        now,
        now - Duration::hours(SESSION_IDLE_HOURS),
        MAX_LIVE_SESSIONS,
    )?;
    let cookie = (made == OpenSession::Created).then(|| session_cookie(state, &id));
    Ok((made, cookie))
}

/// How many automatic sessions were issued in the current minute.
#[derive(Debug, Default)]
pub struct Issuance {
    window: Option<DateTime<Utc>>,
    issued: u32,
}

impl Issuance {
    /// Takes one of the minute's `NEW_SESSIONS_PER_MINUTE`.
    fn admit(&mut self, now: DateTime<Utc>) -> bool {
        if self
            .window
            .is_none_or(|w| now - w >= Duration::minutes(1) || now < w)
        {
            self.window = Some(now);
            self.issued = 0;
        }
        if self.issued >= NEW_SESSIONS_PER_MINUTE {
            return false;
        }
        self.issued += 1;
        true
    }
}

/// A request another site made that is not a top-level navigation, as the
/// browser's Fetch Metadata says: a top-level navigation is exactly one
/// `Sec-Fetch-Mode: navigate` with exactly one `Sec-Fetch-Dest: document`.
/// Frames, embeds and objects navigate too, but a hidden one on another
/// site must not use up the session allowance (review P129-C1). Requests
/// without Fetch Metadata (older browsers, tools) are not counted as
/// another site's.
fn cross_site_subresource(headers: &HeaderMap) -> bool {
    let one = |name: &'static str| {
        crate::proxy::single(headers, &header::HeaderName::from_static(name))
            .map(HeaderValue::as_bytes)
    };
    if headers.get("sec-fetch-site").is_none() {
        return false;
    }
    // A repeated or unknown value counts as another site's.
    let other_site = !matches!(one("sec-fetch-site"), Some(b"same-origin" | b"none"));
    let top_level =
        one("sec-fetch-mode") == Some(b"navigate") && one("sec-fetch-dest") == Some(b"document");
    other_site && !top_level
}

/// Makes `req` carry the session `cookie` (a `Set-Cookie` value) in place
/// of any cookie it had, so the request already uses a session made for it.
pub(crate) fn use_session_cookie(req: &mut Request, cookie: &HeaderValue) {
    let pair = cookie
        .to_str()
        .ok()
        .and_then(|c| c.split(';').next())
        .and_then(|kv| HeaderValue::from_str(kv).ok());
    if let Some(pair) = pair {
        req.headers_mut().remove(header::COOKIE);
        req.headers_mut().insert(header::COOKIE, pair);
    }
}

/// No-password mode (DESIGN 14.13): a page request without a live session
/// gets one, its cookie set in the same response. Only `GET` and `HEAD`
/// make sessions, never for the fixed assets, and never for another
/// site's request that is not a top-level navigation; a change without a
/// session is refused as before (DESIGN 9.3). Issuance is bounded
/// (`NEW_SESSIONS_PER_MINUTE`, beyond which the request is answered 429;
/// `MAX_LIVE_SESSIONS`, beyond which it is answered 503), and no session
/// is evicted. Does nothing in proxy or password mode; signing in with a
/// password is not bounded.
pub(crate) async fn open_gate(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if state.0.proxy.is_some()
        || !matches!(*req.method(), Method::GET | Method::HEAD)
        || crate::proxy::FIXED_ASSETS.contains(&path)
        || path == "/favicon.ico"
        || session_from_headers(&state, req.headers()).is_some()
    {
        return next.run(req).await;
    }
    // A plain read first: a password-mode request takes no write lock.
    // `create_open_session` checks again in its transaction.
    match state.0.store.owner_exists() {
        Ok(false) => {}
        Ok(true) => return next.run(req).await,
        Err(e) => return WebError::from(e).into_response(),
    }
    if cross_site_subresource(req.headers()) {
        return crate::errors::rejected();
    }
    state
        .0
        .panel
        .gates
        .pass(crate::Gates::OPEN_SESSION_BEFORE_CREATE)
        .await;
    let admitted = state
        .0
        .issuance
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .admit(state.0.clock.now_utc());
    if !admitted {
        return (StatusCode::TOO_MANY_REQUESTS, TOO_MANY_NEW).into_response();
    }
    let cookie = match start_open_session(&state) {
        Ok((_, Some(c))) => c,
        Ok((OpenSession::Full, None)) => {
            return (StatusCode::SERVICE_UNAVAILABLE, TOO_MANY_OPEN).into_response();
        }
        Ok(_) => return next.run(req).await,
        Err(e) => return e.into_response(),
    };
    use_session_cookie(&mut req, &cookie);
    let mut res = next.run(req).await;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res
}

/// The live session named by the request's cookie, if any. A session idle
/// for more than 12 hours is deleted.
pub(crate) fn session_from_headers(
    state: &AppState,
    headers: &HeaderMap,
) -> Option<(String, Session)> {
    let name = cookie_name(state.0.config.secure_cookies);
    let id = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name && !v.is_empty()).then(|| v.to_owned())
        })?;
    let id_hash = sha256_hex(&id);
    let session = state.0.store.session(&id_hash).ok()??;
    let now = state.0.clock.now_utc();
    if now - session.last_seen > Duration::hours(SESSION_IDLE_HOURS) {
        let _ = state.0.store.delete_session(&id_hash);
        return None;
    }
    Some((id_hash, session))
}

/// An authenticated owner. Pages redirect to login (or, without a
/// password, to the start page, which makes a session); API routes answer
/// 401.
pub struct OwnerSession {
    pub id_hash: String,
    pub csrf_token: String,
    pub auth_at: DateTime<Utc>,
}

pub struct AuthRejection {
    api: bool,
    owner_exists: bool,
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        if self.api {
            (StatusCode::UNAUTHORIZED, "Sign in required").into_response()
        } else if self.owner_exists {
            Redirect::to("/login").into_response()
        } else {
            Redirect::to("/").into_response()
        }
    }
}

impl FromRequestParts<AppState> for OwnerSession {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match session_from_headers(state, &parts.headers) {
            Some((id_hash, s)) => {
                let _ = state
                    .0
                    .store
                    .touch_session(&id_hash, state.0.clock.now_utc());
                Ok(OwnerSession {
                    id_hash,
                    csrf_token: s.csrf_token,
                    auth_at: s.auth_at,
                })
            }
            None => Err(AuthRejection {
                api: csrf::json_route(parts.uri.path()),
                owner_exists: state.0.store.owner_exists().unwrap_or(true),
            }),
        }
    }
}

/// An owner who entered the password within the last 10 minutes
/// (DESIGN 9.1). Used by approval, key changes, custom-command trust and
/// host-key enrollment. Behind a trusted proxy the session itself counts
/// (DESIGN 14.7); without a password nothing does (owner decision 52),
/// and the refusal is [`view_only`].
pub struct RecentAuth(pub OwnerSession);

/// Whether `s` counts as recently authenticated: with a password, it was
/// entered within the last 10 minutes; behind a trusted proxy, the session
/// counts (DESIGN 14.7); without a password, never (owner decision 52, so
/// that what needs it, the host request key included, stays hidden).
pub(crate) fn recently_authenticated(state: &AppState, s: &OwnerSession) -> Result<bool, WebError> {
    Ok(match mode(state)? {
        Mode::Proxy => true,
        Mode::Open => false,
        Mode::Password => {
            state.0.clock.now_utc() - s.auth_at <= Duration::minutes(RECENT_AUTH_MINUTES)
        }
    })
}

/// The refusal of a change without a password (owner decision 52): 403,
/// class [`PASSWORD_REQUIRED`], saying how to turn a password on.
pub(crate) fn view_only() -> Response {
    crate::proxy::refused(StatusCode::FORBIDDEN, VIEW_ONLY, PASSWORD_REQUIRED)
}

/// The changes a session without a password may still make (owner
/// decision 52): signing in and out, setting the first password (which
/// needs the setup code), checks that only read, and stopping. `*` is one
/// path segment. Every other mutating route is refused, so a new route
/// starts out refused.
const OPEN_ALLOWED: [&str; 15] = [
    "/login",
    "/logout",
    "/api/auth/password",
    "/api/checks/run",
    "/api/records/*/recheck",
    "/api/holds/*/check",
    "/api/hosts/*/identity",
    "/api/hosts/*/capability",
    "/api/settings/assistant/check",
    "/api/batches/*/stop",
    "/batches/*/items/*/stop",
    "/batches/*/stop",
    "/api/assistant/stop",
    "/api/assistant/end",
    "/api/discovery/sessions/*/end",
];

/// Whether `path` is one of [`OPEN_ALLOWED`].
pub(crate) fn open_allowed(path: &str) -> bool {
    OPEN_ALLOWED.iter().any(|pattern| {
        let mut want = pattern.split('/');
        let mut got = path.split('/');
        loop {
            match (want.next(), got.next()) {
                (None, None) => return true,
                (Some("*"), Some(seg)) if !seg.is_empty() => {}
                (Some(w), Some(seg)) if w == seg => {}
                _ => return false,
            }
        }
    })
}

/// Owner decision 52: without a password, and without `--auth proxy`, the
/// desk is for viewing. A mutating request whose route is not in
/// [`OPEN_ALLOWED`] is refused with [`view_only`]. It runs inside the CSRF
/// guard, so a forged request is still refused by that guard first, under
/// its own class.
pub(crate) async fn view_only_gate(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        || (*req.method() == Method::POST && open_allowed(req.uri().path()))
    {
        return next.run(req).await;
    }
    match mode(&state) {
        Ok(Mode::Open) => view_only(),
        Ok(_) => next.run(req).await,
        Err(e) => e.into_response(),
    }
}

impl FromRequestParts<AppState> for RecentAuth {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let s = OwnerSession::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        if mode(state).map_err(IntoResponse::into_response)? == Mode::Open {
            return Err(view_only());
        }
        if !recently_authenticated(state, &s).map_err(IntoResponse::into_response)? {
            return Err((
                StatusCode::FORBIDDEN,
                "Enter your password again to continue",
            )
                .into_response());
        }
        Ok(RecentAuth(s))
    }
}

/// Login throttling, shared by login, re-authentication and turning a
/// password on.
///
/// Only one password verification (or new-password hash) runs at a time: an
/// attempt reserves the slot under the lock before any Argon2 work, and
/// concurrent attempts are refused (429). After five consecutive failures,
/// further attempts wait 1, 2, 4 … seconds (at most 15 minutes), measured
/// from when the failing verification finished.
#[derive(Debug, Default)]
pub struct Throttle {
    failures: u32,
    locked_until: Option<DateTime<Utc>>,
    in_flight: bool,
}

pub(crate) enum Admission {
    Locked(i64),
    Busy,
}

impl Throttle {
    fn locked(&self, now: DateTime<Utc>) -> Option<i64> {
        self.locked_until
            .filter(|t| *t > now)
            .map(|t| (t - now).num_seconds().max(1))
    }

    fn fail(&mut self, now: DateTime<Utc>) {
        self.failures += 1;
        if self.failures >= FREE_LOGIN_FAILURES {
            let exp = (self.failures - FREE_LOGIN_FAILURES).min(20);
            let secs = (1i64 << exp).min(MAX_LOCKOUT_SECS);
            self.locked_until = Some(now + Duration::seconds(secs));
        }
    }
}

/// The reserved verification slot. It is moved into the blocking job that
/// does the Argon2 work, so it lives until that work ends even if the
/// request is cancelled, and the job records the outcome itself. Dropping
/// it without `finish` (a panic or an error before the work) releases the
/// slot without counting a failure.
pub(crate) struct Attempt {
    state: AppState,
    finished: bool,
}

impl Attempt {
    pub(crate) fn admit(state: &AppState) -> Result<Attempt, Admission> {
        let now = state.0.clock.now_utc();
        let mut t = state.0.throttle.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(secs) = t.locked(now) {
            return Err(Admission::Locked(secs));
        }
        if t.in_flight {
            return Err(Admission::Busy);
        }
        t.in_flight = true;
        Ok(Attempt {
            state: state.clone(),
            finished: false,
        })
    }

    /// Records the outcome at the time verification finished.
    pub(crate) fn finish(mut self, ok: bool) {
        let now = self.state.0.clock.now_utc();
        let mut t = self
            .state
            .0
            .throttle
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        t.in_flight = false;
        if ok {
            t.failures = 0;
            t.locked_until = None;
        } else {
            t.fail(now);
        }
        self.finished = true;
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            let mut t = self
                .state
                .0
                .throttle
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            t.in_flight = false;
        }
    }
}

fn refused(a: Admission) -> String {
    match a {
        Admission::Locked(secs) => format!("Too many attempts. Try again in {secs} s."),
        Admission::Busy => "Another attempt is in progress. Try again in a moment.".to_owned(),
    }
}

/// Argon2id with the crate's recommended parameters and a random salt.
fn hash_password(password: &str) -> Result<String, WebError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h: PasswordHash| h.to_string())
        .map_err(|e| WebError::Internal(e.to_string()))
}

fn verify_password(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

// --- handlers ---------------------------------------------------------------

pub(crate) async fn login_page(State(state): State<AppState>) -> Result<Response, WebError> {
    if !state.0.store.owner_exists()? {
        return Ok(Redirect::to("/").into_response());
    }
    Ok(axum::response::Html(view::login_page(None)?).into_response())
}

#[derive(Deserialize)]
pub(crate) struct LoginBody {
    password: String,
}

pub(crate) async fn login_submit(
    State(state): State<AppState>,
    SecretForm(body): SecretForm<LoginBody>,
) -> Result<Response, WebError> {
    let Some(stored) = state.0.store.owner_password_hash()? else {
        return Ok(Redirect::to("/").into_response());
    };
    let attempt = match Attempt::admit(&state) {
        Ok(a) => a,
        Err(a) => {
            return Ok((
                StatusCode::TOO_MANY_REQUESTS,
                axum::response::Html(view::login_page(Some(&refused(a)))?),
            )
                .into_response());
        }
    };
    let password = body.password;
    let verified = stored.clone();
    let ok = tokio::task::spawn_blocking(move || {
        let ok = verify_password(&password, &stored);
        attempt.finish(ok);
        ok
    })
    .await
    .map_err(|e| WebError::Internal(e.to_string()))?;
    state
        .0
        .panel
        .gates
        .pass(crate::Gates::PASSWORD_CHECKED)
        .await;
    // Checked against the password stored now: one turned off, or
    // replaced, while this was verified does not sign anyone in.
    let cookie = if ok {
        start_password_session(&state, &verified)?
    } else {
        None
    };
    let Some(cookie) = cookie else {
        tracing::warn!("failed login");
        return Ok((
            StatusCode::UNAUTHORIZED,
            axum::response::Html(view::login_page(Some("Wrong password."))?),
        )
            .into_response());
    };
    let mut res = Redirect::to("/").into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(res)
}

pub(crate) async fn logout(
    State(state): State<AppState>,
    session: OwnerSession,
) -> Result<Response, WebError> {
    state.0.store.delete_session(&session.id_hash)?;
    let to = match mode(&state)? {
        Mode::Password => "/login",
        Mode::Open | Mode::Proxy => "/",
    };
    let mut res = Redirect::to(to).into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, clear_cookie(&state));
    Ok(res)
}

#[derive(Deserialize)]
pub(crate) struct ReauthBody {
    /// Not needed without a password, or behind a trusted proxy.
    #[serde(default)]
    password: String,
}

fn ok_json() -> Response {
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// Re-enter the password to refresh recent-auth; shares the login throttle.
/// Behind a trusted proxy the session already counts, so this succeeds
/// without one (DESIGN 14.7). Without a password the view-only gate
/// refuses it before it gets here (owner decision 52).
pub(crate) async fn reauth(
    State(state): State<AppState>,
    session: OwnerSession,
    SecretJson(body): SecretJson<ReauthBody>,
) -> Result<Response, WebError> {
    if state.0.proxy.is_some() {
        return Ok(ok_json());
    }
    let Some(stored) = state.0.store.owner_password_hash()? else {
        return Ok(view_only());
    };
    let attempt = match Attempt::admit(&state) {
        Ok(a) => a,
        Err(a) => return Ok((StatusCode::TOO_MANY_REQUESTS, refused(a)).into_response()),
    };
    let password = body.password;
    let verified = stored.clone();
    let ok = tokio::task::spawn_blocking(move || {
        let ok = verify_password(&password, &stored);
        attempt.finish(ok);
        ok
    })
    .await
    .map_err(|e| WebError::Internal(e.to_string()))?;
    state
        .0
        .panel
        .gates
        .pass(crate::Gates::PASSWORD_CHECKED)
        .await;
    let now = state.0.clock.now_utc();
    // Only for the password stored now (as for login).
    if !ok
        || !state
            .0
            .store
            .mark_session_auth_verified(&session.id_hash, now, &verified)?
    {
        return Ok((StatusCode::UNAUTHORIZED, "Wrong password").into_response());
    }
    Ok(ok_json())
}

fn conflict(why: &'static str) -> Response {
    (StatusCode::CONFLICT, why).into_response()
}

#[derive(Deserialize)]
pub(crate) struct PasswordBody {
    /// The one-time setup code from the desk's startup output (owner
    /// decision 62).
    #[serde(default)]
    setup_code: String,
    password: String,
    confirm: String,
}

const CODE_REFUSED: &str = "The setup code is wrong, used or expired. It is in the desk's \
startup output, lasts 30 minutes and works once; restart the desk for a new one.";

/// Makes the one-time setup code (owner decision 62) when the desk has no
/// password and no proxy signs the owner in, and stores its hash for 30
/// minutes, replacing any earlier code. Returns the code, which the
/// caller prints in the startup output and nowhere else; `None` in the
/// other modes.
pub(crate) fn issue_setup_code(state: &AppState) -> Result<Option<String>, WebError> {
    if mode(state)? != Mode::Open {
        return Ok(None);
    }
    let code = random_hex(SETUP_CODE_BYTES)?;
    let expires = state.0.clock.now_utc() + Duration::minutes(SETUP_CODE_MINUTES);
    Ok(state
        .0
        .store
        .issue_setup_code(&sha256_hex(&code), expires)?
        .then_some(code))
}

/// Settings, *Require a password* (DESIGN 14.13; owner decisions 52 and
/// 62): needs the one-time setup code from the desk's startup output, so a
/// web request alone never sets the first password. The password is
/// entered twice and takes effect at once. A wrong code counts as a failed
/// attempt in the login throttle. Every session ends, this one included;
/// the browser that turned it on continues in a new session, just
/// authenticated, whose cookie this response sets (an ID or token planted
/// before the password is never carried over).
pub(crate) async fn set_password(
    State(state): State<AppState>,
    _session: OwnerSession,
    SecretJson(body): SecretJson<PasswordBody>,
) -> Result<Response, WebError> {
    match mode(&state)? {
        Mode::Proxy => return Ok(conflict("In proxy mode your proxy signs you in.")),
        Mode::Password => return Ok(conflict("A password is already set.")),
        Mode::Open => {}
    }
    if body.password.chars().count() < MIN_PASSWORD_CHARS {
        return Ok((
            StatusCode::BAD_REQUEST,
            format!("Choose a password of at least {MIN_PASSWORD_CHARS} characters."),
        )
            .into_response());
    }
    if body.password != body.confirm {
        return Ok((StatusCode::BAD_REQUEST, "The passwords do not match.").into_response());
    }
    let attempt = match Attempt::admit(&state) {
        Ok(a) => a,
        Err(a) => return Ok((StatusCode::TOO_MANY_REQUESTS, refused(a)).into_response()),
    };
    let code_hash = sha256_hex(body.setup_code.trim());
    let now = state.0.clock.now_utc();
    if !state.0.store.setup_code_current(&code_hash, now)? {
        attempt.finish(false);
        tracing::warn!("wrong setup code");
        return Ok((StatusCode::FORBIDDEN, CODE_REFUSED).into_response());
    }
    let password = body.password;
    let hashed = tokio::task::spawn_blocking(move || {
        let h = hash_password(&password);
        // Choosing a password never counts towards the login lockout.
        attempt.finish(true);
        h
    })
    .await
    .map_err(|e| WebError::Internal(e.to_string()))??;
    state
        .0
        .panel
        .gates
        .pass(crate::Gates::ENABLE_BEFORE_STORE)
        .await;
    let id = random_hex(32)?;
    let csrf_token = random_hex(32)?;
    let now = state.0.clock.now_utc();
    match state.0.store.enable_password_with_setup_code(
        &code_hash,
        &hashed,
        &sha256_hex(&id),
        &csrf_token,
        now,
    )? {
        ud_store::FirstPassword::Enabled => {}
        ud_store::FirstPassword::PasswordSet => {
            return Ok(conflict("A password was set meanwhile."));
        }
        ud_store::FirstPassword::CodeRefused => {
            return Ok((StatusCode::FORBIDDEN, CODE_REFUSED).into_response());
        }
    }
    tracing::info!("owner password turned on");
    let mut res = ok_json();
    res.headers_mut()
        .insert(header::SET_COOKIE, session_cookie(&state, &id));
    Ok(res)
}

/// Settings, *Turn off the password*: needs recent authentication, that is
/// the password (DESIGN 14.13). Sessions continue.
pub(crate) async fn remove_password(
    State(state): State<AppState>,
    _auth: RecentAuth,
) -> Result<Response, WebError> {
    match mode(&state)? {
        Mode::Proxy => return Ok(conflict("In proxy mode your proxy signs you in.")),
        Mode::Open => return Ok(conflict("This desk has no password.")),
        Mode::Password => {}
    }
    if !state.0.store.disable_password()? {
        return Ok(conflict("This desk has no password."));
    }
    tracing::info!("owner password turned off");
    Ok(ok_json())
}
