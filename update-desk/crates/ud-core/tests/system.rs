use std::collections::BTreeMap;
use ud_core::system::*;
use ud_root_proto::Effect;
use ud_root_proto::origin::AptOrigin;

fn origin(package: &str, version: &str) -> AptOrigin {
    serde_json::from_value(serde_json::json!({ "package": package, "version": version })).unwrap()
}

fn pending(package: &str, installed: &str, candidate: &str) -> Pending {
    Pending {
        package: package.into(),
        installed: installed.into(),
        candidate: candidate.into(),
        origin: origin(package, candidate),
    }
}

fn vector() -> Vector {
    Vector {
        pending: [
            "udpi-sys-app",
            "udpi-sys-base",
            "udpi-sys-hold",
            "udpi-sys-lib",
            "udpi-sys-new",
        ]
        .iter()
        .map(|p| pending(p, "1.0", "1.1"))
        .collect(),
    }
}

fn installed() -> BTreeMap<String, String> {
    [
        "udpi-sys-app",
        "udpi-sys-base",
        "udpi-sys-hold",
        "udpi-sys-lib",
        "udpi-sys-new",
        "udpi-sys-old",
    ]
    .iter()
    .map(|p| (p.to_string(), "1.0".to_owned()))
    .collect()
}

fn up(package: &str) -> Effect {
    Effect {
        package: package.into(),
        installed: Some("1.0".into()),
        candidate: Some("1.1".into()),
    }
}

#[test]
fn a_selection_is_the_whole_vector_in_two_sets() {
    let v = vector();
    assert!(v.valid());
    let full = Selection::of(7, &v, &[]).unwrap();
    assert!(full.excluded.is_empty());
    assert_eq!(full.selected.len(), 5);
    assert!(full.valid(&v));
    let s = Selection::of(7, &v, &["udpi-sys-hold".into()]).unwrap();
    assert_eq!(s.excluded, vec![("udpi-sys-hold".into(), "1.0".into())]);
    assert!(s.valid(&v));
    assert!(Selection::of(7, &v, &["udpi-sys-gone".into()]).is_err());
    let all: Vec<String> = v.pending.iter().map(|p| p.package.clone()).collect();
    assert!(Selection::of(7, &v, &all).is_err(), "nothing selected");
    let mut bad = vector();
    bad.pending[0].origin.version = "1.2".into();
    assert!(!bad.valid());
    let mut bad = vector();
    bad.pending.swap(0, 1);
    assert!(!bad.valid());
}

#[test]
fn excluded_dependency_refused() {
    let v = vector();
    let excluded: Vec<String> = ["udpi-sys-hold", "udpi-sys-lib", "udpi-sys-new"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let sel = Selection::of(7, &v, &excluded).unwrap();
    let effects = [up("udpi-sys-lib"), up("udpi-sys-app"), up("udpi-sys-base")];
    assert_eq!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::ExcludedNeeded {
            excluded: "udpi-sys-lib".into()
        }
    );
    let sel = Selection::of(7, &v, &["udpi-sys-hold".into(), "udpi-sys-new".into()]).unwrap();
    assert_eq!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::Ok
    );
}

#[test]
fn holdback_needs_decision() {
    let v = vector();
    let full = Selection::of(7, &v, &[]).unwrap();
    let blocked = Blocked {
        remove: vec!["udpi-sys-old".into()],
        held_back: vec!["udpi-sys-hold".into()],
    };
    assert_eq!(
        judge_plan(&full, &installed(), &[], Some(&blocked)),
        PlanVerdict::NeedsDecision(blocked.clone())
    );
    let effects = [
        up("udpi-sys-new"),
        Effect {
            package: "udpi-sys-old".into(),
            installed: Some("1.0".into()),
            candidate: None,
        },
    ];
    let sel = Selection::of(7, &v, &["udpi-sys-hold".into()]).unwrap();
    assert!(matches!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::NeedsDecision(Blocked { remove, .. }) if remove == ["udpi-sys-old"]
    ));
    let effects = [up("udpi-sys-base")];
    let sel = Selection::of(
        7,
        &v,
        &[
            "udpi-sys-app".into(),
            "udpi-sys-lib".into(),
            "udpi-sys-new".into(),
        ],
    )
    .unwrap();
    assert!(matches!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::NeedsDecision(Blocked { held_back, .. }) if held_back == ["udpi-sys-hold"]
    ));
    let rest = Selection::of(7, &v, &["udpi-sys-hold".into(), "udpi-sys-new".into()]).unwrap();
    let effects = [up("udpi-sys-lib"), up("udpi-sys-app"), up("udpi-sys-base")];
    assert_eq!(
        judge_plan(&rest, &installed(), &effects, None),
        PlanVerdict::Ok
    );
}

#[test]
fn other_changes_are_changed_since_the_click() {
    let v = vector();
    let sel = Selection::of(7, &v, &["udpi-sys-hold".into(), "udpi-sys-new".into()]).unwrap();
    let mut later = up("udpi-sys-base");
    later.candidate = Some("1.2".into());
    let effects = [up("udpi-sys-lib"), up("udpi-sys-app"), later];
    assert!(matches!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::ChangedSinceClick(w) if w.contains("udpi-sys-base")
    ));
    let mut inst = installed();
    inst.insert("udpi-other".into(), "2.0".into());
    let other = Effect {
        package: "udpi-other".into(),
        installed: Some("2.0".into()),
        candidate: Some("2.1".into()),
    };
    let effects = [
        up("udpi-sys-lib"),
        up("udpi-sys-app"),
        up("udpi-sys-base"),
        other,
    ];
    assert!(matches!(
        judge_plan(&sel, &inst, &effects, None),
        PlanVerdict::ChangedSinceClick(w) if w.contains("udpi-other")
    ));
    let new_dep = Effect {
        package: "udpi-sys-dep".into(),
        installed: None,
        candidate: Some("1.0".into()),
    };
    let effects = [
        up("udpi-sys-lib"),
        up("udpi-sys-app"),
        up("udpi-sys-base"),
        new_dep,
    ];
    assert_eq!(
        judge_plan(&sel, &installed(), &effects, None),
        PlanVerdict::Ok
    );
}

#[test]
fn post_checks_name_each_failure() {
    let v = vector();
    let sel = Selection::of(7, &v, &["udpi-sys-hold".into(), "udpi-sys-new".into()]).unwrap();
    let effects = [up("udpi-sys-lib"), up("udpi-sys-app"), up("udpi-sys-base")];
    let ok = |v: &str| After {
        version: Some(v.into()),
        status: Some("install ok installed".into()),
    };
    let mut after: BTreeMap<String, After> = BTreeMap::new();
    for p in ["udpi-sys-lib", "udpi-sys-app", "udpi-sys-base"] {
        after.insert(p.into(), ok("1.1"));
    }
    for p in ["udpi-sys-hold", "udpi-sys-new"] {
        after.insert(p.into(), ok("1.0"));
    }
    assert!(post_checks(&sel, &effects, &after, "").is_empty());
    after.insert("udpi-sys-new".into(), ok("1.1"));
    after.insert(
        "udpi-sys-base".into(),
        After {
            version: Some("1.1".into()),
            status: Some("install ok half-configured".into()),
        },
    );
    let f = post_checks(
        &sel,
        &effects,
        &after,
        "The following packages are only half configured:\n udpi-sys-base",
    );
    assert_eq!(f.len(), 3, "{f:?}");
    assert!(f.iter().any(|w| w.contains("udpi-sys-new")));
    assert!(
        f.iter()
            .any(|w| w.contains("dpkg --audit names udpi-sys-base"))
    );
    let mut before: BTreeMap<String, After> = BTreeMap::new();
    for p in [
        "udpi-sys-lib",
        "udpi-sys-app",
        "udpi-sys-base",
        "udpi-sys-hold",
        "udpi-sys-new",
    ] {
        before.insert(p.into(), ok("1.0"));
    }
    let f = post_checks(&sel, &[], &before, "");
    assert_eq!(f.len(), 3, "{f:?}");
    after.insert("udpi-sys-new".into(), ok("1.0"));
    after.insert("udpi-sys-base".into(), ok("1.1"));
    let held = |v: &str| After {
        version: Some(v.into()),
        status: Some("hold ok installed".into()),
    };
    after.insert("udpi-sys-hold".into(), held("1.0"));
    assert!(post_checks(&sel, &effects, &after, "").is_empty());
    after.insert("udpi-sys-hold".into(), held("1.1"));
    assert_eq!(post_checks(&sel, &effects, &after, "").len(), 1);
    assert!(
        f.iter()
            .all(|w| w.contains("is not at its frozen candidate 1.1"))
    );
}

#[test]
fn restartable_units_follow_the_selection() {
    let mut v = vector();
    v.pending
        .insert(0, pending("udpi-demo-a", "1.0-1", "1.1-1"));
    let item = |id: &str, packages: &[&str], unit: Option<&str>| Tracked {
        record_id: id.into(),
        packages: packages.iter().map(|p| (*p).to_owned()).collect(),
        unit: unit.map(Into::into),
        process: None,
        http: None,
        compose: None,
        account: None,
    };
    let tracked = vec![
        item("a", &["udpi-demo-a"], Some("udpi-demo-a.service")),
        item("b", &["udpi-demo-b"], Some("udpi-demo-b.service")),
        item(
            "c",
            &["udpi-sys-lib", "udpi-helper"],
            Some("udpi-demo-a.service"),
        ),
        item("d", &["udpi-sys-base"], None),
    ];
    let sel = Selection::of(7, &v, &[]).unwrap();
    assert_eq!(restartable_of(&sel, &tracked), vec!["udpi-demo-a.service"]);
    let sel = Selection::of(7, &v, &["udpi-demo-a".into(), "udpi-sys-base".into()]).unwrap();
    assert_eq!(restartable_of(&sel, &tracked), vec!["udpi-demo-a.service"]);
    let restart = restartable_of(&sel, &tracked);
    let guarded: Vec<String> = guarded_packages(&tracked, &restart).into_iter().collect();
    assert_eq!(guarded, ["udpi-demo-a", "udpi-helper", "udpi-sys-lib"]);
    let sel = Selection::of(7, &v, &["udpi-demo-a".into(), "udpi-sys-lib".into()]).unwrap();
    assert!(restartable_of(&sel, &tracked).is_empty());
}

fn deb(package: &str, status: Option<&str>) -> ud_root_proto::InstalledDeb {
    ud_root_proto::InstalledDeb {
        package: package.into(),
        status: status.map(Into::into),
        version: status.map(|_| "1.0".into()),
    }
}

#[test]
fn only_a_package_gone_from_disk_is_a_removal() {
    let before = on_disk(&[
        deb("demo-kept", Some("ii ")),
        deb("demo-purged", Some("ii ")),
        deb("demo-removed", Some("ii ")),
        deb("demo-held", Some("hi ")),
        deb("demo-config", Some("rc ")),
        deb("demo-half", Some("iF ")),
    ]);
    assert!(!before.contains("demo-config"));
    let after = [
        deb("demo-kept", Some("ii ")),
        deb("demo-removed", Some("rc ")),
        deb("demo-held", Some("hi ")),
        deb("demo-config", Some("rc ")),
        deb("demo-half", Some("ii ")),
        deb("demo-new", Some("ii ")),
    ];
    assert_eq!(removed(&before, &after), ["demo-purged", "demo-removed"]);
    assert!(removed(&before, &[deb("demo-kept", Some("un "))]).contains(&"demo-kept".to_owned()));
}

#[test]
fn only_an_os_release_whose_id_is_debian_says_debian() {
    assert!(says_debian(
        "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\n"
    ));
    assert!(says_debian("ID=\"debian\"\nVERSION_ID=\"13\"\n"));
    assert!(!says_debian("ID=ubuntu\nID_LIKE=debian\n"));
    assert!(!says_debian("ID_LIKE=debian\n"));
    assert!(!says_debian("ID=debian-derivative\n"));
    assert!(!says_debian(""));
}
