//! The card checker's HTTPS client (DESIGN 14.2 step 3; PLAN Task 25), as
//! `http` tests: a loopback TLS server with a test certificate authority,
//! reached through a test connector that maps public test names to public
//! addresses and those addresses to the server. The address filter is the
//! application's, so it sees the public address.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use tokio::net::TcpStream;
use ud_adapters::checker::{CheckTarget, CheckerDeps, upstream_read};
use ud_adapters::checker_fetch::{CheckerHttp, Connector, HTTP_JSON_MAX_BYTES};
use ud_adapters::fetch::{FetchError, FixtureFetch};
use ud_adapters::transport::{FakeTransport, FixedEnv};
use ud_adapters::upstream::Endpoints;
use ud_core::checker::UpstreamOutcome;
use ud_core::hosts::{HostSpec, Transport as HostTransport};

const CA: &[u8] = include_bytes!("fixtures/checker-tls/ca.der");
const LEAF: &[u8] = include_bytes!("fixtures/checker-tls/leaf.der");
const LEAF_KEY: &[u8] = include_bytes!("fixtures/checker-tls/leaf.key.der");

/// A public address the filter accepts; never contacted, the connector
/// maps it to the loopback server.
const PUBLIC: &str = "93.184.216.34";

#[derive(Debug, Clone)]
struct Seen {
    host: String,
    path: String,
    authorization: Option<String>,
}

type Body = BoxBody<Bytes, Infallible>;

fn full(status: u16, headers: &[(&str, &str)], body: Vec<u8>) -> hyper::Response<Body> {
    let mut b = hyper::Response::builder().status(status);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Full::new(Bytes::from(body)).boxed()).unwrap()
}

/// A body sent in chunks with no length, so only the client's own count
/// can stop it.
fn chunked(total: usize) -> hyper::Response<Body> {
    let chunks: Vec<Result<Frame<Bytes>, Infallible>> = (0..total.div_ceil(64 * 1024))
        .map(|i| {
            let n = (total - i * 64 * 1024).min(64 * 1024);
            Ok(Frame::data(Bytes::from(vec![b' '; n])))
        })
        .collect();
    hyper::Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(StreamBody::new(futures_util::stream::iter(chunks)).boxed())
        .unwrap()
}

type Handler = Arc<dyn Fn(&Seen) -> hyper::Response<Body> + Send + Sync>;

struct Server {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
}

async fn server(handler: Handler) -> Server {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(LEAF.to_vec())],
            rustls::pki_types::PrivateKeyDer::Pkcs8(LEAF_KEY.to_vec().into()),
        )
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let handler = handler.clone();
            let log = log.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let svc = hyper::service::service_fn(move |req: hyper::Request<Incoming>| {
                    let s = Seen {
                        host: req
                            .headers()
                            .get("host")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_owned(),
                        path: req
                            .uri()
                            .path_and_query()
                            .map(|p| p.as_str().to_owned())
                            .unwrap_or_default(),
                        authorization: req
                            .headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned),
                    };
                    log.lock().unwrap().push(s.clone());
                    let resp = handler(&s);
                    async move { Ok::<_, Infallible>(resp) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(tls), svc)
                    .await;
            });
        }
    });
    Server { addr, seen }
}

/// Resolves test names to the addresses given, and connects every
/// address the client chose to the loopback server, recording it.
struct MapConnector {
    names: HashMap<String, Vec<IpAddr>>,
    server: SocketAddr,
    connected: Mutex<Vec<SocketAddr>>,
}

#[async_trait]
impl Connector for MapConnector {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        self.names
            .get(host)
            .map(|ips| ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such name"))
    }

    async fn connect(&self, addr: SocketAddr) -> std::io::Result<TcpStream> {
        self.connected.lock().unwrap().push(addr);
        TcpStream::connect(self.server).await
    }
}

fn connector(server: SocketAddr) -> Arc<MapConnector> {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let names = HashMap::from([
        (
            "registry.example".to_owned(),
            vec![ip("10.1.2.3"), ip(PUBLIC)],
        ),
        ("mirror.example".to_owned(), vec![ip(PUBLIC)]),
        ("redirect.example".to_owned(), vec![ip(PUBLIC)]),
        ("private.example".to_owned(), vec![ip("10.0.0.7")]),
        ("mapped.example".to_owned(), vec![ip("::ffff:10.0.0.7")]),
        ("loop.example".to_owned(), vec![ip("127.0.0.1"), ip("::1")]),
        // Resolves to a public address, but the server's certificate does
        // not name it.
        ("unlisted.example".to_owned(), vec![ip(PUBLIC)]),
    ]);
    Arc::new(MapConnector {
        names,
        server,
        connected: Mutex::new(Vec::new()),
    })
}

fn client(c: Arc<MapConnector>) -> CheckerHttp {
    CheckerHttp::with_connector(c, &[CA.to_vec()], Duration::from_secs(10)).unwrap()
}

fn redirects(s: &Seen) -> hyper::Response<Body> {
    let p = s.path.as_str();
    if let Some(n) = p.strip_prefix("/hop/") {
        let n: u32 = n.parse().unwrap();
        if n == 0 {
            return full(200, &[], b"done".to_vec());
        }
        return full(302, &[("location", &format!("/hop/{}", n - 1))], vec![]);
    }
    match p {
        "/to-http" => full(302, &[("location", "http://registry.example/x")], vec![]),
        "/to-creds" => full(
            302,
            &[("location", "https://user:secret@mirror.example/x")],
            vec![],
        ),
        "/to-private" => full(302, &[("location", "https://private.example/x")], vec![]),
        "/cross" => full(
            302,
            &[("location", "https://mirror.example/landing")],
            vec![],
        ),
        "/landing" => full(200, &[], b"landed".to_vec()),
        _ => full(404, &[], vec![]),
    }
}

#[tokio::test]
async fn redirect_hops_checked_and_limited() {
    let s = server(Arc::new(redirects)).await;
    let c = connector(s.addr);
    let http = client(c.clone());
    // Five hops are followed.
    let r = http
        .request("https://registry.example/hop/5", "*/*", &[], 1024)
        .await
        .unwrap();
    assert_eq!((r.status, r.body.as_slice()), (200, b"done".as_slice()));
    assert_eq!(s.seen.lock().unwrap().len(), 6);
    // A sixth is not.
    let e = http
        .request("https://registry.example/hop/6", "*/*", &[], 1024)
        .await
        .unwrap_err();
    assert_eq!(e, FetchError::TooManyRedirects);
    // Each hop is checked like the first: https only, no credentials, a
    // public address.
    for (path, want) in [
        ("/to-http", FetchError::InvalidUrl),
        ("/to-creds", FetchError::InvalidUrl),
        ("/to-private", FetchError::NotPublic),
    ] {
        let e = http
            .request(&format!("https://registry.example{path}"), "*/*", &[], 1024)
            .await
            .unwrap_err();
        assert_eq!(e, want, "{path}");
    }
    let private = "10.0.0.7".parse::<IpAddr>().unwrap();
    assert!(
        c.connected
            .lock()
            .unwrap()
            .iter()
            .all(|a| a.ip() != private),
        "a refused hop was connected"
    );
    // A header the caller gave goes to the first origin only.
    s.seen.lock().unwrap().clear();
    let r = http
        .request(
            "https://registry.example/cross",
            "*/*",
            &[("authorization", "Bearer demo-token")],
            1024,
        )
        .await
        .unwrap();
    assert_eq!(r.body, b"landed");
    let seen = s.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].host, "registry.example");
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer demo-token"));
    assert_eq!(seen[1].host, "mirror.example");
    assert_eq!(seen[1].authorization, None);
    // http is refused before anything is resolved.
    assert_eq!(
        http.request("http://registry.example/x", "*/*", &[], 1024)
            .await
            .unwrap_err(),
        FetchError::InvalidUrl
    );
}

fn npm_doc(padding: usize) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "name": "@example/cli",
        "dist-tags": { "latest": "3.1.0" },
        "versions": { "3.0.0": {}, "3.1.0": {} },
        "readme": " ".repeat(padding),
    }))
    .unwrap()
}

fn caps(s: &Seen) -> hyper::Response<Body> {
    let json = [("content-type", "application/json")];
    match s.path.as_str() {
        "/big.json" => full(200, &json, {
            let mut b = br#"{"version":"1.2.3","pad":""#.to_vec();
            b.extend(vec![b' '; 3 * 1024 * 1024]);
            b.extend(br#""}"#);
            b
        }),
        "/stream.json" => chunked(HTTP_JSON_MAX_BYTES + 1),
        "/small.json" => full(200, &json, br#"{"version":"1.2.3"}"#.to_vec()),
        p if p.starts_with("/@example") => full(200, &json, npm_doc(3 * 1024 * 1024)),
        _ => full(404, &[], vec![]),
    }
}

fn machine(upstream: &str) -> ud_core::machine::MachineSections {
    let card = format!(
        "card_version = 2\nid = \"demo-x\"\nname = \"X\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [installed]\ntemplate = \"npm_global_version\"\npackage = \"@example/cli\"\n\
         [upstream]\n{upstream}\n\
         [update]\nkind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n\
         [health]\n[backup]\n"
    );
    ud_core::catalog::Catalog::parse_record(&card, &ud_core::templates::ProbeRegistry::builtin())
        .unwrap()
        .machine
        .unwrap()
}

#[tokio::test]
async fn body_cap_per_adapter() {
    let s = server(Arc::new(caps)).await;
    let http = client(connector(s.addr));
    let transport =
        FakeTransport::new(|_, _| Err(ud_adapters::transport::TransportError::NotFound));
    let env = FixedEnv::standard(None);
    let endpoints = Endpoints {
        npm: "https://registry.example".into(),
        ..Endpoints::default()
    };
    let installed = FixtureFetch::new();
    let redact = |s: &str| s.to_owned();
    let deps = CheckerDeps {
        transport: &transport,
        upstream: &http,
        installed_fetch: &installed,
        endpoints: &endpoints,
        env: &env,
        timeout: Duration::from_secs(5),
        redact: &redact,
        stats: None,
        command: None,
        wrapper: None,
    };
    let host = HostSpec {
        id: "demo-local".into(),
        name: "Demo".into(),
        transport: HostTransport::Local,
        accounts: Vec::new(),
    };
    let target = CheckTarget {
        host: &host,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let http_json = |path: &str| {
        machine(&format!(
            "adapter = \"http_json_version\"\nurl = \"https://registry.example{path}\"\npointer = \"/version\"\nscheme = \"semver\"\nchannel = \"stable\""
        ))
    };
    // http_json_version: 2 MiB, whether the length is declared or not.
    for path in ["/big.json", "/stream.json"] {
        let r = upstream_read(&deps, &target, &http_json(path)).await;
        assert_eq!(
            r.outcome,
            UpstreamOutcome::Failed {
                class: "too_large".into()
            },
            "{path}"
        );
    }
    let r = upstream_read(&deps, &target, &http_json("/small.json")).await;
    assert!(
        matches!(&r.outcome, UpstreamOutcome::Fetched { version: Some(v), .. } if v == "1.2.3"),
        "{r:?}"
    );
    assert_eq!(r.bodies.len(), 1);
    assert_eq!(r.bodies[0].sha256.len(), 64);
    // npm keeps its own 32 MiB: the same 3 MiB passes.
    let npm = machine(
        "adapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"",
    );
    let r = upstream_read(&deps, &target, &npm).await;
    assert!(
        matches!(&r.outcome, UpstreamOutcome::Fetched { version: Some(v), .. } if v == "3.1.0"),
        "{r:?}"
    );
    assert!(r.bodies[0].bytes > 3 * 1024 * 1024);
    // Review P305-C1: a registry fetch is the desk's own, so it is
    // desk-side even for a remote host.
    let remote = HostSpec {
        id: "demo-remote".into(),
        name: "Demo remote".into(),
        transport: HostTransport::Ssh {
            user: "update-desk".into(),
            host: ud_core::hosts::HostName::parse("demo-remote.example").unwrap(),
            port: 22,
            identity: None,
        },
        accounts: Vec::new(),
    };
    let remote_target = CheckTarget {
        host: &remote,
        staged: None,
        logins: Vec::new(),
        account_staged: Vec::new(),
        account_context: false,
        account_machine: Default::default(),
    };
    let r = upstream_read(&deps, &remote_target, &npm).await;
    assert!(
        matches!(&r.outcome, UpstreamOutcome::Fetched { .. }),
        "{r:?}"
    );
    assert_eq!(r.source, ud_core::evidence::ReadingSource::Desk);
}

fn ok(_: &Seen) -> hyper::Response<Body> {
    full(200, &[], b"ok".to_vec())
}

#[tokio::test]
async fn connection_uses_validated_address() {
    let s = server(Arc::new(ok)).await;
    let c = connector(s.addr);
    let http = client(c.clone());
    let r = http
        .request("https://registry.example/ok", "*/*", &[], 1024)
        .await
        .unwrap();
    assert_eq!(r.body, b"ok");
    // The name also resolves to a private address; the connection went
    // to the public one the filter kept.
    let public: IpAddr = PUBLIC.parse().unwrap();
    assert_eq!(
        *c.connected.lock().unwrap(),
        vec![SocketAddr::new(public, 443)]
    );
    // A name with only private, loopback or IPv4-in-IPv6 private
    // addresses is refused before anything connects.
    for name in ["private.example", "mapped.example", "loop.example"] {
        let e = http
            .request(&format!("https://{name}/ok"), "*/*", &[], 1024)
            .await
            .unwrap_err();
        assert_eq!(e, FetchError::NotPublic, "{name}");
    }
    assert_eq!(c.connected.lock().unwrap().len(), 1);
    // The test authority is trusted only for its own names.
    let other = CheckerHttp::with_connector(c.clone(), &[], Duration::from_secs(5)).unwrap();
    assert!(
        other
            .request("https://registry.example/ok", "*/*", &[], 1024)
            .await
            .is_err()
    );
}

/// The application's connector: names and literals that resolve to
/// loopback, private or IPv4-in-IPv6 addresses are refused before any
/// connection. Nothing here reaches the network: the literals need no
/// lookup and `localhost` is the host's own.
#[tokio::test]
async fn real_connector_refuses_non_public_addresses() {
    let http = CheckerHttp::new().unwrap();
    for url in [
        "https://127.0.0.1/",
        "https://10.0.0.1/",
        "https://172.16.20.30:8443/",
        "https://[::1]/",
        "https://[::ffff:10.0.0.1]/",
        "https://[::ffff:127.0.0.1]/",
        "https://[fd00::1]/",
        "https://localhost/",
    ] {
        let started = std::time::Instant::now();
        let e = http.request(url, "*/*", &[], 1024).await.unwrap_err();
        assert_eq!(e, FetchError::NotPublic, "{url}");
        assert!(started.elapsed() < Duration::from_secs(5), "{url}");
    }
    assert_eq!(
        http.request("https://user:pw@example.org/", "*/*", &[], 1024)
            .await
            .unwrap_err(),
        FetchError::InvalidUrl
    );
}

fn hang(s: &Seen) -> hyper::Response<Body> {
    if s.path == "/hang" {
        // Headers at once, then a body that never ends.
        return hyper::Response::builder()
            .status(200)
            .body(
                StreamBody::new(futures_util::stream::pending::<
                    Result<Frame<Bytes>, Infallible>,
                >())
                .boxed(),
            )
            .unwrap();
    }
    full(200, &[], b"ok".to_vec())
}

/// The deadline covers the whole fetch, body included.
#[tokio::test]
async fn deadline_covers_slow_body() {
    let s = server(Arc::new(hang)).await;
    let http =
        CheckerHttp::with_connector(connector(s.addr), &[CA.to_vec()], Duration::from_secs(1))
            .unwrap();
    let started = std::time::Instant::now();
    let e = http
        .request("https://registry.example/hang", "*/*", &[], 1024)
        .await
        .unwrap_err();
    assert_eq!(e, FetchError::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A certificate that does not name the host is refused.
#[tokio::test]
async fn certificate_must_name_the_host() {
    let s = server(Arc::new(hang)).await;
    let c = connector(s.addr);
    let http = client(c.clone());
    let e = http
        .request("https://unlisted.example/ok", "*/*", &[], 1024)
        .await
        .unwrap_err();
    assert!(matches!(e, FetchError::Other(_)), "{e:?}");
    assert!(s.seen.lock().unwrap().is_empty());
    // The same server answers under a name its certificate has.
    let r = http
        .request("https://mirror.example/ok", "*/*", &[], 1024)
        .await
        .unwrap();
    assert_eq!(r.body, b"ok");
}

/// Review P274-C1: the checker's client admits each hop of an admitted
/// fetch before its request: refused before hop `n` of `/hop/5`, the
/// server sees exactly `n` requests; admitting all reaches the end, as
/// the ordinary fetch does.
#[tokio::test]
async fn p274_c1_each_hop_of_an_admitted_checker_fetch_is_admitted() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use ud_adapters::fetch::HttpFetch as _;
    let s = server(Arc::new(redirects)).await;
    let http = client(connector(s.addr));
    for first in [0, 1, 3, 6] {
        s.seen.lock().unwrap().clear();
        let asked = AtomicUsize::new(0);
        let admit = || asked.fetch_add(1, Ordering::SeqCst) < first;
        let r = http
            .get_admitted("https://registry.example/hop/5", "*/*", 1024, &admit)
            .await;
        assert_eq!(s.seen.lock().unwrap().len(), first, "admitting {first}");
        if first == 6 {
            assert_eq!(r.unwrap().body, b"done");
        } else {
            assert!(
                matches!(&r, Err(FetchError::Other(m)) if m == ud_adapters::admission::NOT_ADMITTED),
                "{r:?}"
            );
            assert_eq!(asked.load(Ordering::SeqCst), first + 1);
        }
    }
}
