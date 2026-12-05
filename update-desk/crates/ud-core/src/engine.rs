//! Node engine requirements (owner decision 16; DESIGN 4.2): whether the
//! Node a step's npm runs on satisfies a package's `engines.node`.
//!
//! The requirement is read with node-semver's grammar and desugaring
//! (strict mode, prereleases excluded), implemented here rather than
//! translated to Cargo's requirement syntax, whose rules differ (review
//! P21-C1). Anything outside the grammar is unreadable, and an unreadable
//! requirement is never satisfied.

use semver::{BuildMetadata, Prerelease, Version};

/// node-semver's limit on a range's length.
const MAX_LENGTH: usize = 256;

/// node-semver's numeric limit (`Number.MAX_SAFE_INTEGER`). A version
/// component above it is invalid there, and so is a bound desugared past
/// it (review P22-C1).
const MAX_SAFE: u64 = 9_007_199_254_740_991;

/// Whether node-semver reads `v` exactly as `semver` compares it: numeric
/// components within its limit, and numeric prerelease identifiers below
/// it (above, node-semver compares them as text). Anything else is
/// unreadable here rather than compared differently.
fn within_limits(v: &Version) -> bool {
    [v.major, v.minor, v.patch].iter().all(|n| *n <= MAX_SAFE)
        && v.pre.split('.').all(|id| {
            id.is_empty()
                || !id.bytes().all(|b| b.is_ascii_digit())
                || (id.len() <= 16 && id.parse::<u64>().is_ok_and(|n| n < MAX_SAFE))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
}

/// A partial version: `*`, `1`, `1.2` or `1.2.3[-pre]`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Partial {
    Any,
    Major(u64),
    Minor(u64, u64),
    Full(Version),
}

/// What one comparator set (an `||` alternative) desugars to.
enum Set {
    Comparators(Vec<(Op, Version)>),
    /// `>*` or `<*`: nothing satisfies it.
    Nothing,
}

fn unreadable(requirement: &str) -> String {
    format!("unreadable engine requirement {requirement:?}")
}

fn ver(major: u64, minor: u64, patch: u64, pre: &str) -> Version {
    Version {
        major,
        minor,
        patch,
        pre: if pre.is_empty() {
            Prerelease::EMPTY
        } else {
            Prerelease::new(pre).expect("static prerelease")
        },
        build: BuildMetadata::EMPTY,
    }
}

/// A numeric identifier: `0` or no leading zero, within node-semver's
/// safe-integer limit.
fn number(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse::<u64>().ok().filter(|n| *n <= MAX_SAFE)
}

fn partial(s: &str) -> Option<Partial> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let wild = |p: &str| matches!(p, "x" | "X" | "*");
    // The qualifier (`-pre`, `+build`) belongs to a full version only.
    let (core, qualified) = match s.find(['-', '+']) {
        Some(i) => (&s[..i], true),
        None => (s, false),
    };
    let parts: Vec<&str> = core.split('.').collect();
    match parts.as_slice() {
        [a] if wild(a) && !qualified => Some(Partial::Any),
        [a] if !qualified => Some(Partial::Major(number(a)?)),
        [a, b] if wild(a) && wild(b) && !qualified => Some(Partial::Any),
        [a, b] if wild(b) && !qualified => Some(Partial::Major(number(a)?)),
        [a, b] if !qualified => Some(Partial::Minor(number(a)?, number(b)?)),
        [a, b, c] if wild(a) && wild(b) && wild(c) && !qualified => Some(Partial::Any),
        [a, b, c] if wild(b) && wild(c) && !qualified => Some(Partial::Major(number(a)?)),
        [a, b, c] if wild(c) && !qualified => Some(Partial::Minor(number(a)?, number(b)?)),
        [a, b, c] => {
            number(a)?;
            number(b)?;
            number(c)?;
            let mut v = Version::parse(s).ok()?;
            v.build = BuildMetadata::EMPTY;
            within_limits(&v).then_some(Partial::Full(v))
        }
        _ => None,
    }
}

/// `n + 1`, if node-semver could still hold it.
fn next(n: u64) -> Option<u64> {
    n.checked_add(1).filter(|n| *n <= MAX_SAFE)
}

/// The lower bound a partial starts at (`>=` form).
fn lower(p: &Partial) -> Option<Version> {
    Some(match p {
        Partial::Any => return None,
        Partial::Major(m) => ver(*m, 0, 0, ""),
        Partial::Minor(m, n) => ver(*m, *n, 0, ""),
        Partial::Full(v) => v.clone(),
    })
}

/// The exclusive upper bound just above a partial (`<` form, `-0`).
fn above(p: &Partial) -> Option<Option<Version>> {
    Some(match p {
        Partial::Any | Partial::Full(_) => None,
        Partial::Major(m) => Some(ver(next(*m)?, 0, 0, "0")),
        Partial::Minor(m, n) => Some(ver(*m, next(*n)?, 0, "0")),
    })
}

/// One comparator token desugared as node-semver does
/// (`replaceXRange`, `replaceTilde`, `replaceCaret`).
fn comparator(token: &str, out: &mut Vec<(Op, Version)>) -> Option<bool> {
    let (op, rest) = ["~>", ">=", "<=", ">", "<", "~", "^", "="]
        .iter()
        .find_map(|op| token.strip_prefix(op).map(|r| (*op, r)))
        .unwrap_or(("", token));
    let p = partial(rest)?;
    let push = |out: &mut Vec<(Op, Version)>, o: Op, v: Option<Version>| {
        if let Some(v) = v {
            out.push((o, v));
        }
    };
    match (op, &p) {
        ("" | "=", Partial::Full(v)) => out.push((Op::Eq, v.clone())),
        ("" | "=" | "~" | "~>", _) => {
            push(out, Op::Ge, lower(&p));
            match &p {
                Partial::Full(v) => out.push((Op::Lt, ver(v.major, next(v.minor)?, 0, "0"))),
                _ => push(out, Op::Lt, above(&p)?),
            }
        }
        (">", Partial::Any) | ("<", Partial::Any) => return Some(false),
        (">", Partial::Full(v)) => out.push((Op::Gt, v.clone())),
        (">", Partial::Major(m)) => out.push((Op::Ge, ver(next(*m)?, 0, 0, ""))),
        (">", Partial::Minor(m, n)) => out.push((Op::Ge, ver(*m, next(*n)?, 0, ""))),
        (">=", _) => push(out, Op::Ge, lower(&p)),
        ("<", Partial::Full(v)) => out.push((Op::Lt, v.clone())),
        ("<", _) => push(
            out,
            Op::Lt,
            lower(&p).map(|mut v| {
                v.pre = Prerelease::new("0").expect("static prerelease");
                v
            }),
        ),
        ("<=", Partial::Full(v)) => out.push((Op::Le, v.clone())),
        ("<=", _) => push(out, Op::Lt, above(&p)?),
        ("^", Partial::Any) => {}
        ("^", Partial::Major(m)) => {
            out.push((Op::Ge, ver(*m, 0, 0, "")));
            out.push((Op::Lt, ver(next(*m)?, 0, 0, "0")));
        }
        ("^", Partial::Minor(m, n)) => {
            out.push((Op::Ge, ver(*m, *n, 0, "")));
            let hi = if *m == 0 {
                ver(0, next(*n)?, 0, "0")
            } else {
                ver(next(*m)?, 0, 0, "0")
            };
            out.push((Op::Lt, hi));
        }
        ("^", Partial::Full(v)) => {
            out.push((Op::Ge, v.clone()));
            let hi = if v.major > 0 {
                ver(next(v.major)?, 0, 0, "0")
            } else if v.minor > 0 {
                ver(0, next(v.minor)?, 0, "0")
            } else {
                ver(0, 0, next(v.patch)?, "0")
            };
            out.push((Op::Lt, hi));
        }
        _ => return None,
    }
    Some(true)
}

/// One `||` alternative.
fn set(alt: &str) -> Option<Set> {
    // `>= 14` → `>=14`, `~ 1.2` → `~1.2`, as node-semver trims them.
    let mut s = String::new();
    let mut chars = alt.trim().chars().peekable();
    while let Some(c) = chars.next() {
        s.push(c);
        if "<>=~^".contains(c) && !chars.peek().is_some_and(|n| "<>=~^".contains(*n)) {
            while chars.peek().is_some_and(|n| *n == ' ') {
                chars.next();
            }
        }
    }
    let tokens: Vec<&str> = s.split(' ').filter(|t| !t.is_empty()).collect();
    let mut out = Vec::new();
    match tokens.as_slice() {
        [] => {}
        [a, "-", b] => {
            let (a, b) = (partial(a)?, partial(b)?);
            if let Some(lo) = lower(&a) {
                out.push((Op::Ge, lo));
            }
            match &b {
                Partial::Full(v) => out.push((Op::Le, v.clone())),
                _ => {
                    if let Some(hi) = above(&b)? {
                        out.push((Op::Lt, hi));
                    }
                }
            }
        }
        t => {
            // Every token is read, even after one that matches nothing.
            let mut possible = true;
            for token in t {
                possible &= comparator(token, &mut out)?;
            }
            if !possible {
                return Some(Set::Nothing);
            }
        }
    }
    // node-semver's `replaceGTE0`: `>=0.0.0` is "any".
    out.retain(|(op, v)| !(*op == Op::Ge && *v == ver(0, 0, 0, "")));
    Some(Set::Comparators(out))
}

fn test(op: Op, bound: &Version, v: &Version) -> bool {
    match op {
        Op::Gt => v > bound,
        Op::Ge => v >= bound,
        Op::Lt => v < bound,
        Op::Le => v <= bound,
        Op::Eq => v == bound,
    }
}

fn satisfies(set: &[(Op, Version)], v: &Version) -> bool {
    if !set.iter().all(|(op, b)| test(*op, b, v)) {
        return false;
    }
    // A prerelease satisfies only a set naming a prerelease of the same
    // version (node-semver without `includePrerelease`).
    v.pre.is_empty()
        || set.iter().any(|(_, b)| {
            !b.pre.is_empty() && (b.major, b.minor, b.patch) == (v.major, v.minor, v.patch)
        })
}

/// Whether Node `version` (e.g. `20.19.2` or `v20.19.2`) satisfies the npm
/// range `requirement`. `Err` when either cannot be read.
pub fn node_satisfies(requirement: &str, version: &str) -> Result<bool, String> {
    // node-semver refuses a version longer than its range limit too
    // (review P23-C1).
    if version.len() > MAX_LENGTH {
        return Err(format!("unreadable Node version {version:?}"));
    }
    let mut v = Version::parse(version.strip_prefix('v').unwrap_or(version))
        .ok()
        .filter(within_limits)
        .ok_or_else(|| format!("unreadable Node version {version:?}"))?;
    v.build = BuildMetadata::EMPTY;
    if requirement.len() > MAX_LENGTH || requirement.chars().any(|c| c.is_whitespace() && c != ' ')
    {
        return Err(unreadable(requirement));
    }
    // Every alternative is read, so a garbled one is never skipped.
    let sets = requirement
        .split("||")
        .map(set)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| unreadable(requirement))?;
    let sets: Vec<Vec<(Op, Version)>> = sets
        .into_iter()
        .filter_map(|s| match s {
            Set::Comparators(c) => Some(c),
            Set::Nothing => None,
        })
        .collect();
    // As in node-semver, an alternative matching everything replaces the
    // others (so a prerelease satisfies none of them).
    if sets.iter().any(Vec::is_empty) {
        return Ok(satisfies(&[], &v));
    }
    Ok(sets.iter().any(|c| satisfies(c, &v)))
}

#[cfg(test)]
mod tests {
    use super::node_satisfies as ok;

    #[test]
    fn real_requirements() {
        // npm 12.2.1 and npm 11, as seen in the M2 trial.
        let npm12 = "^22.22.2 || ^24.15.0 || >=26.0.0";
        assert_eq!(ok(npm12, "20.19.2"), Ok(false));
        assert_eq!(ok(npm12, "22.22.2"), Ok(true));
        assert_eq!(ok(npm12, "24.14.9"), Ok(false));
        assert_eq!(ok(npm12, "26.1.0"), Ok(true));
        let npm11 = "^20.17.0 || >=22.9.0";
        assert_eq!(ok(npm11, "20.19.2"), Ok(true));
        assert_eq!(ok(npm11, "20.16.0"), Ok(false));
        assert_eq!(ok(npm11, "21.0.0"), Ok(false));
    }

    #[test]
    fn npm_range_forms() {
        assert_eq!(ok(">=14.17", "14.17.0"), Ok(true));
        assert_eq!(ok(">=14.17", "14.16.9"), Ok(false));
        assert_eq!(ok(">= 14", "20.0.0"), Ok(true));
        assert_eq!(ok(">=v14", "13.9.9"), Ok(false));
        assert_eq!(ok("14 - 18", "18.20.1"), Ok(true));
        assert_eq!(ok("14 - 18", "19.0.0"), Ok(false));
        assert_eq!(ok("16.x || 18.x", "18.1.0"), Ok(true));
        assert_eq!(ok("16.x || 18.x", "20.1.0"), Ok(false));
        assert_eq!(ok("*", "20.1.0"), Ok(true));
        assert_eq!(ok("", "20.1.0"), Ok(true));
        assert_eq!(ok(">=12 <15", "14.0.0"), Ok(true));
        assert_eq!(ok(">=12 <15", "15.0.0"), Ok(false));
        assert_eq!(ok("~18.2", "18.2.7"), Ok(true));
        assert_eq!(ok("~18.2", "18.3.0"), Ok(false));
        // A bare version is exact in npm, not a caret range.
        assert_eq!(ok("18.2.0", "18.3.0"), Ok(false));
        assert_eq!(ok("18", "18.3.0"), Ok(true));
        assert_eq!(ok("v20.19.2", "v20.19.2"), Ok(true));
        assert_eq!(ok("^0.2.3", "0.3.0"), Ok(false));
        assert_eq!(ok("^0.0.3", "0.0.4"), Ok(false));
        assert_eq!(ok("<=18", "18.9.9"), Ok(true));
        assert_eq!(ok("<18", "17.9.9"), Ok(true));
        assert_eq!(ok("<18", "18.0.0"), Ok(false));
    }

    /// Review P21-C1: cases where a translation said *satisfied* and
    /// node-semver 7.8.5 does not.
    #[test]
    fn node_semver_differential_cases() {
        assert_eq!(ok(">*", "20.19.2"), Ok(false));
        assert_eq!(ok("<*", "20.19.2"), Ok(false));
        assert_eq!(ok(">*", "0.0.0"), Ok(false));
        assert_eq!(ok(">14 <15.0.0-beta.1", "15.0.0-alpha"), Ok(false));
        assert_eq!(ok(">14", "14.9.9"), Ok(false));
        assert_eq!(ok(">14", "15.0.0"), Ok(true));
        assert_eq!(ok(">=*", "1.0.0"), Ok(true));
        assert_eq!(ok("<=*", "1.0.0"), Ok(true));
        assert!(ok("=>*", "20.0.0").is_err());
        assert!(ok(">==1.2.3", "1.2.3").is_err());
        assert!(ok("==1.2.3", "1.2.3").is_err());
        assert_eq!(ok("=v1.2.3", "1.2.3"), Ok(true));
        assert_eq!(ok("* || 2.0.0-0", "2.0.0-0"), Ok(false));
        assert_eq!(ok("^2.0.0-0", "2.0.0-alpha"), Ok(true));
        assert_eq!(ok("* || ^2.0.0-0", "2.0.0-alpha"), Ok(false));
        assert_eq!(ok(">=0 || 2.0.0-0", "2.0.0-0"), Ok(false));
        assert_eq!(ok(">=0.0.0 <3", "2.0.0"), Ok(true));
        assert!(ok(">=14,<15", "14.5.0").is_err());
        assert!(ok(">=14, <15", "14.5.0").is_err());
        // A comparator matching nothing does not hide a garbled one.
        assert!(ok(">* *.2", "1.0.0").is_err());
        assert!(ok(">=1 || <x <*.2", "1.0.0").is_err());
    }

    /// Review P22-C1: node-semver's numeric limits.
    #[test]
    fn numeric_limits() {
        assert!(ok("<=9007199254740991", "20.19.2").is_err());
        assert!(ok("^9007199254740991 || >=20", "20.19.2").is_err());
        assert_eq!(ok(">9007199254740991.0", "20.19.2"), Ok(false));
        assert!(ok(">=9007199254740992", "20.19.2").is_err());
        assert!(ok("*", "9007199254740992.0.0").is_err());
        assert!(ok(">1.2.3-9007199254740992", "1.2.3-9007199254740993").is_err());
        assert!(ok(">1.2.3-1", "1.2.3-9007199254740993").is_err());
        // Review P23-C2: the range's own prerelease is checked, apart from
        // the version's.
        assert!(ok(">=1.2.3-9007199254740992", "20.19.2").is_err());
        // Review P23-C1: node-semver's length limit on the version.
        let long = format!("20.19.2+{}", "a".repeat(249));
        assert_eq!(long.len(), 257);
        assert!(ok(">=20", &long).is_err());
        let fits = format!("20.19.2+{}", "a".repeat(248));
        assert_eq!(ok(">=20", &fits), Ok(true));
        assert_eq!(ok("<=9007199254740990", "20.19.2"), Ok(true));
        assert_eq!(ok(">=9007199254740991.0.0", "20.19.2"), Ok(false));
        assert_eq!(
            ok(">1.2.3-9007199254740990", "1.2.3-9007199254740990"),
            Ok(false)
        );
    }

    #[test]
    fn unreadable_is_an_error() {
        assert!(ok("lts", "20.0.0").is_err());
        assert!(ok(">=14 || banana", "20.0.0").is_err());
        assert!(ok("1 - 2 - 3", "1.0.0").is_err());
        assert!(ok(">=14", "twenty").is_err());
        assert!(ok(">=014", "20.0.0").is_err());
        assert!(ok(">=14\t<15", "14.0.0").is_err());
        assert!(ok("1.x.3", "1.0.3").is_err());
        assert!(ok(&"1".repeat(300), "1.0.0").is_err());
    }
}
