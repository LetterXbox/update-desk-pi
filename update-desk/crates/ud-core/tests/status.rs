use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use ud_core::catalog::{Catalog, Record};
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState, Observation};
use ud_core::status::{
    AxisState, CantVerify, Decision, DisplayStatus, Freshness, Guarantee, NotReady, approval_ready,
    derive,
};
use ud_core::version::Release;

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-22T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn catalog() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"))
        .unwrap()
}

fn rec(id: &str) -> Record {
    catalog().record(id).unwrap().clone()
}

fn obs(record: &str, axis: Axis, state: ObsState, age: Duration) -> Observation {
    let finished = now() - age;
    Observation {
        seq: 1,
        check_id: 1,
        origin: CheckOrigin::Owner,
        catalog_rev: 1,
        probe_rev: 1,
        scope_rev: 1,
        started_seq: 1,
        started_at: finished - Duration::seconds(5),
        obs: NewObservation::new(record, axis, state, finished),
    }
}

fn installed(v: &str, age_h: i64) -> Observation {
    let mut o = obs(
        "example-cli",
        Axis::Installed,
        ObsState::Verified,
        Duration::hours(age_h),
    );
    o.obs.parsed_version = Some(v.into());
    o
}

fn upstream(versions: &[&str], age_h: i64) -> Observation {
    let mut o = obs(
        "example-cli",
        Axis::Upstream,
        ObsState::Fetched,
        Duration::hours(age_h),
    );
    o.obs.releases = versions
        .iter()
        .map(|v| {
            let mut r = Release::new(v);
            r.tags.push("latest".into());
            r
        })
        .collect();
    o
}

fn ctx() -> Decision {
    Decision {
        now: now(),
        in_scope: true,
        fresh: Freshness::product_default(),
    }
}

#[test]
fn product_default_freshness() {
    let f = Freshness::product_default();
    assert_eq!(f.display, Duration::hours(36));
    assert_eq!(f.approval, Duration::hours(24));
}

#[test]
fn update_available_within_pin() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", 1)),
        Some(&upstream(&["3.4.0", "3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(
        s.display,
        DisplayStatus::UpdateAvailable { to: "3.5.0".into() }
    );
    assert_eq!(s.latest_eligible.as_deref(), Some("3.5.0"));
}

#[test]
fn no_newer_in_channel_when_current() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.5.0", 1)),
        Some(&upstream(&["3.4.0", "3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(s.display, DisplayStatus::NoNewerInChannel);
}

#[test]
fn outside_pin_only_is_major_review() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.5.0", 1)),
        Some(&upstream(&["3.5.0", "4.0.0"], 1)),
        &ctx(),
    );
    assert_eq!(s.display, DisplayStatus::MajorReview { to: "4.0.0".into() });
    assert_eq!(s.latest_upstream.as_deref(), Some("4.0.0"));
    assert_eq!(s.latest_eligible.as_deref(), Some("3.5.0"));
}

#[test]
fn stale_installed_is_cant_verify() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", 37)),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Installed,
            state: AxisState::Stale,
            detail: None,
        })
    );
    assert_eq!(s.installed.state, AxisState::Stale);
    // The old value is still shown, labelled historical.
    assert_eq!(s.installed.version.as_deref(), Some("3.4.0"));
    assert!(s.installed.historical);
}

#[test]
fn stale_upstream_is_cant_verify() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", 1)),
        Some(&upstream(&["3.5.0"], 40)),
        &ctx(),
    );
    assert!(matches!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Upstream,
            state: AxisState::Stale,
            ..
        })
    ));
}

#[test]
fn fetch_failed_keeps_reason() {
    let mut up = obs(
        "example-cli",
        Axis::Upstream,
        ObsState::FetchFailed,
        Duration::hours(1),
    );
    up.obs.error_class = Some("http_503".into());
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", 1)),
        Some(&up),
        &ctx(),
    );
    assert_eq!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Upstream,
            state: AxisState::Observed(ObsState::FetchFailed),
            detail: Some("http_503".into()),
        })
    );
}

#[test]
fn offline_and_access_denied_are_cant_verify() {
    for st in [ObsState::Offline, ObsState::AccessDenied, ObsState::Unknown] {
        let i = obs("example-cli", Axis::Installed, st, Duration::hours(1));
        let s = derive(
            &rec("example-cli"),
            Some(&i),
            Some(&upstream(&["3.5.0"], 1)),
            &ctx(),
        );
        assert!(
            matches!(&s.display, DisplayStatus::CantVerify(c) if c.state == AxisState::Observed(st)),
            "{st:?}: {:?}",
            s.display
        );
    }
}

#[test]
fn not_checked_is_cant_verify() {
    let s = derive(
        &rec("example-cli"),
        None,
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert!(matches!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Installed,
            state: AxisState::NotChecked,
            ..
        })
    ));
}

#[test]
fn excluded_wins() {
    let mut r = rec("example-cli");
    r.kind = ud_core::catalog::Kind::ExcludedEntry;
    let s = derive(
        &r,
        Some(&installed("3.4.0", 1)),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(s.display, DisplayStatus::Excluded);
    let s = derive(&rec("demo-legacy-alias"), None, None, &ctx());
    assert_eq!(s.display, DisplayStatus::Excluded);
}

#[test]
fn self_managed_and_not_monitored() {
    let mut r = rec("example-cli");
    r.kind = ud_core::catalog::Kind::SelfManaged;
    let s = derive(&r, None, None, &ctx());
    assert_eq!(s.display, DisplayStatus::SelfManaged);
    let mut c = ctx();
    c.in_scope = false;
    let s = derive(&rec("example-cli"), None, None, &c);
    assert_eq!(s.display, DisplayStatus::NotMonitored);
}

#[test]
fn no_adapter_is_no_checker() {
    // demo-remote-os has neither an installed probe nor an upstream adapter.
    let s = derive(&rec("demo-remote-os"), None, None, &ctx());
    assert_eq!(s.display, DisplayStatus::NoChecker);
    // Installed probe but no upstream adapter.
    let mut r = rec("example-cli");
    r.upstream = None;
    let s = derive(&r, Some(&installed("3.4.0", 1)), None, &ctx());
    assert_eq!(s.display, DisplayStatus::NoChecker);
}

#[test]
fn cant_verify_outranks_no_checker() {
    let mut r = rec("example-cli");
    r.upstream = None;
    let i = obs(
        "example-cli",
        Axis::Installed,
        ObsState::Offline,
        Duration::hours(1),
    );
    let s = derive(&r, Some(&i), None, &ctx());
    assert!(matches!(s.display, DisplayStatus::CantVerify(_)));
}

#[test]
fn opaque_scheme_never_no_newer() {
    let mut r = rec("example-cli");
    let up = r.upstream.as_mut().unwrap();
    up.scheme = ud_core::version::Scheme::Opaque;
    up.constraint = None;
    for (inst, rel) in [("build-7", "build-7"), ("build-7", "build-8")] {
        let s = derive(
            &r,
            Some(&installed(inst, 1)),
            Some(&upstream(&[rel], 1)),
            &ctx(),
        );
        assert!(
            matches!(
                &s.display,
                DisplayStatus::CantVerify(CantVerify {
                    state: AxisState::NotComparable,
                    ..
                })
            ),
            "{inst} vs {rel}: {:?}",
            s.display
        );
    }
}

#[test]
fn unparseable_installed_version_is_cant_verify() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("v3.4.0-weird build", 1)),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert!(matches!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Installed,
            state: AxisState::NotComparable,
            ..
        })
    ));
}

#[test]
fn future_finished_at_is_clock_suspect() {
    let mut i = installed("3.4.0", 0);
    i.obs.finished_at = now() + Duration::minutes(6);
    let s = derive(
        &rec("example-cli"),
        Some(&i),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(s.installed.state, AxisState::ClockSuspect);
    assert!(matches!(s.display, DisplayStatus::CantVerify(_)));
    // Within 5 minutes is tolerated.
    i.obs.finished_at = now() + Duration::minutes(4);
    let s = derive(
        &rec("example-cli"),
        Some(&i),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(s.installed.state, AxisState::Observed(ObsState::Verified));
}

fn ready_row(age_h: i64) -> ud_core::status::RowStatus {
    derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", age_h)),
        Some(&upstream(&["3.5.0"], age_h)),
        &ctx(),
    )
}

#[test]
fn approval_ready_when_every_condition_holds() {
    assert_eq!(
        approval_ready(&ready_row(1), Some(Guarantee::EnforcedTopLevel), true),
        Ok(())
    );
}

#[test]
fn metadata_only_not_approval_ready() {
    let mut i = installed("3.4.0", 1);
    i.obs.state = ObsState::MetadataOnly;
    let s = derive(
        &rec("example-cli"),
        Some(&i),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    // Display may still say an update is available …
    assert!(matches!(s.display, DisplayStatus::UpdateAvailable { .. }));
    // … but the row is not selectable.
    assert_eq!(
        approval_ready(&s, Some(Guarantee::EnforcedTopLevel), true),
        Err(NotReady::InstalledNotVerified)
    );
}

#[test]
fn approval_requires_24h() {
    assert_eq!(
        approval_ready(&ready_row(25), Some(Guarantee::EnforcedTopLevel), true),
        Err(NotReady::EvidenceTooOld {
            axis: Axis::Installed
        })
    );
    assert_eq!(
        approval_ready(&ready_row(23), Some(Guarantee::EnforcedTopLevel), true),
        Ok(())
    );
}

#[test]
fn version_only_guarantee_not_ready() {
    assert_eq!(
        approval_ready(&ready_row(1), Some(Guarantee::VersionOnly), true),
        Err(NotReady::ArtifactNotFrozen)
    );
    assert_eq!(
        approval_ready(&ready_row(1), Some(Guarantee::IndexChecked), true),
        Err(NotReady::PackageBytesCanChange)
    );
    assert_eq!(
        approval_ready(&ready_row(1), None, true),
        Err(NotReady::NoUpdateTemplate)
    );
}

#[test]
fn remote_artifact_delivery_not_ready_in_v1() {
    assert_eq!(
        approval_ready(&ready_row(1), Some(Guarantee::EnforcedTopLevel), false),
        Err(NotReady::RemoteStagingUnavailable)
    );
}

#[test]
fn nothing_to_update_not_ready() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.5.0", 1)),
        Some(&upstream(&["3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(
        approval_ready(&s, Some(Guarantee::EnforcedTopLevel), true),
        Err(NotReady::NothingToUpdate)
    );
}

#[test]
fn never_says_up_to_date() {
    let ages = [1, 30, 40];
    let installs = ["3.4.0", "3.5.0", "4.0.0", "garbage version"];
    let ups: [&[&str]; 3] = [&["3.5.0"], &["3.5.0", "4.0.0"], &[]];
    let mut texts = Vec::new();
    for id in ["example-cli", "demo-remote-os", "demo-legacy-alias"] {
        for a in ages {
            for i in installs {
                for u in ups {
                    let s = derive(
                        &rec(id),
                        Some(&installed(i, a)),
                        Some(&upstream(u, a)),
                        &ctx(),
                    );
                    texts.push(s.display.label().to_owned());
                    texts.push(s.display.describe());
                    for g in [
                        Some(Guarantee::EnforcedTopLevel),
                        Some(Guarantee::VersionOnly),
                        None,
                    ] {
                        if let Err(e) = approval_ready(&s, g, a % 2 == 0) {
                            texts.push(e.to_string());
                        }
                    }
                }
            }
        }
    }
    for st in [
        ObsState::Offline,
        ObsState::FetchFailed,
        ObsState::RateLimited,
        ObsState::NoSource,
    ] {
        texts.push(AxisState::Observed(st).describe());
    }
    for st in [
        AxisState::Stale,
        AxisState::ClockSuspect,
        AxisState::NotChecked,
        AxisState::NotComparable,
    ] {
        texts.push(st.describe());
    }
    assert!(texts.len() > 100);
    for t in &texts {
        let l = t.to_lowercase();
        assert!(
            !l.contains("up to date") && !l.contains("up-to-date"),
            "{t:?}"
        );
    }
}

// --- Astra M1-A findings 2 and 3 ---

#[test]
fn metadata_only_never_no_newer() {
    let mut i = installed("3.5.0", 1);
    i.obs.state = ObsState::MetadataOnly;
    let s = derive(
        &rec("example-cli"),
        Some(&i),
        Some(&upstream(&["3.4.0", "3.5.0"], 1)),
        &ctx(),
    );
    assert_eq!(
        s.display,
        DisplayStatus::CantVerify(CantVerify {
            axis: Axis::Installed,
            state: AxisState::Observed(ObsState::MetadataOnly),
            detail: Some(
                "no newer release found; confirming needs a probe that runs the program".into()
            ),
        })
    );
}

#[test]
fn major_only_is_not_approval_ready() {
    // Installed 3.5.0, pin >=3,<4, upstream only 4.0.0: nothing eligible.
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.5.0", 1)),
        Some(&upstream(&["4.0.0"], 1)),
        &ctx(),
    );
    assert!(matches!(s.display, DisplayStatus::MajorReview { .. }));
    assert_eq!(s.eligible_update, None);
    assert_eq!(
        approval_ready(&s, Some(Guarantee::EnforcedTopLevel), true),
        Err(NotReady::OutsidePinOnly)
    );
}

#[test]
fn major_review_with_in_pin_update_is_ready_for_the_in_pin_target() {
    let s = derive(
        &rec("example-cli"),
        Some(&installed("3.4.0", 1)),
        Some(&upstream(&["3.5.0", "4.0.0"], 1)),
        &ctx(),
    );
    assert!(matches!(s.display, DisplayStatus::MajorReview { .. }));
    assert_eq!(s.eligible_update.as_deref(), Some("3.5.0"));
    assert_eq!(
        approval_ready(&s, Some(Guarantee::EnforcedTopLevel), true),
        Ok(())
    );
}

fn digest_record(channel: &str, constraint: Option<&str>) -> Record {
    let mut r = rec("example-cli");
    let up = r.upstream.as_mut().unwrap();
    up.scheme = ud_core::version::Scheme::DockerDigest;
    up.channel = channel.parse().unwrap();
    up.constraint = constraint.map(|c| {
        ud_core::version::Constraint::parse(ud_core::version::Scheme::DockerDigest, c).unwrap()
    });
    r
}

fn dg(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

fn digest_upstream(tagged: &[(&str, String)]) -> Observation {
    let mut o = obs(
        "example-cli",
        Axis::Upstream,
        ObsState::Fetched,
        Duration::hours(1),
    );
    o.obs.releases = tagged
        .iter()
        .map(|(tag, d)| {
            let mut r = Release::new(d);
            r.tags.push((*tag).into());
            r
        })
        .collect();
    o
}

#[test]
fn digest_respects_channel_and_pin() {
    let up = digest_upstream(&[("latest", dg('b')), ("production", dg('a'))]);
    // Following production: its digest equals the installed one.
    let s = derive(
        &digest_record("production", None),
        Some(&installed(&dg('a'), 1)),
        Some(&up),
        &ctx(),
    );
    assert_eq!(s.display, DisplayStatus::NoNewerInChannel);
    // Following latest: the tag moved.
    let s = derive(
        &digest_record("latest", None),
        Some(&installed(&dg('a'), 1)),
        Some(&up),
        &ctx(),
    );
    assert_eq!(s.display, DisplayStatus::UpdateAvailable { to: dg('b') });
    assert_eq!(s.eligible_update, Some(dg('b')));
    // Pinned to the installed digest: the moved tag is outside the pin.
    let pin = format!("={}", dg('a'));
    let s = derive(
        &digest_record("latest", Some(&pin)),
        Some(&installed(&dg('a'), 1)),
        Some(&up),
        &ctx(),
    );
    assert!(
        matches!(s.display, DisplayStatus::MajorReview { .. }),
        "{:?}",
        s.display
    );
    assert_eq!(s.eligible_update, None);
    assert_eq!(
        approval_ready(&s, Some(Guarantee::Enforced), true),
        Err(NotReady::OutsidePinOnly)
    );
}

/// DESIGN 3.7.3: an OS row shows its claim. Found updates and *No newer*
/// stand while current; *Can't verify* names its reason; stale evidence
/// is stale whatever it claimed.
#[test]
fn os_row_shows_its_claim() {
    use ud_core::evidence::OsClaim;
    let cat = ud_core::catalog::Catalog::from_sources(
        &ud_core::catalog::CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
            records: vec![
                "id = \"os\"\nname = \"OS\"\nkind = \"os_packages\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"apt_updates\"\n"
                    .into(),
            ],
        },
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    let r = cat.record("os").unwrap();
    let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let obs = |claim: OsClaim, age: i64| {
        let state = match claim {
            OsClaim::Updates { .. } | OsClaim::NoNewer { .. } => ObsState::MetadataOnly,
            _ => ObsState::Unknown,
        };
        let mut o = NewObservation::new(
            "os",
            Axis::Installed,
            state,
            now - chrono::TimeDelta::hours(age),
        );
        o.os = Some(claim);
        Observation {
            seq: 1,
            check_id: 1,
            origin: CheckOrigin::Owner,
            catalog_rev: 1,
            probe_rev: 1,
            scope_rev: 1,
            started_seq: 1,
            started_at: o.finished_at,
            obs: o,
        }
    };
    let show = |o: Observation| {
        derive(
            r,
            Some(&o),
            None,
            &Decision {
                now,
                in_scope: true,
                fresh: Freshness::product_default(),
            },
        )
        .display
    };
    assert!(matches!(
        show(obs(
            OsClaim::Updates {
                count: 3,
                held: 0,
                refreshed: None
            },
            1
        )),
        DisplayStatus::PackageUpdates { count: 3, .. }
    ));
    assert_eq!(
        show(obs(OsClaim::NoNewer { refreshed: now }, 1)),
        DisplayStatus::NoNewerInChannel
    );
    match show(obs(
        OsClaim::CantVerify {
            reason: "no daily APT list refresh on host".into(),
        },
        1,
    )) {
        DisplayStatus::CantVerify(c) => {
            assert_eq!(
                c.detail.as_deref(),
                Some("no daily APT list refresh on host")
            );
        }
        other => panic!("{other:?}"),
    }
    match show(obs(OsClaim::NoNewer { refreshed: now }, 24 * 30)) {
        DisplayStatus::CantVerify(c) => assert_eq!(c.state, AxisState::Stale),
        other => panic!("{other:?}"),
    }
}

#[test]
fn package_update_count_reads_naturally() {
    assert_eq!(ud_core::status::package_updates(1), "1 package update");
    assert_eq!(ud_core::status::package_updates(0), "0 package updates");
    assert_eq!(ud_core::status::package_updates(3), "3 package updates");
}
