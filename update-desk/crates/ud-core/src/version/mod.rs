//! Version schemes, comparison and channel/pin eligibility (DESIGN 3.3).
//!
//! `compare` is strict: it never guesses. Normalising probe output (for
//! example stripping the `v` from `v22.19.0`) is the probe parser's job.

mod calver;
mod debian;
mod opaque;
mod pep440;
mod semver;

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    Semver,
    Pep440,
    Debian,
    Calver,
    DockerDigest,
    /// Equality only.
    Opaque,
}

impl Scheme {
    /// Whether two distinct versions can be ordered at all.
    pub fn is_ordered(self) -> bool {
        !matches!(self, Scheme::Opaque | Scheme::DockerDigest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VersionError {
    /// The value is kept for callers that show it to the owner; the
    /// message never repeats it, since a version read from a host may be
    /// anything (owner decision 53, review P244-C2).
    #[error("not a valid {scheme:?} version")]
    Invalid { scheme: Scheme, value: String },
    #[error("versions in this scheme are compared for equality only")]
    Unordered,
    #[error("invalid constraint: {0}")]
    Constraint(String),
}

fn invalid(scheme: Scheme, value: &str) -> VersionError {
    VersionError::Invalid {
        scheme,
        value: value.to_owned(),
    }
}

/// Validates `v` in `scheme`.
pub fn validate(scheme: Scheme, v: &str) -> Result<(), VersionError> {
    match scheme {
        Scheme::Semver => semver::parse(v).map(drop),
        Scheme::Pep440 => pep440::parse(v).map(drop),
        Scheme::Debian => debian::parse(v).map(drop),
        Scheme::Calver => calver::parse(v).map(drop),
        Scheme::DockerDigest => opaque::validate_digest(v),
        Scheme::Opaque => opaque::validate(v),
    }
}

/// Orders two versions. Unordered schemes return `Ok(Equal)` for identical
/// strings and `Err(Unordered)` otherwise.
pub fn compare(scheme: Scheme, a: &str, b: &str) -> Result<Ordering, VersionError> {
    match scheme {
        // Build metadata does not affect precedence (SemVer 2.0.0 §10).
        Scheme::Semver => Ok(semver::parse(a)?.cmp_precedence(&semver::parse(b)?)),
        Scheme::Pep440 => Ok(pep440::parse(a)?.cmp(&pep440::parse(b)?)),
        Scheme::Debian => Ok(debian::compare(&debian::parse(a)?, &debian::parse(b)?)),
        Scheme::Calver => Ok(calver::compare(&calver::parse(a)?, &calver::parse(b)?)),
        Scheme::DockerDigest | Scheme::Opaque => {
            validate(scheme, a)?;
            validate(scheme, b)?;
            if a == b {
                Ok(Ordering::Equal)
            } else {
                Err(VersionError::Unordered)
            }
        }
    }
}

/// Whether going from `from` to `to` is a major-version change (DESIGN 4.3
/// gate 3): the first release component changes (for SemVer `0.y`, the
/// minor one). Schemes without a defined major component (Debian, CalVer,
/// digests, opaque) never report one; unparsable versions do not either.
pub fn is_major_bump(scheme: Scheme, from: &str, to: &str) -> bool {
    match scheme {
        Scheme::Semver => match (semver::parse(from), semver::parse(to)) {
            (Ok(a), Ok(b)) => a.major != b.major || (a.major == 0 && a.minor != b.minor),
            _ => false,
        },
        Scheme::Pep440 => match (pep440::parse(from), pep440::parse(to)) {
            (Ok(a), Ok(b)) => a.release().first() != b.release().first(),
            _ => false,
        },
        Scheme::Debian | Scheme::Calver | Scheme::DockerDigest | Scheme::Opaque => false,
    }
}

/// Whether the version string itself marks a prerelease.
pub fn is_prerelease(scheme: Scheme, v: &str) -> bool {
    match scheme {
        Scheme::Semver => semver::parse(v).is_ok_and(|p| !p.pre.is_empty()),
        Scheme::Pep440 => pep440::parse(v).is_ok_and(|p| p.any_prerelease()),
        Scheme::Debian => debian::parse(v).is_ok_and(|p| p.upstream.contains('~')),
        Scheme::Calver | Scheme::DockerDigest | Scheme::Opaque => false,
    }
}

/// Which releases a record follows. Channel filters run before comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Channel {
    /// Releases that are not prereleases.
    Stable,
    /// Every release, prereleases included.
    Any,
    /// Releases carrying a source-defined tag (for example an npm dist-tag).
    Tag(String),
}

impl FromStr for Channel {
    type Err = VersionError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "stable" => Ok(Channel::Stable),
            "any" => Ok(Channel::Any),
            t if !t.is_empty()
                && t.len() <= 64
                && !t.starts_with(['-', '.'])
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) =>
            {
                Ok(Channel::Tag(t.to_owned()))
            }
            _ => Err(VersionError::Constraint(format!("invalid channel {s:?}"))),
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Channel::Stable => f.write_str("stable"),
            Channel::Any => f.write_str("any"),
            Channel::Tag(t) => f.write_str(t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
    Ne,
}

/// A pin: comma-separated comparators that must all hold, for example
/// `>=3, <4`. Semver bounds may be partial (`4` means `4.0.0`). A semver
/// upper bound `<X.Y.Z` also excludes prereleases of `X.Y.Z` itself, so
/// `4.0.0-rc.1` is outside `<4`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint {
    scheme: Scheme,
    source: String,
    comparators: Vec<(Op, String)>,
}

impl Constraint {
    pub fn parse(scheme: Scheme, s: &str) -> Result<Self, VersionError> {
        let err = |m: &str| VersionError::Constraint(format!("{m} in {s:?}"));
        let mut comparators = Vec::new();
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() {
                return Err(err("empty comparator"));
            }
            let (op, rest) = [
                (">=", Op::Ge),
                ("<=", Op::Le),
                ("==", Op::Eq),
                ("!=", Op::Ne),
                (">", Op::Gt),
                ("<", Op::Lt),
                ("=", Op::Eq),
            ]
            .iter()
            .find_map(|(p, op)| part.strip_prefix(p).map(|r| (*op, r.trim())))
            .ok_or_else(|| err("missing operator"))?;
            let bound = if scheme == Scheme::Semver {
                semver::pad(rest)
            } else {
                rest.to_owned()
            };
            validate(scheme, &bound).map_err(|_| err("invalid bound"))?;
            if !scheme.is_ordered() && !matches!(op, Op::Eq | Op::Ne) {
                return Err(err("ordering comparator on an unordered scheme"));
            }
            comparators.push((op, bound));
        }
        Ok(Constraint {
            scheme,
            source: s.trim().to_owned(),
            comparators,
        })
    }

    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    pub fn as_str(&self) -> &str {
        &self.source
    }

    pub fn matches(&self, v: &str) -> Result<bool, VersionError> {
        for (op, bound) in &self.comparators {
            let ok = if self.scheme.is_ordered() {
                let ord = compare(self.scheme, v, bound)?;
                match op {
                    Op::Ge => ord.is_ge(),
                    Op::Gt => ord.is_gt(),
                    Op::Le => ord.is_le(),
                    Op::Lt => {
                        ord.is_lt()
                            && !(self.scheme == Scheme::Semver
                                && semver::is_prerelease_of(v, bound))
                    }
                    Op::Eq => ord.is_eq(),
                    Op::Ne => ord.is_ne(),
                }
            } else {
                validate(self.scheme, v)?;
                match op {
                    Op::Eq => v == bound,
                    Op::Ne => v != bound,
                    _ => return Err(VersionError::Unordered),
                }
            };
            if !ok {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// One upstream release as an adapter reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    /// Source-defined tags such as npm dist-tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Set when the source marks the release as a prerelease even if the
    /// version string does not (for example a GitHub prerelease flag).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prerelease: bool,
    /// Yanked or withdrawn releases are never candidates.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yanked: bool,
}

impl Release {
    pub fn new(version: &str) -> Self {
        Release {
            version: version.to_owned(),
            ..Default::default()
        }
    }
}

/// Latest upstream and latest eligible versions for one record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Eligible {
    /// Greatest release in the channel, ignoring the pin.
    pub latest_upstream: Option<String>,
    /// Greatest release in the channel that satisfies the pin.
    pub latest_eligible: Option<String>,
    /// The latest upstream release does not satisfy the pin.
    pub outside_pin: bool,
    /// Releases skipped because their version did not parse.
    pub unparsed: usize,
}

pub fn eligible(
    scheme: Scheme,
    channel: &Channel,
    constraint: Option<&Constraint>,
    releases: &[Release],
) -> Eligible {
    let mut out = Eligible::default();
    if scheme == Scheme::Opaque {
        return out;
    }
    let mut in_channel: Vec<&str> = Vec::new();
    for r in releases.iter().filter(|r| !r.yanked) {
        if validate(scheme, &r.version).is_err() {
            out.unparsed += 1;
            continue;
        }
        let pre = r.prerelease || is_prerelease(scheme, &r.version);
        let keep = match channel {
            Channel::Stable => !pre,
            Channel::Any => true,
            Channel::Tag(t) => r.tags.iter().any(|x| x == t),
        };
        if keep {
            in_channel.push(&r.version);
        }
    }
    if scheme == Scheme::DockerDigest {
        // Equality only: a channel names exactly one digest, or none.
        in_channel.sort_unstable();
        in_channel.dedup();
        if let [d] = in_channel.as_slice() {
            let ok = constraint.is_none_or(|c| c.matches(d).unwrap_or(false));
            out.latest_upstream = Some((*d).to_owned());
            out.latest_eligible = ok.then(|| (*d).to_owned());
            out.outside_pin = !ok;
        }
        return out;
    }
    let max = |vs: &mut dyn Iterator<Item = &str>| -> Option<String> {
        vs.fold(None::<&str>, |best, v| match best {
            Some(b) if compare(scheme, v, b).is_ok_and(|o| o.is_le()) => Some(b),
            _ => Some(v),
        })
        .map(str::to_owned)
    };
    out.latest_upstream = max(&mut in_channel.iter().copied());
    out.latest_eligible = match constraint {
        None => out.latest_upstream.clone(),
        Some(c) => max(&mut in_channel
            .iter()
            .copied()
            .filter(|v| c.matches(v).unwrap_or(false))),
    };
    out.outside_pin = match (constraint, &out.latest_upstream) {
        (Some(c), Some(u)) => !c.matches(u).unwrap_or(false),
        _ => false,
    };
    out
}
