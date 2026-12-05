//! The check runner (DESIGN 3.5): one `begin_check`, then every in-scope
//! record's probes with bounded parallelism (4 per host). A failure becomes
//! that row's observation and affects nothing else. Raw output is redacted
//! before it is stored.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::Semaphore;
use ud_core::catalog::{Catalog, Kind, Record, UpstreamAdapter};
use ud_core::clock::Clock;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState, ReadingSource};
use ud_core::templates::{ProbeRegistry, Template};
use ud_store::{CheckHandle, CheckScope, ReleaseNote, Store, StoreError, spec_hash};

use crate::fetch::HttpFetch;
use crate::probes::{ProbeOutcome, probe_http_json, probe_installed};
use crate::transport::{FixedEnv, Transport};
use crate::upstream::{Endpoints, NOTE_MAX_BYTES, UpstreamResult, fetch_upstream};

pub const PER_HOST_PARALLELISM: usize = 4;
pub const UPSTREAM_PARALLELISM: usize = 8;

pub struct CheckContext<'a> {
    pub store: &'a Store,
    pub transport: &'a dyn Transport,
    pub fetch: &'a dyn HttpFetch,
    pub endpoints: &'a Endpoints,
    /// Applied to raw output and targets before anything is stored.
    pub redact: &'a (dyn Fn(&str) -> String + Send + Sync),
    pub clock: &'a dyn Clock,
    pub env: FixedEnv,
    pub probe_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    pub check_id: i64,
    pub started_seq: i64,
    pub observations: usize,
    /// `(record, reason)` for records the check refused to probe.
    pub refused: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn selected(r: &Record, scope: &CheckScope) -> bool {
    match scope {
        CheckScope::All => true,
        CheckScope::Records(ids) => ids.iter().any(|i| i == &r.id),
        CheckScope::Host(h) => &r.host == h,
    }
}

fn checkable(kind: Kind) -> bool {
    matches!(kind, Kind::App | Kind::Component | Kind::OsPackages)
}

struct Outcome {
    observations: usize,
    refused: Option<(String, String)>,
}

impl CheckContext<'_> {
    /// Redacts every externally derived field. A version or release that
    /// needed redaction is dropped rather than stored in redacted form, so it
    /// can never be compared as if it were a version.
    fn sanitize(&self, o: &mut NewObservation) {
        let red = |s: &str| (self.redact)(s);
        if let Some(v) = &o.parsed_version
            && red(v) != *v
        {
            o.parsed_version = None;
            if o.axis == Axis::Installed {
                o.state = ObsState::Unknown;
            }
            o.error_class = Some("redacted_version".into());
        }
        let before: usize = o.releases.iter().map(|r| 1 + r.tags.len()).sum();
        o.releases.retain(|r| red(&r.version) == r.version);
        for r in &mut o.releases {
            r.tags.retain(|t| red(t) == *t);
        }
        let after: usize = o.releases.iter().map(|r| 1 + r.tags.len()).sum();
        if after != before {
            // Incomplete release data must not support any comparison.
            o.releases.clear();
            o.state = ObsState::FetchFailed;
            o.error_class = Some("redacted_release".into());
        }
        o.observed_path = o.observed_path.as_deref().map(red);
        o.error_class = o.error_class.as_deref().map(red);
        o.target = red(&o.target);
        o.adapter = red(&o.adapter);
    }

    fn store_obs(
        &self,
        h: &CheckHandle,
        mut o: NewObservation,
        raw: &[u8],
        source: ReadingSource,
    ) -> Result<(), StoreError> {
        if !raw.is_empty() {
            let redacted = (self.redact)(&String::from_utf8_lossy(raw));
            o.raw_sha256 = Some(self.store.put_evidence(redacted.as_bytes())?);
        }
        self.sanitize(&mut o);
        o.finished_at = self.clock.now_utc();
        self.store.append_observation(h, o, source).map(drop)
    }

    fn probe_obs(&self, r: &Record, adapter: &str, p: ProbeOutcome) -> (NewObservation, Vec<u8>) {
        let mut o = NewObservation::new(&r.id, Axis::Installed, p.state, self.clock.now_utc());
        o.adapter = adapter.to_owned();
        o.target = p.target;
        o.parsed_version = p.version;
        o.observed_path = p.observed_path;
        o.error_class = p.error_class;
        o.os = p.os;
        (o, p.raw)
    }

    /// Keeps the release text a successful fetch brought, for the
    /// assistant to read as untrusted data (`ud_release_notes_get`; PLAN
    /// Task 20). Each text is redacted whole, then cut, so a key across the
    /// cut is still found (review P61-C1). What the fetch brought replaces
    /// what its source gave before; a failed fetch changes nothing (review
    /// P61-C2). A version that needed redaction is not a version, and is
    /// skipped.
    fn cache_notes(
        &self,
        r: &Record,
        adapter: &UpstreamAdapter,
        u: &UpstreamResult,
    ) -> Result<(), StoreError> {
        let Some(source) = adapter.notes_source() else {
            return Ok(());
        };
        if u.state != ObsState::Fetched {
            return Ok(());
        }
        let red = |s: &str| (self.redact)(s);
        let now = self.clock.now_utc();
        let notes: Vec<ReleaseNote> = u
            .notes
            .iter()
            .filter(|n| red(&n.version) == n.version)
            .map(|n| {
                let body = red(&n.body);
                let mut cut = body.len().min(NOTE_MAX_BYTES);
                while !body.is_char_boundary(cut) {
                    cut -= 1;
                }
                ReleaseNote {
                    record_id: r.id.clone(),
                    source: source.clone(),
                    version: n.version.clone(),
                    url: red(n.url.as_deref().unwrap_or(&u.target)),
                    body: body[..cut].to_owned(),
                    fetched_at: now,
                }
            })
            .collect();
        self.store.replace_release_notes(&r.id, &source, &notes)
    }

    fn upstream_obs(
        &self,
        r: &Record,
        axis: Axis,
        adapter: &str,
        u: UpstreamResult,
    ) -> (NewObservation, Vec<u8>) {
        let mut o = NewObservation::new(&r.id, axis, u.state, self.clock.now_utc());
        o.adapter = adapter.to_owned();
        o.target = u.target;
        o.error_class = u.error_class;
        if axis == Axis::Upstream && u.state == ObsState::Fetched {
            o.releases = u.releases;
        }
        (o, u.raw)
    }

    async fn check_record(
        &self,
        cat: &Catalog,
        r: &Record,
        h: &CheckHandle,
        host_slots: &HashMap<String, Semaphore>,
        fetch_slots: &Semaphore,
    ) -> Result<Outcome, StoreError> {
        // Review P298-C7: a record bound to an enrolled account is read as
        // that account only once Part 2's routes move (Batch 4); never
        // through the host's own login meanwhile.
        if let Some(a) = &r.account {
            return Ok(Outcome {
                observations: 0,
                refused: Some((
                    r.id.clone(),
                    format!(
                        "this record is bound to the enrolled account {a}, whose reads arrive \
                         with Part 2's routes"
                    ),
                )),
            });
        }
        // Run only the probes this check's catalog revision fingerprinted:
        // this build's rendering must still match what the store recorded.
        let reg = ProbeRegistry::builtin();
        for axis in [Axis::Installed, Axis::Upstream, Axis::Notes] {
            let expected = cat.probe_spec(r, axis, &reg).map(|s| spec_hash(&s));
            if expected != self.store.probe_hash(h.catalog_rev, &r.id, axis)? {
                return Ok(Outcome {
                    observations: 0,
                    refused: Some((
                        r.id.clone(),
                        "the probe definition changed since this check started".into(),
                    )),
                });
            }
        }
        let mut n = 0;
        let mut refused = None;
        if let Some(t) = &r.installed {
            if t.is_custom() && h.origin == CheckOrigin::Assistant {
                return Ok(Outcome {
                    observations: 0,
                    refused: Some((
                        r.id.clone(),
                        "custom commands are never run by assistant re-checks".into(),
                    )),
                });
            }
            // Trust is bound to the execution context it was given for.
            let stale = matches!(t, Template::Custom(cc)
                if cc.trusted_for() != cat.trust_context(&r.host).as_deref());
            let through_login = ReadingSource::Transport {
                wrapperless_policy_rev: None,
            };
            let system_refusal = t.system_context_refusal();
            let (o, raw, source) = match t {
                _ if stale => {
                    refused = Some((
                        r.id.clone(),
                        "the custom command's host or account changed since it was trusted".into(),
                    ));
                    let mut o = NewObservation::new(
                        &r.id,
                        Axis::Installed,
                        ObsState::Unknown,
                        self.clock.now_utc(),
                    );
                    o.adapter = t.name().to_owned();
                    o.error_class = Some("custom_trust_stale".into());
                    (o, Vec::new(), ReadingSource::Desk)
                }
                _ if system_refusal.is_some() => {
                    let (class, why) = system_refusal.unwrap_or_default();
                    refused = Some((r.id.clone(), why.into()));
                    let mut o = NewObservation::new(
                        &r.id,
                        Axis::Installed,
                        ObsState::Unknown,
                        self.clock.now_utc(),
                    );
                    o.adapter = t.name().to_owned();
                    o.error_class = Some(class.into());
                    (o, Vec::new(), ReadingSource::Desk)
                }
                Template::HttpJsonVersion { url, pointer } => {
                    let _slot = fetch_slots.acquire().await;
                    let (o, raw) = self.probe_obs(
                        r,
                        t.name(),
                        probe_http_json(self.fetch, url, pointer).await,
                    );
                    // A desk-side fetch: never through the host's login.
                    (o, raw, ReadingSource::Desk)
                }
                _ => match cat.host(&r.host) {
                    Some(host) => {
                        let _slot = match host_slots.get(&host.id) {
                            Some(s) => Some(s.acquire().await),
                            None => None,
                        };
                        let rendered = ud_core::templates::render(t, &reg);
                        let file_read = matches!(
                            rendered,
                            Ok(ud_core::templates::Rendered::FileRead { .. }
                                | ud_core::templates::Rendered::AptEvidence { .. })
                        );
                        let p = if file_read {
                            // File-based: through the read helper staged on
                            // the host, if any (DESIGN 3.7.0).
                            let staged = self
                                .store
                                .read_helper(&host.id)?
                                .as_ref()
                                .and_then(crate::helper::StagedHelper::from_row);
                            if let Template::AptUpdates { .. } = t {
                                crate::apt::probe(
                                    host,
                                    t,
                                    staged,
                                    self.transport,
                                    &self.env,
                                    self.probe_timeout,
                                    self.clock.now_utc(),
                                )
                                .await
                            } else {
                                crate::readers::probe(
                                    host,
                                    t,
                                    staged,
                                    self.transport,
                                    &self.env,
                                    self.probe_timeout,
                                )
                                .await
                            }
                        } else {
                            probe_installed(
                                host,
                                t,
                                &reg,
                                self.transport,
                                &self.env,
                                self.probe_timeout,
                            )
                            .await
                        };
                        let (o, raw) = self.probe_obs(r, t.name(), p);
                        (o, raw, through_login)
                    }
                    None => {
                        let mut o = NewObservation::new(
                            &r.id,
                            Axis::Installed,
                            ObsState::Unknown,
                            self.clock.now_utc(),
                        );
                        o.error_class = Some("unknown_host".into());
                        (o, Vec::new(), ReadingSource::Desk)
                    }
                },
            };
            // Stored with its durable class in one transaction (P304-C2).
            self.store_obs(h, o, &raw, source)?;
            n += 1;
        }
        // Notes from a source the record no longer uses go (review P61-C2).
        self.store
            .retain_release_note_sources(&r.id, &r.notes_sources())?;
        if let Some(up) = &r.upstream {
            let u = {
                let _slot = fetch_slots.acquire().await;
                fetch_upstream(&up.adapter, self.fetch, self.endpoints).await
            };
            self.cache_notes(r, &up.adapter, &u)?;
            let (o, raw) = self.upstream_obs(r, Axis::Upstream, up.adapter.name(), u);
            // `fetch_upstream` takes no transport: the reader is the
            // desk's own fetch (review P305-C1).
            self.store_obs(h, o, &raw, ReadingSource::Desk)?;
            n += 1;
        }
        if let Some(notes) = &r.notes {
            let u = {
                let _slot = fetch_slots.acquire().await;
                fetch_upstream(notes, self.fetch, self.endpoints).await
            };
            self.cache_notes(r, notes, &u)?;
            let (o, raw) = self.upstream_obs(r, Axis::Notes, notes.name(), u);
            // `fetch_upstream` takes no transport: the reader is the
            // desk's own fetch (review P305-C1).
            self.store_obs(h, o, &raw, ReadingSource::Desk)?;
            n += 1;
        }
        Ok(Outcome {
            observations: n,
            refused,
        })
    }
}

/// Starts a check under the current catalog and saved scope, probes every
/// selected record and returns a summary.
pub async fn run_check(
    ctx: &CheckContext<'_>,
    scope: CheckScope,
    origin: CheckOrigin,
) -> Result<RunSummary, RunError> {
    let h = ctx.store.begin_check(scope, origin, ctx.clock.now_utc())?;
    run_started_check(ctx, &h).await
}

/// Probes the records of an already started check, using the catalog and
/// scope revisions recorded in its handle, and finishes it.
pub async fn run_started_check(
    ctx: &CheckContext<'_>,
    h: &CheckHandle,
) -> Result<RunSummary, RunError> {
    let probed = probe_started_check(ctx, h).await;
    ctx.store.finish_check(h, ctx.clock.now_utc())?;
    probed
}

/// [`run_started_check`] without finishing the check: the caller finishes
/// it once everything the check covers is done, on every path (review
/// P411-4: a check's health run is part of it).
pub async fn probe_started_check(
    ctx: &CheckContext<'_>,
    h: &CheckHandle,
) -> Result<RunSummary, RunError> {
    let scope = h.scope.clone();
    let cat = ctx.store.catalog_at(h.catalog_rev)?;
    // The scope revision fixed at begin_check, not whatever is current now.
    let saved = ctx.store.scope_at(h.scope_rev)?;
    let records: Vec<&Record> = cat
        .records()
        .iter()
        .filter(|r| checkable(r.kind) && saved.in_scope(&r.id) && selected(r, &scope))
        .collect();
    let host_slots: HashMap<String, Semaphore> = cat
        .hosts()
        .iter()
        .map(|host| (host.id.clone(), Semaphore::new(PER_HOST_PARALLELISM)))
        .collect();
    let fetch_slots = Semaphore::new(UPSTREAM_PARALLELISM);
    let results = join_all(
        records
            .iter()
            .map(|r| ctx.check_record(&cat, r, h, &host_slots, &fetch_slots)),
    )
    .await;
    let mut summary = RunSummary {
        check_id: h.check_id,
        started_seq: h.started_seq,
        observations: 0,
        refused: Vec::new(),
    };
    let mut first_err = None;
    for r in results {
        match r {
            Ok(o) => {
                summary.observations += o.observations;
                summary.refused.extend(o.refused);
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match first_err {
        Some(e) => Err(e.into()),
        None => Ok(summary),
    }
}
