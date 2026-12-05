//! The canonical form of a documentation resource (DESIGN 7.8): shared by
//! the backend that lists resources and the store that classifies them.

/// The longest canonical URL kept as a resource.
pub const URL_MAX: usize = 500;

/// Why a URL is not a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DocsError {
    #[error("not a URL")]
    NotAUrl,
    #[error("only https is fetched")]
    NotHttps,
    #[error("a URL with a user name or password is not fetched")]
    Credentials,
    #[error("a URL with a query is not fetched")]
    Query,
    #[error("only the standard https port is fetched")]
    Port,
    #[error("the host must be a public domain name, not an address or a local name")]
    Host,
    #[error("the URL is too long")]
    TooLong,
}

/// The canonical form of a documentation URL: `https://{host}{path}`, the
/// host lower-cased in its ASCII (punycode) form so a look-alike host shows
/// as what it is, the path normalized, no fragment. Refused: other
/// schemes, credentials (`https://github.com@evil.example/` names
/// `evil.example`), a query (it could carry data), another port, an
/// address or a single-label host such as `localhost`.
pub fn canonical(raw: &str) -> Result<String, DocsError> {
    let u = url::Url::parse(raw.trim()).map_err(|_| DocsError::NotAUrl)?;
    if u.scheme() != "https" {
        return Err(DocsError::NotHttps);
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(DocsError::Credentials);
    }
    if u.query().is_some() {
        return Err(DocsError::Query);
    }
    // `url` drops the scheme's default port.
    if u.port().is_some() {
        return Err(DocsError::Port);
    }
    // `url` gives a domain lower-cased, in its ASCII (punycode) form.
    let host = match u.host() {
        Some(url::Host::Domain(h)) => h.to_owned(),
        _ => return Err(DocsError::Host),
    };
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2
        || labels.iter().any(|l| l.is_empty())
        || host == "localhost"
        || host.ends_with(".localhost")
    {
        return Err(DocsError::Host);
    }
    let out = format!("https://{host}{}", u.path());
    if out.len() > URL_MAX {
        return Err(DocsError::TooLong);
    }
    Ok(out)
}

/// A repository field as a documentation URL: `git+https://…/x.git` is the
/// project page `https://…/x`.
pub fn repository(raw: &str) -> Result<String, DocsError> {
    let t = raw.trim();
    let t = t.strip_prefix("git+").unwrap_or(t);
    let t = t.strip_suffix(".git").unwrap_or(t);
    canonical(t)
}
