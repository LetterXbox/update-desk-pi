//! proc/sqlite: regressions for Astra review P18 (docs/reviews/astra-p18.md),
//! adapted from the reviewer's reproductions. The unpinned ones (C2, C3)
//! are in `unpinned.rs`; the web ones (C5, C6) in ud-web's `review.rs`.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Duration;
use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, Transport, TransportError};
use ud_exec::run_batch;
use ud_store::Store;

const RES: &str = "demo-local/npm_global";

fn setup() -> (tempfile::TempDir, Store, Tool, String) {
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
    (d, s, t, b)
}

/// C1: an active hold cannot be replaced through the active-resource
/// unique index, whatever hold id the insert carries.
#[test]
fn quarantined_hold_cannot_be_replaced_by_resource() {
    let (d, s, _t, b) = setup();
    s.claim_with_resources(
        &b,
        "i1",
        "claim",
        t0() + Duration::hours(1),
        &[RES.into()],
        t0(),
    )
    .unwrap();
    s.transition(&b, "i1", "claimed", "ready", None, t0())
        .unwrap();
    dispatch_at_t0(&s, &b, "i1", "claim", RES, "i1.s1").unwrap();
    s.mark_uncertain(&b, "i1", "lost", t0()).unwrap();
    let old = s.active_holds().unwrap().remove(0);
    let raw = rusqlite::Connection::open(d.path().join("state/desk.db")).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=ON; PRAGMA recursive_triggers=OFF;")
        .unwrap();
    for id in ["NULL", "999"] {
        for state in ["held", "quarantined"] {
            let r = raw.execute(
                &format!(
                    "INSERT OR REPLACE INTO resource_holds(hold_id, resource, batch_id, item_id, state, since)
                     VALUES ({id}, ?1, ?2, 'i1', '{state}', '2026-10-26T10:00:00Z')"
                ),
                rusqlite::params![RES, b],
            );
            assert!(r.is_err(), "replaced with id {id}, state {state}: {r:?}");
        }
    }
    assert_eq!(s.active_holds().unwrap(), vec![old]);
    // A released row for the same resource is history, not a collision.
    raw.execute(
        "INSERT INTO resource_holds(resource, batch_id, item_id, state, since, released_at)
         VALUES (?1, ?2, 'i1', 'released', '2026-10-26T10:00:00Z', '2026-10-26T10:00:00Z')",
        rusqlite::params![RES, b],
    )
    .unwrap();
}

/// C4: a lease that runs out while the step runs makes the outcome
/// unknown; the later exit releases nothing.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn lease_lost_during_step_quarantines() {
    struct DelayResult<'a>(&'a dyn Transport);
    #[async_trait::async_trait]
    impl Transport for DelayResult<'_> {
        async fn run(
            &self,
            host: &ud_core::hosts::HostSpec,
            argv: &[String],
            env: &FixedEnv,
            limit: usize,
            timeout: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            let result = self.0.run(host, argv, env, limit, timeout).await;
            if argv[0].ends_with("install-a") {
                // Heartbeats see the lapsed lease while the step's result
                // is still pending.
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
            result
        }
    }
    for heartbeat in [true, false] {
        let (_d, s, t, b) = setup();
        let clock = clock_at(t0());
        let clock2 = clock.clone();
        let install = t.install();
        let (user, uid) = me();
        let updated = AtomicBool::new(false);
        let transport = FakeTransport::new(move |_, argv| {
            let out = if argv[0] == "id" {
                if argv[1] == "-un" {
                    user.clone()
                } else {
                    uid.to_string()
                }
            } else if argv[0] == install {
                clock2.advance(std::time::Duration::from_secs(60));
                updated.store(true, Ordering::SeqCst);
                String::new()
            } else if updated.load(Ordering::SeqCst) {
                "1.1.0".into()
            } else {
                "1.0.0".into()
            };
            Ok(CmdOutput {
                code: Some(0),
                stdout: out,
                stderr: String::new(),
                program_path: None,
            })
        });
        let delayed = DelayResult(&transport);
        let fetch = FixtureFetch::new();
        let mut c = if heartbeat {
            ctx(&s, &delayed, &fetch, &*clock)
        } else {
            // No heartbeat runs while the step does: only the final check.
            ctx(&s, &transport, &fetch, &*clock)
        };
        c.lease = std::time::Duration::from_millis(30);
        // A lapsed lease skips the exit record, and so its fault point
        // (review P110-C3).
        let exit_point = std::sync::Arc::new(AtomicBool::new(false));
        let reached = exit_point.clone();
        ud_store::faults::on_failpoint("dispatch.before_exit_record", move || {
            reached.store(true, Ordering::SeqCst);
        });
        let out = run_batch(&c, &b).await.unwrap();
        assert!(!exit_point.load(Ordering::SeqCst), "heartbeat={heartbeat}");
        assert_eq!(out.items[0].1, "needs_decision", "heartbeat={heartbeat}");
        let it = s.batch_item(&b, "i1").unwrap().unwrap();
        assert!(
            it.detail
                .unwrap()
                .contains("the claim's lease ran out while the step ran (it later exited 0)"),
            "heartbeat={heartbeat}"
        );
        let holds = s.active_holds().unwrap();
        assert_eq!(holds.len(), 1);
        assert_eq!(holds[0].state, "quarantined");
    }
}

/// C5: Stop on a batch that never started ends it at once and frees its
/// records; on a running batch it only stops later claims.
#[test]
fn stop_ends_an_unstarted_batch() {
    let (_d, s, _t, b) = setup();
    assert!(s.request_stop(&b, t0()).unwrap());
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("stopped"));
    let it = s.batch_item(&b, "i1").unwrap().unwrap();
    assert_eq!(it.state, "not_started");
    assert_eq!(
        it.detail.as_deref(),
        Some("stopped before the batch started")
    );
    assert!(!s.request_stop(&b, t0()).unwrap(), "only once");
    // The record is free for a new approval.
    let d2 = private_tempdir();
    let t2 = Tool::new(d2.path(), "a", "1.0.0", "");
    approve(
        &s,
        vec![item(
            "a",
            &t2,
            "1.0.0",
            "1.1.0",
            vec![vec![t2.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );

    let (_d, s, _t, b) = setup();
    assert!(s.set_batch_state(&b, &["approved"], "running").unwrap());
    assert!(s.request_stop(&b, t0()).unwrap());
    assert_eq!(s.batch_state(&b).unwrap().as_deref(), Some("running"));
    assert_eq!(s.batch_item(&b, "i1").unwrap().unwrap().state, "pending");
}
