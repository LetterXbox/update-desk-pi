//! http: documentation lookup's fetcher against a loopback server (DESIGN
//! 7.8; PLAN Task 20b Part 2): no redirect followed, even on the same
//! origin; the body capped; names resolved to public addresses only.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use ud_adapters::docs::PublicResolver;
use ud_adapters::fetch::{DEFAULT_MAX_BYTES, FetchError, HttpFetch, ReqwestFetch};

const ACCEPT: &str = "text/html";

async fn serve(app: Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

fn loopback() -> ReqwestFetch {
    ReqwestFetch::docs_with(PublicResolver {
        allow_private: true,
    })
    .unwrap()
}

#[tokio::test]
async fn docs_redirect_not_followed_even_on_the_same_origin() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new()
        .route(
            "/v1/guide",
            get(|| async {
                (
                    StatusCode::MOVED_PERMANENTLY,
                    [(header::LOCATION, "/v2/guide")],
                )
            }),
        )
        .route(
            "/v2/guide",
            get(move || {
                h.fetch_add(1, Ordering::SeqCst);
                async { ([(header::CONTENT_TYPE, "text/html")], "<p>New</p>") }
            }),
        )
        .route(
            "/big",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html")],
                    "x".repeat(6 * 1024 * 1024),
                )
                    .into_response()
            }),
        );
    let port = serve(app).await;
    let f = loopback();
    // Through the resolver, by name.
    let r = f
        .get(
            &format!("http://localhost:{port}/v1/guide"),
            ACCEPT,
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap();
    assert_eq!(r.status, 301);
    assert_eq!(r.header("location"), Some("/v2/guide"));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "not followed");
    let err = f
        .get(
            &format!("http://localhost:{port}/big"),
            ACCEPT,
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::TooLarge), "{err:?}");
}

/// A name that resolves only to a private address is not reached.
#[tokio::test]
async fn docs_name_with_only_private_addresses_not_reached() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new().route(
        "/",
        get(move || {
            h.fetch_add(1, Ordering::SeqCst);
            async { "x" }
        }),
    );
    let port = serve(app).await;
    let err = ReqwestFetch::for_docs()
        .unwrap()
        .get(
            &format!("http://localhost:{port}/"),
            ACCEPT,
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, FetchError::Connect | FetchError::Other(_)),
        "{err:?}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    // The same name, allowed for the test, is reached.
    assert_eq!(
        loopback()
            .get(
                &format!("http://localhost:{port}/"),
                ACCEPT,
                DEFAULT_MAX_BYTES
            )
            .await
            .unwrap()
            .status,
        200
    );
}
