//! Bounded HTTP GET (PLAN Task 4): no proxies from the environment, no
//! cross-origin redirects, a per-request body cap and a total timeout.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;

/// Body cap for every request except those with a documented larger cap.
pub const DEFAULT_MAX_BYTES: usize = 5 * 1024 * 1024;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 5;

/// Response headers whose values affect a result.
const INTERPRETED_HEADERS: &[&str] = &["link", "x-ratelimit-remaining", "content-type"];

/// Whether a header's value affects a result, so it must decode.
pub(crate) fn interpreted_header(name: &str) -> bool {
    INTERPRETED_HEADERS.contains(&name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// Lower-cased header names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Every value of a header that may repeat.
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("invalid URL")]
    InvalidUrl,
    #[error("redirect to another origin was not followed ({to})")]
    CrossOriginRedirect { to: String },
    #[error("too many redirects")]
    TooManyRedirects,
    #[error("response body exceeded the size limit")]
    TooLarge,
    #[error("timed out")]
    Timeout,
    #[error("could not connect")]
    Connect,
    #[error("a response header could not be decoded")]
    InvalidHeader,
    /// The name has no public address (the card checker's policy, DESIGN
    /// 14.2 step 3); nothing was connected.
    #[error("the name has no public address")]
    NotPublic,
    #[error("request failed: {0}")]
    Other(String),
}

impl FetchError {
    /// Short stable token stored as an observation's `error_class`.
    pub fn class(&self) -> &'static str {
        match self {
            FetchError::InvalidUrl => "invalid_url",
            FetchError::CrossOriginRedirect { .. } => "cross_origin_redirect",
            FetchError::TooManyRedirects => "too_many_redirects",
            FetchError::TooLarge => "too_large",
            FetchError::Timeout => "timeout",
            FetchError::Connect => "connect",
            FetchError::InvalidHeader => "invalid_header",
            FetchError::NotPublic => "not_public",
            FetchError::Other(_) => "request_failed",
        }
    }
}

#[async_trait]
pub trait HttpFetch: Send + Sync {
    /// A body longer than `max_bytes` fails with `TooLarge`.
    async fn get(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError>;

    /// [`HttpFetch::get`], with `admit` asked immediately before each
    /// request the fetch sends: the first and every redirect hop it
    /// follows, and nothing is sent again behind it (review P274-C1). Its
    /// refusal sends nothing more and fails the fetch with
    /// [`crate::admission::NOT_ADMITTED`]. A run's account read uses it
    /// (`crate::admission::AdmittedFetch`). With every request admitted it
    /// fetches what `get` fetches, redirects included. Required, so that
    /// no fetcher that follows redirects can inherit a single check.
    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError>;
}

/// The refusal of an admitted fetch's request.
pub(crate) fn not_admitted() -> FetchError {
    FetchError::Other(crate::admission::NOT_ADMITTED.into())
}

fn origin(u: &url::Url) -> (String, Option<String>, Option<u16>) {
    (
        u.scheme().to_owned(),
        u.host_str().map(str::to_owned),
        u.port_or_known_default(),
    )
}

/// The desk's HTTP client.
///
/// An ordinary fetch ([`HttpFetch::get`]) is reqwest's, unchanged: its own
/// redirect handling (tower-http's) under the policy below, same-origin
/// redirects followed, at most `MAX_REDIRECTS`.
///
/// An admitted fetch ([`HttpFetch::get_admitted`], review P274-C1) must ask
/// its admission before each hop. reqwest's redirect policy cannot ask
/// it: a policy is a `'static` closure built into the client, and the
/// run's Stop check borrows the run's store (**designer's call**, review
/// P275). So an admitted fetch follows the hops itself, on a client that
/// follows none, reproducing that handling step by step
/// ([`ReqwestFetch::admitted`]); a test compares the two on the same
/// redirects.
pub struct ReqwestFetch {
    client: reqwest::Client,
    /// Admitted fetches: no redirect followed, each request on a fresh
    /// HTTP/1.1 connection, nothing retried, so a request admitted is sent
    /// once and nothing is sent again behind the admission (**designer's
    /// call**).
    single: reqwest::Client,
    /// A 3xx comes back as the response itself, for the caller to report
    /// (documentation lookup, which follows no redirect).
    redirects_returned: bool,
    /// The whole fetch's bound, as reqwest's per-request timeout bounds its
    /// redirects.
    timeout: Duration,
}

/// [`ReqwestFetch::single`]'s client.
fn single_client(
    timeout: Duration,
    resolver: Option<crate::docs::PublicResolver>,
) -> Result<reqwest::Client, FetchError> {
    let mut b = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(timeout)
        .user_agent(concat!("update-desk/", env!("CARGO_PKG_VERSION")))
        .pool_max_idle_per_host(0)
        .http1_only()
        .retry(reqwest::retry::never());
    if let Some(r) = resolver {
        b = b.dns_resolver(r);
    }
    b.build().map_err(|e| FetchError::Other(e.to_string()))
}

impl ReqwestFetch {
    pub fn new() -> Result<Self, FetchError> {
        Self::with_timeout(DEFAULT_TIMEOUT)
    }

    pub fn with_timeout(timeout: Duration) -> Result<Self, FetchError> {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            let same = attempt
                .previous()
                .first()
                .is_some_and(|first| origin(first) == origin(attempt.url()));
            if same {
                attempt.follow()
            } else {
                // Returned as the 3xx response itself; `get` reports it.
                attempt.stop()
            }
        });
        let client = reqwest::Client::builder()
            .redirect(policy)
            .no_proxy()
            .timeout(timeout)
            .user_agent(concat!("update-desk/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| FetchError::Other(e.to_string()))?;
        Ok(ReqwestFetch {
            client,
            single: single_client(timeout, None)?,
            redirects_returned: false,
            timeout,
        })
    }

    /// For documentation lookup (DESIGN 7.8): follows no redirect,
    /// returning a 3xx as the response, and connects only to public
    /// addresses (`docs::PublicResolver`).
    pub fn for_docs() -> Result<Self, FetchError> {
        Self::docs_with(crate::docs::PublicResolver {
            allow_private: false,
        })
    }

    /// `for_docs` for tests against a loopback server.
    #[doc(hidden)]
    pub fn docs_with(resolver: crate::docs::PublicResolver) -> Result<Self, FetchError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(resolver)
            .no_proxy()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(concat!("update-desk/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| FetchError::Other(e.to_string()))?;
        Ok(ReqwestFetch {
            client,
            single: single_client(DEFAULT_TIMEOUT, Some(resolver))?,
            redirects_returned: true,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    /// An admitted fetch: `admit` asked immediately before each request,
    /// the hops followed as the ordinary fetch's reqwest follows them
    /// (reqwest 0.13's policy over tower-http 0.6's `FollowRedirect`):
    /// - 301, 302, 303, 307 and 308 are redirects (for a `GET` none
    ///   changes the method, and there is no body); any other status,
    ///   and a redirect whose `Location` is missing, not UTF-8 or does not
    ///   resolve, is the answer;
    /// - `Location`'s first value, its bytes decoded as UTF-8 (not only
    ///   ASCII), resolved against the URL of the request it answers (an
    ///   empty reference is that URL), as an `http::Uri`;
    /// - then the policy above, in its order: a sixth redirect fails with
    ///   `TooManyRedirects`, whatever its target; otherwise a redirect to
    ///   another origin than the first request's (one of another scheme
    ///   included) is the answer;
    /// - a followed hop carries the first request's headers as they were
    ///   built (its `Accept`, and the `Authorization` reqwest derived from
    ///   the first URL's user information, which it took out of the URL),
    ///   plus the `Referer` reqwest sets; a redirect target's own user
    ///   information adds no authentication;
    /// - the whole fetch within the timeout.
    async fn admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        let parsed = url::Url::parse(url).map_err(|_| FetchError::InvalidUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(FetchError::InvalidUrl);
        }
        let first = self
            .single
            .get(parsed)
            .header(reqwest::header::ACCEPT, accept)
            .build()
            .map_err(|e| map_err(&e))?;
        let headers = first.headers().clone();
        let follow = async {
            // The URLs requested so far, as reqwest's policy sees them.
            let mut previous: Vec<url::Url> = Vec::new();
            let mut current = first.url().clone();
            let mut req = first;
            loop {
                if !admit() {
                    return Err(not_admitted());
                }
                let resp = self.single.execute(req).await.map_err(|e| map_err(&e))?;
                if self.redirects_returned
                    || !matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308)
                {
                    return self.answer(resp, max_bytes).await;
                }
                let Some(next) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|l| std::str::from_utf8(l.as_bytes()).ok())
                    .and_then(|l| resolve(l, &current))
                else {
                    return self.answer(resp, max_bytes).await;
                };
                // The ordinary policy's order (review P276-C1): the count,
                // then the origin. reqwest checks the scheme only after
                // the policy follows, and a followed target has the first
                // request's origin, so its scheme is `http` or `https`: a
                // target of another scheme is another origin, the answer.
                previous.push(std::mem::replace(&mut current, next));
                if previous.len() > MAX_REDIRECTS {
                    return Err(FetchError::TooManyRedirects);
                }
                if previous.first().map(origin) != Some(origin(&current)) {
                    return self.answer(resp, max_bytes).await;
                }
                let mut next_req = self
                    .single
                    .get(current.clone())
                    .build()
                    .map_err(|e| map_err(&e))?;
                // The first request's headers, replacing whatever the
                // builder derived from this URL (it takes user information
                // out of the URL into an `Authorization`, which reqwest's
                // own redirects never did).
                *next_req.headers_mut() = headers.clone();
                if let Some(r) = previous.last().and_then(|p| referer(p, &current))
                    && let Ok(v) = reqwest::header::HeaderValue::from_str(&r)
                {
                    next_req.headers_mut().insert(reqwest::header::REFERER, v);
                }
                req = next_req;
            }
        };
        match tokio::time::timeout(self.timeout, follow).await {
            Ok(r) => r,
            Err(_) => Err(FetchError::Timeout),
        }
    }

    /// The answer to a fetch: a 3xx (unless returned) fails as a
    /// cross-origin redirect, naming its `Location`; otherwise the
    /// response within `max_bytes`.
    async fn answer(
        &self,
        mut resp: reqwest::Response,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        let status = resp.status().as_u16();
        if resp.status().is_redirection() && !self.redirects_returned {
            let to = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .chars()
                .take(200)
                .collect();
            return Err(FetchError::CrossOriginRedirect { to });
        }
        if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(FetchError::TooLarge);
        }
        // A header the adapters interpret must decode; it is never replaced
        // by an empty value (an empty `Link` would read as "last page").
        // Other undecodable headers are left out.
        let mut headers = Vec::new();
        for (k, v) in resp.headers() {
            let name = k.as_str().to_ascii_lowercase();
            match v.to_str() {
                Ok(v) => headers.push((name, v.to_owned())),
                Err(_) if INTERPRETED_HEADERS.contains(&name.as_str()) => {
                    return Err(FetchError::InvalidHeader);
                }
                Err(_) => {}
            }
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| map_err(&e))? {
            if body.len() + chunk.len() > max_bytes {
                return Err(FetchError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// `relative` resolved against `base` as tower-http resolves a
/// `Location`: through an `http::Uri`, which must accept the result.
fn resolve(relative: &str, base: &url::Url) -> Option<url::Url> {
    let base = url::Url::parse(&http::Uri::try_from(base.as_str()).ok()?.to_string()).ok()?;
    let resolved = base.join(relative).ok()?;
    let uri = http::Uri::try_from(String::from(resolved)).ok()?;
    url::Url::parse(&uri.to_string()).ok()
}

/// The `Referer` reqwest sets on a followed hop to `next`: the previous
/// URL without credentials or fragment, none from `https` to `http`.
fn referer(previous: &url::Url, next: &url::Url) -> Option<String> {
    if next.scheme() == "http" && previous.scheme() == "https" {
        return None;
    }
    let mut r = previous.clone();
    let _ = r.set_username("");
    let _ = r.set_password(None);
    r.set_fragment(None);
    Some(r.into())
}

fn map_err(e: &reqwest::Error) -> FetchError {
    if e.is_timeout() {
        FetchError::Timeout
    } else if e.is_redirect() {
        FetchError::TooManyRedirects
    } else if e.is_connect() {
        FetchError::Connect
    } else {
        FetchError::Other("request failed".into())
    }
}

#[async_trait]
impl HttpFetch for ReqwestFetch {
    async fn get(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        let parsed = url::Url::parse(url).map_err(|_| FetchError::InvalidUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(FetchError::InvalidUrl);
        }
        let resp = self
            .client
            .get(parsed)
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
            .map_err(|e| map_err(&e))?;
        self.answer(resp, max_bytes).await
    }

    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        self.admitted(url, accept, max_bytes, admit).await
    }
}

/// Canned responses by exact URL; any other URL fails to connect. The body
/// cap applies as it does to real requests.
#[derive(Debug, Default, Clone)]
pub struct FixtureFetch {
    responses: HashMap<String, HttpResponse>,
}

impl FixtureFetch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, url: &str, status: u16, body: &str) -> Self {
        self.responses.insert(
            url.to_owned(),
            HttpResponse {
                status,
                headers: vec![("content-type".into(), "application/json".into())],
                body: body.as_bytes().to_vec(),
            },
        );
        self
    }

    pub fn with_response(mut self, url: &str, r: HttpResponse) -> Self {
        self.responses.insert(url.to_owned(), r);
        self
    }
}

#[async_trait]
impl HttpFetch for FixtureFetch {
    async fn get(
        &self,
        url: &str,
        _accept: &str,
        max_bytes: usize,
    ) -> Result<HttpResponse, FetchError> {
        let r = self.responses.get(url).ok_or(FetchError::Connect)?;
        if r.body.len() > max_bytes {
            return Err(FetchError::TooLarge);
        }
        Ok(r.clone())
    }

    /// One canned answer per fetch: one request, admitted first.
    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max_bytes: usize,
        admit: &crate::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        if !admit() {
            return Err(not_admitted());
        }
        self.get(url, accept, max_bytes).await
    }
}
