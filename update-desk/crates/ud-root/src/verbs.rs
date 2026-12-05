//! The verb table: from a checked `act` to the command its unit runs.
//!
//! Every verb of DESIGN 14.4's table parses and has its arguments checked
//! ([`ud_root_proto::Verb::parse`]). Parts C2a and C2b perform the apt
//! verbs, Part D1 the apt kind of `backup` and `restore`, and Part D2a
//! their path kind and `discard-replaced`, Part D2b `npm-global`, the
//! compose verbs and the compose kind: their unit runs this wrapper's
//! [`crate::step`]. Part D2c adds `service` and `deb-inventory` there.
//! A build with the
//! `test-hooks` feature adds one test verb.

use ud_root_proto::{Act, Refusal, Verb, VerbError, WRAPPER_PATH};

use crate::Fail;
use crate::checks::Want;
use crate::step::STEP_ARG;

pub(crate) enum Parsed {
    Proto(Verb),
    #[cfg(feature = "test-hooks")]
    TestEcho(Vec<String>),
}

/// The verb of `a`, its arguments, and the effect set and approval only
/// where the verb takes them.
pub(crate) fn parse(a: &Act) -> Result<Parsed, Fail> {
    #[cfg(feature = "test-hooks")]
    if a.verb == crate::hooks::TEST_VERB {
        return crate::hooks::parse_test_verb(a);
    }
    let v = Verb::parse(&a.verb, &a.args).map_err(|e| {
        Fail::new(match e {
            VerbError::Unknown => Refusal::UnknownVerb,
            VerbError::BadArgument => Refusal::BadArgument,
        })
    })?;
    // No verb of Part B is an approved action (DESIGN 14.6).
    if (v.takes_effect_set() && a.effect_set.is_none())
        || (a.effect_set.is_some() && !v.may_take_effect_set())
        || a.approval_id.is_some()
    {
        return Err(Fail::new(Refusal::BadArgument));
    }
    // `apt-upgrade` and `apt-install` install what was planned
    // (**designer's call**): an empty set would install nothing, and a
    // removal is never run. `apt-repair` may install nothing (configure
    // only), but not repair nothing, and never removes either (PLAN Task
    // 27 Part C2b).
    let e = a.effect_set.as_deref().unwrap_or_default();
    let removal = e.iter().any(|x| x.candidate.is_none());
    // PLAN Task 33 Batch 1: origins only on `apt-upgrade`, each for a
    // package it names (the message's own check took their grammar).
    // Review P328: a comparison vector only on the apt workflows'
    // mutations (the message's own check), on a package restore only with
    // the restore it expects, and every effect package in its covered part
    // at the effect's installed state: the signed inputs agree.
    if let Some(vec) = &a.vector {
        if matches!(v, Verb::RestoreApt { .. }) && a.effect_set.is_none() {
            return Err(Fail::new(Refusal::BadArgument));
        }
        let agrees = |x: &ud_root_proto::Effect| {
            vec.covered
                .iter()
                .any(|c| c.package == x.package && c.version == x.installed)
        };
        if !e.iter().all(agrees) {
            return Err(Fail::new(Refusal::BadArgument));
        }
    }
    match (&v, a.origins.as_deref()) {
        (_, None) => {}
        (Verb::AptUpgrade(p) | Verb::AptUpgradeSystem(p), Some(o))
            if o.iter().all(|x| p.contains(&x.package)) => {}
        _ => return Err(Fail::new(Refusal::BadArgument)),
    }
    match &v {
        Verb::AptUpgrade(_) | Verb::AptUpgradeSystem(_) | Verb::AptInstall(_)
            if e.is_empty() || removal =>
        {
            return Err(Fail::new(Refusal::BadArgument));
        }
        Verb::AptRepair(pending) if removal || (pending.is_empty() && e.is_empty()) => {
            return Err(Fail::new(Refusal::BadArgument));
        }
        _ => {}
    }
    Ok(Parsed::Proto(v))
}

/// Whether the verb keeps its files under a directory named by the run id
/// (PLAN Task 27 Part D1): the run id must then be one plain path
/// component ([`ud_root_proto::grammar::path_id_ok`]).
pub(crate) fn names_run_dir(v: &Verb) -> bool {
    matches!(
        v,
        Verb::BackupApt { .. }
            | Verb::RestoreApt { .. }
            | Verb::BackupPath { .. }
            | Verb::RestorePath { .. }
            | Verb::DiscardReplaced { .. }
            | Verb::BackupCompose { .. }
            | Verb::RestoreCompose { .. }
            | Verb::Service { .. }
            | Verb::BackupKeep { .. }
    )
}

/// The apt verbs' fixed executables (Parts C2a to D1).
const APT_PROGRAMS: [(&str, Want); 5] = [
    (crate::apt::APT_GET, Want::Executable),
    (crate::apt::DPKG, Want::Executable),
    (crate::units::dpkg::DPKG_QUERY, Want::Executable),
    (crate::units::dpkg::DPKG_DEB, Want::Executable),
    (crate::systemd::SYSTEMCTL, Want::Executable),
];

/// The fixed files the verb runs besides Part B's own, and what each must
/// be, each ownership-checked by `act` before anything is claimed and by
/// the step again before it runs them. `backup`'s last source,
/// `dpkg-repack` (and `perl`, its interpreter), is checked only when it is
/// needed, so a host without it still keeps the other sources
/// (`crate::backup`). The path verbs run none (PLAN Task 27 Part D2a), so a
/// host without apt can keep and restore paths. Part D2b: `npm-global`
/// runs npm's script under its interpreter ([`crate::npm`]), the compose
/// verbs and kind `docker` and its compose plugin ([`crate::docker`]), and
/// none of them apt's programs, so a host without apt runs them.
pub(crate) fn executables(v: &Verb) -> &'static [(&'static str, Want)] {
    match v {
        Verb::BackupPath { .. } | Verb::RestorePath { .. } | Verb::DiscardReplaced { .. } => &[],
        Verb::Service { .. } => &[(crate::systemd::SYSTEMCTL, Want::Executable)],
        // PLAN Task 33 Batch 1.
        Verb::JournalRead { .. } => &[(crate::journal::JOURNALCTL, Want::Executable)],
        // PLAN Task 33 Batch 2: `dpkg` is checked by the read itself, as
        // one fact of several (a host without it still gives the others).
        Verb::HostFacts => &[],
        // PLAN Task 33 Batch 3: `/proc` and the backup store only.
        Verb::ProcRead(_) | Verb::BackupKeep { .. } => &[],
        // PLAN Task 28 Part B2d: the root reads run no program at all.
        Verb::DebInventory(_) | Verb::PathRead(_) | Verb::FileRead(_) => &[],
        // Review P226: dpkg's record, through its fixed query program alone.
        Verb::DebInstalled(p) if p.is_empty() => &[
            (crate::units::dpkg::DPKG_QUERY, Want::Executable),
            (crate::apt::DPKG, Want::Executable),
        ],
        Verb::DebInstalled(_) => &[(crate::units::dpkg::DPKG_QUERY, Want::Executable)],
        Verb::NpmGlobal { .. } => &crate::npm::PROGRAMS,
        Verb::ComposeStatus { .. }
        | Verb::ComposePull { .. }
        | Verb::ComposeUp { .. }
        | Verb::BackupCompose { .. }
        | Verb::RestoreCompose { .. } => &crate::docker::PROGRAMS,
        Verb::AptRefresh
        | Verb::AptPlan(_)
        | Verb::AptPlanInstall(_)
        | Verb::AptPlanRepair
        | Verb::AptUpgrade(_)
        | Verb::AptPlanSystem(_)
        | Verb::AptUpgradeSystem(_)
        | Verb::AptInstall(_)
        | Verb::AptRepair(_)
        | Verb::AptKeep(_)
        | Verb::BackupApt { .. }
        | Verb::RestoreApt { .. } => &APT_PROGRAMS,
    }
}

/// The compose file a verb names (PLAN Task 27 Part D2b), which `act` and
/// the step check like a fixed file: a regular file owned by root, writable
/// by no group or other, every directory above it root's alone (DESIGN
/// 14.4: "the item's root-owned compose file"). `restore compose` takes
/// its file from the run's manifest, and checks it there.
pub(crate) fn compose_file(v: &Verb) -> Option<&str> {
    match v {
        Verb::ComposeStatus { file, .. }
        | Verb::ComposePull { file, .. }
        | Verb::ComposeUp { file, .. }
        | Verb::BackupCompose { file, .. } => Some(file),
        _ => None,
    }
}

/// The argv the verb's unit runs, its program first. Every verb runs as
/// [`crate::step`] inside its unit. `backup` and `restore` do too (PLAN
/// Task 27 Part D1, **designer's call**): both run programs that can take
/// minutes (`apt-get download`, `dpkg-repack`, the package step), which
/// the unit's deadline must bound with its whole control group and a
/// dropped SSH connection must not stop; their result reaches the desk as
/// an outcome through `status`, as the apt verbs' do; and a second launch
/// path is avoided.
pub(crate) fn exec(p: &Parsed, id: &str) -> Result<Vec<String>, Fail> {
    match p {
        Parsed::Proto(_) => Ok(vec![
            WRAPPER_PATH.to_owned(),
            STEP_ARG.to_owned(),
            id.to_owned(),
        ]),
        #[cfg(feature = "test-hooks")]
        Parsed::TestEcho(args) => {
            let mut argv = vec![crate::hooks::TEST_EXEC.to_owned()];
            argv.extend(args.iter().cloned());
            Ok(argv)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_root_proto::Effect;

    fn act(verb: &str, args: &[&str], origins: bool) -> Act {
        let effect = (verb == "apt-upgrade").then(|| {
            vec![Effect {
                package: "demo-agent".into(),
                installed: Some("1.0-1".into()),
                candidate: Some("1.1-1".into()),
            }]
        });
        Act {
            verb: verb.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            effect_set: effect,
            approval_id: None,
            origins: origins.then(|| {
                vec![ud_root_proto::origin::AptOrigin::unresolved(
                    "demo-agent",
                    "1.1-1",
                    ud_root_proto::origin::reason::AMBIGUOUS,
                )]
            }),
            vector: None,
        }
    }

    /// PLAN Task 33 Batch 1: origins only on `apt-upgrade`, and only for
    /// the packages it names.
    #[test]
    fn origins_only_on_apt_upgrade_for_its_packages() {
        assert!(parse(&act("apt-upgrade", &["demo-agent"], true)).is_ok());
        assert!(parse(&act("apt-upgrade", &["demo-agent"], false)).is_ok());
        let refused = |a: &Act| matches!(parse(a), Err(f) if f.code == Refusal::BadArgument);
        assert!(refused(&act("apt-plan", &["demo-agent"], true)));
        assert!(refused(&act("apt-upgrade", &["demo-other"], true)));
    }
}
