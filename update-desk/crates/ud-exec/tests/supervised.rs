//! proc/sqlite: supervised runs (DESIGN 5.3; PLAN Task 21). The
//! supervisor advances a batch delegated to one launch by one step per
//! `ud_step_next`, through the executor's own per-step machinery.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use serde_json::Value;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_core::clock::{Clock, TestClock};
use ud_core::plan::PlanItem;
use ud_core::snapshot::Executor;
use ud_exec::{ExecError, Stage, StepStart, Supervisor, SupervisorConfig, recover, run_batch};
use ud_store::{
    Actor, AdmitRefusal, BindRefusal, ConfigFields, KeyChange, LAPSED, REPORTED, ReportOutcome,
    Store,
};

const LAUNCH: &str = "launch-a";

struct Desk {
    _d: tempfile::TempDir,
    state: PathBuf,
    store: Arc<Store>,
    clock: Arc<TestClock>,
    tool: Tool,
    /// Record `b`'s own tool.
    tool_b: Tool,
    conversation: i64,
}

fn desk(install_body: &str) -> Desk {
    let d = private_tempdir();
    let state = d.path().join("state");
    let store = Arc::new(Store::open(&state).unwrap());
    let tool = Tool::new(d.path(), "a", "1.0.0", install_body);
    let tool_b = Tool::new(d.path(), "b", "1.0.0", install_body);
    let conversation = store.start_conversation(LAUNCH, 0, t0()).unwrap();
    Desk {
        _d: d,
        state,
        store,
        clock: clock_at(t0()),
        tool,
        tool_b,
        conversation,
    }
}

fn config(d: &Desk) -> SupervisorConfig {
    SupervisorConfig {
        store: d.store.clone(),
        transport: Arc::new(LocalTransport),
        fetch: Arc::new(FixtureFetch::new()),
        endpoints: Default::default(),
        clock: d.clock.clone(),
        redact: Arc::new(|s: &str| s.to_owned()),
        step_timeout: Duration::from_secs(60),
        probe_timeout: Duration::from_secs(10),
        // Longer than the clock jumps the deadline tests make.
        lease: Duration::from_secs(600),
    }
}

fn sup(d: &Desk) -> Arc<Supervisor> {
    Supervisor::new(config(d))
}

fn sup_with(d: &Desk, hook: Arc<dyn Fn(Stage) + Send + Sync>) -> Arc<Supervisor> {
    Supervisor::with_hook(config(d), hook)
}

/// A hook that runs `f` the first time the unit reaches `stage`.
fn once_at(stage: Stage, f: impl Fn() + Send + Sync + 'static) -> Arc<dyn Fn(Stage) + Send + Sync> {
    let done = AtomicBool::new(false);
    Arc::new(move |s| {
        if s == stage && !done.swap(true, Ordering::SeqCst) {
            f();
        }
    })
}

fn steps(d: &Desk, record: &str, n: usize) -> PlanItem {
    let tool = if record == "b" { &d.tool_b } else { &d.tool };
    let s = (0..n)
        .map(|_| vec![tool.install(), "1.1.0".into()])
        .collect();
    item(record, tool, "1.0.0", "1.1.0", s)
}

/// An assistant batch of `items`, bound to the conversation's launch.
fn bound(d: &Desk, items: Vec<PlanItem>) -> String {
    let b = approve_as(&d.store, items, t0(), 24, Executor::Assistant);
    d.store
        .bind_delegation(&b, LAUNCH, d.conversation, 0, t0())
        .unwrap()
        .unwrap();
    b
}

/// One `ud_step_next` call, waited for.
async fn step(sv: &Arc<Supervisor>, b: &str, call: &str) -> Value {
    let a = match sv.step_next(LAUNCH, b, call).unwrap() {
        StepStart::Started(rx) => rx.await.unwrap().expect("the unit's task failed"),
        StepStart::Answered(a) => a,
        other => panic!("{other:?}"),
    };
    serde_json::from_str(&a).unwrap()
}

/// A supervised batch holding the version-1
/// `npm_global_install`, stored before it stopped being approvable, sends
/// nothing, on its first step and on a step taken over after a handback:
/// no probe and no step, the item settled with the reason.
#[tokio::test]
async fn a_supervised_version1_npm_step_is_refused_first_and_taken_over() {
    use ud_adapters::transport::{FakeTransport, TransportError};
    let d = desk("");
    let host = Arc::new(FakeTransport::new(|_, _| Err(TransportError::NotFound)));
    let sv = Supervisor::new(SupervisorConfig {
        transport: host.clone(),
        ..config(&d)
    });
    let first = bound(&d, vec![steps(&d, "a", 1)]);
    step(&sv, &first, "call-1").await;
    let (state, detail) = item_state(&d.store, &first, "i1");
    assert_eq!(state, "not_started");
    assert!(
        detail
            .as_deref()
            .is_some_and(|x| x.contains(ud_core::readiness::NPM_V1_REFUSAL)),
        "{detail:?}"
    );
    let taken = bound(&d, vec![steps(&d, "a", 2)]);
    assert!(matches!(
        d.store
            .admit_step_request("call-2", &taken, LAUNCH, t0())
            .unwrap(),
        ud_store::Admission::Admitted
    ));
    let res = vec![("i1".to_owned(), vec!["demo-local/npm_global".to_owned()])];
    let owned = d
        .store
        .take_step_item(
            "call-2",
            &taken,
            "unit-1",
            &res,
            t0() + chrono::Duration::hours(1),
            t0(),
        )
        .unwrap();
    assert!(
        matches!(owned, ud_store::Ownership::Claimed { .. }),
        "{owned:?}"
    );
    assert!(
        d.store
            .transition(&taken, "i1", "claimed", "step_done", None, t0())
            .unwrap()
    );
    assert!(matches!(
        d.store
            .hand_back("call-2", &taken, "i1", "unit-1", t0())
            .unwrap(),
        ud_store::HandBack::Done(_)
    ));
    step(&sv, &taken, "call-3").await;
    let (state, detail) = item_state(&d.store, &taken, "i1");
    assert_eq!(state, "needs_decision");
    assert!(
        detail
            .as_deref()
            .is_some_and(|x| x.contains(ud_core::readiness::NPM_V1_REFUSAL)),
        "{detail:?}"
    );
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert_eq!(d.tool.log_lines(), 0);
    assert!(d.store.active_holds().unwrap().is_empty());
}

fn items(store: &Store, b: &str) -> Vec<(String, String)> {
    store
        .batch_items(b)
        .unwrap()
        .into_iter()
        .map(|i| (i.item_id, i.state))
        .collect()
}

fn item_state(store: &Store, b: &str, i: &str) -> (String, Option<String>) {
    let r = store.batch_item(b, i).unwrap().unwrap();
    (r.state, r.detail)
}

/// The kinds of the item's events, oldest first.
fn kinds(store: &Store, b: &str, i: &str) -> Vec<String> {
    store
        .item_events(b)
        .unwrap()
        .into_iter()
        .filter(|e| e.0 == i)
        .map(|e| e.2)
        .collect()
}

/// Waits (bounded) until the request is answered; returns its state.
async fn answered(store: &Store, request: &str) -> String {
    for _ in 0..400 {
        if let Some((state, Some(_))) = store.step_request(request).unwrap() {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never answered");
}

fn stop_panel(store: &Store, conversation: i64) {
    store
        .record_run_stop(conversation, "Run stopped by the owner", t0())
        .unwrap();
}

fn report(store: &Store, b: &str, i: &str) -> ReportOutcome {
    store
        .report_item(
            b,
            i,
            LAUNCH,
            "agent_needs_decision",
            "the step printed a migration prompt",
            true,
            None,
            t0(),
        )
        .unwrap()
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn lost_reply_retry_returns_same_answer_no_advance() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    let sv = sup(&d);
    let first = step(&sv, &b, "c1").await;
    assert_eq!(first["result"], "step_ran", "{first}");
    assert_eq!(first["item"]["state"], "ready");
    assert_eq!(first["step"]["exit_code"], 0);
    // The reply was lost; Pi retries the same call.
    let again = step(&sv, &b, "c1").await;
    assert_eq!(again, first);
    assert_eq!(d.tool.log_lines(), 1);
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    // A new call advances: the last step, then verification.
    let next = step(&sv, &b, "c2").await;
    assert_eq!(next["item"]["state"], "verified_installed", "{next}");
    assert_eq!(next["batch_state"], "completed");
    assert_eq!(d.tool.log_lines(), 2);
    let done = step(&sv, &b, "c3").await;
    assert_eq!(done["result"], "batch_finished");
    assert_eq!(d.tool.log_lines(), 2);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn concurrent_duplicate_requests_dispatch_once() {
    let d = desk("sleep 1");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    let sv = sup(&d);
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let call = |sv: Arc<Supervisor>, barrier: Arc<std::sync::Barrier>, b: String| {
        tokio::task::spawn_blocking(move || {
            barrier.wait();
            sv.step_next(LAUNCH, &b, "c1").unwrap()
        })
    };
    let x = call(sv.clone(), barrier.clone(), b.clone());
    let y = call(sv.clone(), barrier.clone(), b.clone());
    let (x, y) = (x.await.unwrap(), y.await.unwrap());
    let (started, other) = match (x, y) {
        (StepStart::Started(rx), o) | (o, StepStart::Started(rx)) => (rx, o),
        other => panic!("{other:?}"),
    };
    assert!(matches!(other, StepStart::InFlight), "{other:?}");
    started.await.unwrap().unwrap();
    assert_eq!(d.tool.log_lines(), 1);
    assert_eq!(d.store.dispatch_count(&b, "i1.s1").unwrap(), 1);
}

#[tokio::test]
async fn different_request_while_in_flight_busy() {
    let d = desk("sleep 1");
    let b = bound(&d, vec![steps(&d, "a", 1), steps(&d, "b", 1)]);
    let sv = sup(&d);
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("not started");
    };
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Busy
    ));
    rx.await.unwrap().unwrap();
    // Busy stored nothing: the same call is admitted now.
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["item_id"], "i2", "{a}");
}

#[tokio::test]
async fn other_launch_refused() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    let sv = sup(&d);
    assert!(matches!(
        sv.step_next("launch-b", &b, "c1").unwrap(),
        StepStart::Refused(AdmitRefusal::NotDelegated)
    ));
    assert_eq!(d.store.step_request("launch-b/c1").unwrap(), None);
    assert_eq!(d.tool.log_lines(), 0);
    // A request id used for one batch is refused for another.
    let other = bound(&d, vec![steps(&d, "b", 1)]);
    step(&sv, &b, "c1").await;
    assert!(matches!(
        sv.step_next(LAUNCH, &other, "c1").unwrap(),
        StepStart::Refused(AdmitRefusal::Conflict)
    ));
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn session_restart_revokes_delegation() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2), steps(&d, "b", 1)]);
    let sv = sup(&d);
    step(&sv, &b, "c1").await;
    // The desk restarts: its open conversations end, revoking.
    d.store
        .end_open_conversations("restarted", "Update Desk restarted", t0())
        .unwrap();
    assert_eq!(
        d.store.delegation(&b).unwrap(),
        Some((LAUNCH.to_owned(), true))
    );
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Refused(AdmitRefusal::NotDelegated)
    ));
    assert_eq!(
        items(&d.store, &b),
        [
            ("i1".into(), "needs_decision".into()),
            ("i2".into(), "not_started".into())
        ]
    );
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "stopped");
    assert!(d.store.active_holds().unwrap().is_empty());
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
}

#[tokio::test]
async fn revoked_batch_cannot_rebind() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    stop_panel(&d.store, d.conversation);
    let c = d.store.start_conversation(LAUNCH, 0, t0()).unwrap();
    assert_eq!(
        d.store.bind_delegation(&b, LAUNCH, c, 0, t0()).unwrap(),
        Err(BindRefusal::AlreadyBound)
    );
    // Binding checks the conversation it was read from.
    let fresh = approve_as(
        &d.store,
        vec![steps(&d, "b", 1)],
        t0(),
        24,
        Executor::Assistant,
    );
    assert_eq!(
        d.store
            .bind_delegation(&fresh, LAUNCH, d.conversation, 0, t0())
            .unwrap(),
        Err(BindRefusal::StopPressed),
        "the panel's Stop raised the stop generation"
    );
    d.store
        .end_conversation(c, "owner_ended", "ended", t0())
        .unwrap();
    assert_eq!(
        d.store.bind_delegation(&fresh, LAUNCH, c, 0, t0()).unwrap(),
        Err(BindRefusal::SessionEnded)
    );
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn assistant_stop_revokes_bound_delegation_keeps_dispatched_step() {
    let d = desk("sleep 1");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    let (store, conversation) = (d.store.clone(), d.conversation);
    let sv = sup_with(
        &d,
        once_at(Stage::Dispatched, move || stop_panel(&store, conversation)),
    );
    let a = step(&sv, &b, "c1").await;
    // The dispatched step ran to its recorded exit; nothing later.
    assert_eq!(a["step"]["exit_code"], 0, "{a}");
    assert_eq!(d.tool.log_lines(), 1);
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    let (state, detail) = item_state(&d.store, &b, "i1");
    assert_eq!(state, "needs_decision");
    assert!(detail.unwrap().starts_with("stopped after this step"));
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "stopped");
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Refused(AdmitRefusal::NotDelegated)
    ));
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn assistant_cannot_skip_verification() {
    // The step exits 0 but changes nothing: the executor's own probe
    // decides, not the exit and not the assistant.
    let d = desk("exit 0");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    let a = step(&sup(&d), &b, "c1").await;
    assert_eq!(a["step"]["exit_code"], 0);
    assert_eq!(a["item"]["state"], "verify_mismatch", "{a}");
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "failed");
}

#[tokio::test]
async fn desk_executor_batch_refuses_step_next() {
    let d = desk("");
    let desk_batch = approve(&d.store, vec![steps(&d, "a", 1)], t0(), 24);
    assert_eq!(
        d.store
            .bind_delegation(&desk_batch, LAUNCH, d.conversation, 0, t0())
            .unwrap(),
        Err(BindRefusal::NotSupervised)
    );
    assert!(matches!(
        sup(&d).step_next(LAUNCH, &desk_batch, "c1").unwrap(),
        StepStart::Refused(AdmitRefusal::NotSupervised)
    ));
    // And the desk does not run a supervised batch by itself.
    let assisted = approve_as(
        &d.store,
        vec![steps(&d, "b", 1)],
        t0(),
        24,
        Executor::Assistant,
    );
    let fetch = FixtureFetch::new();
    assert!(matches!(
        run_batch(
            &ctx(&d.store, &LocalTransport, &fetch, &*d.clock),
            &assisted
        )
        .await,
        Err(ExecError::Supervised)
    ));
    assert_eq!(d.store.batch_state(&assisted).unwrap().unwrap(), "approved");
    assert_eq!(d.tool.log_lines(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn needs_decision_report_stops_items_by_state() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2), steps(&d, "b", 1)]);
    let sv = sup(&d);
    step(&sv, &b, "c1").await;
    // Between steps and pending items settle at once.
    assert_eq!(report(&d.store, &b, "i1"), ReportOutcome::Recorded);
    assert_eq!(report(&d.store, &b, "i2"), ReportOutcome::Recorded);
    for i in ["i1", "i2"] {
        assert_eq!(
            item_state(&d.store, &b, i),
            ("needs_decision".into(), Some(REPORTED.into()))
        );
    }
    assert!(d.store.active_holds().unwrap().is_empty());
    // The last item's stop finalized the batch.
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "failed");
    // A final item only gets the annotation.
    assert_eq!(report(&d.store, &b, "i1"), ReportOutcome::Recorded);
    let reports = d
        .store
        .item_events(&b)
        .unwrap()
        .into_iter()
        .filter(|e| e.0 == "i1" && e.2 == "agent_needs_decision")
        .count();
    assert_eq!(reports, 2);
    assert_eq!(report(&d.store, &b, "i9"), ReportOutcome::UnknownItem);
    assert_eq!(
        d.store
            .report_item(&b, "i1", "launch-b", "agent_note", "x", false, None, t0())
            .unwrap(),
        ReportOutcome::NotDelegated
    );
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn assistant_stop_racing_dispatch_dispatches_nothing_later() {
    // The Stop commits after the call took the item, before its dispatch:
    // first on a claim (preflight), then on a takeover between steps.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    let (store, conversation) = (d.store.clone(), d.conversation);
    let sv = sup_with(
        &d,
        once_at(Stage::Owned, move || stop_panel(&store, conversation)),
    );
    let a = step(&sv, &b, "c1").await;
    assert_eq!(a["item"]["state"], "not_started", "{a}");
    assert_eq!(d.tool.log_lines(), 0);
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "stopped");
    // The stop blocked the move from preflight to `ready` itself.
    assert!(!kinds(&d.store, &b, "i1").contains(&"ready".to_owned()));

    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    step(&sup(&d), &b, "c1").await;
    let (store, conversation) = (d.store.clone(), d.conversation);
    let sv = sup_with(
        &d,
        once_at(Stage::Owned, move || stop_panel(&store, conversation)),
    );
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["state"], "needs_decision", "{a}");
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    assert_eq!(d.tool.log_lines(), 1);
    assert!(d.store.active_holds().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn needs_decision_racing_step_next_stops_item() {
    // The report commits while the call owns the item: on a claim, and on a
    // takeover. The owner settles it; nothing is dispatched.
    for after_a_step in [false, true] {
        let d = desk("");
        let b = bound(&d, vec![steps(&d, "a", 2)]);
        if after_a_step {
            step(&sup(&d), &b, "c1").await;
        }
        let (store, batch) = (d.store.clone(), b.clone());
        let sv = sup_with(
            &d,
            once_at(Stage::Owned, move || {
                assert_eq!(report(&store, &batch, "i1"), ReportOutcome::Recorded);
            }),
        );
        let a = step(&sv, &b, "c2").await;
        assert_eq!(
            item_state(&d.store, &b, "i1"),
            ("needs_decision".into(), Some(REPORTED.into())),
            "{a}"
        );
        assert_eq!(d.tool.log_lines(), usize::from(after_a_step));
        assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
        if !after_a_step {
            assert!(!kinds(&d.store, &b, "i1").contains(&"ready".to_owned()));
        }
        assert!(d.store.active_holds().unwrap().is_empty());
    }
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn stop_during_verification_still_verifies() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1)]);
    let (store, conversation) = (d.store.clone(), d.conversation);
    let sv = sup_with(
        &d,
        once_at(Stage::Verifying, move || stop_panel(&store, conversation)),
    );
    let a = step(&sv, &b, "c1").await;
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
    assert!(d.store.delegation(&b).unwrap().unwrap().1, "revoked");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn stop_just_before_and_after_final_exit_still_verifies() {
    for stage in [Stage::Dispatched, Stage::Exited] {
        let d = desk("");
        let b = bound(&d, vec![steps(&d, "a", 1)]);
        let (store, conversation) = (d.store.clone(), d.conversation);
        let sv = sup_with(&d, once_at(stage, move || stop_panel(&store, conversation)));
        let a = step(&sv, &b, "c1").await;
        assert_eq!(a["item"]["state"], "verified_installed", "{stage:?}: {a}");
        assert_eq!(d.tool.log_lines(), 1);
    }
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn handback_against_stop_both_orders() {
    // The Stop commits first: the handback fails and the owner settles.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    let (store, conversation) = (d.store.clone(), d.conversation);
    let sv = sup_with(
        &d,
        once_at(Stage::Exited, move || stop_panel(&store, conversation)),
    );
    step(&sv, &b, "c1").await;
    let (state, detail) = item_state(&d.store, &b, "i1");
    assert_eq!(state, "needs_decision");
    assert!(detail.unwrap().starts_with("stopped after this step"));
    // The handback commits first: the item waits unowned, and the Stop
    // settles it.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    step(&sup(&d), &b, "c1").await;
    assert_eq!(item_state(&d.store, &b, "i1").0, "ready");
    stop_panel(&d.store, d.conversation);
    let (state, detail) = item_state(&d.store, &b, "i1");
    assert_eq!(state, "needs_decision");
    assert!(detail.unwrap().starts_with("stopped after this step"));
    assert!(d.store.active_holds().unwrap().is_empty());
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "stopped");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn deadline_lapses_while_assistant_active() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2), steps(&d, "b", 1)]);
    let sv = sup(&d);
    step(&sv, &b, "c1").await;
    assert_eq!(
        d.store.active_holds().unwrap().len(),
        1,
        "held between steps"
    );
    d.clock.advance(Duration::from_secs(19 * 60));
    sv.sweep().await.unwrap();
    assert_eq!(item_state(&d.store, &b, "i1").0, "ready");
    d.clock.advance(Duration::from_secs(60));
    sv.sweep().await.unwrap();
    assert_eq!(
        item_state(&d.store, &b, "i1"),
        ("needs_decision".into(), Some(LAPSED.into()))
    );
    assert!(d.store.active_holds().unwrap().is_empty());
    // The batch goes on with its next item; the lapsed one stays.
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["item_id"], "i2", "{a}");
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn call_and_sweep_at_deadline_both_orders() {
    // The call comes after the deadline, before any sweep: it settles the
    // item as the sweep would and dispatches nothing.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    let sv = sup(&d);
    step(&sv, &b, "c1").await;
    d.clock.advance(Duration::from_secs(20 * 60));
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["result"], "lapsed", "{a}");
    assert_eq!(item_state(&d.store, &b, "i1").1.as_deref(), Some(LAPSED));
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    // The call takes the item first; a sweep at the deadline leaves the
    // owned item alone.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    step(&sup(&d), &b, "c1").await;
    d.clock.advance(Duration::from_secs(19 * 60));
    let (store, clock) = (d.store.clone(), d.clock.clone());
    let sv = sup_with(
        &d,
        once_at(Stage::Owned, move || {
            clock.advance(Duration::from_secs(2 * 60));
            assert!(store.sweep_supervised(clock.now_utc()).unwrap().is_empty());
        }),
    );
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn call_cancelled_still_finishes_and_answers() {
    // Dropped at once, before its task could start, and while its step
    // runs: the desk's task finishes the unit and writes the answer.
    let d = desk("sleep 1");
    let b = bound(&d, vec![steps(&d, "a", 1), steps(&d, "b", 1)]);
    let sv = sup(&d);
    drop(sv.step_next(LAUNCH, &b, "c1").unwrap());
    assert_eq!(answered(&d.store, &format!("{LAUNCH}/c1")).await, "done");
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c2").unwrap() else {
        panic!("not started");
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(rx);
    assert_eq!(answered(&d.store, &format!("{LAUNCH}/c2")).await, "done");
    assert_eq!(
        items(&d.store, &b),
        [
            ("i1".into(), "verified_installed".into()),
            ("i2".into(), "verified_installed".into())
        ]
    );
    assert_eq!(d.tool.log_lines() + d.tool_b.log_lines(), 2);
}

/// After a crash at `stage`, a restart (open conversations ended, then
/// startup recovery) settles from what was persisted, without running a
/// step again; the request is answered as interrupted.
async fn crash_at(stage: Stage, steps_n: usize) -> (Desk, String, Value) {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", steps_n)]);
    let sv = sup_with(&d, once_at(stage, || panic!("crash")));
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    assert!(sv.blocked(&b));
    let busy = sv.step_next(LAUNCH, &b, "c2").unwrap();
    assert!(matches!(busy, StepStart::Busy), "{busy:?}");
    drop(sv);
    d.store
        .end_open_conversations("restarted", "Update Desk restarted", t0())
        .unwrap();
    let fetch = FixtureFetch::new();
    recover(&ctx(&d.store, &LocalTransport, &fetch, &*d.clock))
        .await
        .unwrap();
    let a = match sup(&d).step_next(LAUNCH, &b, "c1").unwrap() {
        StepStart::Answered(a) => serde_json::from_str(&a).unwrap(),
        other => panic!("{other:?}"),
    };
    (d, b, a)
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn crash_boundaries_recover_from_what_was_persisted() {
    // Before dispatch: owned, nothing dispatched.
    let (d, b, a) = crash_at(Stage::Owned, 1).await;
    assert_eq!(a["result"], "interrupted", "{a}");
    assert_eq!(a["step"], Value::Null);
    assert_eq!(
        item_state(&d.store, &b, "i1"),
        (
            "needs_decision".into(),
            Some("interrupted before dispatch".into())
        )
    );
    assert_eq!(d.tool.log_lines(), 0);
    // Right after the dispatch commits: unknown, quarantined, not rerun.
    let (d, b, a) = crash_at(Stage::Dispatched, 1).await;
    assert_eq!(a["step"]["exit_code"], Value::Null, "{a}");
    assert_eq!(item_state(&d.store, &b, "i1").0, "needs_decision");
    assert_eq!(d.store.active_holds().unwrap()[0].state, "quarantined");
    assert_eq!(d.store.dispatch_count(&b, "i1.s1").unwrap(), 1);
    assert_eq!(d.tool.log_lines(), 0);
    // After the exit, before the handback.
    let (d, b, a) = crash_at(Stage::Exited, 2).await;
    assert_eq!(a["step"]["exit_code"], 0, "{a}");
    assert!(
        item_state(&d.store, &b, "i1")
            .1
            .unwrap()
            .starts_with("interrupted after a step exited 0")
    );
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    assert_eq!(d.tool.log_lines(), 1);
    // During verification: verification runs again.
    let (d, _, a) = crash_at(Stage::Verifying, 1).await;
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
    assert_eq!(d.tool.log_lines(), 1);
    // After a settlement that is separate from the answer.
    let (d, b, a) = crash_at(Stage::Settled, 1).await;
    assert_eq!(a["result"], "interrupted");
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "completed");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn crash_right_after_handback_returns_stored_answer() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2)]);
    let sv = sup_with(&d, once_at(Stage::HandedBack, || panic!("crash")));
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    // The answer committed with the handback: a retry reads it and
    // advances nothing.
    let StepStart::Answered(a) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("no stored answer");
    };
    let a: Value = serde_json::from_str(&a).unwrap();
    assert_eq!(a["result"], "step_ran");
    assert_eq!(d.tool.log_lines(), 1);
    assert_eq!(d.store.dispatch_count(&b, "i1.s2").unwrap(), 0);
    // The failed task's entry blocks new calls until its cleanup commits.
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Busy
    ));
    // The sweep drops the entry: nothing was left in flight.
    sv.sweep().await.unwrap();
    assert!(!sv.blocked(&b));
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
}

#[tokio::test]
async fn task_panic_blocks_batch_until_sweep_cleanup() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1), steps(&d, "b", 1)]);
    let sv = sup_with(&d, once_at(Stage::Owned, || panic!("task panic")));
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Busy
    ));
    // Cleanup writes fail, repeatedly: the batch stays blocked and nothing
    // is answered without a committed write.
    let raw = rusqlite::Connection::open(d.state.join("desk.db")).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER test_fail BEFORE UPDATE ON step_requests
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    for _ in 0..2 {
        sv.sweep().await.unwrap();
        assert!(sv.blocked(&b));
        assert_eq!(
            d.store
                .step_request(&format!("{LAUNCH}/c1"))
                .unwrap()
                .unwrap()
                .0,
            "in_flight"
        );
    }
    raw.execute_batch("DROP TRIGGER test_fail;").unwrap();
    sv.sweep().await.unwrap();
    assert!(!sv.blocked(&b));
    assert_eq!(
        d.store
            .step_request(&format!("{LAUNCH}/c1"))
            .unwrap()
            .unwrap()
            .0,
        "interrupted"
    );
    assert_eq!(
        item_state(&d.store, &b, "i1"),
        (
            "needs_decision".into(),
            Some("interrupted before dispatch".into())
        )
    );
    // Unblocked: the next call goes on with the next item.
    let a = step(&sv, &b, "c2").await;
    assert_eq!(a["item"]["item_id"], "i2", "{a}");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn resolved_item_stays_resolved_after_stop_report_and_recovery() {
    // The report races the call; the unit then crashes after settling, so
    // its request is still in flight when the owner accepts the item.
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 1), steps(&d, "b", 1)]);
    let (store, batch) = (d.store.clone(), b.clone());
    let reported = AtomicBool::new(false);
    let sv = sup_with(
        &d,
        Arc::new(move |s| {
            if s == Stage::Owned && !reported.swap(true, Ordering::SeqCst) {
                report(&store, &batch, "i1");
            }
            if s == Stage::Settled {
                panic!("crash");
            }
        }),
    );
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    assert_eq!(item_state(&d.store, &b, "i1").0, "needs_decision");
    assert!(
        d.store
            .transition(
                &b,
                "i1",
                "needs_decision",
                "resolved",
                Some("accepted"),
                t0()
            )
            .unwrap()
    );
    assert_eq!(report(&d.store, &b, "i1"), ReportOutcome::Recorded);
    stop_panel(&d.store, d.conversation);
    assert_eq!(item_state(&d.store, &b, "i1").0, "resolved");
    let fetch = FixtureFetch::new();
    recover(&ctx(&d.store, &LocalTransport, &fetch, &*d.clock))
        .await
        .unwrap();
    assert_eq!(item_state(&d.store, &b, "i1").0, "resolved");
    let (state, answer) = d
        .store
        .step_request(&format!("{LAUNCH}/c1"))
        .unwrap()
        .unwrap();
    assert_eq!(state, "interrupted");
    let a: Value = serde_json::from_str(&answer.unwrap()).unwrap();
    assert_eq!(a["item"]["state"], "resolved");
    assert_eq!(
        items(&d.store, &b),
        [
            ("i1".into(), "resolved".into()),
            ("i2".into(), "not_started".into())
        ]
    );
    assert_eq!(d.tool.log_lines(), 0);
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn config_save_revokes_bound_batches_and_late_binding() {
    let d = desk("");
    let b = bound(&d, vec![steps(&d, "a", 2), steps(&d, "b", 1)]);
    let sv = sup(&d);
    step(&sv, &b, "c1").await;
    // A new revision (a changed setting, a replaced or deleted key: every
    // save is one) revokes in its own transaction.
    let fields = ConfigFields {
        provider_id: "demo".into(),
        base_url: Some("https://llm.example/v1".into()),
        origin: "https://llm.example".into(),
        model: "demo-model".into(),
    };
    d.store
        .save_config(0, &fields, KeyChange::Keep, None, Actor::Owner, t0())
        .unwrap();
    assert_eq!(
        items(&d.store, &b),
        [
            ("i1".into(), "needs_decision".into()),
            ("i2".into(), "not_started".into())
        ]
    );
    assert_eq!(d.store.batch_state(&b).unwrap().unwrap(), "stopped");
    assert!(matches!(
        sv.step_next(LAUNCH, &b, "c2").unwrap(),
        StepStart::Refused(AdmitRefusal::NotDelegated)
    ));
    // A binding that read the session before the save, and binds after its
    // commit but before the panel hears of it, is refused.
    let fresh = approve_as(
        &d.store,
        vec![steps(&d, "c", 1)],
        t0(),
        24,
        Executor::Assistant,
    );
    assert_eq!(
        d.store
            .bind_delegation(&fresh, LAUNCH, d.conversation, 0, t0())
            .unwrap(),
        Err(BindRefusal::SettingsChanged)
    );
    assert_eq!(d.store.batch_state(&fresh).unwrap().unwrap(), "approved");
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn held_resource_answers_waiting_and_dispatches_nothing() {
    // Another batch's item holds the resource between its steps.
    let d = desk("");
    let first = bound(&d, vec![steps(&d, "a", 2)]);
    let second = bound(&d, vec![steps(&d, "b", 1)]);
    let sv = sup(&d);
    step(&sv, &first, "c1").await;
    let a = step(&sv, &second, "c2").await;
    assert_eq!(a["result"], "waiting", "{a}");
    assert_eq!(a["message"], "Waiting for demo-local/npm_global");
    assert_eq!(item_state(&d.store, &second, "i1").0, "pending");
    assert_eq!(d.tool_b.log_lines(), 0);
    // Once it is released, the same batch goes on.
    step(&sv, &first, "c3").await;
    let a = step(&sv, &second, "c4").await;
    assert_eq!(a["item"]["state"], "verified_installed", "{a}");
}

#[tokio::test]
async fn sweep_leaves_desk_batches_alone() {
    // A desk item between steps has no task owner either; it is the desk
    // executor's, and only delegated batches are swept.
    let d = desk("");
    let b = approve(&d.store, vec![steps(&d, "a", 2)], t0(), 24);
    let resources = ["demo-local/npm_global".to_owned()];
    let past = t0() - chrono::Duration::minutes(30);
    d.store
        .claim_with_resources(&b, "i1", "claim-1", past, &resources, t0())
        .unwrap();
    assert!(
        d.store
            .transition(&b, "i1", "claimed", "ready", None, t0())
            .unwrap()
    );
    assert!(d.store.sweep_supervised(t0()).unwrap().is_empty());
    assert_eq!(item_state(&d.store, &b, "i1").0, "ready");
}

/// Review P84-C1: a unit stays responsible for its batch after its answer
/// committed, until its task's completion is handled: a new call is busy
/// meanwhile (a retry still reads its answer), whether the task then ends
/// normally or panics.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn registry_holds_until_completion_is_handled() {
    for panics in [false, true] {
        let d = desk("");
        let b = bound(&d, vec![steps(&d, "a", 2)]);
        let (reached_tx, reached) = std::sync::mpsc::channel::<()>();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        let reached_tx = std::sync::Mutex::new(reached_tx);
        let sv = sup_with(
            &d,
            once_at(Stage::HandedBack, move || {
                reached_tx.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
                if panics {
                    panic!("crash after the handback");
                }
            }),
        );
        let StepStart::Started(rx) = sv.step_next(LAUNCH, &b, "c1").unwrap() else {
            panic!("not started");
        };
        tokio::task::spawn_blocking(move || reached.recv().unwrap())
            .await
            .unwrap();
        // The answer has committed; the task has not finished.
        assert_eq!(
            d.store
                .step_request(&format!("{LAUNCH}/c1"))
                .unwrap()
                .unwrap()
                .0,
            "done"
        );
        assert!(matches!(
            sv.step_next(LAUNCH, &b, "c2").unwrap(),
            StepStart::Busy
        ));
        assert!(matches!(
            sv.step_next(LAUNCH, &b, "c1").unwrap(),
            StepStart::Answered(_)
        ));
        assert_eq!(d.store.step_request(&format!("{LAUNCH}/c2")).unwrap(), None);
        go.send(()).unwrap();
        assert_eq!(rx.await.unwrap().is_err(), panics);
        if panics {
            assert!(matches!(
                sv.step_next(LAUNCH, &b, "c2").unwrap(),
                StepStart::Busy
            ));
            sv.sweep().await.unwrap();
        }
        let a = step(&sv, &b, "c2").await;
        assert_eq!(a["item"]["state"], "verified_installed", "{a}");
        assert_eq!(d.tool.log_lines(), 2);
    }
}

/// Review P84-C2: a blocked batch still refuses a request id another
/// batch used, answered or in flight.
#[tokio::test]
async fn blocked_batch_refuses_another_batchs_request_id() {
    let d = desk("");
    let mut c = steps(&d, "c", 1);
    c.steps[0].resource = Some("demo-local/c".into());
    let mut bi = steps(&d, "b", 1);
    bi.steps[0].resource = Some("demo-local/b".into());
    let first = bound(&d, vec![steps(&d, "a", 1), c]);
    let second = bound(&d, vec![bi]);
    // The second and third units to take an item panic.
    let owned = std::sync::atomic::AtomicUsize::new(0);
    let sv = sup_with(
        &d,
        Arc::new(move |s| {
            if s == Stage::Owned && (2..=3).contains(&(owned.fetch_add(1, Ordering::SeqCst) + 1)) {
                panic!("task panic");
            }
        }),
    );
    step(&sv, &first, "a1").await;
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &second, "b1").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    assert!(sv.blocked(&second));
    // Answered for the other batch.
    assert!(matches!(
        sv.step_next(LAUNCH, &second, "a1").unwrap(),
        StepStart::Refused(AdmitRefusal::Conflict)
    ));
    let StepStart::Started(rx) = sv.step_next(LAUNCH, &first, "a2").unwrap() else {
        panic!("not started");
    };
    assert!(rx.await.unwrap().is_err());
    // In flight for the other batch.
    assert!(matches!(
        sv.step_next(LAUNCH, &second, "a2").unwrap(),
        StepStart::Refused(AdmitRefusal::Conflict)
    ));
    assert!(matches!(
        sv.step_next(LAUNCH, &first, "b1").unwrap(),
        StepStart::Refused(AdmitRefusal::Conflict)
    ));
    // Its own still reads.
    assert!(matches!(
        sv.step_next(LAUNCH, &second, "b1").unwrap(),
        StepStart::InFlight
    ));
}

/// Inserts an open remedy obligation for `record`; returns its id.
fn obligation(d: &Desk, record: &str, resource: &str) -> i64 {
    let raw = rusqlite::Connection::open(d.state.join("desk.db")).unwrap();
    raw.execute(
        "INSERT INTO remedy_obligations(remedy_id, record_id, resource, source_batch,
                                        source_item, added_at)
         VALUES ('remedy-1', ?1, ?2, 'b-source', 'i1', '2026-10-26T10:00:00.000000Z')",
        [record, resource],
    )
    .unwrap();
    raw.last_insert_rowid()
}

fn cleared(d: &Desk, id: i64) -> Option<String> {
    let raw = rusqlite::Connection::open(d.state.join("desk.db")).unwrap();
    raw.query_row(
        "SELECT cleared_by FROM remedy_obligations WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

/// PLAN Task 21: a remedy inherits the resources of the item it remedies,
/// so an earlier uncertain step's quarantine blocks it, whatever command
/// or resource the remedy itself declares, under either executor.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn remedy_still_blocked_by_existing_quarantine() {
    let d = desk("");
    // The source item's step was lost: its resource is quarantined.
    let source = approve(&d.store, vec![steps(&d, "a", 1)], t0(), 24);
    let quarantined = "demo-local/npm_global".to_owned();
    d.store
        .claim_with_resources(
            &source,
            "i1",
            "claim-1",
            t0() + chrono::Duration::minutes(5),
            std::slice::from_ref(&quarantined),
            t0(),
        )
        .unwrap();
    d.store
        .transition(&source, "i1", "claimed", "ready", None, t0())
        .unwrap();
    dispatch_at_t0(&d.store, &source, "i1", "claim-1", &quarantined, "i1.s1").unwrap();
    assert!(
        d.store
            .mark_uncertain(&source, "i1", "outcome unknown", t0())
            .unwrap()
    );
    let id = obligation(&d, "b", &quarantined);
    // The remedy's own step holds another resource and inherits the
    // quarantined one.
    let remedy = || {
        let mut it = steps(&d, "b", 1);
        it.steps[0].resource = Some("demo-local/pm".into());
        it.inherited = vec![ud_core::plan::Obligation {
            id,
            resource: quarantined.clone(),
        }];
        it
    };
    // Supervised: the call answers waiting.
    let b = bound(&d, vec![remedy()]);
    let a = step(&sup(&d), &b, "c1").await;
    assert_eq!(a["result"], "waiting", "{a}");
    assert_eq!(
        a["message"],
        "demo-local/npm_global is quarantined: an earlier installer may still be running"
    );
    stop_panel(&d.store, d.conversation);
    // Run by Update Desk: it waits, and runs nothing.
    let desk_batch = approve(&d.store, vec![remedy()], t0(), 24);
    let fetch = FixtureFetch::new();
    let c = ctx(&d.store, &LocalTransport, &fetch, &*d.clock);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), run_batch(&c, &desk_batch))
            .await
            .is_err()
    );
    assert_eq!(item_state(&d.store, &desk_batch, "i1").0, "pending");
    assert_eq!(d.tool_b.log_lines(), 0);
    assert_eq!(cleared(&d, id), None);
}

/// An item clears only the obligations its snapshot froze, and only when
/// it verifies: one accepted after its approval stays open, and a failed
/// verification clears nothing.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn older_batch_verifying_clears_nothing_newer() {
    let d = desk("");
    let older = obligation(&d, "a", "demo-local/pm");
    let mut it = steps(&d, "a", 1);
    it.inherited = vec![ud_core::plan::Obligation {
        id: older,
        resource: "demo-local/pm".into(),
    }];
    let b = approve(&d.store, vec![it], t0(), 24);
    // A newer remedy's obligation, accepted after the approval.
    let newer = obligation(&d, "a", "demo-local/pm");
    let fetch = FixtureFetch::new();
    let out = run_batch(&ctx(&d.store, &LocalTransport, &fetch, &*d.clock), &b)
        .await
        .unwrap();
    assert_eq!(out.state, "completed");
    assert_eq!(cleared(&d, older), Some(format!("{b}/i1")));
    assert_eq!(cleared(&d, newer), None);
    assert_eq!(d.store.open_obligations("a").unwrap().len(), 1);
    // A failed verification clears nothing.
    let d = desk("exit 0");
    let id = obligation(&d, "a", "demo-local/pm");
    let mut it = steps(&d, "a", 1);
    it.inherited = vec![ud_core::plan::Obligation {
        id,
        resource: "demo-local/pm".into(),
    }];
    let b = approve(&d.store, vec![it], t0(), 24);
    let out = run_batch(&ctx(&d.store, &LocalTransport, &fetch, &*d.clock), &b)
        .await
        .unwrap();
    assert_eq!(out.items[0].1, "verify_mismatch");
    assert_eq!(cleared(&d, id), None);
}

/// Review P85-C2: settling `verified_installed` and clearing the frozen
/// obligations commit together. If the clearing cannot be written, the
/// item is not settled either, and recovery's verification settles and
/// clears it later.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn verified_settlement_and_clearing_commit_together() {
    let d = desk("");
    let id = obligation(&d, "a", "demo-local/pm");
    let mut it = steps(&d, "a", 1);
    it.inherited = vec![ud_core::plan::Obligation {
        id,
        resource: "demo-local/pm".into(),
    }];
    let b = approve(&d.store, vec![it], t0(), 24);
    let raw = rusqlite::Connection::open(d.state.join("desk.db")).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER test_fail BEFORE UPDATE ON remedy_obligations
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    let fetch = FixtureFetch::new();
    let c = ctx(&d.store, &LocalTransport, &fetch, &*d.clock);
    assert!(run_batch(&c, &b).await.is_err());
    assert_eq!(item_state(&d.store, &b, "i1").0, "verifying");
    assert_eq!(cleared(&d, id), None);
    raw.execute_batch("DROP TRIGGER test_fail;").unwrap();
    recover(&c).await.unwrap();
    assert_eq!(item_state(&d.store, &b, "i1").0, "verified_installed");
    assert_eq!(cleared(&d, id), Some(format!("{b}/i1")));
    assert_eq!(d.tool.log_lines(), 1);
}

/// Review P85-C1: a plan's inputs include each rendered record's open
/// obligations, which decide whether it renders from its remedy: if they
/// change before the save, the plan is not saved.
#[tokio::test]
async fn plan_save_refused_when_obligations_changed() {
    let d = desk("");
    let id = obligation(&d, "a", "demo-local/pm");
    let plan = || ud_core::plan::RenderedPlan {
        plan_id: ud_store::new_plan_id().unwrap(),
        catalog_rev: 0,
        scope_rev: 0,
        rendered_at: t0(),
        app_build: "0.1.0".into(),
        items: Vec::new(),
    };
    let inputs = ud_store::PlanInputs {
        catalog_rev: 0,
        scope_rev: 0,
        reads: Vec::new(),
        obligations: vec![("a".into(), vec![id])],
    };
    d.store.save_plan_checked(&plan(), &inputs).unwrap();
    // Cleared between the render's read and its save.
    d.store.clear_obligations(&[id], "b-x", "i1", t0()).unwrap();
    assert!(matches!(
        d.store.save_plan_checked(&plan(), &inputs),
        Err(ud_store::SavePlanError::InputsChanged)
    ));
    // Added meanwhile.
    let newer = obligation(&d, "a", "demo-local/pm");
    let stale = ud_store::PlanInputs {
        obligations: vec![("a".into(), Vec::new())],
        ..inputs
    };
    assert!(matches!(
        d.store.save_plan_checked(&plan(), &stale),
        Err(ud_store::SavePlanError::InputsChanged)
    ));
    let current = ud_store::PlanInputs {
        obligations: vec![("a".into(), vec![newer])],
        ..stale
    };
    d.store.save_plan_checked(&plan(), &current).unwrap();
}
