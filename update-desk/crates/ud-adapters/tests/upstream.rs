//! http: real loopback servers serving synthetic fixtures.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;

use axum::routing::get;
use ud_adapters::fetch::{DEFAULT_MAX_BYTES, FetchError, FixtureFetch, HttpFetch, ReqwestFetch};
use ud_adapters::probes::probe_http_json;
use ud_adapters::upstream::{Endpoints, fetch_upstream};
use ud_core::catalog::UpstreamAdapter;
use ud_core::evidence::ObsState;
use ud_core::version::{Channel, Scheme, eligible};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/upstream")
            .join(name),
    )
    .unwrap()
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn json(body: String) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], body)
}

fn endpoints(base: &str) -> Endpoints {
    Endpoints {
        npm: base.into(),
        pypi: base.into(),
        github: base.into(),
    }
}

#[tokio::test]
async fn npm_dist_tags_define_channels() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let s2 = seen.clone();
    let app = Router::new().route(
        "/{pkg}",
        get(
            move |axum::extract::Path(pkg): axum::extract::Path<String>, h: HeaderMap| {
                s2.lock().unwrap().push(format!(
                    "{pkg} {}",
                    h.get(header::ACCEPT)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                ));
                async move { json(fixture("npm-example-cli.json")) }
            },
        ),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "@example/cli".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::Fetched, "{r:?}");
    // The scoped name is one encoded path segment.
    assert!(
        seen.lock().unwrap()[0].starts_with("@example/cli application/vnd.npm.install-v1+json")
    );
    let latest = eligible(
        Scheme::Semver,
        &Channel::Tag("latest".into()),
        None,
        &r.releases,
    );
    // 3.6.0 exists but is not tagged latest.
    assert_eq!(latest.latest_upstream.as_deref(), Some("3.5.0"));
    let next = eligible(
        Scheme::Semver,
        &Channel::Tag("next".into()),
        None,
        &r.releases,
    );
    assert_eq!(next.latest_upstream.as_deref(), Some("4.0.0-rc.1"));
    let stable = eligible(Scheme::Semver, &Channel::Stable, None, &r.releases);
    assert_eq!(stable.latest_upstream.as_deref(), Some("3.6.0"));
}

#[tokio::test]
async fn npm_missing_package_is_no_source() {
    let app = Router::new().route("/{pkg}", get(|| async { StatusCode::NOT_FOUND }));
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "demo-missing".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::NoSource);
}

#[tokio::test]
async fn pypi_yanked_ignored() {
    let app = Router::new().route(
        "/pypi/example-tool/json",
        get(|| async { json(fixture("pypi-example-tool.json")) }),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::Pypi {
            package: "example-tool".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::Fetched);
    let e = eligible(Scheme::Pep440, &Channel::Stable, None, &r.releases);
    // 2.9.0 is yanked and 3.0.0 has no files; 3.0.0rc1 is a prerelease.
    assert_eq!(e.latest_upstream.as_deref(), Some("2.8.0"));
    let any = eligible(Scheme::Pep440, &Channel::Any, None, &r.releases);
    assert_eq!(any.latest_upstream.as_deref(), Some("3.0.0rc1"));
}

#[tokio::test]
async fn github_releases_skip_drafts_and_strip_v() {
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async { json(fixture("github-example-cli.json")) }),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::GithubReleases {
            repo: "example/cli".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::Fetched);
    let versions: Vec<&str> = r.releases.iter().map(|x| x.version.as_str()).collect();
    assert_eq!(versions, ["4.0.0-rc.1", "3.5.0", "3.4.0"]);
    assert!(r.releases[0].prerelease);
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &r.releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("3.5.0"));
}

#[tokio::test]
async fn github_rate_limit_is_rate_limited() {
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async {
            (
                StatusCode::FORBIDDEN,
                [("x-ratelimit-remaining", "0")],
                "{\"message\":\"API rate limit exceeded\"}",
            )
        }),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::GithubReleases {
            repo: "example/cli".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::RateLimited);
    // A plain 403 without the rate-limit header is a fetch failure.
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async { StatusCode::FORBIDDEN }),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::GithubReleases {
            repo: "example/cli".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("http_403"));
}

#[tokio::test]
async fn http_json_probe_reads_pointer() {
    let app = Router::new().route(
        "/release.json",
        get(|| async { json(fixture("http-json-version.json")) }),
    );
    let base = serve(app).await;
    let fetch = ReqwestFetch::new().unwrap();
    let r = fetch_upstream(
        &UpstreamAdapter::HttpJson {
            url: format!("{base}/release.json"),
            pointer: "/release/version".into(),
        },
        &fetch,
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::Fetched);
    assert_eq!(r.releases.len(), 1);
    assert_eq!(r.releases[0].version, "5.2.0");
    // The installed-axis HTTP probe uses the same pointer reader.
    let p = probe_http_json(&fetch, &format!("{base}/release.json"), "/release/version").await;
    assert_eq!(p.state, ObsState::Verified);
    assert_eq!(p.version.as_deref(), Some("5.2.0"));
    let p = probe_http_json(&fetch, &format!("{base}/release.json"), "/missing").await;
    assert_eq!(p.state, ObsState::Unknown);
}

#[tokio::test]
async fn cross_origin_redirect_not_followed() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    let other = serve(Router::new().route(
        "/{*rest}",
        get(move || {
            h2.fetch_add(1, Ordering::SeqCst);
            async { json("{\"release\":{\"version\":\"9.9.9\"}}".into()) }
        }),
    ))
    .await;
    let target = format!("{other}/release.json");
    let base = serve(Router::new().route(
        "/release.json",
        get(move || {
            let t = target.clone();
            async move { (StatusCode::FOUND, [(header::LOCATION, t)]) }
        }),
    ))
    .await;
    let fetch = ReqwestFetch::new().unwrap();
    let err = fetch
        .get(
            &format!("{base}/release.json"),
            "application/json",
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, FetchError::CrossOriginRedirect { .. }),
        "{err:?}"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn same_origin_redirect_followed() {
    let app = Router::new()
        .route(
            "/old.json",
            get(|| async {
                (
                    StatusCode::MOVED_PERMANENTLY,
                    [(header::LOCATION, "/release.json")],
                )
            }),
        )
        .route(
            "/release.json",
            get(|| async { json(fixture("http-json-version.json")) }),
        );
    let base = serve(app).await;
    let r = ReqwestFetch::new()
        .unwrap()
        .get(
            &format!("{base}/old.json"),
            "application/json",
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap();
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn oversized_body_capped() {
    let app = Router::new().route("/big.json", get(|| async { "x".repeat(6 * 1024 * 1024) }));
    let base = serve(app).await;
    let err = ReqwestFetch::new()
        .unwrap()
        .get(
            &format!("{base}/big.json"),
            "application/json",
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::TooLarge), "{err:?}");
}

#[tokio::test]
async fn slow_body_times_out() {
    let app = Router::new().route(
        "/slow.json",
        get(|| async {
            let stream = futures_util::stream::unfold(0u32, |i| async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                (i < 50).then(|| (Ok::<_, std::io::Error>("x".to_string()), i + 1))
            });
            axum::body::Body::from_stream(stream)
        }),
    );
    let base = serve(app).await;
    let fetch = ReqwestFetch::with_timeout(Duration::from_secs(1)).unwrap();
    let err = fetch
        .get(
            &format!("{base}/slow.json"),
            "application/json",
            DEFAULT_MAX_BYTES,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Timeout), "{err:?}");
}

#[tokio::test]
async fn upstream_fetch_failure_is_classified() {
    let bound_not_listening = tokio::net::TcpSocket::new_v4().unwrap();
    bound_not_listening
        .bind("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let base = format!("http://{}", bound_not_listening.local_addr().unwrap());
    let r = fetch_upstream(
        &UpstreamAdapter::Pypi {
            package: "example-tool".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("connect"));
    drop(bound_not_listening);
}

// --- Minor 3: the cap holds without Content-Length ---

#[tokio::test]
async fn oversized_chunked_body_capped() {
    let app = Router::new().route(
        "/big.json",
        get(|| async {
            let chunk = "x".repeat(64 * 1024);
            let stream = futures_util::stream::iter(
                (0..100).map(move |_| Ok::<_, std::io::Error>(chunk.clone())),
            );
            axum::body::Body::from_stream(stream)
        }),
    );
    let base = serve(app).await;
    let fetch = ReqwestFetch::with_timeout(Duration::from_secs(5)).unwrap();
    let err = fetch
        .get(&format!("{base}/big.json"), "application/json", 1024 * 1024)
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::TooLarge), "{err:?}");
}

// --- Astra M1-A finding 7: GitHub pagination ---

fn gh_page(page: u32, next: Option<String>) -> axum::response::Response {
    let body = match page {
        1 => fixture("github-example-cli.json"),
        _ => format!(
            r#"[{{"tag_name":"v3.{}.0","prerelease":false,"draft":false}}]"#,
            7 + page
        ),
    };
    let mut r = json(body).into_response();
    if let Some(n) = next {
        r.headers_mut().insert(
            header::LINK,
            format!("<{n}>; rel=\"next\", <{n}>; rel=\"last\"")
                .parse()
                .unwrap(),
        );
    }
    r
}

async fn gh_server(pages: u32, next_base: Option<String>) -> String {
    let base_cell = Arc::new(std::sync::OnceLock::<String>::new());
    let b2 = base_cell.clone();
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(
            move |axum::extract::Query(q): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| {
                let base = next_base
                    .clone()
                    .unwrap_or_else(|| b2.get().unwrap().clone());
                async move {
                    let page: u32 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
                    let next = (page < pages).then(|| {
                        format!(
                            "{base}/repos/example/cli/releases?per_page=100&page={}",
                            page + 1
                        )
                    });
                    gh_page(page, next)
                }
            },
        ),
    );
    let base = serve(app).await;
    base_cell.set(base.clone()).unwrap();
    base
}

async fn gh_fetch(base: &str) -> ud_adapters::upstream::UpstreamResult {
    fetch_upstream(
        &UpstreamAdapter::GithubReleases {
            repo: "example/cli".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(base),
    )
    .await
}

#[tokio::test]
async fn github_follows_pagination() {
    let base = gh_server(3, None).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::Fetched, "{r:?}");
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &r.releases);
    // v3.10.0 is only on page 3.
    assert_eq!(e.latest_upstream.as_deref(), Some("3.10.0"));
}

#[tokio::test]
async fn github_too_many_pages_is_incomplete() {
    let base = gh_server(50, None).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("truncated"));
    assert!(r.releases.is_empty());
}

#[tokio::test]
async fn github_cross_origin_next_link_refused() {
    let base = gh_server(2, Some("http://127.0.0.2:9".into())).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("cross_origin_next"));
}

// --- M1-A2 Important 3: Link parsing never silently truncates ---

#[test]
fn link_next_parsing() {
    use ud_adapters::upstream::link_next;
    let ok = |v: &[&str]| link_next(v).unwrap();
    assert_eq!(ok(&[]), None);
    assert_eq!(
        ok(&[r#"<https://a.example/p?page=2>; rel="next""#]).as_deref(),
        Some("https://a.example/p?page=2")
    );
    // Relation lists, spacing, case and unquoted tokens.
    assert_eq!(
        ok(&[r#"<https://a.example/2>; rel="next last""#]).as_deref(),
        Some("https://a.example/2")
    );
    assert_eq!(
        ok(&[r#"<https://a.example/2> ; rel = "next""#]).as_deref(),
        Some("https://a.example/2")
    );
    assert_eq!(
        ok(&[r#"<https://a.example/2>; REL=Next"#]).as_deref(),
        Some("https://a.example/2")
    );
    // A comma inside the URI.
    assert_eq!(
        ok(&[r#"<https://a.example/p?x=1,2&page=2>; rel="next", <https://a.example/p?page=9>; rel="last""#]).as_deref(),
        Some("https://a.example/p?x=1,2&page=2")
    );
    // `next` in a second header value.
    assert_eq!(
        ok(&[
            r#"<https://a.example/9>; rel="last""#,
            r#"<https://a.example/2>; rel="next""#
        ])
        .as_deref(),
        Some("https://a.example/2")
    );
    // Only other relations.
    assert_eq!(
        ok(&[r#"<https://a.example/1>; rel="prev", <https://a.example/9>; rel="last""#]),
        None
    );
    // Malformed or ambiguous values are errors, not "no next page".
    for bad in [
        &[r#"https://a.example/2; rel="next""#][..],
        &[r#"<https://a.example/2; rel="next""#],
        &[r#"<https://a.example/2>; rel="next"#],
        &[r#"<https://a.example/2>; rel="next", <https://a.example/3>; rel="next""#],
        &[
            r#"<https://a.example/2>; rel="next""#,
            r#"<https://a.example/3>; rel="next""#,
        ],
    ] {
        assert!(link_next(bad).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn github_next_in_second_link_header_followed() {
    let base_cell = Arc::new(std::sync::OnceLock::<String>::new());
    let b2 = base_cell.clone();
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(
            move |axum::extract::Query(q): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| {
                let base = b2.get().unwrap().clone();
                async move {
                    let page: u32 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
                    let mut r = gh_page(page, None);
                    if page == 1 {
                        let h = r.headers_mut();
                        h.append(header::LINK, format!("<{base}/repos/example/cli/releases?page=9>; rel=\"last\"").parse().unwrap());
                        h.append(header::LINK, format!("<{base}/repos/example/cli/releases?per_page=100&page=2>; rel=\"next\"").parse().unwrap());
                    }
                    r
                }
            },
        ),
    );
    let base = serve(app).await;
    base_cell.set(base.clone()).unwrap();
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::Fetched);
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &r.releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("3.9.0"));
}

// --- M1-A3: malformed relations are errors, never "no next page" ---

#[test]
fn link_next_rejects_malformed_relations() {
    use ud_adapters::upstream::link_next;
    for bad in [
        r#"<https://a.example/2>; rel=next""#,
        r#"<https://a.example/2>; rel="""#,
        r#"<https://a.example/2>; rel="next,last""#,
        r#"<https://a.example/2>; rel"#,
        r#"<https://a.example/2>; rel=,"#,
        r#"<https://a.example/2>; re"l=next"#,
        r#"<https://a.example/2>; rel="ne@xt""#,
        r#"<https://a.example/2>; rel="  ""#,
    ] {
        assert!(link_next(&[bad]).is_err(), "{bad}");
    }
    // Still valid: unknown registered and extension relations, escapes in
    // other parameters, valueless parameters other than rel.
    let ok = |v: &str| link_next(&[v]).unwrap();
    assert_eq!(ok(r#"<https://a.example/9>; rel="last first""#), None);
    assert_eq!(
        ok(r#"<https://a.example/2>; rel="next"; title="a \"q\" b, c"; crossorigin"#).as_deref(),
        Some("https://a.example/2")
    );
    // Extension (URI) relations are refused outright: fail closed.
    assert!(link_next(&[r#"<https://a.example/2>; rel="https://rels.example/x next""#]).is_err());
}

#[tokio::test]
async fn malformed_relation_fails_fetch_and_status() {
    use ud_core::evidence::{Axis, CheckOrigin, NewObservation, Observation};
    use ud_core::status::{Decision, DisplayStatus, Freshness, derive};
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async {
            let mut r = json(r#"[{"tag_name":"v3.4.1","prerelease":false,"draft":false}]"#.into())
                .into_response();
            r.headers_mut().insert(
                header::LINK,
                r#"<http://127.0.0.1:9/page2>; rel="next,last""#.parse().unwrap(),
            );
            r
        }),
    );
    let base = serve(app).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("pagination_unparsed"));
    // Fed into status derivation, the row cannot claim "No newer in channel".
    let cat = ud_core::catalog::Catalog::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap();
    let mut rec = cat.record("demo-node").unwrap().clone();
    rec.upstream.as_mut().unwrap().adapter = UpstreamAdapter::GithubReleases {
        repo: "example/cli".into(),
    };
    let now = chrono::Utc::now();
    let wrap = |obs: NewObservation| Observation {
        seq: 1,
        check_id: 1,
        origin: CheckOrigin::Owner,
        catalog_rev: 1,
        probe_rev: 1,
        scope_rev: 1,
        started_seq: 1,
        started_at: now,
        obs,
    };
    let mut inst = NewObservation::new("demo-node", Axis::Installed, ObsState::Verified, now);
    inst.parsed_version = Some("3.4.1".into());
    let mut up = NewObservation::new("demo-node", Axis::Upstream, r.state, now);
    up.releases = r.releases.clone();
    up.error_class = r.error_class.clone();
    let row = derive(
        &rec,
        Some(&wrap(inst)),
        Some(&wrap(up)),
        &Decision {
            now,
            in_scope: true,
            fresh: Freshness::product_default(),
        },
    );
    assert!(
        matches!(row.display, DisplayStatus::CantVerify(_)),
        "{:?}",
        row.display
    );
}

// --- M1-A4/M1-A5: extension (URI) relations are refused outright ---

#[test]
fn link_next_refuses_every_extension_relation() {
    use ud_adapters::upstream::link_next;
    for rel in [
        // M1-A4 forms.
        "https://rels.example/%GG",
        r"https://rels.example/\\path",
        "https://rels.example/<next>",
        r#"https://rels.example/\"next"#,
        // M1-A5 forms.
        "https://rels.example/[next]",
        "https://rels.example/a#b#c",
        "https://[broken/path",
        "https://rels.example:port/path",
        "https://user@@rels.example/path",
        "https://",
        // Well-formed extension relations are refused too.
        "https://rels.example/x%20y",
        "urn:example:rel",
        "tag:example.org,2026:rel",
    ] {
        let v = format!(r#"<https://a.example/2>; rel="{rel}""#);
        assert!(link_next(&[&v]).is_err(), "{v}");
    }
    // Registered-style names, known or not, remain fine.
    assert_eq!(
        link_next(&[r#"<https://a.example/9>; rel="last first x.y-z""#]).unwrap(),
        None
    );
}

#[tokio::test]
async fn malformed_extension_relation_fails_fetch() {
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async {
            let mut r = json(r#"[{"tag_name":"v3.4.1","prerelease":false,"draft":false}]"#.into())
                .into_response();
            r.headers_mut().insert(
                header::LINK,
                r#"<http://127.0.0.1:9/page2>; rel="https://rels.example/%GG""#
                    .parse()
                    .unwrap(),
            );
            r
        }),
    );
    let base = serve(app).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("pagination_unparsed"));
}

// --- M1-A6: link targets are validated; undecodable headers fail ---

#[test]
fn link_next_validates_every_target() {
    use ud_adapters::upstream::link_next;
    for v in [
        r#"<https://registry.invalid/page2; rel="next">"#,
        r#"<https://[broken/path>; rel="last""#,
        r#"<https://registry.invalid/%GG>; rel="last""#,
        r#"<https://registry.invalid/%4>; rel="last""#,
        r#"<https://registry.invalid/a b>; rel="last""#,
        r#"<https://registry.invalid/a"b>; rel="last""#,
        r#"<ftp://registry.invalid/2>; rel="next""#,
        r#"</relative/2>; rel="next""#,
        r#"<>; rel="last""#,
        r#"<https://registry.invalid/2>; rel="last", <https://bad host/3>; rel="prev""#,
    ] {
        assert!(link_next(&[v]).is_err(), "{v}");
    }
    assert_eq!(
        link_next(&[r#"<https://api.example/repos/a/b/releases?per_page=100&page=2>; rel="next""#])
            .unwrap()
            .as_deref(),
        Some("https://api.example/repos/a/b/releases?per_page=100&page=2")
    );
}

/// A raw HTTP/1.1 server that answers every request with `response`.
async fn raw_server(response: Vec<u8>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let resp = response.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(&resp).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn undecodable_link_header_fails_fetch() {
    let body = br#"[{"tag_name":"v3.4.1","prerelease":false,"draft":false}]"#;
    let mut resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nLink: <http://127.0.0.1:9/page2>; rel=\"",
        body.len()
    )
    .into_bytes();
    resp.extend_from_slice(b"ne\xffxt\"\r\n\r\n");
    resp.extend_from_slice(body);
    let base = raw_server(resp).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed, "{r:?}");
    assert_eq!(r.error_class.as_deref(), Some("invalid_header"));
    assert!(r.releases.is_empty());
}

#[tokio::test]
async fn malformed_target_fails_fetch() {
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async {
            let mut r = json(r#"[{"tag_name":"v3.4.1","prerelease":false,"draft":false}]"#.into())
                .into_response();
            r.headers_mut().insert(
                header::LINK,
                r#"<https://registry.invalid/page2; rel="next">"#.parse().unwrap(),
            );
            r
        }),
    );
    let base = serve(app).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("pagination_unparsed"));
}

// --- M1-A7: targets follow a component grammar, not a character list ---

#[test]
fn link_targets_follow_component_grammar() {
    use ud_adapters::upstream::link_next;
    for t in [
        "https://registry.invalid/[page2]",
        "https://registry.invalid/page2#frag#extra",
        "https://registry.invalid/?page=[2]",
        "https://registry.invalid/page2#frag",
        "https://user@registry.invalid/2",
        "https://registry.invalid:99999/2",
        "https://registry.invalid:/2",
        "https://[::1/2",
        "https://[zz::1]/2",
        "https://-bad.example/2",
        "https://registry.invalid/a?b#c",
        "https://registry..invalid/2",
    ] {
        let v = format!(r#"<{t}>; rel="last""#);
        assert!(link_next(&[&v]).is_err(), "{t}");
    }
    for t in [
        "https://api.example/repos/a/b/releases?per_page=100&page=2",
        "http://127.0.0.1:8080/x/y?z=1&w=a,b;c",
        "https://[2001:db8::1]:8443/p",
        "https://api.example/a%20b/c:d@e/",
    ] {
        let v = format!(r#"<{t}>; rel="next""#);
        assert_eq!(link_next(&[&v]).unwrap().as_deref(), Some(t), "{t}");
    }
}

#[tokio::test]
async fn bracketed_path_target_fails_fetch() {
    let app = Router::new().route(
        "/repos/example/cli/releases",
        get(|| async {
            let mut r = json(r#"[{"tag_name":"v3.4.1","prerelease":false,"draft":false}]"#.into())
                .into_response();
            r.headers_mut().insert(
                header::LINK,
                r#"<https://registry.invalid/[page2]>; rel="last""#.parse().unwrap(),
            );
            r
        }),
    );
    let base = serve(app).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("pagination_unparsed"));
    assert!(r.releases.is_empty());
}

// --- Owner trial 2026-10-23: npm documents larger than the default cap ---

/// A synthetic abbreviated npm document of at least `mib` MiB with `n`
/// versions, each padded with a bulky `dist` entry the parser must skip.
fn big_npm_doc(mib: usize) -> (String, usize) {
    let pad = "x".repeat(4096);
    let n = mib * 1024 * 1024 / 4096 + 1;
    let versions: Vec<String> = (0..n)
        .map(|i| {
            format!(
                "\"1.0.{i}\":{{\"name\":\"big\",\"version\":\"1.0.{i}\",\"dist\":{{\"tarball\":\"{pad}\"}}}}"
            )
        })
        .collect();
    let doc = format!(
        "{{\"name\":\"big\",\"modified\":\"2026-10-23T00:00:00.000Z\",\"dist-tags\":{{\"latest\":\"1.0.{}\",\"next\":\"1.0.0\"}},\"versions\":{{{}}}}}",
        n - 1,
        versions.join(",")
    );
    (doc, n)
}

#[tokio::test]
async fn npm_documents_over_the_default_cap_are_fetched() {
    let (body, n) = big_npm_doc(9);
    assert!(body.len() > DEFAULT_MAX_BYTES);
    let (b1, b2) = (body.clone(), body.clone());
    let app = Router::new()
        .route(
            "/{pkg}",
            get(move || {
                let b = b1.clone();
                async move { json(b) }
            }),
        )
        .route(
            "/pypi/{pkg}/json",
            get(move || {
                let b = b2.clone();
                async move { json(b) }
            }),
        );
    let base = serve(app).await;
    let fetch = ReqwestFetch::new().unwrap();
    let npm = fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "big".into(),
        },
        &fetch,
        &endpoints(&base),
    )
    .await;
    assert_eq!(npm.state, ObsState::Fetched, "{:?}", npm.error_class);
    assert_eq!(npm.releases.len(), n);
    // The larger limit belongs to npm alone: PyPI refuses the same size.
    let pypi = fetch_upstream(
        &UpstreamAdapter::Pypi {
            package: "big".into(),
        },
        &fetch,
        &endpoints(&base),
    )
    .await;
    assert_eq!(pypi.state, ObsState::FetchFailed);
    assert_eq!(pypi.error_class.as_deref(), Some("too_large"));
}

#[tokio::test]
async fn npm_documents_over_the_npm_cap_are_refused() {
    let (body, _) = big_npm_doc(33);
    let app = Router::new().route(
        "/{pkg}",
        get(move || {
            let b = body.clone();
            async move { json(b) }
        }),
    );
    let base = serve(app).await;
    let r = fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "big".into(),
        },
        &ReqwestFetch::new().unwrap(),
        &endpoints(&base),
    )
    .await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("too_large"));
}

#[tokio::test]
async fn npm_evidence_is_the_parsed_projection() {
    let (body, n) = big_npm_doc(2);
    let adapter = UpstreamAdapter::NpmRegistry {
        package: "big".into(),
    };
    let ep = endpoints("https://npm.test");
    let fetch = FixtureFetch::new().with("https://npm.test/big", 200, &body);
    let r = fetch_upstream(&adapter, &fetch, &ep).await;
    assert_eq!(r.state, ObsState::Fetched);
    assert_eq!(r.releases.len(), n);
    // Stored evidence is the projection, far smaller than the document...
    assert!(r.raw.len() * 20 < body.len(), "{} bytes", r.raw.len());
    let text = String::from_utf8(r.raw.clone()).unwrap();
    assert!(
        text.contains("\"modified\":\"2026-10-23T00:00:00.000Z\""),
        "{text:.200}"
    );
    assert!(!text.contains("tarball"));
    // ...and parsing it again yields the same releases and the same bytes.
    let again = FixtureFetch::new().with("https://npm.test/big", 200, &text);
    let r2 = fetch_upstream(&adapter, &again, &ep).await;
    assert_eq!(r2.releases, r.releases);
    assert_eq!(r2.raw, r.raw);
}

#[tokio::test]
async fn npm_unparsable_document_keeps_the_raw_body() {
    let fetch = FixtureFetch::new().with("https://npm.test/big", 200, "{\"versions\": 7}");
    let r = fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "big".into(),
        },
        &fetch,
        &endpoints("https://npm.test"),
    )
    .await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("parse"));
    assert_eq!(r.raw, b"{\"versions\": 7}");
}

// --- Owner trial 2026-10-25: GitHub evidence is the parsed projection ---

const GH_URL: &str = "https://gh.test/repos/example/cli/releases?per_page=100";

fn gh_adapter() -> UpstreamAdapter {
    UpstreamAdapter::GithubReleases {
        repo: "example/cli".into(),
    }
}

#[tokio::test]
async fn github_evidence_is_one_projection_across_pages() {
    let base = gh_server(3, None).await;
    let r = gh_fetch(&base).await;
    assert_eq!(r.state, ObsState::Fetched, "{r:?}");
    let doc: serde_json::Value = serde_json::from_slice(&r.raw).unwrap();
    assert_eq!(doc.as_array().map(Vec::len), Some(6), "{doc}");
    // Parsing the projection as one page gives the same releases and bytes.
    let text = String::from_utf8(r.raw.clone()).unwrap();
    let again = FixtureFetch::new().with(GH_URL, 200, &text);
    let r2 = fetch_upstream(&gh_adapter(), &again, &endpoints("https://gh.test")).await;
    assert_eq!(r2.state, ObsState::Fetched);
    assert_eq!(r2.releases, r.releases);
    assert_eq!(r2.raw, r.raw);
}

#[tokio::test]
async fn github_projection_drops_release_text() {
    let notes = "Long release notes. ".repeat(5000);
    let page = format!(
        r#"[{{"tag_name":"v2.0.0","draft":false,"prerelease":false,"published_at":"2026-10-20T00:00:00Z","html_url":"https://github.com/example/cli/releases/tag/v2.0.0","body":"{notes}","assets":[{{"name":"cli.tar.gz","size":1}}]}}]"#
    );
    let fetch = FixtureFetch::new().with(GH_URL, 200, &page);
    let r = fetch_upstream(&gh_adapter(), &fetch, &endpoints("https://gh.test")).await;
    assert_eq!(r.state, ObsState::Fetched);
    assert_eq!(r.releases.len(), 1);
    let text = String::from_utf8(r.raw.clone()).unwrap();
    assert!(!text.contains("Long release notes"), "{text:.200}");
    assert!(!text.contains("cli.tar.gz"));
    assert!(text.contains("\"html_url\":\"https://github.com/example/cli/releases/tag/v2.0.0\""));
    assert!(text.contains("\"published_at\":\"2026-10-20T00:00:00Z\""));
    assert!(r.raw.len() * 50 < page.len(), "{} bytes", r.raw.len());
}

#[tokio::test]
async fn github_non_object_release_fails_closed() {
    let fetch = FixtureFetch::new().with(GH_URL, 200, r#"[1, {"tag_name":"v1.0.0"}]"#);
    let r = fetch_upstream(&gh_adapter(), &fetch, &endpoints("https://gh.test")).await;
    assert_eq!(r.state, ObsState::FetchFailed);
    assert_eq!(r.error_class.as_deref(), Some("parse"));
    assert!(r.releases.is_empty());
}

// --- Astra P1-C1: documents and release entries must be JSON objects ---

const NPM_URL: &str = "https://npm.test/demo";

async fn npm_body(body: &str) -> ud_adapters::upstream::UpstreamResult {
    let fetch = FixtureFetch::new().with(NPM_URL, 200, body);
    fetch_upstream(
        &UpstreamAdapter::NpmRegistry {
            package: "demo".into(),
        },
        &fetch,
        &endpoints("https://npm.test"),
    )
    .await
}

async fn gh_body(body: &str) -> ud_adapters::upstream::UpstreamResult {
    let fetch = FixtureFetch::new().with(GH_URL, 200, body);
    fetch_upstream(&gh_adapter(), &fetch, &endpoints("https://gh.test")).await
}

fn assert_parse_failure(r: &ud_adapters::upstream::UpstreamResult, body: &str) {
    assert_eq!(r.state, ObsState::FetchFailed, "{body}");
    assert_eq!(r.error_class.as_deref(), Some("parse"), "{body}");
    assert!(r.releases.is_empty(), "{body}");
    assert_eq!(r.raw, body.as_bytes(), "the original body is kept");
}

#[tokio::test]
async fn npm_document_must_be_an_object() {
    for body in [
        r#"["demo", null, {"latest":"9.9.9"}, {"9.9.9":{}}]"#,
        "7",
        r#""demo""#,
        "true",
        "null",
    ] {
        assert_parse_failure(&npm_body(body).await, body);
    }
}

#[tokio::test]
async fn github_release_entries_must_be_objects() {
    for body in [
        r#"[["v9.9.9", false, false, null, null]]"#,
        r#"[{"tag_name":"v1.0.0"}, ["v9.9.9", false, false, null, null]]"#,
        r#"[{"tag_name":"v1.0.0"}, 7]"#,
        r#"[{"tag_name":"v1.0.0"}, "v9.9.9"]"#,
        r#"[{"tag_name":"v1.0.0"}, true]"#,
        r#"[{"tag_name":"v1.0.0"}, null]"#,
        r#"{"tag_name":"v1.0.0"}"#,
    ] {
        assert_parse_failure(&gh_body(body).await, body);
    }
}

// --- Astra P1-C2: the fixture applies the requested cap exactly ---

#[tokio::test]
async fn fixture_fetch_cap_boundary() {
    let body = "x".repeat(1000);
    let fetch = FixtureFetch::new().with("https://cap.test/a", 200, &body);
    let at = fetch
        .get("https://cap.test/a", "application/json", 1000)
        .await;
    assert_eq!(at.unwrap().body.len(), 1000);
    let over = fetch
        .get("https://cap.test/a", "application/json", 999)
        .await;
    assert!(matches!(over, Err(FetchError::TooLarge)), "{over:?}");
}

/// A published release's text becomes its notes, whole; drafts and empty
/// texts do not, and only the newest releases' notes are kept (PLAN Task
/// 20).
#[tokio::test]
async fn github_release_text_becomes_notes() {
    let long = "é".repeat(40_000);
    let page = serde_json::json!([
        { "tag_name": "v3.0.0", "draft": false, "html_url": "https://github.com/example/cli/releases/tag/v3.0.0", "body": "Fixes **things**." },
        { "tag_name": "v2.9.0", "draft": true, "body": "draft text" },
        { "tag_name": "v2.8.0", "draft": false, "body": "  " },
        { "tag_name": "v2.7.0", "draft": false, "body": long },
    ])
    .to_string();
    let fetch = FixtureFetch::new().with(GH_URL, 200, &page);
    let r = fetch_upstream(&gh_adapter(), &fetch, &endpoints("https://gh.test")).await;
    assert_eq!(r.state, ObsState::Fetched);
    let versions: Vec<&str> = r.notes.iter().map(|n| n.version.as_str()).collect();
    assert_eq!(versions, ["3.0.0", "2.7.0"]);
    assert_eq!(r.notes[0].body, "Fixes **things**.");
    assert_eq!(
        r.notes[0].url.as_deref(),
        Some("https://github.com/example/cli/releases/tag/v3.0.0")
    );
    assert_eq!(r.notes[1].url, None);
    // Whole: it is cut only after redaction (review P61-C1).
    assert_eq!(r.notes[1].body, long);
    // The evidence keeps no text.
    assert!(!String::from_utf8(r.raw).unwrap().contains("Fixes"));

    let many: Vec<_> = (0..40)
        .rev()
        .map(|i| serde_json::json!({ "tag_name": format!("v1.{i}.0"), "draft": false, "body": format!("notes {i}") }))
        .collect();
    let fetch = FixtureFetch::new().with(GH_URL, 200, &serde_json::Value::from(many).to_string());
    let r = fetch_upstream(&gh_adapter(), &fetch, &endpoints("https://gh.test")).await;
    assert_eq!(r.releases.len(), 40);
    assert_eq!(r.notes.len(), 30);
    assert_eq!(r.notes[0].version, "1.39.0", "newest first");
}

/// Review P274-C1: an admitted fetch asks its admission before each
/// request it sends, every same-origin redirect hop included, and sends
/// nothing after a refusal. Here `/a` redirects to `/b`, `/b` to `/c`,
/// which answers; refused before request `n`, only the first `n` endpoints
/// are reached. Admitting all, and the ordinary fetch, follow both hops.
#[tokio::test]
async fn p274_c1_each_redirect_hop_of_an_admitted_fetch_is_admitted() {
    let hits: Arc<[AtomicUsize; 3]> = Arc::new(Default::default());
    let at = |i: usize| {
        let hits = hits.clone();
        move || {
            hits[i].fetch_add(1, Ordering::SeqCst);
            async move {
                match i {
                    0 => (StatusCode::FOUND, [(header::LOCATION, "/b")]).into_response(),
                    1 => {
                        (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, "/c")]).into_response()
                    }
                    _ => json("{\"version\":\"1.3.0\"}".into()).into_response(),
                }
            }
        }
    };
    let base = serve(
        Router::new()
            .route("/a", get(at(0)))
            .route("/b", get(at(1)))
            .route("/c", get(at(2))),
    )
    .await;
    let counts = || -> Vec<usize> { hits.iter().map(|h| h.swap(0, Ordering::SeqCst)).collect() };
    let fetch = ReqwestFetch::new().unwrap();
    let url = format!("{base}/a");
    let r = fetch
        .get(&url, "application/json", DEFAULT_MAX_BYTES)
        .await
        .unwrap();
    assert_eq!((r.status, counts()), (200, vec![1, 1, 1]));
    for first in 0..=3 {
        let asked = AtomicUsize::new(0);
        let admit = || asked.fetch_add(1, Ordering::SeqCst) < first;
        let r = fetch
            .get_admitted(&url, "application/json", DEFAULT_MAX_BYTES, &admit)
            .await;
        let mut want = vec![0; 3];
        want[..first.min(3)].fill(1);
        assert_eq!(counts(), want, "admitting {first}");
        assert_eq!(
            asked.load(Ordering::SeqCst),
            (first + 1).min(3),
            "admitting {first}"
        );
        match first {
            3 => assert_eq!(r.unwrap().status, 200),
            _ => assert!(
                matches!(&r, Err(FetchError::Other(m)) if m == ud_adapters::admission::NOT_ADMITTED),
                "{r:?}"
            ),
        }
    }
}

// --- Review P275: the admitted fetch follows redirects as reqwest does ---

/// A start URL from the server's base.
type StartUrl = dyn Fn(&str) -> String;

/// What a [`redirect_server`] request carried.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    path: String,
    authorization: Option<String>,
    referer: Option<String>,
}

/// A loopback HTTP/1.1 server whose answers exercise redirect handling,
/// written raw so a `Location` can be any bytes. Every request is
/// recorded. `/utf8` redirects to `/café/v` as UTF-8 bytes; `/empty`
/// redirects to an empty reference once, then answers; `/userinfo`
/// redirects to the same origin with user information; `/abs` to
/// `/target` by an absolute URL of the same origin; `/cross` to another
/// host name for the same server; `/hop/<n>` through `n` redirects;
/// `/h/5/<kind>` through five, then a sixth to `ftp:` (`ftp`), to another
/// host name (`cross`) or with no `Location` (`none`);
/// `/ftp` to an `ftp:` URL; `/nolocation` is a 302 with none. The
/// targets answer `{"version":"1.0.0"}`.
async fn redirect_server() -> (String, Arc<std::sync::Mutex<Vec<Asked>>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let log: Arc<std::sync::Mutex<Vec<Asked>>> = Arc::default();
    let seen = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = listener.accept().await else {
                return;
            };
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&req).into_owned();
            let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
            let header = |name: &str| {
                text.lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.trim().to_owned())
            };
            let before = {
                let mut l = seen.lock().unwrap();
                let n = l.iter().filter(|a| a.path == path).count();
                l.push(Asked {
                    path: path.clone(),
                    authorization: header("authorization"),
                    referer: header("referer"),
                });
                n
            };
            let to = |location: &[u8]| {
                let mut r = b"HTTP/1.1 302 Found\r\nLocation: ".to_vec();
                r.extend_from_slice(location);
                r.extend_from_slice(b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                r
            };
            let answer = match path.as_str() {
                "/utf8" => to("/café/v".as_bytes()),
                "/empty" if before == 0 => to(b""),
                "/userinfo" => to(format!("http://user:pw@127.0.0.1:{port}/target").as_bytes()),
                "/abs" => to(format!("http://127.0.0.1:{port}/target").as_bytes()),
                "/cross" => to(format!("http://localhost:{port}/target").as_bytes()),
                "/ftp" => to(b"ftp://127.0.0.1/x"),
                "/nolocation" => {
                    b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                }
                // Five redirects, then a sixth that breaks a second rule
                // (review P276-C1): to `ftp:`, to another host name, or
                // with no `Location`.
                p if p.starts_with("/h/") => {
                    let (n, kind) = p[3..].split_once('/').unwrap();
                    let n: u32 = n.parse().unwrap();
                    match (n, kind) {
                        (0, "ftp") => to(b"ftp://example.test/version"),
                        (0, "cross") => to(format!("http://localhost:{port}/target").as_bytes()),
                        (0, _) => {
                            b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                .to_vec()
                        }
                        _ => to(format!("/h/{}/{kind}", n - 1).as_bytes()),
                    }
                }
                p if p.starts_with("/hop/") && p != "/hop/0" => {
                    let n: u32 = p[5..].parse().unwrap();
                    to(format!("/hop/{}", n - 1).as_bytes())
                }
                _ => {
                    let body = "{\"version\":\"1.0.0\"}";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .into_bytes()
                }
            };
            let _ = c.write_all(&answer).await;
            let _ = c.shutdown().await;
        }
    });
    (base, log)
}

/// One fetch of `url_of(base)` on a fresh [`redirect_server`], ordinary
/// or admitted (every request admitted): its result (as text) and what
/// the server was asked, with the server's port written as `PORT`.
async fn redirected(url_of: impl Fn(&str) -> String, admitted: bool) -> (String, Vec<Asked>) {
    let (base, log) = redirect_server().await;
    let fetch = ReqwestFetch::new().unwrap();
    let url = url_of(&base);
    let r = if admitted {
        fetch
            .get_admitted(&url, "application/json", DEFAULT_MAX_BYTES, &|| true)
            .await
    } else {
        fetch.get(&url, "application/json", DEFAULT_MAX_BYTES).await
    };
    let port = base.rsplit(':').next().unwrap().to_owned();
    let text = match r {
        Ok(r) => format!("{} {}", r.status, String::from_utf8_lossy(&r.body)),
        Err(e) => format!("{e:?}"),
    }
    .replace(&port, "PORT");
    let asked = log
        .lock()
        .unwrap()
        .iter()
        .map(|a| Asked {
            path: a.path.clone(),
            authorization: a.authorization.clone(),
            referer: a.referer.as_ref().map(|r| r.replace(&port, "PORT")),
        })
        .collect();
    (text, asked)
}

/// Review P275-C1 and C2: on each redirect case, the admitted fetch gives
/// the same result as the ordinary one (reqwest's own redirect handling),
/// and the server is asked the same requests with the same
/// `Authorization` and `Referer`. Then the cases the review named, on
/// both: a UTF-8 `Location` is followed (percent-encoded); an empty one
/// is the same URL again; a target's user information adds no
/// `Authorization`; an authenticated fetch keeps its `Authorization`
/// across an absolute same-origin redirect; another origin is refused,
/// and its target is never asked.
#[tokio::test]
async fn p275_the_admitted_fetch_follows_redirects_as_the_ordinary_one() {
    let starts: Vec<Box<StartUrl>> = vec![
        Box::new(|b| format!("{b}/utf8")),
        Box::new(|b| format!("{b}/empty")),
        Box::new(|b| format!("{b}/userinfo")),
        Box::new(|b| b.replace("http://", "http://alice:secret@") + "/abs"),
        Box::new(|b| format!("{b}/cross")),
        Box::new(|b| format!("{b}/hop/5")),
        Box::new(|b| format!("{b}/hop/6")),
        Box::new(|b| format!("{b}/ftp")),
        Box::new(|b| format!("{b}/nolocation")),
        Box::new(|b| format!("{b}/h/5/ftp")),
        Box::new(|b| format!("{b}/h/5/cross")),
        Box::new(|b| format!("{b}/h/5/none")),
    ];
    let mut ordinary = Vec::new();
    for start in &starts {
        let o = redirected(start, false).await;
        let a = redirected(start, true).await;
        assert_eq!(a, o, "{:?}", start("BASE"));
        ordinary.push(o);
    }
    let ok = "200 {\"version\":\"1.0.0\"}";
    let paths = |asked: &[Asked]| -> Vec<String> { asked.iter().map(|a| a.path.clone()).collect() };
    assert_eq!(ordinary[0].0, ok);
    assert_eq!(paths(&ordinary[0].1), ["/utf8", "/caf%C3%A9/v"]);
    assert_eq!(ordinary[1].0, ok);
    assert_eq!(paths(&ordinary[1].1), ["/empty", "/empty"]);
    let basic = format!("Basic {}", base64_of("alice:secret"));
    assert_eq!(ordinary[3].0, ok);
    assert_eq!(
        ordinary[3]
            .1
            .iter()
            .map(|a| a.authorization.clone())
            .collect::<Vec<_>>(),
        [Some(basic.clone()), Some(basic)],
        "the first request's authentication is kept"
    );
    assert!(
        ordinary[4].0.starts_with("CrossOriginRedirect"),
        "{}",
        ordinary[4].0
    );
    assert_eq!(paths(&ordinary[4].1), ["/cross"]);
    assert_eq!(ordinary[5].0, ok);
    assert_eq!(ordinary[6].0, "TooManyRedirects");
    // Review P276-C1: a sixth redirect is refused by the count first,
    // whether its target is of another scheme or another origin; one with
    // no `Location` is not a redirect to count, and is the answer.
    assert_eq!(ordinary[9].0, "TooManyRedirects");
    assert_eq!(ordinary[10].0, "TooManyRedirects");
    assert!(
        ordinary[11].0.starts_with("CrossOriginRedirect"),
        "{}",
        ordinary[11].0
    );
    // A target's user information: whatever reqwest does with it, it
    // derives no `Authorization`.
    assert!(
        ordinary[2].1.iter().all(|a| a.authorization.is_none()),
        "{:?}",
        ordinary[2]
    );
}

/// Base64 (standard, padded) of `s`, for a `Basic` credential.
fn base64_of(s: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
