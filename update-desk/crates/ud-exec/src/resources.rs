//! Quarantined resources (DESIGN 5.2): advisory quiescence checks and the
//! owner's lift. A check never lifts a quarantine; only the owner does, one
//! hold at a time, against the generation shown to them.

use ud_core::hosts::Transport as HostTransport;
use ud_core::templates::{ProbeRegistry, QuiescenceArgument};
use ud_store::{Advisory, LiftError};

use crate::{ExecContext, ExecError, OUTPUT_LIMIT, fixed_env, host_of, load};

/// POSIX extended-regex escape, so `pgrep -f` matches the path literally.
fn ere_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if r".[]{}()\*+?^$|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Runs the registry's advisory probe for a quarantined hold's resource
/// kind and records the result against `(hold_id, generation)`.
///
/// Exit 0 → `busy`; exit 1 → `no_holder_seen`; anything else (another exit,
/// a transport error, no registry entry, a missing artifact for an
/// artifact-parameterized probe, an SSH destination for a probe that would
/// match its own remote shell) → `inconclusive` with the reason. An error
/// never becomes `no_holder_seen`.
pub async fn check_quiescence(
    ctx: &ExecContext<'_>,
    reg: &ProbeRegistry,
    hold_id: i64,
    generation: i64,
) -> Result<(Advisory, String), ExecError> {
    let hold = ctx
        .store
        .hold(hold_id)?
        .ok_or(ExecError::Lift(LiftError::NotQuarantined))?;
    let kind = hold
        .resource
        .split_once('/')
        .map_or("", |(_, k)| k)
        .to_owned();
    let (snap, _) = load(ctx.store, &hold.batch_id)?;
    let item = snap.items.iter().find(|i| i.item_id == hold.item_id);
    let (outcome, detail) = 'probe: {
        let Some(item) = item else {
            break 'probe (
                Advisory::Inconclusive,
                "the hold's item is not in its snapshot".to_owned(),
            );
        };
        let Some(entry) = reg.quiescence_entry(&kind) else {
            break 'probe (
                Advisory::Inconclusive,
                format!("no advisory check exists for {kind:?}"),
            );
        };
        let host = match host_of(&item.destination) {
            Ok(h) => h,
            Err(e) => break 'probe (Advisory::Inconclusive, e),
        };
        let mut argv = vec![entry.program.clone()];
        argv.extend(entry.argv.iter().cloned());
        match entry.argument {
            None => {}
            Some(QuiescenceArgument::ArtifactPath) => {
                if host.transport != HostTransport::Local {
                    break 'probe (
                        Advisory::Inconclusive,
                        "this check is not available over SSH".to_owned(),
                    );
                }
                let Some(a) = item.target.artifact.as_ref() else {
                    break 'probe (
                        Advisory::Inconclusive,
                        "the item has no artifact to look for".to_owned(),
                    );
                };
                argv.push(ere_escape(&a.local_path));
            }
        }
        let env = item
            .steps
            .first()
            .map(|s| fixed_env(&s.env))
            .unwrap_or_else(|| ud_adapters::transport::FixedEnv::standard(None));
        match ctx
            .transport
            .run(&host, &argv, &env, OUTPUT_LIMIT, ctx.probe_timeout)
            .await
        {
            Ok(out) => match out.code {
                Some(0) => (
                    Advisory::Busy,
                    format!("a process still matches ({})", out.stdout.lines().count()),
                ),
                Some(1) => (
                    Advisory::NoHolderSeen,
                    "no matching process seen; this cannot see every process".to_owned(),
                ),
                Some(c) => (Advisory::Inconclusive, format!("the check exited {c}")),
                None => (Advisory::Inconclusive, "the check was killed".to_owned()),
            },
            Err(e) => (
                Advisory::Inconclusive,
                format!("the check could not run: {e}"),
            ),
        }
    };
    // The stored and the returned detail are the same redacted text
    // (review P25-C3).
    let detail = (ctx.redact)(&detail);
    ctx.store
        .record_quiescence(hold_id, generation, outcome, &detail, ctx.clock.now_utc())
        .map_err(ExecError::Lift)?;
    Ok((outcome, detail))
}

/// The owner's lift of one quarantined hold. Owner session, recent
/// authentication and the attestation are the caller's (web) checks; this
/// records the fixed attestation as the owner's claim.
pub fn lift_quarantine(
    ctx: &ExecContext<'_>,
    hold_id: i64,
    generation: i64,
) -> Result<(), LiftError> {
    ctx.store
        .lift_quarantine(hold_id, generation, ctx.clock.now_utc())
}
