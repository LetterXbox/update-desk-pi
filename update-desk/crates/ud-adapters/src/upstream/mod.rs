//! Upstream release sources (DESIGN 3.3). Each adapter turns one GET into a
//! release list; channel and pin filtering happen later in `version`.

mod github;
mod http_json;
mod npm;
mod pypi;

use ud_core::catalog::UpstreamAdapter;
use ud_core::evidence::ObsState;
use ud_core::version::Release;

use crate::fetch::{DEFAULT_MAX_BYTES, HttpFetch, HttpResponse};

/// Deserializes `T` from a JSON object only. A derived struct deserializer
/// also accepts a positional array (`["demo", null, …]`), which would turn a
/// malformed document into a valid-looking one (review P1-C1).
pub(crate) struct ObjectOnly<T>(pub T);

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for V<T> {
            type Value = T;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }
        d.deserialize_map(V(std::marker::PhantomData))
            .map(ObjectOnly)
    }
}

pub(crate) use http_json::read_pointer;

/// Base URLs of the public sources; tests point them at loopback servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub npm: String,
    pub pypi: String,
    pub github: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            npm: "https://registry.npmjs.org".into(),
            pypi: "https://pypi.org".into(),
            github: "https://api.github.com".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamResult {
    pub state: ObsState,
    pub releases: Vec<Release>,
    /// The URL fetched.
    pub target: String,
    pub error_class: Option<String>,
    /// The response body, kept (redacted) as evidence.
    pub raw: Vec<u8>,
    /// Release text the source published (GitHub only), newest first, at
    /// most [`NOTES_KEPT`].
    pub notes: Vec<FetchedNote>,
}

/// One release's published text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedNote {
    pub version: String,
    pub url: Option<String>,
    /// Whole, as published; it is cut only after redaction.
    pub body: String,
}

/// How many releases' notes one fetch keeps: the newest.
pub const NOTES_KEPT: usize = 30;

/// How much of one release's text is stored, after redaction.
pub const NOTE_MAX_BYTES: usize = 64 * 1024;

impl UpstreamResult {
    fn failed(target: String, state: ObsState, class: &str, raw: Vec<u8>) -> Self {
        UpstreamResult {
            state,
            releases: Vec::new(),
            target,
            error_class: Some(class.to_owned()),
            raw,
            notes: Vec::new(),
        }
    }
}

/// Maps a non-success status to a state; `None` for 2xx.
fn status_state(r: &HttpResponse) -> Option<(ObsState, String)> {
    match r.status {
        200..=299 => None,
        404 | 410 => Some((ObsState::NoSource, format!("http_{}", r.status))),
        429 => Some((ObsState::RateLimited, "http_429".into())),
        403 if r.header("x-ratelimit-remaining") == Some("0") => {
            Some((ObsState::RateLimited, "http_403".into()))
        }
        s => Some((ObsState::FetchFailed, format!("http_{s}"))),
    }
}

/// GitHub release pages followed at most (100 releases each).
pub const GITHUB_MAX_PAGES: usize = 10;

fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => {
            a.scheme() == b.scheme()
                && a.host_str() == b.host_str()
                && a.port_or_known_default() == b.port_or_known_default()
        }
        _ => false,
    }
}

/// A `Link` header that could not be parsed, or that names more than one
/// `next` page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkError;

/// RFC 9110 `tchar`.
fn tchar(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

/// A relation type this client accepts: a registered-style name
/// (`LOALPHA *(LOALPHA / DIGIT / "." / "-")`, compared case-insensitively).
/// Extension relations (absolute URIs, RFC 8288 section 2.1.2) are refused
/// outright: GitHub does not send them, and refusing makes the fetch fail
/// closed instead of risking a malformed value ending pagination silently.
fn valid_relation(r: &str) -> bool {
    let mut chars = r.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// RFC 3986 `pchar` (bytes that may appear in a path segment), excluding
/// `%`, which is checked as an escape.
fn pchar(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&c)
}

/// `chars` contains only `pchar`, `extra` and well-formed `%HH` escapes.
fn component(chars: &str, extra: &[u8]) -> bool {
    let b = chars.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => match (b.get(i + 1), b.get(i + 2)) {
                (Some(h), Some(l)) if h.is_ascii_hexdigit() && l.is_ascii_hexdigit() => i += 3,
                _ => return false,
            },
            c if pchar(c) || extra.contains(&c) => i += 1,
            _ => return false,
        }
    }
    true
}

/// `host[:port]`: lower-case DNS labels, an IPv4 address, or a bracketed
/// IPv6 address; an optional port 1–65535. No userinfo.
fn authority(a: &str) -> bool {
    let (host_ok, port) = if let Some(rest) = a.strip_prefix('[') {
        let Some((v6, after)) = rest.split_once(']') else {
            return false;
        };
        let port = match after {
            "" => None,
            p => match p.strip_prefix(':') {
                Some(p) => Some(p),
                None => return false,
            },
        };
        (v6.parse::<std::net::Ipv6Addr>().is_ok(), port)
    } else {
        let (host, port) = match a.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (a, None),
        };
        let labels: Vec<&str> = host.split('.').collect();
        let ok = if labels
            .iter()
            .all(|l| !l.is_empty() && l.bytes().all(|c| c.is_ascii_digit()))
        {
            host.parse::<std::net::Ipv4Addr>().is_ok()
        } else {
            labels.iter().all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            })
        };
        (ok, port)
    };
    let port_ok = port.is_none_or(|p| {
        !p.is_empty()
            && p.len() <= 5
            && p.bytes().all(|c| c.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n))
    });
    host_ok && port_ok
}

/// A link target this client accepts, a deliberately strict subset of
/// URI-reference checked component by component:
/// `http(s)://host[:port]/path[?query]`, where the path holds only `pchar`
/// and `/`, the query only `pchar`, `/` and `?`, and escapes are `%HH`.
/// Fragments, userinfo and raw brackets outside an IPv6 host are refused.
/// The `url` crate must also serialize the target back unchanged.
fn valid_target(t: &str) -> bool {
    let Some(rest) = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
    else {
        return false;
    };
    if rest.contains('#') {
        return false;
    }
    let Some(slash) = rest.find('/') else {
        return false;
    };
    let (auth, path_query) = rest.split_at(slash);
    if auth.contains('?') || !authority(auth) {
        return false;
    }
    let (path, query) = match path_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_query, None),
    };
    if !component(path, b"/") || !query.is_none_or(|q| component(q, b"/?")) {
        return false;
    }
    url::Url::parse(t).is_ok_and(|u| u.as_str() == t)
}

/// Parses one `name[=value]` link parameter after its `;`. Returns the
/// lower-cased name, the value and the remaining input. Names and unquoted
/// values must be tokens.
fn link_param(s: &str) -> Result<(String, Option<String>, &str), LinkError> {
    let s = s.trim_start();
    let end = s.find(|c: char| !tchar(c)).unwrap_or(s.len());
    let name = &s[..end];
    if name.is_empty() {
        return Err(LinkError);
    }
    let rest = s[end..].trim_start();
    let Some(after) = rest.strip_prefix('=') else {
        return Ok((name.to_ascii_lowercase(), None, rest));
    };
    let after = after.trim_start();
    if let Some(q) = after.strip_prefix('"') {
        let mut value = String::new();
        let mut chars = q.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => value.push(chars.next().ok_or(LinkError)?.1),
                '"' => return Ok((name.to_ascii_lowercase(), Some(value), &q[i + 1..])),
                c => value.push(c),
            }
        }
        Err(LinkError)
    } else {
        let end = after.find(|c: char| !tchar(c)).unwrap_or(after.len());
        if end == 0 {
            return Err(LinkError);
        }
        Ok((
            name.to_ascii_lowercase(),
            Some(after[..end].to_owned()),
            &after[end..],
        ))
    }
}

/// The `next` target across all `Link` header values (RFC 8288): URIs may
/// contain commas, `rel` holds a space-separated, case-insensitive list.
/// Malformed values and conflicting `next` targets are errors, so a caller
/// never mistakes them for the last page.
pub fn link_next(values: &[&str]) -> Result<Option<String>, LinkError> {
    let mut next: Option<String> = None;
    for value in values {
        let mut rest = value.trim();
        while !rest.is_empty() {
            let r = rest.trim_start().strip_prefix('<').ok_or(LinkError)?;
            let end = r.find('>').ok_or(LinkError)?;
            let target = &r[..end];
            // Every target is validated, whatever its relation.
            if !valid_target(target) {
                return Err(LinkError);
            }
            rest = &r[end + 1..];
            let mut is_next = false;
            loop {
                rest = rest.trim_start();
                if rest.is_empty() || rest.starts_with(',') {
                    break;
                }
                let (name, v, after) = link_param(rest.strip_prefix(';').ok_or(LinkError)?)?;
                rest = after;
                if name == "rel" {
                    // An empty or malformed relation list is an error, never
                    // "no next page".
                    let v = v.ok_or(LinkError)?;
                    let rels: Vec<&str> = v.split_whitespace().collect();
                    if rels.is_empty() || !rels.iter().all(|r| valid_relation(r)) {
                        return Err(LinkError);
                    }
                    is_next |= rels.iter().any(|r| r.eq_ignore_ascii_case("next"));
                }
            }
            if is_next {
                match &next {
                    Some(n) if n != target => return Err(LinkError),
                    _ => next = Some(target.to_owned()),
                }
            }
            rest = rest.trim_start();
            if let Some(r) = rest.strip_prefix(',') {
                rest = r.trim_start();
            }
        }
    }
    Ok(next)
}

/// All GitHub release pages, following same-origin `next` links. A result
/// that cannot be complete is a fetch failure, never a partial list.
async fn fetch_github(url: String, fetch: &dyn HttpFetch) -> UpstreamResult {
    let mut releases = Vec::new();
    let mut projection = Vec::new();
    let mut notes = Vec::new();
    let mut raw = Vec::new();
    let mut next = Some(url.clone());
    let mut pages = 0;
    while let Some(page_url) = next.take() {
        if pages == GITHUB_MAX_PAGES {
            return UpstreamResult::failed(url, ObsState::FetchFailed, "truncated", raw);
        }
        if !same_origin(&page_url, &url) {
            return UpstreamResult::failed(url, ObsState::FetchFailed, "cross_origin_next", raw);
        }
        pages += 1;
        let resp = match fetch
            .get(&page_url, github::ACCEPT, DEFAULT_MAX_BYTES)
            .await
        {
            Ok(r) => r,
            Err(e) => return UpstreamResult::failed(url, ObsState::FetchFailed, e.class(), raw),
        };
        if let Some((state, class)) = status_state(&resp) {
            return UpstreamResult::failed(url, state, &class, resp.body);
        }
        match github::parse(&resp.body) {
            Some((mut r, mut p, n)) => {
                releases.append(&mut r);
                projection.append(&mut p);
                // Pages run newest first.
                let room = NOTES_KEPT.saturating_sub(notes.len());
                notes.extend(n.into_iter().take(room));
            }
            None => return UpstreamResult::failed(url, ObsState::FetchFailed, "parse", resp.body),
        }
        next = match link_next(&resp.header_values("link")) {
            Ok(n) => n,
            Err(LinkError) => {
                return UpstreamResult::failed(
                    url,
                    ObsState::FetchFailed,
                    "pagination_unparsed",
                    raw,
                );
            }
        };
        raw.extend_from_slice(&resp.body);
        raw.push(b'\n');
    }
    // Failures above keep the raw pages; success stores the projection.
    let Ok(projection) = serde_json::to_vec(&projection) else {
        return UpstreamResult::failed(url, ObsState::FetchFailed, "parse", raw);
    };
    UpstreamResult {
        state: ObsState::Fetched,
        releases,
        target: url,
        error_class: None,
        raw: projection,
        notes,
    }
}

/// Fetches and parses one adapter's releases.
pub async fn fetch_upstream(
    adapter: &UpstreamAdapter,
    fetch: &dyn HttpFetch,
    ep: &Endpoints,
) -> UpstreamResult {
    let (url, accept, max_bytes) = match adapter {
        UpstreamAdapter::NpmRegistry { package } => {
            (npm::url(ep, package), npm::ACCEPT, npm::MAX_BYTES)
        }
        UpstreamAdapter::Pypi { package } => (
            pypi::url(ep, package),
            "application/json",
            DEFAULT_MAX_BYTES,
        ),
        UpstreamAdapter::GithubReleases { repo } => {
            (github::url(ep, repo), github::ACCEPT, DEFAULT_MAX_BYTES)
        }
        UpstreamAdapter::HttpJson { url, .. } => {
            (url.clone(), "application/json", DEFAULT_MAX_BYTES)
        }
    };
    if matches!(adapter, UpstreamAdapter::GithubReleases { .. }) {
        return fetch_github(url, fetch).await;
    }
    let resp = match fetch.get(&url, accept, max_bytes).await {
        Ok(r) => r,
        Err(e) => return UpstreamResult::failed(url, ObsState::FetchFailed, e.class(), Vec::new()),
    };
    if let Some((state, class)) = status_state(&resp) {
        return UpstreamResult::failed(url, state, &class, resp.body);
    }
    // npm evidence is the parser's projection; other adapters keep the body.
    let parsed = match adapter {
        UpstreamAdapter::NpmRegistry { .. } => npm::parse(&resp.body).map(|(r, p)| (r, Some(p))),
        UpstreamAdapter::Pypi { .. } => pypi::parse(&resp.body).map(|r| (r, None)),
        // Unreachable: GitHub is paged above.
        UpstreamAdapter::GithubReleases { .. } => {
            github::parse(&resp.body).map(|(r, _, _)| (r, None))
        }
        UpstreamAdapter::HttpJson { pointer, .. } => {
            http_json::parse(&resp.body, pointer).map(|r| (r, None))
        }
    };
    match parsed {
        Some((releases, projection)) => UpstreamResult {
            state: ObsState::Fetched,
            releases,
            target: url,
            error_class: None,
            raw: projection.unwrap_or(resp.body),
            notes: Vec::new(),
        },
        None => UpstreamResult::failed(url, ObsState::FetchFailed, "parse", resp.body),
    }
}
