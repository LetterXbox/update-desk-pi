//! DESIGN 3.7.5: the installed reader and the upstream fit the record's
//! one version scheme.

use std::fs;

use chrono::{DateTime, Duration, Utc};
use ud_core::catalog::{Catalog, CatalogError, InstalledPart, Record};
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState, Observation};
use ud_core::status::{AxisState, CantVerify, Decision, DisplayStatus, Freshness, derive};
use ud_core::version::Release;

const HOSTS: &str = r#"
[[host]]
id = "demo-local"
name = "Demo local"
transport = "local"
"#;

fn load(installed: &str, upstream_extra: &str, scheme: &str) -> Result<Catalog, CatalogError> {
    let record = format!(
        r#"id = "demo-x"
name = "Demo X"
kind = "app"
host = "demo-local"

[installed]
{installed}

[upstream]
adapter = "github_releases"
repo = "example/tool"
scheme = "{scheme}"
channel = "stable"
{upstream_extra}
"#
    );
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fs::write(dir.path().join("hosts.toml"), HOSTS).unwrap();
    fs::create_dir(dir.path().join("records")).unwrap();
    fs::write(dir.path().join("records/demo-x.toml"), record).unwrap();
    Catalog::load(dir.path())
}

const DPKG: &str = "template = \"dpkg_version\"\npackage = \"example-tool\"";
const NPM: &str = "template = \"npm_global_version\"\npackage = \"example-tool\"";
const MAPPED: &str = "installed_part = \"debian_upstream\"";

fn mapped_record() -> Record {
    load(DPKG, MAPPED, "semver")
        .unwrap()
        .record("demo-x")
        .unwrap()
        .clone()
}

#[test]
fn dpkg_reader_under_semver_refused() {
    let e = load(DPKG, "", "semver").unwrap_err().to_string();
    assert!(
        e.contains("dpkg_version reader gives Debian versions"),
        "{e}"
    );
    for scheme in ["pep440", "calver", "opaque"] {
        assert!(load(DPKG, "", scheme).is_err(), "{scheme}");
    }
    // Fits: the debian scheme, or the mapping under another scheme.
    load(DPKG, "", "debian").unwrap();
    let r = mapped_record();
    assert_eq!(
        r.upstream.unwrap().installed_part,
        Some(InstalledPart::DebianUpstream)
    );
    // The mapping is refused where it does not apply.
    assert!(load(DPKG, MAPPED, "debian").is_err());
    assert!(load(NPM, MAPPED, "semver").is_err());
    assert!(load(DPKG, "installed_part = \"other\"", "semver").is_err());
}

#[test]
fn mapping_round_trips_through_sources() {
    let c = load(DPKG, MAPPED, "semver").unwrap();
    let back = Catalog::from_sources(
        &c.to_sources(),
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    assert_eq!(c, back);
}

#[test]
fn debian_upstream_part_drops_epoch_and_revision() {
    let p = InstalledPart::DebianUpstream;
    assert_eq!(p.apply("2.4.1-1").as_deref(), Some("2.4.1"));
    assert_eq!(p.apply("1:2.4.1-1+b2").as_deref(), Some("2.4.1"));
    assert_eq!(p.apply("2.4.1-rc1-3").as_deref(), Some("2.4.1-rc1"));
    assert_eq!(p.apply("2.4.1").as_deref(), Some("2.4.1"));
    assert_eq!(p.apply("x:2.4.1-1"), None);
    assert_eq!(p.apply("1:-1"), None);
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-29T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn obs(axis: Axis, state: ObsState) -> Observation {
    let finished = now() - Duration::hours(1);
    Observation {
        seq: 1,
        check_id: 1,
        origin: CheckOrigin::Owner,
        catalog_rev: 1,
        probe_rev: 1,
        scope_rev: 1,
        started_seq: 1,
        started_at: finished - Duration::seconds(5),
        obs: NewObservation::new("demo-x", axis, state, finished),
    }
}

fn status(r: &Record, installed: &str, releases: &[&str]) -> DisplayStatus {
    let mut i = obs(Axis::Installed, ObsState::MetadataOnly);
    i.obs.parsed_version = Some(installed.into());
    let mut u = obs(Axis::Upstream, ObsState::Fetched);
    u.obs.releases = releases.iter().map(|v| Release::new(v)).collect();
    let ctx = Decision {
        now: now(),
        in_scope: true,
        fresh: Freshness::product_default(),
    };
    derive(r, Some(&i), Some(&u), &ctx).display
}

#[test]
fn upstream_part_mapping_compares_without_revision() {
    let r = mapped_record();
    // Same upstream release, packaged with a revision and an epoch: not an
    // update (under semver, `2.4.1-1` alone would be a prerelease of 2.4.1).
    let same = status(&r, "1:2.4.1-1", &["2.4.1"]);
    assert!(
        !matches!(
            same,
            DisplayStatus::UpdateAvailable { .. } | DisplayStatus::MajorReview { .. }
        ),
        "{same:?}"
    );
    assert_eq!(
        status(&r, "1:2.4.1-1", &["2.4.1", "2.5.0"]),
        DisplayStatus::UpdateAvailable { to: "2.5.0".into() }
    );
}

#[test]
fn unparsable_version_not_comparable_never_update() {
    let r = mapped_record();
    for installed in ["2.4.1~rc1-1", "x:2.4.1-1", "not a version"] {
        let s = status(&r, installed, &["9.9.9"]);
        assert!(
            matches!(
                s,
                DisplayStatus::CantVerify(CantVerify {
                    axis: Axis::Installed,
                    state: AxisState::NotComparable,
                    ..
                })
            ),
            "{installed}: {s:?}"
        );
    }
}
