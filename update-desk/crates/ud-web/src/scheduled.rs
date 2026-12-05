//! The scheduler's way to start a check: the same runner as "Run check
//! now", in the background. It can only start checks.

use std::sync::atomic::Ordering;

use async_trait::async_trait;
use ud_adapters::runner::{CheckContext, RunError, RunSummary, probe_started_check};
use ud_core::catalog::{Catalog, Record};
use ud_core::evidence::CheckOrigin;
use ud_store::{CheckHandle, CheckScope};

use crate::AppState;

pub struct ScheduledChecks(pub AppState);

#[async_trait]
impl ud_sched::CheckStarter for ScheduledChecks {
    async fn start(&self, origin: CheckOrigin) -> Result<i64, String> {
        let inner = &self.0.0;
        if inner.checks.is_none() {
            return Err("checks are not configured".into());
        }
        if inner
            .check_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("another check is already running".into());
        }
        let handle = match inner
            .store
            .begin_check(CheckScope::All, origin, inner.clock.now_utc())
        {
            Ok(h) => h,
            Err(e) => {
                inner.check_running.store(false, Ordering::SeqCst);
                return Err(e.to_string());
            }
        };
        let id = handle.check_id;
        let st = self.0.clone();
        tokio::spawn(async move {
            let inner = &st.0;
            let checks = inner.checks.as_ref().expect("checked above");
            let redact = |s: &str| inner.redactor.redact(s);
            let ctx = CheckContext {
                store: &inner.store,
                transport: checks.transport.as_ref(),
                fetch: checks.fetch.as_ref(),
                endpoints: &checks.endpoints,
                redact: &redact,
                clock: inner.clock.as_ref(),
                env: checks.env.clone(),
                probe_timeout: checks.probe_timeout,
            };
            if let Err(e) = run_whole_check(&st, &ctx, &handle).await {
                tracing::error!(error = %e, "scheduled check failed");
            }
            inner.check_running.store(false, Ordering::SeqCst);
        });
        Ok(id)
    }
}

/// With `--pi-updates`: the scheduled re-check of every version-2 card in
/// the check's catalog and scope (DESIGN 14.2 *Re-checking*), also run by
/// **Run check now** (PLAN Task 27b). Each runs the card checker again
/// under the same fetch policy: its accepted reader and adapter, and step
/// 7's facts, the apt restore material among them, so the row shows the
/// latest answer ([`ud_store::Store::latest_card_check`]). Nothing is saved
/// to the catalog and no attempt is counted.
pub(crate) async fn recheck_cards(st: &AppState, h: &CheckHandle) {
    let (catalog_rev, scope_rev) = (h.catalog_rev, h.scope_rev);
    let inner = &st.0;
    let (cat, scope) = match (
        inner.store.catalog_at(catalog_rev),
        inner.store.scope_at(scope_rev),
    ) {
        (Ok(c), Ok(s)) => (c, s),
        _ => return,
    };
    let records: Vec<&Record> = cat
        .records()
        .iter()
        .filter(|r| r.machine.is_some() && scope.in_scope(&r.id))
        .collect();
    // PLAN Task 33 Batch 2 (DESIGN 15.2.5, 15.2.7): an apt card's re-check
    // runs the wrapper's plan, which changes apt's lists and cache, so it
    // is apt maintenance: each host's apt cards are re-checked under its
    // lock, taken exclusively at the lowest priority. Every other card's
    // re-check is a read under the lock's epoch. Then the daily health run,
    // reads too. Each host's lock is waited for once in the pass.
    follow_maintenance(st).await;
    let mut waits = LockWaits::default();
    let (apt, other): (Vec<&Record>, Vec<&Record>) = records.iter().partition(|r| is_apt(r));
    recheck_records(st, catalog_rev, &cat, &other, false, Some(&mut waits)).await;
    let hosts = pass_hosts(
        apt.iter().map(|r| r.host.as_str()),
        cat.hosts().iter().map(|h| h.id.as_str()),
        |h| system_row_host(st, &cat, h),
    );
    for host in hosts {
        let mine: Vec<&Record> = apt.iter().copied().filter(|r| r.host == host).collect();
        maintain(st, catalog_rev, &cat, host, &mine, &mut waits).await;
    }
    health_run(st, &cat, &records, &mut waits, Some(h.check_id)).await;
}

/// Started check `h`, whole: its probes, then [`recheck_cards`] with its
/// health run, and only then its finish, on every path (review P411-4), so
/// the check's span covers each health result that names it.
pub(crate) async fn run_whole_check(
    st: &AppState,
    ctx: &CheckContext<'_>,
    h: &CheckHandle,
) -> Result<RunSummary, RunError> {
    let probed = probe_started_check(ctx, h).await;
    recheck_cards(st, h).await;
    ctx.store.finish_check(h, ctx.clock.now_utc())?;
    probed
}

fn system_row_host(st: &AppState, cat: &Catalog, host: &str) -> bool {
    cat.host(host).is_some_and(|h| {
        matches!(
            st.0.store.current_enrolment(h),
            Ok(Some(e)) if e.enrolment.capability.actionable_wrapper().is_some()
        )
    })
}

fn pass_hosts<'a>(
    apt: impl IntoIterator<Item = &'a str>,
    hosts: impl IntoIterator<Item = &'a str>,
    system_row: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let mut v: Vec<&str> = apt
        .into_iter()
        .chain(hosts.into_iter().filter(|h| system_row(h)))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn is_apt(r: &Record) -> bool {
    matches!(
        r.machine.as_ref().map(|m| &m.update),
        Some(ud_core::machine::Update::Apt { .. })
    )
}

/// How long one scheduled pass waits for a host's lock, in all, for its apt
/// maintenance and its reads (**designer's call**), and how often it
/// looks.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const LOCK_POLL: std::time::Duration = std::time::Duration::from_secs(5);

/// How many times one read is run again after it was overlapped.
const READ_ATTEMPTS: usize = 5;

/// One scheduled pass's waits on host locks: each host's lock is waited
/// for once, at most [`LOCK_WAIT`] from the pass's first wait on it; a
/// quarantined holder is not waited for at all (it keeps the lock until
/// the owner's recovery decision, DESIGN 15.2.5).
#[derive(Default)]
pub(crate) struct LockWaits {
    deadlines: std::collections::HashMap<String, std::time::Instant>,
    /// Locks kept by maintenance this pass left unresolved (review
    /// P321-C1): not waited for.
    kept: std::collections::HashSet<String>,
}

impl LockWaits {
    /// Waits one poll for `key`: `false` when it is not worth waiting
    /// (quarantined, the store unreadable, or this pass's wait is over).
    async fn wait(&mut self, st: &AppState, key: &str) -> bool {
        // Review P321-C1: a lock kept by unresolved maintenance is ended
        // only by the follower; nothing waits for it.
        if self.kept.contains(key) || st.0.store.maintenance_left(key).unwrap_or(true) {
            return false;
        }
        match st.0.store.lock_holder(key) {
            Ok(Some((_, true))) | Err(_) => return false,
            Ok(_) => {}
        }
        let deadline = *self
            .deadlines
            .entry(key.to_owned())
            .or_insert_with(|| std::time::Instant::now() + LOCK_WAIT);
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(LOCK_POLL).await;
        true
    }
}

/// Admits a read of `key` (DESIGN 15.2.5), waiting while an exclusive
/// operation holds the lock or drains it: the read's id, or `None` when it
/// was not admitted in this pass.
async fn admit(st: &AppState, waits: &mut LockWaits, key: &str) -> Option<String> {
    loop {
        let id = ud_adapters::root::RequestId::random().ok()?;
        match st
            .0
            .store
            .admit_read(id.as_str(), key, st.0.clock.now_utc())
        {
            Ok(Some(_)) => return Some(id.as_str().to_owned()),
            Ok(None) => {
                if !waits.wait(st, key).await {
                    tracing::info!(%key, "read left for the next check: the host is busy");
                    return None;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, %key, "read not admitted");
                return None;
            }
        }
    }
}

/// Takes `key` for apt maintenance (DESIGN 15.2.5): unless it must wait,
/// first the drain (no read admitted; those in flight get up to
/// [`ud_store::DRAIN_SECS`] to end, a later one overlapped by the epoch the
/// maintenance raises), then the lock. `Ok(false)`: not taken now.
async fn take_for_maintenance(st: &AppState, key: &str) -> Result<bool, ud_store::StoreError> {
    let s = &st.0.store;
    if s.maintenance_blocked(key)? {
        return Ok(false);
    }
    s.begin_drain(key, st.0.clock.now_utc())?;
    let until = std::time::Instant::now()
        + std::time::Duration::from_secs(ud_store::DRAIN_SECS.unsigned_abs());
    while s.reads_in_flight(key)? > 0 && std::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let taken = s.begin_maintenance(key, st.0.clock.now_utc())?;
    if !taken {
        s.end_drain(key)?;
    }
    Ok(taken)
}

/// Ends read `id`: whether it may be published.
fn published(st: &AppState, id: &str) -> bool {
    match st.0.store.end_read(id) {
        Ok(ud_store::ReadEnd::Published) => true,
        Ok(ud_store::ReadEnd::Overlapped) => {
            tracing::info!(read = %id, "read overlapped: discarded, run again once released");
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, read = %id, "read not ended");
            false
        }
    }
}

/// Re-checks `records` (apt cards of `host`, perhaps none) with the
/// wrapper's plan, and reads the host's system packages vector, under the
/// host's lock as apt maintenance; a lock that stays held past this pass's
/// wait, or is quarantined, leaves them for the next check.
async fn maintain(
    st: &AppState,
    catalog_rev: i64,
    cat: &Catalog,
    host: &str,
    records: &[&Record],
    waits: &mut LockWaits,
) {
    let key = ud_core::machine::machine_lock_key(host);
    loop {
        match take_for_maintenance(st, &key).await {
            Ok(true) => break,
            Ok(false) => {
                if !waits.wait(st, &key).await {
                    tracing::info!(%host, "apt maintenance left for the next check: the host is busy");
                    return;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, %host, "apt maintenance not started");
                return;
            }
        }
    }
    if !records.is_empty() {
        recheck_records(st, catalog_rev, cat, records, true, None).await;
    }
    read_system_vector(st, catalog_rev, cat, host).await;
    if !end_maintenance(st, &key) {
        waits.kept.insert(key);
    }
}

async fn read_system_vector(st: &AppState, catalog_rev: i64, cat: &Catalog, host: &str) {
    use ud_adapters::checker_root::SystemVectorRead;
    let inner = &st.0;
    let Some(checks) = inner.checks.as_ref() else {
        return;
    };
    let Some(h) = cat.host(host) else {
        return;
    };
    let Ok(Some(e)) = inner.store.current_enrolment(h) else {
        return;
    };
    if e.enrolment.capability.actionable_wrapper().is_none() {
        return;
    }
    let ledger = StoreLedger(st, Some((catalog_rev, cat)));
    let access = ud_adapters::checker_root::WrapperAccess {
        signer: st,
        redactor: inner.redactor.clone(),
        maintenance: Some(&ledger as &dyn ud_adapters::checker_root::MaintenanceLedger),
    };
    match ud_adapters::checker_root::system_vector(
        &access,
        checks.transport.as_ref(),
        h,
        (e.rev, &e.enrolment),
    )
    .await
    {
        Ok(read) => {
            let now = inner.clock.now_utc();
            let recorded = match read {
                SystemVectorRead::Usable(v) => {
                    inner.store.record_system_vector(host, e.rev, &v, now)
                }
                SystemVectorRead::Unusable(why) => inner
                    .store
                    .record_unusable_system_vector(host, e.rev, &why, now),
                SystemVectorRead::NotDebian => match inner.store.latest_system_vector(host) {
                    Ok(Some(_)) => inner.store.record_unusable_system_vector(
                        host,
                        e.rev,
                        "the host's /etc/os-release no longer says Debian",
                        now,
                    ),
                    Ok(None) => return,
                    Err(err) => Err(err),
                },
            };
            if let Err(err) = recorded {
                tracing::warn!(error = %err, %host, "the host's package vector was not recorded");
            }
        }
        Err(why) => {
            tracing::warn!(%host, %why, "the host's package vector was not read");
            let usable = matches!(
                inner.store.latest_system_vector(host),
                Ok(Some(v)) if v.unusable.is_none()
            );
            if usable {
                let mut reason = format!("the host's packages could not be read: {why}");
                let mut end = reason.len().min(300);
                while !reason.is_char_boundary(end) {
                    end -= 1;
                }
                reason.truncate(end);
                if let Err(err) = inner.store.record_unusable_system_vector(
                    host,
                    e.rev,
                    &reason,
                    inner.clock.now_utc(),
                ) {
                    tracing::warn!(error = %err, %host, "the host's package vector was not recorded");
                }
            }
        }
    }
}

/// Ends apt maintenance on `key`, which keeps the lock while one of its
/// requests is not known to have ended (review P320-C1).
fn end_maintenance(st: &AppState, key: &str) -> bool {
    match st.0.store.end_maintenance(key) {
        Ok(true) => true,
        Ok(false) => {
            tracing::warn!(%key,
                "apt maintenance keeps the host's lock: a request of it is not known to have \
                 ended; the desk follows it");
            false
        }
        Err(e) => {
            tracing::error!(error = %e, %key, "apt maintenance could not be ended");
            false
        }
    }
}

/// Review P320-C1: the store's ledger of apt maintenance's requests.
/// Review P322-C2: with the check's own catalog snapshot, whose host card
/// (connection) each request is sent through and recorded with.
struct StoreLedger<'a>(&'a AppState, Option<(i64, &'a Catalog)>);

impl ud_adapters::checker_root::MaintenanceLedger for StoreLedger<'_> {
    fn started(
        &self,
        id: &str,
        verb: &str,
        (host_id, record_id, check_id, rev): ud_adapters::checker_root::CheckIds<'_>,
    ) -> Result<(), String> {
        let i = &self.0.0;
        // Review P321-C3 and P322-C2: what following it needs, recorded
        // with it: the check's own catalog revision and that revision's
        // connection identity of the host.
        let (catalog_rev, cat) = self.1.ok_or("no catalog snapshot")?;
        let connection = cat
            .trust_context(host_id)
            .ok_or("the check's catalog has no such host")?;
        let slot = i
            .store
            .host_request_key(host_id)
            .map_err(|e| e.to_string())?
            .ok_or("the host has no request key")?;
        i.store
            .maintenance_request_started(
                &ud_store::NewRequest {
                    request_id: id,
                    host_id,
                    record_id,
                    check_id,
                    enrolment_rev: rev,
                    verb,
                    catalog_rev,
                    connection: &connection,
                    key_slot: slot.slot.as_str(),
                },
                i.clock.now_utc(),
            )
            .map_err(|e| e.to_string())
    }

    fn ended(&self, id: &str) {
        let i = &self.0.0;
        if let Err(e) = i.store.maintenance_request_ended(id, i.clock.now_utc()) {
            tracing::error!(error = %e, request = %id, "a maintenance request's end could not be recorded");
        }
    }
}

/// Review P320-C1, P321-C2 and C3: follows the requests of apt
/// maintenance its holder (or a desk restart) left not known to have
/// ended. Each is followed from what it recorded (its catalog revision's
/// host card, its enrolment revision, its request key), whatever the card
/// or the enrolment is now, and only while the machine's host key and the
/// request key are the ones it recorded. A sealed `status` that shows it
/// ended closes it; one that shows it claimed, or unknown, is answered
/// with a sealed `cancel`, and only that `cancel`'s answer (*cancelled
/// before start*, or ended) closes it. Maintenance whose requests have all
/// ended releases its lock. Run at the desk's start and before each pass.
pub(crate) async fn follow_maintenance(st: &AppState) {
    let i = &st.0;
    let Some(checks) = i.checks.as_ref() else {
        return;
    };
    let Ok(left) = i.store.left_maintenance_requests() else {
        return;
    };
    for r in left {
        match follow_one(st, checks.transport.as_ref(), &r).await {
            Ok(true) => StoreLedger(st, None).ended_now(&r.request_id),
            Ok(false) => {}
            Err(why) => tracing::warn!(request = %r.request_id, %why,
                "a left maintenance request cannot be followed now; its lock stays"),
        }
    }
    match i.store.end_left_maintenance() {
        Ok(n) if n > 0 => tracing::info!(n, "left apt maintenance ended: its requests have ended"),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "left apt maintenance could not be ended"),
    }
}

/// One left request: `true` once its end, or its bar, is proven.
async fn follow_one(
    st: &AppState,
    transport: &dyn ud_adapters::transport::Transport,
    r: &ud_store::LeftRequest,
) -> Result<bool, String> {
    let i = &st.0;
    if r.host_key.is_some() && r.current_host_key != r.host_key {
        return Err("the host now answers as another machine".into());
    }
    let slot = i
        .store
        .host_request_key(&r.host_id)
        .map_err(|e| e.to_string())?
        .ok_or("the host has no request key")?;
    if slot.slot.as_str() != r.key_slot {
        return Err("the host's request key changed since the request".into());
    }
    let host = i
        .store
        .catalog_at(r.catalog_rev)
        .map_err(|e| e.to_string())?
        .host(&r.host_id)
        .cloned()
        .ok_or("the request's catalog revision has no such host")?;
    let e = i
        .store
        .host_enrolment_rev(&r.host_id, r.enrolment_rev)
        .map_err(|e| e.to_string())?
        .ok_or("the request's enrolment revision is not stored")?;
    // Review P322-C2: the host key it was sent under is the one the app's
    // known_hosts still pins (the host's current enrolment's).
    let now_key = i
        .store
        .host_enrolment(&r.host_id)
        .map_err(|e| e.to_string())?
        .map(|c| c.enrolment.host_key);
    if now_key.as_ref() != Some(&e.enrolment.host_key) {
        return Err("the host was re-enrolled under another host key since the request".into());
    }
    let id = ud_adapters::root::RequestId::parse(&r.request_id).ok_or("a bad request id")?;
    let ids = (
        r.host_id.as_str(),
        r.record_id.as_str(),
        r.check_id.as_str(),
        r.enrolment_rev,
    );
    let send = |cancel: bool| {
        let signed = st
            .with_request_key(&r.host_id, |key| {
                ud_adapters::checker_root::sign_follow(
                    key,
                    cancel,
                    &id,
                    ids,
                    &e.enrolment.capability,
                    i.clock.now_utc(),
                )
            })
            .map_err(|e| format!("{e:?}"))
            .and_then(|s| s.map_err(|e| e.to_string()));
        let host = host.clone();
        async move {
            let signed = signed?;
            let mut log = ud_adapters::root::OutputLog::new(st.0.redactor.clone());
            ud_adapters::root::send(transport, &host, &signed, &mut log, &st.0.redactor)
                .await
                .map(|reply| reply.state)
                .map_err(|e| e.to_string())
        }
    };
    let state = send(false).await?;
    let (ended, barrable) = ud_adapters::checker_root::follow_state(state);
    if ended {
        return Ok(true);
    }
    if !barrable {
        return Ok(false);
    }
    let after = send(true).await?;
    Ok(ud_adapters::checker_root::follow_state(after).0)
}

impl StoreLedger<'_> {
    fn ended_now(&self, id: &str) {
        ud_adapters::checker_root::MaintenanceLedger::ended(self, id);
    }
}

/// The daily health run (DESIGN 15.2.7): each tracked system item's
/// health unit, read through the wrapper as a read under its host's lock
/// (DESIGN 15.2.5). A read overlapped by an exclusive operation is
/// discarded and run again once the lock is released; only a published
/// failure marks the row *Not working since …*. Nothing runs by itself.
/// `check_id`: the full check the run is part of, recorded with each
/// result; `None` for a row's Re-check.
async fn health_run(
    st: &AppState,
    cat: &Catalog,
    records: &[&Record],
    waits: &mut LockWaits,
    check_id: Option<i64>,
) {
    let inner = &st.0;
    let Some(checks) = inner.checks.as_ref() else {
        return;
    };
    for r in records {
        let Some(m) = r.machine.as_ref() else {
            continue;
        };
        // PLAN Task 33 Batch 3: the card's `service` and `process` checks.
        if m.health.unit.is_none() && m.health.process.is_none() {
            continue;
        }
        if !matches!(m.update, ud_core::machine::Update::Apt { .. }) {
            continue;
        }
        let Some(host) = cat.host(&r.host) else {
            continue;
        };
        let Ok(Some(e)) = inner.store.current_enrolment(host) else {
            continue;
        };
        let key = ud_core::machine::machine_lock_key(&r.host);
        for _ in 0..READ_ATTEMPTS {
            let Some(read) = admit(st, waits, &key).await else {
                break;
            };
            let access = ud_adapters::checker_root::WrapperAccess {
                signer: st,
                redactor: inner.redactor.clone(),
                maintenance: None,
            };
            let reads = ud_adapters::checker_root::health_checks(
                &access,
                checks.transport.as_ref(),
                host,
                &r.id,
                m,
                (e.rev, &e.enrolment),
            )
            .await;
            // A read that failed finds nothing: never *Not working*. It is
            // tried again after a pause (**designer's call**).
            if let Some(why) = reads.unavailable() {
                let _ = published(st, &read);
                tracing::warn!(record = %r.id, %why, "health read found nothing; trying again");
                tokio::time::sleep(LOCK_POLL).await;
                continue;
            }
            let judged = |c: &Option<ud_core::checker::CheckRead>| {
                c.as_ref().map(|r| match r {
                    ud_core::checker::CheckRead::Pass => serde_json::json!({"ok": true}),
                    ud_core::checker::CheckRead::Fail { reason }
                    | ud_core::checker::CheckRead::Unavailable { reason } => {
                        serde_json::json!({"ok": false, "reason": reason})
                    }
                })
            };
            let detail = serde_json::json!({
                "unit": m.health.unit,
                "service": judged(&reads.service),
                "process": judged(&reads.process),
            });
            // Review P324-C7: published only if the read's epoch still holds,
            // in the transaction that records it.
            match inner.store.end_read_with_health(
                &read,
                &r.id,
                &r.host,
                reads.ok(),
                &detail,
                inner.clock.now_utc(),
                check_id,
            ) {
                Ok(ud_store::ReadEnd::Published) => {}
                Ok(ud_store::ReadEnd::Overlapped) => {
                    tracing::info!(read = %read, "health read overlapped: discarded, run again");
                    continue;
                }
                Err(e) => {
                    tracing::warn!(error = %e, record = %r.id, "health result not recorded");
                }
            }
            break;
        }
    }
}

/// A row's **Re-check** (PLAN Task 27b part 2): the same re-check of one
/// version-2 card, `record`, in `cat`. The caller has checked that it is a
/// version-2 card in the saved scope. An apt card's re-check runs the
/// wrapper's plan as apt maintenance under its host's lock (PLAN Task 33
/// Batch 2); while the lock is busy, it re-checks without the plan, as a
/// read. Every other card's re-check is a read (DESIGN 15.2.5). Then the
/// card's health run, as the full check's (review P409), so a service
/// that works again is no longer *Not working*.
pub(crate) async fn recheck_card(st: &AppState, catalog_rev: i64, cat: &Catalog, record: &Record) {
    let mut waits = LockWaits::default();
    let mut maintained = false;
    if is_apt(record) {
        let key = ud_core::machine::machine_lock_key(&record.host);
        if let Ok(true) = take_for_maintenance(st, &key).await {
            recheck_records(st, catalog_rev, cat, &[record], true, None).await;
            read_system_vector(st, catalog_rev, cat, &record.host).await;
            end_maintenance(st, &key);
            maintained = true;
        }
    }
    if !maintained {
        recheck_records(st, catalog_rev, cat, &[record], false, Some(&mut waits)).await;
    }
    health_run(st, cat, &[record], &mut waits, None).await;
}

/// Re-checks each of `records` (version-2 cards of `cat`), stored with
/// origin `scheduled`. `plan`: the check runs the wrapper's apt plan (PLAN
/// Task 33 Batch 1), only under apt maintenance. `reads`: each check is a
/// read under its host's lock epoch (PLAN Task 33 Batch 2; DESIGN 15.2.5):
/// admitted only while no exclusive operation holds or drains the lock,
/// and if one took it meanwhile, the result is discarded (the check is
/// abandoned, so the row keeps its answer) and the check runs again.
async fn recheck_records(
    st: &AppState,
    catalog_rev: i64,
    cat: &Catalog,
    records: &[&Record],
    plan: bool,
    mut reads: Option<&mut LockWaits>,
) {
    let inner = &st.0;
    let (Some(http), Some(checks)) = (inner.pi_updates.as_ref(), inner.checks.as_ref()) else {
        return;
    };
    let redactor = inner.redactor.clone();
    let redact = move |s: &str| redactor.redact(s);
    let ledger = StoreLedger(st, Some((catalog_rev, cat)));
    let pin = crate::pi_runs::desk_pin(st);
    let commands = crate::command_checks::DeskCommands {
        store: &inner.store,
        env: &checks.env,
        pin: &pin,
        desk_machine: ud_store::desk_machine_id(),
    };
    let deps = ud_adapters::checker::CheckerDeps {
        transport: checks.transport.as_ref(),
        upstream: http.as_ref(),
        installed_fetch: checks.fetch.as_ref(),
        endpoints: &checks.endpoints,
        env: &checks.env,
        timeout: checks.probe_timeout,
        redact: &redact,
        stats: None,
        command: Some(&commands),
        wrapper: Some(ud_adapters::checker_root::WrapperAccess {
            signer: st,
            redactor: st.0.redactor.clone(),
            // Review P320-C4: maintenance verbs only under the lock.
            maintenance: plan
                .then_some(&ledger as &dyn ud_adapters::checker_root::MaintenanceLedger),
        }),
    };
    for r in records.iter().filter(|r| r.machine.is_some()) {
        let Some(host) = cat.host(&r.host) else {
            continue;
        };
        let key = ud_core::machine::machine_lock_key(&r.host);
        for _ in 0..READ_ATTEMPTS {
            let read = match reads.as_deref_mut() {
                Some(w) => match admit(st, w, &key).await {
                    Some(id) => Some(id),
                    None => break,
                },
                None => None,
            };
            let author = ud_core::checker::Author::of(r);
            let text = r.to_toml();
            let now = inner.clock.now_utc();
            let prepared = match ud_adapters::checker::prepare(
                &inner.store,
                host,
                &text,
                ud_store::CardCheckOrigin::Scheduled,
                author,
                now,
            ) {
                Ok(Ok(p)) => p,
                Ok(Err(refusal)) => {
                    tracing::warn!(refusal = ?refusal, record = %r.id, "card re-check not claimed");
                    if let Some(id) = &read {
                        published(st, id);
                    }
                    break;
                }
                Err(e) => {
                    tracing::warn!(error = %e, record = %r.id, "scheduled card re-check not started");
                    if let Some(id) = &read {
                        published(st, id);
                    }
                    break;
                }
            };
            let (id, input, result) =
                ud_adapters::checker::run_prepared(&deps, host, prepared).await;
            let stored = ud_adapters::checker::input_json(&input);
            // Review P325-C5: a re-check that ran as a read ends the read and
            // is saved, or abandoned, in one transaction with its epoch check.
            let saved = match &read {
                Some(read) => inner
                    .store
                    .finish_card_check_read(
                        read,
                        id,
                        &stored,
                        &result,
                        ud_store::OnPass::Nothing,
                        &text,
                        inner.clock.now_utc(),
                    )
                    .map(|(end, _)| end),
                None => inner
                    .store
                    .finish_card_check(
                        id,
                        &stored,
                        &result,
                        ud_store::OnPass::Nothing,
                        &text,
                        inner.clock.now_utc(),
                    )
                    .map(|_| ud_store::ReadEnd::Published),
            };
            match saved {
                Ok(ud_store::ReadEnd::Published) => {}
                Ok(ud_store::ReadEnd::Overlapped) => {
                    tracing::info!(record = %r.id, "re-check overlapped: abandoned, run again");
                    continue;
                }
                Err(e) => {
                    // The transaction rolled back: the read is still in
                    // flight, and is ended now.
                    if let Some(read) = &read {
                        let _ = inner.store.end_read(read);
                    }
                    tracing::warn!(error = %e, record = %r.id, "scheduled card re-check not recorded");
                }
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_system_row_host_is_maintained_without_an_apt_card() {
        let hosts = super::pass_hosts(["demo-b", "demo-b"], ["demo-a", "demo-b", "demo-c"], |h| {
            h == "demo-a"
        });
        assert_eq!(hosts, ["demo-a", "demo-b"]);
    }
}
