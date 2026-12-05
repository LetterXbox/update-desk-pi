//! The provider catalog, endpoint validation and Pi's `models.json`
//! (DESIGN 6.2, 6.3; PLAN Task 14).

use std::net::IpAddr;
use std::sync::LazyLock;

use serde::Deserialize;
use ud_secrets::EnvVarName;

/// The catalog source, compiled in.
const SOURCE: &str = include_str!("../../../providers/providers.toml");

/// Shown for an entry no gate run covered.
pub const NOT_VALIDATED: &str = "Not yet validated with this Pi version";

/// The key reference every `models.json` provider entry uses.
pub const MODELS_JSON_KEY: &str = "$UD_API_KEY";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseUrlPolicy {
    /// The provider's own address only.
    Fixed,
    /// The provider's address unless the owner gives another.
    OptionalOverride,
    /// The owner must give one (compatible endpoints).
    Required,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// The provider ID Pi is launched with.
    pub pi_provider: String,
    /// The environment variable the key is injected as.
    pub key_env: EnvVarName,
    pub base_url: BaseUrlPolicy,
    /// The provider's documented default base URL, canonical.
    pub default_base_url: Option<BaseUrl>,
    /// Pi's `api` value.
    pub api: String,
    /// Update Desk adds this provider entry to `models.json`.
    pub compatible: bool,
    /// What a key must start with, if anything.
    pub key_prefix: Option<String>,
    /// Why the entry cannot be selected, if it cannot.
    pub disabled: Option<String>,
}

impl Provider {
    pub fn enabled(&self) -> bool {
        self.disabled.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    /// The Pi version the catalog and its gate results are for.
    pub pi_version: String,
    pub providers: Vec<Provider>,
}

impl Catalog {
    pub fn get(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    pi_version: String,
    gate: Vec<GateRun>,
    #[serde(default)]
    gate_failed: Vec<GateFailure>,
    provider: Vec<ProviderSource>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GateRun {
    provider: String,
    api: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GateFailure {
    api: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderSource {
    id: String,
    name: String,
    pi_provider: String,
    key_env: String,
    base_url: BaseUrlPolicy,
    default_base_url: Option<String>,
    api: String,
    #[serde(default)]
    compatible: bool,
    key_prefix: Option<String>,
}

/// Parses a catalog source; every entry is checked.
pub fn parse_catalog(source: &str) -> Result<Catalog, String> {
    let s: Source = toml::from_str(source).map_err(|e| e.to_string())?;
    let mut providers = Vec::new();
    for p in s.provider {
        let key_env = EnvVarName::new(&p.key_env)
            .ok_or_else(|| format!("{}: bad key variable {:?}", p.id, p.key_env))?;
        let default_base_url = p
            .default_base_url
            .as_deref()
            .map(|u| validate_base_url(u).map_err(|e| format!("{}: {e}", p.id)))
            .transpose()?;
        if p.compatible != (p.base_url == BaseUrlPolicy::Required)
            || default_base_url.is_none() != p.compatible
        {
            return Err(format!(
                "{}: compatible entries need a base URL from the owner, built-in ones a default",
                p.id
            ));
        }
        if providers.iter().any(|q: &Provider| q.id == p.id) {
            return Err(format!("{}: duplicate entry", p.id));
        }
        let gate_id = if p.compatible {
            "compatible"
        } else {
            &p.pi_provider
        };
        let disabled = if s
            .gate
            .iter()
            .any(|g| g.provider == gate_id && g.api == p.api)
        {
            None
        } else {
            Some(
                s.gate_failed
                    .iter()
                    .find(|f| f.api == p.api)
                    .map_or(NOT_VALIDATED.to_owned(), |f| f.reason.clone()),
            )
        };
        providers.push(Provider {
            id: p.id,
            name: p.name,
            pi_provider: p.pi_provider,
            key_env,
            base_url: p.base_url,
            default_base_url,
            api: p.api,
            compatible: p.compatible,
            key_prefix: p.key_prefix,
            disabled,
        });
    }
    Ok(Catalog {
        pi_version: s.pi_version,
        providers,
    })
}

static CATALOG: LazyLock<Catalog> =
    LazyLock::new(|| parse_catalog(SOURCE).expect("the shipped provider catalog is valid"));

/// The shipped catalog.
pub fn catalog() -> &'static Catalog {
    &CATALOG
}

/// A validated, canonical base URL and the origin a key is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrl {
    pub canonical: String,
    pub origin: String,
    /// Plain `http` to a loopback address: allowed, with a warning.
    pub plain_http: bool,
}

/// Why a base URL was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlError {
    #[error("Enter the address as https://host/path")]
    Unparseable,
    #[error("The address must start with https:// (http:// only for 127.x.x.x or [::1])")]
    Scheme,
    #[error("The address must not contain a user name, password, query or fragment")]
    Extra,
    #[error("The address contains a character or escape that is not allowed")]
    Character,
    #[error("The address has an empty path segment")]
    EmptySegment,
    #[error("The address is too long")]
    TooLong,
}

/// Validates and canonicalizes a base URL (DESIGN 6.3): `https`, or
/// `http` for the literal loopback addresses only; host lower-cased and
/// IDNA-encoded, default port removed; no userinfo, query or fragment; no
/// dot or empty path segments, percent-encoded `/`, `\` or control
/// characters; no trailing slash.
pub fn validate_base_url(input: &str) -> Result<BaseUrl, UrlError> {
    let raw = input.trim_matches(|c: char| c == ' ' || c == '\t');
    if raw.len() > 2048 {
        return Err(UrlError::TooLong);
    }
    // The parser turns `\` into `/` and decodes nothing, so these are
    // checked on the text as given.
    if raw
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(UrlError::Character);
    }
    let bad_escape = raw.match_indices('%').any(|(i, _)| {
        raw.get(i + 1..i + 3)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .is_some_and(|b| b < 0x20 || b == 0x7f || b == b'/' || b == b'\\')
    });
    if bad_escape {
        return Err(UrlError::Character);
    }
    // Dot segments are removed by the parser; an empty one is refused, so
    // look before it normalizes anything.
    let after_scheme = raw.split_once("://").map_or(raw, |(_, r)| r);
    let path_part = after_scheme.find('/').map_or("", |i| &after_scheme[i..]);
    let path_only = path_part.split(['?', '#']).next().unwrap_or("");
    // One trailing slash is dropped below; two in a row anywhere, the end
    // included, are an empty segment (review P31-C9).
    if path_only.contains("//") {
        return Err(UrlError::EmptySegment);
    }
    let u = url::Url::parse(raw).map_err(|_| UrlError::Unparseable)?;
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(UrlError::Extra);
    }
    let plain_http = match u.scheme() {
        "https" => false,
        "http" => {
            let loopback = match u.host() {
                Some(url::Host::Ipv4(a)) => IpAddr::V4(a).is_loopback(),
                Some(url::Host::Ipv6(a)) => a.is_loopback(),
                _ => false,
            };
            if !loopback {
                return Err(UrlError::Scheme);
            }
            true
        }
        _ => return Err(UrlError::Scheme),
    };
    match u.host() {
        Some(url::Host::Domain("")) => return Err(UrlError::Unparseable),
        None => return Err(UrlError::Unparseable),
        _ => {}
    }
    let origin = u.origin().ascii_serialization();
    let path = u.path().trim_end_matches('/');
    Ok(BaseUrl {
        canonical: format!("{origin}{path}"),
        origin,
        plain_http,
    })
}

/// A model ID (DESIGN 6.1): `[A-Za-z0-9._:/@+-]{1,128}`, not starting
/// with `-`.
pub fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && !model.starts_with('-')
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/@+-".contains(&b))
}

/// Why a key cannot be used with a provider; checked on the typed input,
/// before it becomes a key.
pub fn key_input_refusal(p: &Provider, typed: &str) -> Option<String> {
    let prefix = p.key_prefix.as_deref()?;
    (!typed.trim().starts_with(prefix)).then(|| {
        format!(
            "{} keys start with {prefix}; Pi treats any other credential for this provider as a sign-in token",
            p.name
        )
    })
}

/// The settings a revision records for a provider and the owner's base
/// URL input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The canonical base URL the owner set, if any.
    pub base_url: Option<String>,
    pub origin: String,
    pub plain_http: bool,
}

/// Why the provider and base URL do not go together.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DestinationError {
    #[error("{0}")]
    Url(#[from] UrlError),
    #[error("This provider needs an API base URL")]
    Required,
    #[error("This provider's address cannot be changed")]
    Fixed,
}

/// The destination for `p` with the owner's base URL input (`None` or
/// empty for the provider's own).
pub fn destination(p: &Provider, input: Option<&str>) -> Result<Destination, DestinationError> {
    let given = input.map(str::trim).filter(|s| !s.is_empty());
    let own = |b: &BaseUrl| Destination {
        base_url: None,
        origin: b.origin.clone(),
        plain_http: b.plain_http,
    };
    match (p.base_url, given, &p.default_base_url) {
        (BaseUrlPolicy::Required, None, _) => Err(DestinationError::Required),
        (BaseUrlPolicy::Fixed, Some(_), _) => Err(DestinationError::Fixed),
        (_, Some(u), _) => {
            let b = validate_base_url(u)?;
            Ok(Destination {
                base_url: Some(b.canonical),
                origin: b.origin,
                plain_http: b.plain_http,
            })
        }
        (_, None, Some(d)) => Ok(own(d)),
        (_, None, None) => Err(DestinationError::Required),
    }
}

/// Pi's `models.json` for a revision (DESIGN 6.3): a compatible endpoint
/// adds its provider entry with `baseUrl`, `api`, `apiKey` (always
/// `"$UD_API_KEY"`) and the model; a built-in provider with an overridden
/// address gets only `baseUrl`. No `headers`, `oauth` or `compat`, and no
/// owner-entered text in a field Pi resolves as a command.
pub fn models_json(p: &Provider, base_url: Option<&str>, model: &str) -> String {
    let entry = if p.compatible {
        serde_json::json!({
            "baseUrl": base_url.unwrap_or_default(),
            "api": p.api,
            "apiKey": MODELS_JSON_KEY,
            "models": [{ "id": model }],
        })
    } else {
        match base_url {
            Some(u) => serde_json::json!({ "baseUrl": u }),
            None => return serde_json::json!({ "providers": {} }).to_string(),
        }
    };
    let mut providers = serde_json::Map::new();
    providers.insert(p.pi_provider.clone(), entry);
    serde_json::json!({ "providers": providers }).to_string()
}
