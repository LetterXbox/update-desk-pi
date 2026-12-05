//! A host's root wrapper install bundle (DESIGN 14.4 *Installed once*,
//! *As built (Part E)*; PLAN Task 27 Part E), with `serve --pi-updates`
//! only: the release wrapper, the release account helper (PLAN Task 28
//! Part B2b), the sudoers line, the request key file and the one install
//! command, shown on the host's install page and offered for download.
//! The desk never installs them.
//!
//! - **The key** is made only by the page's *Create install bundle* form,
//!   a `POST` that passes the CSRF guard and, with a password turned on,
//!   needs it entered within the last 10 minutes (review P194-C3). `GET`
//!   and `HEAD` only retrieve: the page, without a key, shows the form,
//!   and the script download needs the key to exist. The key is shown
//!   only here: on this page and in the script download, never in another
//!   page, an API answer, a log line or anything the assistant reads. With
//!   a password, the page and the script also need it entered recently
//!   (**designer's call**, as key changes do). Without a password the
//!   desk is for viewing (owner decision 52): the page shows neither the
//!   key nor the form, and the script download and every `POST` here are
//!   refused, class `password_required`.
//! - **The accounts** come from the host's capability record (its
//!   dedicated account and enrolled per-user accounts), so a host is
//!   enrolled (or re-checked) before it has a bundle. A record made under
//!   other host settings than the host card's now (another login,
//!   destination or per-user account) gives no bundle, and no key is made
//!   (review P194-C2, the checker's convention).
//! - **The wrapper** is the release wrapper the desk read at start
//!   ([`ud_adapters::wrapper_release`]); without one, or with one it
//!   refused, there is no bundle and no key is made. It is the desk's
//!   trusted release (review P194-C1), and the page says whether the
//!   host's record holds it.
//! - **The two accounts** (PLAN Task 28b Part 1): on an SSH host whose
//!   login names its identity file, the bundle carries Pi's account
//!   (the dedicated account's name with `-pi`) and the login's public
//!   key, so the script creates Pi's account and seals the control
//!   account with that key alone. Otherwise it carries neither, the page
//!   says why, and Pi's account is not put in place: a local host
//!   (decision 51's account is a later part), or a login on ssh's default
//!   identity, whose key the desk cannot name.
//! - **The trust assumption** (PLAN Task 28b Part 2 Batch 1.2, P290 §1):
//!   the page states it, as the host's row does.
//! - **The account helper** is the release helper the desk read at start
//!   ([`ud_adapters::xfer_release`]), installed beside the wrapper; the
//!   desk's trusted helper release. Without one, or with one it refused,
//!   there is no bundle and no key is made either (**designer's call**: one
//!   script, both files, so a host is never set up for root items with a
//!   helper missing that its user-level items need).

use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use ud_core::hosts::HostSpec;
use ud_root_proto::bundle::{self, Bundle};
use ud_root_proto::{HOST_ID_PATH, KEY_PATH, WRAPPER_PATH};

use crate::body::SafePath;
use crate::errors::WebError;
use crate::view::{BundleView, InstallView, chrome, fmt_time, install_page, placeholder};
use crate::{AppState, OwnerSession, RecentAuth};

const TITLE: &str = "Root wrapper install bundle";

/// What the bundle is made from, or why there is none.
struct Parts {
    dedicated: String,
    per_user: Vec<String>,
    wrapper: ud_adapters::wrapper_release::ReleaseWrapper,
    /// The release account helper (PLAN Task 28 Part B2b).
    helper: ud_adapters::xfer_release::ReleaseHelper,
    /// The capability record's observed wrapper.
    recorded: Option<ud_core::enrolment::WrapperInstall>,
    /// Whether the record trusts it (review P194-C1).
    trusted: bool,
    /// Pi's account and the desk's key (PLAN Task 28b Part 1), or why the
    /// bundle does not separate the accounts.
    seal: Result<(String, ud_root_proto::accounts::PublicKey), String>,
}

/// The parts of `host`'s bundle, or the problem the page shows. Makes no
/// key.
fn parts(
    state: &AppState,
    snap: &ud_store::InstallSnapshot,
) -> Result<Result<Parts, String>, WebError> {
    let host = &snap.host;
    const CHANGED: &str = "This host's settings (its login, address or per-user accounts) \
                           changed since its capability record was made, so the record may name \
                           other accounts or another machine. Re-check the host on the \
                           Monitoring page (enrol it again if its address or login changed), \
                           then come back: no bundle or key is made until then.";
    if snap.enrolment_unreadable {
        return Ok(Err(crate::view::unreadable(host, state.pi_updates()).into()));
    }
    if snap.enrolment_withdrawn {
        return Ok(Err(CHANGED.into()));
    }
    let Some(stored) = snap.enrolment.clone() else {
        return Ok(Err(
            "This host has no capability record yet. Enrol it (or re-check it) on the Monitoring \
             page first: the bundle names the accounts its record holds."
                .into(),
        ));
    };
    // Review P194-C2: the record must be the host card's as it is now, as
    // the checker requires (review P134-C4), or the bundle would name the
    // accounts of an earlier login, destination or per-user account.
    let settings = ud_core::enrolment::settings_sha256(host);
    if stored.settings_sha256.as_deref() != Some(settings.as_str()) {
        return Ok(Err(CHANGED.into()));
    }
    let wrapper = match &state.0.root_wrapper {
        None => {
            return Ok(Err(
                "No release wrapper is configured: place the release build of ud-root beside the \
                 update-desk program, or start the desk with --root-wrapper FILE."
                    .into(),
            ));
        }
        Some(Err(e)) => return Ok(Err(format!("The release wrapper was refused: {e}"))),
        Some(Ok(w)) => w.clone(),
    };
    let helper = match &state.0.account_helper {
        None => {
            return Ok(Err(
                "No release account helper is configured: place the release build of ud-xfer \
                 beside the update-desk program, or start the desk with --account-helper FILE."
                    .into(),
            ));
        }
        Some(Err(e)) => {
            return Ok(Err(format!("The release account helper was refused: {e}")));
        }
        Some(Ok(h)) => h.clone(),
    };
    let e = stored.enrolment;
    let Some(dedicated) = e.accounts.iter().find(|a| a.dedicated) else {
        return Ok(Err("The host's record names no dedicated account.".into()));
    };
    let seal = match ud_root_proto::accounts::pi_account_for(&dedicated.name) {
        None => Err(format!(
            "{} is too long a name for Pi's account ({}-pi).",
            dedicated.name, dedicated.name
        )),
        Some(pi) if host.accounts.iter().any(|a| a.user == pi) => Err(format!(
            "{pi}, Pi's account, is also listed as a per-user account."
        )),
        Some(pi) => seal_key(state, host, &dedicated.login_key_id)
            .map(|k| (pi, k))
            .map_err(|why| {
                let mut w = why;
                if let Some(c) = w.get_mut(0..1) {
                    c.make_ascii_uppercase();
                }
                format!("{w}.")
            }),
    };
    Ok(Ok(Parts {
        seal,
        dedicated: dedicated.name.clone(),
        per_user: e
            .accounts
            .iter()
            .filter(|a| !a.dedicated)
            .map(|a| a.name.clone())
            .collect(),
        wrapper,
        helper,
        trusted: e.capability.wrapper_trusted,
        recorded: e.capability.wrapper,
    }))
}

/// The key a sealing bundle may carry (PLAN Task 28b; reviews P260-C1 and
/// P261-C1), or why there is none:
/// - the login's public key, the one its private key file states
///   ([`ud_adapters::capability::login_public_key`]);
/// - the key the host's capability record was made with: the record's
///   login key id is the one the probe logged in with, so a key replaced
///   after that is refused until the host is re-checked with it;
/// - proved held: OpenSSH's `ssh-keygen`, beside the desk's checked
///   `ssh`, signs a fresh challenge with the private key, and the
///   signature verifies against the public key alone
///   ([`ud_adapters::capability::prove_possession`]), in a private
///   directory beside the desk's `known_hosts`.
///
/// It runs whenever the page or the script is made, so a key changed
/// since is caught before the owner runs anything.
fn seal_key(
    state: &AppState,
    host: &HostSpec,
    recorded_key_id: &str,
) -> Result<ud_root_proto::accounts::PublicKey, String> {
    let key = ud_adapters::capability::login_public_key(host)?;
    let now = ud_adapters::capability::login_key_id(host).map_err(|e| e.to_string())?;
    if now != recorded_key_id {
        return Err(
            "the login's key changed since the host's capability record was made: re-check the \
             host with the new key first, so the desk knows the host accepts it"
                .into(),
        );
    }
    let ssh = state
        .0
        .enroll
        .as_ref()
        .ok_or_else(|| "SSH is not available on this installation".to_owned())?;
    let keygen = ssh.program().with_file_name("ssh-keygen");
    let scratch = ssh
        .known_hosts()
        .parent()
        .ok_or_else(|| "the desk's known_hosts has no directory".to_owned())?;
    let ud_core::hosts::Transport::Ssh {
        identity: Some(identity),
        ..
    } = &host.transport
    else {
        return Err("the host's login names no identity file".into());
    };
    ud_adapters::capability::prove_possession(&keygen, identity, &key, scratch)?;
    Ok(key)
}

/// The host card, if the catalog has it.
fn host_spec(state: &AppState, host_id: &str) -> Result<Option<HostSpec>, WebError> {
    Ok(state
        .0
        .store
        .current_catalog()?
        .and_then(|(_, c)| c.host(host_id).cloned()))
}

/// What the page says about the desk's trusted releases (review P194-C1;
/// PLAN Task 28 Part B2b): that one replaced another, or that it is kept
/// without a release file.
fn trust_note(state: &AppState) -> Result<Option<String>, WebError> {
    let notes: Vec<String> = [wrapper_note(state)?, helper_note(state)?]
        .into_iter()
        .flatten()
        .collect();
    Ok((!notes.is_empty()).then(|| notes.join(" ")))
}

/// The account helper's note (PLAN Task 28 Part B2b).
fn helper_note(state: &AppState) -> Result<Option<String>, WebError> {
    let Some(t) = state.0.store.trusted_xfer()? else {
        return Ok(None);
    };
    let offered = matches!(&state.0.account_helper, Some(Ok(_)));
    Ok(match (&t.previous, offered) {
        (Some(p), _) => Some(format!(
            "The desk's trusted account helper release changed on {}: SHA-256 {} replaced {}. \
             User-level items on hosts that have the earlier one do not start until the install \
             command is run again.",
            fmt_time(t.trusted_at),
            t.release.sha256,
            p.sha256
        )),
        (None, false) => Some(format!(
            "The desk still trusts the account helper with SHA-256 {}, read at an earlier start: \
             hosts that have it keep their user-level items.",
            t.release.sha256
        )),
        (None, true) => None,
    })
}

/// The wrapper's note (review P194-C1).
fn wrapper_note(state: &AppState) -> Result<Option<String>, WebError> {
    let Some(t) = state.0.store.trusted_wrapper()? else {
        return Ok(None);
    };
    let offered = matches!(&state.0.root_wrapper, Some(Ok(_)));
    Ok(match (&t.previous, offered) {
        (Some(p), _) => Some(format!(
            "The desk's trusted wrapper release changed on {}: SHA-256 {} replaced {}. Hosts \
             that have the earlier one are monitor only for root-needing items until the \
             install command is run again and the host is re-checked.",
            fmt_time(t.trusted_at),
            t.release.sha256,
            p.sha256
        )),
        (None, false) => Some(format!(
            "The desk still trusts the release wrapper with SHA-256 {}, read at an earlier \
             start: hosts that have it keep their root actions.",
            t.release.sha256
        )),
        (None, true) => None,
    })
}

type Secret = zeroize::Zeroizing<String>;

/// The host's script, with its existing key and the bundle's generation:
/// the digest of the host's destination token, the slot the key was read
/// from and the script itself (reviews P416, P417), which the page's
/// download link names: a link names one script. Makes no key.
fn script_of(
    state: &AppState,
    snap: &ud_store::InstallSnapshot,
    p: &Parts,
) -> Result<Option<(Secret, Secret, String)>, String> {
    let Some(slot) = &snap.key_slot else {
        return Ok(None);
    };
    let key = state
        .install_key_at(&snap.host.id, slot)
        .map_err(|e| format!("The host's request key is not available: {e}"))?;
    let b = Bundle {
        host_id: &snap.host.id,
        dedicated: &p.dedicated,
        per_user: &p.per_user,
        wrapper_sha256: p.wrapper.sha256(),
        xfer_sha256: p.helper.sha256(),
        request_key: &key,
        seal: p
            .seal
            .as_ref()
            .ok()
            .map(|(pi, k)| bundle::Seal { pi, key: k }),
    };
    let script = b
        .script()
        .map(zeroize::Zeroizing::new)
        .map_err(|e| format!("No bundle can be made for this host: {e}"))?;
    let mut named = format!("bundle2\n{}\n{}\n", snap.token, slot.slot.as_str()).into_bytes();
    named.extend_from_slice(script.as_bytes());
    let generation = ud_store::sha256_hex(&named);
    zeroize::Zeroize::zeroize(&mut named);
    Ok(Some((key, script, generation)))
}

fn status_text(p: &Parts) -> String {
    let wrapper = wrapper_status(p);
    match &p.seal {
        Ok((pi, _)) => format!(
            "{wrapper} The script also creates {pi}, Pi's account for commands on system items, \
             and seals {}: its home becomes root's, holding only the desk's login key and its \
             own directory for the read helper, and its shell /bin/sh. Its previous home is \
             moved aside, not deleted. Stage the read helper again afterwards.",
            p.dedicated
        ),
        Err(why) => format!(
            "{wrapper} This bundle does not create Pi's account apart from {}: {why}",
            p.dedicated
        ),
    }
}

fn wrapper_status(p: &Parts) -> String {
    match &p.recorded {
        None => "The host's capability record holds no wrapper yet. After the command \
                 succeeds, re-check the host on the Monitoring page."
            .into(),
        Some(w) if p.trusted && w.sha256 == p.wrapper.sha256() => format!(
            "Installed: the host's record holds wrapper {}, the desk's trusted release, with the \
             offered release's SHA-256.",
            w.version
        ),
        Some(w) => format!(
            "The host's record holds wrapper {} with SHA-256 {}, which is not the desk's current \
             release, so its root-needing items are monitor only: run the command again with \
             these files, then re-check the host.",
            w.version, w.sha256
        ),
    }
}

fn view(host_id: &str, p: Parts, key: &str, script: Secret, generation: String) -> BundleView {
    let mut files: Vec<(String, String, String)> = vec![(
        WRAPPER_PATH.into(),
        "root, 0755".into(),
        format!("the release wrapper (SHA-256 {})", p.wrapper.sha256()),
    )];
    files.push((
        bundle::XFER_PATH.into(),
        "root, 0755".into(),
        format!("the release account helper (SHA-256 {})", p.helper.sha256()),
    ));
    files.push((
        bundle::SUDOERS_PATH.into(),
        "root, 0440".into(),
        bundle::sudoers_line(&p.dedicated),
    ));
    files.push((KEY_PATH.into(), "root, 0600".into(), key.to_owned()));
    files.push((HOST_ID_PATH.into(), "root, 0600".into(), host_id.to_owned()));
    for f in [bundle::NPM_USER_CONFIG, bundle::NPM_GLOBAL_CONFIG] {
        files.push((f.into(), "root, 0600".into(), String::new()));
    }
    files.push((
        bundle::DOCKER_CONFIG.into(),
        "root, 0600".into(),
        bundle::DOCKER_CONFIG_BYTES.into(),
    ));
    for (d, m) in bundle::DIRS {
        files.push((format!("{d}/"), format!("root, {m}"), String::new()));
    }
    let mut accounts = vec![p.dedicated.clone()];
    if let Ok((pi, k)) = &p.seal {
        accounts.push(format!("{pi} (Pi's account; the script creates it)"));
        let mut users = p.per_user.clone();
        users.sort();
        let file = ud_root_proto::accounts::Accounts {
            control: p.dedicated.clone(),
            pi: pi.clone(),
            users,
        };
        files.push((
            ud_root_proto::accounts::ACCOUNTS_PATH.into(),
            "root, 0600".into(),
            file.render(),
        ));
        files.push((
            format!("~{}/.ssh/authorized_keys", p.dedicated),
            "root, 0644".into(),
            k.authorized_keys(),
        ));
        files.push((
            format!("~{}/.cache/update-desk/", p.dedicated),
            format!("{}, 0700", p.dedicated),
            "the read helper's place".into(),
        ));
        files.push((
            format!("~{pi}/.ssh/authorized_keys"),
            format!("{pi}, 0600"),
            k.authorized_keys(),
        ));
    }
    accounts.extend(p.per_user.iter().cloned());
    BundleView {
        wrapper_sha256: p.wrapper.sha256().to_owned(),
        xfer_sha256: p.helper.sha256().to_owned(),
        script_name: bundle::script_name(host_id),
        command: bundle::install_command(host_id),
        status: status_text(&p),
        files,
        accounts: accounts.join(", "),
        executables: bundle::EXECUTABLES.to_vec(),
        script,
        generation,
    }
}

fn page_chrome(state: &AppState, s: &OwnerSession) -> Result<crate::view::Chrome, WebError> {
    chrome(
        state,
        &s.csrf_token,
        "monitoring",
        state
            .0
            .check_running
            .load(std::sync::atomic::Ordering::SeqCst),
        state.0.clock.now_utc(),
    )
}

/// `GET /hosts/{id}/install` (and `HEAD`): the host's install page. It
/// shows the bundle when the host has a key, and otherwise the form that
/// makes one; it never makes one itself (review P194-C3).
pub(crate) async fn page(
    State(state): State<AppState>,
    s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> Result<Response, WebError> {
    let c = page_chrome(&state, &s)?;
    if !state.pi_updates() {
        return Ok(Html(placeholder(
            c,
            TITLE,
            "Root wrapper bundles need serve --pi-updates.",
        )?)
        .into_response());
    }
    state.0.store.run_read_hook("settings");
    state.0.store.run_read_hook("bundle");
    let Some(snap) = state.0.store.install_snapshot(&id)? else {
        return Ok(Html(placeholder(c, TITLE, "No such host.")?).into_response());
    };
    let mut v = InstallView {
        user_files_on_network: snap.user_files_on_network,
        host_id: id.clone(),
        destination: snap.token.clone(),
        problem: None,
        reauth: false,
        create: false,
        bundle: None,
        trust_note: trust_note(&state)?,
    };
    match parts(&state, &snap)? {
        Err(problem) => v.problem = Some(problem),
        // Owner decision 52: without a password the key is never shown
        // or made.
        Ok(_) if state.view_only()? => v.problem = Some(crate::auth::VIEW_ONLY.to_owned()),
        Ok(_) if !crate::auth::recently_authenticated(&state, &s)? => v.reauth = true,
        Ok(p) => match script_of(&state, &snap, &p) {
            Err(problem) => v.problem = Some(problem),
            Ok(None) => v.create = true,
            Ok(Some((key, script, generation))) => {
                v.bundle = Some(view(&id, p, &key, script, generation));
            }
        },
    }
    Ok(Html(install_page(c, &v)?).into_response())
}

/// `POST /hosts/{id}/install`: makes the host's bundle, that is, its
/// request key, if it has none (review P194-C3). The CSRF guard has passed
/// (an `Origin` of this desk, `Sec-Fetch-Site` and the form's token), and
/// with a password it was entered recently. A host with no bundle (no
/// record, settings changed since it, no usable release wrapper) gets no
/// key. Answers by showing the install page again.
pub(crate) async fn create(
    State(state): State<AppState>,
    RecentAuth(s): RecentAuth,
    SafePath(id): SafePath<String>,
    body: axum::body::Bytes,
) -> Result<Response, WebError> {
    let page_of = |problem: &str| -> Result<Response, WebError> {
        let c = page_chrome(&state, &s)?;
        Ok((
            axum::http::StatusCode::CONFLICT,
            Html(placeholder(c, TITLE, problem)?),
        )
            .into_response())
    };
    if !state.pi_updates() {
        return page_of("Root wrapper bundles need serve --pi-updates.");
    }
    let Some(snap) = state.0.store.install_snapshot(&id)? else {
        return page_of("No such host.");
    };
    let shown = field(&body, "destination").unwrap_or_default();
    if snap.token != shown {
        return page_of(MOVED);
    }
    if let Err(problem) = parts(&state, &snap)? {
        return page_of(&problem);
    }
    match state.ensure_request_key_shown(&id, shown) {
        Ok(_) => {}
        Err(crate::request_keys::RequestKeyError::Moved) => return page_of(MOVED),
        Err(e) => return page_of(&format!("The host's request key could not be made: {e}")),
    }
    Ok(Redirect::to(&format!("/hosts/{id}/install")).into_response())
}

/// Whether a form body sets `name` to `on` (a checked checkbox).
fn checked(body: &[u8], name: &str) -> bool {
    field(body, name) == Some("on")
}

/// A form body's `name` field, as sent.
fn field<'a>(body: &'a [u8], name: &str) -> Option<&'a str> {
    std::str::from_utf8(body).ok().and_then(|s| {
        s.split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    })
}

/// The install script's link names the bundle its page showed (review
/// P416): `bundle` is its generation.
#[derive(serde::Deserialize)]
pub(crate) struct BundleQuery {
    bundle: Option<String>,
}

/// Review P416: a script link from a page that showed another bundle.
const REPLACED: &str = "This host's install bundle changed after the page was shown; nothing \
                        was downloaded. Open the install page again.";

/// Review P410 Major 2: an install page's forms name the destination they
/// were shown for, and one shown for another destination writes nothing.
const MOVED: &str =
    "This host's destination changed after the page was shown. Open the page again.";

/// `POST /hosts/{id}/user-storage` (PLAN Task 28 review P234, owner
/// decision 50): the owner's host setting *user files are on network
/// storage*, the form's `network` checkbox. Only the owner sets it: the
/// owner's session, the CSRF guard (an `Origin` of this desk,
/// `Sec-Fetch-Site` and the form's token) and, with a password turned on,
/// the password entered recently (**designer's call**, as the install
/// bundle's key: the setting lowers what the desk requires). It changes no
/// click already made; each click snapshot keeps the value it read.
pub(crate) async fn set_user_storage(
    State(state): State<AppState>,
    RecentAuth(s): RecentAuth,
    SafePath(id): SafePath<String>,
    body: axum::body::Bytes,
) -> Result<Response, WebError> {
    let page_of = |problem: &str| -> Result<Response, WebError> {
        let c = page_chrome(&state, &s)?;
        Ok((
            axum::http::StatusCode::CONFLICT,
            Html(placeholder(c, TITLE, problem)?),
        )
            .into_response())
    };
    if !state.pi_updates() {
        return page_of("Host settings for updates need serve --pi-updates.");
    }
    if host_spec(&state, &id)?.is_none() {
        return page_of("No such host.");
    }
    let on = checked(&body, "network");
    let shown = field(&body, "destination").unwrap_or_default();
    if !state
        .0
        .store
        .set_user_files_on_network_shown(&id, shown, on, state.0.clock.now_utc())?
    {
        return page_of(MOVED);
    }
    Ok(Redirect::to(&format!("/hosts/{id}/install")).into_response())
}

fn attachment(name: &str, content_type: &'static str, body: Vec<u8>) -> Response {
    let mut r = body.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    r
}

fn not_found(m: &'static str) -> Response {
    (axum::http::StatusCode::NOT_FOUND, m).into_response()
}

/// `GET /hosts/{id}/install/ud-root`: the release wrapper. It holds no
/// secret.
pub(crate) async fn wrapper_file(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(not_found("No bundle here"));
    }
    let Some(snap) = state.0.store.install_snapshot(&id)? else {
        return Ok(not_found("No bundle here"));
    };
    match parts(&state, &snap)? {
        Ok(p) => Ok(attachment(
            bundle::WRAPPER_NAME,
            "application/octet-stream",
            p.wrapper.bytes().to_vec(),
        )),
        Err(_) => Ok(not_found("No bundle for this host")),
    }
}

/// `GET /hosts/{id}/install/ud-xfer`: the release account helper (PLAN
/// Task 28 Part B2b). It holds no secret.
pub(crate) async fn helper_file(
    State(state): State<AppState>,
    _s: OwnerSession,
    SafePath(id): SafePath<String>,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(not_found("No bundle here"));
    }
    let Some(snap) = state.0.store.install_snapshot(&id)? else {
        return Ok(not_found("No bundle here"));
    };
    match parts(&state, &snap)? {
        Ok(p) => Ok(attachment(
            bundle::XFER_NAME,
            "application/octet-stream",
            p.helper.bytes().to_vec(),
        )),
        Err(_) => Ok(not_found("No bundle for this host")),
    }
}

/// `GET /hosts/{id}/install/script`: the host's install script, which
/// holds its request key; with a password, entered recently. The key must
/// exist: this never makes one (review P194-C3).
pub(crate) async fn script_file(
    State(state): State<AppState>,
    RecentAuth(s): RecentAuth,
    SafePath(id): SafePath<String>,
    axum::extract::Query(q): axum::extract::Query<BundleQuery>,
) -> Result<Response, WebError> {
    if !state.pi_updates() {
        return Ok(not_found("No bundle here"));
    }
    let Some(snap) = state.0.store.install_snapshot(&id)? else {
        return Ok(not_found("No bundle here"));
    };
    let Ok(p) = parts(&state, &snap)? else {
        return Ok(not_found("No bundle for this host"));
    };
    match script_of(&state, &snap, &p) {
        Ok(Some((_, _, generation))) if q.bundle.as_deref() != Some(generation.as_str()) => {
            let c = page_chrome(&state, &s)?;
            Ok((
                axum::http::StatusCode::CONFLICT,
                Html(placeholder(c, TITLE, REPLACED)?),
            )
                .into_response())
        }
        Ok(Some((_, script, _))) => Ok(attachment(
            &bundle::script_name(&id),
            "text/x-shellscript; charset=utf-8",
            script.as_bytes().to_vec(),
        )),
        Ok(None) => Ok(not_found(
            "No bundle for this host yet: create it on the host's install page",
        )),
        Err(_) => Ok(not_found("No bundle for this host")),
    }
}
