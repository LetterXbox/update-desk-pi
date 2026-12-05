//! The origin of an apt candidate (PLAN Task 33 Batch 1; DESIGN 15.2.2,
//! *The apt origin contract*, with Astra's rulings P314 and P315).
//!
//! `apt-plan` resolves an [`AptOrigin`] for each requested package with a
//! candidate, and `apt-upgrade` resolves the frozen set again inside the
//! same call and refuses any that is not equivalent ([`compare`]). An
//! origin is established only when every rule below holds; any other
//! answer is a reason code ([`reason`]), never a guess. The rules:
//!
//! 1. **The candidate's index.** `apt-cache showpkg` maps the candidate
//!    version to its lists `Packages` files. More than one non-status
//!    file is *ambiguous*, none *not in the lists*. `apt-get indextargets`
//!    gives that file's index fields; a field it leaves out is unset.
//! 2. **The source entry** (`Sourcesentry`, `<file>:<n>`): a one-line
//!    entry or a deb822 stanza, which must name the index's repository.
//!    Only the options `arch`, `lang`, `target`, `pdiffs`, `by-hash` and
//!    `signed-by` are accepted (and in deb822 the matching fields, plus
//!    `Types`, `URIs`, `Suites`, `Components`, `Enabled` and `X-` ones):
//!    `trusted`, the `allow-*` options and the validity overrides are not.
//! 3. **apt's configuration** (`apt-config dump`): the three insecure
//!    settings are `0`; the trusted-keyring directories are apt's
//!    defaults; `Check-Valid-Until` and `Check-Date` are not turned off,
//!    `Min-ValidTime` is unset and `Max-ValidTime` is unset or a number;
//!    nothing names another verifier or crypto policy.
//! 4. **The signer policy** (P314 ruling 1, P315 ruling 1). An explicit
//!    source `Signed-By` naming key files: those files only (a Release
//!    file's own `Signed-By` is then ignored). A fingerprint selector, a
//!    `!` restriction, an embedded key or any other form: unresolved. No
//!    `Signed-By`: every `.gpg` and `.asc` file of apt's trusted parts
//!    directory, unless the authenticated Release file has a `Signed-By`
//!    field (inherited policy, unsupported) or the legacy
//!    `/etc/apt/trusted.gpg` exists. Every key file must be root's and
//!    writable by no one else; its path and SHA-256 are frozen.
//! 5. **The signature.** The wrapper copies the lists' `InRelease` (or
//!    `Release` and `Release.gpg`) into the request's private directory
//!    and runs `sqv` on the copy against the effective keyring, with apt's
//!    crypto policy file (`SEQUOIA_CRYPTO_POLICY`) and apt's
//!    `--policy-as-of` (a year from today). The verified set is the
//!    primary-key fingerprints `sqv` prints; none is unresolved. The
//!    Release fields are parsed from the bytes `sqv` authenticated
//!    (`--output`), never from the raw file.
//! 6. **Release validity** (P314 ruling 2): its `Date` is not in the
//!    future, its `Valid-Until` (if any) has not passed, nor has `Date`
//!    plus apt's `Max-ValidTime`.
//! 7. **The hash chain** (P314 ruling 3): the lists file, read whole
//!    (uncompressed, or `.lz4` decompressed within a bound), has exactly
//!    the digest and size the authenticated Release lists for the index's
//!    `MetaKey`. Another compression, or a larger index, is unresolved.
//! 8. **The stanza**: the verified bytes hold exactly one stanza for the
//!    package at the candidate version, and its `SHA256` is frozen.

use std::collections::BTreeMap;

use ud_root_proto::REQUESTS_DIR;
pub(crate) use ud_root_proto::origin::{
    AptOrigin, IndexFields, KeyFile, PackagesDigest, ReleaseDates, Signer, SignerPolicy, compare,
    reason,
};

use crate::checks::{self, Want};

/// The fixed programs (**designer's call**: one path each, as the other
/// fixed executables).
pub(crate) const APT_CACHE: &str = "/usr/bin/apt-cache";
pub(crate) const APT_CONFIG: &str = "/usr/bin/apt-config";
pub(crate) const SQV: &str = "/usr/bin/sqv";

/// apt's crypto policy file for `sqv` (review P317-C2). apt 3.0 (Debian 13)
/// takes the first of these that exists, as its library's strings and the
/// probe show; the wrapper supports only the last, the distribution's
/// default, and leaves an origin unresolved while any of the others exists.
/// apt 3.0 also keeps an inherited `SEQUOIA_CRYPTO_POLICY`; the wrapper and
/// every program it runs, apt included, start with a cleared environment,
/// so none is ever inherited there.
pub(crate) const APT_SEQUOIA_POLICY: &str = "/usr/share/apt/default-sequoia.config";
pub(crate) const OVERRIDING_POLICIES: [&str; 4] = [
    "/etc/crypto-policies/back-ends/apt-sequoia.config",
    "/etc/crypto-policies/back-ends/sequoia.config",
    "/var/lib/crypto-config/profiles/current/apt-sequoia.config",
    "/var/lib/crypto-config/profiles/current/sequoia.config",
];

/// The apt release these rules are for (review P317-C2): `apt-get
/// --version`'s first line starts so.
pub(crate) const SUPPORTED_APT: &str = "apt 3.0.";

/// The local date, as apt takes it for `--policy-as-of` (PLAN Task 33
/// Batch 2, the non-UTC probe): `date +%Y-%m-%d` under the wrapper's
/// cleared environment, so in the host's own time zone (`/etc/localtime`),
/// as apt run by the wrapper is.
pub(crate) const DATE: &str = "/usr/bin/date";

/// apt's trusted keyrings at their default places.
pub(crate) const TRUSTED_PARTS: &str = "/etc/apt/trusted.gpg.d";
pub(crate) const LEGACY_TRUSTED: &str = "/etc/apt/trusted.gpg";

/// The most bytes of a lists index read or produced (**designer's call**:
/// Debian 13's main index is about 56 MB uncompressed).
pub(crate) const MAX_INDEX_BYTES: usize = 256 << 20;
/// The most bytes of a Release file, a source file or a key file.
const MAX_SMALL_BYTES: usize = 8 << 20;
/// The most bytes of a command's output.
const MAX_OUTPUT: usize = 16 << 20;

/// What the resolver reads from the host. [`RealHost`] in the wrapper, a
/// fixture in the tests.
pub(crate) trait Host {
    /// Unix seconds.
    fn now(&self) -> i64;
    /// Whether `path` is a fixed executable the wrapper trusts.
    fn executable(&self, path: &str) -> bool;
    /// Whether anything is at `path` (not followed).
    fn exists(&self, path: &str) -> bool;
    /// A fixed program's standard output, if it ran and exited 0.
    fn run(&self, program: &str, args: &[String]) -> Option<Vec<u8>>;
    /// A regular file root owns and no one else can write, under
    /// directories likewise, at most `cap` bytes; `None` otherwise.
    fn read_trusted(&self, path: &str, cap: usize) -> Option<Vec<u8>>;
    /// The names in directory `dir`, if it is root's and writable by no
    /// one else.
    fn list(&self, dir: &str) -> Option<Vec<String>>;
    /// `sqv` against `keyring` on `signed` (an `InRelease`), or on
    /// `signed` with the detached signature `signature` (a `Release` and
    /// its `Release.gpg`), as of `as_of`: the fingerprints it printed and
    /// the bytes it authenticated. `None` if it failed.
    fn sqv(
        &self,
        keyring: &[String],
        signed: &[u8],
        signature: Option<&[u8]>,
        as_of: &str,
    ) -> Option<(Vec<String>, Vec<u8>)>;
}

// --- parsing -------------------------------------------------------------

/// deb822 paragraphs: each a list of `(field, value)`, continuation lines
/// joined with `\n`. Comment lines (`#`) are skipped.
pub(crate) fn paragraphs(text: &str) -> Vec<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut cur: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some((_, v)) = cur.last_mut() {
                v.push('\n');
                v.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            cur.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn field<'a>(p: &'a [(String, String)], name: &str) -> Option<&'a str> {
    p.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// `apt-cache showpkg <pkg>`'s `Versions:` lines: each version and the
/// files it is listed in, `/var/lib/dpkg/status` left out.
pub(crate) fn showpkg_files(text: &str, version: &str) -> Vec<String> {
    let mut in_versions = false;
    for line in text.lines() {
        if line.starts_with("Versions:") {
            in_versions = true;
            continue;
        }
        if !in_versions {
            continue;
        }
        if line.is_empty() || line.starts_with(' ') {
            continue;
        }
        // The next section ends the versions.
        if line.trim_end().ends_with(':') {
            break;
        }
        let Some((v, rest)) = line.split_once(' ') else {
            continue;
        };
        if v != version {
            continue;
        }
        return rest
            .split(')')
            .filter_map(|f| f.trim().strip_prefix('('))
            .filter(|f| *f != "/var/lib/dpkg/status")
            .map(str::to_owned)
            .collect();
    }
    Vec::new()
}

/// `apt-config dump` as `key -> value`.
pub(crate) fn config(text: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for line in text.lines() {
        let Some((k, rest)) = line.split_once(' ') else {
            continue;
        };
        let v = rest.trim().trim_end_matches(';').trim_matches('"');
        m.insert(k.to_owned(), v.to_owned());
    }
    m
}

fn falsy(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// What apt's configuration means for every origin (rule 3): the reasons
/// it sets on all of them, and the `Max-ValidTime` it imposes.
pub(crate) fn judge_config(c: &BTreeMap<String, String>) -> (Vec<&'static str>, Option<i64>) {
    let mut reasons = Vec::new();
    for k in [
        "Acquire::AllowInsecureRepositories",
        "Acquire::AllowWeakRepositories",
        "Acquire::AllowDowngradeToInsecureRepositories",
    ] {
        if !c.get(k).is_some_and(|v| falsy(v)) {
            reasons.push(reason::INSECURE_SETTING);
        }
    }
    // apt's defaults; Debian 13 dumps `Dir::Etc "etc/apt"` and leaves the
    // two keyring settings out.
    let defaults = [
        ("Dir", "/"),
        ("Dir::Etc", "etc/apt"),
        ("Dir::Etc::TrustedParts", "trusted.gpg.d"),
        ("Dir::Etc::Trusted", "trusted.gpg"),
    ];
    for (k, d) in defaults {
        if c.get(k)
            .is_some_and(|v| v.trim_end_matches('/') != d.trim_end_matches('/'))
        {
            reasons.push(reason::INSECURE_SETTING);
        }
    }
    for k in ["Acquire::Check-Valid-Until", "Acquire::Check-Date"] {
        if c.get(k).is_some_and(|v| falsy(v)) {
            reasons.push(reason::VALIDITY_CHECK_DISABLED);
        }
    }
    let per_label = [
        "Acquire::Check-Valid-Until::",
        "Acquire::Check-Date::",
        "Acquire::Max-ValidTime::",
        "Acquire::Min-ValidTime::",
    ];
    if c.keys().any(|k| per_label.iter().any(|p| k.starts_with(p)))
        || c.contains_key("Acquire::Min-ValidTime")
    {
        reasons.push(reason::VALIDITY_CHECK_DISABLED);
    }
    let max = match c.get("Acquire::Max-ValidTime") {
        None => None,
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n > 0 => Some(n),
            _ => {
                reasons.push(reason::VALIDITY_CHECK_DISABLED);
                None
            }
        },
    };
    let lower = |k: &str| k.to_ascii_lowercase();
    if c.contains_key("APT::Key::GPGVCommand")
        || c.keys()
            .any(|k| lower(k).contains("sequoia") || lower(k).contains("sqv"))
    {
        reasons.push(reason::VERIFIER_UNAVAILABLE);
    }
    reasons.sort_unstable();
    reasons.dedup();
    (reasons, max)
}

/// One index of `apt-get indextargets`, by its `Filename`.
pub(crate) fn indextargets(text: &str) -> BTreeMap<String, Vec<(String, String)>> {
    paragraphs(text)
        .into_iter()
        .filter_map(|p| Some((field(&p, "Filename")?.to_owned(), p)))
        .collect()
}

/// A source's `Signed-By`, as rule 4 reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SignedBy {
    None,
    Files(Vec<String>),
    Unsupported,
}

/// Rule 4's reading of a `Signed-By` value: key file paths only.
pub(crate) fn signed_by(value: Option<&str>) -> SignedBy {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return SignedBy::None;
    };
    if v.contains("BEGIN PGP") || v.contains('\n') || v.contains('!') {
        return SignedBy::Unsupported;
    }
    let parts: Vec<&str> = v
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    let file_ok = |p: &&str| {
        p.starts_with('/')
            && p.split('/')
                .skip(1)
                .all(|c| !c.is_empty() && c != "." && c != "..")
    };
    if parts.is_empty() || !parts.iter().all(file_ok) {
        return SignedBy::Unsupported;
    }
    let mut files: Vec<String> = parts.into_iter().map(str::to_owned).collect();
    files.sort();
    files.dedup();
    SignedBy::Files(files)
}

/// A source entry as rule 2 reads it: its repository URIs, its
/// `Signed-By`, and whether every option is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceEntry {
    pub uris: Vec<String>,
    pub signed_by: Option<String>,
    pub options_ok: bool,
}

const LINE_OPTIONS: [&str; 6] = ["arch", "lang", "target", "pdiffs", "by-hash", "signed-by"];
const DEB822_FIELDS: [&str; 11] = [
    "types",
    "uris",
    "suites",
    "components",
    "enabled",
    "architectures",
    "languages",
    "targets",
    "pdiffs",
    "by-hash",
    "signed-by",
];

/// The entry `n` (1-based) of a sources file: a line of a `.list` file, a
/// stanza of a `.sources` file.
pub(crate) fn source_entry(path: &str, text: &str, n: usize) -> Option<SourceEntry> {
    if path.ends_with(".sources") {
        let p = paragraphs(text).into_iter().nth(n.checked_sub(1)?)?;
        let options_ok = p.iter().all(|(k, _)| {
            let k = k.to_ascii_lowercase();
            DEB822_FIELDS.contains(&k.as_str()) || k.starts_with("x-")
        });
        let uris = field(&p, "URIs")?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        Some(SourceEntry {
            uris,
            signed_by: field(&p, "Signed-By").map(str::to_owned),
            options_ok,
        })
    } else {
        let line = text.lines().nth(n.checked_sub(1)?)?;
        let line = line.split('#').next().unwrap_or("").trim();
        let rest = line.strip_prefix("deb ")?.trim_start();
        let (opts, rest) = match rest.strip_prefix('[') {
            Some(r) => {
                let (o, rest) = r.split_once(']')?;
                (o.trim(), rest.trim_start())
            }
            None => ("", rest),
        };
        let mut options_ok = true;
        let mut signed = None;
        for o in opts.split_whitespace() {
            let Some((k, v)) = o.split_once('=') else {
                options_ok = false;
                continue;
            };
            if !LINE_OPTIONS.contains(&k) {
                options_ok = false;
            }
            if k == "signed-by" {
                signed = Some(v.to_owned());
            }
        }
        let uri = rest.split_whitespace().next()?;
        Some(SourceEntry {
            uris: vec![uri.to_owned()],
            signed_by: signed,
            options_ok,
        })
    }
}

fn same_uri(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The fields of an authenticated Release file this contract reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Release {
    pub date: Option<i64>,
    pub valid_until: Option<i64>,
    /// A `Valid-Until` field that is there but not in a form apt accepts.
    pub valid_until_unparsed: bool,
    pub signed_by: bool,
    /// `SHA256` entries: path -> (digest, size).
    pub sha256: BTreeMap<String, (String, u64)>,
}

pub(crate) fn release(text: &str) -> Release {
    let mut r = Release::default();
    let Some(p) = paragraphs(text).into_iter().next() else {
        return r;
    };
    r.date = field(&p, "Date").and_then(rfc2822);
    let valid_until = field(&p, "Valid-Until");
    r.valid_until = valid_until.and_then(rfc2822);
    r.valid_until_unparsed = valid_until.is_some() && r.valid_until.is_none();
    r.signed_by = field(&p, "Signed-By").is_some();
    if let Some(list) = field(&p, "SHA256") {
        for line in list.lines() {
            let mut w = line.split_whitespace();
            if let (Some(h), Some(n), Some(path), None) = (w.next(), w.next(), w.next(), w.next())
                && let Ok(n) = n.parse::<u64>()
                && ud_root_proto::grammar::sha256_ok(h)
            {
                r.sha256.insert(path.to_owned(), (h.to_owned(), n));
            }
        }
    }
    r
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count.
#[cfg(test)]
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A Release file's date, `Day, DD Mon YYYY HH:MM:SS ZONE`, as Unix
/// seconds: only the forms apt 3.0.4 accepted on the test VM's probe
/// (PLAN Task 33 Batch 2). The zone is `UTC`, `GMT`, `Z`, `+0000` or
/// `-0000`; apt refused `UT`, a date with no day name, and any other
/// offset (`+0900` left the source with *weak security information*), so
/// those read as unparsed here.
pub(crate) fn rfc2822(s: &str) -> Option<i64> {
    let s = s.trim();
    let (day, s) = s.split_once(", ")?;
    if !["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].contains(&day) {
        return None;
    }
    let w: Vec<&str> = s.split_whitespace().collect();
    let [d, mon, y, hms, zone] = w.as_slice() else {
        return None;
    };
    let d: i64 = d.parse().ok().filter(|d| (1..=31).contains(d))?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = i64::try_from(months.iter().position(|x| x == mon)? + 1).ok()?;
    let y: i64 = y.parse().ok().filter(|y| (1970..=9999).contains(y))?;
    let t: Vec<i64> = hms
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    let [h, mi, se] = t.as_slice() else {
        return None;
    };
    if *h > 23 || *mi > 59 || *se > 60 {
        return None;
    }
    if !["UTC", "GMT", "Z", "+0000", "-0000"].contains(zone) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// apt's `--policy-as-of` for `sqv` (rule 5; review P317-C2), from the
/// host's local date `(y, m, d)`, as apt 3.0.4 on Debian 13 passed it on
/// the test VM's probes: the year plus one, the same month and day,
/// unpadded (`2027-11-16`, `2028-3-1`, `2028-2-28`, `2027-12-31`, and
/// `2029-2-29` on 29 February, a date that does not exist, passed as it
/// is). The date is the local one: under `Asia/Tokyo` at 07:39 on 17
/// November (22:39 UTC on the 16th) apt passed `2027-11-17`, and
/// `2027-11-16` with `TZ=UTC` set (PLAN Task 33 Batch 2).
pub(crate) fn policy_as_of((y, m, d): (i64, i64, i64)) -> String {
    format!("{}-{}-{}", y + 1, m, d)
}

/// The host's local date, `date +%Y-%m-%d` ([`DATE`]).
fn local_date(h: &dyn Host) -> Option<(i64, i64, i64)> {
    let out = h.run(DATE, &["+%Y-%m-%d".to_owned()])?;
    let text = String::from_utf8(out).ok()?;
    let mut it = text.trim().split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    (it.next().is_none()
        && (1970..=9999).contains(&y)
        && (1..=12).contains(&m)
        && (1..=31).contains(&d))
    .then_some((y, m, d))
}

/// The paragraph of `index` for `package` at `version`: `Some` only when
/// exactly one stanza matches; its `SHA256` field.
pub(crate) fn stanza_sha256(index: &[u8], package: &str, version: &str) -> Option<String> {
    let text = std::str::from_utf8(index).ok()?;
    let mut found = None;
    for p in text.split("\n\n") {
        let mut pkg = None;
        let mut ver = None;
        let mut sha = None;
        for line in p.lines() {
            if let Some(v) = line.strip_prefix("Package: ") {
                pkg = Some(v.trim());
            } else if let Some(v) = line.strip_prefix("Version: ") {
                ver = Some(v.trim());
            } else if let Some(v) = line.strip_prefix("SHA256: ") {
                sha = Some(v.trim());
            }
        }
        if pkg == Some(package) && ver == Some(version) {
            if found.is_some() {
                return None;
            }
            found = Some(
                sha.filter(|s| ud_root_proto::grammar::sha256_ok(s))?
                    .to_owned(),
            );
        }
    }
    found
}

/// The fingerprints `sqv` printed, one per line, sorted, each once; only
/// lines that are fingerprints.
pub(crate) fn fingerprints(stdout: &[u8]) -> Vec<String> {
    let mut v: Vec<String> = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::trim)
        .filter(|l| ud_root_proto::origin::fingerprint_ok(l))
        .map(str::to_owned)
        .collect();
    v.sort();
    v.dedup();
    v
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    ud_root_proto::message::hex_encode(&Sha256::digest(b))
}

// --- resolving -----------------------------------------------------------

/// What every origin of one call shares: apt's configuration and its
/// reading, the indexes, and the trusted parts.
struct Shared {
    reasons: Vec<&'static str>,
    max_valid: Option<i64>,
    indexes: Option<BTreeMap<String, Vec<(String, String)>>>,
}

fn shared(h: &dyn Host) -> Shared {
    let mut reasons = Vec::new();
    let mut max_valid = None;
    match h
        .executable(APT_CONFIG)
        .then(|| h.run(APT_CONFIG, &["dump".to_owned()]))
        .flatten()
    {
        Some(out) => {
            let (r, m) = judge_config(&config(&String::from_utf8_lossy(&out)));
            reasons.extend(r);
            max_valid = m;
        }
        None => reasons.push(reason::CONFIG_UNREADABLE),
    }
    let apt_version = h
        .executable(crate::apt::APT_GET)
        .then(|| h.run(crate::apt::APT_GET, &["--version".to_owned()]))
        .flatten()
        .is_some_and(|o| String::from_utf8_lossy(&o).starts_with(SUPPORTED_APT));
    if !apt_version
        || !h.executable(SQV)
        || OVERRIDING_POLICIES.iter().any(|p| h.exists(p))
        || h.read_trusted(APT_SEQUOIA_POLICY, MAX_SMALL_BYTES)
            .is_none()
        || !h.executable(DATE)
    {
        reasons.push(reason::VERIFIER_UNAVAILABLE);
    }
    // Without `apt-cache` no candidate can be mapped to its index, so
    // nothing more is run.
    let indexes = (h.executable(APT_CACHE) && h.executable(crate::apt::APT_GET))
        .then(|| {
            h.run(
                crate::apt::APT_GET,
                &["indextargets".to_owned(), "Created-By: Packages".to_owned()],
            )
        })
        .flatten()
        .map(|o| indextargets(&String::from_utf8_lossy(&o)));
    reasons.sort_unstable();
    reasons.dedup();
    Shared {
        reasons,
        max_valid,
        indexes,
    }
}

/// The lists file's name without its compression suffix, and the suffix.
fn compression(file: &str) -> (&str, Option<&str>) {
    for ext in [".lz4", ".gz", ".xz", ".zst", ".bz2", ".lzma"] {
        if let Some(base) = file.strip_suffix(ext) {
            return (base, Some(ext));
        }
    }
    (file, None)
}

/// The origin of `package` at candidate `version`.
fn resolve_one(h: &dyn Host, s: &Shared, package: &str, version: &str) -> AptOrigin {
    let mut o = AptOrigin::unresolved(package, version, reason::NOT_IN_LISTS);
    o.unresolved.clear();
    for r in &s.reasons {
        o.add_reason(r);
    }
    // Rule 1.
    let files = match h
        .executable(APT_CACHE)
        .then(|| h.run(APT_CACHE, &["showpkg".to_owned(), package.to_owned()]))
        .flatten()
    {
        Some(out) => showpkg_files(&String::from_utf8_lossy(&out), version),
        None => {
            o.add_reason(reason::NO_INDEX);
            return o;
        }
    };
    let file = match files.as_slice() {
        [] => {
            o.add_reason(reason::NOT_IN_LISTS);
            return o;
        }
        [one] => one.clone(),
        _ => {
            o.add_reason(reason::AMBIGUOUS);
            return o;
        }
    };
    let Some(ix) = s.indexes.as_ref().and_then(|m| m.get(&file)) else {
        o.add_reason(reason::NO_INDEX);
        return o;
    };
    let get = |k: &str| field(ix, k).map(str::to_owned).filter(|v| !v.is_empty());
    let (Some(repo_uri), Some(base_uri), Some(meta_key), Some(sourcesentry)) = (
        get("Repo-URI"),
        get("Base-URI"),
        get("MetaKey"),
        get("Sourcesentry"),
    ) else {
        o.add_reason(reason::NO_INDEX);
        return o;
    };
    let index = IndexFields {
        repo_uri: repo_uri.clone(),
        base_uri,
        meta_key: meta_key.clone(),
        origin: get("Origin"),
        label: get("Label"),
        suite: get("Suite"),
        codename: get("Codename"),
        component: get("Component"),
        architecture: get("Architecture"),
        sourcesentry: sourcesentry.clone(),
    };
    if !index.valid() {
        o.add_reason(reason::NO_INDEX);
        return o;
    }
    o.index = Some(index);
    // Rule 2.
    let entry = sourcesentry.rsplit_once(':').and_then(|(path, n)| {
        let n: usize = n.parse().ok()?;
        let text = h.read_trusted(path, MAX_SMALL_BYTES)?;
        source_entry(path, std::str::from_utf8(&text).ok()?, n)
    });
    let Some(entry) = entry.filter(|e| e.uris.iter().any(|u| same_uri(u, &repo_uri))) else {
        o.add_reason(reason::SOURCE_UNPARSED);
        return o;
    };
    if !entry.options_ok {
        o.add_reason(reason::SOURCE_OPTION);
    }
    // indextargets says what apt took the source's `Signed-By` to be; a
    // value there the entry does not hold is a form not read here.
    if entry.signed_by.is_none() && get("Signed-By").is_some() {
        o.add_reason(reason::SIGNED_BY_UNSUPPORTED);
    }
    // Rule 5's files.
    let (base, ext) = compression(&file);
    let suffix = format!("_{}", meta_key.replace('/', "_"));
    let Some(prefix) = base.strip_suffix(&suffix).map(|p| format!("{p}_")) else {
        o.add_reason(reason::NO_INDEX);
        return o;
    };
    let inrelease = format!("{prefix}InRelease");
    let files = if h.exists(&inrelease) {
        h.read_trusted(&inrelease, MAX_SMALL_BYTES)
            .map(|b| (b, None))
    } else {
        h.read_trusted(&format!("{prefix}Release"), MAX_SMALL_BYTES)
            .zip(h.read_trusted(&format!("{prefix}Release.gpg"), MAX_SMALL_BYTES))
            .map(|(r, g)| (r, Some(g)))
    };
    let Some((signed, signature)) = files else {
        o.add_reason(reason::NO_RELEASE_FILE);
        return o;
    };
    // Rule 4.
    let (policy, paths) = match signed_by(entry.signed_by.as_deref()) {
        SignedBy::Unsupported => {
            o.add_reason(reason::SIGNED_BY_UNSUPPORTED);
            return o;
        }
        SignedBy::Files(f) => (SignerPolicy::SourceKeyring, f),
        SignedBy::None => {
            if h.exists(LEGACY_TRUSTED) {
                o.add_reason(reason::KEYRING_UNUSABLE);
            }
            let mut v: Vec<String> = h
                .list(TRUSTED_PARTS)
                .unwrap_or_default()
                .into_iter()
                .filter(|n| n.ends_with(".gpg") || n.ends_with(".asc"))
                .map(|n| format!("{TRUSTED_PARTS}/{n}"))
                .collect();
            v.sort();
            (SignerPolicy::TrustedParts, v)
        }
    };
    let mut keyring = Vec::new();
    for p in &paths {
        match h.read_trusted(p, MAX_SMALL_BYTES) {
            Some(b) => keyring.push(KeyFile {
                path: p.clone(),
                sha256: sha256_hex(&b),
            }),
            None => {
                o.add_reason(reason::KEYRING_UNUSABLE);
                return o;
            }
        }
    }
    if keyring.is_empty() || keyring.len() > ud_root_proto::origin::MAX_KEY_FILES {
        o.add_reason(reason::KEYRING_UNUSABLE);
        return o;
    }
    let signer = Signer { policy, keyring };
    if !signer.valid() {
        o.add_reason(reason::KEYRING_UNUSABLE);
        return o;
    }
    o.signer = Some(signer);
    // Rule 5.
    if o.unresolved
        .iter()
        .any(|r| r == reason::VERIFIER_UNAVAILABLE)
    {
        return o;
    }
    // apt takes `--policy-as-of` when it verifies: so does the wrapper.
    let Some(today) = local_date(h) else {
        o.add_reason(reason::VERIFIER_UNAVAILABLE);
        return o;
    };
    let as_of = policy_as_of(today);
    let Some((fps, authenticated)) = h.sqv(&paths, &signed, signature.as_deref(), &as_of) else {
        o.add_reason(reason::SIGNATURE_UNVERIFIED);
        return o;
    };
    let fps = fingerprints(fps.join("\n").as_bytes());
    if fps.is_empty() || fps.len() > ud_root_proto::origin::MAX_FINGERPRINTS {
        o.add_reason(reason::SIGNATURE_UNVERIFIED);
        return o;
    }
    o.verified = fps;
    let Ok(text) = std::str::from_utf8(&authenticated) else {
        o.add_reason(reason::RELEASE_UNPARSED);
        return o;
    };
    let r = release(text);
    // P315 ruling 1: with no explicit source `Signed-By`, a Release
    // `Signed-By` is inherited policy, which is not supported.
    if policy == SignerPolicy::TrustedParts && r.signed_by {
        o.add_reason(reason::RELEASE_SIGNED_BY);
    }
    // Rule 6.
    let (Some(date), false) = (r.date, r.valid_until_unparsed) else {
        o.add_reason(reason::RELEASE_UNPARSED);
        return o;
    };
    let expires = match (r.valid_until, s.max_valid.map(|m| date.saturating_add(m))) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    o.release = Some(ReleaseDates {
        date,
        valid_until: r.valid_until,
        expires,
        sha256: sha256_hex(&authenticated),
    });
    // Rule 7.
    let Some((sha, size)) = r.sha256.get(&meta_key).cloned() else {
        o.add_reason(reason::HASH_CHAIN);
        return o;
    };
    if !usize::try_from(size).is_ok_and(|n| n <= MAX_INDEX_BYTES) {
        o.add_reason(reason::INDEX_TOO_LARGE);
        return o;
    }
    let Some(raw) = h.read_trusted(&file, MAX_INDEX_BYTES) else {
        o.add_reason(reason::INDEX_TOO_LARGE);
        return o;
    };
    let bytes = match ext {
        None => raw,
        Some(".lz4") => match crate::lz4::decompress(&raw, MAX_INDEX_BYTES) {
            Ok(b) => b,
            Err(crate::lz4::Lz4Error::TooLarge) => {
                o.add_reason(reason::INDEX_TOO_LARGE);
                return o;
            }
            Err(crate::lz4::Lz4Error::Malformed) => {
                o.add_reason(reason::HASH_CHAIN);
                return o;
            }
        },
        Some(_) => {
            o.add_reason(reason::COMPRESSION_UNSUPPORTED);
            return o;
        }
    };
    if u64::try_from(bytes.len()).ok() != Some(size) || sha256_hex(&bytes) != sha {
        o.add_reason(reason::HASH_CHAIN);
        return o;
    }
    o.packages = Some(PackagesDigest { sha256: sha, size });
    // Rule 8.
    match stanza_sha256(&bytes, package, version) {
        Some(s) => o.stanza_sha256 = Some(s),
        None => o.add_reason(reason::STANZA_MISSING),
    }
    // Review P317-C3: the Release's validity, on the clock read as this
    // candidate's establishment completes (after its `sqv`, the hash chain
    // and the stanza).
    let now = h.now();
    if date > now {
        o.add_reason(reason::RELEASE_FROM_FUTURE);
    }
    if expires.is_some_and(|e| e <= now) {
        o.add_reason(reason::RELEASE_EXPIRED);
    }
    o
}

/// The origins of `candidates` (`(package, candidate version)`), sorted by
/// package.
pub(crate) fn resolve(h: &dyn Host, candidates: &[(String, String)]) -> Vec<AptOrigin> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let s = shared(h);
    let mut v: Vec<AptOrigin> = candidates
        .iter()
        .map(|(p, ver)| resolve_one(h, &s, p, ver))
        .collect();
    v.sort_by(|a, b| a.package.cmp(&b.package));
    v.dedup_by(|a, b| a.package == b.package);
    v
}

// --- the host ------------------------------------------------------------

/// The wrapper's own host: fixed programs with the fixed environment, and
/// files read only when root's and writable by no one else. `sqv` runs on
/// copies in the request's private directory (`<id>.sqv-*`), removed after.
pub(crate) struct RealHost<'a> {
    pub id: &'a str,
}

impl RealHost<'_> {
    fn scratch(&self, what: &str) -> String {
        format!("{REQUESTS_DIR}/{}.sqv-{what}", self.id)
    }

    fn write_private(path: &str, bytes: &[u8]) -> Option<()> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let _ = std::fs::remove_file(path);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .ok()?;
        f.write_all(bytes).ok()?;
        f.sync_all().ok()
    }
}

impl Host for RealHost<'_> {
    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    }

    fn executable(&self, path: &str) -> bool {
        checks::trusted(path, Want::Executable, ud_root_proto::Refusal::InsecurePath).is_ok()
    }

    fn exists(&self, path: &str) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn run(&self, program: &str, args: &[String]) -> Option<Vec<u8>> {
        let ran = crate::apt::run_program(
            program,
            args,
            crate::apt::Out::Quiet(MAX_OUTPUT),
            Some(crate::apt::SIMULATE_TIME),
            None,
            &[],
        )
        .ok()?;
        ran.status.success().then_some(ran.stdout)
    }

    fn read_trusted(&self, path: &str, cap: usize) -> Option<Vec<u8>> {
        checks::trusted(
            path,
            Want::PackageFile,
            ud_root_proto::Refusal::InsecurePath,
        )
        .ok()?;
        let f = checks::open_regular(path).ok()?;
        checks::read_capped(f, u64::try_from(cap).ok()?).ok()?
    }

    fn list(&self, dir: &str) -> Option<Vec<String>> {
        checks::trusted(dir, Want::RootDir, ud_root_proto::Refusal::InsecurePath).ok()?;
        let mut v = Vec::new();
        for e in std::fs::read_dir(dir).ok()? {
            v.push(e.ok()?.file_name().to_str()?.to_owned());
        }
        Some(v)
    }

    fn sqv(
        &self,
        keyring: &[String],
        signed: &[u8],
        signature: Option<&[u8]>,
        as_of: &str,
    ) -> Option<(Vec<String>, Vec<u8>)> {
        let data = self.scratch("data");
        let sig = self.scratch("sig");
        let out = self.scratch("out");
        let _ = std::fs::remove_file(&out);
        let result = (|| {
            Self::write_private(&data, signed)?;
            let mut args: Vec<String> = Vec::new();
            for k in keyring {
                args.push("--keyring".into());
                args.push(k.clone());
            }
            args.push("--policy-as-of".into());
            args.push(as_of.to_owned());
            match signature {
                Some(s) => {
                    Self::write_private(&sig, s)?;
                    args.push("--signature-file".into());
                    args.push(sig.clone());
                }
                None => {
                    args.push("--cleartext".into());
                    args.push("--output".into());
                    args.push(out.clone());
                }
            }
            args.push(data.clone());
            let ran = crate::apt::run_program(
                SQV,
                &args,
                crate::apt::Out::Quiet(1 << 16),
                Some(crate::apt::SIMULATE_TIME),
                None,
                &[("SEQUOIA_CRYPTO_POLICY", APT_SEQUOIA_POLICY)],
            )
            .ok()?;
            if !ran.status.success() {
                return None;
            }
            let fps = fingerprints(&ran.stdout);
            let authenticated = match signature {
                // The detached form authenticates the data file as given.
                Some(_) => signed.to_vec(),
                None => {
                    let f = checks::open_regular(&out).ok()?;
                    checks::read_capped(f, u64::try_from(MAX_SMALL_BYTES).ok()?).ok()??
                }
            };
            Some((fps, authenticated))
        })();
        for p in [&data, &sig, &out] {
            let _ = std::fs::remove_file(p);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C";
    const B: &str = "04B54C3CDCA79751B16BC6B5225629DF75B188BD";
    const NOW: i64 = 1_794_787_200; // 2026-11-16T00:00:00Z
    const LISTS: &str = "/var/lib/apt/lists";
    const FILE: &str = "/var/lib/apt/lists/_srv_demo_repo_dists_stable_main_binary-amd64_Packages";

    fn packages_text() -> String {
        format!(
            "Package: demo-agent\nVersion: 1.0-1\nArchitecture: all\nSHA256: {}\n\n\
             Package: demo-agent\nVersion: 1.1-1\nArchitecture: all\nSHA256: {}\n\n\
             Package: demo-other\nVersion: 2.0-1\nArchitecture: all\nSHA256: {}\n",
            "1".repeat(64),
            "2".repeat(64),
            "3".repeat(64)
        )
    }

    fn release_text(packages: &[u8], date: &str, extra: &str) -> String {
        format!(
            "Origin: demo\nLabel: demo\nSuite: stable\nCodename: stable\nDate: {date}\n{extra}\
             SHA256:\n {} {} main/binary-amd64/Packages\n",
            sha256_hex(packages),
            packages.len()
        )
    }

    /// The source, its lists and apt's configuration as the test VM showed
    /// them on Debian 13 (a probe, synthetic names).
    struct Fake {
        now: i64,
        files: BTreeMap<String, Vec<u8>>,
        dirs: BTreeMap<String, Vec<String>>,
        runs: BTreeMap<String, Vec<u8>>,
        /// The keyring files `sqv` accepts, and the fingerprint each signs
        /// with.
        signer: Option<(String, String)>,
        missing: Vec<String>,
        /// Every `--policy-as-of` the fake `sqv` was given.
        as_of: std::cell::RefCell<Vec<String>>,
        /// Each `now()` read, and each `sqv` run, moves the clock this far
        /// (review P317-C3).
        tick: std::cell::Cell<i64>,
        step: i64,
    }

    fn indextargets_text(file: &str, signed_by: Option<&str>) -> String {
        format!(
            "MetaKey: main/binary-amd64/Packages\nShortDesc: Packages\n\
             Filename: {file}\nKeepCompressed: no\nCodename: stable\nLabel: demo\nOrigin: demo\n\
             Suite: stable\nTrusted: yes\nArchitecture: amd64\n\
             Base-URI: copy:/srv/demo/repo/dists/stable/\nComponent: main\n\
             Created-By: Packages\n{}Repo-URI: copy:/srv/demo/repo/\n\
             Sourcesentry: /etc/apt/sources.list.d/demo.sources:1\n\n",
            signed_by
                .map(|s| format!("Signed-By: {s}\n"))
                .unwrap_or_default()
        )
    }

    fn config_text() -> String {
        "Dir \"/\";\nDir::Etc \"etc/apt\";\nAcquire::AllowInsecureRepositories \"0\";\n\
         Acquire::AllowWeakRepositories \"0\";\n\
         Acquire::AllowDowngradeToInsecureRepositories \"0\";\n"
            .to_owned()
    }

    impl Fake {
        fn new() -> Fake {
            let pk = packages_text().into_bytes();
            let mut files = BTreeMap::new();
            files.insert(
                format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
                release_text(&pk, "Mon, 16 Nov 2026 00:00:00 +0000", "").into_bytes(),
            );
            files.insert(FILE.to_owned(), pk);
            files.insert(
                "/etc/apt/sources.list.d/demo.sources".into(),
                b"Types: deb\nURIs: copy:/srv/demo/repo\nSuites: stable\nComponents: main\n\
                  Signed-By: /usr/share/keyrings/demo.pgp\n"
                    .to_vec(),
            );
            files.insert("/usr/share/keyrings/demo.pgp".into(), b"key A".to_vec());
            files.insert(APT_SEQUOIA_POLICY.into(), b"policy".to_vec());
            let mut runs = BTreeMap::new();
            runs.insert("dump".into(), config_text().into_bytes());
            runs.insert("--version".into(), b"apt 3.0.4 (amd64)\n".to_vec());
            runs.insert("+%Y-%m-%d".into(), b"2026-11-16\n".to_vec());
            runs.insert(
                "indextargets".into(),
                indextargets_text(FILE, Some("/usr/share/keyrings/demo.pgp")).into_bytes(),
            );
            runs.insert(
                "showpkg".into(),
                format!(
                    "Package: demo-agent\nVersions: \n1.1-1 ({FILE})\n Description Language: \n\
                     \n1.0-1 ({FILE}) (/var/lib/dpkg/status)\n\nReverse Depends: \n"
                )
                .into_bytes(),
            );
            Fake {
                now: NOW + 3600,
                files,
                dirs: BTreeMap::new(),
                runs,
                signer: Some(("/usr/share/keyrings/demo.pgp".into(), A.into())),
                missing: Vec::new(),
                as_of: std::cell::RefCell::new(Vec::new()),
                tick: std::cell::Cell::new(0),
                step: 0,
            }
        }

        fn origin(&self) -> AptOrigin {
            resolve(self, &[("demo-agent".into(), "1.1-1".into())]).remove(0)
        }
    }

    impl Host for Fake {
        fn now(&self) -> i64 {
            let t = self.now + self.tick.get();
            self.tick.set(self.tick.get() + self.step);
            t
        }
        fn executable(&self, path: &str) -> bool {
            !self.missing.iter().any(|m| m == path)
        }
        fn exists(&self, path: &str) -> bool {
            self.files.contains_key(path) || self.dirs.contains_key(path)
        }
        fn run(&self, _program: &str, args: &[String]) -> Option<Vec<u8>> {
            self.runs.get(args.first()?.as_str()).cloned()
        }
        fn read_trusted(&self, path: &str, cap: usize) -> Option<Vec<u8>> {
            self.files.get(path).filter(|b| b.len() <= cap).cloned()
        }
        fn list(&self, dir: &str) -> Option<Vec<String>> {
            self.dirs.get(dir).cloned()
        }
        fn sqv(
            &self,
            keyring: &[String],
            signed: &[u8],
            _signature: Option<&[u8]>,
            as_of: &str,
        ) -> Option<(Vec<String>, Vec<u8>)> {
            self.as_of.borrow_mut().push(as_of.to_owned());
            // `sqv` takes time: the clock moves on as it runs.
            self.tick.set(self.tick.get() + self.step);
            let (k, fp) = self.signer.as_ref()?;
            keyring
                .contains(k)
                .then(|| (vec![fp.clone()], signed.to_vec()))
        }
    }

    #[test]
    fn a_signed_source_is_established() {
        let f = Fake::new();
        let o = f.origin();
        assert!(o.established(), "{:?}", o.unresolved);
        assert!(o.valid());
        assert_eq!(o.verified, vec![A.to_owned()]);
        assert_eq!(o.stanza_sha256.as_deref(), Some("2".repeat(64).as_str()));
        let ix = o.index.as_ref().unwrap();
        assert_eq!(ix.suite.as_deref(), Some("stable"));
        assert_eq!(ix.sourcesentry, "/etc/apt/sources.list.d/demo.sources:1");
        assert_eq!(
            o.signer.as_ref().unwrap().policy,
            SignerPolicy::SourceKeyring
        );
        assert_eq!(o.release.unwrap().date, NOW);
    }

    #[test]
    fn the_same_version_in_two_sources_is_ambiguous() {
        let mut f = Fake::new();
        f.runs.insert(
            "showpkg".into(),
            format!("Versions: \n1.1-1 ({FILE}) ({FILE}2)\n\nReverse Depends: \n").into_bytes(),
        );
        assert_eq!(f.origin().unresolved, vec![reason::AMBIGUOUS]);
    }

    #[test]
    fn a_trusted_source_is_unresolved() {
        let mut f = Fake::new();
        f.files.insert(
            "/etc/apt/sources.list.d/demo.sources".into(),
            b"Types: deb\nURIs: copy:/srv/demo/repo\nSuites: stable\nComponents: main\n\
              Signed-By: /usr/share/keyrings/demo.pgp\nTrusted: yes\n"
                .to_vec(),
        );
        assert!(
            f.origin()
                .unresolved
                .contains(&reason::SOURCE_OPTION.to_owned())
        );
        // A one-line entry with `[trusted=yes]`.
        let mut f = Fake::new();
        f.runs.insert(
            "indextargets".into(),
            indextargets_text(FILE, None)
                .replace("demo.sources:1", "demo.list:1")
                .into_bytes(),
        );
        f.files.insert(
            "/etc/apt/sources.list.d/demo.list".into(),
            b"deb [trusted=yes] copy:/srv/demo/repo stable main\n".to_vec(),
        );
        assert!(
            f.origin()
                .unresolved
                .contains(&reason::SOURCE_OPTION.to_owned())
        );
    }

    #[test]
    fn an_unsigned_release_is_unresolved() {
        let mut f = Fake::new();
        let rel = f
            .files
            .remove(&format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"))
            .unwrap();
        f.files
            .insert(format!("{LISTS}/_srv_demo_repo_dists_stable_Release"), rel);
        assert_eq!(f.origin().unresolved, vec![reason::NO_RELEASE_FILE]);
    }

    /// P314 ruling 1: fingerprint selectors, `!` restrictions and embedded
    /// keys are unresolved.
    #[test]
    fn signed_by_forms() {
        assert_eq!(signed_by(None), SignedBy::None);
        assert_eq!(
            signed_by(Some("/usr/share/keyrings/b.pgp, /usr/share/keyrings/a.pgp")),
            SignedBy::Files(vec![
                "/usr/share/keyrings/a.pgp".into(),
                "/usr/share/keyrings/b.pgp".into()
            ])
        );
        for bad in [
            A,
            "/usr/share/keyrings/a.pgp!",
            "-----BEGIN PGP PUBLIC KEY BLOCK-----\n abc",
            "keyring.pgp",
            "/usr/share/../a.pgp",
        ] {
            assert_eq!(signed_by(Some(bad)), SignedBy::Unsupported, "{bad}");
        }
    }

    /// P314 ruling 1, the test asked for: a keyring holding keys A and B,
    /// the source allowing only A by fingerprint. A fingerprint selector is
    /// not supported, so the origin is unresolved, whichever key signed.
    #[test]
    fn a_keyring_with_two_keys_the_source_narrowing_it_to_one_is_unresolved() {
        let mut f = Fake::new();
        f.files.insert(
            "/etc/apt/sources.list.d/demo.sources".into(),
            format!(
                "Types: deb\nURIs: copy:/srv/demo/repo\nSuites: stable\nComponents: main\n\
                 Signed-By: {A}\n"
            )
            .into_bytes(),
        );
        f.runs.insert(
            "indextargets".into(),
            indextargets_text(FILE, Some(A)).into_bytes(),
        );
        f.signer = Some(("/usr/share/keyrings/demo.pgp".into(), B.into()));
        assert_eq!(f.origin().unresolved, vec![reason::SIGNED_BY_UNSUPPORTED]);
    }

    /// P315 ruling 1: no explicit source `Signed-By`, and a Release file
    /// with one: inherited policy, unresolved. Without the field, every key
    /// of the trusted parts.
    #[test]
    fn an_inherited_release_signed_by_is_unresolved() {
        let mut f = Fake::new();
        f.files.insert(
            "/etc/apt/sources.list.d/demo.sources".into(),
            b"Types: deb\nURIs: copy:/srv/demo/repo\nSuites: stable\nComponents: main\n".to_vec(),
        );
        f.runs.insert(
            "indextargets".into(),
            indextargets_text(FILE, None).into_bytes(),
        );
        f.dirs.insert(
            TRUSTED_PARTS.into(),
            vec!["demo.asc".into(), "notes.txt".into()],
        );
        f.files
            .insert(format!("{TRUSTED_PARTS}/demo.asc"), b"key A".to_vec());
        f.signer = Some((format!("{TRUSTED_PARTS}/demo.asc"), A.into()));
        let o = f.origin();
        assert!(o.established(), "{:?}", o.unresolved);
        let s = o.signer.unwrap();
        assert_eq!(s.policy, SignerPolicy::TrustedParts);
        assert_eq!(s.keyring.len(), 1);
        let pk = packages_text().into_bytes();
        f.files.insert(
            format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
            release_text(
                &pk,
                "Mon, 16 Nov 2026 00:00:00 +0000",
                &format!("Signed-By: {A}\n"),
            )
            .into_bytes(),
        );
        assert_eq!(f.origin().unresolved, vec![reason::RELEASE_SIGNED_BY]);
        // An explicit source `Signed-By` ignores the Release's field.
        let mut g = Fake::new();
        g.files.insert(
            format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
            release_text(
                &pk,
                "Mon, 16 Nov 2026 00:00:00 +0000",
                &format!("Signed-By: {B}\n"),
            )
            .into_bytes(),
        );
        assert!(g.origin().established());
        // The legacy keyring makes the trusted parts unusable.
        f.files.insert(LEGACY_TRUSTED.into(), b"old".to_vec());
        assert!(
            f.origin()
                .unresolved
                .contains(&reason::KEYRING_UNUSABLE.to_owned())
        );
    }

    /// P314 ruling 2, the test asked for: the Release file expired between
    /// the click and the upgrade; resolved again inside the upgrade, the
    /// origin is unresolved, so the frozen one has no equivalent.
    #[test]
    fn an_expired_release_between_the_click_and_the_upgrade_is_refused() {
        let mut f = Fake::new();
        let pk = packages_text().into_bytes();
        f.files.insert(
            format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
            release_text(
                &pk,
                "Mon, 16 Nov 2026 00:00:00 +0000",
                "Valid-Until: Mon, 16 Nov 2026 06:00:00 +0000\n",
            )
            .into_bytes(),
        );
        let at_click = f.origin();
        assert!(at_click.established(), "{:?}", at_click.unresolved);
        f.now = NOW + 7 * 3600;
        let at_upgrade = f.origin();
        assert_eq!(at_upgrade.unresolved, vec![reason::RELEASE_EXPIRED]);
        assert!(compare(&[at_click], &[at_upgrade]).is_err());
        // apt's `Max-ValidTime` expires it too.
        let mut g = Fake::new();
        g.runs.insert(
            "dump".into(),
            format!("{}Acquire::Max-ValidTime \"600\";\n", config_text()).into_bytes(),
        );
        assert_eq!(g.origin().unresolved, vec![reason::RELEASE_EXPIRED]);
        // A Release from the future.
        let mut h = Fake::new();
        h.now = NOW - 60;
        assert_eq!(h.origin().unresolved, vec![reason::RELEASE_FROM_FUTURE]);
    }

    /// P314 ruling 2, the test asked for: an equivalent refresh (a renewed
    /// Release file, the same index, stanza, source and keyring) is
    /// permitted, and recorded as a renewal.
    #[test]
    fn an_equivalent_refresh_is_permitted() {
        let mut f = Fake::new();
        let at_click = f.origin();
        let pk = packages_text().into_bytes();
        f.files.insert(
            format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
            release_text(&pk, "Mon, 16 Nov 2026 01:00:00 +0000", "").into_bytes(),
        );
        f.now = NOW + 2 * 3600;
        let renewed = f.origin();
        assert!(renewed.established());
        assert_eq!(
            compare(
                std::slice::from_ref(&at_click),
                std::slice::from_ref(&renewed)
            ),
            Ok(())
        );
        assert!(ud_root_proto::origin::renewed(&at_click, &renewed));
    }

    /// P315 ruling 2, the test asked for: the keyring allows A and B, A
    /// signed at the click and B signs the renewal: *changed*.
    #[test]
    fn a_renewal_by_another_key_of_the_keyring_is_a_change() {
        let mut f = Fake::new();
        let at_click = f.origin();
        f.signer = Some(("/usr/share/keyrings/demo.pgp".into(), B.into()));
        let renewed = f.origin();
        assert!(renewed.established());
        assert!(compare(&[at_click], &[renewed]).is_err());
    }

    #[test]
    fn validity_and_insecure_settings_are_unresolved() {
        for (extra, why) in [
            (
                "Acquire::Check-Valid-Until \"false\";\n",
                reason::VALIDITY_CHECK_DISABLED,
            ),
            (
                "Acquire::Check-Date \"0\";\n",
                reason::VALIDITY_CHECK_DISABLED,
            ),
            (
                "Acquire::Min-ValidTime \"60\";\n",
                reason::VALIDITY_CHECK_DISABLED,
            ),
            (
                "Acquire::Max-ValidTime::demo \"60\";\n",
                reason::VALIDITY_CHECK_DISABLED,
            ),
            (
                "Dir::Etc::TrustedParts \"elsewhere/\";\n",
                reason::INSECURE_SETTING,
            ),
            (
                "APT::Key::GPGVCommand \"/usr/bin/gpgv\";\n",
                reason::VERIFIER_UNAVAILABLE,
            ),
        ] {
            let mut f = Fake::new();
            f.runs.insert(
                "dump".into(),
                format!("{}{extra}", config_text()).into_bytes(),
            );
            assert!(f.origin().unresolved.contains(&why.to_owned()), "{extra}");
        }
        let mut f = Fake::new();
        f.runs.insert(
            "dump".into(),
            config_text()
                .replace("AllowWeakRepositories \"0\"", "AllowWeakRepositories \"1\"")
                .into_bytes(),
        );
        assert_eq!(f.origin().unresolved, vec![reason::INSECURE_SETTING]);
        let mut f = Fake::new();
        f.missing.push(SQV.into());
        assert_eq!(f.origin().unresolved, vec![reason::VERIFIER_UNAVAILABLE]);
    }

    /// Review P317-C2: another apt release, an overriding policy file, or a
    /// local time zone other than UTC leaves the verifier unmatched.
    #[test]
    fn an_unmatched_apt_policy_is_unresolved() {
        let mut f = Fake::new();
        f.runs
            .insert("--version".into(), b"apt 3.1.2 (amd64)\n".to_vec());
        assert_eq!(f.origin().unresolved, vec![reason::VERIFIER_UNAVAILABLE]);
        for p in OVERRIDING_POLICIES {
            let mut f = Fake::new();
            f.files.insert(p.into(), b"stricter".to_vec());
            assert_eq!(
                f.origin().unresolved,
                vec![reason::VERIFIER_UNAVAILABLE],
                "{p}"
            );
        }
        // No local date: unmatched too.
        let mut f = Fake::new();
        f.runs.remove("+%Y-%m-%d");
        assert_eq!(f.origin().unresolved, vec![reason::VERIFIER_UNAVAILABLE]);
    }

    /// PLAN Task 33 Batch 2 (the non-UTC probe): `--policy-as-of` comes
    /// from the host's local date, whatever the UTC date is.
    #[test]
    fn the_policy_date_is_the_local_one() {
        let f = Fake::new();
        assert!(f.origin().established());
        assert_eq!(*f.as_of.borrow(), vec!["2027-11-16".to_owned()]);
        let mut f = Fake::new();
        f.runs.insert("+%Y-%m-%d".into(), b"2026-11-17\n".to_vec());
        assert!(f.origin().established());
        assert_eq!(*f.as_of.borrow(), vec!["2027-11-17".to_owned()]);
        let mut f = Fake::new();
        f.runs.insert("+%Y-%m-%d".into(), b"2028-02-29\n".to_vec());
        assert!(f.origin().established());
        assert_eq!(*f.as_of.borrow(), vec!["2029-2-29".to_owned()]);
    }

    /// Review P317-C3: the Release expires while the resolver works (each
    /// clock read and `sqv` run moves the time 10 minutes); it is judged on
    /// the clock as establishment completes, after `sqv` and the checks.
    #[test]
    fn validity_uses_the_clock_when_establishment_completes() {
        let mut f = Fake::new();
        let pk = packages_text().into_bytes();
        f.files.insert(
            format!("{LISTS}/_srv_demo_repo_dists_stable_InRelease"),
            release_text(
                &pk,
                "Mon, 16 Nov 2026 00:00:00 +0000",
                "Valid-Until: Mon, 16 Nov 2026 01:05:00 +0000\n",
            )
            .into_bytes(),
        );
        assert!(f.origin().established());
        f.step = 600;
        assert_eq!(f.origin().unresolved, vec![reason::RELEASE_EXPIRED]);
    }

    /// Review P317-C4: the authenticated payload's digest is recorded.
    #[test]
    fn the_release_digest_is_recorded() {
        let f = Fake::new();
        let o = f.origin();
        let pk = packages_text().into_bytes();
        let rel = release_text(&pk, "Mon, 16 Nov 2026 00:00:00 +0000", "");
        assert_eq!(o.release.unwrap().sha256, sha256_hex(rel.as_bytes()));
    }

    #[test]
    fn a_changed_index_breaks_the_hash_chain() {
        let mut f = Fake::new();
        let mut pk = packages_text().into_bytes();
        pk.extend_from_slice(b"\n");
        f.files.insert(FILE.into(), pk);
        assert_eq!(f.origin().unresolved, vec![reason::HASH_CHAIN]);
    }

    /// P314 ruling 3, the test asked for: an `.lz4` index is decompressed
    /// within its bound and verified against the uncompressed digest;
    /// another compression is unresolved.
    #[test]
    fn an_lz4_index_is_read_and_verified() {
        let mut f = Fake::new();
        let pk = f.files.remove(FILE).unwrap();
        let lz4_file = format!("{FILE}.lz4");
        // One stored block: the frame `apt` wrote on the probe, its data
        // uncompressed.
        let mut frame = vec![0x04, 0x22, 0x4d, 0x18, 0x40, 0x40, 0xc0];
        frame.extend_from_slice(&(u32::try_from(pk.len()).unwrap() | 0x8000_0000).to_le_bytes());
        frame.extend_from_slice(&pk);
        frame.extend_from_slice(&[0, 0, 0, 0]);
        f.files.insert(lz4_file.clone(), frame);
        f.runs.insert(
            "indextargets".into(),
            indextargets_text(&lz4_file, Some("/usr/share/keyrings/demo.pgp")).into_bytes(),
        );
        f.runs.insert(
            "showpkg".into(),
            format!("Versions: \n1.1-1 ({lz4_file})\n\nReverse Depends: \n").into_bytes(),
        );
        let o = f.origin();
        assert!(o.established(), "{:?}", o.unresolved);
        assert_eq!(o.packages.unwrap().size, u64::try_from(pk.len()).unwrap());
        // `.xz` is not read.
        let xz = format!("{FILE}.xz");
        f.files.insert(xz.clone(), b"xz".to_vec());
        f.runs.insert(
            "indextargets".into(),
            indextargets_text(&xz, Some("/usr/share/keyrings/demo.pgp")).into_bytes(),
        );
        f.runs.insert(
            "showpkg".into(),
            format!("Versions: \n1.1-1 ({xz})\n\nReverse Depends: \n").into_bytes(),
        );
        assert_eq!(f.origin().unresolved, vec![reason::COMPRESSION_UNSUPPORTED]);
    }

    #[test]
    fn showpkg_as_apt_3_writes_it() {
        let text = "Package: tzdata\nVersions: \n\
            2026f-0+deb13u1 (/var/lib/apt/lists/deb.example_debian_dists_trixie-updates_main_binary-amd64_Packages) (/var/lib/dpkg/status)\n \
            Description Language: \n                 File: /var/lib/apt/lists/x\n\n\
            Reverse Depends: \n  foo,tzdata\n";
        assert_eq!(
            showpkg_files(text, "2026f-0+deb13u1"),
            vec![
                "/var/lib/apt/lists/deb.example_debian_dists_trixie-updates_main_binary-amd64_Packages"
            ]
        );
        assert!(showpkg_files(text, "2026c-0+deb13u1").is_empty());
    }

    #[test]
    fn release_dates() {
        assert_eq!(rfc2822("Mon, 16 Nov 2026 00:00:00 +0000"), Some(NOW));
        assert_eq!(
            rfc2822("Sat, 12 Sep 2026 07:55:41 UTC"),
            Some(1_789_199_741)
        );
        assert_eq!(rfc2822("Mon, 16 Nov 2026 00:00:00"), None);
        // PLAN Task 33 Batch 2: only the forms apt accepted on the probe.
        for ok in ["GMT", "Z", "-0000"] {
            assert_eq!(
                rfc2822(&format!("Mon, 16 Nov 2026 00:00:00 {ok}")),
                Some(NOW),
                "{ok}"
            );
        }
        for refused in [
            "Mon, 16 Nov 2026 09:00:00 +0900",
            "Mon, 16 Nov 2026 00:00:00 UT",
            "16 Nov 2026 00:00:00 UTC",
            "Xyz, 16 Nov 2026 00:00:00 UTC",
        ] {
            assert_eq!(rfc2822(refused), None, "{refused}");
        }
        // A `Valid-Until` apt would not accept leaves the Release unparsed.
        let r = release(
            "Date: Mon, 16 Nov 2026 00:00:00 UTC\nValid-Until: Tue, 17 Nov 2026 09:00:00 +0900\n",
        );
        assert!(r.date.is_some() && r.valid_until.is_none() && r.valid_until_unparsed);
        // Review P317-C2: as apt 3.0.4 passed it on the probes.
        assert_eq!(policy_as_of((2026, 11, 16)), "2027-11-16");
        assert_eq!(policy_as_of((2027, 3, 1)), "2028-3-1");
        assert_eq!(policy_as_of((2028, 2, 29)), "2029-2-29");
        assert_eq!(policy_as_of((2027, 2, 28)), "2028-2-28");
        assert_eq!(policy_as_of((2026, 12, 31)), "2027-12-31");
        assert_eq!(civil_from_days(days_from_civil(2028, 2, 29)), (2028, 2, 29));
    }

    #[test]
    fn apt_3_0_lists_two_versions_and_empty_index_fields() {
        let show = "Package: rsync\nVersions: \n3.5.0+ds1-0+deb13u2 (/var/lib/apt/lists/deb.example_debian_dists_trixie_main_binary-amd64_Packages)\n Description Language: \n                 File: /var/lib/apt/lists/deb.example_debian_dists_trixie_main_binary-amd64_Packages\n                 File: /var/lib/apt/lists/deb.example_debian-security_dists_trixie-security_main_binary-amd64_Packages\n                  MD5: 3bf40f318d2abfed74fa472aaff46d5f\n\n3.5.0+ds1-0+deb13u1 (/var/lib/apt/lists/deb.example_debian-security_dists_trixie-security_main_binary-amd64_Packages) (/var/lib/dpkg/status)\n Description Language: \n                 File: /var/lib/apt/lists/deb.example_debian_dists_trixie_main_binary-amd64_Packages\n                  MD5: 3bf40f318d2abfed74fa472aaff46d5f\n\n\nReverse Depends: \n  demo,rsync\n";
        let main = "/var/lib/apt/lists/deb.example_debian_dists_trixie_main_binary-amd64_Packages";
        let security = "/var/lib/apt/lists/deb.example_debian-security_dists_trixie-security_main_binary-amd64_Packages";
        assert_eq!(showpkg_files(show, "3.5.0+ds1-0+deb13u2"), [main]);
        assert_eq!(showpkg_files(show, "3.5.0+ds1-0+deb13u1"), [security]);
        let targets = format!(
            "MetaKey: main/binary-amd64/Packages\nShortDesc: Packages\nFilename: {main}\nSuite: stable\nTrusted: yes\nFallback-Of: \nIdentifier: Packages\nRelease: trixie\n\nMetaKey: main/binary-amd64/Packages\nFilename: {security}\nSuite: stable-security\n"
        );
        let t = indextargets(&targets);
        assert_eq!(t.keys().collect::<Vec<_>>(), [security, main]);
        assert_eq!(field(&t[main], "Fallback-Of"), Some(""));
        assert_eq!(field(&t[security], "Suite"), Some("stable-security"));
    }
}
