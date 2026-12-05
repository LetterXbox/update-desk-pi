//! Card health-unit operations. No package-file exemption applies here.
use crate::{Fail, program, state, step, systemd, units};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::time::Duration;
use ud_root_proto::{
    ListeningSocket, Outcome, Refusal, Refused, RestartJudgment, RestartRefusal, RestartVerdict,
    ServiceAction, SystemServiceReport,
};

const CAP: usize = 4 * 1024 * 1024;
const LIMIT: usize = 65_536;
fn failed() -> Fail {
    Fail::new(Refusal::ServiceFailed)
}

/// Directed jobs plus possible later lifecycle effects. Only Stop effects
/// on non-root, never-started units may use the coordinator's idle rule.
/// Redundant starts keep structural edges but omit a new lifecycle and,
/// as the action does not act on the unit, the unit-type refusals. A hook
/// target always gets an explicit lifecycle (P187), and no start is
/// redundant for a unit that a non-pruned Stop anywhere in the closure
/// reaches (P189, see [`safe`]).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Start,
    Stop,
    Restart,
    Verify,
    Lifecycle,
    // Becomes Stop only when the dependency has StopWhenUnneeded=yes.
    Release,
    Want,
    Conflict,
}

impl Effect {
    fn as_str(self) -> &'static str {
        match self {
            Effect::Start => "start",
            Effect::Stop => "stop",
            Effect::Restart => "restart",
            Effect::Verify => "verify",
            Effect::Lifecycle => "lifecycle",
            Effect::Release => "release",
            Effect::Want => "wanted start",
            Effect::Conflict => "conflict stop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stuck {
    fail: Refusal,
    unit: String,
    load: Option<String>,
    firm: bool,
}

impl From<Stuck> for Fail {
    fn from(s: Stuck) -> Fail {
        Fail::new(s.fail)
    }
}
const UNIT_COUNT: usize = 4096;
const UNIT_DEPTH: usize = 64;
fn idle(u: &units::show::Shown) -> bool {
    u.load == "loaded" && u.active == "inactive" && u.job.is_empty()
}
fn running(u: &units::show::Shown) -> bool {
    u.load == "loaded" && u.active == "active" && u.job.is_empty()
}
/// A current and complete view; every observed unit needs this.
fn fresh(u: &units::show::Shown) -> Result<(), Fail> {
    if u.need_reload {
        return Err(Fail::new(Refusal::UnitViewStale));
    }
    if !u.service_complete {
        return Err(Fail::new(Refusal::UnitQueryFailed));
    }
    Ok(())
}
/// A loaded unit that some effect reaches.
fn view(u: &units::show::Shown) -> Result<(), Fail> {
    fresh(u)?;
    if u.load != "loaded" {
        return Err(Fail::new(Refusal::UnitQueryFailed));
    }
    Ok(())
}
/// Unit-type refusals, for every effect except a redundant start
/// (**designer's call, coordinator, P186**; P189 restricts redundancy). A
/// Stop cannot create a per-connection instance, so `Accept=yes` refuses
/// every other effect (**designer's call, P186**); devices refuse every
/// other effect.
fn kind(u: &units::show::Shown, effect: Effect) -> Result<(), Fail> {
    if u.accept && effect != Effect::Stop {
        return Err(Fail::new(Refusal::UnitSocketAcceptUnsupported));
    }
    if std::iter::once(&u.id)
        .chain(&u.names)
        .any(|n| n.ends_with(".device"))
        || !u.relations["Following"].is_empty()
    {
        return Err(Fail::new(Refusal::UnitDeviceUnsupported));
    }
    Ok(())
}
fn full(u: &units::show::Shown, hooks: bool) -> Result<(), Fail> {
    if std::iter::once(&u.id)
        .chain(&u.names)
        .any(|n| ud_root_proto::SYSTEMD_SPECIAL_UNITS.contains(&n.as_str()))
    {
        return Err(Fail::new(Refusal::UnitRebootDependency));
    }
    // Review P285-C1: an action other than `none` can reboot or stop the
    // host (every value systemd takes in system mode does; an unknown one
    // is refused the same way), so it is the reboot action's refusal, one
    // the owner's approval alone could pass.
    if u.actions.iter().any(|a| a != "none") {
        return Err(Fail::new(Refusal::UnitRebootAction));
    }
    if !hooks {
        return Ok(());
    }
    job_modes(u)
}
/// The unit's own `OnSuccessJobMode` and `OnFailureJobMode`: only `fail`,
/// `replace` or `replace-irreversibly` (review P324-C6: a check of the unit
/// itself, apart from the dependency walk, so the status read keeps it).
fn job_modes(u: &units::show::Shown) -> Result<(), Fail> {
    for mode in ["OnSuccessJobMode", "OnFailureJobMode"] {
        let mode = u.hook_modes.get(mode).ok_or_else(failed)?;
        if !matches!(mode.as_str(), "fail" | "replace" | "replace-irreversibly") {
            return Err(Fail::new(Refusal::UnitUnsafeDependency));
        }
    }
    Ok(())
}
fn absent(name: &str, u: &units::show::Shown) -> Result<(), Fail> {
    if ud_root_proto::SYSTEMD_SPECIAL_UNITS.contains(&name) {
        return Err(Fail::new(Refusal::UnitRebootDependency));
    }
    full(u, true)?;
    kind(u, Effect::Start)?;
    let itself = u.id == name && u.names.iter().all(|n| n == name);
    let bare = units::names::Name::parse(name).is_none_or(|n| n.is_template());
    if u.load != "not-found" || u.active != "inactive" || !u.job.is_empty() || !itself || bare {
        return Err(Fail::new(Refusal::UnitQueryFailed));
    }
    Ok(())
}
fn safe(unit: &str, action: ServiceAction) -> Result<BTreeMap<String, units::show::Shown>, Stuck> {
    walk(unit, action, &mut units::show::show_service)
}
fn walk(
    unit: &str,
    action: ServiceAction,
    show: &mut dyn FnMut(&str) -> Result<units::show::Shown, units::show::Unshown>,
) -> Result<BTreeMap<String, units::show::Shown>, Stuck> {
    let effect = match action {
        ServiceAction::Start => Effect::Start,
        ServiceAction::Stop => Effect::Stop,
        ServiceAction::Restart | ServiceAction::Status | ServiceAction::RestartCheck => {
            Effect::Restart
        }
    };
    // Rule 1 (P189, designer's call, the coordinator's): a Start is never
    // redundant for a unit, by canonical identity, that any non-pruned Stop
    // effect anywhere in the closure reaches, whatever the order or event.
    // A pruned stop does nothing, so it does not count.
    let mut queue = VecDeque::from([(unit.to_owned(), effect, 0)]);
    let mut seen = BTreeSet::from([(unit.to_owned(), effect)]);
    let mut conditional = BTreeSet::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut views: BTreeMap<String, units::show::Shown> = BTreeMap::new();
    let mut unprunable = BTreeSet::from([unit.to_owned()]);
    let mut hook_ids = BTreeSet::new();
    // Canonical ids a non-pruned Stop reaches, and starts judged redundant
    // before that stop was found (re-queued then as real starts).
    let mut stopped = BTreeSet::new();
    let mut pending: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    let mut push = |queue: &mut VecDeque<_>, (name, effect): (String, Effect), depth| {
        let reached = match effect {
            Effect::Want | Effect::Conflict => &mut conditional,
            _ => &mut seen,
        };
        if !reached.insert((name.clone(), effect)) {
            return Ok(());
        }
        if reached.len() >= UNIT_COUNT || depth >= UNIT_DEPTH {
            return Err(Stuck {
                fail: Refusal::UnitCheckLimit,
                unit: name,
                load: None,
                firm: true,
            });
        }
        queue.push_back((name, effect, depth));
        Ok(())
    };
    while let Some((name, effect, depth)) = queue.pop_front() {
        if !views.contains_key(&name) {
            let shown = show(&name).map_err(|e| Stuck {
                fail: Refusal::UnitQueryFailed,
                unit: name.clone(),
                load: None,
                firm: e == units::show::Unshown::Unreadable,
            })?;
            views.insert(name.clone(), shown);
        }
        let u = &views[&name];
        let stuck = |f: Fail| stuck_at(&name, effect, u, f.code);
        fresh(u).map_err(stuck)?;
        // Releasing a dependency can stop it only with this configuration.
        // Keep even the negative evidence for the pre-submission re-read.
        // A dependency that is not loaded (stock graphical.target's
        // not-found display manager) has none, so no effect (P186).
        let effect = if effect == Effect::Release {
            if !u.stop_when_unneeded {
                continue;
            }
            Effect::Stop
        } else {
            effect
        };
        if matches!(effect, Effect::Want | Effect::Conflict) {
            if u.load == "not-found" {
                absent(&name, u).map_err(stuck)?;
                missing.insert(name.clone());
            } else {
                let present = if effect == Effect::Want {
                    Effect::Start
                } else {
                    Effect::Stop
                };
                push(&mut queue, (name.clone(), present), depth)?;
            }
            continue;
        }
        view(u).map_err(stuck)?;
        let redundant_start = effect == Effect::Start && running(u) && !stopped.contains(&u.id);
        if redundant_start {
            pending
                .entry(u.id.clone())
                .or_default()
                .push((name.clone(), depth));
        }
        if !redundant_start {
            kind(u, effect).map_err(stuck)?;
        }
        if effect != Effect::Stop {
            unprunable.insert(name.clone());
        }
        let pruned = effect == Effect::Stop && !unprunable.contains(&name) && idle(u);
        if effect == Effect::Stop && !pruned && stopped.insert(u.id.clone()) {
            // A non-redundant start is the redundant one plus its lifecycle,
            // which carries the type, hook and action checks.
            for (n, d) in pending.remove(&u.id).unwrap_or_default() {
                push(&mut queue, (n, Effect::Lifecycle), d + 1)?;
            }
        }
        if !pruned {
            full(u, !redundant_start).map_err(stuck)?;
            if !redundant_start {
                hook_ids.insert(u.id.clone());
            }
        }
        let mut edges: Vec<(String, Effect)> = Vec::new();
        let mut follow = |properties: &[&str], next| {
            for property in properties {
                if let Some(names) = u.relations.get(*property) {
                    edges.extend(names.iter().map(|n| (n.clone(), next)));
                }
            }
        };
        if matches!(effect, Effect::Start | Effect::Restart | Effect::Verify) {
            follow(&["Requires", "BindsTo", "Upholds"], Effect::Start);
            follow(&["Wants"], Effect::Want);
            // An upholder restarts its target whenever it stops, while the
            // upholder is active: a fresh lifecycle even if running now (P186).
            follow(&["Upholds"], Effect::Lifecycle);
            // A later trigger firing may activate a currently running unit
            // after it has stopped. It is not a redundant prerequisite job.
            follow(&["Triggers", "Unit"], Effect::Start);
            follow(&["Triggers", "Unit"], Effect::Lifecycle);
            follow(&["Requisite"], Effect::Verify);
            follow(&["Conflicts", "ConflictedBy"], Effect::Conflict);
        }
        if matches!(effect, Effect::Stop | Effect::Restart) {
            // Structural stop propagation remains even for redundant idle jobs.
            let next = if effect == Effect::Restart {
                Effect::Restart
            } else {
                Effect::Stop
            };
            follow(
                &["RequiredBy", "BoundBy", "RequisiteOf", "ConsistsOf"],
                next,
            );
            follow(&["PropagatesStopTo"], Effect::Stop);
        }
        if matches!(effect, Effect::Stop | Effect::Lifecycle) && !pruned {
            // A hook runs after this unit's transition, so the admission view
            // does not describe its job: an explicit lifecycle (P187).
            follow(&["OnSuccess", "OnFailure"], Effect::Start);
            follow(&["OnSuccess", "OnFailure"], Effect::Lifecycle);
            // A trigger recheck can fail even if the triggering unit is active.
            follow(&["TriggeredBy"], Effect::Start);
            follow(&["TriggeredBy"], Effect::Lifecycle);
            follow(
                &["Requires", "Wants", "BindsTo", "Requisite", "Upholds"],
                Effect::Release,
            );
        }
        if matches!(effect, Effect::Start | Effect::Restart | Effect::Verify) && !redundant_start {
            // Verify retains P181's conservative full-lifecycle envelope.
            // The unit's own later failure, exit or restart is a separate event.
            edges.push((name.clone(), Effect::Lifecycle));
        }
        if effect == Effect::Lifecycle {
            edges.push((name.clone(), Effect::Stop));
            // Automatic restart is a service mechanism, not a slice/target
            // lifecycle. Do not invent restart jobs for other unit types.
            if u.id.ends_with(".service") {
                edges.push((name.clone(), Effect::Restart));
            }
        }
        if effect == Effect::Stop && !pruned && !u.relations["UpheldBy"].is_empty() {
            // An upholder starts this unit; stopping it does not start/stop
            // the upholder itself. This activation follows a stop, so it
            // gets a lifecycle even when the initial view was active.
            edges.push((name.clone(), Effect::Start));
            edges.push((name.clone(), Effect::Lifecycle));
        }
        for edge in edges {
            push(&mut queue, edge, depth + 1)?;
        }
    }
    // Alias spellings must not let a started unit borrow stop-only pruning.
    let full_ids: BTreeSet<_> = unprunable
        .iter()
        .filter_map(|n| views.get(n))
        .map(|u| u.id.clone())
        .collect();
    for (name, u) in &views {
        if full_ids.contains(&u.id) {
            full(u, hook_ids.contains(&u.id))
                .map_err(|f| stuck_at(name, Effect::Lifecycle, u, f.code))?;
        }
        if u.load != "not-found"
            && let Some(n) = std::iter::once(&u.id)
                .chain(&u.names)
                .find(|n| missing.contains(*n))
        {
            return Err(stuck_at(n, Effect::Want, u, Refusal::UnitViewStale));
        }
    }
    Ok(views)
}
fn stuck_at(name: &str, effect: Effect, u: &units::show::Shown, fail: Refusal) -> Stuck {
    let _ = writeln!(
        std::io::stdout(),
        "ud-root: the walk ends at {name} ({}, {}): {}",
        effect.as_str(),
        u.load,
        fail.as_str()
    );
    Stuck {
        fail,
        unit: name.to_owned(),
        load: (u.load != "loaded").then(|| u.load.clone()),
        firm: fail != Refusal::UnitViewStale,
    }
}
fn recheck(views: &BTreeMap<String, units::show::Shown>, pass: &str) -> Result<(), Fail> {
    // Review P330 (fact 1's gap): every judged unit is read again, and every
    // one that moved is logged, before the attempt is refused.
    let mut refusal: Option<Fail> = None;
    for (name, before) in views {
        let now = units::show::show_service(name)?;
        // Equality keeps load state and the unit-type evidence as judged;
        // the relations compare as sets per property (P330's ruling on (c)).
        if !units::show::same_view(before, &now) || now.need_reload || !now.service_complete {
            // Review P329: which unit moved, and in which pass, for the
            // record (a unit name is a plain unit name, nothing secret).
            // The coordinator's fact 1: and which of its properties, with
            // the old and new values, scrubbed (`show::differences`).
            let _ = writeln!(
                std::io::stdout(),
                "ud-root: the view of {name} changed since the walk ({pass})"
            );
            for d in units::show::differences(before, &now) {
                let _ = writeln!(std::io::stdout(), "ud-root:   {name} {d}");
            }
            if refusal.is_none() {
                refusal = Some(match fresh(&now) {
                    Err(f) => f,
                    Ok(()) => Fail::new(Refusal::UnitViewStale),
                });
            }
        }
    }
    refusal.map_or(Ok(()), Err)
}

/// Review P329's ruling (b), as P330-3 bounds it: a unit action is
/// judged at most [`ATTEMPTS`] times in all (**designer's calls**), each
/// attempt beginning only within [`RETRY_WINDOW`] of the first, and every
/// attempt ending by one deadline that leaves the request's
/// `RuntimeMaxSec` room for the action ([`ACTION`]), its job wait
/// ([`SETTLE`]) and a margin ([`MARGIN`]).
const ATTEMPTS: usize = ud_root_proto::MAX_RETRIES;
const RETRY_WINDOW: Duration = Duration::from_secs(180);
/// [`RETRY_WINDOW`]; under test, `/hook/retry-window` (seconds) instead.
fn retry_window() -> Duration {
    #[cfg(feature = "test-hooks")]
    if let Some(secs) = std::fs::read_to_string("/hook/retry-window")
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs);
    }
    RETRY_WINDOW
}
const ACTION: Duration = Duration::from_secs(300);
const MARGIN: Duration = Duration::from_secs(30);
/// The pause after refused attempt `n + 1` (1, 2 and 4 s; short under
/// test).
fn backoff(n: usize) -> Duration {
    let ms = 1000u64 << n.min(2);
    if cfg!(feature = "test-hooks") {
        Duration::from_millis(ms / 20)
    } else {
        Duration::from_millis(ms)
    }
}

/// When the request's own `RuntimeMaxSec` ends (from its process's start).
fn request_end() -> std::time::Instant {
    crate::budget::request_end(Duration::from_secs(u64::from(
        ud_root_proto::RUNTIME_MAX_SECS,
    )))
}

/// One complete judgement of a unit action (review P329-6 and the ruling's
/// (b)): the walk, the job check, and with a vector dpkg's frontend lock,
/// the package comparison, then the walked units read again and the job
/// check repeated under the lock. `Ok` holds the lock (when taken) for the
/// submission.
fn judge(
    unit: &str,
    action: ServiceAction,
    vector: &[ud_root_proto::message::Expected],
    o: &mut Outcome,
) -> Result<
    (
        BTreeMap<String, units::show::Shown>,
        Option<crate::frontend::Frontend>,
    ),
    Fail,
> {
    let views = safe(unit, action)?;
    recheck(&views, "before the lock")?;
    queued_jobs_safe()?;
    if vector.is_empty() {
        return Ok((views, None));
    }
    let _ = writeln!(
        std::io::stdout(),
        "ud-root: taking dpkg's frontend lock to compare the host with the desk's expectation"
    );
    let held = crate::frontend::Frontend::take()?;
    if let Err((f, p)) =
        crate::verify::vector_holds_now(vector, &crate::verify::StatePhase::Settled)
    {
        let _ = writeln!(
            std::io::stdout(),
            "ud-root: the host is not in the state the desk expects: nothing is done"
        );
        o.package = p;
        return Err(f);
    }
    // Review P329-6: the units may have changed while the packages were
    // compared. Still under the lock, the units the walk judged are read
    // again (any difference is `unit_view_stale`) and the job check
    // repeated, right before the action is submitted.
    recheck(&views, "after the package comparison, under the lock")?;
    queued_jobs_safe()?;
    Ok((views, Some(held)))
}

/// What a judgement that stood gives the submission: the walked views, the
/// lock (when taken) and the judgement's deadline.
type Judgement = (
    BTreeMap<String, units::show::Shown>,
    Option<crate::frontend::Frontend>,
    std::time::Instant,
);

/// Review P329's ruling (b) and P330-3: [`judge`], again from the walk
/// after a `unit_view_stale` or `unit_query_failed` (the typed codes raised
/// before anything is submitted), at most [`ATTEMPTS`] attempts in all,
/// under one monotonic deadline: the earlier of [`RETRY_WINDOW`] after the
/// first and the request's end less what the submission needs. Every
/// program a judgement runs is bounded by what is left of it
/// ([`crate::budget`]); it is checked before each attempt (after each
/// pause) and again right before the submission. The lock is released
/// between attempts. Every refused attempt is recorded in `retries`, the
/// last one included; a spent deadline is `unit_query_failed`. `Ok` also
/// gives the deadline, which the submission checks once more after the
/// durable write (review P333-3).
fn judged(
    unit: &str,
    action: ServiceAction,
    vector: &[ud_root_proto::message::Expected],
    o: &mut Outcome,
) -> Result<Judgement, Fail> {
    let first = std::time::Instant::now();
    let deadline = (first + retry_window()).min(
        request_end()
            .checked_sub(ACTION + SETTLE + MARGIN)
            .unwrap_or(first),
    );
    let spent = |o: &mut Outcome| {
        let _ = writeln!(
            std::io::stdout(),
            "ud-root: the judgement's time ran out: nothing is submitted"
        );
        o.retries.push(Refused {
            code: Refusal::UnitQueryFailed,
            detail: None,
        });
        Fail::new(Refusal::UnitQueryFailed)
    };
    for attempt in 1..=ATTEMPTS {
        if std::time::Instant::now() >= deadline {
            return Err(spent(o));
        }
        let judged = {
            let _budget = crate::budget::until(deadline);
            judge(unit, action, vector, o)
        };
        match judged {
            // Right before the submission: the deadline still holds, so
            // the action and its job wait have their room.
            Ok((views, held)) if std::time::Instant::now() < deadline => {
                return Ok((views, held, deadline));
            }
            Ok(_) => return Err(spent(o)),
            Err(f) => {
                o.retries.push(Refused {
                    code: f.code,
                    detail: None,
                });
                if !matches!(f.code, Refusal::UnitViewStale | Refusal::UnitQueryFailed)
                    || attempt == ATTEMPTS
                {
                    return Err(f);
                }
                let _ = writeln!(
                    std::io::stdout(),
                    "ud-root: nothing was submitted ({}); judging the action again from the walk \
                     (attempt {} of {ATTEMPTS})",
                    f.code.as_str(),
                    attempt + 1
                );
                std::thread::sleep(
                    backoff(attempt - 1)
                        .min(deadline.saturating_duration_since(std::time::Instant::now())),
                );
            }
        }
    }
    Err(spent(o))
}

fn restart_judgment(unit: &str) -> RestartJudgment {
    let first = std::time::Instant::now();
    let deadline = (first + retry_window()).min(request_end().checked_sub(MARGIN).unwrap_or(first));
    let mut refusals: Vec<Stuck> = Vec::new();
    for attempt in 1..=ATTEMPTS {
        if std::time::Instant::now() >= deadline {
            break;
        }
        let walked = {
            let _budget = crate::budget::until(deadline);
            judge_restart(unit)
        };
        match walked {
            Ok(verdict) => {
                return RestartJudgment {
                    unit: unit.to_owned(),
                    verdict,
                    refusal: None,
                };
            }
            Err(Some(s)) if s.firm => refusals.push(s),
            Err(_) => {}
        }
        if attempt < ATTEMPTS {
            std::thread::sleep(
                backoff(attempt - 1)
                    .min(deadline.saturating_duration_since(std::time::Instant::now())),
            );
        }
    }
    let same = refusals.windows(2).all(|w| w[0] == w[1]);
    match refusals.pop() {
        Some(s) if same && !refusals.is_empty() => RestartJudgment {
            unit: unit.to_owned(),
            verdict: RestartVerdict::Refused,
            refusal: Some(RestartRefusal {
                code: s.fail,
                unit: s.unit,
                load: s.load,
            }),
        },
        _ => RestartJudgment {
            unit: unit.to_owned(),
            verdict: RestartVerdict::Unknown,
            refusal: None,
        },
    }
}
fn judge_restart(unit: &str) -> Result<RestartVerdict, Option<Stuck>> {
    let own = units::show::show_service(unit).map_err(|_| None)?;
    if own.load == "not-found" && !own.need_reload {
        return Ok(RestartVerdict::Absent);
    }
    let views = safe(unit, ServiceAction::RestartCheck).map_err(Some)?;
    recheck(&views, "in the restart judgment").map_err(|_| None)?;
    Ok(RestartVerdict::Allowed)
}

/// Review P329-7 and P331-1: how long the wrapper waits, after a unit
/// action's client returned (failed, timed out, or succeeded), for the jobs
/// on the walked units to end (**designer's call**).
const SETTLE: Duration = if cfg!(feature = "test-hooks") {
    Duration::from_secs(2)
} else {
    Duration::from_secs(120)
};

/// One row of `systemctl list-jobs`: its id, unit, type and state.
struct Job {
    unit: String,
}

/// Review P330-2: `systemctl list-jobs`, parsed whole: every row a job id
/// (once), a unit name, a known job type and state, nothing skipped;
/// anything else, or more than [`UNIT_COUNT`] rows, is `Err`.
fn list_jobs() -> Result<Vec<Job>, Fail> {
    let raw = program::run(
        systemd::SYSTEMCTL,
        &[
            "list-jobs".into(),
            "--no-legend".into(),
            "--no-pager".into(),
            "--full".into(),
            "--plain".into(),
        ],
        Some(CAP),
        Duration::from_secs(30),
    )
    .map_err(|_| Fail::new(Refusal::UnitQueryFailed))?;
    let text = std::str::from_utf8(&raw).map_err(|_| Fail::new(Refusal::UnitQueryFailed))?;
    parse_jobs(text)
}

fn parse_jobs(text: &str) -> Result<Vec<Job>, Fail> {
    let mut ids = BTreeSet::new();
    let mut jobs = Vec::new();
    for line in text.lines() {
        if ids.len() >= UNIT_COUNT {
            return Err(Fail::new(Refusal::UnitCheckLimit));
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        let [id, unit, kind, state] = fields.as_slice() else {
            return Err(Fail::new(Refusal::UnitQueryFailed));
        };
        if !id.parse::<u32>().is_ok_and(|n| n > 0 && ids.insert(n))
            || units::names::Name::parse(unit).is_none()
            || !matches!(
                *kind,
                "start"
                    | "stop"
                    | "reload"
                    | "restart"
                    | "try-restart"
                    | "reload-or-start"
                    | "verify-active"
                    | "nop"
            )
            || !matches!(*state, "waiting" | "running")
        {
            return Err(Fail::new(Refusal::UnitQueryFailed));
        }
        jobs.push(Job {
            unit: (*unit).to_owned(),
        });
    }
    Ok(jobs)
}

/// Review P329-7 and P330-2: whether every systemd job on the walked units
/// ended within [`SETTLE`]. The units are known by every name the walk
/// read: each view's canonical `Id` and all its `Names`, so a job
/// `list-jobs` reports under the canonical name of a unit the request named
/// by an alias is seen. Each read is bounded by what is left of the wait;
/// a job list that cannot be read whole is `Err` (unsettled).
fn jobs_settle(views: &BTreeMap<String, units::show::Shown>) -> Result<bool, Fail> {
    let watched: BTreeSet<&str> = views
        .iter()
        .flat_map(|(k, v)| {
            std::iter::once(k.as_str())
                .chain(std::iter::once(v.id.as_str()))
                .chain(v.names.iter().map(String::as_str))
        })
        .collect();
    let now = std::time::Instant::now();
    let deadline = (now + SETTLE).min(request_end().checked_sub(MARGIN).unwrap_or(now));
    loop {
        let jobs = {
            let _budget = crate::budget::until(deadline);
            list_jobs().map_err(|_| Fail::new(Refusal::ServiceJobUnsettled))?
        };
        // Review P331-5: a list read after the bound is not taken as
        // settled.
        if std::time::Instant::now() > deadline {
            return Ok(false);
        }
        if !jobs.iter().any(|j| watched.contains(j.unit.as_str())) {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Bounded guard for jobs outside the effect closure, including ordering-only
/// neighbors. systemd exposes one JobTimeoutAction for both timeout clocks;
/// there is no JobRunningTimeoutAction property.
fn queued_jobs_safe() -> Result<(), Fail> {
    units::trusted_exec(systemd::SYSTEMCTL).map_err(Fail::from)?;
    let units: BTreeSet<String> = list_jobs()?.into_iter().map(|j| j.unit).collect();
    for unit in units {
        units::show::check_job_timeout(&unit).map_err(Fail::from)?;
    }
    Ok(())
}
fn read(path: &str) -> Result<String, Fail> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(CAP as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| failed())?;
    if bytes.len() > CAP {
        return Err(failed());
    }
    String::from_utf8(bytes).map_err(|_| failed())
}
fn cgroup(text: &str) -> Option<String> {
    let mut found = None;
    for l in text.lines() {
        let mut p = l.splitn(3, ':');
        let id = p.next()?;
        let controllers = p.next()?;
        let path = p.next()?;
        if (id == "0" && controllers.is_empty())
            || controllers.split(',').any(|c| c == "name=systemd")
        {
            if !ud_root_proto::cgroup_ok(path) || found.as_ref().is_some_and(|s| s != path) {
                return None;
            }
            found = Some(path.to_owned());
        }
    }
    found
}
fn net(text: &str, ipv6: bool, protocol: &str) -> Result<BTreeMap<u64, (String, u16)>, Fail> {
    let mut sockets = BTreeMap::new();
    let mut lines = text.lines();
    if !lines.next().is_some_and(|l| l.contains("local_address")) {
        return Err(failed());
    }
    for (n, line) in lines.enumerate() {
        if n >= LIMIT {
            return Err(failed());
        }
        let f: Vec<_> = line.split_whitespace().collect();
        if f.len() < 10 {
            return Err(failed());
        }
        if f[3] != if protocol == "tcp" { "0A" } else { "07" } {
            continue;
        }
        let (addr, port) = f[1].split_once(':').ok_or_else(failed)?;
        let port = u16::from_str_radix(port, 16).map_err(|_| failed())?;
        let inode: u64 = f[9].parse().map_err(|_| failed())?;
        let address = if ipv6 {
            if addr.len() != 32 || !addr.is_ascii() {
                return Err(failed());
            }
            let mut bytes = [0u8; 16];
            for i in 0..4 {
                bytes[i * 4..i * 4 + 4].copy_from_slice(
                    &u32::from_str_radix(&addr[i * 8..i * 8 + 8], 16)
                        .map_err(|_| failed())?
                        .to_ne_bytes(),
                );
            }
            std::net::Ipv6Addr::from(bytes).to_string()
        } else {
            if addr.len() != 8 {
                return Err(failed());
            }
            std::net::Ipv4Addr::from(
                u32::from_str_radix(addr, 16)
                    .map_err(|_| failed())?
                    .to_ne_bytes(),
            )
            .to_string()
        };
        if inode == 0 || port == 0 || sockets.insert(inode, (address, port)).is_some() {
            return Err(failed());
        }
    }
    Ok(sockets)
}
fn listeners(group: &str) -> Result<Vec<ListeningSocket>, Fail> {
    if group.is_empty() {
        return Ok(Vec::new());
    }
    let mut sockets = BTreeMap::new();
    for (name, ipv6, protocol) in [
        ("tcp", false, "tcp"),
        ("tcp6", true, "tcp"),
        ("udp", false, "udp"),
        ("udp6", true, "udp"),
    ] {
        let path = format!("/proc/net/{name}");
        let text = match read(&path) {
            Ok(s) => s,
            Err(_)
                if ipv6
                    && std::fs::symlink_metadata(&path)
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        for (inode, (address, port)) in net(&text, ipv6, protocol)? {
            if sockets.insert(inode, (protocol, address, port)).is_some() {
                return Err(failed());
            }
        }
    }
    let mut out = Vec::new();
    for (n, entry) in std::fs::read_dir("/proc")
        .map_err(|_| failed())?
        .enumerate()
    {
        if n >= LIMIT {
            return Err(failed());
        }
        let entry = entry.map_err(|_| failed())?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let base = format!("/proc/{pid}");
        let cg = match read(&format!("{base}/cgroup")) {
            Ok(s) => cgroup(&s),
            Err(_) if !entry.path().exists() => continue,
            Err(e) => return Err(e),
        };
        let Some(cg) = cg.filter(|g| ud_root_proto::in_cgroup(g, group)) else {
            continue;
        };
        let fds = match std::fs::read_dir(format!("{base}/fd")) {
            Ok(v) => v,
            Err(_) if !entry.path().exists() => continue,
            Err(_) => return Err(failed()),
        };
        let mut seen = BTreeSet::new();
        for (i, fd) in fds.enumerate() {
            if i >= LIMIT {
                return Err(failed());
            }
            let fd = fd.map_err(|_| failed())?;
            let target = match std::fs::read_link(fd.path()) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(failed()),
            };
            let t = target.to_string_lossy();
            let Some(inode) = t
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<u64>().ok())
            else {
                continue;
            };
            if let Some((protocol, address, port)) = sockets.get(&inode)
                && seen.insert(inode)
            {
                out.push(ListeningSocket {
                    protocol: (*protocol).into(),
                    address: address.clone(),
                    port: *port,
                    pid,
                    cgroup: cg.clone(),
                });
                if out.len() > 4096 {
                    return Err(Fail::new(Refusal::ServiceReportTooLarge));
                }
            }
        }
        // Discard evidence if the process moved or exited during inspection.
        if cgroup(&read(&format!("{base}/cgroup"))?).as_deref() != Some(&cg) {
            return Err(failed());
        }
    }
    out.sort_by(|a, b| (&a.address, a.port, a.pid).cmp(&(&b.address, b.port, b.pid)));
    Ok(out)
}
/// Whether `unit` is one of a `status` view's `Names`, decoded exactly as
/// every `systemctl show` list (review P188); `None` if malformed.
fn names_unit(names: &str, unit: &str) -> Option<bool> {
    Some(
        ud_root_proto::grammar::show_list(names)?
            .iter()
            .any(|n| n == unit),
    )
}
fn status(unit: &str) -> Result<SystemServiceReport, Fail> {
    let args = vec![
        "show".into(),
        "--property=Id,Names,ActiveState,SubState,ControlGroup,Job".into(),
        "--".into(),
        unit.into(),
    ];
    let raw = program::run(
        systemd::SYSTEMCTL,
        &args,
        Some(CAP),
        Duration::from_secs(30),
    )
    .map_err(|_| failed())?;
    let text = String::from_utf8(raw).map_err(|_| failed())?;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (k, v) = line.split_once('=').ok_or_else(failed)?;
        if fields.insert(k, v).is_some() {
            return Err(failed());
        }
    }
    let value = |k| fields.get(k).copied().ok_or_else(failed);
    if value("Id")? != unit && !names_unit(value("Names")?, unit).ok_or_else(failed)? {
        return Err(failed());
    }
    let group = value("ControlGroup")?;
    if !group.is_empty() && !ud_root_proto::cgroup_ok(group) {
        return Err(failed());
    }
    let report = SystemServiceReport {
        unit: unit.into(),
        active_state: value("ActiveState")?.into(),
        sub_state: value("SubState")?.into(),
        control_group: group.into(),
        listeners: listeners(group)?,
        // Review P330-2: the manager's job on the unit, if any.
        job: Some(value("Job")?.into()),
        // Review P331-1: every unit with a job, from the whole job list.
        active_jobs: Some(
            list_jobs()
                .map_err(|_| failed())?
                .into_iter()
                .map(|j| j.unit)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        ),
    };
    if !report.valid() {
        return Err(failed());
    }
    Ok(report)
}
/// A unit's status read, or its start, stop or restart. Review P328
/// (DESIGN 15.2.8): an action with a comparison vector (`vector`, an apt
/// workflow's) takes dpkg's frontend lock once the unit walk has passed,
/// compares the vector settled, and runs the action while still holding
/// the lock: the lock held elsewhere is `apt_locked`, a difference
/// `host_changed` naming the package, both with nothing done. (The walk
/// itself runs before the lock, as without a vector.)
pub(crate) fn perform(
    id: &str,
    action: ServiceAction,
    unit: &str,
    vector: &[ud_root_proto::message::Expected],
) -> Outcome {
    let mut o = step::outcome("service");
    let result = (|| {
        if action == ServiceAction::Status {
            // PLAN Task 33 Batch 3 (the coordinator's addition): a status
            // read changes nothing, so it examines the named unit alone: a
            // loaded, current and complete view of it (its own job shows
            // in its state), never a service unit of the shutdown set or an
            // alias of one, none with a reboot or shutdown action, and none
            // whose own success or failure job mode is unsafe. The
            // effect closure (other units a start, stop or restart reaches,
            // other logins' session scopes and other transient units among
            // them) is what an action changes, and stays the actions'
            // check: they still walk it, unchanged.
            let u = units::show::show_service(unit)?;
            view(&u)?;
            kind(&u, Effect::Restart)?;
            full(&u, false)?;
            job_modes(&u)?;
            o.service = Some(status(unit)?);
            if serde_json::to_vec(&o).map_err(|_| failed())?.len()
                > ud_root_proto::MAX_OUTCOME_BYTES
            {
                o.service = None;
                return Err(Fail::new(Refusal::ServiceReportTooLarge));
            }
        } else if action == ServiceAction::RestartCheck {
            units::trusted_exec(systemd::SYSTEMCTL).map_err(Fail::from)?;
            o.restart = Some(Box::new(restart_judgment(unit)));
        } else {
            let (views, _held, deadline) = judged(unit, action, vector, &mut o)?;
            // Review P331-1: the units the action can reach (each walked
            // unit's canonical `Id`) go on record before the submission, so
            // that a request stopped, timed out or killed after it still
            // tells the desk which jobs to wait for.
            o.job_units = views
                .values()
                .map(|v| v.id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            o.changed = true;
            o.complete = false;
            state::write_outcome(id, &o)?;
            // Under test: a durable write that stalls this many seconds.
            #[cfg(feature = "test-hooks")]
            if let Some(secs) = std::fs::read_to_string("/hook/stall-after-outcome")
                .ok()
                .and_then(|t| t.trim().parse::<u64>().ok())
            {
                std::thread::sleep(Duration::from_secs(secs));
            }
            // Review P331-5: the deadline once more after the durable write,
            // right before the action is spawned: the action, its job wait
            // and the margin must still fit in the request. If not, nothing
            // is submitted, and the outcome says so.
            // Review P333-3: and the judgement's own deadline (its retry
            // window, as `judged` computed it) still holds.
            let now = std::time::Instant::now();
            if now >= deadline || now + ACTION + SETTLE + MARGIN > request_end() {
                let _ = writeln!(
                    std::io::stdout(),
                    "ud-root: the judgement's time ran out: nothing is submitted"
                );
                o.changed = false;
                o.retries.push(Refused {
                    code: Refusal::UnitQueryFailed,
                    detail: None,
                });
                return Err(Fail::new(Refusal::UnitQueryFailed));
            }
            let submitted = program::run(
                systemd::SYSTEMCTL,
                &[
                    action.as_str().into(),
                    "--job-mode=fail".into(),
                    "--".into(),
                    unit.into(),
                ],
                Some(CAP),
                Duration::from_secs(300),
            );
            if submitted.is_err() {
                // Review P329-7: the client failed or ran out of time; the
                // job it submitted may still run in the manager. While the
                // lock is held, the wrapper waits for every job on the
                // walked units to end. Jobs left at the bound are
                // `service_job_unsettled`: the unit may still be changing.
                if !jobs_settle(&views)? {
                    let _ = writeln!(
                        std::io::stdout(),
                        "ud-root: a job on the unit's closure did not end within the bound"
                    );
                    return Err(Fail::new(Refusal::ServiceJobUnsettled));
                }
                return Err(failed());
            }
            // Review P331-1: the target can finish ahead of the other jobs
            // of the same transaction (a helper it wants, unordered): a
            // successful action, too, waits for every job on the walked
            // units to end, still under the lock. Jobs left at the bound
            // are `service_job_unsettled`.
            if !jobs_settle(&views)? {
                let _ = writeln!(
                    std::io::stdout(),
                    "ud-root: the action ended, but a job on its closure did not end within \
                     the bound"
                );
                return Err(Fail::new(Refusal::ServiceJobUnsettled));
            }
        }
        Ok(())
    })();
    o.complete = true;
    if let Err(f) = result {
        o.refused = Some(Refused {
            code: f.code,
            detail: None,
        });
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use units::show::{Shown, Unshown, parse_show};

    fn view_of(name: &str, set: &[(&str, &str)]) -> (String, Shown) {
        let mut props: Vec<(&str, String)> = vec![
            ("Id", name.into()),
            ("Names", name.into()),
            ("LoadState", "loaded".into()),
            ("NeedDaemonReload", "no".into()),
            ("ActiveState", "active".into()),
            ("Job", String::new()),
            ("Slice", String::new()),
            ("Unit", String::new()),
            ("Accept", "no".into()),
            ("StopWhenUnneeded", "no".into()),
            ("RefuseManualStart", "no".into()),
            ("RefuseManualStop", "no".into()),
            ("CollectMode", "inactive".into()),
            ("OnSuccessJobMode", "fail".into()),
            ("OnFailureJobMode", "fail".into()),
        ];
        for k in [
            "SuccessAction",
            "FailureAction",
            "StartLimitAction",
            "JobTimeoutAction",
        ] {
            props.push((k, "none".into()));
        }
        for k in [
            "Requires",
            "Wants",
            "BindsTo",
            "OnFailure",
            "OnSuccess",
            "Upholds",
            "Triggers",
        ]
        .iter()
        .chain(units::show::SERVICE_RELATIONS)
        {
            props.push((k, String::new()));
        }
        for (k, v) in set {
            props
                .iter_mut()
                .find(|(p, _)| p == k)
                .unwrap_or_else(|| panic!("{k}"))
                .1 = (*v).into();
        }
        let text: String = props.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let shown = parse_show(&[name.to_owned()], &text).unwrap().remove(0);
        assert!(shown.service_complete, "{name}");
        (name.to_owned(), shown)
    }

    const GONE: [(&str, &str); 2] = [("LoadState", "not-found"), ("ActiveState", "inactive")];

    fn gone(name: &str, set: &[(&str, &str)]) -> (String, Shown) {
        view_of(name, &[&GONE[..], set].concat())
    }

    fn walked(
        action: ServiceAction,
        root: &str,
        views: &[(String, Shown)],
    ) -> Result<BTreeMap<String, Shown>, (Refusal, String, bool)> {
        let views: BTreeMap<String, Shown> = views.iter().cloned().collect();
        walk(root, action, &mut |n| {
            views
                .get(n)
                .cloned()
                .ok_or_else(|| panic!("{n} is not in the test's graph"))
        })
        .map_err(|s| (s.fail, s.unit, s.firm))
    }

    fn restarted(views: &[(String, Shown)]) -> Result<Vec<String>, (Refusal, String)> {
        walked(ServiceAction::Restart, "a.service", views)
            .map(|v| {
                v.into_iter()
                    .filter(|(_, u)| u.load == "not-found")
                    .map(|(n, _)| n)
                    .collect()
            })
            .map_err(|(c, u, _)| (c, u))
    }

    fn captured(text: &str) -> BTreeMap<String, Shown> {
        text.split("### ")
            .skip(1)
            .map(|part| {
                let (name, block) = part.split_once('\n').unwrap();
                let shown = parse_show(&[name.to_owned()], block)
                    .unwrap_or_else(|()| panic!("{name}: not read"))
                    .remove(0);
                (name.to_owned(), shown)
            })
            .collect()
    }

    const CLOUD: &str = include_str!("../fixtures/closure-cloud-docker-exim4.txt");
    const INSTALLER: &str = include_str!("../fixtures/closure-installer-exim4.txt");

    #[test]
    fn captured_closures_of_ordinary_services_are_restartable() {
        for (text, root, missing) in [
            (
                CLOUD,
                "exim4.service",
                &[
                    "ovsdb-server.service",
                    "postfix.service",
                    "sendmail.service",
                    "systemd-timesyncd.service",
                ][..],
            ),
            (
                CLOUD,
                "docker.service",
                &["ovsdb-server.service", "systemd-timesyncd.service"],
            ),
            (
                CLOUD,
                "ssh.service",
                &["ovsdb-server.service", "systemd-timesyncd.service"],
            ),
            (
                CLOUD,
                "chrony.service",
                &[
                    "ntp.service",
                    "ntpsec.service",
                    "openntpd.service",
                    "ovsdb-server.service",
                    "systemd-timesyncd.service",
                ],
            ),
            (
                INSTALLER,
                "exim4.service",
                &[
                    "postfix.service",
                    "sendmail.service",
                    "systemd-timesyncd.service",
                ],
            ),
            (
                INSTALLER,
                "chrony.service",
                &[
                    "ntp.service",
                    "ntpsec.service",
                    "openntpd.service",
                    "systemd-timesyncd.service",
                ],
            ),
        ] {
            let views = captured(text);
            let seen = walk(root, ServiceAction::Restart, &mut |n| {
                views.get(n).cloned().ok_or(Unshown::Unreadable)
            })
            .unwrap_or_else(|s| panic!("{root}: {s:?}"));
            for m in missing {
                assert_eq!(seen[*m].load, "not-found", "{root}: {m}");
            }
            let mut held = views.clone();
            for m in missing {
                let u = held.get_mut(*m).unwrap();
                u.load = "masked".into();
                let refused = walk(root, ServiceAction::Restart, &mut |n| {
                    held.get(n).cloned().ok_or(Unshown::Unreadable)
                })
                .unwrap_err();
                assert_eq!(
                    (refused.fail, refused.unit.as_str(), refused.load.as_deref()),
                    (Refusal::UnitQueryFailed, *m, Some("masked")),
                    "{root}"
                );
                held.get_mut(*m).unwrap().load = "not-found".into();
            }
        }
    }

    #[test]
    fn only_a_want_or_a_conflict_ends_at_an_absent_unit() {
        for relation in ["Wants", "Conflicts", "ConflictedBy"] {
            for action in [ServiceAction::Restart, ServiceAction::Start] {
                let views = walked(
                    action,
                    "a.service",
                    &[
                        view_of("a.service", &[(relation, "gone.service")]),
                        gone("gone.service", &[]),
                    ],
                )
                .unwrap_or_else(|e| panic!("{relation}: {e:?}"));
                assert_eq!(views["gone.service"].load, "not-found", "kept: {relation}");
            }
        }
        for relation in [
            "Requires",
            "BindsTo",
            "Requisite",
            "Upholds",
            "Triggers",
            "OnFailure",
            "OnSuccess",
            "TriggeredBy",
            "RequiredBy",
            "BoundBy",
            "RequisiteOf",
            "ConsistsOf",
            "PropagatesStopTo",
        ] {
            assert_eq!(
                restarted(&[
                    view_of("a.service", &[(relation, "gone.service")]),
                    gone("gone.service", &[]),
                ]),
                Err((Refusal::UnitQueryFailed, "gone.service".into())),
                "{relation}"
            );
        }
        assert_eq!(
            restarted(&[gone("a.service", &[])]),
            Err((Refusal::UnitQueryFailed, "a.service".into()))
        );
        let released = |unneeded| {
            restarted(&[
                view_of("a.service", &[("Wants", "gone.service")]),
                gone("gone.service", &[("StopWhenUnneeded", unneeded)]),
            ])
        };
        assert_eq!(released("no"), Ok(vec!["gone.service".to_owned()]));
        assert_eq!(
            released("yes"),
            Err((Refusal::UnitQueryFailed, "gone.service".into()))
        );
    }

    #[test]
    fn a_strong_edge_to_an_absent_unit_refuses_whichever_edge_is_met_first() {
        let gone_unit = || gone("gone.service", &[]);
        let refused = Err((Refusal::UnitQueryFailed, "gone.service".to_owned()));
        for strong in ["Requires", "Requisite", "Upholds", "PropagatesStopTo"] {
            for weak in ["Wants", "Conflicts"] {
                assert_eq!(
                    restarted(&[
                        view_of(
                            "a.service",
                            &[(weak, "gone.service"), ("BindsTo", "b.service")]
                        ),
                        view_of(
                            "b.service",
                            &[("ActiveState", "inactive"), (strong, "gone.service")]
                        ),
                        gone_unit(),
                    ]),
                    refused,
                    "{weak} then {strong}"
                );
                assert_eq!(
                    restarted(&[
                        view_of(
                            "a.service",
                            &[(strong, "gone.service"), ("BindsTo", "b.service")]
                        ),
                        view_of(
                            "b.service",
                            &[("ActiveState", "inactive"), (weak, "gone.service")]
                        ),
                        gone_unit(),
                    ]),
                    refused,
                    "{strong} then {weak}"
                );
            }
        }
        for (first, second) in [("Wants", "Requires"), ("Requires", "Wants")] {
            let views = |alias: (String, Shown)| {
                [
                    view_of(
                        "a.service",
                        &[(first, "gone.service"), (second, "alias.service")],
                    ),
                    gone_unit(),
                    alias,
                ]
            };
            assert_eq!(
                restarted(&views(gone(
                    "alias.service",
                    &[
                        ("Id", "gone.service"),
                        ("Names", "gone.service alias.service")
                    ]
                ))),
                Err((
                    Refusal::UnitQueryFailed,
                    if first == "Wants" {
                        "alias.service"
                    } else {
                        "gone.service"
                    }
                    .into()
                )),
                "{first}"
            );
        }
        assert_eq!(
            restarted(&[
                view_of("a.service", &[("Wants", "gone.service alias.service")]),
                gone_unit(),
                view_of(
                    "alias.service",
                    &[
                        ("Id", "real.service"),
                        ("Names", "real.service gone.service alias.service")
                    ]
                ),
            ]),
            Err((Refusal::UnitViewStale, "gone.service".into())),
            "a unit present under a name read as absent"
        );
        assert_eq!(
            restarted(&[
                view_of(
                    "a.service",
                    &[("Wants", "real.service"), ("Requires", "alias.service")]
                ),
                view_of(
                    "real.service",
                    &[
                        ("Names", "real.service alias.service"),
                        ("FailureAction", "reboot")
                    ]
                ),
                view_of(
                    "alias.service",
                    &[
                        ("Id", "real.service"),
                        ("Names", "real.service alias.service"),
                        ("FailureAction", "reboot")
                    ]
                ),
            ])
            .map_err(|(c, _)| c),
            Err(Refusal::UnitRebootAction),
            "a loaded unit is judged by every edge"
        );
    }

    #[test]
    fn an_absent_unit_is_exactly_not_found_inactive_and_itself() {
        for relation in ["Wants", "Conflicts"] {
            for (set, code) in [
                (&[("LoadState", "masked")][..], Refusal::UnitQueryFailed),
                (&[("LoadState", "bad-setting")], Refusal::UnitQueryFailed),
                (&[("LoadState", "error")], Refusal::UnitQueryFailed),
                (&[("LoadState", "merged")], Refusal::UnitQueryFailed),
                (&[("NeedDaemonReload", "yes")], Refusal::UnitViewStale),
                (&[("ActiveState", "active")], Refusal::UnitQueryFailed),
                (&[("ActiveState", "activating")], Refusal::UnitQueryFailed),
                (&[("ActiveState", "failed")], Refusal::UnitQueryFailed),
                (&[("Job", "23")], Refusal::UnitQueryFailed),
                (&[("FailureAction", "reboot")], Refusal::UnitRebootAction),
                (
                    &[("JobTimeoutAction", "poweroff")],
                    Refusal::UnitRebootAction,
                ),
                (
                    &[("OnFailureJobMode", "isolate")],
                    Refusal::UnitUnsafeDependency,
                ),
                (&[("Accept", "yes")], Refusal::UnitSocketAcceptUnsupported),
                (
                    &[("Following", "other.device")],
                    Refusal::UnitDeviceUnsupported,
                ),
                (
                    &[("Names", "gone.service reboot.target")],
                    Refusal::UnitRebootDependency,
                ),
                (
                    &[
                        ("Id", "kexec.target"),
                        ("Names", "kexec.target gone.service"),
                    ],
                    Refusal::UnitRebootDependency,
                ),
                (
                    &[("Names", "gone.service other.service")],
                    Refusal::UnitQueryFailed,
                ),
                (
                    &[
                        ("Id", "other.service"),
                        ("Names", "other.service gone.service"),
                    ],
                    Refusal::UnitQueryFailed,
                ),
            ] {
                assert_eq!(
                    restarted(&[
                        view_of("a.service", &[(relation, "gone.service")]),
                        gone("gone.service", set),
                    ]),
                    Err((code, "gone.service".into())),
                    "{relation} {set:?}"
                );
            }
            for (name, code) in [
                ("kexec.target", Refusal::UnitRebootDependency),
                ("systemd-reboot.service", Refusal::UnitRebootDependency),
                ("dev-demo.device", Refusal::UnitDeviceUnsupported),
                ("demo@.service", Refusal::UnitQueryFailed),
            ] {
                assert_eq!(
                    restarted(&[view_of("a.service", &[(relation, name)]), gone(name, &[]),]),
                    Err((code, name.into())),
                    "{relation} {name}"
                );
            }
            let mut incomplete = gone("gone.service", &[]);
            incomplete.1.service_complete = false;
            assert_eq!(
                restarted(&[
                    view_of("a.service", &[(relation, "gone.service")]),
                    incomplete,
                ]),
                Err((Refusal::UnitQueryFailed, "gone.service".into()))
            );
        }
    }

    #[test]
    fn a_loaded_template_instance_is_judged_not_its_template() {
        let root = || view_of("a.service", &[("Wants", "demo@x.service")]);
        assert_eq!(
            restarted(&[
                root(),
                view_of(
                    "demo@x.service",
                    &[("ActiveState", "inactive"), ("FailureAction", "reboot")]
                ),
            ]),
            Err((Refusal::UnitRebootAction, "demo@x.service".into()))
        );
        assert_eq!(
            restarted(&[
                root(),
                view_of(
                    "demo@x.service",
                    &[("ActiveState", "inactive"), ("Requires", "gone.service")]
                ),
                gone("gone.service", &[]),
            ]),
            Err((Refusal::UnitQueryFailed, "gone.service".into()))
        );
        assert_eq!(
            restarted(&[root(), gone("demo@x.service", &[])]),
            Ok(vec!["demo@x.service".to_owned()])
        );
    }

    #[test]
    fn a_view_systemd_did_not_give_is_not_the_units_own_refusal() {
        let firm = |e: Unshown| {
            walk("a.service", ServiceAction::Restart, &mut |_| Err(e))
                .unwrap_err()
                .firm
        };
        assert!(!firm(Unshown::Unanswered));
        assert!(firm(Unshown::Unreadable));
        let stale = walked(
            ServiceAction::Restart,
            "a.service",
            &[view_of("a.service", &[("NeedDaemonReload", "yes")])],
        );
        assert_eq!(
            stale.unwrap_err(),
            (Refusal::UnitViewStale, "a.service".into(), false)
        );
    }

    #[test]
    fn status_names_are_decoded_like_every_show_list() {
        // Names=demo.service "a\\x2db.service": the alias is found by its
        // canonical name, and the printed spelling is no name.
        let names = "demo.service \"a\\\\x2db.service\"";
        assert_eq!(names_unit(names, "a\\x2db.service"), Some(true));
        assert_eq!(names_unit(names, "demo.service"), Some(true));
        assert_eq!(names_unit(names, "\"a\\\\x2db.service\""), Some(false));
        assert_eq!(names_unit(names, "other.service"), Some(false));
        // Malformed: a lone backslash, an unterminated quote.
        for bad in [
            "demo.service \"a\\x2db.service\"",
            "demo.service \"a.service",
        ] {
            assert_eq!(names_unit(bad, "demo.service"), None, "{bad}");
        }
    }

    #[test]
    fn systemctl_257_list_jobs() {
        let units = |t: &str| {
            super::parse_jobs(t)
                .map(|v| v.into_iter().map(|j| j.unit).collect::<Vec<_>>())
                .ok()
        };
        assert_eq!(
            units("1483 udpi-slow.service start running\n"),
            Some(vec!["udpi-slow.service".into()])
        );
        assert_eq!(units(""), Some(Vec::new()));
        assert_eq!(units("No jobs running.\n"), None);
    }
}
