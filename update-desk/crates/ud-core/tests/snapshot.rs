//! unit: canonical JSON, snapshot hashes and the approval gates
//! (DESIGN 4.3, 4.4; PLAN Task 10).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use ud_core::canonical::{CanonicalError, canonical_json};
use ud_core::plan::{
    Artifact, Destination, GuaranteeName, ObsRef, PlanItem, PlanStep, ProbeSpec, ProbeSpecs,
    RenderedPlan, StepEnv,
};
use ud_core::snapshot::{
    CoordinationChoice, Executor, GateError, Gates, build_snapshot, snapshot_sha256,
};
use ud_core::templates::{Parser, Stream};

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn env() -> StepEnv {
    StepEnv {
        path: "/usr/local/bin:/usr/bin:/bin".into(),
        lang: "C.UTF-8".into(),
        home: Some("/home/demo".into()),
    }
}

fn item(id: &str, installed: &str, target: &str) -> PlanItem {
    let probe = ProbeSpec::Argv {
        template: "registry_version@1".into(),
        argv: vec!["node".into(), "--version".into()],
        parser: Parser::FirstLine,
        stream: Stream::Stdout,
        env: env(),
    };
    PlanItem {
        record_id: id.into(),
        name: id.into(),
        not_ready: None,
        destination: Destination {
            host_id: "demo-local".into(),
            transport: "local".into(),
            ssh_destination: None,
            ssh_user: None,
            ssh_host: None,
            ssh_port: None,
            host_key_fingerprint: None,
            identity_path: None,
            identity_fingerprint: None,
            effective_user: Some("demo".into()),
            effective_uid: Some(1000),
        },
        installed_version: Some(installed.into()),
        installed_obs: Some(ObsRef {
            seq: 10,
            observed_at: t0(),
            observed_path: Some("/usr/local/bin/demo".into()),
        }),
        upstream_obs: Some(ObsRef {
            seq: 11,
            observed_at: t0(),
            observed_path: None,
        }),
        target_version: Some(target.into()),
        scheme: Some("semver".into()),
        channel: Some("latest".into()),
        guarantee: Some(GuaranteeName::EnforcedTopLevel),
        steps: vec![PlanStep {
            template: "npm_global_install@1".into(),
            resource: Some("demo-local/npm_global".into()),
            argv: vec![
                "/usr/bin/npm".into(),
                "install".into(),
                "--global".into(),
                "/state/artifacts/aa.tgz".into(),
            ],
            env: env(),
        }],
        artifact: Some(Artifact {
            sha512: "aa".into(),
            path: "/state/artifacts/aa.tgz".into(),
            size: 3,
            metadata_url: "https://registry.test/demo/1.1.0".into(),
            tarball_url: "https://registry.test/demo/-/demo-1.1.0.tgz".into(),
            integrity: "sha512-qq==".into(),
        }),
        restart: Vec::new(),
        coordination_group: None,
        coordination_members: Vec::new(),
        parent: None,
        probes: ProbeSpecs {
            installed: Some(probe.clone()),
            verify: Some(probe),
        },
        probe_rev: Some(3),
        unpinned: None,
        engine: None,
        inherited: Vec::new(),
    }
}

fn plan(items: Vec<PlanItem>) -> RenderedPlan {
    RenderedPlan {
        plan_id: "plan-1".into(),
        catalog_rev: 4,
        scope_rev: 2,
        rendered_at: t0(),
        app_build: "0.1.0".into(),
        items,
    }
}

fn build(
    p: &RenderedPlan,
    sel: &[&str],
    gates: &Gates,
    at: DateTime<Utc>,
) -> Result<ud_core::snapshot::Snapshot, GateError> {
    let sel: Vec<String> = sel.iter().map(|s| (*s).to_owned()).collect();
    build_snapshot(
        p,
        &sel,
        gates,
        "b-20261026-AAAAAAAA",
        at,
        Duration::hours(24),
        Executor::Desk,
    )
}

#[test]
fn canonical_json_key_order_independent() {
    let a: serde_json::Value =
        serde_json::from_str(r#"{"b":1,"a":{"y":[1,"x"],"x":null},"c":true}"#).unwrap();
    let b: serde_json::Value =
        serde_json::from_str(r#"{ "c": true, "a": { "x": null, "y": [1, "x"] }, "b": 1 }"#)
            .unwrap();
    assert_eq!(canonical_json(&a).unwrap(), canonical_json(&b).unwrap());
    assert_eq!(
        canonical_json(&a).unwrap(),
        br#"{"a":{"x":null,"y":[1,"x"]},"b":1,"c":true}"#.to_vec()
    );
    // Strings are escaped once, deterministically.
    assert_eq!(
        canonical_json(&json!("a\"\n")).unwrap(),
        br#""a\"\n""#.to_vec()
    );
}

#[test]
fn canonical_json_refuses_non_nfc_and_floats() {
    // "é" as e + combining acute is not NFC: refused, never normalized.
    assert!(matches!(
        canonical_json(&json!({ "argv": ["cafe\u{301}"] })),
        Err(CanonicalError::NotNfc(_))
    ));
    assert!(matches!(
        canonical_json(&json!({ "k\u{301}": 1 })),
        Err(CanonicalError::NotNfc(_))
    ));
    assert!(canonical_json(&json!({ "argv": ["caf\u{e9}"] })).is_ok());
    assert!(matches!(
        canonical_json(&json!(1.5)),
        Err(CanonicalError::Float)
    ));
    // A plan with a non-NFC argument cannot be approved.
    let mut i = item("demo", "1.0.0", "1.1.0");
    i.steps[0].argv.push("cafe\u{301}".into());
    assert!(matches!(
        build(&plan(vec![i]), &["demo"], &Gates::default(), t0()),
        Err(GateError::Canonical(_))
    ));
}

#[test]
fn hash_changes_when_any_field_changes() {
    let p = plan(vec![item("demo", "1.0.0", "1.1.0")]);
    let base = build(&p, &["demo"], &Gates::default(), t0() + Duration::hours(1)).unwrap();
    let h = snapshot_sha256(&base).unwrap();
    assert_eq!(h, snapshot_sha256(&base.clone()).unwrap());
    type Edit = Box<dyn Fn(&mut ud_core::snapshot::Snapshot)>;
    let edits: Vec<(&str, Edit)> = vec![
        (
            "argv",
            Box::new(|s| s.items[0].steps[0].argv[3] = "/state/artifacts/bb.tgz".into()),
        ),
        (
            "destination",
            Box::new(|s| s.items[0].destination.effective_uid = Some(0)),
        ),
        (
            "artifact hash",
            Box::new(|s| s.items[0].target.artifact.as_mut().unwrap().sha512 = "bb".into()),
        ),
        (
            "probe",
            Box::new(|s| {
                if let ProbeSpec::Argv { argv, .. } = &mut s.items[0].verify.probe {
                    argv[1] = "-v".into();
                }
            }),
        ),
        ("expiry", Box::new(|s| s.expires_at += Duration::hours(1))),
        ("env", Box::new(|s| s.items[0].steps[0].env.home = None)),
        ("executor", Box::new(|s| s.executor = Executor::Assistant)),
        (
            "target",
            Box::new(|s| s.items[0].verify.expect = "1.2.0".into()),
        ),
    ];
    for (what, f) in edits {
        let mut s = base.clone();
        f(&mut s);
        assert_ne!(snapshot_sha256(&s).unwrap(), h, "{what}");
    }
}

#[test]
fn snapshot_freezes_the_plan() {
    let p = plan(vec![item("demo", "1.0.0", "1.1.0")]);
    let s = build(&p, &["demo"], &Gates::default(), t0() + Duration::hours(1)).unwrap();
    let i = &s.items[0];
    assert_eq!(s.plan_id, "plan-1");
    assert_eq!(s.expires_at - s.approved_at, Duration::hours(24));
    assert_eq!(i.item_id, "i1");
    assert_eq!(i.steps[0].step_id, "i1.s1");
    assert_eq!(
        i.steps[0].resource.as_deref(),
        Some("demo-local/npm_global")
    );
    assert_eq!(i.installed.observation_seq, 10);
    assert_eq!(i.target.version, "1.1.0");
    assert_eq!(i.verify.expect, "1.1.0");
    assert_eq!(i.verify.observes, ["version", "path"]);
    assert_eq!(s.stop_conditions.len(), 6);
    // Round trip, and unknown fields are refused on load.
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(
        serde_json::from_value::<ud_core::snapshot::Snapshot>(json.clone()).unwrap(),
        s
    );
    let mut extra = json;
    extra["items"][0]["extra"] = json!(1);
    assert!(serde_json::from_value::<ud_core::snapshot::Snapshot>(extra).is_err());
}

#[test]
fn gate_rejects_stale_item() {
    let p = plan(vec![item("demo", "1.0.0", "1.1.0")]);
    assert!(build(&p, &["demo"], &Gates::default(), t0() + Duration::hours(23)).is_ok());
    assert!(matches!(
        build(&p, &["demo"], &Gates::default(), t0() + Duration::hours(25)),
        Err(GateError::Stale { .. })
    ));
    // Evidence from the future (clock moved backwards) is not fresh either.
    assert!(matches!(
        build(
            &p,
            &["demo"],
            &Gates::default(),
            t0() - Duration::minutes(1)
        ),
        Err(GateError::Stale { .. })
    ));
    // A row the renderer marked not ready is refused whatever its age.
    let mut i = item("demo", "1.0.0", "1.1.0");
    i.not_ready = Some("Not selectable: remote artifact staging not available yet".into());
    assert!(matches!(
        build(&plan(vec![i]), &["demo"], &Gates::default(), t0()),
        Err(GateError::NotReady { .. })
    ));
}

#[test]
fn gate_requires_coordination_decision() {
    let mut cli = item("cli", "1.0.0", "1.1.0");
    cli.coordination_group = Some("cli".into());
    cli.coordination_members = vec!["plugin".into()];
    let mut plugin = item("plugin", "1.0.0", "1.1.0");
    plugin.coordination_group = Some("cli".into());
    plugin.coordination_members = vec!["cli".into()];
    let p = plan(vec![cli, plugin]);
    let at = t0() + Duration::hours(1);
    assert!(matches!(
        build(&p, &["cli"], &Gates::default(), at),
        Err(GateError::CoordinationUndecided { .. })
    ));
    let add = Gates {
        coordination: BTreeMap::from([("plugin".to_owned(), CoordinationChoice::Add)]),
        ..Gates::default()
    };
    assert!(matches!(
        build(&p, &["cli"], &add, at),
        Err(GateError::CoordinationAddNotSelected { .. })
    ));
    let keep = Gates {
        coordination: BTreeMap::from([("plugin".to_owned(), CoordinationChoice::Keep)]),
        ..Gates::default()
    };
    let s = build(&p, &["cli"], &keep, at).unwrap();
    assert_eq!(s.items[0].coordination["plugin"], CoordinationChoice::Keep);
    // Selecting both needs no extra decision.
    let s = build(&p, &["cli", "plugin"], &Gates::default(), at).unwrap();
    assert_eq!(s.items[0].coordination["plugin"], CoordinationChoice::Add);
}

#[test]
fn gate_requires_major_acceptance() {
    let p = plan(vec![item("demo", "1.4.0", "2.0.0")]);
    let at = t0() + Duration::hours(1);
    assert!(matches!(
        build(&p, &["demo"], &Gates::default(), at),
        Err(GateError::MajorNotAccepted { .. })
    ));
    // Accepting another version does not count.
    let other = Gates {
        major_accepted: [("demo".to_owned(), "2.1.0".to_owned())].into(),
        ..Gates::default()
    };
    assert!(build(&p, &["demo"], &other, at).is_err());
    let ok = Gates {
        major_accepted: [("demo".to_owned(), "2.0.0".to_owned())].into(),
        ..Gates::default()
    };
    assert!(build(&p, &["demo"], &ok, at).unwrap().items[0].major_accepted);
    // PEP 440: the first release segment (review P16-C8).
    let mut py = item("demo", "1.9.2", "2.0.0");
    py.scheme = Some("pep440".into());
    assert!(build(&plan(vec![py]), &["demo"], &Gates::default(), at).is_err());
    let mut py = item("demo", "1.9.2", "1.10.0");
    py.scheme = Some("pep440".into());
    assert!(build(&plan(vec![py]), &["demo"], &Gates::default(), at).is_ok());
    // 0.y: a minor change is major; a patch is not.
    let p = plan(vec![item("demo", "0.3.1", "0.4.0")]);
    assert!(build(&p, &["demo"], &Gates::default(), at).is_err());
    let p = plan(vec![item("demo", "0.3.1", "0.3.2")]);
    assert!(build(&p, &["demo"], &Gates::default(), at).is_ok());
}

#[test]
fn expiry_bounded_1_to_72h() {
    let p = plan(vec![item("demo", "1.0.0", "1.1.0")]);
    let sel = vec!["demo".to_owned()];
    let at = t0() + Duration::hours(1);
    for (h, ok) in [(0, false), (1, true), (24, true), (72, true), (73, false)] {
        let r = build_snapshot(
            &p,
            &sel,
            &Gates::default(),
            "b",
            at,
            Duration::hours(h),
            Executor::Desk,
        );
        assert_eq!(r.is_ok(), ok, "{h} h");
    }
    assert!(matches!(
        build_snapshot(
            &p,
            &sel,
            &Gates::default(),
            "b",
            at,
            Duration::minutes(59),
            Executor::Desk
        ),
        Err(GateError::ExpiryOutOfRange)
    ));
}

#[test]
fn selection_must_come_from_the_plan() {
    let p = plan(vec![item("demo", "1.0.0", "1.1.0")]);
    let at = t0() + Duration::hours(1);
    assert!(matches!(
        build(&p, &[], &Gates::default(), at),
        Err(GateError::NoItems)
    ));
    assert!(matches!(
        build(&p, &["other"], &Gates::default(), at),
        Err(GateError::NotInPlan(_))
    ));
    assert!(matches!(
        build(&p, &["demo", "demo"], &Gates::default(), at),
        Err(GateError::Duplicate(_))
    ));
}

// --- Part 2: unpinned steps (DESIGN 4.2; section 13, item 13) ---

use ud_core::plan::{
    Candidate, CollateralParser, CollateralSpec, EffectMember, Revalidation, UnpinnedKindName,
    UnpinnedPlan,
};

fn member(id: &str, version: &str) -> EffectMember {
    EffectMember {
        record_id: id.into(),
        installed_version: Some(version.into()),
        installed_obs: Some(ObsRef {
            seq: 20,
            observed_at: t0(),
            observed_path: None,
        }),
        listing_name: Some(id.into()),
    }
}

/// A custom pair on `id`; its effect set is the record alone.
fn unpinned_item(id: &str) -> PlanItem {
    let mut i = item(id, "1.0.0", "1.1.0");
    i.guarantee = Some(GuaranteeName::Unpinned);
    i.artifact = None;
    i.steps[0].template = "custom_update@1".into();
    i.steps[0].argv = vec!["/usr/bin/demo".into(), "plugins".into(), "update".into()];
    i.unpinned = Some(UnpinnedPlan {
        kind: UnpinnedKindName::CustomPair,
        candidate: Candidate::Probe {
            probe: ProbeSpec::Argv {
                template: "custom_candidate@1".into(),
                argv: vec!["/usr/bin/demo".into(), "plugins".into(), "outdated".into()],
                parser: Parser::Regex {
                    pattern: r"^(\S+)$".into(),
                },
                stream: Stream::Stdout,
                env: env(),
            },
        },
        revalidation: Revalidation {
            adapter: [
                ("adapter".to_owned(), "npm_registry".to_owned()),
                ("package".to_owned(), "demo".to_owned()),
            ]
            .into(),
            scheme: "semver".into(),
            channel: "latest".into(),
            constraint: Some(">=1, <2".into()),
            upstream_probe_rev: Some(4),
        },
        collateral: CollateralSpec {
            template: "custom_listing@1".into(),
            argv: vec!["/usr/bin/demo".into(), "plugins".into(), "list".into()],
            env: env(),
            parser: CollateralParser::Listing {
                line_regex: r"^(?P<name>\S+) (?P<version>\S+)$".into(),
                end_marker: Some("-- end --".into()),
            },
            scope: "demo plugins".into(),
        },
        effect_members: vec![member(id, "1.0.0")],
        resources: vec!["demo-local/demo-plugins".into()],
        source: None,
        pair_attestation: Some("pair1-sha256:00".into()),
    });
    i
}

fn ack(ids: &[&str]) -> Gates {
    Gates {
        unpinned_acknowledged: ids.iter().map(|s| (*s).to_owned()).collect(),
        ..Gates::default()
    }
}

#[test]
fn unpinned_step_needs_ack_and_recent_auth() {
    // Recent authentication is the approve route's check (Task 12,
    // `approve_requires_recent_auth_csrf_origin`); the acknowledgement is
    // checked here and is part of the hash.
    let p = plan(vec![unpinned_item("demo"), item("other", "3.0.0", "3.1.0")]);
    let at = t0() + Duration::hours(1);
    assert!(matches!(
        build(&p, &["demo"], &Gates::default(), at),
        Err(GateError::UnpinnedNotAcknowledged { .. })
    ));
    // Acknowledging another record does not count.
    assert!(build(&p, &["demo"], &ack(&["other"]), at).is_err());
    let s = build(&p, &["demo"], &ack(&["demo"]), at).unwrap();
    let u = s.items[0].unpinned.as_ref().unwrap();
    assert!(u.acknowledged);
    let h = snapshot_sha256(&s).unwrap();
    let mut flipped = s.clone();
    flipped.items[0].unpinned.as_mut().unwrap().acknowledged = false;
    assert_ne!(snapshot_sha256(&flipped).unwrap(), h);
    // Dropping the field is refused on load.
    let mut json = serde_json::to_value(&s).unwrap();
    json["items"][0]["unpinned"]
        .as_object_mut()
        .unwrap()
        .remove("acknowledged");
    assert!(serde_json::from_value::<ud_core::snapshot::Snapshot>(json).is_err());
}

#[test]
fn approved_target_frozen_in_snapshot() {
    let p = plan(vec![unpinned_item("demo")]);
    let at = t0() + Duration::hours(1);
    let s = build(&p, &["demo"], &ack(&["demo"]), at).unwrap();
    assert_eq!(s.items[0].target.version, "1.1.0");
    let m = &s.items[0].unpinned.as_ref().unwrap().effect_members;
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].target.as_str(), m[0].unchanged), ("1.1.0", false));
    // Another record in the effect set, or no listing name, is refused
    // (review P16-C2, C4).
    let mut other = unpinned_item("demo");
    other
        .unpinned
        .as_mut()
        .unwrap()
        .effect_members
        .push(member("other", "3.0.0"));
    assert!(matches!(
        build(
            &plan(vec![other, item("other", "3.0.0", "3.1.0")]),
            &["demo"],
            &ack(&["demo"]),
            at
        ),
        Err(GateError::EffectBeyondRecord { .. })
    ));
    let mut unnamed = unpinned_item("demo");
    unnamed.unpinned.as_mut().unwrap().effect_members[0].listing_name = None;
    assert!(matches!(
        build(&plan(vec![unnamed]), &["demo"], &ack(&["demo"]), at),
        Err(GateError::EffectBeyondRecord { .. })
    ));
    // A member without current evidence cannot be frozen: missing, too old
    // or from the future (review P16-C8).
    for f in [
        (|m: &mut EffectMember| m.installed_obs = None) as fn(&mut EffectMember),
        |m| m.installed_obs.as_mut().unwrap().observed_at = t0() - Duration::hours(30),
        |m| m.installed_obs.as_mut().unwrap().observed_at = t0() + Duration::hours(2),
    ] {
        let mut stale = unpinned_item("demo");
        f(&mut stale.unpinned.as_mut().unwrap().effect_members[0]);
        assert!(matches!(
            build(&plan(vec![stale]), &["demo"], &ack(&["demo"]), at),
            Err(GateError::EffectMemberStale { .. })
        ));
    }
    // A by-construction candidate must be the target.
    let mut bc = unpinned_item("demo");
    bc.unpinned.as_mut().unwrap().candidate = Candidate::ByConstruction {
        version: "1.2.0".into(),
    };
    assert!(matches!(
        build(&plan(vec![bc]), &["demo"], &ack(&["demo"]), at),
        Err(GateError::CandidateNotTarget { .. })
    ));
}

#[test]
fn revalidation_spec_and_candidate_probe_frozen_in_snapshot() {
    let p = plan(vec![unpinned_item("demo"), item("other", "3.0.0", "3.1.0")]);
    let at = t0() + Duration::hours(1);
    let s = build(&p, &["demo"], &ack(&["demo"]), at).unwrap();
    let u = s.items[0].unpinned.as_ref().unwrap();
    let pu = p.items[0].unpinned.as_ref().unwrap();
    assert_eq!(u.revalidation, pu.revalidation);
    assert_eq!(u.revalidation.constraint.as_deref(), Some(">=1, <2"));
    assert_eq!(u.candidate, pu.candidate);
    assert_eq!(u.collateral, pu.collateral);
    assert_eq!(u.resources, ["demo-local/demo-plugins"]);
    // Each is part of the hash.
    let h = snapshot_sha256(&s).unwrap();
    type Edit = fn(&mut ud_core::snapshot::SnapshotUnpinned);
    let edits: [(&str, Edit); 5] = [
        ("revalidation channel", |u| {
            u.revalidation.channel = "next".into()
        }),
        ("revalidation constraint", |u| {
            u.revalidation.constraint = None
        }),
        ("candidate argv", |u| {
            if let Candidate::Probe {
                probe: ProbeSpec::Argv { argv, .. },
            } = &mut u.candidate
            {
                argv[2] = "list".into();
            }
        }),
        ("collateral end marker", |u| {
            u.collateral.parser = CollateralParser::Listing {
                line_regex: r"^(?P<name>\S+) (?P<version>\S+)$".into(),
                end_marker: None,
            }
        }),
        ("member target", |u| {
            u.effect_members[0].target = "1.2.0".into()
        }),
    ];
    for (what, f) in edits {
        let mut c = s.clone();
        f(c.items[0].unpinned.as_mut().unwrap());
        assert_ne!(snapshot_sha256(&c).unwrap(), h, "{what}");
    }
}
