//! A run's admission carried through the account's own version read
//! (review P273-C1; DESIGN 14.5 *As built (audit A-M6)*).
//!
//! A version read is one call to the reader stack, but several of its
//! readers send more than one request: `pip_metadata` lists the venv's
//! `lib/`, then each `site-packages`, then reads one `METADATA`; a
//! registry reader searches its fixed path for the program, then runs the
//! registered version program as the account; and every read through the
//! staged read helper is two commands, the helper's hash check and the
//! request. The run passes its Stop check as an [`Admit`], and the read's
//! transport and fetch are wrapped so that it is asked immediately before
//! each command, each request answered in the desk's own process, and each
//! request of the installed HTTP fetch, every redirect hop included
//! (review P274-C1: the fetch is the fetcher's admitted one,
//! [`HttpFetch::get_admitted`]). Its first refusal refuses everything after it
//! without asking again, so a reader that goes on after an error sends
//! nothing more; the read's answer is then not used
//! ([`crate::checker::installed_now_admitted`] returns `None`), and the run
//! ends with its own stopped outcome, never with missing evidence.
//!
//! A check has no Stop: the checker's acquisition does not use this, and
//! `checker::installed_now` sends every request as before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ud_core::hosts::HostSpec;

use crate::fetch::{FetchError, HttpFetch, HttpResponse};
use crate::transport::{CmdOutput, FixedEnv, StreamExit, StreamIo, Transport, TransportError};

/// Asked immediately before each request a read would send: `false`
/// refuses it (the run's Stop check refused).
pub type Admit<'a> = dyn Fn() -> bool + Send + Sync + 'a;

/// What a refused request is answered with inside the read. It never
/// reaches a record: the read's answer is discarded.
pub const NOT_ADMITTED: &str = "the run's Stop check refused the request";

/// One read's admission: asks its [`Admit`] before each request until the
/// first refusal, then refuses every later request without asking.
pub struct Gate<'a> {
    admit: &'a Admit<'a>,
    refused: AtomicBool,
}

impl<'a> Gate<'a> {
    pub fn new(admit: &'a Admit<'a>) -> Gate<'a> {
        Gate {
            admit,
            refused: AtomicBool::new(false),
        }
    }

    /// Whether the next request may be sent.
    pub fn admits(&self) -> bool {
        if self.refused.load(Ordering::SeqCst) {
            return false;
        }
        if (self.admit)() {
            return true;
        }
        self.refused.store(true, Ordering::SeqCst);
        false
    }

    /// Whether a request was refused.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }

    fn check(&self) -> Result<(), TransportError> {
        if self.admits() {
            Ok(())
        } else {
            Err(TransportError::Refused(NOT_ADMITTED.into()))
        }
    }
}

/// `inner`, each command (and each request answered in process) admitted
/// by `gate` first.
pub struct AdmittedTransport<'a> {
    pub inner: &'a dyn Transport,
    pub gate: &'a Gate<'a>,
}

#[async_trait]
impl Transport for AdmittedTransport<'_> {
    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.gate.check()?;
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
        self.gate.check()?;
        self.inner
            .run_with_input(dest, argv, env, input, limit, timeout)
            .await
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        io: StreamIo,
        timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        self.gate.check()?;
        self.inner.run_stream(dest, argv, env, io, timeout).await
    }

    fn take_events(&self) -> Vec<crate::transport::TransportEvent> {
        self.inner.take_events()
    }

    /// Staged through this transport, so each of its commands is admitted
    /// (a version read never stages the helper).
    async fn stage_helper(
        &self,
        dest: &HostSpec,
        build: &crate::helper::HelperBuild,
        env: &FixedEnv,
        timeout: Duration,
    ) -> Result<crate::helper::StagedHelper, crate::helper::HelperError> {
        crate::helper::stage(self, dest, build, env, timeout).await
    }

    fn admit_in_process(&self) -> Result<(), TransportError> {
        self.gate.check()
    }
}

/// `inner`, each request of a fetch admitted by `gate` first: the fetch is
/// `inner`'s admitted one ([`HttpFetch::get_admitted`]), so every redirect
/// hop it follows is admitted too, and nothing is sent again behind an
/// admission (review P274-C1).
pub struct AdmittedFetch<'a> {
    pub inner: &'a dyn HttpFetch,
    pub gate: &'a Gate<'a>,
}

#[async_trait]
impl HttpFetch for AdmittedFetch<'_> {
    async fn get(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        self.inner
            .get_admitted(url, accept, max_bytes, &|| self.gate.admits())
            .await
    }

    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        self.inner
            .get_admitted(url, accept, max_bytes, &|| self.gate.admits() && admit())
            .await
    }
}
