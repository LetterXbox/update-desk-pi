//! The daily check scheduler (DESIGN 3.4). It starts checks and nothing
//! else: it has no access to approvals, batches or the executor.
//!
//! - Each day's due instant is the chosen wall-clock time in the chosen
//!   IANA zone. In a DST gap it is the first valid instant after the gap;
//!   in a DST overlap, the first occurrence.
//! - A due instant is handled at most once, and only if it falls after the
//!   schedule revision was saved.
//! - If the most recent due instant was missed by less than 12 hours, one
//!   catch-up check runs; every other missed instant is recorded as
//!   `missed`.
//! - A check that could not start (another check is running, or any other
//!   refusal of the starter) leaves its instant unhandled and is tried
//!   again after [`RETRY_WAIT`]: as `scheduled` within the on-time grace,
//!   then as the catch-up, and recorded `missed` only once the catch-up
//!   window has passed (audit A-M4). An instant is recorded only when its
//!   check started, so it never runs twice.
//! - The loop waits on a monotonic timer, then re-reads the wall clock and
//!   the schedule before deciding, so a schedule changed or unset during
//!   the wait does not run the old instant, and a wall clock moved
//!   backwards never repeats a handled instant.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Days, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use ud_core::clock::Clock;
use ud_core::evidence::CheckOrigin;
use ud_store::{Schedule, ScheduleRun, Store, StoreError};

/// A due instant reached within this lag runs as `scheduled`.
pub const ON_TIME_GRACE: chrono::Duration = chrono::Duration::minutes(5);
/// The most recent missed instant within this lag runs as a catch-up.
pub const CATCH_UP_WINDOW: chrono::Duration = chrono::Duration::hours(12);
/// Longest single wait, so long sleeps still re-read clock and schedule.
pub const MAX_WAIT: Duration = Duration::from_secs(60);
/// The wait before a check that could not start is tried again.
pub const RETRY_WAIT: Duration = Duration::from_secs(30);
/// Missed days considered at most (older ones are not recorded).
const MAX_DAYS_BACK: u64 = 400;

/// The due instant on `date`.
pub fn due_on(time: NaiveTime, tz: Tz, date: NaiveDate) -> Option<DateTime<Utc>> {
    let local = date.and_time(time);
    match tz.from_local_datetime(&local) {
        LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
        // Overlap: the first occurrence.
        LocalResult::Ambiguous(first, _) => Some(first.with_timezone(&Utc)),
        // Gap: the first valid minute after the requested time.
        LocalResult::None => (1..=24 * 60).find_map(|m| {
            let t = local + chrono::Duration::minutes(m);
            match tz.from_local_datetime(&t) {
                LocalResult::Single(x) | LocalResult::Ambiguous(x, _) => {
                    Some(x.with_timezone(&Utc))
                }
                LocalResult::None => None,
            }
        }),
    }
}

fn daily(s: &Schedule) -> Option<(NaiveTime, Tz)> {
    match s {
        Schedule::Daily {
            time_of_day,
            tz,
            enabled: true,
            ..
        } => Some((*time_of_day, *tz)),
        _ => None,
    }
}

/// The first due instant strictly after `after`.
pub fn next_due(s: &Schedule, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (time, tz) = daily(s)?;
    let start = after
        .with_timezone(&tz)
        .date_naive()
        .checked_sub_days(Days::new(1))?;
    (0..4)
        .filter_map(|d| start.checked_add_days(Days::new(d)))
        .filter_map(|date| due_on(time, tz, date))
        .find(|t| *t > after)
}

/// Due instants `t` with `floor < t <= now`, oldest first.
fn due_between(s: &Schedule, floor: DateTime<Utc>, now: DateTime<Utc>) -> Vec<DateTime<Utc>> {
    let Some((time, tz)) = daily(s) else {
        return Vec::new();
    };
    if now <= floor {
        return Vec::new();
    }
    let earliest = now - chrono::Duration::days(MAX_DAYS_BACK as i64);
    let floor = floor.max(earliest);
    let Some(first) = floor
        .with_timezone(&tz)
        .date_naive()
        .checked_sub_days(Days::new(1))
    else {
        return Vec::new();
    };
    let last = now.with_timezone(&tz).date_naive();
    let mut out = Vec::new();
    let mut date = first;
    while date <= last {
        if let Some(t) = due_on(time, tz, date).filter(|t| *t > floor && *t <= now)
            && out.last() != Some(&t)
        {
            out.push(t);
        }
        match date.checked_add_days(Days::new(1)) {
            Some(d) => date = d,
            None => break,
        }
    }
    out
}

/// Starts a check of everything in scope; returns its check ID. `Err`
/// means nothing was started (for example, another check is running), so
/// the scheduler tries the same instant again.
#[async_trait]
pub trait CheckStarter: Send + Sync {
    async fn start(&self, origin: CheckOrigin) -> Result<i64, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tick {
    /// A check was started for `due`.
    Ran {
        due: DateTime<Utc>,
        origin: CheckOrigin,
        check_id: i64,
    },
    /// Nothing to do now; the next due instant, if any.
    Waiting(Option<DateTime<Utc>>),
    /// The check could not start. Nothing is recorded: the instant is
    /// tried again after [`RETRY_WAIT`], until it starts or the catch-up
    /// window has passed.
    StartFailed { due: DateTime<Utc>, error: String },
}

pub struct Scheduler<'a> {
    store: &'a Store,
    starter: &'a dyn CheckStarter,
    clock: &'a dyn Clock,
}

impl<'a> Scheduler<'a> {
    pub fn new(store: &'a Store, starter: &'a dyn CheckStarter, clock: &'a dyn Clock) -> Self {
        Scheduler {
            store,
            starter,
            clock,
        }
    }

    fn record(
        &self,
        due: DateTime<Utc>,
        rev: i64,
        outcome: &str,
        check_id: Option<i64>,
    ) -> Result<(), StoreError> {
        self.store.record_schedule_run(
            &ScheduleRun {
                due_at: due,
                schedule_rev: rev,
                outcome: outcome.to_owned(),
                check_id,
            },
            self.clock.now_utc(),
        )?;
        Ok(())
    }

    /// One decision: reads the wall clock and the current schedule, records
    /// missed instants, and starts at most one check.
    pub async fn tick(&self) -> Result<Tick, StoreError> {
        let schedule = self.store.schedule()?;
        let now = self.clock.now_utc();
        if daily(&schedule).is_none() {
            return Ok(Tick::Waiting(None));
        }
        let rev = schedule.rev();
        let set_at = self.store.schedule_set_at(rev)?.unwrap_or(now);
        let floor = match self.store.last_handled_due()? {
            Some(h) => h.max(set_at),
            None => set_at,
        };
        let mut due = due_between(&schedule, floor, now);
        let Some(latest) = due.pop() else {
            return Ok(Tick::Waiting(next_due(&schedule, now)));
        };
        for older in due {
            self.record(older, rev, "missed", None)?;
        }
        let lag = now - latest;
        let origin = if lag <= ON_TIME_GRACE {
            CheckOrigin::Scheduled
        } else if lag < CATCH_UP_WINDOW {
            CheckOrigin::CatchUp
        } else {
            self.record(latest, rev, "missed", None)?;
            return Ok(Tick::Waiting(next_due(&schedule, now)));
        };
        match self.starter.start(origin).await {
            Ok(check_id) => {
                let outcome = if origin == CheckOrigin::Scheduled {
                    "scheduled"
                } else {
                    "catch_up"
                };
                self.record(latest, rev, outcome, Some(check_id))?;
                Ok(Tick::Ran {
                    due: latest,
                    origin,
                    check_id,
                })
            }
            // Not recorded (audit A-M4): the next tick tries again.
            Err(error) => Ok(Tick::StartFailed { due: latest, error }),
        }
    }

    /// Runs forever: tick, then wait on the monotonic clock until the next
    /// due instant (at most `MAX_WAIT` at a time).
    pub async fn run(self) {
        loop {
            let wait = match self.tick().await {
                Ok(Tick::Waiting(Some(next))) => (next - self.clock.now_utc())
                    .to_std()
                    .unwrap_or(Duration::ZERO)
                    .min(MAX_WAIT),
                Ok(Tick::Ran {
                    due,
                    origin,
                    check_id,
                }) => {
                    tracing::info!(%due, ?origin, check_id, "scheduled check started");
                    Duration::from_secs(1)
                }
                Ok(Tick::StartFailed { due, error }) => {
                    tracing::warn!(%due, %error, "scheduled check could not start; trying again");
                    RETRY_WAIT
                }
                Ok(Tick::Waiting(None)) => MAX_WAIT,
                Err(e) => {
                    tracing::error!(error = %e, "scheduler");
                    MAX_WAIT
                }
            };
            tokio::time::sleep(wait.max(Duration::from_millis(200))).await;
        }
    }
}
