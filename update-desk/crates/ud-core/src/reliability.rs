//! The *Can be updated reliably* verdict (DESIGN 14.3 step 2; PLAN Task
//! 26), read from a stored checker result and nothing else. The model's
//! opinion never sets it.
//!
//! - **Yes** means exactly that the checker passed all 8 steps (14.2; step
//!   8, the card's checks, PLAN Task 33 Batch 3).
//! - **No** names the failed check: the step that failed, or for step 7
//!   the first sub-check that did not pass.
//! - A No row has no Update control. The row says why, as 14.3
//!   *Selectable rows* asks: the desk has no way to **perform** the update
//!   on this host, or no way to **undo** it (**designer's addition**).
//!
//! The stored result is validated as a whole first (review P139-C1): the
//! current checker version; exactly the eight steps, in order, each once,
//! under their names; outcomes in the order the checker produces them;
//! step 7's sub-checks exactly as [`step7_checks`] lists them for the
//! card's kind, a failing one with its class and reason and a passing one
//! with neither (review P140-C1); and a verdict that agrees with the
//! steps. A result that is
//! malformed or incomplete in any way is No, and nothing of it is listed.
//!
//! Every text here comes from the checker's step and sub-check names and
//! its fixed reasons, which already name only units, classes and paths
//! inside the installation (review P135-C7). Nothing new is read.

use crate::checker::{
    CHECKER_VERSION, CheckResult, STEPS, StepOutcome, StepResult, Verdict, step7_checks,
};

pub use crate::checker::RESTORE_CHECK;

/// The class of a stored result that cannot be read as a verdict.
pub const MALFORMED: &str = "malformed_result";

/// Why a No row has no Update control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoUpdate {
    /// The desk has no way to perform this update on this host.
    Perform,
    /// The desk could perform it, but has no way to undo it.
    Undo,
}

impl NoUpdate {
    /// The row's explanation (DESIGN 14.3 *Selectable rows*).
    pub fn text(self) -> &'static str {
        match self {
            NoUpdate::Perform => {
                "No Update control: the desk has no way to perform this update on this host. \
                 The row stays selectable; the reason is the update method, not the row's \
                 evidence."
            }
            NoUpdate::Undo => {
                "No Update control: the desk has no way to undo this update, because restore \
                 material cannot be prepared. The row stays selectable; the reason is the \
                 restore, not the row's evidence."
            }
        }
    }
}

/// The check that made the verdict No.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    /// 1 to 8; 0 for a stored result that is malformed.
    pub step: u8,
    /// The step's name, or for step 7 or 8 the sub-check's name.
    pub name: String,
    pub class: String,
    /// The checker's reason, without its `monitor only:` lead-in.
    pub reason: String,
}

impl FailedCheck {
    /// In plain words, for the row.
    pub fn text(&self) -> String {
        if self.step == 0 {
            format!("{}: {}", self.name, self.reason)
        } else if self.reason.is_empty() {
            format!("failed check: {} (step {})", self.name, self.step)
        } else {
            format!(
                "failed check: {} (step {}): {}",
                self.name, self.step, self.reason
            )
        }
    }
}

/// One line of the list of checks behind the verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckLine {
    pub step: u8,
    pub name: String,
    /// `passed`, `failed`, `not passed` (a step 7 sub-check, or step 7
    /// itself when one of them did not pass) or `not run`.
    pub outcome: &'static str,
    /// The reason, for a line that did not pass.
    pub reason: Option<String>,
    /// A step 7 sub-check, listed under its step.
    pub sub_check: bool,
}

/// The verdict and the checks behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reliability {
    pub yes: bool,
    /// The stored result passed validation. When not, the verdict is No
    /// and `checks` is empty.
    pub well_formed: bool,
    /// `None` exactly when `yes`.
    pub failed: Option<FailedCheck>,
    /// `None` exactly when `yes`.
    pub no_update: Option<NoUpdate>,
    /// The eight steps in order, each step's sub-checks after it.
    pub checks: Vec<CheckLine>,
}

impl Reliability {
    /// The row's one-line answer.
    pub fn summary(&self) -> String {
        match &self.failed {
            None => "Can be updated reliably: yes".to_owned(),
            Some(f) => format!("Can be updated reliably: no; {}", f.text()),
        }
    }
}

fn plain(reason: &str) -> String {
    reason
        .strip_prefix("monitor only: ")
        .unwrap_or(reason)
        .to_owned()
}

/// Why `r` cannot be read as a verdict for a card of this kind, if it
/// cannot: a fixed reason, never a value from the result.
pub fn malformed(r: &CheckResult, container: bool) -> Option<&'static str> {
    if r.checker_version != CHECKER_VERSION {
        return Some("it was made by another checker version; check the card again");
    }
    if r.steps.len() != STEPS.len() {
        return Some("it does not list exactly the checker's 8 steps");
    }
    for (i, s) in r.steps.iter().enumerate() {
        if usize::from(s.step) != i + 1 || s.name != STEPS[i] {
            return Some("its steps are not the checker's 8 steps, in order, each once");
        }
    }
    // Every step passes up to the first that does not; that one failed
    // (or, step 7 only, was monitor only); every later one did not run.
    let first = r
        .steps
        .iter()
        .position(|s| !matches!(s.outcome, StepOutcome::Pass));
    if let Some(k) = first {
        match &r.steps[k].outcome {
            StepOutcome::Fail { .. } => {}
            // Step 7, or (PLAN Task 33 Batch 3) step 8.
            StepOutcome::MonitorOnly { .. } if k == 6 || k == 7 => {}
            _ => return Some("its step outcomes are not in the checker's order"),
        }
        if !r.steps[k + 1..]
            .iter()
            .all(|s| matches!(s.outcome, StepOutcome::NotRun))
        {
            return Some("its step outcomes are not in the checker's order");
        }
    }
    if r.steps[..6].iter().any(|s| !s.checks.is_empty()) {
        return Some("a step other than 7 lists sub-checks");
    }
    let s7 = &r.steps[6];
    if let Some(why) = step7_malformed(s7, container) {
        return Some(why);
    }
    // Step 8's sub-checks: the typed checks it read, in their order, each
    // once; none when it did not run.
    let s8 = &r.steps[7];
    let order = [
        crate::checker::check8::SERVICE,
        crate::checker::check8::PROCESS,
        crate::checker::check8::HTTP,
        crate::checker::check8::COMPOSE,
        crate::checker::check8::COMMAND,
    ];
    let mut at = 0;
    for c in &s8.checks {
        match order[at..].iter().position(|n| *n == c.name) {
            Some(i) => at += i + 1,
            None => return Some("step 8 does not list its sub-checks in order"),
        }
    }
    if matches!(s8.outcome, StepOutcome::NotRun) && !s8.checks.is_empty() {
        return Some("step 8 lists sub-checks it did not run");
    }
    // Its answer agrees with its sub-checks, as step 7's does: passed, all
    // passed; monitor only, at the first that did not pass; a failing one
    // with its class and reason, a passing one with neither.
    if s8
        .checks
        .iter()
        .any(|c| c.ok == (c.class.is_some() || c.reason.is_some()))
    {
        return Some("a step 8 sub-check's class and reason do not agree with its answer");
    }
    let first_bad = s8.checks.iter().find(|c| !c.ok);
    let agrees8 = match (&s8.outcome, first_bad) {
        (StepOutcome::Pass, None) | (StepOutcome::NotRun, None) => true,
        (StepOutcome::MonitorOnly { class, reason }, Some(c)) => {
            c.class.as_ref() == Some(class) && c.reason.as_ref() == Some(reason)
        }
        (StepOutcome::Fail { .. }, Some(_)) => true,
        _ => false,
    };
    if !agrees8 {
        return Some("step 8's answer does not agree with its sub-checks");
    }
    // The verdict agrees with the steps.
    let agrees = match (&r.verdict, first) {
        (Verdict::Accepted, None) => true,
        (
            Verdict::Failed {
                step,
                class,
                reason,
            },
            Some(k),
        ) => {
            usize::from(*step) == k + 1
                && matches!(&r.steps[k].outcome,
                    StepOutcome::Fail { class: c, reason: w } if c == class && w == reason)
        }
        (Verdict::MonitorOnly { class, reason }, Some(k @ (6 | 7))) => {
            matches!(&r.steps[k].outcome,
            StepOutcome::MonitorOnly { class: c, reason: w } if c == class && w == reason)
        }
        _ => false,
    };
    (!agrees).then_some("its verdict does not agree with its steps")
}

fn step7_malformed(s7: &StepResult, container: bool) -> Option<&'static str> {
    match &s7.outcome {
        StepOutcome::Fail { .. } | StepOutcome::NotRun => {
            return (!s7.checks.is_empty()).then_some("step 7 lists sub-checks it did not run");
        }
        StepOutcome::Pass | StepOutcome::MonitorOnly { .. } => {}
    }
    let account_ok = match s7
        .checks
        .iter()
        .find(|c| c.name == crate::checker::sub_check::ACCOUNT)
    {
        Some(c) => c.ok,
        None => return Some("step 7 does not list its sub-checks for this kind of card"),
    };
    let names: Vec<&str> = s7.checks.iter().map(|c| c.name.as_str()).collect();
    if names != step7_checks(container, account_ok) {
        return Some("step 7 does not list its sub-checks for this kind of card");
    }
    if s7
        .checks
        .iter()
        .any(|c| !c.ok && (c.class.is_none() || c.reason.is_none()))
    {
        return Some("a step 7 sub-check that did not pass has no reason");
    }
    // A passing sub-check carries no failure data (review P140-C1).
    // (`StepOutcome::Pass` has no fields, so a step cannot.)
    if s7
        .checks
        .iter()
        .any(|c| c.ok && (c.class.is_some() || c.reason.is_some()))
    {
        return Some("a step 7 sub-check that passed carries a failure class or reason");
    }
    let first_bad = s7.checks.iter().find(|c| !c.ok);
    match (&s7.outcome, first_bad) {
        (StepOutcome::Pass, None) => None,
        (StepOutcome::MonitorOnly { class, reason }, Some(c))
            if c.class.as_ref() == Some(class) && c.reason.as_ref() == Some(reason) =>
        {
            None
        }
        _ => Some("step 7's answer does not agree with its sub-checks"),
    }
}

/// The verdict of a stored result about a card of this kind (`container`
/// when its `[update]` is `container`).
pub fn reliability(r: &CheckResult, container: bool) -> Reliability {
    if let Some(why) = malformed(r, container) {
        return Reliability {
            yes: false,
            well_formed: false,
            failed: Some(FailedCheck {
                step: 0,
                name: "the stored checker result cannot be read".to_owned(),
                class: MALFORMED.to_owned(),
                reason: why.to_owned(),
            }),
            no_update: Some(NoUpdate::Perform),
            checks: Vec::new(),
        };
    }
    let mut checks = Vec::new();
    let mut failed: Option<FailedCheck> = None;
    for s in &r.steps {
        let (outcome, reason) = match &s.outcome {
            StepOutcome::Pass => ("passed", None),
            StepOutcome::Fail { class, reason } => {
                failed = Some(FailedCheck {
                    step: s.step,
                    name: s.name.clone(),
                    class: class.clone(),
                    reason: plain(reason),
                });
                ("failed", Some(plain(reason)))
            }
            // Validated: its first sub-check that did not pass names it.
            StepOutcome::MonitorOnly { reason, .. } => ("not passed", Some(plain(reason))),
            StepOutcome::NotRun => ("not run", None),
        };
        checks.push(CheckLine {
            step: s.step,
            name: s.name.clone(),
            outcome,
            reason,
            sub_check: false,
        });
        for c in &s.checks {
            let reason = c.reason.as_deref().map(plain);
            if !c.ok && failed.is_none() {
                failed = Some(FailedCheck {
                    step: s.step,
                    name: c.name.clone(),
                    class: c.class.clone().unwrap_or_default(),
                    reason: reason.clone().unwrap_or_default(),
                });
            }
            checks.push(CheckLine {
                step: s.step,
                name: c.name.clone(),
                outcome: if c.ok { "passed" } else { "not passed" },
                reason: if c.ok { None } else { reason },
                sub_check: true,
            });
        }
    }
    let no_update = failed.as_ref().map(|f| {
        if f.step == 7 && f.name == RESTORE_CHECK {
            NoUpdate::Undo
        } else {
            NoUpdate::Perform
        }
    });
    Reliability {
        yes: failed.is_none(),
        well_formed: true,
        failed,
        no_update,
        checks,
    }
}

/// The verdict of a stored run: its recorded state (`accepted`,
/// `monitor_only` or `failed`) and its stored result, if that parses. A
/// missing result, or one whose verdict is not the state recorded for the
/// run, is No and lists nothing (reviews P139-C1, C2). Shared by the row
/// and the click transaction (PLAN Task 27b), so both read one answer.
pub fn of_stored(state: &str, result: Option<&CheckResult>, container: bool) -> Reliability {
    let unreadable = |why: &str| Reliability {
        yes: false,
        well_formed: false,
        failed: Some(FailedCheck {
            step: 0,
            name: "the stored checker result cannot be read".to_owned(),
            class: MALFORMED.to_owned(),
            reason: why.to_owned(),
        }),
        no_update: Some(NoUpdate::Perform),
        checks: Vec::new(),
    };
    match result {
        None => unreadable("it is missing or does not parse"),
        Some(res) if res.verdict.state() != state => {
            unreadable("its verdict is not the one recorded for the run")
        }
        Some(res) => reliability(res, container),
    }
}
