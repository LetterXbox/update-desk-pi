//! Rendering unpinned steps with their safeguards (DESIGN 4.2; section 13,
//! item 13). Only rows that [`ud_core::readiness`] found approvable reach
//! here: one owner-attested custom pair on a local host, whose effect set
//! is its own record. Every `argv[0]` is resolved through the fixed `PATH`
//! on this machine.

use std::collections::BTreeMap;

use ud_core::catalog::{Catalog, Record};
use ud_core::evidence::Axis;
use ud_core::plan::{
    Candidate, CollateralParser, CollateralSpec, EffectMember, ObsRef, PlanItem, PlanStep,
    ProbeSpec, Revalidation, UnpinnedKindName, UnpinnedPlan,
};
use ud_core::readiness::UnpinnedKind;
use ud_core::templates::{Parser, Stream};

use super::{RenderContext, RenderError, resolve_program, step_env};

/// `argv` with `argv[0]` resolved through `path`, or why not.
fn resolve_argv(argv: &[String], path: &str) -> Result<Vec<String>, String> {
    let (first, rest) = argv.split_first().ok_or("an empty command")?;
    let exe = resolve_program(first, path)
        .ok_or_else(|| format!("{first} was not found on the host's PATH"))?;
    Ok(std::iter::once(exe).chain(rest.iter().cloned()).collect())
}

fn revalidation(
    ctx: &RenderContext<'_>,
    r: &Record,
) -> Result<Result<Revalidation, String>, RenderError> {
    let Some(u) = r.upstream.as_ref() else {
        return Ok(Err(
            "the record has no upstream to revalidate against".into()
        ));
    };
    Ok(Ok(Revalidation {
        upstream_probe_rev: ctx.store.probe_rev(&r.id, Axis::Upstream)?,
        ..revalidation_of(u)
    }))
}

/// The revalidation spec as the catalog alone gives it (no probe
/// revision): also what Monitoring's catalog-text check compares.
pub fn revalidation_of(u: &ud_core::catalog::Upstream) -> Revalidation {
    let adapter: BTreeMap<String, String> = u
        .adapter
        .to_table()
        .into_iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_owned())))
        .collect();
    Revalidation {
        adapter,
        scheme: serde_json::to_value(u.scheme)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        channel: u.channel.to_string(),
        constraint: u.constraint.as_ref().map(|c| c.as_str().to_owned()),
        upstream_probe_rev: None,
    }
}

fn members(
    ctx: &RenderContext<'_>,
    cat: &Catalog,
    ids: &[String],
    reads: &mut super::Reads,
) -> Result<Result<Vec<EffectMember>, String>, RenderError> {
    let scope = ctx.store.scope()?;
    let mut out = Vec::new();
    for id in ids {
        let Some(m) = cat.record(id) else {
            return Ok(Err(format!("the effect set names unknown record {id:?}")));
        };
        let obs = if scope.in_scope(id) {
            ctx.store.published(id, Axis::Installed)?
        } else {
            None
        };
        reads.push((
            id.clone(),
            Axis::Installed,
            obs.as_ref().map(|o| o.seq),
            ctx.store.probe_rev(id, Axis::Installed)?,
        ));
        out.push(EffectMember {
            record_id: id.clone(),
            installed_version: obs.as_ref().and_then(|o| o.obs.parsed_version.clone()),
            installed_obs: obs.as_ref().map(|o| ObsRef {
                seq: o.seq,
                observed_at: o.obs.finished_at,
                observed_path: o.obs.observed_path.clone(),
            }),
            listing_name: ud_core::readiness::listing_name(m),
        });
    }
    Ok(Ok(out))
}

/// Fills `item.steps` and `item.unpinned`. The outer error is a storage
/// failure; the inner one is why the row cannot be approved after all.
pub(super) fn render(
    ctx: &RenderContext<'_>,
    cat: &Catalog,
    r: &Record,
    kind: UnpinnedKind,
    item: &mut PlanItem,
    reads: &mut super::Reads,
) -> Result<Result<(), String>, RenderError> {
    let env = step_env(ctx.env);
    let path = ctx.env.path.as_str();
    let reval = match revalidation(ctx, r)? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let plan = r.update_plan.as_ref().expect("unpinned rows have a plan");
    match kind {
        UnpinnedKind::CustomPair => {
            let [step] = plan.custom_steps.as_slice() else {
                return Ok(Err("expected one custom step".into()));
            };
            let (Some(cand), Some(coll), Some(effect), Some(att)) = (
                step.candidate.as_ref(),
                step.collateral.as_ref(),
                step.effect.as_ref(),
                step.attestation.as_ref(),
            ) else {
                return Ok(Err("the pair is incomplete".into()));
            };
            let resolve = |a: &[String]| resolve_argv(a, path);
            let (step_argv, cand_argv, coll_argv) = match (
                resolve(step.command.argv()),
                resolve(cand.argv()),
                resolve(coll.command.argv()),
            ) {
                (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return Ok(Err(e)),
            };
            let Some(pattern) = cand.version_regex() else {
                return Ok(Err("the candidate has no version pattern".into()));
            };
            let members = match members(ctx, cat, &effect.records, reads)? {
                Ok(m) => m,
                Err(e) => return Ok(Err(e)),
            };
            item.steps.push(PlanStep {
                template: "custom_update@1".into(),
                resource: effect.resources.first().cloned(),
                argv: step_argv,
                env: env.clone(),
            });
            item.unpinned = Some(UnpinnedPlan {
                kind: UnpinnedKindName::CustomPair,
                candidate: Candidate::Probe {
                    probe: ProbeSpec::Argv {
                        template: "custom_candidate@1".into(),
                        argv: cand_argv,
                        parser: Parser::Regex {
                            pattern: pattern.to_owned(),
                        },
                        stream: Stream::Stdout,
                        env: env.clone(),
                    },
                },
                revalidation: reval,
                collateral: CollateralSpec {
                    template: "custom_listing@1".into(),
                    argv: coll_argv,
                    env,
                    parser: CollateralParser::Listing {
                        line_regex: coll.parser.line_regex.clone(),
                        end_marker: coll.parser.end_marker.clone(),
                    },
                    scope: coll.scope.clone(),
                },
                effect_members: members,
                resources: effect.resources.clone(),
                source: step.source.clone(),
                pair_attestation: Some(att.digest.clone()),
            });
        }
    }
    Ok(Ok(()))
}
