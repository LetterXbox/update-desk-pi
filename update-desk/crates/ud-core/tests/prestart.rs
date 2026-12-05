//! unit: the pre-start decision on the installed version read again
//! (DESIGN 14.1 item 6; PLAN Task 28 Part A).

use ud_core::click::{PreStart, prestart_decision};
use ud_core::version::Scheme;

fn changed(p: &PreStart) -> bool {
    matches!(p, PreStart::ChangedSinceClick(_))
}

#[test]
fn unchanged_starts_target_or_newer_is_up_to_date_else_changed() {
    let d = |now| prestart_decision(Scheme::Semver, "1.2.0", "1.3.0", now);
    assert_eq!(d(Some("1.2.0")), PreStart::Start);
    assert_eq!(d(Some("1.3.0")), PreStart::AlreadyUpToDate);
    assert_eq!(d(Some("1.4.0")), PreStart::AlreadyUpToDate);
    assert!(changed(&d(Some("1.2.1"))));
    assert!(changed(&d(Some("1.1.0"))));
    // Not installed any more.
    let gone = d(None);
    assert!(matches!(&gone, PreStart::ChangedSinceClick(w) if w.contains("no longer installed")));
    // A version the scheme cannot read is a change, never a start.
    let bad = d(Some("not-a-version"));
    assert!(matches!(&bad, PreStart::ChangedSinceClick(w) if w.contains("cannot be compared")));
}

#[test]
fn unordered_schemes_are_up_to_date_only_at_the_target() {
    let a = format!("sha256:{}", "a".repeat(64));
    let b = format!("sha256:{}", "b".repeat(64));
    let c = format!("sha256:{}", "c".repeat(64));
    let d = |now: &str| prestart_decision(Scheme::DockerDigest, &a, &b, Some(now));
    assert_eq!(d(&a), PreStart::Start);
    assert_eq!(d(&b), PreStart::AlreadyUpToDate);
    assert!(changed(&d(&c)));
    let o = |now| prestart_decision(Scheme::Opaque, "build-1", "build-2", Some(now));
    assert_eq!(o("build-1"), PreStart::Start);
    assert_eq!(o("build-2"), PreStart::AlreadyUpToDate);
    assert!(changed(&o("build-3")));
}

#[test]
fn debian_versions_compare_as_dpkg_does() {
    let d = |now| prestart_decision(Scheme::Debian, "2.4.1-1", "2.4.2-1", Some(now));
    assert_eq!(d("2.4.1-1"), PreStart::Start);
    assert_eq!(d("2.4.2-1"), PreStart::AlreadyUpToDate);
    assert_eq!(d("1:2.0-1"), PreStart::AlreadyUpToDate);
    assert!(changed(&d("2.4.1-2")));
}
