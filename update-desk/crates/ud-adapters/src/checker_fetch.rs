//! The card checker's HTTPS client (DESIGN 14.2 step 3; PLAN Task 25).
//!
//! The transport policy of documentation lookup (7.8), with the checker's
//! differences:
//! - `https` only, and no user name or password in a URL;
//! - names resolve to public addresses only ([`crate::docs::is_public`];
//!   an IPv4 address carried in IPv6 is judged as IPv4), and the
//!   connection is made to one of those filtered addresses, so a second
//!   resolution cannot send it elsewhere;
//! - no ambient proxy: nothing reads the environment;
//! - a redirect is followed, up to [`MAX_HOPS`], each hop checked like the
//!   first; headers the caller gave (a registry token) go only to the
//!   first request's origin;
//! - [`TIMEOUT`] for the whole fetch, redirects included, and the caller's
//!   body cap (each adapter's own: 32 MiB for npm, [`HTTP_JSON_MAX_BYTES`]
//!   for `http_json_version`).
//!
//! The client takes a [`Connector`], which resolves names and opens TCP
//! connections. The application's is [`SystemConnector`]; a test's maps a
//! public test name to a public address the filter accepts, and that
//! address to a loopback server, so the filter is the production one.
//! TLS uses the Mozilla roots (`webpki-root-certs`), or a test authority.
//! Every request is HTTP/1.1 on a fresh connection.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::net::TcpStream;

use crate::fetch::{FetchError, HttpFetch, HttpResponse, interpreted_header};

/// The whole fetch, redirects included (DESIGN 14.2 step 3).
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Redirects followed at most.
pub const MAX_HOPS: usize = 5;
/// `http_json_version`'s body cap (**designer's call**).
pub const HTTP_JSON_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Resolves names and opens TCP connections for the client. The client
/// filters what `resolve` returns before `connect` sees it.
#[async_trait]
pub trait Connector: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>>;
    async fn connect(&self, addr: SocketAddr) -> std::io::Result<TcpStream>;
}

/// The system resolver and a direct TCP connection.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemConnector;

#[async_trait]
impl Connector for SystemConnector {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }

    async fn connect(&self, addr: SocketAddr) -> std::io::Result<TcpStream> {
        TcpStream::connect(addr).await
    }
}

/// The checker's client.
#[derive(Clone)]
pub struct CheckerHttp {
    connector: Arc<dyn Connector>,
    tls: Arc<rustls::ClientConfig>,
    timeout: Duration,
}

impl std::fmt::Debug for CheckerHttp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckerHttp")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

fn tls_config(roots: rustls::RootCertStore) -> Result<rustls::ClientConfig, FetchError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut c = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| FetchError::Other(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(c)
}

impl CheckerHttp {
    /// The application's client: the system resolver and the Mozilla
    /// roots.
    pub fn new() -> Result<Self, FetchError> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned());
        Ok(CheckerHttp {
            connector: Arc::new(SystemConnector),
            tls: Arc::new(tls_config(roots)?),
            timeout: TIMEOUT,
        })
    }

    /// A client with its own connector and certificate authorities (DER),
    /// for tests. The address filter is the application's.
    pub fn with_connector(
        connector: Arc<dyn Connector>,
        authorities: &[Vec<u8>],
        timeout: Duration,
    ) -> Result<Self, FetchError> {
        let mut roots = rustls::RootCertStore::empty();
        for a in authorities {
            roots
                .add(CertificateDer::from(a.clone()))
                .map_err(|e| FetchError::Other(e.to_string()))?;
        }
        Ok(CheckerHttp {
            connector,
            tls: Arc::new(tls_config(roots)?),
            timeout,
        })
    }

    /// One GET, following redirects under the policy above. `headers` go
    /// only to the first request's origin.
    pub async fn request(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        self.request_admitted(url, accept, headers, max_bytes, &|| true)
            .await
    }

    /// [`Self::request`], `admit` asked immediately before each hop's
    /// request (review P274-C1). Each hop is one request on a fresh
    /// connection, so nothing else is sent behind the admission.
    async fn request_admitted(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        match tokio::time::timeout(
            self.timeout,
            self.follow(url, accept, headers, max_bytes, admit),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => Err(FetchError::Timeout),
        }
    }

    async fn follow(
        &self,
        url: &str,
        accept: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        let mut current = checked_url(url)?;
        let first = origin(&current);
        for _ in 0..=MAX_HOPS {
            let extra: &[(&str, &str)] = if origin(&current) == first {
                headers
            } else {
                &[]
            };
            if !admit() {
                return Err(crate::fetch::not_admitted());
            }
            match self.once(&current, accept, extra, max_bytes).await? {
                Hop::Done(r) => return Ok(r),
                Hop::Redirect(location) => {
                    let next = current
                        .join(&location)
                        .map_err(|_| FetchError::InvalidUrl)?;
                    current = checked_url(next.as_str())?;
                }
            }
        }
        Err(FetchError::TooManyRedirects)
    }

    async fn once(
        &self,
        url: &url::Url,
        accept: &str,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Hop, FetchError> {
        let host = url.host().ok_or(FetchError::InvalidUrl)?;
        let port = url.port_or_known_default().ok_or(FetchError::InvalidUrl)?;
        let (server_name, addrs) = match host {
            url::Host::Domain(d) => {
                let addrs = self
                    .connector
                    .resolve(d, port)
                    .await
                    .map_err(|_| FetchError::Connect)?;
                let name =
                    ServerName::try_from(d.to_owned()).map_err(|_| FetchError::InvalidUrl)?;
                (name, addrs)
            }
            url::Host::Ipv4(a) => (
                ServerName::IpAddress(IpAddr::V4(a).into()),
                vec![SocketAddr::new(IpAddr::V4(a), port)],
            ),
            url::Host::Ipv6(a) => (
                ServerName::IpAddress(IpAddr::V6(a).into()),
                vec![SocketAddr::new(IpAddr::V6(a), port)],
            ),
        };
        let public: Vec<SocketAddr> = addrs
            .into_iter()
            .filter(|a| crate::docs::is_public(a.ip()))
            .collect();
        if public.is_empty() {
            return Err(FetchError::NotPublic);
        }
        let mut tcp = None;
        for a in public {
            if let Ok(s) = self.connector.connect(a).await {
                tcp = Some(s);
                break;
            }
        }
        let tcp = tcp.ok_or(FetchError::Connect)?;
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
            .connect(server_name, tcp)
            .await
            .map_err(|_| FetchError::Other("TLS handshake failed".into()))?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tls))
                .await
                .map_err(|_| FetchError::Connect)?;
        let driver = tokio::spawn(async move {
            let _ = conn.await;
        });
        let result = async {
            let mut target = url.path().to_owned();
            if let Some(q) = url.query() {
                target.push('?');
                target.push_str(q);
            }
            let authority = match url.port() {
                Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
                None => url.host_str().unwrap_or_default().to_owned(),
            };
            let mut req = http::Request::builder()
                .method(http::Method::GET)
                .uri(target)
                .header(http::header::HOST, authority)
                .header(http::header::ACCEPT, accept)
                .header(
                    http::header::USER_AGENT,
                    concat!("update-desk/", env!("CARGO_PKG_VERSION")),
                )
                .header(http::header::CONNECTION, "close");
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            let req = req
                .body(Empty::<Bytes>::new())
                .map_err(|_| FetchError::InvalidUrl)?;
            let resp = sender
                .send_request(req)
                .await
                .map_err(|_| FetchError::Other("request failed".into()))?;
            let status = resp.status().as_u16();
            if resp.status().is_redirection()
                && let Some(loc) = resp.headers().get(http::header::LOCATION)
            {
                let loc = loc.to_str().map_err(|_| FetchError::InvalidHeader)?;
                return Ok(Hop::Redirect(loc.to_owned()));
            }
            let mut out_headers = Vec::new();
            for (k, v) in resp.headers() {
                let name = k.as_str().to_ascii_lowercase();
                match v.to_str() {
                    Ok(v) => out_headers.push((name, v.to_owned())),
                    Err(_)
                        if interpreted_header(&name)
                            || matches!(
                                name.as_str(),
                                "docker-content-digest" | "www-authenticate"
                            ) =>
                    {
                        return Err(FetchError::InvalidHeader);
                    }
                    Err(_) => {}
                }
            }
            let declared = resp
                .headers()
                .get(http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            if declared.is_some_and(|n| n > max_bytes as u64) {
                return Err(FetchError::TooLarge);
            }
            let mut body = resp.into_body();
            let mut buf = Vec::new();
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|_| FetchError::Other("body failed".into()))?;
                if let Ok(data) = frame.into_data() {
                    if buf.len() + data.len() > max_bytes {
                        return Err(FetchError::TooLarge);
                    }
                    buf.extend_from_slice(&data);
                }
            }
            Ok(Hop::Done(HttpResponse {
                status,
                headers: out_headers,
                body: buf,
            }))
        }
        .await;
        driver.abort();
        result
    }
}

enum Hop {
    Done(HttpResponse),
    Redirect(String),
}

fn origin(u: &url::Url) -> (String, Option<String>, Option<u16>) {
    (
        u.scheme().to_owned(),
        u.host_str().map(str::to_ascii_lowercase),
        u.port_or_known_default(),
    )
}

/// `https`, a host, and no user name or password.
fn checked_url(raw: &str) -> Result<url::Url, FetchError> {
    let u = url::Url::parse(raw).map_err(|_| FetchError::InvalidUrl)?;
    if u.scheme() != "https" || u.host().is_none() {
        return Err(FetchError::InvalidUrl);
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(FetchError::InvalidUrl);
    }
    Ok(u)
}

#[async_trait]
impl HttpFetch for CheckerHttp {
    async fn get(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        self.request(url, accept, &[], max_bytes).await
    }

    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        self.request_admitted(url, accept, &[], max_bytes, admit)
            .await
    }
}
