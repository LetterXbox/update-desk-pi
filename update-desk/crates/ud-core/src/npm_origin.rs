//! The account npm method's origin guarantee (DESIGN 15.2.2, 15.2.3): an
//! owner-attested registry. npm keeps no installation record for a global
//! prefix, so the origin is unresolved until the owner approves the registry
//! the account's configuration names for the package's scope.

use serde::{Deserialize, Serialize};

/// An approved npm origin, as the click freezes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmOrigin {
    pub package: String,
    /// The registry the account's configuration names for the package's
    /// scope, with one trailing `/`.
    pub registry: String,
    /// The owner's approval of that registry (DESIGN 15.2.3), as the click
    /// freezes it; `None` in an observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<crate::approval::Frozen>,
}

/// The npm configuration key that names `package`'s registry: its scope's
/// (`@scope:registry`) or the default.
pub fn registry_key(package: &str) -> String {
    match package.strip_prefix('@').and_then(|p| p.split_once('/')) {
        Some((scope, _)) => format!("@{scope}:registry"),
        None => "registry".to_owned(),
    }
}

/// What an `npm config get` answer for a registry key names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryAnswer {
    /// The key is not set (`undefined`, or nothing).
    Unset,
    /// An HTTP or HTTPS registry, as parsed, with one trailing `/`.
    Registry(String),
    /// A value the desk does not take as a registry: not an HTTP or HTTPS
    /// URL with a host, or one carrying credentials, a query or a fragment.
    /// The value itself is never kept.
    Invalid,
}

/// `raw`, an `npm config get` answer for a registry key.
pub fn registry_answer(raw: &str) -> RegistryAnswer {
    let r = raw.trim();
    if r.is_empty() || r == "undefined" {
        return RegistryAnswer::Unset;
    }
    if !r.bytes().all(|b| b.is_ascii_graphic()) {
        return RegistryAnswer::Invalid;
    }
    let Ok(u) = url::Url::parse(r) else {
        return RegistryAnswer::Invalid;
    };
    let fine = matches!(u.scheme(), "http" | "https")
        && u.host_str().is_some_and(|h| !h.is_empty())
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none();
    if !fine {
        return RegistryAnswer::Invalid;
    }
    let s = u.as_str();
    RegistryAnswer::Registry(format!("{}/", s.trim_end_matches('/')))
}

/// `raw` as a registry URL with one trailing `/`, or `None` when it names
/// none or one the desk does not take ([`registry_answer`]).
pub fn registry_of(raw: &str) -> Option<String> {
    match registry_answer(raw) {
        RegistryAnswer::Registry(r) => Some(r),
        RegistryAnswer::Unset | RegistryAnswer::Invalid => None,
    }
}

/// Why `package`'s origin, read as `registry`, is unresolved: no owner
/// approval of it exists (DESIGN 15.2.3).
pub fn unapproved(package: &str, registry: Option<&str>) -> String {
    match registry {
        Some(r) => format!("the registry {r} for {package} is not approved on the card"),
        None => format!("the account's npm configuration names no registry for {package}"),
    }
}
