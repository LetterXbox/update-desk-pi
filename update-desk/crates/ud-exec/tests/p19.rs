//! proc/sqlite: regressions for Astra review P19 (docs/reviews/astra-p19.md).
//! The interrupted collateral check (C1) is in `unpinned.rs`.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Duration;
use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_core::clock::Clock;
use ud_exec::run_batch;

/// C2: a renewal reads the clock while it holds the write lock, so a lease
/// that ran out while it waited for SQLite is not renewed.
#[test]
fn renewal_reads_the_clock_inside_its_transaction() {
    struct LockProbe {
        db: std::path::PathBuf,
        locked: AtomicBool,
    }
    impl Clock for LockProbe {
        fn now_utc(&self) -> chrono::DateTime<chrono::Utc> {
            let raw = rusqlite::Connection::open(&self.db).unwrap();
            raw.busy_timeout(std::time::Duration::ZERO).unwrap();
            let held = raw.execute_batch("BEGIN IMMEDIATE").is_err();
            if !held {
                raw.execute_batch("ROLLBACK").unwrap();
            }
            self.locked.store(held, Ordering::SeqCst);
            // The lease (to t0 + 1 h) ran out while the caller waited.
            t0() + Duration::hours(2)
        }
        fn monotonic(&self) -> std::time::Instant {
            std::time::Instant::now()
        }
    }
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &s,
        vec![item(
            "a",
            &t,
            "1.0.0",
            "1.1.0",
            vec![vec![t.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    s.claim_with_resources(
        &b,
        "i1",
        "c",
        t0() + Duration::hours(1),
        &["demo-local/npm_global".into()],
        t0(),
    )
    .unwrap();
    let clock = LockProbe {
        db: d.path().join("state/desk.db"),
        locked: AtomicBool::new(false),
    };
    assert!(
        !s.renew_lease(&b, "i1", "c", Duration::hours(1), &clock)
            .unwrap()
    );
    assert!(
        clock.locked.load(Ordering::SeqCst),
        "clock read outside the transaction"
    );
    assert!(
        s.renew_lease(&b, "i1", "c", Duration::hours(1), &*clock_at(t0()))
            .unwrap(),
        "a live lease is renewed"
    );
}

/// C3: a normal step that outlasts its lease completes through heartbeat
/// renewals.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn long_step_completes_through_renewals() {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "sleep 1.5");
    let now = chrono::Utc::now();
    let b = approve(
        &s,
        vec![item(
            "a",
            &t,
            "1.0.0",
            "1.1.0",
            vec![vec![t.install(), "1.1.0".into()]],
        )],
        now,
        24,
    );
    let clock = ud_core::clock::SystemClock;
    let fetch = FixtureFetch::new();
    let mut c = ctx(&s, &LocalTransport, &fetch, &clock);
    c.lease = std::time::Duration::from_millis(500);
    let out = run_batch(&c, &b).await.unwrap();
    assert_eq!(out.state, "completed", "{out:?}");
    assert!(s.active_holds().unwrap().is_empty());
}
