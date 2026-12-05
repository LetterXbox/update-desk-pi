//! Review P330-3: one monotonic deadline for a request's judgement. While a
//! [`Budget`] is held, every program the wrapper runs (a unit query, a
//! package read, a job list) is bounded by what is left of it as well as by
//! its own limit, so a judgement never outlives its window; a program
//! started with nothing left is not run. The wrapper serves one request per
//! process, so the deadline is the process's.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);
static STARTED: Mutex<Option<Instant>> = Mutex::new(None);

/// Records when the request's process started (the first call wins); the
/// request's own `RuntimeMaxSec` counts from about then.
pub(crate) fn started() -> Instant {
    *STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(Instant::now)
}

/// When a request that may run for `total` from its start ends.
pub(crate) fn request_end(total: Duration) -> Instant {
    started() + total.saturating_sub(already_elapsed())
}

/// How much of the request had passed when its process started: none,
/// except under test, where `/hook/request-elapsed` says how many seconds.
fn already_elapsed() -> Duration {
    #[cfg(feature = "test-hooks")]
    if let Some(secs) = std::fs::read_to_string("/hook/request-elapsed")
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs);
    }
    Duration::ZERO
}

/// The deadline in force while it is held; the previous one comes back
/// when it is dropped.
pub(crate) struct Budget {
    previous: Option<Instant>,
}

/// Bounds every program run from now until the guard is dropped by
/// `deadline` (and by an outer deadline already in force, if earlier).
pub(crate) fn until(deadline: Instant) -> Budget {
    let mut d = DEADLINE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = *d;
    *d = Some(previous.map_or(deadline, |p| p.min(deadline)));
    Budget { previous }
}

impl Drop for Budget {
    fn drop(&mut self) {
        *DEADLINE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.previous;
    }
}

/// `limit`, cut to what is left of the deadline in force (zero once it has
/// passed).
pub(crate) fn cap(limit: Duration) -> Duration {
    match *DEADLINE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        Some(d) => limit.min(d.saturating_duration_since(Instant::now())),
        None => limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_caps_limits_and_nests() {
        assert_eq!(cap(Duration::from_secs(30)), Duration::from_secs(30));
        {
            let _outer = until(Instant::now() + Duration::from_secs(10));
            assert!(cap(Duration::from_secs(30)) <= Duration::from_secs(10));
            {
                let _inner = until(Instant::now() + Duration::from_secs(60));
                // An inner deadline never extends the outer one.
                assert!(cap(Duration::from_secs(30)) <= Duration::from_secs(10));
            }
            let _past = until(Instant::now());
            assert_eq!(cap(Duration::from_secs(30)), Duration::ZERO);
        }
        assert_eq!(cap(Duration::from_secs(30)), Duration::from_secs(30));
    }
}
