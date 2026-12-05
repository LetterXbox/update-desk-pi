//! Wall and monotonic time behind a trait, so freshness, expiry and the
//! scheduler can be tested with a controlled clock.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

pub trait Clock: Send + Sync {
    fn now_utc(&self) -> DateTime<Utc>;
    fn monotonic(&self) -> Instant;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }
    fn monotonic(&self) -> Instant {
        Instant::now()
    }
}

/// A clock whose wall time can be set (including backwards) and whose
/// monotonic time only advances.
#[derive(Debug)]
pub struct TestClock {
    state: Mutex<(DateTime<Utc>, Instant)>,
}

impl TestClock {
    pub fn new(start: DateTime<Utc>) -> Self {
        TestClock {
            state: Mutex::new((start, Instant::now())),
        }
    }

    /// Advances both wall and monotonic time.
    pub fn advance(&self, d: Duration) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.0 += chrono::Duration::from_std(d).unwrap_or(chrono::Duration::MAX);
        s.1 += d;
    }

    /// Moves wall time only, as a clock adjustment would.
    pub fn set_wall(&self, t: DateTime<Utc>) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0 = t;
    }
}

impl Clock for TestClock {
    fn now_utc(&self) -> DateTime<Utc> {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0
    }
    fn monotonic(&self) -> Instant {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clock_wall_moves_independently_of_monotonic() {
        let t0 = DateTime::parse_from_rfc3339("2026-10-22T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let c = TestClock::new(t0);
        let m0 = c.monotonic();
        c.advance(Duration::from_secs(60));
        assert_eq!(c.now_utc(), t0 + chrono::Duration::seconds(60));
        assert_eq!(c.monotonic() - m0, Duration::from_secs(60));
        c.set_wall(t0);
        assert_eq!(c.now_utc(), t0);
        assert_eq!(c.monotonic() - m0, Duration::from_secs(60));
    }
}
