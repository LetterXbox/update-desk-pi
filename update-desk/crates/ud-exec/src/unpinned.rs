//! Executing unpinned steps (DESIGN 4.2 safeguards 3-6; owner decision 13).
//!
//! Before dispatch, after preflight: the frozen upstream query is re-run
//! (latest eligible must still be the approved target), the frozen
//! candidate probe must report the target, and the frozen collateral
//! listing must be complete. After the step: the listing again, compared
//! with the first; any change outside the effect set, or a member not at
//! its frozen target, is a mismatch; an incomplete listing is
//! `verify_unavailable`. Strict verification by the verify probe follows.
//! Nothing here reads the catalog.

use std::collections::BTreeMap;

use ud_adapters::upstream::fetch_upstream;
use ud_core::catalog::UpstreamAdapter;
use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::plan::{Candidate, CollateralParser, CollateralSpec};
use ud_core::snapshot::{SnapshotItem, SnapshotUnpinned};
use ud_core::version::{Channel, Constraint, Scheme, eligible};

use crate::{ExecContext, STEP_OUTPUT_LIMIT, fixed_env, run_probe};

/// A complete listing: name → version.
pub type Listing = BTreeMap<String, String>;

const UPSTREAM_CHANGED: &str = "Upstream changed since approval";
const CANT_CONFIRM: &str = "Can't confirm what would be installed";

/// Parses a listing; `Err` when it is not provably complete: a line that
/// does not match, a duplicate name, a missing end marker, or anything
/// but blank lines after the marker.
pub fn parse_listing(parser: &CollateralParser, out: &str) -> Result<Listing, String> {
    match parser {
        CollateralParser::Listing {
            line_regex,
            end_marker,
        } => {
            let re = regex::Regex::new(line_regex).map_err(|e| e.to_string())?;
            let mut map = Listing::new();
            let mut ended = false;
            for line in out.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                // The marker ends the listing: nothing but blank lines may
                // follow it (review P18-C2).
                if ended {
                    return Err(format!(
                        "the listing continues after its end marker: {line:?}"
                    ));
                }
                if end_marker.as_deref() == Some(line.trim_end()) {
                    ended = true;
                    continue;
                }
                let c = re
                    .captures(line)
                    .ok_or_else(|| format!("unexpected line in the listing: {line:?}"))?;
                let (Some(n), Some(v)) = (c.name("name"), c.name("version")) else {
                    return Err("the listing line has no name or version".into());
                };
                if map
                    .insert(n.as_str().to_owned(), v.as_str().to_owned())
                    .is_some()
                {
                    return Err(format!("{} is listed twice", n.as_str()));
                }
            }
            if end_marker.is_some() && !ended {
                return Err("the listing has no end marker, so it may be incomplete".into());
            }
            Ok(map)
        }
        CollateralParser::PipListEnvelope => {
            Err("the pip listing is not supported for unpinned steps".into())
        }
    }
}

async fn listing(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    spec: &CollateralSpec,
) -> Result<Listing, String> {
    let out = ctx
        .transport
        .run(
            host,
            &spec.argv,
            &fixed_env(&spec.env),
            STEP_OUTPUT_LIMIT,
            ctx.probe_timeout,
        )
        .await
        .map_err(|e| format!("the collateral listing could not run: {e}"))?;
    if out.code != Some(0) {
        return Err(format!(
            "the collateral listing exited {}",
            out.code.map_or("by a signal".into(), |c| c.to_string())
        ));
    }
    parse_listing(&spec.parser, &out.stdout)
}

fn scheme_of(s: &str) -> Option<Scheme> {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
}

/// Safeguards 3-5 before dispatch. `Err` is the stop reason.
pub(crate) async fn before_dispatch(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    it: &SnapshotItem,
    u: &SnapshotUnpinned,
) -> Result<Listing, String> {
    let target = &it.target.version;
    // Safeguard 4: the frozen upstream query, never the catalog.
    let r = &u.revalidation;
    let adapter = UpstreamAdapter::from_table(
        r.adapter
            .iter()
            .map(|(k, v)| (k.clone(), toml::Value::String(v.clone())))
            .collect(),
    )
    .map_err(|e| format!("{CANT_CONFIRM}: the frozen upstream query is invalid ({e})"))?;
    let scheme = scheme_of(&r.scheme).ok_or_else(|| format!("{CANT_CONFIRM}: unknown scheme"))?;
    let channel: Channel = r
        .channel
        .parse()
        .map_err(|_| format!("{CANT_CONFIRM}: unknown channel"))?;
    let constraint = r
        .constraint
        .as_deref()
        .map(|c| Constraint::parse(scheme, c))
        .transpose()
        .map_err(|_| format!("{CANT_CONFIRM}: invalid constraint"))?;
    let up = fetch_upstream(&adapter, ctx.fetch, ctx.endpoints).await;
    if up.state != ObsState::Fetched {
        return Err(format!(
            "{CANT_CONFIRM}: the upstream query failed ({})",
            up.error_class.as_deref().unwrap_or("error")
        ));
    }
    let e = eligible(scheme, &channel, constraint.as_ref(), &up.releases);
    if e.latest_eligible.as_deref() != Some(target.as_str()) {
        return Err(format!(
            "{UPSTREAM_CHANGED}: latest eligible is now {}",
            e.latest_eligible.as_deref().unwrap_or("none")
        ));
    }
    // Safeguard 3: what the step itself would install now.
    match &u.candidate {
        Candidate::ByConstruction { version } if version == target => {}
        Candidate::ByConstruction { version } => {
            return Err(format!(
                "{UPSTREAM_CHANGED}: the step would install {version}"
            ));
        }
        Candidate::Probe { probe } => match run_probe(ctx, host, probe).await {
            Ok(r) if &r.version == target => {}
            Ok(r) => {
                return Err(format!(
                    "{UPSTREAM_CHANGED}: the step would install {}",
                    r.version
                ));
            }
            Err(e) => return Err(format!("{CANT_CONFIRM}: the candidate check failed ({e})")),
        },
    }
    // Safeguard 5: a complete listing to compare with afterwards; each
    // member is at its pre-update version now.
    let before = listing(ctx, host, &u.collateral)
        .await
        .map_err(|e| format!("{CANT_CONFIRM}: {e}"))?;
    for m in &u.effect_members {
        let Some(name) = &m.listing_name else {
            return Err(format!(
                "{CANT_CONFIRM}: {} has no listing name",
                m.record_id
            ));
        };
        let expected = if m.unchanged {
            m.target.as_str()
        } else {
            it.installed.version.as_str()
        };
        if before.get(name).map(String::as_str) != Some(expected) {
            return Err(format!(
                "{CANT_CONFIRM}: the listing shows {name} at {} (expected {expected})",
                before.get(name).map_or("nothing", String::as_str)
            ));
        }
    }
    Ok(before)
}

/// Safeguards 5-6 after the step. `Err((state, reason))`.
pub(crate) async fn after_step(
    ctx: &ExecContext<'_>,
    host: &HostSpec,
    u: &SnapshotUnpinned,
    before: &Listing,
    step_succeeded: bool,
) -> Result<(), (&'static str, String)> {
    let after = listing(ctx, host, &u.collateral)
        .await
        .map_err(|e| ("verify_unavailable", e))?;
    let members: BTreeMap<&str, &str> = u
        .effect_members
        .iter()
        .filter_map(|m| m.listing_name.as_deref().map(|n| (n, m.target.as_str())))
        .collect();
    let mut outside = Vec::new();
    for name in before.keys().chain(after.keys()) {
        let (b, a) = (before.get(name), after.get(name));
        if let Some(target) = members.get(name.as_str()) {
            // After a failed step a member may be anywhere: only changes
            // outside the approved set are reported (review P18-C3).
            if step_succeeded && a.map(String::as_str) != Some(*target) {
                return Err((
                    "verify_mismatch",
                    format!(
                        "{name} is at {} after the step, not its approved {target}",
                        a.map_or("nothing", String::as_str)
                    ),
                ));
            }
        } else if b != a && !outside.contains(name) {
            outside.push(name.clone());
        }
    }
    if !outside.is_empty() {
        return Err((
            "verify_mismatch",
            format!(
                "Changed something outside the approved set: {} (observed changes in the listed scope only)",
                outside.join(", ")
            ),
        ));
    }
    Ok(())
}
