//! Signed wrapper acquisition shared by discovery, owner edits and schedules.
use crate::{
    root::{self, ActRequest, RequestId, Scope, SignError, Signed},
    transport::Transport,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ud_core::{
    checker::*,
    enrolment::HostEnrolment,
    hosts::HostSpec,
    machine::{MachineSections, Update},
    redact::Redactor,
};
use ud_root_proto::{Outcome, State, Verb};

/// Which message of a check's request is signed (PLAN Task 28 review
/// P229): its `act`, which only claims the id; the `go` naming the claim
/// nonce of the sealed *claimed* answer, which starts it; a `status`; or a
/// `cancel`, which makes a claim no `go` started inert for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckMessage<'a> {
    Act,
    /// Reviews P230-C1, P231-C1: `not_after` is the query's own bound, an
    /// absolute time on the signer's clock ([`CheckSigner::now`]); the
    /// signer caps the `go`'s expiry at it and applies the least life with
    /// the clock it reads inside its transaction ([`root::go_expiry`]), so
    /// no wait to sign extends it.
    Go {
        nonce: &'a str,
        not_after: chrono::DateTime<chrono::Utc>,
    },
    Status,
    Cancel,
}

/// The desk keeps keys behind this interface; acquisition receives only
/// signed frames. Implementations must call the normal item-scoped signer.
pub trait CheckSigner: Send + Sync {
    fn sign(
        &self,
        request: &ActRequest,
        scope: &Scope<'_>,
        message: CheckMessage<'_>,
    ) -> Result<Signed, SignError>;

    /// The clock the signer signs with (review P231-C1): the query's bound
    /// is taken on it, and read again on it just before a `go` is sent.
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
}

/// Signs `message` of `request` with the item-scoped signer (no gate: the
/// caller's [`CheckSigner`] holds it).
pub fn sign_check_message(
    key: &dyn ud_root_proto::RequestMac,
    request: &ActRequest,
    scope: &Scope<'_>,
    message: CheckMessage<'_>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Signed, SignError> {
    match message {
        CheckMessage::Act => root::sign_act(key, request, scope, now),
        CheckMessage::Go { nonce, not_after } => {
            root::sign_go(key, &request.id, nonce, not_after, scope, now)
        }
        CheckMessage::Status => root::sign_status(key, &request.id, None, scope, now),
        CheckMessage::Cancel => root::sign_cancel(key, &request.id, None, scope, now),
    }
}
pub struct WrapperAccess<'a> {
    pub signer: &'a dyn CheckSigner,
    pub redactor: Arc<Redactor>,
    /// Review P320-C1, C4 and C6: the check holds its host's apt
    /// maintenance lock. Then, and only then, apt maintenance runs: the
    /// refresh, the scheduled keep and the plan of an apt item, each
    /// recorded in this ledger before its `go` is signed. `None`: the check
    /// is a read only, whatever its origin.
    pub maintenance: Option<&'a dyn MaintenanceLedger>,
}

/// Review P320-C1: where apt maintenance's wrapper requests are recorded,
/// so its lock is kept until each is known to have ended.
pub trait MaintenanceLedger: Send + Sync {
    /// Request `id` of `verb`, in check `check_id` of `record_id` on
    /// `host_id` at enrolment revision `rev`, may run from now. `Err`:
    /// nothing is signed.
    fn started(&self, id: &str, verb: &str, check: CheckIds<'_>) -> Result<(), String>;
    /// Request `id` is known to have ended, or never to start.
    fn ended(&self, id: &str);
}

/// `(host_id, record_id, check_id, enrolment_rev)` of a check.
pub type CheckIds<'a> = (&'a str, &'a str, &'a str, i64);

/// The verbs that are apt maintenance (DESIGN 15.2.5).
fn maintenance_verb(v: &Verb) -> bool {
    matches!(v, Verb::AptRefresh | Verb::AptKeep(_) | Verb::AptPlan(_))
}

/// States in which a request is known not to run any more.
fn ended_state(s: State) -> bool {
    matches!(
        s,
        State::Ended | State::CancelledBeforeStart | State::StoppedAfterStart | State::Interrupted
    )
}

/// The signer refused the scope as stale (review P196-C1): acquisition
/// stops, and nothing more is signed with this scope.
struct Stale;

/// Signs with `scope`; a stale scope ends acquisition, any other refusal
/// is this query's failure.
fn sign(
    access: &WrapperAccess<'_>,
    req: &ActRequest,
    scope: &Scope<'_>,
    message: CheckMessage<'_>,
) -> Result<Option<Signed>, Stale> {
    match access.signer.sign(req, scope, message) {
        Ok(s) => Ok(Some(s)),
        Err(SignError::StaleHostScope(_)) => Err(Stale),
        Err(_) => Ok(None),
    }
}

/// How long one wrapper query is followed (seconds): the unit's own
/// deadline; its `go` expires before it (review P230-C1).
const QUERY_BOUND_SECS: u64 = 900;

/// One wrapper query (PLAN Task 28 review P229: two signed invocations).
/// Its `act` claims the id; only a sealed *claimed* answer with a nonce is
/// followed by a `go`, and the `go`'s *started* by `status` polls. An
/// `act` whose answer is lost leaves at most an inert claim, which only a
/// `go` the desk never signs could start. A `go` whose answer is lost, or
/// a request that still reads *claimed* after its `go`, is sent a `cancel`
/// (best effort): its sealed *cancelled before start* makes a kept `go`
/// inert. `Ok(None)` is a failed query; `Err(Stale)` stops acquisition: a
/// request already started keeps running on the host under the wrapper's
/// own deadline, but the desk does not ask about it again.
async fn query(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    scope: &Scope<'_>,
    verb: Verb,
) -> Result<Option<Outcome>, Stale> {
    Ok(query_why(access, transport, host, scope, verb).await?.ok())
}

/// [`query`], with why it found nothing.
async fn query_why(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    scope: &Scope<'_>,
    verb: Verb,
) -> Result<Result<Outcome, String>, Stale> {
    query_outcome(access, transport, host, scope, verb, false).await
}

async fn query_outcome(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    scope: &Scope<'_>,
    verb: Verb,
    keep_refused: bool,
) -> Result<Result<Outcome, String>, Stale> {
    let Ok(id) = RequestId::random() else {
        return Ok(Err("no random request id".into()));
    };
    // Review P320-C4: apt maintenance runs only under its lock.
    let ledger = match (maintenance_verb(&verb), access.maintenance) {
        (true, None) => return Ok(Err("apt maintenance outside its lock".into())),
        (true, Some(l)) => Some(l),
        (false, _) => None,
    };
    let req = ActRequest {
        id,
        verb,
        effect_set: None,
        approval_id: None,
        origins: None,
        vector: None,
    };
    let mut log = root::OutputLog::new(access.redactor.clone());
    // The query's own bound (review P230-C1): its `go` expires before it,
    // so the host refuses one that arrives after the desk stopped asking.
    let until = Instant::now() + Duration::from_secs(QUERY_BOUND_SECS);
    let not_after = access.signer.now()
        + chrono::Duration::seconds(i64::try_from(QUERY_BOUND_SECS).unwrap_or(i64::MAX));
    // Review P320-C1 and P321-C1: recorded, and admitted, before anything
    // is sent: refused while an earlier request on the machine is not
    // known to have ended. Until a sealed answer shows it ended, or it is
    // barred, its maintenance keeps the lock.
    if let Some(l) = ledger {
        let (host_id, run, item) = scope.ids();
        if let Err(why) = l.started(
            id_str(&req),
            req.verb.name(),
            (host_id, item, run, scope.enrolment_rev()),
        ) {
            return Ok(Err(format!("not sent: {why}")));
        }
    }
    // Without a `go`, nothing of it can start: the ledger closes it.
    let never_started = || {
        if let Some(l) = ledger {
            l.ended(id_str(&req));
        }
    };
    let Some(signed) = sign(access, &req, scope, CheckMessage::Act)? else {
        never_started();
        return Ok(Err("its act was not signed".into()));
    };
    let Ok(claimed) = root::send(transport, host, &signed, &mut log, &access.redactor).await else {
        // The act may have claimed it on the host; a claim is inert without
        // a `go`, which this desk never signs for it.
        never_started();
        return Ok(Err("its act got no answer".into()));
    };
    let (State::Claimed, Some(nonce)) = (claimed.state, claimed.nonce.as_deref()) else {
        never_started();
        return Ok(Err("its act was not claimed".into()));
    };
    let Some(signed) = sign(access, &req, scope, CheckMessage::Go { nonce, not_after })? else {
        // Too late to start it (or refused): the claim stays inert; the
        // `cancel` makes that explicit. No `go` exists: it never starts.
        bar(access, transport, host, scope, &req, &mut log).await?;
        if let Some(l) = ledger {
            l.ended(id_str(&req));
        }
        return Ok(Err("its go was not signed".into()));
    };
    // Review P231-C1: the clock read again after signing, which may have
    // waited; past the `go`'s own expiry it is never sent.
    if access.signer.now().timestamp() >= signed.expires_at {
        // The `go` was never sent: it never starts.
        bar(access, transport, host, scope, &req, &mut log).await?;
        if let Some(l) = ledger {
            l.ended(id_str(&req));
        }
        return Ok(Err("its go expired before it was sent".into()));
    }
    let mut reply = match root::send(transport, host, &signed, &mut log, &access.redactor).await {
        Ok(r) if r.state != State::Claimed => r,
        _ => {
            // The `go` may have reached the host: only a sealed answer of
            // the `cancel` ends it for the ledger.
            if bar(access, transport, host, scope, &req, &mut log).await?
                && let Some(l) = ledger
            {
                l.ended(id_str(&req));
            }
            return Ok(Err("uncertain: its go got no answer".into()));
        }
    };
    // The wrapper's own deadline bounds work even if the desk disconnects;
    // the polls stop at the query's bound.
    loop {
        if let Some(l) = ledger
            && ended_state(reply.state)
        {
            l.ended(id_str(&req));
        }
        if reply.state == State::Ended {
            let Some(outcome) = reply.outcome else {
                return Ok(Err("it ended with no outcome".into()));
            };
            if let Some(r) = outcome.refused.as_ref().filter(|_| !keep_refused) {
                return Ok(Err(format!(
                    "the wrapper refused it ({})",
                    serde_json::to_value(r.code)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                )));
            }
            let (service, status) = match outcome.refused {
                Some(_) => ("exit-code", "1"),
                None => ("success", "0"),
            };
            return Ok((outcome.verb == req.verb.name()
                && outcome.complete
                && !outcome.changed
                && reply.result.is_some_and(|r| {
                    r.service_result == service
                        && r.exit_code.as_deref() == Some("exited")
                        && r.exit_status.as_deref() == Some(status)
                }))
            .then_some(outcome)
            .ok_or_else(|| "its unit did not end cleanly".to_owned()));
        }
        if reply.state == State::Claimed {
            // The `go` has not reached the wrapper: it may be kept.
            if bar(access, transport, host, scope, &req, &mut log).await?
                && let Some(l) = ledger
            {
                l.ended(id_str(&req));
            }
            return Ok(Err("its go did not reach the wrapper".into()));
        }
        if reply.state == State::Uncertain {
            // Review P322-C1: the wrapper cannot read its state, and its unit
            // is there or cannot be checked: never an end, so the ledger
            // keeps it running and its lock stays.
            return Ok(Err("uncertain: its state cannot be read on the host".into()));
        }
        if !matches!(reply.state, State::Started | State::Running) {
            return Ok(Err("it did not start".into()));
        }
        if Instant::now() >= until {
            return Ok(Err("uncertain: it ran past the query's bound".into()));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        let Some(signed) = sign(access, &req, scope, CheckMessage::Status)? else {
            return Ok(Err("its status was not signed".into()));
        };
        let Ok(r) = root::send(transport, host, &signed, &mut log, &access.redactor).await else {
            return Ok(Err("uncertain: its status got no answer".into()));
        };
        reply = r;
    }
}

/// A `go` that may be kept (review P229): one freshly signed `cancel`, best
/// effort, so that a later submission of it reports *cancelled before
/// start*. The query has failed either way.
async fn bar(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    scope: &Scope<'_>,
    req: &ActRequest,
    log: &mut root::OutputLog,
) -> Result<bool, Stale> {
    if let Some(signed) = sign(access, req, scope, CheckMessage::Cancel)?
        && let Ok(r) = root::send(transport, host, &signed, log, &access.redactor).await
    {
        // Review P320-C1: whether the sealed answer shows it ended or
        // barred from starting.
        return Ok(ended_state(r.state));
    }
    Ok(false)
}

fn id_str(req: &ActRequest) -> &str {
    req.id.as_str()
}

/// Review P321-C2 and C3: a `status` or `cancel` of left maintenance
/// request `id`, signed in a check scope rebuilt from what the request
/// recorded (its host, check, record and enrolment revision, the
/// capability of that revision), whatever the card or the current
/// enrolment is now. Only these two messages, which change nothing but bar
/// a claimed request from starting; the caller has checked the request is
/// outstanding and the machine's identity and request key are the ones it
/// recorded.
#[allow(clippy::too_many_arguments)]
pub fn sign_follow(
    key: &dyn ud_root_proto::RequestMac,
    cancel: bool,
    id: &RequestId,
    (host_id, record_id, check_id, rev): CheckIds<'_>,
    capability: &ud_core::enrolment::HostCapability,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Signed, SignError> {
    let scope = Scope {
        context: root::Context::Check {
            check_id,
            host_id,
            record_id,
            enrolment_rev: rev,
        },
        update: &NO_UPDATE,
        capability,
        installed: &[],
        covered: None,
        account_homes: None,
        upstream: None,
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    };
    if cancel {
        root::sign_cancel(key, id, None, &scope, now)
    } else {
        root::sign_status(key, id, None, &scope, now)
    }
}

/// Review P321-C2: whether a reply to a follower's `status` shows the
/// request ended, and whether it may be claimed or unknown, so that only a
/// sealed `cancel` can bar it (absence alone is never proof).
pub fn follow_state(s: State) -> (bool, bool) {
    (ended_state(s), matches!(s, State::Claimed | State::Unknown))
}

/// A scheduled health read of a system item's health checks (PLAN Task 33
/// Batches 2 and 3; DESIGN 15.2.7, the daily health run): the wrapper's
/// sealed `service status` of the health unit, and its `proc-read` of the
/// card's `process` check, each signed in a check's scope and judged by
/// step 8's classifier. A check whose read failed is *unavailable*, never
/// *Not working*.
pub async fn health_checks(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    record_id: &str,
    m: &MachineSections,
    (rev, enrolment): (i64, &HostEnrolment),
) -> HealthReads {
    let Ok(check_id) = RequestId::random() else {
        let none = || CheckRead::Unavailable {
            reason: "no random request id".into(),
        };
        return HealthReads {
            service: m.health.unit.as_ref().map(|_| none()),
            process: m.health.process.as_ref().map(|_| none()),
        };
    };
    let account = ItemAccount::Root(
        enrolment
            .accounts
            .iter()
            .find(|a| a.dedicated)
            .map(|a| a.name.clone())
            .unwrap_or_default(),
    );
    let process = process_path(m);
    let scope = Scope {
        context: root::Context::Check {
            check_id: check_id.as_str(),
            host_id: &host.id,
            record_id,
            enrolment_rev: rev,
        },
        update: &m.update,
        capability: &enrolment.capability,
        installed: &[],
        covered: None,
        account_homes: enrolment.account_homes.as_deref(),
        upstream: Some(&m.upstream),
        npm: None,
        health_unit: m.health.unit.as_deref(),
        health_process: process.as_deref(),
        health_account: Some(&account),
        item_paths: &[],
        reader: None,
    };
    let unavailable = |why: String| CheckRead::Unavailable { reason: why };
    let mut reads = HealthReads::default();
    if let Some(unit) = &m.health.unit {
        let verb = Verb::Service {
            action: ud_root_proto::ServiceAction::Status,
            unit: unit.clone(),
        };
        reads.service = Some(
            match query_why(access, transport, host, &scope, verb).await {
                Err(_) => unavailable("the host's scope changed".into()),
                Ok(Err(why)) => unavailable(format!("the wrapper's status read: {why}")),
                Ok(Ok(o)) => match o.service.filter(|s| s.unit == *unit) {
                    Some(s) => service_read(unit, &s.active_state, &s.sub_state),
                    None => unavailable("the wrapper's status read named no such unit".into()),
                },
            },
        );
    }
    if let Some(path) = &process {
        let verb = Verb::ProcRead(path.clone());
        reads.process = Some(
            match query_why(access, transport, host, &scope, verb).await {
                Err(_) => unavailable("the host's scope changed".into()),
                Ok(Err(why)) => unavailable(format!("the wrapper's process read: {why}")),
                Ok(Ok(o)) => match o.process.filter(|p| p.path == *path) {
                    Some(p) => process_read(path, &p.pids),
                    None => unavailable("the wrapper's process read named no such path".into()),
                },
            },
        );
    }
    reads
}

/// The record and enrolment a check's wrapper read is signed for.
#[derive(Debug, Clone, Copy)]
pub struct WrapperItem<'a> {
    pub record_id: &'a str,
    pub rev: i64,
    pub enrolment: &'a HostEnrolment,
}

/// A `docker_image_digest` reader's digest, read as root (DESIGN 15.3's
/// reader boundary; the docker CLI never runs through the control login):
/// the wrapper's sealed `compose-status` of the container item's compose
/// file and services, in a check's scope. Each service's reference must be
/// of `image`'s repository, and the repository digests Docker records for
/// it, of that repository, must name exactly one digest across all of them,
/// as a run's verification holds them. `Err(why)` for anything else.
pub async fn image_digest(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    item: WrapperItem<'_>,
    m: &MachineSections,
    image: &str,
) -> Result<String, String> {
    let Update::Container {
        compose_file,
        services,
    } = &m.update
    else {
        return Err("the item is not a container item".into());
    };
    let check_id = RequestId::random().map_err(|_| "no random request id".to_owned())?;
    let scope = Scope {
        context: root::Context::Check {
            check_id: check_id.as_str(),
            host_id: &host.id,
            record_id: item.record_id,
            enrolment_rev: item.rev,
        },
        update: &m.update,
        capability: &item.enrolment.capability,
        installed: &[],
        covered: None,
        account_homes: item.enrolment.account_homes.as_deref(),
        upstream: Some(&m.upstream),
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    };
    let verb = Verb::ComposeStatus {
        file: compose_file.clone(),
        services: services.clone(),
    };
    let report = match query_why(access, transport, host, &scope, verb).await {
        Err(Stale) => return Err("the host's scope changed".into()),
        Ok(Err(why)) => return Err(format!("the wrapper's compose read: {why}")),
        Ok(Ok(o)) => o
            .compose
            .ok_or("the wrapper's compose read gave no report")?,
    };
    let repo = image_repository(image);
    let mut names: Vec<&String> = report.services.iter().map(|s| &s.name).collect();
    names.sort();
    let mut expected: Vec<&String> = services.iter().collect();
    expected.sort();
    if names != expected {
        return Err("the wrapper's compose read named other services".into());
    }
    let mut digests = std::collections::BTreeSet::new();
    for svc in &report.services {
        if svc.image.as_deref().map(image_repository) != Some(repo.clone()) {
            return Err(format!(
                "the service {}'s reference is not of the repository {repo}",
                svc.name
            ));
        }
        let of_repo: Vec<&str> = svc
            .repo_digests
            .iter()
            .filter_map(|rd| rd.rsplit_once('@'))
            .filter(|(r, _)| image_repository(r) == repo)
            .map(|(_, d)| d)
            .collect();
        if of_repo.is_empty() {
            return Err(format!(
                "Docker records no digest of {repo} for the service {}",
                svc.name
            ));
        }
        digests.extend(of_repo);
    }
    match digests.len() {
        1 => Ok(digests.into_iter().next().unwrap_or_default().to_owned()),
        _ => Err(format!(
            "the services' images name {} digests of {repo}, not one",
            digests.len()
        )),
    }
}

static NO_UPDATE: std::sync::LazyLock<Update> = std::sync::LazyLock::new(|| Update::Apt {
    packages: Vec::new(),
});

/// The host's package vector (DESIGN 15.2.6), read in a check
/// scope bound to the host ([`root::Context::Host`]), not to a record:
/// first `host-facts`, whose `/etc/os-release` must say Debian; then,
/// under apt maintenance (`access.maintenance`), apt's lists refreshed;
/// then `apt-plan-system` with no package: every installed package whose
/// candidate is newer, with the candidate's origin. A refresh that fails
/// reads no vector. `Err(why)`: no vector was read.
pub async fn system_vector(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    (rev, enrolment): (i64, &HostEnrolment),
) -> Result<SystemVectorRead, String> {
    let check_id = RequestId::random().map_err(|_| "no random request id".to_owned())?;
    let scope = Scope {
        context: root::Context::Host {
            check_id: check_id.as_str(),
            host_id: &host.id,
            enrolment_rev: rev,
        },
        update: &NO_UPDATE,
        capability: &enrolment.capability,
        installed: &[],
        covered: None,
        account_homes: enrolment.account_homes.as_deref(),
        upstream: None,
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    };
    let facts = match query_why(access, transport, host, &scope, Verb::HostFacts).await {
        Err(_) => return Err("the host's scope changed".into()),
        Ok(Err(why)) => return Err(format!("host-facts did not finish: {why}")),
        Ok(Ok(o)) => o.host,
    };
    match facts.as_ref().and_then(|h| h.os_release.as_ref()) {
        Some(t) if !t.cut => {
            if !ud_core::system::says_debian(&t.text) {
                return Ok(SystemVectorRead::NotDebian);
            }
        }
        _ => return Err("the host's /etc/os-release could not be read whole".into()),
    }
    if access.maintenance.is_some() {
        match query_why(access, transport, host, &scope, Verb::AptRefresh).await {
            Err(_) => return Err("the host's scope changed".into()),
            Ok(Err(why)) => {
                return Ok(SystemVectorRead::Unusable(format!(
                    "apt-refresh did not finish ({}), so apt's lists are not current",
                    bounded(&why)
                )));
            }
            Ok(Ok(_)) => {}
        }
    }
    let o = match query_outcome(
        access,
        transport,
        host,
        &scope,
        Verb::AptPlanSystem(Vec::new()),
        true,
    )
    .await
    {
        Err(_) => return Err("the host's scope changed".into()),
        Ok(Err(why)) => {
            return Ok(SystemVectorRead::Unusable(format!(
                "the read of the host's pending packages did not finish ({})",
                bounded(&why)
            )));
        }
        Ok(Ok(o)) => o,
    };
    Ok(SystemVectorRead::Unusable(
        match o.refused.as_ref().map(|r| r.code) {
            None => {
                return Ok(match system_vector_of(&o) {
                    Ok(v) => SystemVectorRead::Usable(v),
                    Err(why) => SystemVectorRead::Unusable(format!(
                        "the wrapper's read of the pending packages is not a vector ({})",
                        bounded(&why)
                    )),
                });
            }
            Some(ud_root_proto::Refusal::SystemVectorTooLarge) => format!(
                "more than {} packages are pending",
                ud_core::system::MAX_VECTOR
            ),
            Some(ud_root_proto::Refusal::SystemVectorMultiarch) => {
                "an installed package is an instance of a foreign architecture".into()
            }
            Some(code) => format!("the wrapper refused the read ({})", code.as_str()),
        },
    ))
}

fn bounded(why: &str) -> &str {
    let mut end = why.len().min(REASON_DETAIL_BYTES);
    while !why.is_char_boundary(end) {
        end -= 1;
    }
    &why[..end]
}

const REASON_DETAIL_BYTES: usize = 160;

/// What a read of the host's vector found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemVectorRead {
    Usable(ud_core::system::Vector),
    /// The host's packages were read but form no vector, and why.
    Unusable(String),
    /// The host's `/etc/os-release` does not say Debian: it has no row.
    NotDebian,
}

/// The vector in `apt-plan-system`'s outcome: each effect an upgrade, with
/// its candidate's origin; out of the vector's rules
/// ([`ud_core::system::Vector::valid`]) is `Err`.
pub fn system_vector_of(o: &Outcome) -> Result<ud_core::system::Vector, String> {
    let origins = o.origins.as_deref().unwrap_or_default();
    let mut pending = Vec::new();
    for e in o.effect_set.as_deref().unwrap_or_default() {
        let (Some(installed), Some(candidate)) = (&e.installed, &e.candidate) else {
            return Err(format!("{} is not an upgrade", e.package));
        };
        let Some(origin) = origins
            .iter()
            .find(|x| x.package == e.package && x.version == *candidate)
        else {
            return Err(format!("the vector names no origin for {}", e.package));
        };
        pending.push(ud_core::system::Pending {
            package: e.package.clone(),
            installed: installed.clone(),
            candidate: candidate.clone(),
            origin: origin.clone(),
        });
    }
    pending.sort_by(|a, b| a.package.cmp(&b.package));
    let v = ud_core::system::Vector { pending };
    if v.valid() {
        Ok(v)
    } else {
        Err("the vector is out of its rules".into())
    }
}

/// What [`health_checks`] read: each of the card's checks it has, `None`
/// for one the card does not have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthReads {
    pub service: Option<CheckRead>,
    pub process: Option<CheckRead>,
}

impl HealthReads {
    /// The first check whose read found nothing, if any: the result is not
    /// published.
    pub fn unavailable(&self) -> Option<&str> {
        [&self.service, &self.process]
            .into_iter()
            .flatten()
            .find_map(|r| match r {
                CheckRead::Unavailable { reason } => Some(reason.as_str()),
                _ => None,
            })
    }

    /// Whether every check read passed.
    pub fn ok(&self) -> bool {
        [&self.service, &self.process]
            .into_iter()
            .flatten()
            .all(|r| *r == CheckRead::Pass)
    }
}

/// Failures leave facts unavailable; an inventory failure never becomes
/// an empty store. A scheduled keep failure retains the other restore sources.
///
/// Every request is signed under enrolment revision `rev` of `enrolment`,
/// the one the check was prepared under. If the signer finds it is no
/// longer the host's latest record with the trusted wrapper (review
/// P196-C1), acquisition stops and every fact it acquired is dropped, those
/// read before the refusal included: the wrapper that answered them may be
/// the one whose trust was withdrawn, so they are unavailable.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn acquire(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    record_id: &str,
    m: &MachineSections,
    (rev, enrolment): (i64, &HostEnrolment),
    scheduled: bool,
    h: &mut HostFacts,
) {
    let before = (
        h.saved_debs.clone(),
        h.listeners.clone(),
        h.compose.clone(),
        h.apt_plan.clone(),
        h.checks.clone(),
    );
    if acquire_facts(
        access, transport, host, record_id, m, rev, enrolment, scheduled, h,
    )
    .await
    .is_err()
    {
        (h.saved_debs, h.listeners, h.compose, h.apt_plan, h.checks) = before;
    }
}

#[allow(clippy::too_many_arguments)]
async fn acquire_facts(
    access: &WrapperAccess<'_>,
    transport: &dyn Transport,
    host: &HostSpec,
    record_id: &str,
    m: &MachineSections,
    rev: i64,
    enrolment: &HostEnrolment,
    scheduled: bool,
    h: &mut HostFacts,
) -> Result<(), Stale> {
    let Ok(check_id) = RequestId::random() else {
        return Ok(());
    };
    let installed = h.packages.clone().unwrap_or_default();
    let health_account = item_account(m, h, enrolment).ok();
    let process = ud_core::checker::process_path(m);
    let scope = Scope {
        context: root::Context::Check {
            check_id: check_id.as_str(),
            host_id: &host.id,
            record_id,
            enrolment_rev: rev,
        },
        update: &m.update,
        capability: &enrolment.capability,
        installed: &installed,
        covered: None,
        account_homes: enrolment.account_homes.as_deref(),
        upstream: Some(&m.upstream),
        npm: None,
        health_unit: m.health.unit.as_deref(),
        health_process: process.as_deref(),
        health_account: health_account.as_ref(),
        item_paths: &[],
        reader: None,
    };
    if let Update::Apt { packages } = &m.update {
        // Review P320-C6: under the maintenance lock, apt's lists are
        // refreshed first; a failed refresh is a fact the checker reports,
        // and the cached candidates are not offered as a fresh check.
        if access.maintenance.is_some() {
            h.apt_refresh = Some(
                match query_why(access, transport, host, &scope, Verb::AptRefresh).await? {
                    Ok(_) => Ok(()),
                    Err(why) => Err(why),
                },
            );
        }
        // Review P320-C4: the keep changes apt's cache: maintenance only.
        if scheduled && access.maintenance.is_some() {
            let pairs: Vec<_> = installed
                .iter()
                .filter(|p| p.installed && packages.contains(&p.name))
                .filter_map(|p| {
                    let version = p.version.as_ref()?;
                    h.apt_restore
                        .as_ref()?
                        .iter()
                        .any(|f| f.package == p.name && f.version == *version && f.in_repository)
                        .then(|| (p.name.clone(), version.clone()))
                })
                .collect();
            // One request per bounded batch; no uninstalled/candidate versions.
            for batch in pairs.chunks(ud_root_proto::verb::MAX_LIST) {
                query(
                    access,
                    transport,
                    host,
                    &scope,
                    Verb::AptKeep(batch.to_vec()),
                )
                .await?;
            }
        }
        // PLAN Task 33 Batch 1 (DESIGN 15.2.2): the wrapper's plan of the
        // item's packages, with their candidates' origins. Only the owner's
        // Re-check plans, since a plan changes apt's cache: a scheduled
        // check waits for Batch 2's host-operation lock.
        if access.maintenance.is_some()
            && h.apt_refresh.as_ref().is_none_or(Result::is_ok)
            && let Some(o) = query(
                access,
                transport,
                host,
                &scope,
                Verb::AptPlan(packages.clone()),
            )
            .await?
            && let Some(effect_set) = o.effect_set
        {
            let origins = o.origins.unwrap_or_default();
            if ud_root_proto::origin::origins_ok(&origins)
                && origins.iter().all(|x| packages.contains(&x.package))
            {
                h.apt_plan = Some(AptPlanFact {
                    effect_set,
                    origins,
                });
            }
        }
        if let Some(o) = query(
            access,
            transport,
            host,
            &scope,
            Verb::DebInventory(packages.clone()),
        )
        .await?
            && let Some(v) = o.saved_debs
            && v.iter().all(|d| packages.contains(&d.package))
        {
            h.saved_debs = Some(
                v.into_iter()
                    .map(|d| SavedDeb {
                        package: d.package,
                        version: d.version,
                        sha256: d.sha256,
                    })
                    .collect(),
            );
        }
    }
    // PLAN Task 33 Batch 3 (DESIGN 15.2.7): a system unit's `service` check
    // is root's read through the wrapper, once; its listeners are step 7's
    // `http` facts.
    let status = match (health_account.as_ref(), &m.health.unit) {
        (Some(ItemAccount::Root(account)), Some(unit)) if !account.is_empty() => {
            let verb = Verb::Service {
                action: ud_root_proto::ServiceAction::Status,
                unit: unit.clone(),
            };
            let read = query_why(access, transport, host, &scope, verb).await?;
            let report = read
                .as_ref()
                .ok()
                .and_then(|o| o.service.clone())
                .filter(|s| s.unit == *unit);
            h.checks.get_or_insert_default().service = Some(match (&read, &report) {
                (_, Some(s)) => service_read(unit, &s.active_state, &s.sub_state),
                (Err(why), None) => CheckRead::Unavailable {
                    reason: format!("the wrapper's status read: {why}"),
                },
                (Ok(_), None) => CheckRead::Unavailable {
                    reason: "the wrapper's status read named no such unit".into(),
                },
            });
            report
        }
        _ => None,
    };
    if m.health.http.is_some()
        && let Some(s) = status
    {
        h.listeners = Some(ListenerFacts {
            source: "wrapper".into(),
            account: None,
            listeners: s
                .listeners
                .iter()
                .map(|l| Listener {
                    protocol: l.protocol.clone(),
                    address: l.address.clone(),
                    port: l.port,
                    pids: vec![l.pid],
                })
                .collect(),
            cgroups: s
                .listeners
                .iter()
                .map(|l| PidCgroup {
                    pid: l.pid,
                    cgroup: l.cgroup.clone(),
                })
                .collect(),
        });
    }
    // PLAN Task 33 Batch 3 (DESIGN 15.2.7): step 8's `process` check, once,
    // through the wrapper's `proc-read`. A read that gets no answer, or is
    // refused, is unavailable, never a failure of the check.
    if let Some(path) = &process {
        let read = match query_why(
            access,
            transport,
            host,
            &scope,
            Verb::ProcRead(path.clone()),
        )
        .await?
        {
            Ok(o) => match o.process.filter(|p| p.path == *path) {
                Some(p) => ud_core::checker::process_read(path, &p.pids),
                None => CheckRead::Unavailable {
                    reason: "the wrapper's process read named no such path".into(),
                },
            },
            Err(why) => CheckRead::Unavailable {
                reason: format!("the wrapper's process read: {why}"),
            },
        };
        h.checks.get_or_insert_default().process = Some(read);
    }
    if let Update::Container {
        compose_file,
        services,
    } = &m.update
    {
        let read = query_why(
            access,
            transport,
            host,
            &scope,
            Verb::ComposeStatus {
                file: compose_file.clone(),
                services: services.clone(),
            },
        )
        .await?;
        let mut expected = services.clone();
        expected.sort();
        let report = match read {
            Ok(o) => match o.compose {
                Some(c) if c.services.iter().map(|s| &s.name).eq(expected.iter()) => Ok(c),
                Some(_) => Err("the wrapper's compose read named other services".to_owned()),
                None => Err("the wrapper's compose read gave no report".to_owned()),
            },
            Err(why) => Err(format!("the wrapper's compose read: {why}")),
        };
        h.checks.get_or_insert_default().compose = Some(match &report {
            Ok(c) => crate::compose_check::compose_read(c, services),
            Err(reason) => CheckRead::Unavailable {
                reason: reason.clone(),
            },
        });
        let Ok(c) = report else {
            return Ok(());
        };
        // A version the desk cannot read establishes no facts (*container
        // facts not available*), rather than a false *no `up --pull
        // never`* (audit A-M5).
        let Some(major) = compose_major(&c.version) else {
            return Ok(());
        };
        h.compose = Some(ComposeFacts {
            file_root_owned: true,
            pull_never: major >= 2,
            services: c
                .services
                .into_iter()
                .map(|s| ComposeService {
                    name: s.name,
                    image: s.image,
                    build: s.build,
                    deploy_replicas: s.deploy_replicas,
                    scale: s.scale,
                    containers: s
                        .containers
                        .into_iter()
                        .map(|c| ContainerFact {
                            id: c.id,
                            state: c.state,
                            image_id: c.image_id,
                            bindings: c
                                .bindings
                                .into_iter()
                                .map(|b| Binding {
                                    host_ip: b.host_ip,
                                    host_port: b.host_port,
                                    protocol: b.protocol,
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        });
    }
    Ok(())
}
/// The major version of a Compose that `docker compose version --short`
/// reported (the wrapper trims a leading `v`; the full line `Docker Compose
/// version v2.29.1` is read too): `<major>.<minor>.<patch>`, each a number,
/// the patch optionally followed by a `-` or `+` suffix (`2.33.1+ds1-6`).
/// `None` for anything else.
///
/// Audit A-M5 (**designer's call**): every major from 2 on is taken as the
/// v2 plugin line, with `up --pull never`. Unverified here: that the
/// releases after 2.x (reported as 5.0.0) keep the plugin's CLI, and which
/// 2.x first had `up --pull`. Major 1 is the old Python `docker-compose`,
/// which has no `up --pull`. What the wrapper relies on
/// of the CLI, each still to be confirmed on a real install at the VM
/// stage: `compose version --short`; the global `--project-directory`,
/// `--env-file` and `-f`; `config --format json`, with and without
/// `--no-env-resolution`; `ps --all --format json`, as one array or one
/// object per line; `pull`; and `up -d --no-deps --remove-orphans=false
/// --pull never`. A later major that changed one of them fails the
/// wrapper's own `compose-status` or step, never silently.
fn compose_major(version: &str) -> Option<u32> {
    let v = version.trim();
    let v = v.strip_prefix("Docker Compose version ").unwrap_or(v);
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut parts = v.splitn(3, '.');
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let major = number(parts.next()?)?;
    number(parts.next()?)?;
    let patch = parts.next()?;
    let digits = patch.split(['-', '+']).next()?;
    number(digits)?;
    Some(major)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{CmdOutput, FixedEnv, TransportError};

    #[tokio::test]
    async fn the_system_vector_is_read_only_after_a_refresh_that_succeeded() {
        use ud_root_proto::origin::{AptOrigin, reason};
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let plan = json!({
            "effect_set": [{ "package": "demo-tool", "installed": "1.0-1", "candidate": "1.1-1" }],
            "origins": serde_json::to_value(vec![
                AptOrigin::unresolved("demo-tool", "1.1-1", reason::NO_INDEX),
            ])
            .unwrap(),
        });
        for refreshed in [false, true] {
            let f = Fake::default();
            response(&f, "host-facts", host_facts(DEBIAN));
            if refreshed {
                response(&f, "apt-refresh", json!({}));
            } else {
                response(
                    &f,
                    "apt-refresh",
                    json!({ "refused": { "code": "apt_failed" } }),
                );
            }
            response(&f, "apt-plan-system", plan.clone());
            let ledger = TestLedger::default();
            let access = WrapperAccess {
                signer: &Signer,
                redactor: redactor.clone(),
                maintenance: Some(&ledger),
            };
            let r = system_vector(&access, &f, &host, (1, &e)).await;
            let planned = f
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|a| a.verb == "apt-plan-system");
            if refreshed {
                match r.unwrap() {
                    SystemVectorRead::Usable(v) => assert_eq!(v.pending[0].package, "demo-tool"),
                    other => panic!("{other:?}"),
                }
                assert!(planned);
            } else {
                match r {
                    Ok(SystemVectorRead::Unusable(why)) => {
                        assert!(why.starts_with("apt-refresh did not finish"), "{why}");
                    }
                    other => panic!("{other:?}"),
                }
                assert!(!planned);
            }
        }
    }

    #[tokio::test]
    async fn a_vector_too_large_is_an_unusable_observation() {
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        for (code, why) in [
            (
                "system_vector_too_large",
                "more than 64 packages are pending",
            ),
            (
                "system_vector_multiarch",
                "an installed package is an instance of a foreign architecture",
            ),
            ("apt_failed", "the wrapper refused the read (apt_failed)"),
        ] {
            let f = Fake::default();
            response(&f, "host-facts", host_facts(DEBIAN));
            response(&f, "apt-refresh", json!({}));
            response(
                &f,
                "apt-plan-system",
                json!({ "refused": { "code": code } }),
            );
            let ledger = TestLedger::default();
            let access = WrapperAccess {
                signer: &Signer,
                redactor: redactor.clone(),
                maintenance: Some(&ledger),
            };
            let r = system_vector(&access, &f, &host, (1, &e)).await;
            assert_eq!(r, Ok(SystemVectorRead::Unusable(why.into())), "{code}");
        }
    }

    /// A refusal is kept only as the wrapper's step ends one, `exit-code`
    /// with status 1; a vector is used only from a unit that ended
    /// `success` with status 0.
    #[tokio::test]
    async fn the_vector_read_keeps_only_the_unit_end_its_outcome_needs() {
        use ud_root_proto::origin::{AptOrigin, reason};
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let plan = json!({
            "effect_set": [{ "package": "demo-tool", "installed": "1.0-1", "candidate": "1.1-1" }],
            "origins": serde_json::to_value(vec![
                AptOrigin::unresolved("demo-tool", "1.1-1", reason::NO_INDEX),
            ])
            .unwrap(),
        });
        let refused = json!({ "refused": { "code": "system_vector_multiarch" } });
        let end = |service: &str, code: &str, status: &str| json!({ "service_result": service, "exit_code": code, "exit_status": status });
        let unclean = "the read of the host's pending packages did not finish (its unit did not \
                       end cleanly)";
        for (outcome, result, usable) in [
            (plan.clone(), None, true),
            (plan.clone(), Some(end("exit-code", "exited", "1")), false),
            (plan.clone(), Some(end("signal", "killed", "TERM")), false),
            (refused.clone(), Some(end("success", "exited", "0")), false),
            (
                refused.clone(),
                Some(end("exit-code", "exited", "2")),
                false,
            ),
            (
                refused.clone(),
                Some(end("signal", "killed", "TERM")),
                false,
            ),
        ] {
            let f = Fake::default();
            response(&f, "host-facts", host_facts(DEBIAN));
            response(&f, "apt-refresh", json!({}));
            response(&f, "apt-plan-system", outcome.clone());
            if let Some(r) = &result {
                f.ends
                    .lock()
                    .unwrap()
                    .insert("apt-plan-system".into(), r.clone());
            }
            let ledger = TestLedger::default();
            let access = WrapperAccess {
                signer: &Signer,
                redactor: redactor.clone(),
                maintenance: Some(&ledger),
            };
            match system_vector(&access, &f, &host, (1, &e)).await {
                Ok(SystemVectorRead::Usable(v)) if usable => {
                    assert_eq!(v.pending[0].package, "demo-tool");
                }
                Ok(SystemVectorRead::Unusable(why)) if !usable => {
                    assert_eq!(why, unclean, "{outcome} {result:?}");
                }
                other => panic!("{outcome} {result:?}: {other:?}"),
            }
        }
    }

    const DEBIAN: &str = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\n";

    fn host_facts(os_release: &str) -> Value {
        json!({ "host": {
            "os_release": { "text": os_release, "cut": false },
            "kernel": "6.12.0-demo",
            "boot_id": "demo-boot",
            "root_free_bytes": 1,
            "var_free_bytes": 1,
            "dpkg_audit": { "text": "", "cut": false },
        }})
    }

    #[tokio::test]
    async fn a_host_whose_facts_do_not_say_debian_is_neither_refreshed_nor_planned() {
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        for (facts, not_debian) in [
            (host_facts("ID=ubuntu\nID_LIKE=debian\n"), true),
            (
                json!({ "host": {
                    "os_release": { "text": "ID=deb", "cut": true },
                    "kernel": "6.12.0-demo", "boot_id": "demo-boot",
                    "root_free_bytes": 1, "var_free_bytes": 1,
                    "dpkg_audit": { "text": "", "cut": false },
                }}),
                false,
            ),
        ] {
            let f = Fake::default();
            response(&f, "host-facts", facts);
            response(&f, "apt-refresh", json!({}));
            let ledger = TestLedger::default();
            let access = WrapperAccess {
                signer: &Signer,
                redactor: redactor.clone(),
                maintenance: Some(&ledger),
            };
            let r = system_vector(&access, &f, &host, (1, &e)).await;
            if not_debian {
                assert_eq!(r, Ok(SystemVectorRead::NotDebian));
            } else {
                assert!(r.unwrap_err().contains("os-release"));
            }
            let verbs: Vec<String> = f
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|a| a.verb.clone())
                .collect();
            assert_eq!(verbs, ["host-facts"]);
            assert!(ledger.started.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn the_vectors_check_is_bound_to_the_host_and_followed_under_the_same_ids() {
        use ud_root_proto::origin::{AptOrigin, reason};
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let f = Fake::default();
        response(&f, "host-facts", host_facts(DEBIAN));
        response(&f, "apt-refresh", json!({}));
        response(
            &f,
            "apt-plan-system",
            json!({
                "effect_set": [{ "package": "demo-tool", "installed": "1.0-1", "candidate": "1.1-1" }],
                "origins": serde_json::to_value(vec![
                    AptOrigin::unresolved("demo-tool", "1.1-1", reason::NO_INDEX),
                ])
                .unwrap(),
            }),
        );
        let ledger = TestLedger::default();
        let access = WrapperAccess {
            signer: &Signer,
            redactor,
            maintenance: Some(&ledger),
        };
        match system_vector(&access, &f, &host, (1, &e)).await {
            Ok(SystemVectorRead::Usable(v)) => assert_eq!(v.pending[0].package, "demo-tool"),
            other => panic!("{other:?}"),
        }
        let ids = ledger.ids.lock().unwrap().clone();
        assert_eq!(ids.len(), 1, "{ids:?}");
        let (h, record, check, rev) = &ids[0];
        assert_eq!(
            (h.as_str(), record.as_str(), *rev),
            ("demo-host", ud_core::system::SYSTEM_RECORD, 1)
        );
        let key = ud_root_proto::KeyBytes(KEY);
        let id = RequestId::random().unwrap();
        let now = chrono::Utc::now();
        let scope = Scope {
            context: root::Context::Host {
                check_id: check.as_str(),
                host_id: h.as_str(),
                enrolment_rev: *rev,
            },
            update: &NO_UPDATE,
            capability: &e.capability,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: None,
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        let direct = root::sign_status(&key, &id, None, &scope, now).unwrap();
        let followed = sign_follow(
            &key,
            false,
            &id,
            (h.as_str(), record.as_str(), check.as_str(), *rev),
            &e.capability,
            now,
        )
        .unwrap();
        assert_eq!(
            (&followed.host_id, &followed.run_id, &followed.item_id),
            (&direct.host_id, &direct.run_id, &direct.item_id)
        );
        assert_eq!(followed.item_id, ud_core::system::SYSTEM_RECORD);
    }

    #[tokio::test]
    async fn a_debian_host_whose_vector_read_fails_records_why_within_the_bound() {
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let f = Fake::default();
        response(&f, "host-facts", host_facts(DEBIAN));
        response(&f, "apt-refresh", json!({}));
        let ledger = TestLedger::default();
        let access = WrapperAccess {
            signer: &Signer,
            redactor,
            maintenance: Some(&ledger),
        };
        match system_vector(&access, &f, &host, (1, &e)).await {
            Ok(SystemVectorRead::Unusable(why)) => {
                assert!(
                    why.starts_with("the read of the host's pending packages did not finish"),
                    "{why}"
                );
                assert!(why.len() <= 400);
            }
            other => panic!("{other:?}"),
        }
        let long = "\u{e9}".repeat(500);
        let cut = bounded(&long);
        assert!(cut.len() <= REASON_DETAIL_BYTES && long.starts_with(cut));
        assert!(!cut.is_empty());
    }

    #[test]
    fn the_system_vector_is_each_upgrade_with_its_origin() {
        use ud_root_proto::origin::{AptOrigin, reason};
        let origin = |p: &str, v: &str| AptOrigin::unresolved(p, v, reason::NO_INDEX);
        let outcome = |effects: Value, origins: Vec<AptOrigin>| -> Outcome {
            serde_json::from_value(json!({
                "verb": "apt-plan-system",
                "complete": true,
                "effect_set": effects,
                "origins": origins,
            }))
            .unwrap()
        };
        let o = outcome(
            json!([
                { "package": "sys-base", "installed": "1.0", "candidate": "1.1" },
                { "package": "sys-app", "installed": "1.0", "candidate": "1.1" },
            ]),
            vec![origin("sys-app", "1.1"), origin("sys-base", "1.1")],
        );
        let v = system_vector_of(&o).unwrap();
        let names: Vec<&str> = v.pending.iter().map(|p| p.package.as_str()).collect();
        assert_eq!(names, ["sys-app", "sys-base"]);
        assert_eq!(v.pending[0].installed, "1.0");
        assert_eq!(v.pending[0].candidate, "1.1");
        let no_origin = outcome(
            json!([{ "package": "sys-app", "installed": "1.0", "candidate": "1.1" }]),
            Vec::new(),
        );
        assert!(system_vector_of(&no_origin).is_err());
        let new = outcome(
            json!([{ "package": "sys-new", "candidate": "1.1" }]),
            vec![origin("sys-new", "1.1")],
        );
        assert!(system_vector_of(&new).is_err());
    }
    use async_trait::async_trait;
    use serde_json::{Value, json};
    use std::sync::Mutex;
    const KEY: [u8; 32] = [0x5a; 32];
    const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
    struct Signer;
    impl CheckSigner for Signer {
        fn sign(
            &self,
            r: &ActRequest,
            s: &Scope<'_>,
            m: CheckMessage<'_>,
        ) -> Result<Signed, SignError> {
            let key = ud_root_proto::KeyBytes(KEY);
            sign_check_message(&key, r, s, m, chrono::Utc::now())
        }
    }
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<ud_root_proto::Act>>,
        outcomes: Mutex<std::collections::BTreeMap<String, Value>>,
        pending: Mutex<std::collections::BTreeMap<String, Value>>,
        /// Claimed by an `act`, waiting for its `go` (review P229).
        claims: Mutex<std::collections::BTreeMap<String, Value>>,
        /// Every `go` is lost on its way: it never reaches the wrapper.
        lose_go: bool,
        /// Every `cancel` is lost too (review P320-C1).
        lose_cancel: bool,
        /// Every `status` answers *uncertain* (review P322-C1): the state
        /// file is unreadable and the unit still there.
        uncertain_status: bool,
        /// Requests answered aside: a refresh no test set (review P320-C6).
        auto: Mutex<std::collections::BTreeSet<String>>,
        /// Every kind of message that reached the host, in order.
        kinds: Mutex<Vec<ud_root_proto::Kind>>,
        poll: bool,
        ordinary: bool,
        /// Every signed message that reached the host, `act` or `status`.
        sent: Mutex<usize>,
        /// Runs once, when the first `act` arrives, before it is answered:
        /// the pause in which a concurrent re-check lands (review P196-C1).
        on_act: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        /// A verb whose unit ends with this result instead of the
        /// wrapper's own: `success` and 0 when it finished, `exit-code`
        /// and 1 when it refused.
        ends: Mutex<std::collections::BTreeMap<String, Value>>,
    }
    #[async_trait]
    impl Transport for Fake {
        async fn run(
            &self,
            _: &HostSpec,
            args: &[String],
            _: &FixedEnv,
            _: usize,
            _: Duration,
        ) -> Result<CmdOutput, TransportError> {
            assert!(self.ordinary, "unexpected unsigned call");
            let stdout = if args.first().is_some_and(|a| a == "dpkg-query")
                && args.iter().any(|a| a == "-W")
            {
                "demo-tool\tinstall ok installed\t1.0-1\tall\n".to_owned()
            } else if args.first().is_some_and(|a| a == "apt-cache") {
                "demo-tool:\n  Installed: 1.0-1\n  Candidate: 1.1-1\n  Version table:\n *** 1.0-1 500\n        500 https://deb.example/debian stable/main all Packages\n        100 /var/lib/dpkg/status\n".to_owned()
            } else {
                return Err(TransportError::NotFound);
            };
            Ok(CmdOutput {
                code: Some(0),
                stdout,
                stderr: String::new(),
                program_path: None,
            })
        }
        async fn run_with_input(
            &self,
            h: &HostSpec,
            args: &[String],
            _: &FixedEnv,
            input: &[u8],
            _: usize,
            _: Duration,
        ) -> Result<CmdOutput, TransportError> {
            if self.ordinary && args != root::sudo_argv() {
                return Err(TransportError::NotFound);
            }
            assert_eq!(args, root::sudo_argv());
            let m = ud_root_proto::decode(input, &KEY).unwrap();
            assert_eq!(m.host_id, h.id);
            use ud_root_proto::Kind;
            // The refresh a test did not set is answered aside, uncounted.
            let auto = self.auto.lock().unwrap().contains(&m.request_id)
                || (m.kind == Kind::Act
                    && m.act.as_ref().is_some_and(|a| a.verb == "apt-refresh")
                    && !self.outcomes.lock().unwrap().contains_key("apt-refresh"));
            if auto {
                self.auto.lock().unwrap().insert(m.request_id.clone());
            } else {
                *self.sent.lock().unwrap() += 1;
                self.kinds.lock().unwrap().push(m.kind);
            }
            if m.kind == Kind::Go && self.lose_go {
                return Err(TransportError::Timeout);
            }
            // As the wrapper (review P229): an `act` claims, with a nonce;
            // its `go` starts it.
            let o = match m.kind {
                Kind::Act => {
                    let a = m.act.unwrap();
                    // Review P320-C6: maintenance refreshes, and plans, first;
                    // a test that sets neither sees them as not recorded.
                    let configured = self.outcomes.lock().unwrap().contains_key(&a.verb);
                    if a.verb == "apt-refresh" && !configured {
                        self.claims.lock().unwrap().insert(
                            m.request_id.clone(),
                            json!({"verb":"apt-refresh","complete":true}),
                        );
                        return Ok(CmdOutput {
                            code: Some(0),
                            stdout:
                                json!({"request_id":m.request_id,"state":"claimed","nonce":NONCE})
                                    .to_string(),
                            stderr: String::new(),
                            program_path: None,
                        });
                    }
                    if a.verb == "apt-plan" && !configured {
                        return Err(TransportError::NotFound);
                    }
                    self.calls.lock().unwrap().push(a.clone());
                    let hook = self.on_act.lock().unwrap().take();
                    if let Some(hook) = hook {
                        hook();
                    }
                    let o = self
                        .outcomes
                        .lock()
                        .unwrap()
                        .get(&a.verb)
                        .cloned()
                        .ok_or(TransportError::NotFound)?;
                    self.claims.lock().unwrap().insert(m.request_id.clone(), o);
                    None
                }
                Kind::Go => {
                    assert_eq!(m.nonce.as_deref(), Some(NONCE));
                    Some(self.claims.lock().unwrap().remove(&m.request_id).unwrap())
                }
                Kind::Cancel if self.lose_cancel => return Err(TransportError::Timeout),
                Kind::Cancel => None,
                Kind::Status => Some(self.pending.lock().unwrap().remove(&m.request_id).unwrap()),
            };
            let reply = match (m.kind, o) {
                (Kind::Status, _) if self.uncertain_status => {
                    json!({"request_id":m.request_id,"state":"uncertain"})
                }
                (Kind::Act, _) => {
                    json!({"request_id":m.request_id,"state":"claimed","nonce":NONCE})
                }
                (Kind::Cancel, _) => {
                    json!({"request_id":m.request_id,"state":"cancelled_before_start"})
                }
                (Kind::Go, Some(o)) if self.poll => {
                    self.pending.lock().unwrap().insert(m.request_id.clone(), o);
                    json!({"request_id":m.request_id,"state":"started"})
                }
                (_, o) => {
                    let verb = o.as_ref().and_then(|o| o["verb"].as_str());
                    let result = verb
                        .and_then(|v| self.ends.lock().unwrap().get(v).cloned())
                        .unwrap_or_else(|| {
                            if o.as_ref().is_some_and(|o| o.get("refused").is_some()) {
                                json!({"service_result":"exit-code","exit_code":"exited","exit_status":"1"})
                            } else {
                                json!({"service_result":"success","exit_code":"exited","exit_status":"0"})
                            }
                        });
                    json!({"request_id":m.request_id,"state":"ended","result":result,"outcome":o})
                }
            };
            // Sealed for the message, as the wrapper does (review P226-C1).
            let answer: ud_root_proto::Answer =
                serde_json::from_value(json!({"wrapper":{"version":"1"},"reply":reply})).unwrap();
            let line = ud_root_proto::seal::seal_for(input, &KEY, &answer).unwrap();
            Ok(CmdOutput {
                code: Some(0),
                stdout: String::from_utf8(line).unwrap(),
                stderr: String::new(),
                program_path: None,
            })
        }
    }
    fn machine() -> MachineSections {
        use ud_core::machine::SectionTables;
        let t = |s: &str| Some(s.parse::<toml::Table>().unwrap());
        MachineSections::from_tables(SectionTables {
            installed:t("template='dpkg_version'\npackage='demo-tool'"),
            upstream:t("adapter='apt_candidate'\npackage='demo-tool'\nscheme='debian'\nchannel='stable'"),
            update:t("kind='apt'\npackages=['demo-tool','demo-old','demo-missing']"),
            health:t("unit={name='demo.service'}\nhttp={port=8080,path='/',expect={statuses=[200]}}"),
            backup:t(""),
        },&ud_core::templates::ProbeRegistry::builtin()).unwrap()
    }
    /// [`machine`] with no typed check: no `service` read (PLAN Task 33
    /// Batch 3).
    fn no_unit(mut m: MachineSections) -> MachineSections {
        m.health.unit = None;
        m.health.http = None;
        m
    }
    fn enrolment() -> HostEnrolment {
        use ud_core::enrolment::*;
        HostEnrolment {
            host_id: "demo-host".into(),
            destination: Destination::Local,
            host_key: None,
            accounts: vec![EnrolledAccount {
                name: "update-desk".into(),
                dedicated: true,
                login_key_id: "local".into(),
                user_manager: true,
            }],
            exploration_roots: vec![],
            account_homes: Some(vec![]),
            capability: HostCapability {
                systemd: true,
                wrapper: Some(WrapperInstall {
                    version: "1".into(),
                    sha256: "ab".repeat(32),
                }),
                wrapper_trusted: true,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: chrono::Utc::now(),
                separation: None,
                separation_result: None,
            },
        }
    }
    fn facts() -> HostFacts {
        HostFacts {
            acquired: true,
            packages: Some(
                [
                    ("demo-tool", true),
                    ("demo-old", true),
                    ("demo-missing", false),
                ]
                .into_iter()
                .map(|(p, installed)| PackageFact {
                    name: p.into(),
                    installed,
                    version: Some("1.0-1".into()),
                    architecture: Some("all".into()),
                    status: if installed {
                        "install ok installed"
                    } else {
                        "deinstall ok config-files"
                    }
                    .into(),
                })
                .collect(),
            ),
            apt_restore: Some(
                [
                    ("demo-tool", true),
                    ("demo-old", false),
                    ("demo-missing", true),
                ]
                .into_iter()
                .map(|(p, offered)| AptRestoreFact {
                    package: p.into(),
                    version: "1.0-1".into(),
                    in_cache: false,
                    in_repository: offered,
                    missing_files: None,
                })
                .collect(),
            ),
            ..Default::default()
        }
    }
    async fn read(
        fake: &Fake,
        m: &MachineSections,
        h: &mut HostFacts,
        http: bool,
        scheduled: bool,
    ) {
        read_with(&Signer, fake, m, h, http, scheduled).await;
    }
    async fn read_with(
        signer: &dyn CheckSigner,
        fake: &Fake,
        m: &MachineSections,
        h: &mut HostFacts,
        http: bool,
        scheduled: bool,
    ) {
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let mut m = m.clone();
        if !http {
            m.health.http = None;
        }
        let ledger = TestLedger::default();
        acquire(
            &WrapperAccess {
                signer,
                redactor,
                // A scheduled check here holds the maintenance lock.
                maintenance: scheduled.then_some(&ledger as &dyn MaintenanceLedger),
            },
            fake,
            &HostSpec::local("demo-host", "Demo").unwrap(),
            "demo-tool",
            &m,
            (1, &enrolment()),
            scheduled,
            h,
        )
        .await;
    }

    /// The requests a maintenance check records (review P320-C1).
    #[derive(Default)]
    struct TestLedger {
        started: Mutex<Vec<(String, String)>>,
        ended: Mutex<Vec<String>>,
        ids: Mutex<Vec<(String, String, String, i64)>>,
    }
    impl MaintenanceLedger for TestLedger {
        fn started(&self, id: &str, verb: &str, ids: CheckIds<'_>) -> Result<(), String> {
            let (host, record, check, rev) = ids;
            self.ids
                .lock()
                .unwrap()
                .push((host.into(), record.into(), check.into(), rev));
            // As the store's admission (review P321-C1): nothing more while
            // an earlier request is not known to have ended.
            let ended = self.ended.lock().unwrap().clone();
            if self
                .started
                .lock()
                .unwrap()
                .iter()
                .any(|(i, _)| !ended.contains(i))
            {
                return Err("an earlier request is not known to have ended".into());
            }
            self.started
                .lock()
                .unwrap()
                .push((id.to_owned(), verb.to_owned()));
            Ok(())
        }
        fn ended(&self, id: &str) {
            self.ended.lock().unwrap().push(id.to_owned());
        }
    }

    /// Review P320-C1: a maintenance verb whose `go` and `cancel` are both
    /// lost stays *running* in the ledger, so its maintenance keeps the
    /// lock; with the `cancel` answered (barred from starting), it ends.
    /// Review P320-C4: without the maintenance lock, no maintenance verb
    /// is sent at all.
    #[tokio::test]
    async fn a_maintenance_request_ends_only_on_a_sealed_answer() {
        let m = machine();
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let scope = Scope {
            context: root::Context::Check {
                check_id: "0123456789abcdef0123456789abcdef",
                host_id: "demo-host",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            update: &m.update,
            capability: &e.capability,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: Some(&m.upstream),
            npm: None,
            health_unit: None,
            health_process: None,
            health_account: None,
            item_paths: &[],
            reader: None,
        };
        let plan = || Verb::AptPlan(vec!["demo-tool".into()]);
        for (lose_cancel, ends) in [(true, false), (false, true)] {
            let f = Fake {
                lose_go: true,
                lose_cancel,
                ..Default::default()
            };
            response(&f, "apt-plan", json!({"effect_set": []}));
            let ledger = TestLedger::default();
            let access = WrapperAccess {
                signer: &Signer,
                redactor: redactor.clone(),
                maintenance: Some(&ledger),
            };
            let r = query_why(&access, &f, &host, &scope, plan())
                .await
                .ok()
                .unwrap();
            assert!(r.is_err());
            assert_eq!(ledger.started.lock().unwrap().len(), 1, "{lose_cancel}");
            assert_eq!(
                !ledger.ended.lock().unwrap().is_empty(),
                ends,
                "{lose_cancel}"
            );
        }
        let f = Fake::default();
        response(&f, "apt-plan", json!({"effect_set": []}));
        let access = WrapperAccess {
            signer: &Signer,
            redactor,
            maintenance: None,
        };
        let r = query_why(&access, &f, &host, &scope, plan())
            .await
            .ok()
            .unwrap();
        assert!(r.unwrap_err().contains("outside its lock"));
        assert_eq!(*f.sent.lock().unwrap(), 0);
    }

    /// Review P322-C1: a running maintenance request whose `status` answers
    /// *uncertain* (its state unreadable, its unit there) is never an end:
    /// the ledger keeps it running, so its maintenance keeps the lock, the
    /// query fails as uncertain, and a follower neither closes nor bars it.
    #[tokio::test]
    async fn an_uncertain_status_never_ends_a_maintenance_request() {
        let m = machine();
        let e = enrolment();
        let host = HostSpec::local("demo-host", "Demo").unwrap();
        let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let scope = Scope {
            context: root::Context::Check {
                check_id: "0123456789abcdef0123456789abcdef",
                host_id: "demo-host",
                record_id: "demo-tool",
                enrolment_rev: 1,
            },
            update: &m.update,
            capability: &e.capability,
            installed: &[],
            covered: None,
            account_homes: None,
            upstream: Some(&m.upstream),
            npm: None,
            health_unit: None,
            health_account: None,
            health_process: None,
            item_paths: &[],
            reader: None,
        };
        let f = Fake {
            poll: true,
            uncertain_status: true,
            ..Default::default()
        };
        response(&f, "apt-plan", json!({"effect_set": []}));
        let ledger = TestLedger::default();
        let access = WrapperAccess {
            signer: &Signer,
            redactor,
            maintenance: Some(&ledger),
        };
        let r = query_why(
            &access,
            &f,
            &host,
            &scope,
            Verb::AptPlan(vec!["demo-tool".into()]),
        )
        .await
        .ok()
        .unwrap();
        assert!(r.unwrap_err().starts_with("uncertain:"));
        assert_eq!(ledger.started.lock().unwrap().len(), 1);
        assert!(ledger.ended.lock().unwrap().is_empty(), "never ended");
        assert_eq!(follow_state(State::Uncertain), (false, false));
    }

    /// Review P321-C1: the refresh's `go` and `cancel` are lost, so its end
    /// is uncertain; no further maintenance (the keep, the plan) is sent to
    /// the machine, and the refresh reads as failed, never as a fresh check.
    #[tokio::test]
    async fn no_maintenance_follows_an_uncertain_request() {
        let f = Fake {
            lose_go: true,
            lose_cancel: true,
            ..Default::default()
        };
        response(&f, "apt-refresh", json!({}));
        response(&f, "apt-keep", json!({"kept": []}));
        response(&f, "apt-plan", json!({"effect_set": []}));
        response(&f, "deb-inventory", json!({"saved_debs":[]}));
        let mut h = facts();
        read(&f, &machine(), &mut h, false, true).await;
        let verbs: Vec<String> = f
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.verb.clone())
            .collect();
        assert_eq!(
            verbs.first().map(String::as_str),
            Some("apt-refresh"),
            "{verbs:?}"
        );
        assert!(
            !verbs.iter().any(|v| v == "apt-keep" || v == "apt-plan"),
            "{verbs:?}"
        );
        assert!(
            matches!(&h.apt_refresh, Some(Err(why)) if why.contains("uncertain")),
            "{:?}",
            h.apt_refresh
        );
    }

    /// The application signer's gate over a real store (review P196-C1),
    /// as the desk's signer applies it, with the test key.
    struct StoreSigner(Arc<ud_store::Store>);
    impl CheckSigner for StoreSigner {
        fn sign(
            &self,
            r: &ActRequest,
            s: &Scope<'_>,
            m: CheckMessage<'_>,
        ) -> Result<Signed, SignError> {
            root::under_current_scope(&self.0, s, || Signer.sign(r, s, m))
        }
    }

    /// A store where `demo-host`'s revision 1 is [`enrolment`], whose
    /// wrapper is the trusted release.
    fn trusting_store() -> (tempfile::TempDir, Arc<ud_store::Store>) {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Arc::new(ud_store::Store::open(&d.path().join("state")).unwrap());
        let e = enrolment();
        let w = e.capability.wrapper.clone().unwrap();
        store
            .trust_wrapper_release(&w, e.capability.observed_at)
            .unwrap();
        assert_eq!(store.record_host_enrolment(&e).unwrap(), 1);
        (d, store)
    }

    /// The host's wrapper replaced by another build, recorded untrusted:
    /// what a concurrent re-check writes.
    fn record_untrusted(store: &ud_store::Store) {
        let mut e = enrolment();
        e.capability.wrapper.as_mut().unwrap().sha256 = "cd".repeat(32);
        e.capability.wrapper_trusted = false;
        assert_eq!(store.record_host_enrolment(&e).unwrap(), 2);
    }

    fn with_service(f: &Fake) {
        response(f, "deb-inventory", json!({"saved_debs":[]}));
        response(
            f,
            "service",
            json!({"service":{"unit":"demo.service","active_state":"active","sub_state":"running","control_group":"/system.slice/demo.service","listeners":[{"protocol":"tcp","address":"127.0.0.1","port":8080,"pid":101,"cgroup":"/system.slice/demo.service"}]}}),
        );
    }

    /// Review P196-C1: checker acquisition paused after its first signed
    /// request, while a re-check records an untrusted wrapper, signs
    /// nothing more when it resumes: not the request's `status`, not the
    /// next verb; and what it had acquired is dropped.
    #[tokio::test]
    async fn a_withdrawn_wrapper_stops_acquisition_mid_flight() {
        // A current scope passes the gate: inventory and listeners.
        let (_d, store) = trusting_store();
        let f = Fake::default();
        with_service(&f);
        let mut h = facts();
        read_with(
            &StoreSigner(store.clone()),
            &f,
            &machine(),
            &mut h,
            true,
            false,
        )
        .await;
        assert_eq!(h.saved_debs, Some(vec![]));
        assert!(h.listeners.is_some());
        assert_eq!(*f.sent.lock().unwrap(), 4, "an act and a go each");
        // Paused at its first request, answered only by `status`.
        for poll in [false, true] {
            let (_d, store) = trusting_store();
            let f = Fake {
                poll,
                ..Default::default()
            };
            with_service(&f);
            let s = store.clone();
            *f.on_act.lock().unwrap() = Some(Box::new(move || record_untrusted(&s)));
            let mut h = facts();
            read_with(
                &StoreSigner(store.clone()),
                &f,
                &machine(),
                &mut h,
                true,
                false,
            )
            .await;
            assert_eq!(
                *f.sent.lock().unwrap(),
                1,
                "poll {poll}: nothing signed after"
            );
            let calls = f.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].verb, "deb-inventory");
            assert_eq!(h.saved_debs, None, "poll {poll}: facts unavailable");
            assert_eq!(h.listeners, None);
        }
    }

    /// Review P196-C1: a scheduled check whose scope is stale before it
    /// starts sends no `apt-keep`, and none of the rest; one whose trust is
    /// withdrawn by a new release while its `apt-keep` is out sends no
    /// inventory after it.
    #[tokio::test]
    async fn a_scheduled_keep_with_a_stale_scope_is_not_signed() {
        let keep = |f: &Fake| {
            response(
                f,
                "apt-keep",
                json!({"kept":[{"package":"demo-tool","version":"1.0-1","result":"saved","sha256":"ab".repeat(32)}]}),
            );
            response(f, "deb-inventory", json!({"saved_debs":[]}));
        };
        let (_d, store) = trusting_store();
        record_untrusted(&store);
        let f = Fake::default();
        keep(&f);
        let mut h = facts();
        let restore = h.apt_restore.clone();
        read_with(
            &StoreSigner(store.clone()),
            &f,
            &machine(),
            &mut h,
            false,
            true,
        )
        .await;
        assert_eq!(*f.sent.lock().unwrap(), 0);
        assert_eq!(h.saved_debs, None);
        assert_eq!(h.apt_restore, restore);
        // Trust withdrawn by a new trusted release during the keep.
        let (_d, store) = trusting_store();
        let f = Fake::default();
        keep(&f);
        let s = store.clone();
        *f.on_act.lock().unwrap() = Some(Box::new(move || {
            let other = ud_core::enrolment::WrapperInstall {
                version: "2".into(),
                sha256: "ef".repeat(32),
            };
            let changed = s.trust_wrapper_release(&other, chrono::Utc::now()).unwrap();
            assert!(matches!(changed, ud_store::TrustChange::Replaced { .. }));
        }));
        let mut h = facts();
        read_with(
            &StoreSigner(store.clone()),
            &f,
            &machine(),
            &mut h,
            false,
            true,
        )
        .await;
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].verb, "apt-keep");
        assert_eq!(*f.sent.lock().unwrap(), 1);
        assert_eq!(h.saved_debs, None);
    }
    fn response(fake: &Fake, verb: &str, extra: Value) {
        let mut o = json!({"verb":verb,"complete":true});
        o.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fake.outcomes.lock().unwrap().insert(verb.into(), o);
    }
    #[tokio::test]
    async fn scheduled_keep_uses_only_installed_repository_versions_then_reads_inventory() {
        let f = Fake {
            poll: true,
            ..Default::default()
        };
        response(
            &f,
            "apt-keep",
            json!({"kept":[{"package":"demo-tool","version":"1.0-1","result":"saved","sha256":"ab".repeat(32)}]}),
        );
        response(
            &f,
            "deb-inventory",
            json!({"saved_debs":[{"package":"demo-tool","version":"1.0-1","sha256":"ab".repeat(32)}]}),
        );
        let mut h = facts();
        read(&f, &no_unit(machine()), &mut h, false, true).await;
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].verb, "apt-keep");
        assert_eq!(calls[0].args, vec!["demo-tool=1.0-1"]);
        assert_eq!(calls[1].verb, "deb-inventory");
        assert_eq!(h.saved_debs.unwrap()[0].sha256, "ab".repeat(32));
    }
    #[tokio::test]
    async fn ordinary_checker_reads_inventory_without_keeping_packages() {
        let f = Fake::default();
        response(&f, "deb-inventory", json!({"saved_debs":[]}));
        let mut h = facts();
        read(&f, &no_unit(machine()), &mut h, false, false).await;
        assert_eq!(h.saved_debs, Some(vec![]));
        assert_eq!(f.calls.lock().unwrap().len(), 1);
    }
    /// Review P229: a check's `act` only claims; a `go` whose answer is
    /// lost (it may be kept) is followed by one `cancel`, so a later
    /// submission of it reports *cancelled before start*; the fact is
    /// unavailable, never taken from anything unsealed.
    #[tokio::test]
    async fn a_lost_check_go_is_cancelled_and_the_fact_unavailable() {
        use ud_root_proto::Kind;
        let f = Fake {
            lose_go: true,
            ..Default::default()
        };
        response(&f, "deb-inventory", json!({"saved_debs":[]}));
        let mut h = facts();
        read(&f, &no_unit(machine()), &mut h, false, false).await;
        assert_eq!(h.saved_debs, None);
        assert_eq!(
            *f.kinds.lock().unwrap(),
            vec![Kind::Act, Kind::Go, Kind::Cancel]
        );
    }
    /// Signs on a test clock, waiting (the clock moves on) before it signs
    /// a `go` (a wait for the signing transaction) and after it (a wait
    /// for its commit): review P231-C1.
    struct ClockSigner {
        clock: Arc<ud_core::clock::TestClock>,
        before_go: std::time::Duration,
        after_go: std::time::Duration,
    }
    impl CheckSigner for ClockSigner {
        fn sign(
            &self,
            r: &ActRequest,
            s: &Scope<'_>,
            m: CheckMessage<'_>,
        ) -> Result<Signed, SignError> {
            use ud_core::clock::Clock;
            let go = matches!(m, CheckMessage::Go { .. });
            if go {
                self.clock.advance(self.before_go);
            }
            let key = ud_root_proto::KeyBytes(KEY);
            let signed = sign_check_message(&key, r, s, m, self.clock.now_utc());
            if go {
                self.clock.advance(self.after_go);
            }
            signed
        }
        fn now(&self) -> chrono::DateTime<chrono::Utc> {
            use ud_core::clock::Clock;
            self.clock.now_utc()
        }
    }

    /// Review P231-C1: the query's bound is absolute, on the signer's
    /// clock. When the act's answer leaves 12 s of it and signing the `go`
    /// waits 15 s (past the bound), or 5 s (leaving less than the least
    /// life), no `go` is signed; when the `go` is signed with 12 s left but
    /// its commit then waits 15 s, it is not sent. Each time the claim is
    /// cancelled, and the fact is unavailable. With no wait, the `go` goes.
    #[tokio::test]
    async fn a_wait_to_sign_never_stretches_a_check_go_past_its_bound() {
        use std::time::Duration as D;
        use ud_root_proto::Kind;
        for (before, after, sent) in [
            (D::ZERO, D::ZERO, true),
            (D::from_secs(15), D::ZERO, false),
            (D::from_secs(5), D::ZERO, false),
            (D::ZERO, D::from_secs(15), false),
        ] {
            let clock = Arc::new(ud_core::clock::TestClock::new(chrono::Utc::now()));
            let f = Fake::default();
            response(&f, "deb-inventory", json!({"saved_debs":[]}));
            let c = clock.clone();
            *f.on_act.lock().unwrap() = Some(Box::new(move || {
                c.advance(D::from_secs(QUERY_BOUND_SECS - 12))
            }));
            let signer = ClockSigner {
                clock: clock.clone(),
                before_go: before,
                after_go: after,
            };
            let mut h = facts();
            read_with(&signer, &f, &no_unit(machine()), &mut h, false, false).await;
            let kinds = f.kinds.lock().unwrap().clone();
            if sent {
                assert_eq!(kinds, vec![Kind::Act, Kind::Go], "{before:?} {after:?}");
                assert_eq!(h.saved_debs, Some(vec![]));
            } else {
                assert_eq!(kinds, vec![Kind::Act, Kind::Cancel], "{before:?} {after:?}");
                assert_eq!(h.saved_debs, None);
            }
        }
    }
    #[tokio::test]
    async fn failed_keep_keeps_fallbacks_and_inventory_still_runs() {
        let f = Fake::default();
        response(&f, "apt-keep", json!({"refused":{"code":"not_installed"}}));
        response(&f, "deb-inventory", json!({"saved_debs":[]}));
        let mut h = facts();
        let restore = h.apt_restore.clone();
        read(&f, &machine(), &mut h, false, true).await;
        assert_eq!(h.saved_debs, Some(vec![]));
        assert_eq!(h.apt_restore, restore);
    }
    #[tokio::test]
    async fn unavailable_or_wrong_package_inventory_is_never_an_empty_store() {
        for value in [
            json!({"refused":{"code":"io"}}),
            json!({"saved_debs":[{"package":"another-tool","version":"1","sha256":"ab".repeat(32)}]}),
            json!({"saved_debs":[{"package":"demo-tool","version":"1","sha256":"bad"}]}),
        ] {
            let f = Fake::default();
            response(&f, "deb-inventory", value);
            let mut h = facts();
            read(&f, &machine(), &mut h, false, false).await;
            assert!(h.saved_debs.is_none());
        }
    }
    #[tokio::test]
    async fn system_service_acquisition_supplies_wrapper_listeners_and_cgroups() {
        let f = Fake::default();
        response(
            &f,
            "service",
            json!({"service":{"unit":"demo.service","active_state":"active","sub_state":"running","control_group":"/system.slice/demo.service","listeners":[{"protocol":"tcp","address":"127.0.0.1","port":8080,"pid":101,"cgroup":"/system.slice/demo.service/child"}]}}),
        );
        let mut h = facts();
        read(&f, &machine(), &mut h, true, false).await;
        let l = h.listeners.unwrap();
        assert_eq!(l.source, "wrapper");
        assert_eq!(l.listeners[0].pids, vec![101]);
        assert_eq!(l.cgroups[0].cgroup, "/system.slice/demo.service/child");
        // PLAN Task 33 Batch 3: the read is step 8's `service` check's too.
        assert_eq!(
            h.checks.as_ref().and_then(|c| c.service.clone()),
            Some(CheckRead::Pass)
        );
        let mut h = facts();
        read(&f, &machine(), &mut h, false, false).await;
        assert!(h.listeners.is_none());
        assert_eq!(
            h.checks.as_ref().and_then(|c| c.service.clone()),
            Some(CheckRead::Pass)
        );
        assert_eq!(
            f.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.verb == "service")
                .count(),
            2
        );
    }
    #[tokio::test]
    async fn user_and_unknown_health_managers_never_query_the_system_wrapper() {
        let f = Fake::default();
        response(
            &f,
            "service",
            json!({"service":{"unit":"demo.service","active_state":"active","sub_state":"running","control_group":"/system.slice/demo.service","listeners":[]}}),
        );
        let mut m = machine();
        m.update = Update::SelfUpdate {
            install_root: "/srv/demo".into(),
        };
        for known in [true, false] {
            let mut h = facts();
            if known {
                h.paths = Some(vec![PathFact {
                    path: "/srv/demo".into(),
                    kind: PathKind::Dir,
                    uid: Some(1000),
                    mode: Some(0o755),
                    target: None,
                }]);
                // Enrolled account owning the install root: its user manager.
                h.accounts = Some(vec![AccountFact {
                    name: "update-desk".into(),
                    uid: 1000,
                }]);
            }
            read(&f, &m, &mut h, true, false).await;
            assert!(h.listeners.is_none());
        }
        assert!(f.calls.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn service_reply_for_another_unit_is_not_evidence() {
        let f = Fake::default();
        response(
            &f,
            "service",
            json!({"service":{"unit":"other.service","active_state":"inactive","sub_state":"dead","control_group":"","listeners":[]}}),
        );
        let mut h = facts();
        read(&f, &machine(), &mut h, true, false).await;
        assert!(h.listeners.is_none());
    }
    #[tokio::test]
    async fn compose_acquisition_preserves_effective_config_and_all_container_bindings() {
        let f = Fake::default();
        let mut m = machine();
        m.update = Update::Container {
            compose_file: "/srv/stack/compose.yaml".into(),
            services: vec!["web".into()],
        };
        m.health.unit = None;
        response(
            &f,
            "compose-status",
            json!({"compose":{"version":"2.33.1","services":[{"name":"web","image":"demo/web:1","build":false,"deploy_replicas":2,"scale":3,"containers":[{"id":"ab".repeat(32),"state":"exited","started_at":"2026-11-01T00:00:00Z","restart_count":0,"healthcheck":false,"image_id":format!("sha256:{}","cd".repeat(32)),"bindings":[{"host_ip":"127.0.0.1","host_port":8080,"protocol":"tcp"}]}]}]}}),
        );
        let mut h = HostFacts::default();
        read(&f, &m, &mut h, true, false).await;
        let c = h.compose.unwrap();
        assert!(c.file_root_owned && c.pull_never);
        let s = &c.services[0];
        assert_eq!(s.deploy_replicas, Some(2));
        assert_eq!(s.scale, Some(3));
        assert_eq!(s.containers[0].state, "exited");
        assert_eq!(s.containers[0].bindings[0].host_port, 8080);
        m.update = Update::Container {
            compose_file: "/srv/stack/compose.yaml".into(),
            services: vec!["other".into()],
        };
        let mut h = HostFacts::default();
        read(&f, &m, &mut h, true, false).await;
        assert!(h.compose.is_none());
    }
    /// DESIGN 15.3's reader boundary: a container item's
    /// `docker_image_digest` is read through the wrapper's sealed
    /// `compose-status`, never by the docker CLI through the control login
    /// (the fake panics on any unsigned call). Without the wrapper, or for
    /// a card that is not a container item, it is refused and nothing is
    /// sent. Two digests across the services, a reference of another
    /// repository, or no digest of the repository read nothing.
    #[tokio::test]
    async fn an_image_digest_is_read_only_through_the_wrappers_compose_read() {
        use crate::checker::{CheckTarget, CheckerDeps, installed_now_for};
        use ud_core::checker::InstalledOutcome;
        let d = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        let service = |name: &str, image: &str, digests: Vec<String>| {
            json!({"name":name,"image":image,"build":false,"containers":[],
                "image_id":d('9'),"repo_digests":digests})
        };
        let mut m = machine();
        m.installed = ud_core::machine::InstalledReader::Template(
            ud_core::templates::Template::DockerImageDigest {
                image: "demo/web".into(),
            },
        );
        m.update = Update::Container {
            compose_file: "/srv/stack/compose.yaml".into(),
            services: vec!["api".into(), "web".into()],
        };
        m.health.unit = None;
        m.health.http = None;
        async fn read(
            f: &Fake,
            m: &MachineSections,
            wrapper: bool,
            item: Option<WrapperItem<'_>>,
        ) -> InstalledOutcome {
            let host = HostSpec::local("demo-host", "Demo").unwrap();
            let http = crate::checker_fetch::CheckerHttp::new().unwrap();
            let fetch = crate::fetch::FixtureFetch::new();
            let endpoints = crate::upstream::Endpoints::default();
            let env = FixedEnv {
                path: "/usr/bin:/bin".into(),
                lang: "C.UTF-8".into(),
                home: None,
            };
            let redact = |s: &str| s.to_owned();
            let deps = CheckerDeps {
                transport: f,
                upstream: &http,
                installed_fetch: &fetch,
                endpoints: &endpoints,
                env: &env,
                timeout: Duration::from_secs(5),
                redact: &redact,
                stats: None,
                command: None,
                wrapper: wrapper.then(|| WrapperAccess {
                    signer: &Signer,
                    redactor: Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock))),
                    maintenance: None,
                }),
            };
            let target = CheckTarget::of(&host, None);
            installed_now_for(&deps, &target, m, None, item)
                .await
                .outcome
        }
        let e = enrolment();
        let item = WrapperItem {
            record_id: "demo-stack",
            rev: 1,
            enrolment: &e,
        };
        let answer = |f: &Fake, services: Vec<Value>| {
            response(
                f,
                "compose-status",
                json!({"compose":{"version":"2.35.1","services":services}}),
            );
        };
        let f = Fake::default();
        answer(
            &f,
            vec![
                service(
                    "api",
                    "demo/web:1",
                    vec![format!("docker.io/demo/web@{}", d('a'))],
                ),
                service(
                    "web",
                    "docker.io/demo/web:1",
                    vec![
                        format!("docker.io/demo/web@{}", d('a')),
                        format!("ghcr.io/demo/web@{}", d('b')),
                    ],
                ),
            ],
        );
        assert_eq!(
            read(&f, &m, true, Some(item)).await,
            InstalledOutcome::Version { version: d('a') }
        );
        assert_eq!(f.calls.lock().unwrap().len(), 1);
        assert_eq!(f.calls.lock().unwrap()[0].verb, "compose-status");
        let refused = InstalledOutcome::Failed {
            class: ud_core::checker::class::IMAGE_DIGEST_SYSTEM_CONTEXT.into(),
        };
        let mut not_container = m.clone();
        not_container.update = Update::Apt {
            packages: vec!["demo-tool".into()],
        };
        for (m, wrapper, with_item) in [
            (&m, false, true),
            (&m, true, false),
            (&not_container, true, true),
        ] {
            let f = Fake::default();
            assert_eq!(
                read(&f, m, wrapper, with_item.then_some(item)).await,
                refused
            );
            assert!(f.calls.lock().unwrap().is_empty());
            assert_eq!(*f.sent.lock().unwrap(), 0);
        }
        let failed = InstalledOutcome::Failed {
            class: "compose_read_failed".into(),
        };
        for services in [
            vec![
                service(
                    "api",
                    "demo/web:1",
                    vec![format!("docker.io/demo/web@{}", d('a'))],
                ),
                service(
                    "web",
                    "demo/web:2",
                    vec![format!("docker.io/demo/web@{}", d('c'))],
                ),
            ],
            vec![
                service(
                    "api",
                    "demo/web:1",
                    vec![format!("docker.io/demo/web@{}", d('a'))],
                ),
                service(
                    "web",
                    "demo/other:1",
                    vec![format!("docker.io/demo/other@{}", d('a'))],
                ),
            ],
            vec![
                service(
                    "api",
                    "demo/web:1",
                    vec![format!("docker.io/demo/web@{}", d('a'))],
                ),
                service(
                    "web",
                    "demo/web:1",
                    vec![format!("ghcr.io/demo/web@{}", d('a'))],
                ),
            ],
            vec![service(
                "web",
                "demo/web:1",
                vec![format!("docker.io/demo/web@{}", d('a'))],
            )],
        ] {
            let f = Fake::default();
            answer(&f, services);
            assert_eq!(read(&f, &m, true, Some(item)).await, failed);
        }
    }
    /// Audit A-M5: every v2-plugin major is read, 1.x is the old Python
    /// tool, and what does not parse is no version at all.
    #[test]
    fn compose_versions_by_major() {
        for (v, major) in [
            ("2.0.0", 2),
            ("2.29.1", 2),
            ("2.33.1+ds1-6", 2),
            ("2.40.3-desktop.1", 2),
            ("Docker Compose version v2.29.1", 2),
            ("v2.29.1", 2),
            ("5.0.0", 5),
            ("v5.0.0", 5),
            ("Docker Compose version v5.0.0", 5),
            ("1.29.2", 1),
        ] {
            assert_eq!(compose_major(v), Some(major), "{v}");
        }
        for bad in [
            "",
            "2",
            "2.0",
            "2.x.0",
            "2.0.x",
            "x.0.0",
            "-2.0.0",
            "+2.0.0",
            "2..0",
            "2.0.-1",
            "v",
            "garbage",
            "Docker Compose version",
            "99999999999.0.0",
        ] {
            assert_eq!(compose_major(bad), None, "{bad:?}");
        }
    }
    #[tokio::test]
    async fn prepared_checker_and_scheduled_paths_acquire_signed_facts() {
        for scheduled in [false, true] {
            let fake = Fake {
                ordinary: true,
                ..Default::default()
            };
            response(
                &fake,
                "apt-keep",
                json!({"kept":[{"package":"demo-tool","version":"1.0-1","result":"not_offered"}]}),
            );
            response(&fake, "deb-inventory", json!({"saved_debs":[]}));
            response(
                &fake,
                "service",
                json!({"service":{"unit":"demo.service","active_state":"inactive","sub_state":"dead","control_group":"","listeners":[]}}),
            );
            let host = HostSpec::local("demo-host", "Demo").unwrap();
            let m = machine();
            let mut table: toml::Table =
                "card_version=2\nid='demo-tool'\nname='Demo'\nkind='app'\nhost='demo-host'"
                    .parse()
                    .unwrap();
            for (name, t) in m.to_tables() {
                table.insert(name.into(), toml::Value::Table(t));
            }
            let mut input = CheckInput::new(
                &toml::to_string(&table).unwrap(),
                &host.id,
                Some((1, &enrolment())),
                Author::Owner,
                vec![],
            );
            input.evidence.upstream = Some(UpstreamRead {
                source: ud_core::evidence::ReadingSource::Desk,
                adapter: "apt_candidate".into(),
                target: "demo-tool".into(),
                bodies: vec![],
                outcome: UpstreamOutcome::Fetched {
                    version: Some("1.1-1".into()),
                    eligible: Some("1.1-1".into()),
                    releases: 1,
                    unparsed: 0,
                },
            });
            input.evidence.installed = Some(InstalledRead {
                source: ud_core::evidence::ReadingSource::Desk,
                target: "demo-tool".into(),
                program: None,
                output: String::new(),
                outcome: InstalledOutcome::Version {
                    version: "1.0-1".into(),
                },
            });
            let http = crate::checker_fetch::CheckerHttp::new().unwrap();
            let fetch = crate::fetch::FixtureFetch::new();
            let endpoints = crate::upstream::Endpoints::default();
            let env = FixedEnv::standard(None);
            let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
            let ledger = TestLedger::default();
            let deps = crate::checker::CheckerDeps {
                transport: &fake,
                upstream: &http,
                installed_fetch: &fetch,
                endpoints: &endpoints,
                env: &env,
                timeout: Duration::from_secs(1),
                redact: &|s| s.to_owned(),
                stats: None,
                command: None,
                // Review P320-C4: the scheduled path keeps only under the
                // maintenance lock.
                wrapper: Some(WrapperAccess {
                    signer: &Signer,
                    redactor,
                    maintenance: scheduled.then_some(&ledger as &dyn MaintenanceLedger),
                }),
            };
            let (_, input, result) = crate::checker::run_prepared(
                &deps,
                &host,
                crate::checker::Prepared {
                    id: 1,
                    input,
                    staged: None,
                    account_staged: Vec::new(),
                    account_machine: Default::default(),
                    scheduled,
                },
            )
            .await;
            let h = input
                .evidence
                .host
                .as_ref()
                .unwrap_or_else(|| panic!("{result:?}"));
            assert_eq!(h.saved_debs, Some(vec![]));
            assert_eq!(h.listeners.as_ref().unwrap().source, "wrapper");
            assert_eq!(
                input.parsers.get("wrapper-evidence").map(String::as_str),
                Some("1")
            );
            assert_eq!(
                fake.calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|a| a.verb == "apt-keep"),
                scheduled
            );
        }
    }
}
