//! Documentation lookup (DESIGN 7.8; PLAN Task 20b Part 2): the canonical
//! form of a documentation resource, the address policy of its fetches,
//! and the text of a fetched page.
//!
//! The model never composes a URL: it names a resource the backend listed
//! from structured extraction, upstream metadata or the owner. A resource
//! is a canonical `https` URL with an exact host and no query; a fetch is
//! one GET that follows no redirect and reaches only public addresses.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::fetch::HttpResponse;

pub use ud_core::resource_url::{DocsError, URL_MAX, canonical, repository};

/// Where a redirect from `base` points, in canonical form: `Location` is
/// the server's, so it is resolved against the request and checked like
/// any resource; `None` if it is not one.
pub fn moved_to(base: &str, location: &str) -> Option<String> {
    let base = url::Url::parse(base).ok()?;
    let to = base.join(location.trim()).ok()?;
    canonical(to.as_str()).ok()
}

/// Whether `ip` is a public unicast address. A documentation page from a
/// package's metadata must not reach the owner's network and from there
/// the model provider. IPv4: not loopback, private, link-local, shared
/// (100.64/10), multicast, broadcast, unspecified, documentation,
/// benchmarking, protocol assignments, the 6to4 relay or reserved. IPv6
/// (review P68-C1): only global unicast (`2000::/3`), less its
/// special-purpose blocks: IETF protocol assignments `2001::/23` (Teredo,
/// benchmarking and others), documentation `2001:db8::/32` and `3fff::/20`,
/// and 6to4 `2002::/16`. An IPv4 address carried in IPv6 (`::ffff:a.b.c.d`)
/// is judged as that IPv4 address.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => public_v4(a),
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return public_v4(v4);
            }
            let s = a.segments();
            (s[0] & 0xe000) == 0x2000
                && !((s[0] == 0x2001 && s[1] < 0x0200)
                    || (s[0] == 0x2001 && s[1] == 0x0db8)
                    || s[0] == 0x2002
                    || (s[0] == 0x3fff && s[1] < 0x1000))
        }
    }
}

fn public_v4(a: Ipv4Addr) -> bool {
    let o = a.octets();
    !(a.is_unspecified()
        || a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_multicast()
        || a.is_broadcast()
        || a.is_documentation()
        || o[0] == 0
        // Shared address space 100.64/10.
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        // IETF protocol assignments 192.0.0/24, the 6to4 relay
        // 192.88.99/24, benchmarking 198.18/15.
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        // Reserved 240/4.
        || o[0] >= 240)
}

/// Resolves names to their public addresses only, so a fetch cannot be
/// sent to the owner's network by a name that resolves there, whenever it
/// resolves (the connection uses these addresses).
#[derive(Debug, Clone, Copy)]
pub struct PublicResolver {
    /// Tests reach a loopback server; never set in the application.
    pub allow_private: bool,
}

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let allow = self.allow_private;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| allow || is_public(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err("the name has no public address".into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(addrs)
        })
    }
}

/// Why a fetched page is not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PageError {
    #[error("the page is not text")]
    NotText,
}

/// A fetched page's text: HTML with its scripts, styles and tags removed
/// and a few entities decoded, or plain text and Markdown as they are.
/// This is a reading aid, not sanitizing: the text stays untrusted.
pub fn page_text(r: &HttpResponse) -> Result<String, PageError> {
    let ct = r
        .header("content-type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let text = String::from_utf8_lossy(&r.body);
    match ct.as_str() {
        "text/html" | "application/xhtml+xml" => Ok(html_text(&text)),
        "text/plain" | "text/markdown" | "text/x-markdown" => Ok(text.into_owned()),
        _ => Err(PageError::NotText),
    }
}

/// Text of an HTML page, in one pass: elements whose content is not text
/// (`script`, `style`, `noscript`, `svg`, `template`) are dropped whole,
/// other tags become breaks, and runs of blank space are collapsed.
fn html_text(html: &str) -> String {
    const SKIP: &[&str] = &["script", "style", "noscript", "svg", "template"];
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < html.len() {
        let Some(off) = html[i..].find('<') else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..i + off]);
        i += off;
        let Some(end) = html[i..].find('>') else {
            break;
        };
        let tag = &lower[i + 1..i + end];
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        i += end + 1;
        if SKIP.contains(&name.as_str()) && !tag.ends_with('/') {
            let close = format!("</{name}");
            match lower[i..].find(&close) {
                Some(c) => {
                    i += c;
                    i += lower[i..].find('>').map_or(lower.len() - i, |e| e + 1);
                }
                None => break,
            }
        }
        out.push('\n');
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut text = String::with_capacity(decoded.len());
    let mut blank = 0;
    for line in decoded.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(&l);
        text.push('\n');
    }
    text.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_forms() {
        assert_eq!(
            canonical("HTTPS://Docs.Example.ORG:443/a/../guide#intro").as_deref(),
            Ok("https://docs.example.org/guide")
        );
        assert_eq!(
            canonical("https://example.org").as_deref(),
            Ok("https://example.org/")
        );
        assert_eq!(
            canonical("https://bücher.example/x").as_deref(),
            Ok("https://xn--bcher-kva.example/x")
        );
        assert_eq!(
            repository("git+https://github.com/example/cli.git").as_deref(),
            Ok("https://github.com/example/cli")
        );
        for (raw, e) in [
            ("http://example.org/", DocsError::NotHttps),
            ("git://github.com/x/y", DocsError::NotHttps),
            ("https://github.com@evil.example/", DocsError::Credentials),
            ("https://u:p@example.org/", DocsError::Credentials),
            ("https://example.org/?q=1", DocsError::Query),
            ("https://example.org/?", DocsError::Query),
            ("https://example.org:8443/", DocsError::Port),
            ("https://127.0.0.1/", DocsError::Host),
            ("https://[::1]/", DocsError::Host),
            ("https://localhost/", DocsError::Host),
            ("https://intranet/", DocsError::Host),
            ("https://example.org./", DocsError::Host),
            ("not a url", DocsError::NotAUrl),
        ] {
            assert_eq!(canonical(raw), Err(e), "{raw}");
        }
        let long = format!("https://example.org/{}", "a".repeat(URL_MAX));
        assert_eq!(canonical(&long), Err(DocsError::TooLong));
    }

    #[test]
    fn redirect_targets_resolved_and_checked() {
        let base = "https://docs.example.org/v1/guide";
        assert_eq!(
            moved_to(base, "/v2/guide").as_deref(),
            Some("https://docs.example.org/v2/guide")
        );
        assert_eq!(
            moved_to(base, "intro").as_deref(),
            Some("https://docs.example.org/v1/intro")
        );
        assert_eq!(moved_to(base, "http://evil.example/"), None);
        assert_eq!(moved_to(base, "https://192.0.2.1/"), None);
        assert_eq!(moved_to(base, "/login?next=1"), None);
    }

    /// Boundaries on both sides of every block (review P68-C1).
    #[test]
    fn only_public_addresses() {
        let table = [
            // IPv4.
            ("0.255.255.255", false),
            ("1.0.0.0", true),
            ("9.255.255.255", true),
            ("10.0.0.0", false),
            ("10.255.255.255", false),
            ("11.0.0.0", true),
            ("100.63.255.255", true),
            ("100.64.0.0", false),
            ("100.127.255.255", false),
            ("100.128.0.0", true),
            ("126.255.255.255", true),
            ("127.0.0.1", false),
            ("128.0.0.0", true),
            ("169.253.255.255", true),
            ("169.254.169.254", false),
            ("169.255.0.0", true),
            ("172.15.255.255", true),
            ("172.16.0.0", false),
            ("172.31.255.255", false),
            ("172.32.0.0", true),
            ("192.0.0.1", false),
            ("192.0.1.0", true),
            ("192.0.2.1", false),
            ("192.88.99.1", false),
            ("192.167.255.255", true),
            ("192.168.0.10", false),
            ("192.169.0.0", true),
            ("198.17.255.255", true),
            ("198.18.0.0", false),
            ("198.19.255.255", false),
            ("198.20.0.0", true),
            ("198.51.100.1", false),
            ("203.0.113.1", false),
            ("223.255.255.255", true),
            ("224.0.0.1", false),
            ("239.255.255.255", false),
            ("240.0.0.1", false),
            ("255.255.255.255", false),
            ("93.184.216.34", true),
            // IPv6 outside 2000::/3.
            ("::", false),
            ("::1", false),
            ("::a00:1", false),
            ("64:ff9b::a00:1", false),
            ("100::1", false),
            ("1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", false),
            ("4000::1", false),
            ("fc00::1", false),
            ("fd12::1", false),
            ("fe80::1", false),
            ("fec0::1", false),
            ("ff02::1", false),
            // Inside 2000::/3.
            ("2000::1", true),
            ("2001::1", false),
            ("2001:2::1", false),
            ("2001:1ff:ffff::1", false),
            ("2001:200::1", true),
            ("2001:db7:ffff::1", true),
            ("2001:db8::1", false),
            ("2001:db9::1", true),
            ("2001:4860:4860::8888", true),
            ("2002::1", false),
            ("2002:c0a8:101::1", false),
            ("2003::1", true),
            ("2606:4700::1111", true),
            ("3ffe:ffff::1", true),
            ("3fff::1", false),
            ("3fff:fff:ffff::1", false),
            ("3fff:1000::1", true),
            // IPv4 carried in IPv6: judged as IPv4.
            ("::ffff:192.168.0.1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:8.8.8.8", true),
        ];
        for (a, public) in table {
            assert_eq!(is_public(a.parse().unwrap()), public, "{a}");
        }
    }

    #[test]
    fn page_text_from_html_and_text_only() {
        let r = |ct: &str, body: &str| HttpResponse {
            status: 200,
            headers: vec![("content-type".into(), ct.into())],
            body: body.as_bytes().to_vec(),
        };
        let html = "<html><head><style>p{x}</style><script>steal()</script></head><body><h1>Update</h1><p>Run <code>tool upgrade</code> &amp; restart.</p><SCRIPT type=x>more()</SCRIPT></body></html>";
        let t = page_text(&r("text/html; charset=utf-8", html)).unwrap();
        assert_eq!(t, "Update\n\nRun\ntool upgrade\n& restart.");
        assert!(!t.contains("steal") && !t.contains("more()") && !t.contains("p{x}"));
        assert_eq!(
            page_text(&r("text/markdown", "# Upgrade\n")).as_deref(),
            Ok("# Upgrade\n")
        );
        assert_eq!(
            page_text(&r("application/octet-stream", "x")),
            Err(PageError::NotText)
        );
        assert_eq!(page_text(&r("", "x")), Err(PageError::NotText));
    }
}
