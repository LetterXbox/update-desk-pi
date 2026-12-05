//! The one gate on a run's requests through per-user logins (DESIGN
//! 15.2.4): every request a run sends through a per-user account's login,
//! a follow-up read, a fallback, a reconciliation or a cleanup included,
//! is held to the machine and login key the run accepted, read again when
//! the request is handed to the inner transport and again when it returns:
//! an answer that comes back once the binding no longer holds is not used.
//! The inner transport may still wait for or open its connection after
//! the first read, so a request handed to it can reach the host after the
//! binding is lost.
//!
//! The run's transport is a [`HeldTransport`]. A request to the card's own
//! login (the control login, or a local host) passes. A request through
//! the item's per-user account's login is held to the machine the run's
//! last control-side machine decision for it found ([`HeldTransport::decided`])
//! and the click's login key ([`commands::held_refusal`]). A request
//! through a tracked account's login (a system item's) is held to the
//! run's tracked machine decision and to the click's record of that
//! account's login. Any other per-user login is refused. The first refusal
//! is kept ([`HeldTransport::lost`]): nothing more is handed to the inner
//! transport through any per-user login of the run, even if the binding
//! reads as current again, and the run's verification cannot pass on it.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use ud_adapters::transport::{
    CmdOutput, FixedEnv, StreamExit, StreamIo, Transport, TransportError, TransportEvent,
};
use ud_core::click::ClickItem;
use ud_core::hosts::{HostSpec, Transport as HostKind};
use ud_store::{Store, StoreError};

use crate::commands;

/// Why a per-user login is not one of the run's accounts.
pub const NOT_THE_RUNS_ACCOUNT: &str = "the login is not an account this run checked";

/// The run's transport, with its hold on the identity it accepted.
pub struct HeldTransport<'a> {
    inner: &'a dyn Transport,
    store: &'a Store,
    batch_id: &'a str,
    item: &'a ClickItem,
    card: &'a HostSpec,
    /// The item's per-user account; `None` for a system item.
    account: Option<&'a str>,
    /// The machine the run's last control-side decision for the item's
    /// account accepted.
    item_machine: Mutex<Option<String>>,
    /// The system item's machine decision for its tracked accounts: the
    /// recorded machine id accepted, or why none was.
    tracked: OnceLock<Result<String, String>>,
    lost: OnceLock<String>,
}

impl<'a> HeldTransport<'a> {
    pub fn new(
        inner: &'a dyn Transport,
        store: &'a Store,
        batch_id: &'a str,
        item: &'a ClickItem,
        card: &'a HostSpec,
        account: Option<&'a str>,
    ) -> Self {
        HeldTransport {
            inner,
            store,
            batch_id,
            item,
            card,
            account,
            item_machine: Mutex::new(None),
            tracked: OnceLock::new(),
            lost: OnceLock::new(),
        }
    }

    /// The control-side machine decision for the item's account found
    /// `machine`: requests through its login are held to it from now on.
    pub fn decided(&self, machine: &str) {
        *self
            .item_machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(machine.to_owned());
    }

    /// The tracked accounts' machine decision, made once for the run.
    pub fn tracked(&self) -> Option<&Result<String, String>> {
        self.tracked.get()
    }

    /// Keeps the tracked accounts' machine decision, if none was kept.
    pub fn decide_tracked(&self, decided: Result<String, String>) {
        let _ = self.tracked.set(decided);
    }

    /// Why the run's binding was lost, once it was: nothing more is handed
    /// to the inner transport through a per-user login of the run.
    pub fn lost(&self) -> Option<&str> {
        self.lost.get().map(String::as_str)
    }

    /// Keeps `why` as the run's loss, if none was kept, and returns the
    /// loss kept.
    pub fn lose(&self, why: &str) -> String {
        self.lost.get_or_init(|| why.to_owned()).clone()
    }

    /// Why no request through `login` may be handed to the inner transport
    /// now; `None` for the card's own login, or while the run's binding for
    /// `login`'s account holds.
    pub fn refusal(&self, login: &HostSpec) -> Result<Option<String>, StoreError> {
        if login.transport == self.card.transport {
            return Ok(None);
        }
        if let Some(why) = self.lost() {
            return Ok(Some(why.to_owned()));
        }
        let why = match &login.transport {
            HostKind::Ssh { user, .. } if Some(user.as_str()) == self.account => {
                self.item_refusal(user)?
            }
            HostKind::Ssh { user, .. } if self.account.is_none() => {
                self.tracked_refusal(user, login)?
            }
            _ => Some(NOT_THE_RUNS_ACCOUNT.to_owned()),
        };
        Ok(why.map(|w| self.lose(&w)))
    }

    fn item_refusal(&self, account: &str) -> Result<Option<String>, StoreError> {
        let machine = self
            .item_machine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(machine) = machine else {
            return Ok(Some(crate::run::NO_RUN_IDENTITY.to_owned()));
        };
        let held = commands::Held {
            host_id: &self.item.host_id,
            account,
            machine: &machine,
            login_key_id: &self.item.login_key_id,
        };
        Ok(commands::held_refusal(self.store, &held)?.map(str::to_owned))
    }

    fn tracked_refusal(
        &self,
        account: &str,
        login: &HostSpec,
    ) -> Result<Option<String>, StoreError> {
        let machine = match self.tracked.get() {
            Some(Ok(m)) => m,
            Some(Err(why)) => return Ok(Some(why.clone())),
            None => return Ok(Some(crate::run::NO_RUN_IDENTITY.to_owned())),
        };
        let now = self.store.current_machine_id(&self.item.host_id)?;
        if now.as_deref() != Some(machine.as_str()) {
            return Ok(Some(crate::run::MACHINE_MOVED.to_owned()));
        }
        let to = match commands::destination_of(login) {
            Ok(to) => to,
            Err(why) => return Ok(Some(why)),
        };
        Ok(self
            .store
            .check_tracked_send_to(self.batch_id, self.item, account, &to.send_to(&login.id))?
            .map(|r| r.to_string()))
    }

    /// `answer`, unless the binding for `dest` no longer holds now that it
    /// returned.
    fn returned<T>(
        &self,
        dest: &HostSpec,
        answer: Result<T, TransportError>,
    ) -> Result<T, TransportError> {
        match self.refusal(dest) {
            Ok(None) => answer,
            Ok(Some(why)) => Err(TransportError::Io(format!(
                "the answer through the account's login is not used: {why}"
            ))),
            Err(e) => Err(TransportError::Io(format!(
                "the answer through the account's login is not used: the run's binding could \
                 not be read: {e}"
            ))),
        }
    }

    fn admit(&self, dest: &HostSpec) -> Result<(), TransportError> {
        match self.refusal(dest) {
            Ok(None) => Ok(()),
            Ok(Some(why)) => Err(TransportError::Refused(format!(
                "nothing was sent through the account's login: {why}"
            ))),
            Err(e) => Err(TransportError::Refused(format!(
                "nothing was sent through the account's login: the run's binding could not be \
                 read: {e}"
            ))),
        }
    }
}

#[async_trait]
impl Transport for HeldTransport<'_> {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.admit(dest)?;
        let answer = self.inner.run(dest, argv, env, limit, timeout).await;
        self.returned(dest, answer)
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
        self.admit(dest)?;
        let answer = self
            .inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await;
        self.returned(dest, answer)
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        self.admit(dest)?;
        let answer = self.inner.run_stream(dest, argv, env, io, timeout).await;
        self.returned(dest, answer)
    }

    fn take_events(&self) -> Vec<TransportEvent> {
        self.inner.take_events()
    }
}
