//! unit: the *Can be updated reliably* verdict (DESIGN 14.3 step 2, PLAN
//! Task 26), read from a stored checker result only. Each verdict reason:
//! Yes; No for each of steps 1 to 7 failing; No for each step 7 sub-check,
//! with *perform* or *undo* as the reason for the missing Update control;
//! and every malformed or incomplete result is No (review P139-C1).

use ud_core::checker::{
    CHECKER_VERSION, CheckResult, RESTORE_CHECK, STEPS, StepOutcome, StepResult, SubCheck, Verdict,
    step7_checks, sub_check,
};
use ud_core::reliability::{MALFORMED, NoUpdate, reliability};

fn step(n: u8, outcome: StepOutcome) -> StepResult {
    StepResult {
        step: n,
        name: STEPS[usize::from(n - 1)].to_owned(),
        outcome,
        checks: Vec::new(),
    }
}

fn ok(name: &str) -> SubCheck {
    SubCheck {
        name: name.into(),
        ok: true,
        class: None,
        reason: None,
    }
}

fn no(name: &str, class: &str, reason: &str) -> SubCheck {
    SubCheck {
        name: name.into(),
        ok: false,
        class: Some(class.into()),
        reason: Some(reason.into()),
    }
}

fn all_ok(container: bool, account_ok: bool) -> Vec<SubCheck> {
    step7_checks(container, account_ok)
        .into_iter()
        .map(ok)
        .collect()
}

/// An accepted result for a card of this kind.
fn passed_kind(container: bool) -> CheckResult {
    let mut steps: Vec<StepResult> = (1..=6).map(|n| step(n, StepOutcome::Pass)).collect();
    let mut s7 = step(7, StepOutcome::Pass);
    s7.checks = all_ok(container, true);
    steps.push(s7);
    steps.push(step(8, StepOutcome::Pass));
    CheckResult {
        checker_version: CHECKER_VERSION.into(),
        verdict: Verdict::Accepted,
        steps,
    }
}

fn passed() -> CheckResult {
    passed_kind(false)
}

/// Steps 1 to 6 pass; step 7's `checks` as given, monitor only at the
/// first that did not pass.
fn monitor_only(checks: Vec<SubCheck>) -> CheckResult {
    let mut r = passed();
    let first = checks.iter().find(|c| !c.ok).cloned().unwrap();
    let (class, reason) = (first.class.unwrap(), first.reason.unwrap());
    r.steps[7] = step(8, StepOutcome::NotRun);
    let s7 = &mut r.steps[6];
    s7.outcome = StepOutcome::MonitorOnly {
        class: class.clone(),
        reason: reason.clone(),
    };
    s7.checks = checks;
    r.verdict = Verdict::MonitorOnly { class, reason };
    r
}

/// Step `n` fails; the steps after it did not run.
fn failed_at(n: u8, class: &str, reason: &str) -> CheckResult {
    let mut steps: Vec<StepResult> = (1..n).map(|k| step(k, StepOutcome::Pass)).collect();
    // Step 8 runs only after step 7 passed, with its sub-checks.
    if n == 8 {
        steps[6].checks = all_ok(false, true);
    }
    steps.push(step(
        n,
        StepOutcome::Fail {
            class: class.into(),
            reason: reason.into(),
        },
    ));
    if n == 8 {
        steps[7].checks = vec![SubCheck {
            name: "service".into(),
            ok: false,
            class: Some(class.into()),
            reason: Some(reason.into()),
        }];
    }
    steps.extend((n + 1..=8).map(|k| step(k, StepOutcome::NotRun)));
    CheckResult {
        checker_version: CHECKER_VERSION.into(),
        verdict: Verdict::Failed {
            step: n,
            class: class.into(),
            reason: reason.into(),
        },
        steps,
    }
}

#[test]
fn yes_needs_all_eight_steps_passed() {
    for container in [false, true] {
        let r = reliability(&passed_kind(container), container);
        assert!(r.yes && r.well_formed);
        assert_eq!(r.failed, None);
        assert_eq!(r.no_update, None);
        assert_eq!(r.summary(), "Can be updated reliably: yes");
        // The list: the eight steps in order, step 7's sub-checks after it.
        let steps: Vec<(u8, &str)> = r
            .checks
            .iter()
            .filter(|c| !c.sub_check)
            .map(|c| (c.step, c.name.as_str()))
            .collect();
        assert_eq!(
            steps,
            (1..=8u8)
                .map(|n| (n, STEPS[usize::from(n - 1)]))
                .collect::<Vec<_>>()
        );
        let subs = step7_checks(container, true);
        assert_eq!(r.checks.len(), 8 + subs.len());
        assert!(
            r.checks[7..7 + subs.len()]
                .iter()
                .all(|c| c.sub_check && c.step == 7)
        );
        assert!(
            r.checks
                .iter()
                .all(|c| c.outcome == "passed" && c.reason.is_none())
        );
    }
    // The two kinds' lists differ only in the service checks.
    assert!(step7_checks(true, true).contains(&sub_check::COMPOSE));
    assert!(!step7_checks(false, true).contains(&sub_check::COMPOSE));
    assert_eq!(step7_checks(false, true).last(), Some(&RESTORE_CHECK));
}

#[test]
fn each_failed_step_is_named() {
    // DESIGN 14.3's own example, *upstream unreadable*, is step 3.
    let cases = [
        (1, "format", "unknown field `extra` in [update]"),
        (
            2,
            "host_not_enrolled",
            "the host has no enrolment record yet",
        ),
        (3, "upstream_unreadable", "upstream unreadable: HTTP 503"),
        (
            4,
            "upstream_not_linked",
            "upstream not linked to the installed software",
        ),
        (5, "installed_unreadable", "the installed reader exited 1"),
        (6, "scheme_unfit", "2.4.1-1 does not fit semver"),
        (
            7,
            "evidence_not_acquired",
            "the host facts was not acquired",
        ),
        (
            8,
            "check_fails",
            "the unit demo.service is failed (failed), not active and running",
        ),
    ];
    for (n, class, reason) in cases {
        let r = reliability(&failed_at(n, class, reason), false);
        assert!(!r.yes && r.well_formed, "step {n}");
        let f = r.failed.clone().unwrap();
        assert_eq!(
            (f.step, f.name.as_str(), f.class.as_str(), f.reason.as_str()),
            (n, STEPS[usize::from(n - 1)], class, reason),
            "step {n}"
        );
        assert_eq!(
            r.summary(),
            format!(
                "Can be updated reliably: no; failed check: {} (step {n}): {reason}",
                STEPS[usize::from(n - 1)]
            )
        );
        // The desk cannot perform an update its checker did not pass.
        assert_eq!(r.no_update, Some(NoUpdate::Perform), "step {n}");
        // The list shows where it stopped.
        let line = |k: u8| {
            r.checks
                .iter()
                .find(|c| c.step == k && !c.sub_check)
                .unwrap()
        };
        assert_eq!(line(n).outcome, "failed");
        assert_eq!(line(n).reason.as_deref(), Some(reason));
        assert!((1..n).all(|k| line(k).outcome == "passed"));
        assert!((n + 1..=8).all(|k| line(k).outcome == "not run"));
    }
}

#[test]
fn each_step_7_check_is_named_with_perform_or_undo() {
    for container in [false, true] {
        for name in step7_checks(container, true) {
            // Without an item account, the three checks that need it are
            // not listed.
            let account_ok = name != sub_check::ACCOUNT;
            let mut checks = all_ok(container, account_ok);
            let i = checks.iter().position(|c| c.name == name).unwrap();
            checks[i] = no(name, "some_class", "monitor only: the reason");
            let r = reliability(&monitor_only(checks), container);
            assert!(!r.yes && r.well_formed, "{name}");
            let f = r.failed.clone().unwrap();
            assert_eq!((f.step, f.name.as_str()), (7, name));
            // The `monitor only:` lead-in is not repeated.
            assert_eq!(f.reason, "the reason");
            assert_eq!(
                r.summary(),
                format!("Can be updated reliably: no; failed check: {name} (step 7): the reason")
            );
            let want = if name == RESTORE_CHECK {
                NoUpdate::Undo
            } else {
                NoUpdate::Perform
            };
            assert_eq!(r.no_update, Some(want), "{name}");
            let line = r
                .checks
                .iter()
                .find(|c| c.sub_check && c.name == name)
                .unwrap();
            assert_eq!(line.outcome, "not passed");
            assert_eq!(line.reason.as_deref(), Some("the reason"));
            let s7 = r
                .checks
                .iter()
                .find(|c| c.step == 7 && !c.sub_check)
                .unwrap();
            assert_eq!(s7.outcome, "not passed");
        }
    }
}

#[test]
fn design_examples_read_as_their_failed_checks() {
    // DESIGN 14.3: *needs root and the host has no wrapper* ...
    let mut checks = all_ok(false, true);
    let i = checks
        .iter()
        .position(|c| c.name == sub_check::WRAPPER)
        .unwrap();
    checks[i] = no(
        sub_check::WRAPPER,
        "no_wrapper",
        "monitor only: needs root and the host has no wrapper",
    );
    let r = reliability(&monitor_only(checks), false);
    assert_eq!(
        r.summary(),
        "Can be updated reliably: no; failed check: root actions covered by the wrapper \
         (step 7): needs root and the host has no wrapper"
    );
    assert_eq!(r.no_update, Some(NoUpdate::Perform));
    // ... and *previous package version not downloadable*.
    let mut checks = all_ok(false, true);
    *checks.last_mut().unwrap() = no(
        RESTORE_CHECK,
        "restore_material",
        "monitor only: previous package version not downloadable: demo-daemon 2.4.1-1 is \
         not saved, cached or offered by a configured repository",
    );
    let r = reliability(&monitor_only(checks), false);
    assert!(
        r.summary().ends_with(
            "(step 7): previous package version not downloadable: demo-daemon 2.4.1-1 is not \
             saved, cached or offered by a configured repository"
        ),
        "{}",
        r.summary()
    );
    assert_eq!(r.no_update, Some(NoUpdate::Undo));
    assert!(NoUpdate::Undo.text().contains("no way to undo"));
    assert!(NoUpdate::Perform.text().contains("no way to perform"));
}

#[test]
fn the_first_check_that_did_not_pass_is_named() {
    // Both the account and the restore fail: the desk cannot perform it,
    // whether or not it could undo it.
    let mut checks = all_ok(false, false);
    checks[1] = no(
        sub_check::ACCOUNT,
        "account",
        "monitor only: not an enrolled account",
    );
    *checks.last_mut().unwrap() = no(
        RESTORE_CHECK,
        "restore_material",
        "monitor only: cannot be rebuilt",
    );
    let r = reliability(&monitor_only(checks), false);
    assert_eq!(r.failed.unwrap().name, sub_check::ACCOUNT);
    assert_eq!(r.no_update, Some(NoUpdate::Perform));
    assert_eq!(
        r.checks
            .iter()
            .filter(|c| c.outcome == "not passed")
            .count(),
        3,
        "step 7 and both sub-checks"
    );
}

#[track_caller]
fn refused(r: &CheckResult, container: bool, what: &str) {
    let v = reliability(r, container);
    assert!(!v.yes, "{what}: read as Yes");
    assert!(!v.well_formed, "{what}: read as well formed");
    let f = v.failed.clone().unwrap();
    assert_eq!((f.step, f.class.as_str()), (0, MALFORMED), "{what}");
    assert!(
        v.summary()
            .starts_with("Can be updated reliably: no; the stored checker result cannot be read"),
        "{what}: {}",
        v.summary()
    );
    assert_eq!(v.no_update, Some(NoUpdate::Perform), "{what}");
    assert!(v.checks.is_empty(), "{what}: nothing of it is listed");
}

/// Review P139-C1: an accepted verdict is Yes only with the whole
/// structure the checker produces.
#[test]
fn malformed_or_incomplete_results_are_no() {
    // Empty step 7 checks.
    let mut r = passed();
    r.steps[6].checks.clear();
    refused(&r, false, "empty step 7 checks");
    // A missing restore sub-check.
    let mut r = passed();
    r.steps[6].checks.pop();
    refused(&r, false, "missing restore sub-check");
    // A duplicate step, in place of another or added.
    let mut r = passed();
    r.steps[4] = r.steps[3].clone();
    refused(&r, false, "duplicate step replacing step 5");
    let mut r = passed();
    r.steps.insert(4, r.steps[3].clone());
    refused(&r, false, "duplicate step added");
    // An unexpected step number.
    let mut r = passed();
    r.steps[6].step = 8;
    refused(&r, false, "step 8");
    let mut r = passed();
    r.steps[0].step = 0;
    refused(&r, false, "step 0");
    // An unknown sub-check name, in place of one or added.
    let mut r = passed();
    r.steps[6].checks[2].name = "something else".into();
    refused(&r, false, "unknown sub-check name");
    let mut r = passed();
    r.steps[6].checks.push(ok("something else"));
    refused(&r, false, "unknown sub-check added");
    // A duplicate sub-check.
    let mut r = passed();
    let dup = r.steps[6].checks[0].clone();
    r.steps[6].checks.insert(1, dup);
    refused(&r, false, "duplicate sub-check");
    // The other kind's sub-checks.
    refused(
        &passed_kind(true),
        false,
        "container checks on another card",
    );
    refused(
        &passed_kind(false),
        true,
        "another card's checks on a container",
    );
    // A missing step, a renamed step, steps out of order.
    let mut r = passed();
    r.steps.remove(4);
    refused(&r, false, "missing step");
    let mut r = passed();
    r.steps[2].name = "upstream".into();
    refused(&r, false, "renamed step");
    let mut r = passed();
    r.steps.swap(1, 2);
    refused(&r, false, "steps out of order");
    // An accepted verdict whose steps did not all pass.
    let mut r = passed();
    r.steps[2].outcome = StepOutcome::NotRun;
    refused(&r, false, "step not run under an accepted verdict");
    let mut r = passed();
    r.steps[6].checks[4].ok = false;
    refused(&r, false, "failed sub-check under an accepted verdict");
    // A failed verdict whose steps all pass, or that names another step.
    let mut r = passed();
    r.verdict = Verdict::Failed {
        step: 3,
        class: "upstream_unreadable".into(),
        reason: "upstream unreadable".into(),
    };
    refused(&r, false, "failed verdict over passing steps");
    let mut r = failed_at(3, "upstream_unreadable", "upstream unreadable");
    r.verdict = Verdict::Failed {
        step: 4,
        class: "upstream_unreadable".into(),
        reason: "upstream unreadable".into(),
    };
    refused(&r, false, "failed verdict naming another step");
    // A step that ran after a failure; a monitor-only step before 7.
    let mut r = failed_at(3, "upstream_unreadable", "upstream unreadable");
    r.steps[4].outcome = StepOutcome::Pass;
    refused(&r, false, "a step ran after a failure");
    let mut r = failed_at(3, "x", "y");
    r.steps[2].outcome = StepOutcome::MonitorOnly {
        class: "x".into(),
        reason: "y".into(),
    };
    refused(&r, false, "monitor only before step 7");
    // Monitor only with no sub-check that did not pass, or with step 7's
    // answer not its first failing sub-check's.
    let mut r = passed();
    r.steps[6].outcome = StepOutcome::MonitorOnly {
        class: "facts_unavailable".into(),
        reason: "monitor only: host facts not available".into(),
    };
    r.verdict = Verdict::MonitorOnly {
        class: "facts_unavailable".into(),
        reason: "monitor only: host facts not available".into(),
    };
    refused(&r, false, "monitor only with every sub-check passed");
    let mut checks = all_ok(false, true);
    *checks.last_mut().unwrap() = no(RESTORE_CHECK, "restore_material", "monitor only: x");
    let mut r = monitor_only(checks);
    r.verdict = Verdict::MonitorOnly {
        class: "no_wrapper".into(),
        reason: "monitor only: x".into(),
    };
    refused(&r, false, "monitor-only verdict naming another class");
    // A failing sub-check without a reason.
    let mut checks = all_ok(false, true);
    *checks.last_mut().unwrap() = no(RESTORE_CHECK, "restore_material", "monitor only: x");
    let mut r = monitor_only(checks);
    r.steps[6].checks.last_mut().unwrap().reason = None;
    refused(&r, false, "failing sub-check without a reason");
    // A passing sub-check that carries a class, a reason, or both
    // (review P140-C1).
    for (what, class, reason) in [
        ("class only", Some("restore_material"), None),
        ("reason only", None, Some("monitor only: x")),
        (
            "class and reason",
            Some("restore_material"),
            Some("monitor only: x"),
        ),
    ] {
        let mut r = passed();
        let restore = r.steps[6].checks.last_mut().unwrap();
        assert_eq!(restore.name, RESTORE_CHECK);
        restore.class = class.map(str::to_owned);
        restore.reason = reason.map(str::to_owned);
        refused(&r, false, &format!("passing restore sub-check with {what}"));
    }
    // Sub-checks on a step other than 7, or on a step 7 that did not run.
    let mut r = passed();
    r.steps[1].checks.push(ok(sub_check::IDENTITY));
    refused(&r, false, "sub-checks on step 2");
    let mut r = failed_at(7, "evidence_not_acquired", "not acquired");
    r.steps[6].checks = all_ok(false, true);
    refused(&r, false, "sub-checks on a failed step 7");
    // Another checker version's result.
    let mut r = passed();
    r.checker_version = "checker-0".into();
    refused(&r, false, "another checker version");
}
