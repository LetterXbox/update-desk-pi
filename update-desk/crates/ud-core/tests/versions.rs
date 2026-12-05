use std::cmp::Ordering::{Equal, Greater, Less};

use ud_core::version::{Channel, Constraint, Release, Scheme, VersionError, compare, eligible};

fn lt(scheme: Scheme, a: &str, b: &str) {
    assert_eq!(
        compare(scheme, a, b).unwrap(),
        Less,
        "{a} < {b} ({scheme:?})"
    );
    assert_eq!(
        compare(scheme, b, a).unwrap(),
        Greater,
        "{b} > {a} ({scheme:?})"
    );
}

#[test]
fn semver_prerelease_sorts_before_release() {
    lt(Scheme::Semver, "3.5.0-rc.1", "3.5.0");
    lt(Scheme::Semver, "3.5.0-alpha", "3.5.0-alpha.1");
    lt(Scheme::Semver, "3.9.9", "3.10.0");
    assert_eq!(
        compare(Scheme::Semver, "1.2.3+build.1", "1.2.3+build.2").unwrap(),
        Equal
    );
}

#[test]
fn semver_is_strict_about_v_prefix() {
    // Normalising "v1.2.3" is the probe parser's job, not compare's.
    assert!(matches!(
        compare(Scheme::Semver, "v1.2.3", "1.2.3"),
        Err(VersionError::Invalid { .. })
    ));
}

#[test]
fn pep440_dev_release_post() {
    lt(Scheme::Pep440, "1.0.dev1", "1.0");
    lt(Scheme::Pep440, "1.0", "1.0.post1");
    lt(Scheme::Pep440, "1.0rc1", "1.0");
    assert_eq!(compare(Scheme::Pep440, "1.0", "1.0.0").unwrap(), Equal);
}

#[test]
fn debian_epoch_and_tilde() {
    lt(Scheme::Debian, "2.0", "1:1.0");
    lt(Scheme::Debian, "1.0~rc1", "1.0");
    lt(Scheme::Debian, "1.0~~", "1.0~");
    lt(Scheme::Debian, "1.0~", "1.0~rc1");
    // Letters sort before non-letters.
    lt(Scheme::Debian, "1.0a", "1.0.1");
    lt(Scheme::Debian, "1.0", "1.0a");
    lt(Scheme::Debian, "1.0-1", "1.0-2");
    lt(Scheme::Debian, "1.0-9", "1.0-10");
    lt(Scheme::Debian, "2.30-1", "2.30-1+deb13u1");
    assert_eq!(compare(Scheme::Debian, "0:1.0-1", "1.0-1").unwrap(), Equal);
    assert_eq!(compare(Scheme::Debian, "1.01", "1.1").unwrap(), Equal);
}

#[test]
fn debian_rejects_malformed() {
    for bad in ["", "a1.0", "1.0 1", "x:1.0", "1.0-", "-1.0"] {
        assert!(
            compare(Scheme::Debian, bad, "1.0").is_err(),
            "{bad:?} should be rejected"
        );
    }
}

#[test]
fn calver_numeric_components() {
    lt(Scheme::Calver, "2024.9.1", "2024.10.0");
    lt(Scheme::Calver, "24.04", "24.10");
    assert_eq!(
        compare(Scheme::Calver, "2024.10", "2024.10.0").unwrap(),
        Equal
    );
    assert!(compare(Scheme::Calver, "2024.x", "2024.1").is_err());
}

#[test]
fn opaque_never_orders() {
    assert_eq!(compare(Scheme::Opaque, "abc", "abc").unwrap(), Equal);
    assert!(matches!(
        compare(Scheme::Opaque, "abc", "abd"),
        Err(VersionError::Unordered)
    ));
    assert!(matches!(
        compare(Scheme::Opaque, "1.0", "2.0"),
        Err(VersionError::Unordered)
    ));
}

#[test]
fn docker_digest_equality_only_and_validated() {
    let a = format!("sha256:{}", "a".repeat(64));
    let b = format!("sha256:{}", "b".repeat(64));
    assert_eq!(compare(Scheme::DockerDigest, &a, &a).unwrap(), Equal);
    assert!(matches!(
        compare(Scheme::DockerDigest, &a, &b),
        Err(VersionError::Unordered)
    ));
    assert!(matches!(
        compare(Scheme::DockerDigest, "sha256:abc", "sha256:abc"),
        Err(VersionError::Invalid { .. })
    ));
}

fn rel(v: &str) -> Release {
    Release::new(v)
}

#[test]
fn pin_moves_newer_major_to_outside_pin() {
    let c = Constraint::parse(Scheme::Semver, ">=3, <4").unwrap();
    let releases = [rel("3.4.0"), rel("3.5.0"), rel("4.0.0"), rel("2.9.0")];
    let e = eligible(Scheme::Semver, &Channel::Stable, Some(&c), &releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("4.0.0"));
    assert_eq!(e.latest_eligible.as_deref(), Some("3.5.0"));
    assert!(e.outside_pin);
}

#[test]
fn no_pin_means_nothing_outside_pin() {
    let releases = [rel("3.4.0"), rel("4.0.0")];
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &releases);
    assert_eq!(e.latest_eligible.as_deref(), Some("4.0.0"));
    assert!(!e.outside_pin);
}

#[test]
fn stable_channel_filters_prereleases_before_comparison() {
    let releases = [rel("3.5.0"), rel("3.6.0-rc.1"), rel("4.0.0-beta.1")];
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("3.5.0"));
}

#[test]
fn prerelease_channel_semver_upper_bound_excludes_its_own_prereleases() {
    // Pinned behaviour: with ">=3, <4", 3.6.0-rc.1 is eligible, 4.0.0-rc.1 is not.
    let c = Constraint::parse(Scheme::Semver, ">=3, <4").unwrap();
    let releases = [rel("3.5.0"), rel("3.6.0-rc.1"), rel("4.0.0-rc.1")];
    let e = eligible(Scheme::Semver, &Channel::Any, Some(&c), &releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("4.0.0-rc.1"));
    assert_eq!(e.latest_eligible.as_deref(), Some("3.6.0-rc.1"));
    assert!(e.outside_pin);
}

#[test]
fn tag_channel_uses_tagged_releases_only() {
    let mut beta = rel("4.0.0-beta.2");
    beta.tags.push("next".into());
    let mut latest = rel("3.5.0");
    latest.tags.push("latest".into());
    let releases = [latest, beta, rel("3.9.0")];
    let e = eligible(
        Scheme::Semver,
        &Channel::Tag("latest".into()),
        None,
        &releases,
    );
    assert_eq!(e.latest_upstream.as_deref(), Some("3.5.0"));
}

#[test]
fn yanked_and_unparseable_releases_are_skipped_and_counted() {
    let mut y = rel("3.9.0");
    y.yanked = true;
    let releases = [rel("3.5.0"), y, rel("not-a-version")];
    let e = eligible(Scheme::Semver, &Channel::Stable, None, &releases);
    assert_eq!(e.latest_upstream.as_deref(), Some("3.5.0"));
    assert_eq!(e.unparsed, 1);
}

#[test]
fn opaque_scheme_has_no_latest() {
    let e = eligible(Scheme::Opaque, &Channel::Any, None, &[rel("a"), rel("b")]);
    assert_eq!(e.latest_upstream, None);
    assert_eq!(e.latest_eligible, None);
}

#[test]
fn constraint_rejects_garbage_and_ordering_on_opaque() {
    assert!(Constraint::parse(Scheme::Semver, ">=3, <<4").is_err());
    assert!(Constraint::parse(Scheme::Semver, "").is_err());
    assert!(Constraint::parse(Scheme::Opaque, ">=1").is_err());
    let d = Constraint::parse(Scheme::Debian, ">= 1:2.0, < 1:3").unwrap();
    assert!(d.matches("1:2.5-1").unwrap());
    assert!(!d.matches("2.5-1").unwrap());
}

#[test]
fn channel_parses() {
    assert_eq!("stable".parse::<Channel>().unwrap(), Channel::Stable);
    assert_eq!("any".parse::<Channel>().unwrap(), Channel::Any);
    assert_eq!(
        "latest".parse::<Channel>().unwrap(),
        Channel::Tag("latest".into())
    );
    assert!("-x".parse::<Channel>().is_err());
    assert!("a b".parse::<Channel>().is_err());
}

#[test]
fn digest_eligibility_uses_channel_and_pin() {
    let d = |c: char| format!("sha256:{}", c.to_string().repeat(64));
    let mut a = Release::new(&d('a'));
    a.tags.push("production".into());
    let mut b = Release::new(&d('b'));
    b.tags.push("latest".into());
    let rs = [a, b];
    let e = eligible(
        Scheme::DockerDigest,
        &Channel::Tag("production".into()),
        None,
        &rs,
    );
    assert_eq!(e.latest_upstream, Some(d('a')));
    assert_eq!(e.latest_eligible, Some(d('a')));
    let pin = Constraint::parse(Scheme::DockerDigest, &format!("={}", d('a'))).unwrap();
    let e = eligible(
        Scheme::DockerDigest,
        &Channel::Tag("latest".into()),
        Some(&pin),
        &rs,
    );
    assert_eq!(e.latest_upstream, Some(d('b')));
    assert_eq!(e.latest_eligible, None);
    assert!(e.outside_pin);
    // Two digests in one channel: no single answer.
    let e = eligible(Scheme::DockerDigest, &Channel::Any, None, &rs);
    assert_eq!(e.latest_upstream, None);
}
