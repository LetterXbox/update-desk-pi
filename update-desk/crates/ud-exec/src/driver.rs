//! The narrow interface between the run state machine and whatever chooses
//! the update's commands (PLAN Task 28 Part B; DESIGN 14.5 steps 3 and 5).
//!
//! In production Pi chooses them, in the update launch mode, through its
//! tools (Part C implements [`UpdateDriver`] over the tool socket). Here
//! the state machine hands the driver a [`RunTools`], through which the
//! desk admits only the item's own commands through the run's ledger,
//! during the step the desk opened, and answers each call itself; the
//! driver returns a
//! [`DriverReport`], Pi's claim, which the desk records and never trusts.
//! The desk, not the driver, backs up, verifies, restores and decides
//! quarantine; model output never authorizes anything.
//!
//! [`ScriptedDriver`] is the test implementation: a fixed list of calls
//! for the update and for each fix attempt.

use async_trait::async_trait;
use serde::Serialize;
use ud_core::checker::ItemAccount;
use ud_core::click::ClickItem;
use ud_core::machine::MachineSections;
use ud_root_proto::{Effect, Verb};
use ud_store::StoreError;

use crate::commands::{CommandAnswer, CommandResult};
use crate::run::RunTools;

/// What the driver is told of the item for a step.
#[derive(Debug, Clone, Copy)]
pub struct Brief<'a> {
    /// The item as its click snapshot holds it (the target version, the
    /// version before the run, the host and account).
    pub item: &'a ClickItem,
    /// The snapshot card's machine sections.
    pub sections: &'a MachineSections,
    /// The item's account: a system item's (the host's dedicated account,
    /// which reaches root only through the wrapper's verbs) or a
    /// user-level item's (no root at all; the desk refuses `ud_root` for
    /// it).
    pub account: &'a ItemAccount,
    /// A container item's backed-up effective configuration, by the
    /// SHA-256 its `compose-pull` and `compose-up` must name (PLAN Task 28
    /// Part B2c, **designer's call**: the wrapper refuses them under any
    /// other, and the driver has no other way to learn it); `None` for
    /// every other kind.
    pub compose_config: Option<&'a str>,
    /// Whether the item's installed version may be said (review P246-C2):
    /// not when an assistant card's run recorded it under a checker before
    /// the provenance rule.
    pub installed_shown: bool,
}

/// Why verification failed, given to a fix attempt (14.5 step 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Failure {
    /// 1 to [`crate::run::FIX_ATTEMPTS`].
    pub attempt: u32,
    /// Each check that failed, as the desk read it.
    pub checks: Vec<String>,
    /// The calls of the step before (the update, or the previous fix
    /// attempt) as its record keeps them, each with its answer (a failed
    /// command's result, redacted, as the ledger holds it): every call
    /// that started a command, which is not capped, and of the others
    /// (refusals, invalid calls, repeats the ledger answered) the first
    /// [`crate::run::KEPT_OTHER_CALLS`] (review P209-C2). What is not
    /// kept is counted in `omitted`.
    pub calls: Vec<ToolCall>,
    /// What `calls` leaves out of the step before, counted (review P211's
    /// note).
    pub omitted: Omitted,
    /// The fix window's end: no call is admitted after it.
    pub until: chrono::DateTime<chrono::Utc>,
}

/// What the record of a driver's step leaves out, counted (reviews
/// P209-C2, P211): the step's `ended` record holds the same counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Omitted {
    /// Calls the desk answered that the record does not keep, past
    /// [`crate::run::KEPT_OTHER_CALLS`].
    pub calls_not_kept: u64,
    /// Calls the handle refused without handing them to the desk.
    pub refused_unsent: RefusedUnsent,
}

/// The calls [`RunTools`] refused itself, without handing them to the
/// desk, by why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct RefusedUnsent {
    /// The desk already held [`crate::run::CALL_QUEUE`] calls waiting
    /// (review P209-C2).
    pub queue_full: u64,
    /// Larger than any the desk could send (reviews P209-C2, P211-C2).
    pub oversized: u64,
    /// Made after the step had ended (review P211-C1).
    pub after_end: u64,
}

/// What the driver reports at the end of a step: Pi's claim (its
/// `ud_item_report`), recorded with the run, never trusted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DriverReport {
    pub outcome: String,
    pub summary: String,
}

/// How the desk answered one call of the driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolAnswer {
    /// Admitted to the ledger (or refused by it, or answered from it).
    Command(CommandAnswer),
    /// Refused by the desk before anything was admitted or sent, and why:
    /// outside the driver's step, a call id reserved for the desk, a verb
    /// that is the desk's own (backup, restore), or a package the run's
    /// backup could not cover (14.5 *Coverage*: "the verb is refused, and
    /// Pi is told why").
    Refused(String),
}

impl ToolAnswer {
    /// The answer as one line for the run's record: a finished command by
    /// its id and how it ended, never its output, which the ledger keeps
    /// once, within its limit.
    pub fn describe(&self) -> String {
        match self {
            ToolAnswer::Refused(why) => format!("refused: {why}"),
            ToolAnswer::Command(CommandAnswer::Finished { command_id, result }) => {
                let how = match &**result {
                    CommandResult::Host(h) => format!(
                        "{} {}{}",
                        h.service_result,
                        h.exit_status.as_deref().unwrap_or("-"),
                        h.stopped
                            .as_deref()
                            .map(|s| format!(", stopped: {s}"))
                            .unwrap_or_default()
                    ),
                    CommandResult::Root(r) => format!(
                        "{}{}",
                        r.state,
                        r.outcome
                            .as_deref()
                            .and_then(|o| o.refused.as_ref())
                            .map(|f| format!(", refused: {}", f.code.as_str()))
                            .or_else(|| r.detail.as_deref().map(|d| format!(", {d}")))
                            .unwrap_or_default()
                    ),
                };
                format!("finished {command_id}: {how}")
            }
            ToolAnswer::Command(CommandAnswer::StillRunning { command_id }) => {
                format!("still running {command_id}")
            }
            ToolAnswer::Command(CommandAnswer::Uncertain { command_id, reason }) => {
                format!("uncertain {command_id}: {reason}")
            }
            ToolAnswer::Command(CommandAnswer::Refused(r)) => format!("refused: {r}"),
            ToolAnswer::Command(CommandAnswer::Invalid(s)) => format!("invalid: {s}"),
        }
    }
}

/// One call of the driver and its answer, as the run's record keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolCall {
    pub tool_call_id: String,
    /// `host` or `root`; `report` for an `ud_item_report` the driver
    /// refused (PLAN Task 28 Part C2: one for another item).
    pub tool: String,
    /// The command line, or the verb and its arguments.
    pub request: String,
    #[serde(serialize_with = "answer_text")]
    pub answer: ToolAnswer,
}

fn answer_text<S: serde::Serializer>(a: &ToolAnswer, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&a.describe())
}

/// Chooses the update's commands (14.5 steps 3 and 5). Each method may
/// call `tools` any number of times; the desk answers each, one at a time,
/// and refuses any outside the item's run, its step or its window. The
/// desk answers a call in its own future, not the driver's (review
/// P207-C1): a call whose future the driver drops or stops polling still
/// has its command followed to its end and recorded, and the step does not
/// end, nor anything after it start, until it has.
///
/// The desk takes one call at a time and holds at most
/// [`crate::run::CALL_QUEUE`] more waiting; a call beyond that, one too
/// large to send, or any call once the desk has ended the step, is
/// answered at once with a refusal and is not recorded beyond a count
/// (reviews P209-C2, P211-C1). A driver should await each answer before
/// its next call. Dropping a call's future frees nothing: the call stays
/// the desk's until it is answered.
///
/// **Each poll of a method's future must return promptly** (review
/// P209-C1): no synchronous busy loop, no blocking call. The desk polls
/// the driver's future on the run's own task, after its own supervision
/// (the step's watcher, its answering of calls and its idle check) at
/// every poll, so the driver is never polled ahead of them, and a driver
/// that spends the task's cooperative budget (a loop over ready Tokio
/// operations) delays them by at most one poll; but a poll that never
/// returns stops the whole run, its Stop and its deadlines included. The
/// rule covers a loop over the refusals above (review P211-C1): they are
/// answered without suspending, so a driver that calls again at once on
/// each would never return from its poll; such a loop must await
/// something that can be pending (its provider, a timer, a yield) between
/// calls. Part C's Pi driver, which reads Pi's tool socket between calls,
/// is built to this rule. After the desk ends a step, it drops the
/// driver's future once every call the desk took is answered and the
/// future has been polled since the last answer, or after a bounded grace
/// ([`crate::run::DELIVERY_GRACE_POLLS`] polls) regardless, so a driver
/// awaiting that answer has a poll in which to take it, and one that keeps
/// calling cannot hold the step open.
#[async_trait]
pub trait UpdateDriver: Send {
    /// Step 3: update the item.
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError>;

    /// Step 5: one fix attempt, given why verification failed.
    async fn fix(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        failure: &Failure,
    ) -> Result<DriverReport, StoreError>;

    /// Whether the state machine runs step 5 with this driver. The desk's
    /// own driver makes no fix attempts (DESIGN 15.2.8: "the `fix` hook is
    /// not called").
    fn fixes(&self) -> bool {
        true
    }

    /// After the update step: the desk's own driver stopped before it ran
    /// anything that changes packages, and how the item ends (an outcome
    /// and its detail): *origin changed since the click*, a plan that
    /// failed. The state machine ends the item so only after it has seen,
    /// from the step's own record, that no changing command ran; it then
    /// neither verifies nor restores. `None` for every other driver.
    fn stopped_before_change(&self) -> Option<(String, String)> {
        None
    }

    /// After the update step: a required step of the desk's own driver
    /// that failed after a change may have begun (the upgrade, or the
    /// card's restart), and why (review P318-C1). The state machine counts
    /// it among the verification's failures, so checks that pass never
    /// erase it: the item is captured, then restored. Stop and uncertainty
    /// keep their precedence, as the run's own checks come first. `None`
    /// for every other driver.
    fn step_failed(&self) -> Option<String> {
        None
    }

    /// After the update step: what the system packages row's plan would
    /// remove or hold back, when the desk's own driver stopped the item as
    /// *needs decision*. The state machine records it with the run's
    /// report. `None` for every other driver and outcome.
    fn blocked(&self) -> Option<ud_root_proto::Blocked> {
        None
    }
}

/// One scripted call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// `ud_host_run`: a command line as the item's account.
    Host { id: String, command: String },
    /// `ud_root`: one wrapper verb.
    Root {
        id: String,
        verb: Verb,
        effect_set: Option<Vec<Effect>>,
    },
}

impl Call {
    pub fn host(id: &str, command: &str) -> Call {
        Call::Host {
            id: id.into(),
            command: command.into(),
        }
    }

    pub fn root(id: &str, verb: Verb, effect_set: Option<Vec<Effect>>) -> Call {
        Call::Root {
            id: id.into(),
            verb,
            effect_set,
        }
    }
}

/// The run outcome of an item whose candidates' origins changed since the
/// click (PLAN Task 33 Batch 1; DESIGN 15.2.2): nothing was run.
pub const ORIGIN_CHANGED: &str = "origin_changed";

/// The system packages row's outcome when its plan would remove or hold
/// back a package: the item stops before any change, listing them.
pub const NEEDS_DECISION: &str = "needs_decision";

/// The system packages row's outcome when its plan changes a package of
/// the excluded set: nothing was changed.
pub const EXCLUDED_NEEDED: &str = "excluded_package_needed";

const EXCLUDED_PROBES: usize = 8;

/// The desk's own driver (PLAN Task 33 Batch 1; DESIGN 15.2.1, 15.2.8): a
/// fixed sequence for each built-in method, with no model and no provider.
/// Stage 1's first method is a tracked apt row: `apt-refresh`; `apt-plan`
/// of the card's packages, whose candidates' origins must be equivalent to
/// the ones the click froze; then `apt-upgrade` of those packages with the
/// plan's effect set, which the desk signs with the frozen origins, so the
/// wrapper compares them again inside the same call. The desk's backup
/// covers the effect set's packages before the upgrade is admitted (14.5
/// *Coverage*). Every other method stops before anything runs (the click
/// never offers one). It makes no fix attempts.
#[derive(Debug, Default)]
pub struct DeskDriver {
    stopped: Option<(String, String)>,
    failed: Option<String>,
    blocked: Option<ud_root_proto::Blocked>,
}

impl DeskDriver {
    pub fn new() -> DeskDriver {
        DeskDriver::default()
    }

    /// A required step failed after a change may have begun (review
    /// P318-C1): reported, and kept for [`UpdateDriver::step_failed`].
    fn fail(&mut self, summary: String) -> DriverReport {
        self.failed = Some(summary.clone());
        DriverReport {
            outcome: "failed".into(),
            summary,
        }
    }

    fn needs_decision(&mut self, b: ud_root_proto::Blocked) -> DriverReport {
        let mut parts = Vec::new();
        if !b.remove.is_empty() {
            parts.push(format!("it would remove {}", b.remove.join(", ")));
        }
        if !b.held_back.is_empty() {
            parts.push(format!("it holds back {}", b.held_back.join(", ")));
        }
        let detail = format!(
            "needs your decision: the plan of the selected packages cannot run as it is: {}; \
             nothing was changed",
            parts.join("; ")
        );
        self.blocked = Some(b);
        self.stop(NEEDS_DECISION, detail)
    }

    #[allow(clippy::type_complexity)]
    async fn system_plan(
        &mut self,
        tools: &mut RunTools<'_>,
        id: &str,
        packages: &[String],
    ) -> Result<
        Result<(Vec<Effect>, Vec<ud_root_proto::origin::AptOrigin>), DriverReport>,
        StoreError,
    > {
        let a = tools
            .root(id, Verb::AptPlanSystem(packages.to_vec()), None)
            .await?;
        match finished(&a) {
            Ok(o) => Ok(Ok((
                o.effect_set.clone().unwrap_or_default(),
                o.origins.clone().unwrap_or_default(),
            ))),
            Err(why) => Ok(Err(match root_outcome(&a) {
                Some(o)
                    if o.refused
                        .as_ref()
                        .is_some_and(|r| r.code == ud_root_proto::Refusal::SystemNeedsDecision)
                        && o.blocked
                            .as_ref()
                            .is_some_and(ud_root_proto::Blocked::valid) =>
                {
                    let b = o.blocked.clone().unwrap_or_default();
                    self.needs_decision(b)
                }
                _ => self.stop(
                    crate::prestart::NOT_STARTED,
                    format!("not started: the plan of the selected packages did not finish: {why}"),
                ),
            })),
        }
    }

    async fn restarts_refused(
        &mut self,
        tools: &mut RunTools<'_>,
        units: &[String],
    ) -> Result<Option<DriverReport>, StoreError> {
        for (n, unit) in units.iter().enumerate() {
            let a = tools
                .root(
                    &format!("restart-check-{}", n + 1),
                    Verb::Service {
                        action: ud_root_proto::ServiceAction::RestartCheck,
                        unit: unit.clone(),
                    },
                    None,
                )
                .await?;
            let judged = match finished(&a) {
                Ok(o) => o
                    .restart
                    .as_deref()
                    .filter(|j| j.unit == *unit)
                    .ok_or_else(|| "its answer is no judgment of that unit".to_owned()),
                Err(why) => Err(why),
            };
            let refusal = match judged {
                Ok(j) => &j.refusal,
                Err(why) => {
                    return Ok(Some(self.stop(
                        crate::prestart::NOT_STARTED,
                        format!(
                            "not started: whether {unit} can be restarted after the update \
                             could not be asked: {why}; nothing was changed"
                        ),
                    )));
                }
            };
            if let Some(r) = refusal {
                let load = r
                    .load
                    .as_deref()
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                return Ok(Some(self.stop(
                    crate::prestart::NOT_STARTED,
                    format!(
                        "not started: the restart of {unit} after the update would be refused: \
                         {} at {}{load}; nothing was changed",
                        r.code.as_str(),
                        r.unit
                    ),
                )));
            }
        }
        Ok(None)
    }

    async fn installed_now(
        &mut self,
        tools: &mut RunTools<'_>,
        names: &[String],
    ) -> Result<Result<std::collections::BTreeMap<String, String>, String>, StoreError> {
        let mut out = std::collections::BTreeMap::new();
        for (n, chunk) in names.chunks(ud_root_proto::verb::MAX_LIST).enumerate() {
            let a = tools
                .root(
                    &format!("installed-{}", n + 1),
                    Verb::DebInstalled(chunk.to_vec()),
                    None,
                )
                .await?;
            let o = match finished(&a) {
                Ok(o) => o,
                Err(why) => return Ok(Err(why)),
            };
            if !crate::run::names_exactly(o.installed.as_deref(), chunk) {
                return Ok(Err(crate::run::OTHER_PACKAGES.into()));
            }
            for x in o.installed.iter().flatten() {
                let installed = x
                    .status
                    .as_deref()
                    .is_some_and(|st| st.as_bytes().get(1) == Some(&b'i'));
                if let (true, Some(v)) = (installed, &x.version) {
                    out.insert(x.package.clone(), v.clone());
                }
            }
        }
        Ok(Ok(out))
    }

    async fn system(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        sys: &ud_core::click::SystemClick,
    ) -> Result<DriverReport, StoreError> {
        let frozen = &brief.item.apt_origins;
        let sel = &sys.selection;
        let packages = sel.selected_names();
        if frozen.is_empty() {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the click froze no candidate origins; click Update again".into(),
            ));
        }
        let a = tools.root("refresh-1", Verb::AptRefresh, None).await?;
        if let Err(why) = finished(&a) {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                format!("not started: apt-refresh did not finish: {why}"),
            ));
        }
        let mut names = packages.clone();
        names.extend(sel.excluded.iter().map(|(p, _)| p.clone()));
        names.sort();
        let installed = match self.installed_now(tools, &names).await? {
            Ok(m) => m,
            Err(why) => {
                return Ok(self.stop(
                    crate::prestart::NOT_STARTED,
                    format!("not started: dpkg's state could not be read: {why}"),
                ));
            }
        };
        if let Some((x, v)) = sel
            .excluded
            .iter()
            .find(|(x, v)| installed.get(x) != Some(v))
        {
            return Ok(self.stop(
                crate::prestart::CHANGED_SINCE_CLICK,
                format!(
                    "changed since the click: the excluded {x} is {} on the host, not the {v} \
                     the click froze; nothing was run",
                    installed.get(x).map_or("absent", String::as_str)
                ),
            ));
        }
        let (effects, origins) = match self.system_plan(tools, "plan-1", &packages).await? {
            Ok(x) => x,
            Err(report) => return Ok(report),
        };
        match ud_core::system::judge_plan(sel, &installed, &effects, None) {
            ud_core::system::PlanVerdict::Ok => {}
            ud_core::system::PlanVerdict::NeedsDecision(b) => return Ok(self.needs_decision(b)),
            ud_core::system::PlanVerdict::ChangedSinceClick(why) => {
                return Ok(self.stop(
                    crate::prestart::CHANGED_SINCE_CLICK,
                    format!("changed since the click: {why}; nothing was run"),
                ));
            }
            ud_core::system::PlanVerdict::ExcludedNeeded { excluded } => {
                let mut needs = None;
                if packages.len() == 1 {
                    needs = packages.first().cloned();
                } else {
                    for (n, p) in packages.iter().take(EXCLUDED_PROBES).enumerate() {
                        let id = format!("plan-alone-{}", n + 1);
                        let a = tools
                            .root(&id, Verb::AptPlanSystem(vec![p.clone()]), None)
                            .await?;
                        if let Ok(o) = finished(&a)
                            && o.effect_set.iter().flatten().any(|e| e.package == excluded)
                        {
                            needs = Some(p.clone());
                            break;
                        }
                    }
                }
                let who = needs.unwrap_or_else(|| "the selected packages".into());
                return Ok(self.stop(
                    EXCLUDED_NEEDED,
                    format!(
                        "excluded package needed: {who} requires a change to {excluded}; \
                         nothing was changed"
                    ),
                ));
            }
        }
        if let Err(package) =
            ud_root_proto::origin::covered(frozen, &installing(&packages, &effects))
        {
            return Ok(self.stop(
                crate::prestart::CHANGED_SINCE_CLICK,
                format!(
                    "changed since the click: {package} became upgradable after it and has no \
                     frozen origin; nothing was run"
                ),
            ));
        }
        if let Err((package, why)) = ud_root_proto::origin::compare(frozen, &origins) {
            return Ok(self.stop(
                ORIGIN_CHANGED,
                format!("origin changed since the click: {package}: {why}; nothing was run"),
            ));
        }
        if effects.is_empty() {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the plan has nothing to upgrade".into(),
            ));
        }
        if let Some(report) = self.restarts_refused(tools, &sys.restart).await? {
            return Ok(report);
        }
        let a = tools
            .root(
                "upgrade-1",
                Verb::AptUpgradeSystem(packages.clone()),
                Some(effects.clone()),
            )
            .await?;
        if let Some(why) = not_sent(&a) {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                format!("not started: apt-upgrade-system was not sent: {why}"),
            ));
        }
        if let Err(why) = finished(&a) {
            return Ok(match root_outcome(&a) {
                Some(o) if !o.changed && o.complete => {
                    let origin = o
                        .refused
                        .as_ref()
                        .is_some_and(|r| r.code == ud_root_proto::Refusal::OriginChanged);
                    if origin {
                        self.stop(
                            ORIGIN_CHANGED,
                            format!(
                                "origin changed since the click (the wrapper's check inside \
                                 apt-upgrade-system): {}; nothing was installed",
                                o.package.as_deref().unwrap_or("a package")
                            ),
                        )
                    } else {
                        self.stop(
                            crate::prestart::NOT_STARTED,
                            format!(
                                "not started: apt-upgrade-system was refused before any change: \
                                 {why}"
                            ),
                        )
                    }
                }
                _ => self.fail(format!("apt-upgrade-system did not finish: {why}")),
            });
        }
        for (n, unit) in sys.restart.iter().enumerate() {
            let r = tools
                .root(
                    &format!("restart-{}", n + 1),
                    Verb::Service {
                        action: ud_root_proto::ServiceAction::Restart,
                        unit: unit.clone(),
                    },
                    None,
                )
                .await?;
            if let Err(why) = finished(&r) {
                return Ok(self.fail(format!(
                    "apt-upgrade-system finished; the restart of {unit} did not: {why}"
                )));
            }
        }
        Ok(DriverReport {
            outcome: "upgraded".into(),
            summary: format!(
                "apt-upgrade-system of {} package(s) finished, {} package(s) in its effect set; \
                 {} tracked unit(s) restarted",
                packages.len(),
                effects.len(),
                sys.restart.len()
            ),
        })
    }

    async fn npm(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        package: &str,
        prefix: &str,
    ) -> Result<DriverReport, StoreError> {
        let Some(origin) = &brief.item.npm_origin else {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the click froze no npm origin for the item".into(),
            ));
        };
        let command = npm_install_command(
            prefix,
            &origin.registry,
            package,
            &brief.item.target_version,
        );
        let a = tools.host_run("npm-install-1", &command).await?;
        match host_finished(&a) {
            Ok(()) => Ok(DriverReport {
                outcome: "updated".into(),
                summary: format!(
                    "installed {package}@{} in {prefix} from {}",
                    brief.item.target_version, origin.registry
                ),
            }),
            Err(why) => Ok(self.fail(format!("npm install did not finish: {why}"))),
        }
    }

    fn stop(&mut self, outcome: &str, detail: String) -> DriverReport {
        self.stopped = Some((outcome.to_owned(), detail.clone()));
        DriverReport {
            outcome: "stopped".into(),
            summary: detail,
        }
    }

    async fn apt(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
        packages: &[String],
    ) -> Result<DriverReport, StoreError> {
        let frozen = &brief.item.apt_origins;
        if frozen.is_empty() {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the click froze no candidate origins (a click from before origin \
                 binding); click Update again"
                    .into(),
            ));
        }
        let a = tools.root("refresh-1", Verb::AptRefresh, None).await?;
        if let Err(why) = finished(&a) {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                format!("not started: apt-refresh did not finish: {why}"),
            ));
        }
        let a = tools
            .root("plan-1", Verb::AptPlan(packages.to_vec()), None)
            .await?;
        let plan = match finished(&a) {
            Ok(o) => o.clone(),
            Err(why) => {
                return Ok(self.stop(
                    crate::prestart::NOT_STARTED,
                    format!("not started: the plan did not finish: {why}"),
                ));
            }
        };
        let now = plan.origins.clone().unwrap_or_default();
        // Review P317-C1: a card package that became upgradable after the
        // click has no frozen origin: *changed since the click*.
        if let Err(package) = ud_root_proto::origin::covered(
            frozen,
            &installing(packages, plan.effect_set.as_deref().unwrap_or_default()),
        ) {
            return Ok(self.stop(
                crate::prestart::CHANGED_SINCE_CLICK,
                format!(
                    "changed since the click: {package} became upgradable after it and has no \
                     frozen origin; nothing was run"
                ),
            ));
        }
        if let Err((package, why)) = ud_root_proto::origin::compare(frozen, &now) {
            return Ok(self.stop(
                ORIGIN_CHANGED,
                format!("origin changed since the click: {package}: {why}; nothing was run"),
            ));
        }
        let Some(effects) = plan.effect_set.filter(|e| !e.is_empty()) else {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the plan has nothing to upgrade".into(),
            ));
        };
        let unit = match brief.account {
            ItemAccount::Root(_) => brief.sections.health.unit.clone(),
            _ => None,
        };
        if let Some(report) = self.restarts_refused(tools, unit.as_slice()).await? {
            return Ok(report);
        }
        let a = tools
            .root(
                "upgrade-1",
                Verb::AptUpgrade(packages.to_vec()),
                Some(effects.clone()),
            )
            .await?;
        if let Some(why) = not_sent(&a) {
            return Ok(self.stop(
                crate::prestart::NOT_STARTED,
                format!("not started: apt-upgrade was not sent: {why}"),
            ));
        }
        match finished(&a) {
            Ok(o) => {
                // Review P317-C4: a renewal the wrapper's revalidation saw is
                // recorded whatever follows.
                let renewed: Vec<&str> = frozen
                    .iter()
                    .filter(|f| {
                        o.origins
                            .iter()
                            .flatten()
                            .any(|n| n.package == f.package && ud_root_proto::origin::renewed(f, n))
                    })
                    .map(|f| f.package.as_str())
                    .collect();
                let renewal = if renewed.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; the Release file of {} was renewed equivalently since the click",
                        renewed.join(", ")
                    )
                };
                // Review P317-C5 (DESIGN 15.2.1): the card's unit restarted
                // after the upgrade, through the signed `service` verb under
                // the ledger, before the desk verifies.
                if let Some(unit) = &unit {
                    let r = tools
                        .root(
                            "restart-1",
                            Verb::Service {
                                action: ud_root_proto::ServiceAction::Restart,
                                unit: unit.clone(),
                            },
                            None,
                        )
                        .await?;
                    if let Err(why) = finished(&r) {
                        return Ok(self.fail(format!(
                            "apt-upgrade finished; the restart of {unit} did not: {why}{renewal}"
                        )));
                    }
                }
                let summary = format!(
                    "apt-upgrade of {} finished, {} package(s) in its effect set, its unit \
                     restarted where the card names one{renewal}",
                    packages.join(", "),
                    effects.len()
                );
                Ok(DriverReport {
                    outcome: "upgraded".into(),
                    summary,
                })
            }
            Err(why) => match root_outcome(&a) {
                // Refused before the package step: nothing installed.
                Some(o) if !o.changed && o.complete => {
                    let origin = o
                        .refused
                        .as_ref()
                        .is_some_and(|r| r.code == ud_root_proto::Refusal::OriginChanged);
                    if origin {
                        Ok(self.stop(
                            ORIGIN_CHANGED,
                            format!(
                                "origin changed since the click (the wrapper's check inside \
                                 apt-upgrade): {}; nothing was installed",
                                o.package.as_deref().unwrap_or("a package")
                            ),
                        ))
                    } else {
                        Ok(self.stop(
                            crate::prestart::NOT_STARTED,
                            format!(
                                "not started: apt-upgrade was refused before any change: {why}"
                            ),
                        ))
                    }
                }
                _ => Ok(self.fail(format!("apt-upgrade did not finish: {why}"))),
            },
        }
    }
}

/// The card's packages the effect set installs (they have a candidate).
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The start of every account npm command: a fresh private directory in
/// `$d`, removed on every exit, a setup failure or a catchable signal
/// included (review P348 finding 5), the command's own status kept; the
/// command runs from it, with two empty configuration files there.
macro_rules! npm_private_dir {
    () => {
        r#"d=$(TMPDIR=/tmp /usr/bin/mktemp -d) || exit 1; trap '/usr/bin/rm -rf "$d"' EXIT; trap 'exit 129' HUP; trap 'exit 130' INT; trap 'exit 143' TERM; cd "$d" || exit 1; : > "$d/user.npmrc"; : > "$d/global.npmrc"; "#
    };
}

/// The registry's document at the address `$1` (from
/// [`ud_core::npm_bins::version_document_url`]), read through the account's
/// login by the host's `node` under the install's environment, from a fresh
/// private directory: one `GET`, no redirect followed, at most
/// [`ud_core::npm_bins::MANIFEST_LIMIT`] bytes. Anything but a `200` exits
/// non-zero.
pub const NPM_VERSION_DOCUMENT: &str = concat!(
    r#"u=$1; "#,
    npm_private_dir!(),
    r#"/usr/bin/env -i HOME="$HOME" PATH=/usr/bin:/bin LC_ALL=C node -e '"#,
    r#"const u=new URL(process.argv[1]);"#,
    r#"const m=u.protocol==="https:"?require("https"):u.protocol==="http:"?require("http"):null;"#,
    r#"if(!m){process.stderr.write("not an http address\n");process.exit(64)}"#,
    r#"const q=m.get(u,{headers:{accept:"application/json"}},r=>{"#,
    r#"if(r.statusCode!==200){process.stderr.write("HTTP "+r.statusCode+"\n");r.resume();process.exitCode=3;return}"#,
    r#"const c=[];let n=0;"#,
    r#"r.on("data",d=>{n+=d.length;if(n>1048576){process.stderr.write("too large\n");process.exit(4)}c.push(d)});"#,
    r#"r.on("end",()=>process.stdout.write(Buffer.concat(c)))});"#,
    r#"q.setTimeout(30000,()=>q.destroy(new Error("timed out")));"#,
    r#"q.on("error",e=>{process.stderr.write(String(e.message)+"\n");process.exit(2)})"#,
    r#"' "$u"; exit $?"#
);

/// The account npm method's one command (DESIGN 15.2.1): the host's `npm`
/// on a fixed `PATH`, under a fixed environment, with the account's own
/// npm files unread, installing exactly the target from the frozen
/// registry into the card's prefix. Its user and global configuration are
/// two empty files the command makes in a fresh private directory, since
/// npm refuses one file loaded as both; it runs from that directory, and
/// names a scoped package's registry for its scope too.
pub fn npm_install_command(prefix: &str, registry: &str, package: &str, target: &str) -> String {
    let scoped = match package.strip_prefix('@').and_then(|p| p.split_once('/')) {
        Some((scope, _)) => format!(" {}", quoted(&format!("--@{scope}:registry={registry}"))),
        None => String::new(),
    };
    format!(
        concat!(
            npm_private_dir!(),
            "/usr/bin/env -i HOME=\"$HOME\" PATH=/usr/bin:/bin LC_ALL=C npm install --global \
             --prefix {} --registry {}{} --userconfig \"$d/user.npmrc\" --globalconfig \
             \"$d/global.npmrc\" --no-audit --no-fund --no-update-notifier -- {}; exit $?"
        ),
        quoted(prefix),
        quoted(registry),
        scoped,
        quoted(&format!("{package}@{target}"))
    )
}

fn host_finished(a: &ToolAnswer) -> Result<(), String> {
    match a {
        ToolAnswer::Refused(why) => Err(format!("refused: {why}")),
        ToolAnswer::Command(CommandAnswer::Finished { result, .. }) => match &**result {
            CommandResult::Host(h)
                if h.service_result == "success" && h.exit_status.as_deref() == Some("0") =>
            {
                Ok(())
            }
            CommandResult::Host(h) => Err(format!(
                "{} {}",
                h.service_result,
                h.exit_status.as_deref().unwrap_or("-")
            )),
            CommandResult::Root(_) => Err("not an account command".into()),
        },
        ToolAnswer::Command(other) => Err(format!("{other:?}")),
    }
}

pub(crate) fn installing(packages: &[String], effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter(|e| e.candidate.is_some() && packages.contains(&e.package))
        .map(|e| e.package.clone())
        .collect()
}

/// The wrapper's outcome of a finished root call, if it has one.
pub(crate) fn root_outcome(a: &ToolAnswer) -> Option<&ud_root_proto::Outcome> {
    match a {
        ToolAnswer::Command(CommandAnswer::Finished { result, .. }) => match &**result {
            CommandResult::Root(r) => r.outcome.as_deref(),
            CommandResult::Host(_) => None,
        },
        _ => None,
    }
}

fn not_sent(a: &ToolAnswer) -> Option<String> {
    match a {
        ToolAnswer::Refused(why) => Some(why.clone()),
        ToolAnswer::Command(CommandAnswer::Refused(_) | CommandAnswer::Invalid(_)) => {
            Some(a.describe())
        }
        ToolAnswer::Command(_) => None,
    }
}

/// A root call that ended without a refusal: its outcome; else why not.
fn finished(a: &ToolAnswer) -> Result<&ud_root_proto::Outcome, String> {
    match a {
        ToolAnswer::Command(CommandAnswer::Finished { result, .. }) => match &**result {
            CommandResult::Root(r) => crate::run::verb_ok(r),
            CommandResult::Host(_) => Err("not a root command".into()),
        },
        other => Err(other.describe()),
    }
}

/// Whether a call of the step may have changed the host's packages: a
/// root command other than `apt-refresh` and `apt-plan` that was admitted
/// and is not known to have ended unchanged (PLAN Task 33 Batch 1).
pub(crate) fn may_have_changed(c: &ToolCall) -> bool {
    let read_only = [
        "apt-refresh ",
        "apt-plan ",
        "apt-plan-system ",
        "deb-installed ",
        "service restart-check ",
    ]
    .iter()
    .any(|v| c.request.starts_with(v) || c.request == v.trim_end());
    if read_only || c.tool != "root" {
        return c.tool == "host" && matches!(c.answer, ToolAnswer::Command(_));
    }
    match &c.answer {
        ToolAnswer::Refused(_) => false,
        ToolAnswer::Command(CommandAnswer::Refused(_) | CommandAnswer::Invalid(_)) => false,
        a @ ToolAnswer::Command(CommandAnswer::Finished { .. }) => {
            !root_outcome(a).is_some_and(|o| !o.changed && o.complete)
        }
        ToolAnswer::Command(_) => true,
    }
}

#[async_trait]
impl UpdateDriver for DeskDriver {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        self.stopped = None;
        self.failed = None;
        self.blocked = None;
        if let Some(sys) = &brief.item.system {
            let sys = sys.clone();
            return self.system(tools, brief, &sys).await;
        }
        match &brief.sections.update {
            ud_core::machine::Update::Apt { packages } => {
                let packages = packages.clone();
                self.apt(tools, brief, &packages).await
            }
            ud_core::machine::Update::Npm { package, prefix } => {
                let (package, prefix) = (package.clone(), prefix.clone());
                self.npm(tools, brief, &package, &prefix).await
            }
            _ => Ok(self.stop(
                crate::prestart::NOT_STARTED,
                "not started: the desk does not perform this update method yet".into(),
            )),
        }
    }

    async fn fix(
        &mut self,
        _tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
        _failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        Ok(DriverReport {
            outcome: "none".into(),
            summary: "the desk's own driver makes no fix attempts".into(),
        })
    }

    fn fixes(&self) -> bool {
        false
    }

    fn stopped_before_change(&self) -> Option<(String, String)> {
        self.stopped.clone()
    }

    fn step_failed(&self) -> Option<String> {
        self.failed.clone()
    }

    fn blocked(&self) -> Option<ud_root_proto::Blocked> {
        self.blocked.clone()
    }
}

/// A driver for tests: the update's calls, then each fix attempt's, in
/// order; it reports what it was scripted to, and keeps every answer and
/// every failure it was given, for the test to read.
#[derive(Debug, Default)]
pub struct ScriptedDriver {
    pub update: Vec<Call>,
    /// The calls of fix attempt 1, 2 and 3; a missing attempt makes none.
    pub fixes: Vec<Vec<Call>>,
    /// What it reports after each step.
    pub report: DriverReport,
    /// Every answer, by step (`update`, `fix-1`, ...).
    pub answers: Vec<(String, ToolAnswer)>,
    /// Every failure a fix attempt was given.
    pub failures: Vec<Failure>,
}

impl ScriptedDriver {
    async fn play(
        &mut self,
        step: &str,
        calls: Vec<Call>,
        tools: &mut RunTools<'_>,
    ) -> Result<(), StoreError> {
        for c in calls {
            let a = match c {
                Call::Host { id, command } => tools.host_run(&id, &command).await?,
                Call::Root {
                    id,
                    verb,
                    effect_set,
                } => tools.root(&id, verb, effect_set).await?,
            };
            self.answers.push((step.to_owned(), a));
        }
        Ok(())
    }
}

#[async_trait]
impl UpdateDriver for ScriptedDriver {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        let calls = std::mem::take(&mut self.update);
        self.play("update", calls, tools).await?;
        Ok(self.report.clone())
    }

    async fn fix(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
        failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        self.failures.push(failure.clone());
        let n = usize::try_from(failure.attempt).unwrap_or(usize::MAX);
        let calls = self
            .fixes
            .get_mut(n.wrapping_sub(1))
            .map(std::mem::take)
            .unwrap_or_default();
        self.play(&format!("fix-{}", failure.attempt), calls, tools)
            .await?;
        Ok(self.report.clone())
    }
}
