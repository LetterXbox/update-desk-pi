//! Each host's root wrapper request key (DESIGN 14.4 §2; PLAN Task 27
//! Part B).
//!
//! The key is kept like the provider key (DESIGN 6.5): in the desk's
//! secret store, in a slot of its own, named by the `host_request_keys`
//! table. It joins the redactor before it is stored, and at every start
//! with the other saved keys (`Store::credential_slots_in_use` names its
//! slot). It is not part of the host's settings or their hash, and nothing
//! shows or logs it; the host's install bundle (`routes::install`, PLAN
//! Task 27 Part E) is the one place it is shown.
//!
//! **When it is made** (**designer's call**): lazily, with `--pi-updates`
//! only, when the owner creates the host's install bundle (Part E: the
//! install page's `POST`, CSRF-checked and, with a password, recently
//! authenticated; review P194-C3), not at enrolment and never by a `GET`
//! or `HEAD`: a host without root-needing items never gets one, and
//! enrolment without the switch stays as it was.

use ud_root_proto::RequestMac;
use ud_secrets::ops::SlotRef;
use ud_secrets::{SlotId, StoreError};

use crate::AppState;
use crate::secrets::KeyStoreError;

/// Why a request key cannot be made or used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestKeyError {
    #[error("root requests need `serve --pi-updates`")]
    Disabled,
    #[error("invalid host id")]
    InvalidHost,
    #[error("this host has no request key yet")]
    Missing,
    #[error("key storage: {0}")]
    Store(StoreError),
    #[error("the desk's database: {0}")]
    Db(String),
    /// The host's card no longer has the destination the page showed
    /// (review P412): nothing was written.
    #[error("the host's destination changed after the page was shown")]
    Moved,
    /// The host's machine is unconfirmed (review P422 finding 1b): its key
    /// is kept and used for nothing until a Re-check reads the machine id.
    #[error("this host's machine could not be confirmed; re-check the host in Monitoring")]
    Suspended,
}

impl From<StoreError> for RequestKeyError {
    fn from(e: StoreError) -> Self {
        RequestKeyError::Store(e)
    }
}

impl From<ud_store::StoreError> for RequestKeyError {
    fn from(e: ud_store::StoreError) -> Self {
        RequestKeyError::Db(e.to_string())
    }
}

impl From<KeyStoreError> for RequestKeyError {
    fn from(e: KeyStoreError) -> Self {
        match e {
            KeyStoreError::Secret(s) => RequestKeyError::Store(s),
            KeyStoreError::Db(d) => d.into(),
        }
    }
}

impl AppState {
    /// Makes `host_id`'s request key if it has none, for the install page's
    /// form; `true` if it made one. The key is redacted from before it
    /// reaches the store. Its row is written only while the host's card has
    /// the settings digest `shown` the page showed, checked in the same
    /// transaction (review P412); otherwise [`RequestKeyError::Moved`], and
    /// no host names the key made for it.
    pub fn ensure_request_key_shown(
        &self,
        host_id: &str,
        shown: &str,
    ) -> Result<bool, RequestKeyError> {
        if !self.pi_updates() {
            return Err(RequestKeyError::Disabled);
        }
        if !ud_core::hosts::validate_id(host_id) {
            return Err(RequestKeyError::InvalidHost);
        }
        let inner = &self.0;
        let _ops = inner.keys.exclusive();
        let db = &*inner.store;
        if db.host_request_key(host_id)?.is_some() {
            return Ok(false);
        }
        let now = inner.clock.now_utc();
        let store = inner
            .keys
            .get(db, true, now)?
            .ok_or(RequestKeyError::Store(StoreError::Unavailable))?;
        let key = ud_secrets::generate_request_key()?;
        let slot = SlotId::new()?;
        let generation = inner.keys.watch(&inner.redactor, &key);
        // Whatever happens next, the key stays with this slot (as a saved
        // provider key does): a failed write may leave a copy.
        let put = store.put(&slot, &key);
        inner.keys.adopt(&inner.redactor, &slot, generation);
        put?;
        // A crash or failure here leaves a slot no row names; its key was
        // installed nowhere, and its generation retires at the next sync.
        let slot = SlotRef::new(&slot, &*store);
        if !db.record_host_request_key_shown(host_id, shown, &slot, now)? {
            return Err(RequestKeyError::Moved);
        }
        Ok(true)
    }

    /// Runs `f` with `host_id`'s request key, as the signer's MAC.
    pub fn with_request_key<R>(
        &self,
        host_id: &str,
        f: impl FnOnce(&dyn RequestMac) -> R,
    ) -> Result<R, RequestKeyError> {
        if !self.pi_updates() {
            return Err(RequestKeyError::Disabled);
        }
        let inner = &self.0;
        let db = &*inner.store;
        if db.machine_suspended(host_id)? {
            return Err(RequestKeyError::Suspended);
        }
        let now = inner.clock.now_utc();
        let r = db
            .host_request_key(host_id)?
            .ok_or(RequestKeyError::Missing)?;
        let store = inner.keys.for_slot(db, &r, now);
        if !r.is_in(&*store) {
            return Err(RequestKeyError::Store(StoreError::Unavailable));
        }
        let key = store.get(&r.slot)?;
        inner.keys.learn(&inner.redactor, &r.slot, &key);
        Ok(f(&key))
    }
}

impl AppState {
    /// The request key in `r`, the slot an install snapshot read (review
    /// P417), as text: only for the host's install bundle (PLAN Task 27
    /// Part E), the one place it is shown. It never makes one: only the
    /// install page's `POST` does, through
    /// [`AppState::ensure_request_key_shown`] (review P194-C3).
    pub(crate) fn install_key_at(
        &self,
        host_id: &str,
        r: &SlotRef,
    ) -> Result<zeroize::Zeroizing<String>, RequestKeyError> {
        if !self.pi_updates() {
            return Err(RequestKeyError::Disabled);
        }
        let inner = &self.0;
        let db = &*inner.store;
        if db.machine_suspended(host_id)? {
            return Err(RequestKeyError::Suspended);
        }
        let now = inner.clock.now_utc();
        let store = inner.keys.for_slot(db, r, now);
        if !r.is_in(&*store) {
            return Err(RequestKeyError::Store(StoreError::Unavailable));
        }
        let key = store.get(&r.slot)?;
        inner.keys.learn(&inner.redactor, &r.slot, &key);
        key.request_key_text()
            .ok_or(RequestKeyError::Store(StoreError::Unavailable))
    }
}

/// The capability probe asks the wrapper who it is with the host's key,
/// when it has one; it never makes one (PLAN Task 27 Part E).
///
/// It is the one signed message not gated by the host's latest record
/// (review P196-C1, **designer's call**): it is what observes the wrapper,
/// and so what records a replaced or untrusted one, so it cannot depend on
/// the record it may replace. It is safe ungated because it is a `status`
/// (the wrapper never creates a request file for one, so nothing runs),
/// for a fresh request id with `capability-probe` as its item, and its
/// answer becomes a capability record only through the store's own checks.
impl ud_adapters::capability::ProbeSigner for AppState {
    fn sign_probe(
        &self,
        host_id: &str,
        id: &ud_adapters::root::RequestId,
    ) -> Option<Result<ud_adapters::root::Signed, ud_adapters::root::SignError>> {
        let now = self.0.clock.now_utc();
        match self.with_request_key(host_id, |key| {
            ud_adapters::root::sign_probe_status(key, id, host_id, now)
        }) {
            Ok(signed) => Some(signed),
            Err(RequestKeyError::Missing | RequestKeyError::Disabled) => None,
            Err(_) => Some(Err(ud_adapters::root::SignError::Key)),
        }
    }
}

/// The application signer (review P196-C1): every root request the desk
/// signs outside the capability probe passes through here, and each is
/// signed only under [`ud_adapters::root::under_current_scope`]: the
/// scope's enrolment revision and wrapper must be the host's latest record
/// and the trusted release, read under the write lock capability writes
/// take, else `stale_host_scope` and nothing is signed. The key is read
/// first; the gate's closure only computes the MAC.
impl ud_adapters::checker_root::CheckSigner for AppState {
    fn sign(
        &self,
        request: &ud_adapters::root::ActRequest,
        scope: &ud_adapters::root::Scope<'_>,
        message: ud_adapters::checker_root::CheckMessage<'_>,
    ) -> Result<ud_adapters::root::Signed, ud_adapters::root::SignError> {
        let host = match scope.context {
            ud_adapters::root::Context::Check { host_id, .. }
            | ud_adapters::root::Context::Host { host_id, .. } => host_id,
            ud_adapters::root::Context::Run { .. } => {
                return Err(ud_adapters::root::SignError::RunGate(
                    "the checker's signer does not sign runs; the run signer does",
                ));
            }
        };
        self.with_request_key(host, |key| {
            ud_adapters::root::under_current_scope(&self.0.store, scope, || {
                let now = self.0.clock.now_utc();
                ud_adapters::checker_root::sign_check_message(key, request, scope, message, now)
            })
        })
        .map_err(|_| ud_adapters::root::SignError::Key)?
    }

    /// The clock signing reads (review P231-C1), on which a check takes its
    /// bound.
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0.clock.now_utc()
    }
}

/// The application signer for runs (PLAN Task 28 Part A): every run-scoped
/// root request is signed only under [`ud_adapters::root::under_current_run`]:
/// the scope's enrolment revision and wrapper must be the host's latest
/// record and the trusted release (review P196-C1), and the message must be
/// within the run's ledger (an `act` only for a running root command the
/// ledger admitted, with exactly that request, while the run is running;
/// its one `go` (review P229) under the same conditions, after its `act`;
/// a `status` or `cancel` only for a root command of the run, in any
/// state). The key is read first; the gate's closure only computes the MAC.
impl ud_adapters::root::RunSigner for AppState {
    fn sign_run(
        &self,
        msg: ud_adapters::root::RunMessage<'_>,
        scope: &ud_adapters::root::Scope<'_>,
    ) -> Result<ud_adapters::root::Signed, ud_adapters::root::SignError> {
        let ud_adapters::root::Context::Run { item, .. } = scope.context else {
            return Err(ud_adapters::root::SignError::RunGate(
                "the scope is not a run's",
            ));
        };
        self.with_request_key(&item.host_id, |key| {
            ud_adapters::root::under_current_run(&self.0.store, scope, &msg, || {
                let now = self.0.clock.now_utc();
                ud_adapters::root::sign_run_message(key, &msg, scope, now)
            })
        })
        .map_err(|_| ud_adapters::root::SignError::Key)?
    }
}
