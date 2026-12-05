//! The update mode's tool router (PLAN Task 28 Part C; DESIGN 14.4 item
//! 3): exactly its three tools and the handshake, the launch's token, and
//! calls passed to the driver only while a step is open, tagged with it.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;
use ud_assistant::update_tools::{
    BUSY, NO_STEP, STEP_ENDED, UPDATE_CALL_QUEUE, UPDATE_TOOLS, UpdateRequest, UpdateToolState,
    discard_queued, update_link, update_router, update_routes,
};
use ud_core::redact::{Redactor, SecretMatcher};

/// A saved secret of the tests (synthetic).
const SECRET: &str = "Zt4pQ8wN2xL6vR0yK3mH7bC5dF9gJ1sA";

async fn post(
    router: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    post_raw(router, path, token, body.to_string()).await
}

/// [`post`] with the body's text as given, so an escape in it reaches the
/// router as written.
async fn post_raw(
    router: &axum::Router,
    path: &str,
    token: Option<&str>,
    body: String,
) -> (StatusCode, Value) {
    let mut req = Request::post(path).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let resp = router
        .clone()
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

struct Ready {
    router: axum::Router,
    token: String,
    state: UpdateToolState,
    link: ud_assistant::update_tools::UpdateLink,
    calls: tokio::sync::mpsc::Receiver<ud_assistant::update_tools::UpdateCall>,
}

async fn ready(handshake: bool) -> Ready {
    let redactor = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
    redactor.add(SecretMatcher::new(SECRET));
    let (link, calls) = update_link();
    let (state, token, _hs) = UpdateToolState::new(link.clone(), redactor).unwrap();
    let router = update_router(state.clone());
    let token = token.as_str().to_owned();
    if handshake {
        let (s, _) = post(
            &router,
            "/handshake",
            Some(&token),
            json!({ "active_tools": UPDATE_TOOLS }),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
    }
    Ready {
        router,
        token,
        state,
        link,
        calls,
    }
}

fn host_run(item: &str, command: &str) -> Value {
    json!({ "tool": "ud_host_run", "request_id": "call-1",
            "args": { "item": item, "command": command } })
}

#[tokio::test]
async fn update_router_route_set_exact() {
    assert_eq!(
        update_routes(),
        [
            "/handshake",
            "/tools/ud_host_run",
            "/tools/ud_item_report",
            "/tools/ud_root"
        ]
    );
    let r = ready(true).await;
    // The assistant's tools, approvals and settings are not here.
    for path in [
        "/tools/ud_inventory_list",
        "/tools/ud_step_next",
        "/tools/ud_record_suggest",
        "/tools/ud_host_explore",
        "/tools/ud_request_approval",
        "/api/batches/b/approve",
        "/api/settings/assistant",
        "/api/hosts",
        "/",
    ] {
        let (s, _) = post(&r.router, path, Some(&r.token), json!({})).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn token_handshake_and_an_open_step_are_required() {
    let mut r = ready(false).await;
    let path = "/tools/ud_host_run";
    let (s, _) = post(&r.router, path, None, host_run("i1", "true")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = post(
        &r.router,
        path,
        Some("0".repeat(64).as_str()),
        host_run("i1", "true"),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = post(&r.router, path, Some(&r.token), host_run("i1", "true")).await;
    assert_eq!(s, StatusCode::CONFLICT, "no handshake yet");
    let (s, _) = post(
        &r.router,
        "/handshake",
        Some(&r.token),
        json!({ "active_tools": UPDATE_TOOLS }),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    // Between steps: refused, nothing passed on.
    let (s, b) = post(&r.router, path, Some(&r.token), host_run("i1", "true")).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::CONFLICT, Some(NO_STEP))
    );
    assert!(r.calls.try_recv().is_err());
    // Retired: the token stops working.
    r.state.retire();
    let (s, _) = post(&r.router, path, Some(&r.token), host_run("i1", "true")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn calls_reach_the_driver_tagged_with_their_step() {
    let mut r = ready(true).await;
    r.link.gate.open(7);
    let router = r.router.clone();
    let token = r.token.clone();
    let pending = tokio::spawn(async move {
        post(
            &router,
            "/tools/ud_root",
            Some(&token),
            json!({ "tool": "ud_root", "request_id": "call-9", "args": {
                "item": "i1", "verb": "apt-plan", "args": ["demo-agent"] } }),
        )
        .await
    });
    let c = r.calls.recv().await.unwrap();
    assert_eq!(c.step, 7);
    assert_eq!(c.request_id, "call-9");
    assert_eq!(
        c.request,
        UpdateRequest::Root {
            item: "i1".into(),
            verb: "apt-plan".into(),
            args: vec!["demo-agent".into()],
            effects: None,
        }
    );
    // The answer is redacted before it goes back.
    c.reply
        .send(json!({ "status": "finished", "output": format!("x {SECRET} y") }))
        .unwrap();
    let (s, b) = pending.await.unwrap();
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["status"], "finished");
    assert!(!b.to_string().contains(SECRET));

    // A call the driver drops (its step ended) is answered, not left
    // hanging.
    let router = r.router.clone();
    let token = r.token.clone();
    let pending = tokio::spawn(async move {
        post(
            &router,
            "/tools/ud_host_run",
            Some(&token),
            host_run("i1", "true"),
        )
        .await
    });
    drop(r.calls.recv().await.unwrap());
    let (s, b) = pending.await.unwrap();
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::CONFLICT, Some(STEP_ENDED))
    );
}

#[tokio::test]
async fn saved_keys_bad_arguments_and_a_full_queue_are_refused() {
    let mut r = ready(true).await;
    r.link.gate.open(1);
    let path = "/tools/ud_host_run";
    // A saved key in an argument, plain or escaped, never reaches the
    // ledger. The body is sent as written, so the escape reaches the
    // router.
    for cmd in [
        format!("echo {SECRET}"),
        format!("echo {}", SECRET.replace('Z', "\\u005a")),
    ] {
        let body = format!(
            r#"{{"tool":"ud_host_run","request_id":"c","args":{{"item":"i1","command":"{cmd}"}}}}"#
        );
        let (s, b) = post_raw(&r.router, path, Some(&r.token), body).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{b}");
    }
    for bad in [
        json!({ "tool": "ud_host_run", "request_id": "c", "args": { "item": "i1" } }),
        json!({ "tool": "ud_root", "request_id": "c", "args": { "item": "i1", "command": "x" } }),
        json!({ "tool": "ud_host_run", "request_id": "", "args": { "item": "i1", "command": "x" } }),
        json!({ "tool": "ud_host_run", "request_id": "c", "args": { "item": "i1", "command": "x", "as": "root" } }),
    ] {
        let (s, _) = post(&r.router, path, Some(&r.token), bad).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(r.calls.try_recv().is_err());
    // The queue holds UPDATE_CALL_QUEUE; one more is refused as busy.
    let mut waiting = Vec::new();
    for _ in 0..UPDATE_CALL_QUEUE {
        let router = r.router.clone();
        let token = r.token.clone();
        waiting.push(tokio::spawn(async move {
            post(
                &router,
                "/tools/ud_host_run",
                Some(&token),
                host_run("i1", "true"),
            )
            .await
        }));
    }
    while r.link.calls.capacity() > 0 {
        tokio::task::yield_now().await;
    }
    let (s, b) = post(&r.router, path, Some(&r.token), host_run("i1", "true")).await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some(BUSY))
    );
    drop(r.calls);
    for w in waiting {
        let (s, _) = w.await.unwrap();
        assert_eq!(s, StatusCode::CONFLICT);
    }
}

/// Review P215-C1: a saved key in Pi's tool-call id, plain or JSON-escaped,
/// is refused like one in the arguments, before the call reaches the
/// driver (and so the ledger and the step's record), however harmless the
/// arguments.
#[tokio::test]
async fn a_saved_key_in_the_tool_call_id_is_refused() {
    let mut r = ready(true).await;
    r.link.gate.open(1);
    let escaped = SECRET.replace('Z', "\\u005a");
    assert!(escaped.contains("\\u005a") && !escaped.contains(SECRET));
    for (path, tool, args) in [
        (
            "/tools/ud_host_run",
            "ud_host_run",
            r#"{"item":"i1","command":"true"}"#,
        ),
        (
            "/tools/ud_root",
            "ud_root",
            r#"{"item":"i1","verb":"apt-plan","args":["demo-agent"]}"#,
        ),
        (
            "/tools/ud_item_report",
            "ud_item_report",
            r#"{"item":"i1","outcome":"updated","summary":"done"}"#,
        ),
    ] {
        for id in [
            SECRET.to_owned(),
            format!("call-{SECRET}-1"),
            format!("call-{escaped}"),
        ] {
            let body = format!(r#"{{"tool":"{tool}","request_id":"{id}","args":{args}}}"#);
            let (s, b) = post_raw(&r.router, path, Some(&r.token), body).await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{path} {id}: {b}");
            assert!(!b.to_string().contains(SECRET), "{b}");
        }
    }
    assert!(r.calls.try_recv().is_err(), "nothing reached the driver");
    // The same calls with an ordinary id do.
    let router = r.router.clone();
    let token = r.token.clone();
    let pending = tokio::spawn(async move {
        post(
            &router,
            "/tools/ud_host_run",
            Some(&token),
            host_run("i1", "true"),
        )
        .await
    });
    let c = r.calls.recv().await.unwrap();
    assert_eq!(c.request_id, "call-1");
    c.reply.send(json!({ "status": "finished" })).unwrap();
    assert_eq!(pending.await.unwrap().0, StatusCode::OK);
}

/// Review P215-C3: closing a step answers the calls still queued in it at
/// once, with the driver's receiver kept and nothing received from it;
/// what they left in the queue is then discarded without being run, and
/// the queue takes calls again.
#[tokio::test]
async fn closing_a_step_answers_its_queued_calls() {
    let mut r = ready(true).await;
    r.link.gate.open(5);
    let mut waiting = Vec::new();
    for _ in 0..UPDATE_CALL_QUEUE {
        let router = r.router.clone();
        let token = r.token.clone();
        waiting.push(tokio::spawn(async move {
            post(
                &router,
                "/tools/ud_host_run",
                Some(&token),
                host_run("i1", "true"),
            )
            .await
        }));
    }
    while r.link.calls.capacity() > 0 {
        tokio::task::yield_now().await;
    }
    r.link.gate.close(5);
    for w in waiting {
        let (s, b) = tokio::time::timeout(std::time::Duration::from_secs(10), w)
            .await
            .expect("answered when the step closed, not left waiting")
            .unwrap();
        assert_eq!(
            (s, b["error"].as_str()),
            (StatusCode::CONFLICT, Some(STEP_ENDED))
        );
    }
    // The receiver was kept throughout; the ended step's calls are still
    // queued until the driver discards them before its next step.
    assert_eq!(r.link.calls.capacity(), 0);
    assert_eq!(discard_queued(&mut r.calls), UPDATE_CALL_QUEUE);
    assert!(r.calls.try_recv().is_err());
    assert_eq!(r.link.calls.capacity(), UPDATE_CALL_QUEUE);
    // The next step takes calls again, tagged with it.
    r.link.gate.open(6);
    let router = r.router.clone();
    let token = r.token.clone();
    let pending = tokio::spawn(async move {
        post(
            &router,
            "/tools/ud_host_run",
            Some(&token),
            host_run("i1", "true"),
        )
        .await
    });
    let c = r.calls.recv().await.unwrap();
    assert_eq!(c.step, 6);
    c.reply.send(json!({ "status": "finished" })).unwrap();
    assert_eq!(pending.await.unwrap().0, StatusCode::OK);
}
