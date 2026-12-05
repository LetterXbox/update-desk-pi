//! unit/sqlite: the daily check scheduler with a controlled clock.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, NaiveTime, Utc};
use ud_core::catalog::Catalog;
use ud_core::clock::{Clock, TestClock};
use ud_core::evidence::CheckOrigin;
use ud_sched::{CheckStarter, Scheduler, Tick, next_due};
use ud_store::{Actor, Schedule, ScheduleSpec, Store};

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn daily(time: &str, tz: &str) -> Schedule {
    Schedule::Daily {
        time_of_day: NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
        tz: tz.parse().unwrap(),
        enabled: true,
        rev: 1,
    }
}

#[test]
fn next_due_plain_day() {
    let s = daily("03:30", "Europe/Berlin");
    // 2026-10-20 03:30 CEST = 01:30 UTC.
    assert_eq!(
        next_due(&s, utc("2026-10-20T00:00:00Z")),
        Some(utc("2026-10-20T01:30:00Z"))
    );
    assert_eq!(
        next_due(&s, utc("2026-10-20T01:30:00Z")),
        Some(utc("2026-10-21T01:30:00Z"))
    );
}

#[test]
fn unset_and_disabled_have_no_due() {
    assert_eq!(
        next_due(&Schedule::Unset { rev: 0 }, utc("2026-10-20T00:00:00Z")),
        None
    );
    let mut s = daily("03:30", "UTC");
    if let Schedule::Daily { enabled, .. } = &mut s {
        *enabled = false;
    }
    assert_eq!(next_due(&s, utc("2026-10-20T00:00:00Z")), None);
}

#[test]
fn dst_gap_runs_at_first_valid_instant() {
    // America/New_York springs forward on 2027-03-14: 02:00 EST -> 03:00 EDT.
    let s = daily("02:30", "America/New_York");
    let due = next_due(&s, utc("2027-03-14T05:00:00Z")).unwrap();
    // 03:00 EDT = 07:00 UTC, the first instant after the gap.
    assert_eq!(due, utc("2027-03-14T07:00:00Z"));
    // The days around it are ordinary.
    assert_eq!(
        next_due(&s, utc("2027-03-13T00:00:00Z")),
        Some(utc("2027-03-13T07:30:00Z"))
    );
    assert_eq!(next_due(&s, due), Some(utc("2027-03-15T06:30:00Z")));
}

#[test]
fn dst_overlap_runs_once_first_occurrence() {
    // 2026-11-01: 01:30 happens at 05:30 UTC (EDT) and again at 06:30 UTC (EST).
    let s = daily("01:30", "America/New_York");
    let due = next_due(&s, utc("2026-11-01T00:00:00Z")).unwrap();
    assert_eq!(due, utc("2026-11-01T05:30:00Z"));
    // The second occurrence is not another due instant.
    assert_eq!(next_due(&s, due), Some(utc("2026-11-02T06:30:00Z")));
}

// --- the scheduler loop --------------------------------------------------

#[derive(Default)]
struct FakeStarter {
    started: Mutex<Vec<CheckOrigin>>,
    /// Refuses every start, as `ScheduledChecks` does while another check
    /// runs.
    busy: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl CheckStarter for FakeStarter {
    async fn start(&self, origin: CheckOrigin) -> Result<i64, String> {
        if self.busy.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("another check is already running".into());
        }
        let mut s = self.started.lock().unwrap();
        s.push(origin);
        Ok(s.len() as i64)
    }
}

impl FakeStarter {
    fn origins(&self) -> Vec<CheckOrigin> {
        self.started.lock().unwrap().clone()
    }

    fn set_busy(&self, busy: bool) {
        self.busy.store(busy, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A temporary directory that is private (0700) whatever the umask, so
/// `Store::open` accepts it as a state directory.
fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    clock: TestClock,
    starter: FakeStarter,
}

/// A store with a daily 03:00 UTC schedule saved at `set_at`.
fn env(set_at: &str) -> Env {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let cat = Catalog::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let spec = ScheduleSpec {
        time_of_day: NaiveTime::from_hms_opt(3, 0, 0).unwrap(),
        tz: "UTC".into(),
        enabled: true,
    };
    store
        .set_schedule_at(Some(spec), Actor::Owner, 0, utc(set_at))
        .unwrap();
    Env {
        _dir: dir,
        store,
        clock: TestClock::new(utc(set_at)),
        starter: FakeStarter::default(),
    }
}

impl Env {
    async fn tick_at(&self, at: &str) -> Tick {
        self.clock.set_wall(utc(at));
        Scheduler::new(&self.store, &self.starter, &self.clock)
            .tick()
            .await
            .unwrap()
    }

    fn outcomes(&self) -> Vec<(String, String)> {
        self.store
            .schedule_runs()
            .unwrap()
            .into_iter()
            .map(|r| (r.due_at.format("%m-%d %H:%M").to_string(), r.outcome))
            .collect()
    }
}

#[tokio::test]
async fn unset_schedule_never_runs() {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let clock = TestClock::new(utc("2026-10-20T03:00:00Z"));
    let starter = FakeStarter::default();
    let s = Scheduler::new(&store, &starter, &clock);
    for _ in 0..3 {
        assert_eq!(s.tick().await.unwrap(), Tick::Waiting(None));
        clock.advance(Duration::from_secs(86_400));
    }
    assert!(starter.origins().is_empty());
}

#[tokio::test]
async fn runs_on_time_once() {
    let e = env("2026-10-20T01:00:00Z");
    assert_eq!(
        e.tick_at("2026-10-20T02:59:00Z").await,
        Tick::Waiting(Some(utc("2026-10-20T03:00:00Z")))
    );
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:20Z").await,
        Tick::Ran {
            origin: CheckOrigin::Scheduled,
            ..
        }
    ));
    assert_eq!(
        e.tick_at("2026-10-20T03:01:00Z").await,
        Tick::Waiting(Some(utc("2026-10-21T03:00:00Z")))
    );
    assert_eq!(e.starter.origins(), [CheckOrigin::Scheduled]);
}

#[tokio::test]
async fn due_instants_before_the_schedule_was_set_are_ignored() {
    // Saved at 10:00; today's 03:00 had already passed and is not a miss.
    let e = env("2026-10-20T10:00:00Z");
    assert_eq!(
        e.tick_at("2026-10-20T10:00:05Z").await,
        Tick::Waiting(Some(utc("2026-10-21T03:00:00Z")))
    );
    assert!(e.outcomes().is_empty());
}

#[tokio::test]
async fn missed_under_12h_runs_one_catch_up() {
    let e = env("2026-10-20T01:00:00Z");
    // The process was down at 03:00; it comes back at 09:00.
    assert!(matches!(
        e.tick_at("2026-10-20T09:00:00Z").await,
        Tick::Ran {
            origin: CheckOrigin::CatchUp,
            ..
        }
    ));
    assert_eq!(
        e.tick_at("2026-10-20T09:00:30Z").await,
        Tick::Waiting(Some(utc("2026-10-21T03:00:00Z")))
    );
    assert_eq!(e.starter.origins(), [CheckOrigin::CatchUp]);
    assert_eq!(
        e.outcomes(),
        [("10-20 03:00".to_owned(), "catch_up".to_owned())]
    );
}

#[tokio::test]
async fn missed_over_12h_recorded_not_run() {
    let e = env("2026-10-20T01:00:00Z");
    assert!(matches!(
        e.tick_at("2026-10-20T15:30:00Z").await,
        Tick::Waiting(_)
    ));
    assert!(e.starter.origins().is_empty());
    assert_eq!(
        e.outcomes(),
        [("10-20 03:00".to_owned(), "missed".to_owned())]
    );
}

#[tokio::test]
async fn several_missed_days_give_at_most_one_catch_up() {
    let e = env("2026-10-17T01:00:00Z");
    // Down from the 17th until the 20th at 05:00.
    assert!(matches!(
        e.tick_at("2026-10-20T05:00:00Z").await,
        Tick::Ran {
            origin: CheckOrigin::CatchUp,
            ..
        }
    ));
    assert_eq!(e.starter.origins(), [CheckOrigin::CatchUp]);
    assert_eq!(
        e.outcomes(),
        [
            ("10-17 03:00".to_owned(), "missed".to_owned()),
            ("10-18 03:00".to_owned(), "missed".to_owned()),
            ("10-19 03:00".to_owned(), "missed".to_owned()),
            ("10-20 03:00".to_owned(), "catch_up".to_owned()),
        ]
    );
}

/// Audit A-M4: a check that cannot start (another is running) is not
/// recorded, and is tried again: on time while within the grace, so it
/// runs once as `scheduled`.
#[tokio::test]
async fn start_refused_within_the_grace_runs_on_time_once() {
    let e = env("2026-10-20T01:00:00Z");
    e.starter.set_busy(true);
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:10Z").await,
        Tick::StartFailed { .. }
    ));
    assert!(e.outcomes().is_empty(), "nothing recorded while it waits");
    e.starter.set_busy(false);
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:40Z").await,
        Tick::Ran {
            origin: CheckOrigin::Scheduled,
            ..
        }
    ));
    assert!(matches!(
        e.tick_at("2026-10-20T03:01:10Z").await,
        Tick::Waiting(_)
    ));
    assert_eq!(e.starter.origins(), [CheckOrigin::Scheduled]);
    assert_eq!(
        e.outcomes(),
        [("10-20 03:00".to_owned(), "scheduled".to_owned())]
    );
}

/// Audit A-M4: refused past the grace, the instant becomes the one
/// catch-up (DESIGN 3.4), started once the other check has ended.
#[tokio::test]
async fn start_refused_past_the_grace_runs_one_catch_up() {
    let e = env("2026-10-20T01:00:00Z");
    e.starter.set_busy(true);
    for at in [
        "2026-10-20T03:00:05Z",
        "2026-10-20T03:30:00Z",
        "2026-10-20T07:00:00Z",
    ] {
        assert!(
            matches!(e.tick_at(at).await, Tick::StartFailed { .. }),
            "{at}"
        );
    }
    assert!(e.starter.origins().is_empty());
    assert!(e.outcomes().is_empty());
    e.starter.set_busy(false);
    assert!(matches!(
        e.tick_at("2026-10-20T07:00:30Z").await,
        Tick::Ran {
            origin: CheckOrigin::CatchUp,
            ..
        }
    ));
    assert_eq!(
        e.tick_at("2026-10-20T07:01:00Z").await,
        Tick::Waiting(Some(utc("2026-10-21T03:00:00Z")))
    );
    assert_eq!(e.starter.origins(), [CheckOrigin::CatchUp]);
    assert_eq!(
        e.outcomes(),
        [("10-20 03:00".to_owned(), "catch_up".to_owned())]
    );
}

/// Audit A-M4: refused until the catch-up window has passed, the instant
/// is recorded `missed`, and the next day's runs as usual.
#[tokio::test]
async fn start_refused_past_the_window_is_missed() {
    let e = env("2026-10-20T01:00:00Z");
    e.starter.set_busy(true);
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:05Z").await,
        Tick::StartFailed { .. }
    ));
    assert!(matches!(
        e.tick_at("2026-10-20T14:59:00Z").await,
        Tick::StartFailed { .. }
    ));
    assert!(matches!(
        e.tick_at("2026-10-20T15:00:00Z").await,
        Tick::Waiting(_)
    ));
    assert!(e.starter.origins().is_empty());
    assert_eq!(
        e.outcomes(),
        [("10-20 03:00".to_owned(), "missed".to_owned())]
    );
    e.starter.set_busy(false);
    assert!(matches!(
        e.tick_at("2026-10-21T03:00:05Z").await,
        Tick::Ran {
            origin: CheckOrigin::Scheduled,
            ..
        }
    ));
}

#[tokio::test]
async fn backward_clock_does_not_repeat_run() {
    let e = env("2026-10-20T01:00:00Z");
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:10Z").await,
        Tick::Ran { .. }
    ));
    // The wall clock is set back an hour, then runs forward past 03:00 again.
    assert!(matches!(
        e.tick_at("2026-10-20T02:00:00Z").await,
        Tick::Waiting(_)
    ));
    assert!(matches!(
        e.tick_at("2026-10-20T03:00:30Z").await,
        Tick::Waiting(_)
    ));
    assert_eq!(e.starter.origins().len(), 1);
}

#[tokio::test]
async fn schedule_change_during_wait_skips_instant() {
    let e = env("2026-10-20T01:00:00Z");
    assert_eq!(
        e.tick_at("2026-10-20T02:00:00Z").await,
        Tick::Waiting(Some(utc("2026-10-20T03:00:00Z")))
    );
    // While the scheduler waits for 03:00, the owner moves it to 04:00.
    let spec = ScheduleSpec {
        time_of_day: NaiveTime::from_hms_opt(4, 0, 0).unwrap(),
        tz: "UTC".into(),
        enabled: true,
    };
    e.store
        .set_schedule_at(Some(spec), Actor::Owner, 1, utc("2026-10-20T02:30:00Z"))
        .unwrap();
    // It wakes at 03:00, re-reads the schedule and does not run.
    assert_eq!(
        e.tick_at("2026-10-20T03:00:01Z").await,
        Tick::Waiting(Some(utc("2026-10-20T04:00:00Z")))
    );
    assert!(e.starter.origins().is_empty());
    // Unsetting it during the next wait cancels that instant too.
    e.store
        .set_schedule_at(None, Actor::Owner, 2, utc("2026-10-20T03:30:00Z"))
        .unwrap();
    assert_eq!(e.tick_at("2026-10-20T04:00:05Z").await, Tick::Waiting(None));
    assert!(e.starter.origins().is_empty());
}

#[tokio::test]
async fn scheduler_never_creates_batches() {
    // The scheduler's only effect is starting checks through CheckStarter,
    // with a scheduled or catch-up origin; it holds no executor or approval
    // handle. A day of ticks starts exactly one scheduled check.
    let e = env("2026-10-20T01:00:00Z");
    let mut t = utc("2026-10-20T01:00:00Z");
    while t < utc("2026-10-21T01:00:00Z") {
        e.clock.set_wall(t);
        Scheduler::new(&e.store, &e.starter, &e.clock)
            .tick()
            .await
            .unwrap();
        t += chrono::Duration::minutes(7);
    }
    let origins = e.starter.origins();
    assert_eq!(origins.len(), 1);
    assert!(
        origins
            .iter()
            .all(|o| matches!(o, CheckOrigin::Scheduled | CheckOrigin::CatchUp))
    );
    let _ = e.clock.now_utc();
}
