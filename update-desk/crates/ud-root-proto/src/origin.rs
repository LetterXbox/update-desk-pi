//! An apt candidate's origin (DESIGN 15.2.2, *The apt origin contract*;
//! PLAN Task 33 Batch 1; rulings P314 and P315).
//!
//! The wrapper's `apt-plan` reports one [`AptOrigin`] for each requested
//! package that has a candidate, and `apt-upgrade` carries the set the
//! click froze, which the wrapper resolves again inside the same call and
//! compares ([`equivalent`]). The desk reads the same type from the plan
//! a check ran, freezes it in the click snapshot and compares it again at
//! pre-start. The guarantee is apt's **source policy**: the candidate
//! comes from a configured, signed source, as apt's priorities resolve it.
//! It does not say which repository first installed the package.
//!
//! An origin is *established* only when every rule of the contract held
//! when the wrapper resolved it; otherwise it lists why not
//! ([`AptOrigin::unresolved`], codes in [`reason`]). The fields frozen at
//! the click are everything but the Release file's dates
//! ([`AptOrigin::release`]): an equivalent renewal of the Release file
//! (P314 ruling 2) changes only those, its payload digest and fields
//! outside the frozen set. The verified fingerprint set is frozen too
//! (P315 ruling 2): a renewal signed by another key of the same keyring is
//! a change.

use serde::{Deserialize, Serialize};

use crate::grammar::{deb_package_ok, deb_version_ok, sha256_ok};

/// At most this many origins in one plan or request (**designer's call**:
/// the verbs name at most [`crate::verb::MAX_LIST`] packages).
pub const MAX_ORIGINS: usize = crate::verb::MAX_LIST;
/// At most this many key files in one effective keyring.
pub const MAX_KEY_FILES: usize = 64;
/// At most this many verified fingerprints.
pub const MAX_FINGERPRINTS: usize = 16;
/// At most this many bytes in one text field (a URI, a suite, a path).
pub const MAX_FIELD_BYTES: usize = 512;

/// Why an origin is not established (**designer's calls**: one code for
/// each rule of the contract, so the page and the record can name it).
pub mod reason {
    /// The candidate version is in more than one non-status index (the
    /// same package version from two sources).
    pub const AMBIGUOUS: &str = "ambiguous";
    /// No index of apt's lists holds the candidate version.
    pub const NOT_IN_LISTS: &str = "not_in_lists";
    /// The index holding the candidate is not one `apt-get indextargets`
    /// reports, or its fields could not be read.
    pub const NO_INDEX: &str = "no_index";
    /// The source entry (`Sourcesentry`) could not be read or parsed, or
    /// names another repository.
    pub const SOURCE_UNPARSED: &str = "source_unparsed";
    /// The source entry has an option outside the accepted set: `trusted`,
    /// an `allow-*` option, a validity override, or one unknown.
    pub const SOURCE_OPTION: &str = "source_option";
    /// The source's `Signed-By` is a fingerprint selector, carries a `!`
    /// subkey restriction, embeds a key, or has a form not supported
    /// (P314 ruling 1).
    pub const SIGNED_BY_UNSUPPORTED: &str = "signed_by_unsupported";
    /// No explicit source `Signed-By`, and the Release file has a
    /// `Signed-By` field: inherited policy, not supported (P315 ruling 1).
    pub const RELEASE_SIGNED_BY: &str = "release_signed_by";
    /// apt's configuration allows insecure, weak or downgraded
    /// repositories, or moves the trusted keyrings.
    pub const INSECURE_SETTING: &str = "insecure_setting";
    /// apt's configuration disables or changes the Release file's date or
    /// validity checks (P314 ruling 2).
    pub const VALIDITY_CHECK_DISABLED: &str = "validity_check_disabled";
    /// apt's configuration could not be read.
    pub const CONFIG_UNREADABLE: &str = "config_unreadable";
    /// The lists hold neither `InRelease` nor `Release` with
    /// `Release.gpg` for the source.
    pub const NO_RELEASE_FILE: &str = "no_release_file";
    /// A key file of the effective keyring is missing, unreadable, or one
    /// a user other than root could change; or the legacy
    /// `/etc/apt/trusted.gpg` exists.
    pub const KEYRING_UNUSABLE: &str = "keyring_unusable";
    /// `sqv` is not a trusted executable, or the crypto policy apt uses
    /// could not be matched.
    pub const VERIFIER_UNAVAILABLE: &str = "verifier_unavailable";
    /// The desk's own `sqv` run verified no signature.
    pub const SIGNATURE_UNVERIFIED: &str = "signature_unverified";
    /// The authenticated Release file could not be parsed, or lacks a
    /// `Date`.
    pub const RELEASE_UNPARSED: &str = "release_unparsed";
    /// The Release file's `Date` is in the future.
    pub const RELEASE_FROM_FUTURE: &str = "release_from_future";
    /// The Release file's `Valid-Until` has passed, or its `Date` is older
    /// than apt's `Max-ValidTime` allows.
    pub const RELEASE_EXPIRED: &str = "release_expired";
    /// The index's uncompressed digest and size are not the ones the
    /// authenticated Release file lists for its `MetaKey`.
    pub const HASH_CHAIN: &str = "hash_chain";
    /// The index is kept in a compression the wrapper does not read
    /// (P314 ruling 3: only none and `lz4`).
    pub const COMPRESSION_UNSUPPORTED: &str = "compression_unsupported";
    /// The index is larger than the wrapper reads.
    pub const INDEX_TOO_LARGE: &str = "index_too_large";
    /// The verified index holds no stanza (or more than one) for the
    /// package at the candidate version, or it has no `SHA256`.
    pub const STANZA_MISSING: &str = "stanza_missing";

    /// Every code, sorted.
    pub const ALL: [&str; 21] = [
        AMBIGUOUS,
        COMPRESSION_UNSUPPORTED,
        CONFIG_UNREADABLE,
        HASH_CHAIN,
        INDEX_TOO_LARGE,
        INSECURE_SETTING,
        KEYRING_UNUSABLE,
        NO_INDEX,
        NO_RELEASE_FILE,
        NOT_IN_LISTS,
        RELEASE_EXPIRED,
        RELEASE_FROM_FUTURE,
        RELEASE_SIGNED_BY,
        RELEASE_UNPARSED,
        SIGNATURE_UNVERIFIED,
        SIGNED_BY_UNSUPPORTED,
        SOURCE_OPTION,
        SOURCE_UNPARSED,
        STANZA_MISSING,
        VALIDITY_CHECK_DISABLED,
        VERIFIER_UNAVAILABLE,
    ];

    /// Whether `s` is one of the codes above.
    pub fn known(s: &str) -> bool {
        ALL.contains(&s)
    }
}

/// One candidate's origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AptOrigin {
    pub package: String,
    /// The candidate version the plan resolved.
    pub version: String,
    /// Why the origin is not established, sorted, each once; empty when it
    /// is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
    /// The candidate's index as `apt-get indextargets` reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<IndexFields>,
    /// The candidate's index, uncompressed, as the authenticated Release
    /// file lists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<PackagesDigest>,
    /// The candidate stanza's `SHA256` field: the package file's digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stanza_sha256: Option<String>,
    /// The signer policy and the effective keyring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<Signer>,
    /// The primary-key fingerprints the desk's own `sqv` run printed, one
    /// per valid signature, sorted, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verified: Vec<String>,
    /// The authenticated Release file's dates (Unix seconds): recorded,
    /// not frozen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseDates>,
}

/// The candidate's index, as `apt-get indextargets` reports it. A field the
/// Release file leaves unset is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexFields {
    pub repo_uri: String,
    pub base_uri: String,
    pub meta_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// The source entry, `<file>:<n>`.
    pub sourcesentry: String,
}

/// The index's uncompressed bytes, as the Release file lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackagesDigest {
    pub sha256: String,
    pub size: u64,
}

/// Which keys may sign the source (P314 ruling 1, P315 ruling 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignerPolicy {
    /// The source's `Signed-By` names these key files.
    SourceKeyring,
    /// No `Signed-By` anywhere: every key file in apt's trusted parts
    /// directory.
    TrustedParts,
}

/// The signer policy and the effective keyring: each key file's path and
/// SHA-256, sorted by path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signer {
    pub policy: SignerPolicy,
    pub keyring: Vec<KeyFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyFile {
    pub path: String,
    pub sha256: String,
}

/// The authenticated Release file: its `Date` and `Valid-Until`, when it
/// expires under apt's settings (the earlier of `Valid-Until` and `Date`
/// plus `Max-ValidTime`; review P317-C3), and the SHA-256 of the payload
/// `sqv` authenticated (review P317-C4). Recorded, not frozen: a change of
/// any of them is a renewal ([`renewed`]), allowed only when everything
/// frozen is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseDates {
    pub date: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    pub sha256: String,
}

fn text_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_FIELD_BYTES && !s.chars().any(char::is_control)
}

fn opt_text_ok(s: Option<&str>) -> bool {
    s.is_none_or(text_ok)
}

/// An OpenPGP fingerprint as `sqv` prints it: 40 (v4) or 64 (v6)
/// upper-case hex digits.
pub fn fingerprint_ok(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
}

/// An absolute path without `.` or `..` components, control characters or
/// whitespace.
fn path_ok(s: &str) -> bool {
    text_ok(s)
        && s.starts_with('/')
        && !s.chars().any(char::is_whitespace)
        && s.split('/')
            .skip(1)
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

impl IndexFields {
    pub fn valid(&self) -> bool {
        text_ok(&self.repo_uri)
            && text_ok(&self.base_uri)
            && text_ok(&self.meta_key)
            && opt_text_ok(self.origin.as_deref())
            && opt_text_ok(self.label.as_deref())
            && opt_text_ok(self.suite.as_deref())
            && opt_text_ok(self.codename.as_deref())
            && opt_text_ok(self.component.as_deref())
            && opt_text_ok(self.architecture.as_deref())
            && text_ok(&self.sourcesentry)
    }
}

impl Signer {
    pub fn valid(&self) -> bool {
        !self.keyring.is_empty()
            && self.keyring.len() <= MAX_KEY_FILES
            && self.keyring.windows(2).all(|w| w[0].path < w[1].path)
            && self
                .keyring
                .iter()
                .all(|k| path_ok(&k.path) && sha256_ok(&k.sha256))
    }
}

impl AptOrigin {
    /// An origin with nothing resolved yet but the package and version,
    /// and `why` it is not established.
    pub fn unresolved(package: &str, version: &str, why: &str) -> AptOrigin {
        AptOrigin {
            package: package.to_owned(),
            version: version.to_owned(),
            unresolved: vec![why.to_owned()],
            index: None,
            packages: None,
            stanza_sha256: None,
            signer: None,
            verified: Vec::new(),
            release: None,
        }
    }

    /// Every rule of the contract held.
    pub fn established(&self) -> bool {
        self.unresolved.is_empty()
    }

    /// Adds a reason, keeping the list sorted and each once.
    pub fn add_reason(&mut self, why: &str) {
        if let Err(at) = self.unresolved.binary_search_by(|r| r.as_str().cmp(why)) {
            self.unresolved.insert(at, why.to_owned());
        }
    }

    /// Whether the wrapper can have written it: every field within its
    /// grammar, the reasons known, sorted and each once, the fingerprints
    /// sorted and each once; an established origin with every field the
    /// contract freezes.
    pub fn valid(&self) -> bool {
        let fields = deb_package_ok(&self.package)
            && deb_version_ok(&self.version)
            && self.unresolved.iter().all(|r| reason::known(r))
            && self.unresolved.windows(2).all(|w| w[0] < w[1])
            && self.index.as_ref().is_none_or(IndexFields::valid)
            && self.packages.as_ref().is_none_or(|p| sha256_ok(&p.sha256))
            && self.stanza_sha256.as_deref().is_none_or(sha256_ok)
            && self.signer.as_ref().is_none_or(Signer::valid)
            && self.verified.len() <= MAX_FINGERPRINTS
            && self.verified.iter().all(|f| fingerprint_ok(f))
            && self.verified.windows(2).all(|w| w[0] < w[1])
            && self.release.as_ref().is_none_or(|r| sha256_ok(&r.sha256));
        fields
            && (!self.established()
                || (self.index.is_some()
                    && self.packages.is_some()
                    && self.stanza_sha256.is_some()
                    && self.signer.is_some()
                    && !self.verified.is_empty()
                    && self.release.is_some()))
    }

    /// What the click freezes: everything but the Release file's dates.
    fn frozen(&self) -> AptOrigin {
        AptOrigin {
            release: None,
            ..self.clone()
        }
    }
}

/// A list of origins as the wrapper and the desk carry it: at most
/// [`MAX_ORIGINS`], each valid, sorted by package, each package once.
pub fn origins_ok(v: &[AptOrigin]) -> bool {
    v.len() <= MAX_ORIGINS
        && v.iter().all(AptOrigin::valid)
        && v.windows(2).all(|w| w[0].package < w[1].package)
}

/// Whether `now` (resolved again) stands for the origin the click froze,
/// `frozen`: both established, and every frozen field equal (P314 ruling
/// 2, P315 ruling 2). Only the Release file's dates may differ.
pub fn equivalent(frozen: &AptOrigin, now: &AptOrigin) -> bool {
    frozen.established() && now.established() && frozen.frozen() == now.frozen()
}

/// Whether the Release file was renewed between the two: equivalent, with
/// other dates (recorded in the run's record).
pub fn renewed(frozen: &AptOrigin, now: &AptOrigin) -> bool {
    equivalent(frozen, now) && frozen.release != now.release
}

/// Review P317-C1: every requested package the effect set installs (its
/// top-level packages, `installing`) has a frozen origin; else the first
/// that has none. A card package that became upgradable after the click
/// ends the item *changed since the click*.
pub fn covered(frozen: &[AptOrigin], installing: &[String]) -> Result<(), String> {
    match installing
        .iter()
        .find(|p| !frozen.iter().any(|f| &f.package == *p))
    {
        Some(p) => Err(p.clone()),
        None => Ok(()),
    }
}

/// Review P317-C3: an accepted origin whose Release file has expired by
/// `now`, the package that has, if any.
pub fn expired_at(origins: &[AptOrigin], now: i64) -> Option<&str> {
    origins
        .iter()
        .find(|o| {
            o.release
                .as_ref()
                .is_none_or(|r| r.expires.is_some_and(|e| e <= now))
        })
        .map(|o| o.package.as_str())
}

/// Compares the frozen set with the one resolved again: `Ok` when every
/// frozen origin has an equivalent one; else the first package that does
/// not, and why (`changed`, or the codes that leave it unresolved now).
pub fn compare(frozen: &[AptOrigin], now: &[AptOrigin]) -> Result<(), (String, String)> {
    for f in frozen {
        match now.iter().find(|n| n.package == f.package) {
            None => return Err((f.package.clone(), "no candidate origin now".into())),
            Some(n) if !n.established() => {
                return Err((
                    f.package.clone(),
                    format!("unresolved now: {}", n.unresolved.join(", ")),
                ));
            }
            Some(n) if !equivalent(f, n) => {
                let what = if n.version != f.version {
                    format!("candidate {} instead of {}", n.version, f.version)
                } else {
                    "its source, keys, index or package file changed".to_owned()
                };
                return Err((f.package.clone(), what));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn origin(package: &str, fp: &str) -> AptOrigin {
        AptOrigin {
            package: package.into(),
            version: "1.1-1".into(),
            unresolved: Vec::new(),
            index: Some(IndexFields {
                repo_uri: "copy:/srv/demo/repo/".into(),
                base_uri: "copy:/srv/demo/repo/dists/stable/".into(),
                meta_key: "main/binary-amd64/Packages".into(),
                origin: Some("demo".into()),
                label: Some("demo".into()),
                suite: Some("stable".into()),
                codename: Some("stable".into()),
                component: Some("main".into()),
                architecture: Some("amd64".into()),
                sourcesentry: "/etc/apt/sources.list.d/demo.sources:1".into(),
            }),
            packages: Some(PackagesDigest {
                sha256: "a".repeat(64),
                size: 471,
            }),
            stanza_sha256: Some("b".repeat(64)),
            signer: Some(Signer {
                policy: SignerPolicy::SourceKeyring,
                keyring: vec![KeyFile {
                    path: "/usr/share/keyrings/demo.pgp".into(),
                    sha256: "c".repeat(64),
                }],
            }),
            verified: vec![fp.into()],
            release: Some(ReleaseDates {
                date: 1_800_000_000,
                valid_until: None,
                expires: None,
                sha256: "f".repeat(64),
            }),
        }
    }

    const A: &str = "9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C";
    const B: &str = "04B54C3CDCA79751B16BC6B5225629DF75B188BD";

    #[test]
    fn reason_codes_are_sorted_and_known() {
        assert!(reason::ALL.windows(2).all(|w| w[0] < w[1]));
        assert!(reason::ALL.iter().all(|r| reason::known(r)));
        assert!(!reason::known("other"));
    }

    #[test]
    fn an_established_origin_is_valid_and_round_trips() {
        let o = origin("demo-agent", A);
        assert!(o.valid() && o.established());
        let j = serde_json::to_string(&o).unwrap();
        assert_eq!(serde_json::from_str::<AptOrigin>(&j).unwrap(), o);
        // An established origin missing a frozen field is not one the
        // wrapper writes.
        let mut missing = o.clone();
        missing.verified.clear();
        assert!(!missing.valid());
        let mut bad = o;
        bad.unresolved = vec!["made_up".into()];
        assert!(!bad.valid());
    }

    #[test]
    fn an_equivalent_renewal_only_changes_the_dates() {
        let f = origin("demo-agent", A);
        let mut n = f.clone();
        n.release = Some(ReleaseDates {
            date: 1_800_086_400,
            valid_until: Some(1_800_700_000),
            expires: None,
            sha256: "f".repeat(64),
        });
        assert!(equivalent(&f, &n) && renewed(&f, &n));
        assert_eq!(compare(std::slice::from_ref(&f), &[n]), Ok(()));
        // Anything frozen differs: not equivalent.
        let mut other = f.clone();
        other.stanza_sha256 = Some("d".repeat(64));
        assert!(!equivalent(&f, &other));
        let mut keyring = f.clone();
        keyring.signer.as_mut().unwrap().keyring[0].sha256 = "e".repeat(64);
        assert!(!equivalent(&f, &keyring));
    }

    /// P315 ruling 2: the keyring allows A and B; A signed at the click and
    /// B signs the renewal: not equivalent, so *changed since the click*.
    #[test]
    fn a_renewal_signed_by_another_key_is_a_change() {
        let f = origin("demo-agent", A);
        let mut n = f.clone();
        n.verified = vec![B.into()];
        n.release = Some(ReleaseDates {
            date: 1_800_086_400,
            valid_until: None,
            expires: None,
            sha256: "f".repeat(64),
        });
        assert!(!equivalent(&f, &n));
        let (package, why) = compare(&[f], &[n]).unwrap_err();
        assert_eq!(package, "demo-agent");
        assert!(why.contains("changed"), "{why}");
    }

    /// Review P317-C1, the A/B case: a card names A and B; only A's origin
    /// was frozen; B became upgradable: not covered.
    #[test]
    fn a_newly_upgradable_card_package_is_not_covered() {
        let f = origin("demo-a", A);
        assert_eq!(
            covered(std::slice::from_ref(&f), &["demo-a".into()]),
            Ok(())
        );
        assert_eq!(
            covered(&[f], &["demo-a".into(), "demo-b".into()]),
            Err("demo-b".into())
        );
    }

    /// Review P317-C4: a Release republished with the same dates but other
    /// content is a renewal, recorded.
    #[test]
    fn a_digest_only_change_is_a_renewal() {
        let f = origin("demo-agent", A);
        let mut n = f.clone();
        n.release.as_mut().unwrap().sha256 = "e".repeat(64);
        assert!(equivalent(&f, &n) && renewed(&f, &n));
    }

    /// Review P317-C3: an accepted origin past its Release's expiry.
    #[test]
    fn expiry_is_checked_against_the_time_given() {
        let mut o = origin("demo-agent", A);
        o.release.as_mut().unwrap().expires = Some(100);
        assert_eq!(expired_at(std::slice::from_ref(&o), 99), None);
        assert_eq!(expired_at(&[o], 100), Some("demo-agent"));
    }

    #[test]
    fn an_unresolved_origin_is_never_equivalent() {
        let f = origin("demo-agent", A);
        let mut n = f.clone();
        n.add_reason(reason::RELEASE_EXPIRED);
        assert!(!equivalent(&f, &n));
        let (_, why) = compare(&[f], &[n]).unwrap_err();
        assert!(why.contains(reason::RELEASE_EXPIRED), "{why}");
    }

    #[test]
    fn reasons_stay_sorted_and_single() {
        let mut o = AptOrigin::unresolved("demo-agent", "1.1-1", reason::NOT_IN_LISTS);
        o.add_reason(reason::AMBIGUOUS);
        o.add_reason(reason::NOT_IN_LISTS);
        assert_eq!(o.unresolved, vec![reason::AMBIGUOUS, reason::NOT_IN_LISTS]);
        assert!(o.valid() && !o.established());
    }

    #[test]
    fn a_list_is_sorted_by_package() {
        let a = origin("demo-a", A);
        let b = origin("demo-b", A);
        assert!(origins_ok(&[a.clone(), b.clone()]));
        assert!(!origins_ok(&[b, a]));
    }
}
