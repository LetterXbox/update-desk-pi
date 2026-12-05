use super::{Scheme, VersionError, invalid};

pub(super) fn parse(v: &str) -> Result<semver::Version, VersionError> {
    semver::Version::parse(v).map_err(|_| invalid(Scheme::Semver, v))
}

/// Pads a partial bound: `4` → `4.0.0`, `4.1` → `4.1.0`.
pub(super) fn pad(v: &str) -> String {
    let core_end = v.find(['-', '+']).unwrap_or(v.len());
    let dots = v[..core_end].matches('.').count();
    let mut s = v[..core_end].to_owned();
    for _ in dots..2 {
        s.push_str(".0");
    }
    s.push_str(&v[core_end..]);
    s
}

/// `v` is a prerelease of the release `bound` (same major.minor.patch, and
/// `bound` itself is not a prerelease).
pub(super) fn is_prerelease_of(v: &str, bound: &str) -> bool {
    match (parse(v), parse(bound)) {
        (Ok(v), Ok(b)) => {
            b.pre.is_empty()
                && !v.pre.is_empty()
                && (v.major, v.minor, v.patch) == (b.major, b.minor, b.patch)
        }
        _ => false,
    }
}
