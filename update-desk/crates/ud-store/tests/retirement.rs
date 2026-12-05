//! sqlite: retiring a record (DESIGN 3.7.6; PLAN Task 21b).

mod common;

use common::*;
use ud_core::retirement::REASON_MAX;
use ud_store::{Actor, StoreError};

#[test]
fn retirement_validated_against_records() {
    let (_dir, store) = open_with_catalog();
    let retire = |id: &str, reason: &str| store.retire_record(id, reason, Actor::Owner, 1, t(0));
    let invalid = |r: Result<i64, StoreError>, want: &str| match r {
        Err(StoreError::Invalid(m)) => assert!(m.contains(want), "{m}"),
        other => panic!("{other:?}"),
    };
    invalid(retire("no-such-record", "gone"), "unknown record");
    for bad in ["", "   ", "two\nlines"] {
        invalid(retire("example-tool", bad), "reason");
    }
    invalid(
        retire("example-tool", &"x".repeat(REASON_MAX + 1)),
        "at most",
    );
    // Its component and its coordination group refer to it.
    invalid(
        retire("example-cli", "gone"),
        "example-cli-plugin is its component",
    );
    invalid(
        retire("example-cli", "gone"),
        "shares its coordination group",
    );
    // A stale revision conflicts and changes nothing.
    assert!(matches!(
        store.retire_record("example-tool", "gone", Actor::Owner, 0, t(0)),
        Err(StoreError::Conflict { .. })
    ));
    assert!(store.retirements().unwrap().is_empty());
    assert_eq!(store.current_catalog().unwrap().unwrap().0, 1);
}

#[test]
fn retired_record_removes_readers_and_scope() {
    let (_dir, store) = open_with_catalog();
    let mut scope = store.scope().unwrap();
    scope.set.set("example-tool", true);
    let scope_rev = store
        .save_scope(&scope.set, Actor::Owner, scope.rev)
        .unwrap();
    let rev = store
        .retire_record(
            "example-tool",
            "  moved to another host  ",
            Actor::Owner,
            1,
            t(5),
        )
        .unwrap();
    assert_eq!(rev, 2);
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    assert!(cat.record("example-tool").is_none());
    assert!(
        store
            .probe_hash(rev, "example-tool", ud_core::evidence::Axis::Installed)
            .unwrap()
            .is_none()
    );
    let scope = store.scope().unwrap();
    assert_eq!(scope.rev, scope_rev + 1);
    assert_eq!(scope.set.get("example-tool"), None);
    let r = store.retirements().unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(
        (
            r[0].record_id.as_str(),
            r[0].host.as_str(),
            r[0].reason.as_str(),
            r[0].retired_on
        ),
        ("example-tool", "demo-remote", "moved to another host", t(5))
    );
    let installed = r[0].installed.as_ref().unwrap();
    assert_eq!(installed["template"].as_str(), Some("pip_version"));
    assert_eq!(installed["package"].as_str(), Some("example-tool"));
    // A coordination member cannot leave its group by retirement. Once the
    // owner has taken the component out of the group, it can go, and then
    // its parent.
    assert!(
        store
            .retire_record("example-cli-plugin", "merged", Actor::Owner, 2, t(6))
            .is_err()
    );
    let mut cat = store.current_catalog().unwrap().unwrap().1;
    edit_record(&mut cat, "example-cli-plugin", |r| {
        r.replace("coordination_group = \"example-cli\"\n", "")
    });
    store.save_catalog(&cat, Actor::Owner, 2).unwrap();
    store
        .retire_record("example-cli-plugin", "merged", Actor::Owner, 3, t(6))
        .unwrap();
    store
        .retire_record("example-cli", "replaced", Actor::Owner, 4, t(7))
        .unwrap();
    assert_eq!(store.retirements().unwrap().len(), 3);
}
