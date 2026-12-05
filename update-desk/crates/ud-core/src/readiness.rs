//! One approval-readiness decision for a row, shared by the inventory and
//! Review (DESIGN 3.3, 4.2; section 13, item 13).
//!
//! [`crate::status::approval_ready`] decides for enforced artifacts. No
//! version-1 update step is ready: an owner-trusted custom step
//! ([`CUSTOM_STEP_REFUSAL`]), attested or not, and the built-in
//! `npm_global_install` ([`NPM_V1_REFUSAL`]) both run as the desk's own
//! account.
//!
//! Not ready for now: `pip_install` (the installed reader is not bound to
//! the interpreter pip would use, review P16-C3) and unpinned
//! `apt_install_exact`.

use crate::catalog::{Catalog, Record};
use crate::hosts::Transport;
use crate::status::{NotReady, RowStatus, approval_ready};
use crate::templates::Template;

/// Which unpinned safeguards apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpinnedKind {
    /// An owner-attested custom pair.
    CustomPair,
}

/// A record's identity in a collateral listing: the effect set's explicit
/// name, or the package its installed probe reads (pip names canonical).
pub fn listing_name(r: &Record) -> Option<String> {
    let explicit = r
        .update_plan
        .as_ref()
        .and_then(|p| p.custom_steps.first())
        .and_then(|s| s.effect.as_ref())
        .and_then(|e| e.listing_names.get(&r.id).cloned());
    if explicit.is_some() {
        return explicit;
    }
    match r.installed.as_ref()? {
        Template::PipVersion { package } => Some(canonical_pip(package)),
        Template::NpmGlobalVersion { package } | Template::DpkgVersion { package } => {
            Some(package.clone())
        }
        Template::BrewFormulaVersion { formula, .. } => Some(formula.clone()),
        Template::BrewCaskVersion { cask, .. } => Some(cask.clone()),
        _ => None,
    }
}

/// Python's canonical distribution name.
pub fn canonical_pip(name: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.extend(c.to_lowercase());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// Approvable with an acknowledgement and the frozen safeguards.
    Unpinned(UnpinnedKind),
    NotReady(String),
}

impl Readiness {
    pub fn selectable(&self) -> bool {
        !matches!(self, Readiness::NotReady(_))
    }

    /// The row's caption: the reason, or what approval will ask.
    pub fn caption(&self) -> String {
        match self {
            Readiness::Ready => String::new(),
            Readiness::Unpinned(_) => {
                "Unpinned: installs whatever is current at run time; approval asks you to acknowledge this".into()
            }
            Readiness::NotReady(r) => r.clone(),
        }
    }
}

/// Why an owner-trusted custom update step is never run (DESIGN 15.2.9):
/// the desk updates only through the host's root wrapper or the item's
/// enrolled account, and the version-1 executor runs a step as neither.
pub const CUSTOM_STEP_REFUSAL: &str = "custom update steps do not run: the desk updates only through the host's root wrapper or the item's enrolled account";

/// Why the version-1 `npm_global_install` is never run (DESIGN 15.2.4,
/// 15.2.9): the version-1 executor would run npm, and the package's own
/// scripts, as the desk's own account on the desk's machine.
pub const NPM_V1_REFUSAL: &str = "version-1 npm updates do not run: they would run npm as the desk's own account, and the desk updates only through the host's root wrapper or the item's enrolled account";

/// Why the version-1 executor sends nothing for an item with these step
/// templates (`name@rev`): an owner-trusted custom step or the built-in
/// `npm_global_install`, the only steps render can produce.
pub fn v1_refusal<'a>(
    unpinned: bool,
    templates: impl IntoIterator<Item = &'a str>,
) -> Option<&'static str> {
    let names: Vec<&str> = templates
        .into_iter()
        .map(|t| t.split('@').next().unwrap_or(t))
        .collect();
    if unpinned || names.iter().any(|n| n.starts_with("custom_")) {
        Some(CUSTOM_STEP_REFUSAL)
    } else if names.contains(&"npm_global_install") {
        Some(NPM_V1_REFUSAL)
    } else {
        None
    }
}

fn not_ready(m: &str) -> Readiness {
    Readiness::NotReady(format!("Not selectable: {m}"))
}

/// The readiness of `r`, whose status is `row`.
pub fn readiness(row: &RowStatus, r: &Record, cat: &Catalog) -> Readiness {
    let local = cat
        .host(&r.host)
        .is_some_and(|h| h.transport == Transport::Local);
    let plan = r.update_plan.as_ref();
    let guarantee = plan.and_then(|p| p.guarantee());
    let deliverable =
        local || !plan.is_some_and(|p| p.steps.iter().any(Template::needs_artifact_delivery));
    match approval_ready(row, guarantee, deliverable) {
        Ok(()) => match plan.map(|p| p.steps.as_slice()).unwrap_or_default() {
            [Template::NpmGlobalInstall { .. }] => not_ready(NPM_V1_REFUSAL),
            [_, _, ..] => not_ready("more than one update step is not supported yet"),
            [other] => not_ready(&format!("rendering {} is not available yet", other.name())),
            [] => not_ready("no update step"),
        },
        Err(NotReady::Unpinned) => not_ready(CUSTOM_STEP_REFUSAL),
        Err(NotReady::ArtifactNotFrozen)
            if plan
                .is_some_and(|p| matches!(p.steps.as_slice(), [Template::PipInstall { .. }])) =>
        {
            not_ready(
                "pip updates are not approvable yet: the installed reader is not bound to the interpreter pip would use",
            )
        }
        Err(NotReady::PackageBytesCanChange) => not_ready(
            "package bytes can change after approval with this method, and unpinned apt steps are not available yet",
        ),
        Err(e) => Readiness::NotReady(e.to_string()),
    }
}
