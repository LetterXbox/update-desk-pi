//! PLAN Task 24b: host enrolment revisions with their capability record,
//! and the click snapshot's immutable rows (DESIGN 14.1, 14.4).

mod common;

use common::*;
use ud_core::click::{self, ClickItem, ClickSnapshot, ObservedVersion};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::evidence::{CheckOrigin, ObsState};
use ud_store::{CheckScope, ClickWrite, Store, StoreError};

const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn account(name: &str, dedicated: bool) -> EnrolledAccount {
    EnrolledAccount {
        name: name.into(),
        dedicated,
        login_key_id: format!("key-{name}"),
        user_manager: true,
    }
}

/// `demo-remote` of the example catalog, enrolled with a wrapper.
fn remote(secs: i64) -> HostEnrolment {
    HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(FP.into()),
        // Canonical order, as it reads back.
        accounts: vec![account("alice", false), account("update-desk", true)],
        exploration_roots: vec!["/etc/example".into(), "/opt/example".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1.0.0".into(),
                sha256: "ab".repeat(32),
            }),
            wrapper_trusted: false,
            dpkg_repack: true,
            clock_offset_ms: 250,
            observed_at: t(secs),
            separation: None,
            separation_result: None,
        },
    }
}

fn local(secs: i64) -> HostEnrolment {
    HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts: vec![account("update-desk", true)],
        exploration_roots: vec!["/opt/example".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t(secs),
            separation: None,
            separation_result: None,
        },
    }
}

/// One change to an enrolment.
type Change = dyn Fn(&mut HostEnrolment);

#[test]
fn capability_record_round_trips() {
    let (_d, store) = open_with_catalog();
    assert_eq!(store.host_enrolment("demo-remote").unwrap(), None);

    let e = remote(0);
    assert_eq!(store.record_host_enrolment(&e).unwrap(), 1);
    let got = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(got.rev, 1);
    assert_eq!(got.enrolment, e);
    assert_eq!(got.first_observed_at, t(0));

    // A re-check that finds the same content, in another order, with
    // another clock offset, keeps the revision and records the observation.
    let mut again = remote(60);
    again.accounts.reverse();
    again.exploration_roots.reverse();
    again.capability.clock_offset_ms = -1500;
    assert_eq!(store.record_host_enrolment(&again).unwrap(), 1);
    let got = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(got.rev, 1);
    assert_eq!(got.enrolment.capability.clock_offset_ms, -1500);
    assert_eq!(got.enrolment.capability.observed_at, t(60));
    assert_eq!(got.first_observed_at, t(0));
    assert_eq!(got.enrolment.accounts, e.accounts, "canonical order");

    // Each change of destination, accounts, host key or capability is the
    // next revision.
    let changes: [(&str, &Change); 9] = [
        ("port", &|e| {
            e.destination = Destination::Ssh {
                address: "demo-remote.example".into(),
                port: 2222,
            }
        }),
        ("host key", &|e| {
            e.host_key = Some(format!("SHA256:{}", "C".repeat(43)))
        }),
        ("account", &|e| e.accounts.push(account("bob", false))),
        ("lingering", &|e| e.accounts[0].user_manager = false),
        ("roots", &|e| {
            e.exploration_roots.push("/srv/example".into())
        }),
        ("wrapper", &|e| {
            e.capability.wrapper.as_mut().unwrap().sha256 = "cd".repeat(32);
        }),
        ("dpkg-repack", &|e| e.capability.dpkg_repack = false),
        // PLAN Task 27: every account's home is revision content.
        ("account homes", &|e| {
            e.account_homes
                .get_or_insert_with(Vec::new)
                .push("/srv/other-user".into())
        }),
        ("account homes unknown", &|e| e.account_homes = None),
    ];
    let mut expected = 1;
    let mut secs = 100;
    for (what, f) in changes {
        let mut c = store
            .host_enrolment("demo-remote")
            .unwrap()
            .unwrap()
            .enrolment;
        c.capability.observed_at = t(secs);
        f(&mut c);
        expected += 1;
        secs += 10;
        assert_eq!(store.record_host_enrolment(&c).unwrap(), expected, "{what}");
        let got = store.host_enrolment("demo-remote").unwrap().unwrap();
        assert_eq!(got.rev, expected, "{what}");
        let mut want = c.clone();
        want.accounts.sort_by(|a, b| a.name.cmp(&b.name));
        want.exploration_roots.sort();
        assert_eq!(got.enrolment, want, "{what}");
    }
    // Going back to earlier content is a new revision too.
    let back = remote(1000);
    assert_eq!(store.record_host_enrolment(&back).unwrap(), expected + 1);

    // Earlier revisions stay readable, as a snapshot names them.
    let first = store.host_enrolment_rev("demo-remote", 1).unwrap().unwrap();
    assert_eq!(first.enrolment.host_key.as_deref(), Some(FP));
    assert_eq!(first.enrolment.capability.observed_at, t(60));
    assert_eq!(store.host_enrolment_rev("demo-remote", 99).unwrap(), None);

    // Hosts are counted separately.
    assert_eq!(store.record_host_enrolment(&local(0)).unwrap(), 1);
    assert_eq!(
        store
            .host_enrolment("demo-local")
            .unwrap()
            .unwrap()
            .enrolment,
        local(0)
    );

    // An older observation and an invalid record are refused.
    assert!(matches!(
        store.record_host_enrolment(&remote(5)),
        Err(StoreError::Invalid(_))
    ));
    let mut bad = remote(2000);
    bad.accounts.clear();
    assert!(matches!(
        store.record_host_enrolment(&bad),
        Err(StoreError::Invalid(_))
    ));
}

#[test]
fn enrolment_revisions_are_append_only() {
    let (d, store) = open_with_catalog();
    store.record_host_enrolment(&remote(0)).unwrap();
    let mut changed = remote(10);
    changed.capability.dpkg_repack = false;
    store.record_host_enrolment(&changed).unwrap();
    let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    let refused = |sql: &str| assert!(raw.execute_batch(sql).is_err(), "{sql}");
    let ok = |sql: &str| raw.execute_batch(sql).unwrap();
    refused("DELETE FROM host_enrolments");
    refused("UPDATE host_enrolments SET content_json = '{}' WHERE rev = 2");
    refused("UPDATE host_enrolments SET content_sha256 = content_sha256 WHERE rev = 2");
    refused("UPDATE host_enrolments SET first_observed_at = 'x' WHERE rev = 2");
    refused("UPDATE host_enrolments SET rev = 3 WHERE rev = 2");
    refused(
        "INSERT OR REPLACE INTO host_enrolments SELECT host_id, rev, '{}', content_sha256, 0, \
         first_observed_at, last_observed_at FROM host_enrolments WHERE rev = 1",
    );
    // Revisions are numbered without gaps.
    refused(
        "INSERT INTO host_enrolments SELECT host_id, 5, content_json, content_sha256, 0, \
         first_observed_at, last_observed_at FROM host_enrolments WHERE rev = 1",
    );
    // Only the latest revision is observed again, and never backwards.
    refused("UPDATE host_enrolments SET last_observed_at = '9999' WHERE rev = 1");
    refused("UPDATE host_enrolments SET last_observed_at = '0000' WHERE rev = 2");
    ok("UPDATE host_enrolments SET clock_offset_ms = 7, last_observed_at = '9999' WHERE rev = 2");
}

/// Review P422 finding 2: a latest revision whose content and digest are
/// as a fresh probe would record them, but whose own observation times do
/// not read, is not reused: recording the probe writes a fresh revision
/// that reads. Observation order is checked only against a previous time
/// that reads.
#[test]
fn a_revision_whose_times_do_not_read_is_not_reused() {
    let mut wrong = Vec::new();
    for column in ["first_observed_at", "last_observed_at"] {
        let (d, store) = open_with_catalog();
        store.record_host_enrolment(&remote(0)).unwrap();
        let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
        let (first, last) = if column == "first_observed_at" {
            ("'0 not a time'", "last_observed_at")
        } else {
            ("first_observed_at", "'not a time'")
        };
        raw.execute_batch(&format!(
            "INSERT INTO host_enrolments (host_id, rev, content_json, content_sha256,
                 clock_offset_ms, first_observed_at, last_observed_at, settings_sha256)
             SELECT host_id, 2, content_json, content_sha256, clock_offset_ms, {first}, {last},
                 settings_sha256 FROM host_enrolments WHERE rev = 1"
        ))
        .unwrap();
        assert!(matches!(
            store.host_enrolment("demo-remote"),
            Err(StoreError::Corrupt(_))
        ));
        match store.record_host_enrolment(&remote(10)) {
            Ok(3)
                if store
                    .host_enrolment("demo-remote")
                    .is_ok_and(|e| e.is_some()) => {}
            other => wrong.push(format!(
                "{column}: recording the probe gave {other:?}, then reads {:?}",
                store.host_enrolment("demo-remote")
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Review P422 finding 7: another machine met with the host's key, whose
/// cleared revision would equal the latest one, still leaves the latest
/// revision not observed: the old machine's clock offset and observation
/// are not shown as the new one's.
#[test]
fn a_replacement_whose_cleared_revision_equals_the_latest_is_not_observed() {
    let (_d, store) = open_with_catalog();
    let mut e = remote(0);
    e.exploration_roots.clear();
    e.account_homes = None;
    e.capability.systemd = false;
    e.capability.wrapper = None;
    e.capability.dpkg_repack = false;
    for a in &mut e.accounts {
        a.user_manager = false;
    }
    store.record_host_enrolment(&e).unwrap();
    store
        .record_probed_machine("demo-remote", Some(FP), Some(&"1".repeat(64)), t(1))
        .unwrap();
    store
        .record_probed_machine("demo-remote", Some(FP), Some(&"2".repeat(64)), t(2))
        .unwrap();
    let latest = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(
        !store.enrolment_observed("demo-remote", latest.rev).unwrap(),
        "rev {} shows the old machine's observation",
        latest.rev
    );
}

/// A store with two clickable version-2 cards, `demo-daemon` (local) and
/// `demo-agent` (`demo-remote`), each with its installed and upstream
/// observation.
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    obs: [(i64, i64); 2],
    catalog_rev: i64,
}

/// The example catalog with two version-2 cards (PLAN Task 27b: a click
/// item's key is its card's identity, so only version-2 cards have one),
/// both hosts enrolled, and one scheduled re-check of each card, whose
/// reads are the items' observations.
fn fixture() -> Fixture {
    let (dir, store) = open_with_catalog();
    let catalog_rev = add_v2_cards(&store);
    store.record_host_enrolment(&local(0)).unwrap();
    store.record_host_enrolment(&remote(0)).unwrap();
    let mut obs = [(0, 0); 2];
    for (n, (rec, from, to)) in [
        ("demo-daemon", "3.4.0", "3.5.0"),
        ("demo-agent", "1.2.0", "1.3.0"),
    ]
    .into_iter()
    .enumerate()
    {
        let run = card_run(
            &store,
            rec,
            Some(1),
            read(from),
            fetched(to),
            ud_core::checker::Verdict::Accepted,
            t(2),
        );
        let run = store.card_check(run).unwrap().unwrap();
        obs[n] = (run.installed_obs.unwrap(), run.upstream_obs.unwrap());
    }
    Fixture {
        dir,
        store,
        obs,
        catalog_rev,
    }
}

impl Fixture {
    fn snapshot(&self) -> ClickSnapshot {
        let cat = self.store.catalog_at(self.catalog_rev).unwrap();
        let card = |id: &str| click::card_sha256(cat.record(id).unwrap());
        let key = |id: &str| {
            let r = cat.record(id).unwrap();
            r.machine.as_ref().unwrap().identity(&r.host).key()
        };
        let wrapper = remote(0).capability.wrapper;
        ClickSnapshot {
            batch_id: "pb-1".into(),
            click_id: "click-1".into(),
            created_at: t(10),
            items: vec![
                ClickItem {
                    item_id: "i1".into(),
                    item_key: key("demo-daemon"),
                    host_id: "demo-local".into(),
                    enrolment_rev: 1,
                    destination: Destination::Local,
                    host_key: None,
                    account: "update-desk".into(),
                    login_key_id: "key-update-desk".into(),
                    record_id: "demo-daemon".into(),
                    catalog_rev: self.catalog_rev,
                    card_sha256: card("demo-daemon"),
                    installed: ObservedVersion {
                        observation: self.obs[0].0,
                        version: "3.4.0".into(),
                    },
                    upstream: ObservedVersion {
                        observation: self.obs[0].1,
                        version: "3.5.0".into(),
                    },
                    target_version: "3.5.0".into(),
                    wrapper: None,
                    user_files_on_network: false,
                    apt_origins: Vec::new(),
                    npm_origin: None,
                    command_approval: None,
                    system: None,
                },
                ClickItem {
                    item_id: "i2".into(),
                    item_key: key("demo-agent"),
                    host_id: "demo-remote".into(),
                    enrolment_rev: 1,
                    destination: Destination::Ssh {
                        address: "demo-remote.example".into(),
                        port: 22,
                    },
                    host_key: Some(FP.into()),
                    account: "alice".into(),
                    login_key_id: "key-alice".into(),
                    record_id: "demo-agent".into(),
                    catalog_rev: self.catalog_rev,
                    card_sha256: card("demo-agent"),
                    installed: ObservedVersion {
                        observation: self.obs[1].0,
                        version: "1.2.0".into(),
                    },
                    upstream: ObservedVersion {
                        observation: self.obs[1].1,
                        version: "1.3.0".into(),
                    },
                    target_version: "1.3.0".into(),
                    wrapper,
                    user_files_on_network: false,
                    apt_origins: Vec::new(),
                    npm_origin: None,
                    command_approval: None,
                    system: None,
                },
            ],
        }
    }
}

#[test]
fn click_snapshot_round_trips_once_per_click() {
    let f = fixture();
    let s = f.snapshot();
    assert_eq!(
        f.store.insert_click_snapshot(&s).unwrap(),
        ClickWrite::Written
    );
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(s.clone()));
    assert_eq!(
        f.store.click_batch("click-1").unwrap().as_deref(),
        Some("pb-1")
    );
    assert_eq!(f.store.click_snapshot("pb-2").unwrap(), None);
    assert_eq!(f.store.click_batch("click-2").unwrap(), None);

    // The same click again names the batch it made; nothing is written,
    // even with other contents.
    let mut again = s.clone();
    again.batch_id = "pb-2".into();
    again.items.truncate(1);
    assert_eq!(
        f.store.insert_click_snapshot(&again).unwrap(),
        ClickWrite::AlreadyClicked {
            batch_id: "pb-1".into()
        }
    );
    assert_eq!(f.store.click_snapshot("pb-2").unwrap(), None);
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(s.clone()));

    // Another click cannot reuse the batch id.
    let mut other = s;
    other.click_id = "click-2".into();
    assert!(matches!(
        f.store.insert_click_snapshot(&other),
        Err(StoreError::Invalid(_))
    ));
}

#[test]
fn click_items_agree_with_what_they_name() {
    let f = fixture();
    let bad = |g: &dyn Fn(&mut ClickItem), needle: &str| {
        let mut s = f.snapshot();
        g(&mut s.items[1]);
        match f.store.insert_click_snapshot(&s) {
            Err(StoreError::Invalid(m)) => assert!(m.contains(needle), "{needle:?} not in {m:?}"),
            other => panic!("{needle}: {other:?}"),
        }
        assert_eq!(
            f.store.click_snapshot("pb-1").unwrap(),
            None,
            "nothing written"
        );
    };
    bad(&|i| i.enrolment_rev = 2, "no such enrolment revision");
    bad(
        &|i| {
            i.destination = Destination::Ssh {
                address: "192.0.2.99".into(),
                port: 22,
            }
        },
        "destination or host key differs",
    );
    bad(
        &|i| i.host_key = Some(format!("SHA256:{}", "D".repeat(43))),
        "destination or host key differs",
    );
    bad(
        &|i| i.account = "bob".into(),
        "account or login key is not enrolled",
    );
    bad(
        &|i| i.login_key_id = "key-other".into(),
        "account or login key is not enrolled",
    );
    bad(&|i| i.wrapper = None, "wrapper differs");
    bad(&|i| i.catalog_rev = 99, "no such catalog revision");
    bad(&|i| i.record_id = "demo-node".into(), "on another host");
    bad(
        &|i| i.record_id = "no-such-record".into(),
        "not in that catalog revision",
    );
    bad(&|i| i.card_sha256 = "0".repeat(64), "card_sha256");
    let (inst, up) = (f.obs[1].0, f.obs[1].1);
    bad(
        &|i| i.installed.observation = up,
        "is not the record's installed observation",
    );
    bad(
        &|i| i.upstream.observation = inst,
        "is not the record's upstream observation",
    );
    let other_record = f.obs[0].0;
    bad(
        &|i| i.installed.observation = other_record,
        "is not the record's installed observation",
    );
    bad(&|i| i.installed.observation = 9999, "installed observation");
    // The whole snapshot is validated first.
    let mut s = f.snapshot();
    s.items[1].item_key = s.items[0].item_key.clone();
    assert!(matches!(
        f.store.insert_click_snapshot(&s),
        Err(StoreError::Invalid(_))
    ));
}

/// PLAN Task 27b: an item's key is computed from its card
/// (`ItemIdentity`), and the store refuses an item whose key is not its
/// card's identity; a version-1 card has none.
#[test]
fn click_item_key_must_match_card_identity() {
    let f = fixture();
    let refused = |g: &dyn Fn(&mut ClickItem), needle: &str| {
        let mut s = f.snapshot();
        s.items.truncate(1);
        g(&mut s.items[0]);
        match f.store.insert_click_snapshot(&s) {
            Err(StoreError::Invalid(m)) => assert!(m.contains(needle), "{needle:?} not in {m:?}"),
            other => panic!("{needle}: {other:?}"),
        }
        assert_eq!(f.store.click_snapshot("pb-1").unwrap(), None);
    };
    // A well-formed key that is not this card's.
    refused(
        &|i| i.item_key = format!("item1-sha256:{}", "a".repeat(64)),
        "item_key is not the card's item identity",
    );
    // Another card's key, on the same host.
    let other = f.snapshot().items[1].item_key.clone();
    refused(
        &|i| i.item_key = other.clone(),
        "item_key is not the card's item identity",
    );
    // A version-1 card on the same host, named with its own card hash.
    let cat = f.store.catalog_at(f.catalog_rev).unwrap();
    let v1 = click::card_sha256(cat.record("example-cli").unwrap());
    refused(
        &|i| {
            i.record_id = "example-cli".into();
            i.card_sha256 = v1.clone();
        },
        "a version-1 card cannot be a click snapshot item",
    );
    // The card's own key is accepted.
    assert_eq!(
        f.store.insert_click_snapshot(&f.snapshot()).unwrap(),
        ClickWrite::Written
    );
}

#[test]
fn snapshot_rows_are_immutable() {
    let f = fixture();
    f.store.insert_click_snapshot(&f.snapshot()).unwrap();
    let raw = rusqlite::Connection::open(f.dir.path().join("desk.db")).unwrap();
    raw.pragma_update(None, "foreign_keys", "ON").unwrap();
    let refused = |sql: &str| assert!(raw.execute_batch(sql).is_err(), "{sql}");

    // No column of a batch or an item changes.
    for col in ["batch_id", "click_id", "item_count", "created_at"] {
        refused(&format!("UPDATE click_batches SET {col} = {col}"));
    }
    for col in [
        "batch_id",
        "item_id",
        "ordinal",
        "item_key",
        "host_id",
        "enrolment_rev",
        "transport",
        "address",
        "port",
        "host_key",
        "account",
        "login_key_id",
        "record_id",
        "catalog_rev",
        "card_sha256",
        "installed_obs",
        "installed_version",
        "upstream_obs",
        "upstream_version",
        "target_version",
        "wrapper_version",
        "wrapper_sha256",
    ] {
        refused(&format!("UPDATE click_items SET {col} = {col}"));
    }
    // Nothing is deleted.
    refused("DELETE FROM click_items");
    refused("DELETE FROM click_batches");
    // Nothing is replaced, a batch's click included.
    refused(
        "INSERT OR REPLACE INTO click_batches(batch_id, click_id, item_count, created_at) \
         VALUES ('pb-1', 'click-9', 1, 'x')",
    );
    refused(
        "INSERT OR REPLACE INTO click_batches(batch_id, click_id, item_count, created_at) \
         VALUES ('pb-9', 'click-1', 1, 'x')",
    );
    refused(
        "INSERT OR REPLACE INTO click_items SELECT batch_id, item_id, ordinal, item_key, \
         host_id, enrolment_rev, transport, address, port, host_key, account, login_key_id, \
         record_id, catalog_rev, card_sha256, installed_obs, installed_version, upstream_obs, \
         upstream_version, '9.9.9', wrapper_version, wrapper_sha256 FROM click_items \
         WHERE item_id = 'i1'",
    );
    // A sealed batch takes no further item, under a new id and key.
    refused(
        "INSERT INTO click_items SELECT batch_id, 'i3', 2, 'item1-sha256:' || \
         replace(substr(item_key, 14), 'a', 'c'), host_id, enrolment_rev, transport, address, \
         port, host_key, account, login_key_id, record_id, catalog_rev, card_sha256, \
         installed_obs, installed_version, upstream_obs, upstream_version, target_version, \
         wrapper_version, wrapper_sha256 FROM click_items WHERE item_id = 'i1'",
    );
    refused(
        "INSERT INTO click_items SELECT batch_id, 'i3', 1, 'item1-sha256:' || \
         replace(substr(item_key, 14), 'a', 'c'), host_id, enrolment_rev, transport, address, \
         port, host_key, account, login_key_id, record_id, catalog_rev, card_sha256, \
         installed_obs, installed_version, upstream_obs, upstream_version, target_version, \
         wrapper_version, wrapper_sha256 FROM click_items WHERE item_id = 'i1'",
    );
    // The snapshot reads back unchanged.
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(f.snapshot()));

    // A new batch's items obey the destination rules.
    raw.execute_batch(
        "INSERT INTO click_batches(batch_id, click_id, item_count, created_at) \
         VALUES ('pb-raw', 'click-raw', 2, 'x')",
    )
    .unwrap();
    let item = |transport: &str, address: &str, port: &str, key: &str| {
        format!(
            "INSERT INTO click_items SELECT 'pb-raw', 'r1', 0, item_key, host_id, enrolment_rev, \
             '{transport}', {address}, {port}, {key}, account, login_key_id, record_id, \
             catalog_rev, card_sha256, installed_obs, installed_version, upstream_obs, \
             upstream_version, target_version, wrapper_version, wrapper_sha256, kind FROM click_items \
             WHERE item_id = 'i2'"
        )
    };
    refused(&item("ssh", "NULL", "22", "host_key"));
    refused(&item("ssh", "address", "NULL", "host_key"));
    refused(&item("ssh", "address", "22", "NULL"));
    refused(&item("local", "address", "22", "host_key"));
    refused(&item("ssh", "address", "0", "host_key"));
    refused(&item("tcp", "address", "22", "host_key"));
    raw.execute_batch(&item("ssh", "address", "port", "host_key"))
        .unwrap();
}

/// A database made before migration 0026 gains its tables cleanly and
/// keeps its data.
#[test]
fn migration_0026_applies_to_an_existing_database() {
    let dir = private_tempdir();
    {
        let store = Store::open(dir.path()).unwrap();
        store
            .save_catalog(&examples(), ud_store::Actor::Owner, 0)
            .unwrap();
    }
    // Back to schema 25, as an earlier build left it.
    {
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        raw.execute_batch(
            "DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs; DROP TRIGGER resource_holds_batch_exists; DROP TABLE trusted_wrapper; DROP TABLE host_request_keys; DROP TABLE card_not_tracked; DROP TABLE card_checks; \
             DROP TABLE click_items; DROP TABLE click_batches; DROP TABLE host_enrolments; \
             DROP TRIGGER catalog_revs_no_replace; DROP TRIGGER observations_no_replace; \
             DROP INDEX sessions_last_seen; \
             PRAGMA user_version = 25;",
        )
        .unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let v: i64 = rusqlite::Connection::open(dir.path().join("desk.db"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert!(v >= 28, "{v}");
    assert!(store.current_catalog().unwrap().is_some(), "data kept");
    assert_eq!(store.record_host_enrolment(&remote(0)).unwrap(), 1);
    assert_eq!(store.click_snapshot("pb-1").unwrap(), None);
}

// --- review P126 ------------------------------------------------------------

/// A raw connection as an attacker with the database file would have it:
/// foreign keys on, recursive triggers off (SQLite's default).
fn raw(dir: &std::path::Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(dir.join("desk.db")).unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    c.pragma_update(None, "recursive_triggers", "OFF").unwrap();
    c
}

#[track_caller]
fn refused_sql(c: &rusqlite::Connection, sql: &str) {
    assert!(c.execute_batch(sql).is_err(), "accepted: {sql}");
}

/// P126-C1: the snapshot tables are `WITHOUT ROWID`, so an explicit rowid
/// cannot collide with, and silently replace, a row whose declared key
/// differs.
#[test]
fn snapshot_tables_refuse_explicit_rowid_replace() {
    let f = fixture();
    let s = f.snapshot();
    f.store.insert_click_snapshot(&s).unwrap();
    let local_before = f.store.host_enrolment("demo-local").unwrap();
    let c = raw(f.dir.path());
    for t in ["host_enrolments", "click_batches", "click_items"] {
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [t],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.contains("WITHOUT ROWID"), "{t}: {sql}");
    }
    // The next revision of a host no snapshot names, under the rowid of
    // its first revision.
    refused_sql(
        &c,
        "INSERT OR REPLACE INTO host_enrolments(rowid, host_id, rev, content_json, \
         content_sha256, clock_offset_ms, first_observed_at, last_observed_at) \
         SELECT 1, host_id, 2, content_json, content_sha256, 0, first_observed_at, \
         last_observed_at FROM host_enrolments WHERE host_id = 'demo-local'",
    );
    // An item moved into a new batch under its own rowid.
    c.execute_batch(
        "INSERT INTO click_batches(batch_id, click_id, item_count, created_at) \
         VALUES ('pb-x', 'click-x', 1, 'x')",
    )
    .unwrap();
    refused_sql(
        &c,
        "INSERT OR REPLACE INTO click_items(rowid, batch_id, item_id, ordinal, item_key, \
         host_id, enrolment_rev, transport, address, port, host_key, account, login_key_id, \
         record_id, catalog_rev, card_sha256, installed_obs, installed_version, upstream_obs, \
         upstream_version, target_version, wrapper_version, wrapper_sha256) \
         SELECT 1, 'pb-x', item_id, 0, item_key, host_id, enrolment_rev, transport, address, \
         port, host_key, account, login_key_id, record_id, catalog_rev, card_sha256, \
         installed_obs, installed_version, upstream_obs, upstream_version, target_version, \
         wrapper_version, wrapper_sha256 FROM click_items WHERE item_id = 'i1'",
    );
    refused_sql(
        &c,
        "INSERT OR REPLACE INTO click_batches(rowid, batch_id, click_id, item_count, \
         created_at) VALUES (1, 'pb-y', 'click-y', 1, 'x')",
    );
    // Nothing was lost.
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(s));
    assert_eq!(f.store.host_enrolment("demo-local").unwrap(), local_before);
}

/// P126-C5: an UPSERT is refused on every snapshot table.
#[test]
fn snapshot_tables_refuse_upsert() {
    let f = fixture();
    let s = f.snapshot();
    f.store.insert_click_snapshot(&s).unwrap();
    let before = f.store.host_enrolment_rev("demo-remote", 1).unwrap();
    let c = raw(f.dir.path());
    refused_sql(
        &c,
        "INSERT INTO host_enrolments SELECT * FROM host_enrolments WHERE host_id = 'demo-remote' \
         ON CONFLICT(host_id, rev) DO UPDATE SET content_json = '{}'",
    );
    refused_sql(
        &c,
        "INSERT INTO host_enrolments SELECT * FROM host_enrolments WHERE host_id = 'demo-remote' \
         ON CONFLICT DO UPDATE SET clock_offset_ms = 1, last_observed_at = '9999'",
    );
    refused_sql(
        &c,
        "INSERT INTO click_batches VALUES ('pb-1', 'click-9', 2, 'x') \
         ON CONFLICT(batch_id) DO UPDATE SET click_id = excluded.click_id",
    );
    refused_sql(
        &c,
        "INSERT INTO click_batches VALUES ('pb-9', 'click-1', 2, 'x') \
         ON CONFLICT(click_id) DO NOTHING",
    );
    refused_sql(
        &c,
        "INSERT INTO click_items SELECT * FROM click_items WHERE item_id = 'i1' \
         ON CONFLICT(batch_id, item_id) DO UPDATE SET target_version = '9.9.9'",
    );
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(s));
    assert_eq!(
        f.store.host_enrolment_rev("demo-remote", 1).unwrap(),
        before
    );
}

/// P126-C2: the catalog revision and the observations a snapshot names
/// cannot be replaced, upserted or deleted, and the store's own writes
/// still work.
#[test]
fn snapshot_parents_cannot_be_replaced() {
    let f = fixture();
    let s = f.snapshot();
    f.store.insert_click_snapshot(&s).unwrap();
    let c = raw(f.dir.path());
    let rev = f.catalog_rev;
    let sources = |c: &rusqlite::Connection| -> String {
        c.query_row(
            "SELECT sources FROM catalog_revs WHERE rev = ?1",
            [rev],
            |r| r.get(0),
        )
        .unwrap()
    };
    let before = sources(&c);
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO catalog_revs(rev, created_at, actor, sources) \
             VALUES ({rev}, 'x', 'owner', '{{}}')"
        ),
    );
    refused_sql(
        &c,
        &format!(
            "INSERT OR REPLACE INTO catalog_revs(rowid, created_at, actor, sources) \
             VALUES ({rev}, 'x', 'owner', '{{}}')"
        ),
    );
    refused_sql(
        &c,
        &format!(
            "INSERT INTO catalog_revs(rev, created_at, actor, sources) \
             VALUES ({rev}, 'x', 'owner', '{{}}') \
             ON CONFLICT(rev) DO UPDATE SET sources = excluded.sources"
        ),
    );
    refused_sql(&c, &format!("DELETE FROM catalog_revs WHERE rev = {rev}"));
    refused_sql(&c, "UPDATE catalog_revs SET sources = '{}'");
    assert_eq!(sources(&c), before);

    let columns = "check_id, record_id, axis, catalog_rev, probe_rev, scope_rev, started_seq, \
                   started_at, finished_at, origin, adapter, target, state";
    let version = |c: &rusqlite::Connection, seq: i64| -> Option<String> {
        c.query_row(
            "SELECT parsed_version FROM observations WHERE seq = ?1",
            [seq],
            |r| r.get(0),
        )
        .unwrap()
    };
    for seq in [f.obs[1].0, f.obs[1].1] {
        let before = version(&c, seq);
        refused_sql(
            &c,
            &format!(
                "INSERT OR REPLACE INTO observations(seq, {columns}, parsed_version) \
                 SELECT seq, {columns}, '9.9.9' FROM observations WHERE seq = {seq}"
            ),
        );
        refused_sql(
            &c,
            &format!(
                "INSERT OR REPLACE INTO observations(rowid, {columns}, parsed_version) \
                 SELECT seq, {columns}, '9.9.9' FROM observations WHERE seq = {seq}"
            ),
        );
        refused_sql(
            &c,
            &format!(
                "INSERT INTO observations(seq, {columns}, parsed_version) \
                 SELECT seq, {columns}, '9.9.9' FROM observations WHERE seq = {seq} \
                 ON CONFLICT(seq) DO UPDATE SET parsed_version = excluded.parsed_version"
            ),
        );
        refused_sql(&c, &format!("DELETE FROM observations WHERE seq = {seq}"));
        assert_eq!(version(&c, seq), before, "observation {seq}");
    }
    assert_eq!(f.store.click_snapshot("pb-1").unwrap(), Some(s));

    // The store's own writes are unaffected: a new observation and a new
    // catalog revision.
    let h = f
        .store
        .begin_check(CheckScope::All, CheckOrigin::Owner, t(20))
        .unwrap();
    f.store
        .append_observation(
            &h,
            installed("example-cli", ObsState::Verified, "3.5.0", t(21)),
            ud_core::evidence::ReadingSource::Desk,
        )
        .unwrap();
    let mut cat = f.store.catalog_at(rev).unwrap();
    edit_record(&mut cat, "example-tool", |s| {
        s.replace("Example tool", "Example tool 2")
    });
    let next = f
        .store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
    assert!(next > rev);
}

/// P126-C3: each item's versions are its observations' parsed versions,
/// on both axes.
#[test]
fn click_items_carry_their_observations_versions() {
    let f = fixture();
    // A later re-check whose reads failed: observations without versions.
    let run = card_run(
        &f.store,
        "demo-agent",
        Some(1),
        Some(ud_core::checker::InstalledOutcome::Failed {
            class: "timeout".into(),
        }),
        Some(ud_core::checker::UpstreamOutcome::Failed {
            class: "timeout".into(),
        }),
        ud_core::checker::Verdict::Accepted,
        t(4),
    );
    let run = f.store.card_check(run).unwrap().unwrap();
    let (off, failed) = (run.installed_obs.unwrap(), run.upstream_obs.unwrap());
    let bad = |g: &dyn Fn(&mut ClickItem), needle: &str| {
        let mut s = f.snapshot();
        g(&mut s.items[1]);
        match f.store.insert_click_snapshot(&s) {
            Err(StoreError::Invalid(m)) => assert!(m.contains(needle), "{needle:?} not in {m:?}"),
            other => panic!("{needle}: {other:?}"),
        }
        assert_eq!(
            f.store.click_snapshot("pb-1").unwrap(),
            None,
            "nothing written"
        );
    };
    bad(
        &|i| i.installed.version = "1.1.0".into(),
        "installed observation",
    );
    bad(
        &|i| i.installed.version = "1.1.0".into(),
        "read \"1.2.0\", not \"1.1.0\"",
    );
    bad(
        &|i| i.upstream.version = "1.4.0".into(),
        "read \"1.3.0\", not \"1.4.0\"",
    );
    bad(&|i| i.installed.observation = off, "has no parsed version");
    bad(&|i| i.upstream.observation = failed, "upstream observation");
    bad(
        &|i| i.upstream.observation = failed,
        "has no parsed version",
    );
}

/// P126-C5: two connections recording the same host at once allocate
/// revisions without a gap or a lost write, and two submissions of one
/// click make one batch.
#[test]
fn competing_connections_allocate_revisions_and_clicks_once() {
    let f = fixture();
    let barrier = std::sync::Barrier::new(2);
    let revs: Vec<i64> = std::thread::scope(|sc| {
        let handles: Vec<_> = [2201u16, 2202]
            .into_iter()
            .map(|port| {
                let conn = f.store.connection().unwrap();
                let barrier = &barrier;
                let mut e = remote(50);
                e.destination = Destination::Ssh {
                    address: "demo-remote.example".into(),
                    port,
                };
                sc.spawn(move || {
                    barrier.wait();
                    conn.record_host_enrolment(&e).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sorted = revs.clone();
    sorted.sort();
    assert_eq!(sorted, vec![2, 3], "{revs:?}");
    for rev in 1..=3 {
        assert!(
            f.store
                .host_enrolment_rev("demo-remote", rev)
                .unwrap()
                .is_some()
        );
    }

    // The same click from two connections at once: one batch.
    let s = f.snapshot();
    let barrier = std::sync::Barrier::new(2);
    let outcomes: Vec<(String, ClickWrite)> = std::thread::scope(|sc| {
        let handles: Vec<_> = ["pb-1", "pb-2"]
            .into_iter()
            .map(|batch| {
                let conn = f.store.connection().unwrap();
                let barrier = &barrier;
                let mut s = s.clone();
                s.batch_id = batch.into();
                sc.spawn(move || {
                    barrier.wait();
                    (batch.to_owned(), conn.insert_click_snapshot(&s).unwrap())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let winner = f.store.click_batch("click-1").unwrap().unwrap();
    for (batch, outcome) in &outcomes {
        if *batch == winner {
            assert_eq!(outcome, &ClickWrite::Written);
        } else {
            assert_eq!(
                outcome,
                &ClickWrite::AlreadyClicked {
                    batch_id: winner.clone()
                }
            );
            assert_eq!(f.store.click_snapshot(batch).unwrap(), None);
        }
    }
    assert!(f.store.click_snapshot(&winner).unwrap().is_some());
}

/// P126-C1: a database at schema 27, with the old rowid tables holding a
/// snapshot, is rebuilt by 0028 with every row kept.
#[test]
fn migration_0028_rebuilds_snapshot_tables_keeping_rows() {
    let f = fixture();
    let s = f.snapshot();
    f.store.insert_click_snapshot(&s).unwrap();
    let mut changed = remote(30);
    changed.capability.dpkg_repack = false;
    f.store.record_host_enrolment(&changed).unwrap();
    let enrolments: Vec<_> = (1..=2)
        .map(|r| f.store.host_enrolment_rev("demo-remote", r).unwrap())
        .collect();
    let Fixture { dir, store, .. } = f;
    drop(store);
    // Back to schema 27: 0026's rowid tables with the same rows.
    {
        let c = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        let old = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/migrations/0026_enrolments_and_clicks.sql"),
        )
        .unwrap();
        c.execute_batch(
            "CREATE TEMP TABLE e AS SELECT host_id, rev, content_json, content_sha256, \
                 clock_offset_ms, first_observed_at, last_observed_at FROM host_enrolments; \
             CREATE TEMP TABLE b AS SELECT * FROM click_batches; \
             CREATE TEMP TABLE i AS SELECT * FROM click_items; \
             ALTER TABLE i DROP COLUMN kind; \
             DROP TABLE click_item_system; DROP TABLE system_vectors; DROP TABLE single_phase_acts; DROP TABLE signed_gos; DROP TABLE request_closures; DROP TABLE signed_acts; DROP TABLE trusted_xfer; DROP TABLE run_steps; DROP TABLE run_commands; DROP TABLE item_runs; DROP TRIGGER resource_holds_batch_exists; DROP TABLE trusted_wrapper; DROP TABLE host_request_keys; DROP TABLE card_not_tracked; DROP TABLE card_checks; \
             DROP TABLE click_items; DROP TABLE click_batches; DROP TABLE host_enrolments; \
             DROP TRIGGER catalog_revs_no_replace; DROP TRIGGER observations_no_replace;",
        )
        .unwrap();
        c.execute_batch(&old).unwrap();
        c.execute_batch(
            "INSERT INTO host_enrolments SELECT * FROM e ORDER BY host_id, rev; \
             INSERT INTO click_batches SELECT * FROM b; \
             INSERT INTO click_items SELECT * FROM i ORDER BY batch_id, ordinal; \
             PRAGMA user_version = 27;",
        )
        .unwrap();
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'click_items'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!sql.contains("WITHOUT ROWID"));
    }
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.click_snapshot("pb-1").unwrap(), Some(s));
    for (n, e) in enrolments.iter().enumerate() {
        let rev = i64::try_from(n + 1).unwrap();
        assert_eq!(&store.host_enrolment_rev("demo-remote", rev).unwrap(), e);
    }
    let c = raw(dir.path());
    for t in ["host_enrolments", "click_batches", "click_items"] {
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [t],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.contains("WITHOUT ROWID"), "{t}");
    }
    // The triggers came back with the tables.
    refused_sql(&c, "DELETE FROM click_items");
    refused_sql(&c, "UPDATE host_enrolments SET content_json = '{}'");
    let fk: i64 = c
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk, 0);
    // The next revision follows on.
    let mut next = remote(40);
    next.capability.systemd = true;
    next.exploration_roots.push("/srv/example".into());
    assert_eq!(store.record_host_enrolment(&next).unwrap(), 3);
}

/// PLAN Task 27: a revision that carries every account's home keeps it
/// exactly: the homes cannot be changed, removed or replaced in place,
/// and a re-check observing other homes is a new revision.
#[test]
fn revision_homes_are_immutable() {
    let (d, store) = open_with_catalog();
    let mut e = remote(0);
    e.account_homes = Some(vec!["/home/demo".into(), "/srv/other-user".into()]);
    assert_eq!(store.record_host_enrolment(&e).unwrap(), 1);
    let raw = raw(d.path());
    let content: String = raw
        .query_row(
            "SELECT content_json FROM host_enrolments WHERE rev = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        content.contains(r#""account_homes":["/home/demo","/srv/other-user"]"#),
        "{content}"
    );
    let without = content.replace(r#""account_homes":["/home/demo","/srv/other-user"],"#, "");
    let fewer = content.replace(r#","/srv/other-user""#, "");
    for c in [&without, &fewer] {
        refused_sql(
            &raw,
            &format!(
                "UPDATE host_enrolments SET content_json = '{}' WHERE rev = 1",
                c.replace('\'', "''")
            ),
        );
    }
    refused_sql(
        &raw,
        &format!(
            "INSERT OR REPLACE INTO host_enrolments(host_id, rev, content_json, content_sha256, \
             clock_offset_ms, first_observed_at, last_observed_at) SELECT host_id, rev, '{}', \
             content_sha256, 0, first_observed_at, last_observed_at FROM host_enrolments \
             WHERE rev = 1",
            fewer.replace('\'', "''")
        ),
    );
    refused_sql(&raw, "DELETE FROM host_enrolments WHERE rev = 1");
    let got = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(got.enrolment.account_homes, e.account_homes);
    // Other homes observed: a new revision; the first keeps its own.
    let mut next = remote(10);
    next.account_homes = Some(vec!["/home/demo".into()]);
    assert_eq!(store.record_host_enrolment(&next).unwrap(), 2);
    let first = store.host_enrolment_rev("demo-remote", 1).unwrap().unwrap();
    assert_eq!(first.enrolment.account_homes, e.account_homes);
}

/// Review P194-C1: the desk keeps one trusted wrapper release. A record
/// trusts only that release's SHA-256; a replaced release withdraws every
/// host's trust with a new revision that observes nothing new, leaving
/// earlier revisions as they were; and reopening the store keeps it.
#[test]
fn trusted_wrapper_release_is_kept_and_its_replacement_withdraws_trust() {
    let (d, store) = open_with_catalog();
    let release = |v: &str, sha: &str| WrapperInstall {
        version: v.into(),
        sha256: sha.into(),
    };
    let a = release("1.0.0", &"ab".repeat(32));
    let b = release("1.1.0", &"cd".repeat(32));
    let trusting = |secs: i64| {
        let mut e = remote(secs);
        e.capability.wrapper_trusted = true;
        e
    };
    // Nothing is trusted yet: a record cannot claim trust.
    assert_eq!(store.trusted_wrapper().unwrap(), None);
    let e = store.record_host_enrolment(&trusting(0)).unwrap_err();
    assert!(matches!(e, StoreError::Invalid(_)), "{e:?}");
    assert_eq!(store.host_enrolment("demo-remote").unwrap(), None);
    // The first release.
    assert_eq!(
        store.trust_wrapper_release(&a, t(1)).unwrap(),
        ud_store::TrustChange::First
    );
    let got = store.trusted_wrapper().unwrap().unwrap();
    assert_eq!((got.release.clone(), got.previous), (a.clone(), None));
    assert_eq!(got.trusted_at, t(1));
    assert_eq!(
        store.trust_wrapper_release(&a, t(2)).unwrap(),
        ud_store::TrustChange::Unchanged
    );
    // A trusted record of release A, and an untrusted one of another host.
    assert_eq!(store.record_host_enrolment(&trusting(10)).unwrap(), 1);
    assert_eq!(store.record_host_enrolment(&local(10)).unwrap(), 1);
    // A record trusting another SHA-256 is refused.
    let mut other = trusting(20);
    other.capability.wrapper.as_mut().unwrap().sha256 = "ef".repeat(32);
    assert!(matches!(
        store.record_host_enrolment(&other),
        Err(StoreError::Invalid(_))
    ));
    let before = store.host_enrolment_rev("demo-remote", 1).unwrap().unwrap();
    assert_eq!(before.enrolment.capability.actionable_wrapper(), Some(&a));
    // Reopened (a restart without the release file): still trusted.
    drop(store);
    let store = Store::open(d.path()).unwrap();
    assert_eq!(store.trusted_wrapper().unwrap().unwrap().release, a);
    // Release B replaces A: demo-remote's trust is withdrawn by revision 2,
    // with the same observation and settings; demo-local is untouched.
    assert_eq!(
        store.trust_wrapper_release(&b, t(30)).unwrap(),
        ud_store::TrustChange::Replaced {
            previous: a.clone(),
            withdrawn: vec!["demo-remote".into()],
        }
    );
    let got = store.trusted_wrapper().unwrap().unwrap();
    assert_eq!((got.release, got.previous), (b.clone(), Some(a.clone())));
    let now = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(now.rev, 2);
    assert_eq!(now.enrolment.capability.actionable_wrapper(), None);
    assert_eq!(
        now.enrolment.capability.wrapper, before.enrolment.capability.wrapper,
        "still observed"
    );
    assert_eq!(now.enrolment.capability.observed_at, t(10));
    assert_eq!(now.first_observed_at, t(10), "no new observation");
    assert_eq!(now.settings_sha256, before.settings_sha256);
    assert_eq!(
        store.host_enrolment_rev("demo-remote", 1).unwrap().unwrap(),
        before,
        "history unchanged"
    );
    assert_eq!(store.host_enrolment("demo-local").unwrap().unwrap().rev, 1);
    // A re-check that observes release A again keeps it untrusted: the
    // same content, so the same revision.
    assert_eq!(store.record_host_enrolment(&remote(40)).unwrap(), 2);
    // Observing B, trusted, is the next revision.
    // PLAN Task 28b Part 1: separated, as that wrapper confirmed.
    let mut on_b = trusting(50);
    on_b.capability.wrapper = Some(b.clone());
    on_b.capability.separation = Some(ud_core::enrolment::Separation {
        pi_account: "update-desk-pi".into(),
        login_key_id: "ssh-default-identity".into(),
        user_manager: true,
    });
    assert!(
        on_b.revision_content().contains("\"separation\""),
        "revision content"
    );
    assert!(
        !remote(0).revision_content().contains("separation"),
        "a record without it has the content it had before"
    );
    assert_eq!(store.record_host_enrolment(&on_b).unwrap(), 3);
    // Back to A: B's trust is withdrawn in turn.
    assert_eq!(
        store.trust_wrapper_release(&a, t(60)).unwrap(),
        ud_store::TrustChange::Replaced {
            previous: b,
            withdrawn: vec!["demo-remote".into()],
        }
    );
    let now = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(now.rev, 4);
    assert_eq!(now.enrolment.capability.actionable_wrapper(), None);
    // The separation it confirmed is withdrawn with it.
    assert_eq!(now.enrolment.capability.separation, None);
    assert!(
        store
            .host_enrolment_rev("demo-remote", 3)
            .unwrap()
            .unwrap()
            .enrolment
            .capability
            .separation
            .is_some(),
        "history unchanged"
    );
}

/// PLAN Task 28 Part B2b: the desk keeps one trusted account helper
/// release beside the wrapper's, kept across a reopening and replaced by
/// another, the earlier one named; it changes no host record and leaves
/// the wrapper's trust as it was; the row is never deleted.
#[test]
fn trusted_xfer_release_is_kept_and_replaced_apart_from_the_wrappers() {
    let (d, store) = open_with_catalog();
    let release = |v: &str, sha: &str| WrapperInstall {
        version: v.into(),
        sha256: sha.into(),
    };
    let w = release("1.0.0", &"ab".repeat(32));
    let a = release("1.0.0", &"e1".repeat(32));
    let b = release("1.1.0", &"e2".repeat(32));
    assert_eq!(store.trusted_xfer().unwrap(), None);
    store.trust_wrapper_release(&w, t(0)).unwrap();
    let mut e = remote(10);
    e.capability.wrapper_trusted = true;
    assert_eq!(store.record_host_enrolment(&e).unwrap(), 1);
    assert_eq!(
        store.trust_xfer_release(&a, t(1)).unwrap(),
        ud_store::TrustChange::First
    );
    assert_eq!(
        store.trust_xfer_release(&a, t(2)).unwrap(),
        ud_store::TrustChange::Unchanged
    );
    let got = store.trusted_xfer().unwrap().unwrap();
    assert_eq!(
        (got.release, got.previous, got.trusted_at),
        (a.clone(), None, t(1))
    );
    // A restart without the release file keeps it.
    drop(store);
    let store = Store::open(d.path()).unwrap();
    assert_eq!(store.trusted_xfer().unwrap().unwrap().release, a);
    assert_eq!(
        store.trust_xfer_release(&b, t(30)).unwrap(),
        ud_store::TrustChange::Replaced {
            previous: a.clone(),
            withdrawn: Vec::new(),
        }
    );
    let got = store.trusted_xfer().unwrap().unwrap();
    assert_eq!((got.release, got.previous), (b, Some(a)));
    // No host record changed, and the wrapper's trust is its own.
    let now = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(now.rev, 1);
    assert_eq!(now.enrolment.capability.actionable_wrapper(), Some(&w));
    assert_eq!(store.trusted_wrapper().unwrap().unwrap().release, w);
    // Invalid releases are refused; the row is never deleted.
    assert!(matches!(
        store.trust_xfer_release(&release("1", "zz"), t(40)),
        Err(StoreError::Invalid(_))
    ));
    let c = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
    assert!(c.execute("DELETE FROM trusted_xfer", []).is_err());
}

/// Review P196: a stored record that cannot be read when trust is
/// withdrawn is named by its host, and the transaction rolls back
/// whole: a host processed before it keeps its revision, and the earlier
/// release stays trusted.
#[test]
fn corrupt_record_during_withdrawal_names_its_host_and_rolls_back() {
    let (d, store) = open_with_catalog();
    let a = WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    };
    let b = WrapperInstall {
        version: "1.1.0".into(),
        sha256: "cd".repeat(32),
    };
    store.trust_wrapper_release(&a, t(1)).unwrap();
    // `demo-local` sorts first and trusts A; `demo-remote`'s latest
    // revision is unreadable.
    let mut first = local(10);
    first.capability.wrapper = Some(a.clone());
    first.capability.wrapper_trusted = true;
    assert_eq!(store.record_host_enrolment(&first).unwrap(), 1);
    let mut second = remote(10);
    second.capability.wrapper_trusted = true;
    assert_eq!(store.record_host_enrolment(&second).unwrap(), 1);
    raw(d.path())
        .execute_batch(
            "INSERT INTO host_enrolments(host_id, rev, content_json, content_sha256, \
             clock_offset_ms, first_observed_at, last_observed_at) SELECT host_id, 2, '{}', \
             content_sha256, 0, first_observed_at, last_observed_at FROM host_enrolments \
             WHERE host_id = 'demo-remote' AND rev = 1",
        )
        .unwrap();
    let e = store.trust_wrapper_release(&b, t(30)).unwrap_err();
    assert!(matches!(e, StoreError::Corrupt(_)), "{e:?}");
    let shown = e.to_string();
    assert!(shown.contains("host demo-remote"), "{shown}");
    assert_eq!(
        shown.matches("stored data is corrupt").count(),
        1,
        "{shown}"
    );
    // Nothing was kept: demo-local still trusts A at revision 1.
    let kept = store.host_enrolment("demo-local").unwrap().unwrap();
    assert_eq!(kept.rev, 1);
    assert_eq!(kept.enrolment.capability.actionable_wrapper(), Some(&a));
    let trusted = store.trusted_wrapper().unwrap().unwrap();
    assert_eq!((trusted.release, trusted.previous), (a, None));
}

/// Review P196-C1: the signer's gate reads the latest revision and the
/// trusted release under the write lock every capability write takes, so
/// no write can commit while it runs; it writes nothing.
#[test]
fn latest_enrolment_gate_holds_the_write_lock_and_writes_nothing() {
    let (d, store) = open_with_catalog();
    let a = WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    };
    store.trust_wrapper_release(&a, t(1)).unwrap();
    let mut e = remote(10);
    e.capability.wrapper_trusted = true;
    assert_eq!(store.record_host_enrolment(&e).unwrap(), 1);
    let other = raw(d.path());
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    let seen = store
        .with_latest_enrolment("demo-remote", |latest, trusted| {
            // A writer on another connection cannot begin meanwhile: it
            // gets `SQLITE_BUSY` (review P198), not some other failure.
            let busy = other.execute_batch("BEGIN IMMEDIATE");
            assert!(
                matches!(
                    &busy,
                    Err(rusqlite::Error::SqliteFailure(e, _))
                        if e.code == rusqlite::ErrorCode::DatabaseBusy
                ),
                "the gate holds the write lock: {busy:?}"
            );
            (
                latest.map(|l| (l.rev, l.enrolment.capability.clone())),
                trusted.map(|t| t.release.clone()),
            )
        })
        .unwrap();
    assert_eq!(seen.0, Some((1, e.capability.clone())));
    assert_eq!(seen.1, Some(a));
    // Released afterwards, with nothing written.
    other.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    assert!(
        store
            .with_latest_enrolment("demo-absent", |l, _| l.is_none())
            .unwrap()
    );
    assert_eq!(store.host_enrolment("demo-remote").unwrap().unwrap().rev, 1);
}

/// PLAN Task 28b Part 2 Batch 1.1: a separation result is kept only in the
/// revision it was recorded with, under the host card it was bound to. It
/// is withdrawn with the wrapper's trust; on a change of host settings
/// alone (identical content, a new revision); when a record without a
/// host card is written; and when a record whose content changed still
/// carries the old result. History is never rewritten.
#[test]
fn separation_result_is_withdrawn_with_the_wrapper_and_on_a_revision_change() {
    use ud_core::enrolment::{ResultBinding, ResultOutcome, Separation, SeparationResult};
    let (_d, store) = open_with_catalog();
    let a = WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    };
    store.trust_wrapper_release(&a, t(0)).unwrap();
    let card = store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .unwrap()
        .clone();
    let settings = ud_core::enrolment::settings_sha256(&card);
    let with_result = |secs: i64, settings: &str| {
        let mut e = remote(secs);
        e.capability.wrapper_trusted = true;
        e.capability.separation = Some(Separation {
            pi_account: "update-desk-pi".into(),
            login_key_id: "key-update-desk".into(),
            user_manager: true,
        });
        let r = SeparationResult {
            outcome: ResultOutcome::Refused,
            reasons: vec![ud_core::separation::ROUTES_NOT_BUILT.into()],
            profile: None,
            checked_at: Some(t(secs)),
            binding: ResultBinding {
                settings_sha256: settings.into(),
                configuration_sha256: e.configuration_sha256(),
                wrapper_sha256: a.sha256.clone(),
            },
            facts: None,
            system: None,
        };
        e.capability.separation_result = Some(r);
        e.validate().unwrap();
        e
    };
    let result_of = |rev: i64| {
        store
            .host_enrolment_rev("demo-remote", rev)
            .unwrap()
            .unwrap()
            .enrolment
            .capability
            .separation_result
    };
    // Recorded under its host card: kept.
    let rev = store
        .record_host_enrolment_for(&with_result(10, &settings), &card)
        .unwrap();
    assert_eq!(rev, 1);
    assert!(result_of(1).is_some());
    // A later check under the same card: its own revision (the check
    // time is revision content), still kept.
    assert_eq!(
        store
            .record_host_enrolment_for(&with_result(11, &settings), &card)
            .unwrap(),
        2
    );
    assert!(result_of(2).is_some());
    // The host's settings alone change: a new revision without it.
    let mut moved = card.clone();
    if let ud_core::hosts::Transport::Ssh { port, .. } = &mut moved.transport {
        *port = 2222;
    }
    let rev = store
        .record_host_enrolment_for(&with_result(12, &settings), &moved)
        .unwrap();
    assert_eq!(result_of(rev), None, "another host card");
    // Without a host card: withdrawn.
    let rev = store
        .record_host_enrolment(&with_result(13, &settings))
        .unwrap();
    assert_eq!(result_of(rev), None, "no host card");
    // The content changed but the old result is carried: withdrawn.
    let mut changed = with_result(14, &settings);
    changed.exploration_roots.push("/srv/example".into());
    assert!(changed.validate().is_err(), "the core refuses it");
    let rev = store.record_host_enrolment_for(&changed, &card).unwrap();
    assert_eq!(result_of(rev), None, "another configuration");
    assert_eq!(
        store
            .host_enrolment_rev("demo-remote", rev)
            .unwrap()
            .unwrap()
            .enrolment
            .exploration_roots
            .len(),
        3
    );
    // Recorded again, then the trusted release changes: withdrawn with
    // the wrapper's trust.
    let rev = store
        .record_host_enrolment_for(&with_result(15, &settings), &card)
        .unwrap();
    assert!(result_of(rev).is_some());
    let b = WrapperInstall {
        version: "1.1.0".into(),
        sha256: "cd".repeat(32),
    };
    store.trust_wrapper_release(&b, t(20)).unwrap();
    let now = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert_eq!(now.rev, rev + 1);
    assert_eq!(now.enrolment.capability.separation, None);
    assert!(result_of(rev).is_some(), "history unchanged");
}

/// Review P298-C1: Batch 1's gate holds at the persistence boundary.
/// While Part 2's routes are not built, the store refuses, recording
/// nothing, a passed separation result and a refused one that carries
/// account or system facts (a write without the host card withdraws any
/// result instead); the gate's own refusal is recorded.
#[test]
fn the_store_records_no_pass_while_the_routes_are_not_built() {
    use ud_core::enrolment::{
        CheckedFacts, CheckedIdentity, ResultBinding, ResultOutcome, Separation, SeparationResult,
        SystemFacts,
    };
    let (_d, store) = open_with_catalog();
    let a = WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    };
    store.trust_wrapper_release(&a, t(0)).unwrap();
    let card = store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .unwrap()
        .clone();
    let settings = ud_core::enrolment::settings_sha256(&card);
    let id = |n: &str, uid| CheckedIdentity {
        name: n.into(),
        uid,
        aliases: Vec::new(),
    };
    let facts = CheckedFacts {
        control: id("update-desk", 990),
        pi: id("update-desk-pi", 991),
        enrolled: vec![ud_core::enrolment::EnrolledFacts {
            name: "alice".into(),
            uid: 1001,
            aliases: Vec::new(),
            admission: ud_core::admission::Admission::NoListedTrigger,
        }],
    };
    let system: SystemFacts = serde_json::from_value(serde_json::json!({
        "transition_sha256": "cd".repeat(32),
        "polkit": {"state": "not_installed"},
    }))
    .unwrap();
    let with = |secs: i64, outcome, reasons: Vec<String>, f: Option<CheckedFacts>, sys| {
        let mut e = remote(secs);
        e.capability.wrapper_trusted = true;
        e.capability.separation = Some(Separation {
            pi_account: "update-desk-pi".into(),
            login_key_id: "key-update-desk".into(),
            user_manager: true,
        });
        let r = SeparationResult {
            outcome,
            reasons,
            profile: Some(ud_core::enrolment::ProfileRef {
                name: "debian13-stock".into(),
                version: 1,
                family: "cloud".into(),
            }),
            checked_at: Some(t(secs)),
            binding: ResultBinding {
                settings_sha256: settings.clone(),
                configuration_sha256: e.configuration_sha256(),
                wrapper_sha256: a.sha256.clone(),
            },
            facts: f,
            system: sys,
        };
        e.capability.separation_result = Some(r);
        e.validate().unwrap();
        e
    };
    let gated = vec![ud_core::separation::ROUTES_NOT_BUILT.to_owned()];
    for (what, e) in [
        (
            "passed",
            with(
                10,
                ResultOutcome::Passed,
                Vec::new(),
                Some(facts.clone()),
                Some(system.clone()),
            ),
        ),
        (
            "refused with account evidence",
            with(
                10,
                ResultOutcome::Refused,
                gated.clone(),
                Some(facts.clone()),
                None,
            ),
        ),
    ] {
        let err = store.record_host_enrolment_for(&e, &card).unwrap_err();
        assert!(
            err.to_string()
                .contains(ud_core::separation::ROUTES_NOT_BUILT),
            "{what}: {err}"
        );
        assert!(
            store.host_enrolment("demo-remote").unwrap().is_none(),
            "{what}"
        );
    }
    // The gate's own refusal, without facts, is recorded.
    let rev = store
        .record_host_enrolment_for(&with(11, ResultOutcome::Refused, gated, None, None), &card)
        .unwrap();
    let held = store
        .host_enrolment_rev("demo-remote", rev)
        .unwrap()
        .unwrap()
        .enrolment
        .capability
        .separation_result
        .unwrap();
    assert_eq!(held.outcome, ResultOutcome::Refused);
    assert_eq!(held.facts, None);
}

// --- DESIGN 2.1 item 13: enrolments withdrawn by a destination change ------

/// Saves the catalog with `demo-remote` at `to` instead of `from`.
fn move_remote(store: &Store, from: &str, to: &str) {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    assert!(src.hosts.contains(from));
    src.hosts = src.hosts.replace(from, to);
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    store
        .save_catalog(&cat, ud_store::Actor::Owner, rev)
        .unwrap();
}

fn host_card(store: &Store, id: &str) -> ud_core::hosts::HostSpec {
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    cat.host(id).cloned().unwrap()
}

fn current_rev(store: &Store, id: &str) -> Option<i64> {
    store
        .current_enrolment(&host_card(store, id))
        .unwrap()
        .map(|e| e.rev)
}

/// Rewinds the database to schema `version`, dropping the withdrawals when
/// it is before 0057 (a build that recorded none), and opens it again
/// through the normal migrations.
fn reopened_from(dir: tempfile::TempDir, store: Store, version: i64) -> (tempfile::TempDir, Store) {
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    if version < 57 {
        raw.execute_batch("DROP TABLE host_enrolment_withdrawals;")
            .unwrap();
    }
    raw.execute_batch(&format!("PRAGMA user_version = {version};"))
        .unwrap();
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

/// Migration 0060: a store whose host was enrolled
/// at one destination, moved and moved back before 0057 recorded any
/// withdrawal, comes out with that enrolment withdrawn, every revision
/// still readable by number. A host whose card never changed keeps its
/// enrolment; so does one enrolled again after a withdrawal 0057 recorded.
#[test]
fn migration_0060_withdraws_an_enrolment_its_catalog_history_does_not_prove_current() {
    let (dir, store) = open_with_catalog();
    store.record_host_enrolment(&remote(0)).unwrap();
    store.record_host_enrolment(&local(0)).unwrap();
    move_remote(&store, "demo-remote.example", "demo-moved.example");
    move_remote(&store, "demo-moved.example", "demo-remote.example");
    assert_eq!(current_rev(&store, "demo-remote"), None);
    let (dir, store) = reopened_from(dir, store, 56);
    assert_eq!(current_rev(&store, "demo-remote"), None, "back and forth");
    assert_eq!(store.host_enrolment("demo-remote").unwrap(), None);
    let historical = store.host_enrolment_rev("demo-remote", 1).unwrap().unwrap();
    assert_eq!(historical.enrolment.host_id, "demo-remote");
    assert_eq!(current_rev(&store, "demo-local"), Some(1), "never changed");

    let fresh = store.record_host_enrolment(&remote(10)).unwrap();
    assert_eq!(fresh, 2);
    let (_dir, store) = reopened_from(dir, store, 59);
    assert_eq!(
        current_rev(&store, "demo-remote"),
        Some(2),
        "enrolled again after the recorded withdrawal"
    );
    assert_eq!(current_rev(&store, "demo-local"), Some(1));
}

/// Migration 0060: a catalog revision whose hosts document this build
/// cannot read proves nothing, even between two revisions that name the
/// host's transport as it is now. The same history with that revision
/// readable keeps the enrolment, and the current catalog stays readable.
#[test]
fn migration_0060_withdraws_a_host_whose_history_holds_an_unreadable_hosts_document() {
    for (readable, kept) in [(true, Some(1)), (false, None)] {
        let (dir, store) = open_with_catalog();
        store.record_host_enrolment(&remote(0)).unwrap();
        store.record_host_enrolment(&local(0)).unwrap();
        move_remote(&store, "demo-remote.example", "demo-moved.example");
        move_remote(&store, "demo-moved.example", "demo-remote.example");
        drop(store);
        let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
        let first: String = raw
            .query_row("SELECT sources FROM catalog_revs WHERE rev = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut middle: serde_json::Value = serde_json::from_str(&first).unwrap();
        if !readable {
            middle["hosts"] = serde_json::Value::String("[[host]]\nid = ".into());
        }
        let triggers: Vec<(String, String)> = raw
            .prepare(
                "SELECT name, sql FROM sqlite_master WHERE type = 'trigger'
                 AND tbl_name = 'catalog_revs'",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (name, _) in &triggers {
            raw.execute_batch(&format!("DROP TRIGGER {name};")).unwrap();
        }
        raw.execute(
            "UPDATE catalog_revs SET sources = ?1 WHERE rev = 2",
            [middle.to_string()],
        )
        .unwrap();
        for (_, sql) in &triggers {
            raw.execute_batch(sql).unwrap();
        }
        drop(raw);
        let store = Store::open(dir.path()).unwrap();
        let (_dir, store) = reopened_from(dir, store, 56);
        assert_eq!(
            current_rev(&store, "demo-remote"),
            kept,
            "readable {readable}"
        );
        assert_eq!(
            current_rev(&store, "demo-local"),
            kept,
            "readable {readable}"
        );
        assert!(
            store
                .host_enrolment_rev("demo-remote", 1)
                .unwrap()
                .is_some()
        );
    }
}

/// A schema-56 store whose host's card changed before it was enrolled has
/// no proof either (the cost of the rule): the host is enrolled again.
#[test]
fn migration_0060_withdraws_a_host_whose_card_changed_before_its_enrolment() {
    let (dir, store) = open_with_catalog();
    move_remote(&store, "demo-remote.example", "demo-moved.example");
    move_remote(&store, "demo-moved.example", "demo-remote.example");
    store.record_host_enrolment(&remote(0)).unwrap();
    assert_eq!(current_rev(&store, "demo-remote"), Some(1));
    let (_dir, store) = reopened_from(dir, store, 56);
    assert_eq!(current_rev(&store, "demo-remote"), None);
}

/// DESIGN 2.1 item 13: replacing the trusted wrapper release writes no new
/// revision for a host whose enrolment a destination change withdrew, so
/// moving back and a new release together bring no enrolment back.
#[test]
fn a_new_wrapper_release_does_not_revive_a_withdrawn_enrolment() {
    let (_d, store) = open_with_catalog();
    store.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
    store
        .record_host_enrolment(&click_remote_enrolment(0))
        .unwrap();
    move_remote(&store, "demo-remote.example", "demo-moved.example");
    move_remote(&store, "demo-moved.example", "demo-remote.example");
    let other = WrapperInstall {
        version: "1.0.1".into(),
        sha256: "cd".repeat(32),
    };
    match store.trust_wrapper_release(&other, t(5)).unwrap() {
        ud_store::TrustChange::Replaced { withdrawn, .. } => {
            assert!(withdrawn.is_empty(), "{withdrawn:?}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(current_rev(&store, "demo-remote"), None);
    assert_eq!(store.host_enrolment_rev("demo-remote", 2).unwrap(), None);
}

/// Migration 0060: a revision written after the host's latest withdrawal
/// proves a fresh enrolment only when it was first observed after that
/// withdrawn revision's last observation. A copy of the withdrawn revision,
/// as a replaced wrapper release wrote one before 0060's build, keeps that
/// observation, and the host is enrolled again.
#[test]
fn migration_0060_withdraws_a_copy_written_after_a_withdrawal() {
    let (dir, store) = open_with_catalog();
    store.record_host_enrolment(&remote(0)).unwrap();
    move_remote(&store, "demo-remote.example", "demo-moved.example");
    move_remote(&store, "demo-moved.example", "demo-remote.example");
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("desk.db")).unwrap();
    raw.execute_batch(
        "INSERT INTO host_enrolments(host_id, rev, content_json, content_sha256, clock_offset_ms,
             first_observed_at, last_observed_at, settings_sha256)
         SELECT host_id, 2, content_json, content_sha256, clock_offset_ms, last_observed_at,
                last_observed_at, settings_sha256
         FROM host_enrolments WHERE host_id = 'demo-remote' AND rev = 1;",
    )
    .unwrap();
    drop(raw);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(
        current_rev(&store, "demo-remote"),
        Some(2),
        "the copy before 0060"
    );
    let (_dir, store) = reopened_from(dir, store, 59);
    assert_eq!(current_rev(&store, "demo-remote"), None);
    assert!(
        store
            .host_enrolment_rev("demo-remote", 2)
            .unwrap()
            .is_some()
    );
}

/// `demo-remote` enrolled under its card with a wrapper the desk trusts,
/// Pi's account and a separation result bound to that configuration, and
/// its machine recorded: the facts another machine at the same address
/// must not inherit.
fn enrolled_with_a_bound_result() -> (tempfile::TempDir, Store) {
    use ud_core::enrolment::{ResultBinding, ResultOutcome, Separation, SeparationResult};
    let (d, store) = open_with_catalog();
    let a = WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    };
    store.trust_wrapper_release(&a, t(0)).unwrap();
    let card = store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-remote")
        .unwrap()
        .clone();
    let mut e = remote(10);
    e.capability.wrapper_trusted = true;
    e.capability.separation = Some(Separation {
        pi_account: "update-desk-pi".into(),
        login_key_id: "key-update-desk".into(),
        user_manager: true,
    });
    e.capability.separation_result = Some(SeparationResult {
        outcome: ResultOutcome::Refused,
        reasons: vec![ud_core::separation::ROUTES_NOT_BUILT.into()],
        profile: None,
        checked_at: Some(t(10)),
        binding: ResultBinding {
            settings_sha256: ud_core::enrolment::settings_sha256(&card),
            configuration_sha256: e.configuration_sha256(),
            wrapper_sha256: a.sha256.clone(),
        },
        facts: None,
        system: None,
    });
    e.validate().unwrap();
    assert_eq!(store.record_host_enrolment_for(&e, &card).unwrap(), 1);
    store
        .set_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: FP.into(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(10),
            },
        )
        .unwrap();
    store
        .record_probed_machine("demo-remote", Some(FP), Some(&"aa".repeat(32)), t(10))
        .unwrap();
    let kept = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(kept.enrolment.capability.separation_result.is_some());
    assert!(!kept.enrolment.exploration_roots.is_empty());
    (d, store)
}

/// What the host's latest revision may say after another machine was met
/// at its destination: it reads back, names `key`, and carries no fact
/// the old machine's probe established — no roots, homes, wrapper, Pi's
/// account or separation result. The old revision stays as history.
fn holds_nothing_of_the_old_machine(store: &Store, key: &str) {
    let e = store.host_enrolment("demo-remote").unwrap().unwrap();
    assert!(e.rev > 1, "a new revision: {e:?}");
    let x = &e.enrolment;
    assert_eq!(x.host_key.as_deref(), Some(key));
    assert!(x.exploration_roots.is_empty(), "{x:?}");
    assert_eq!(x.account_homes, None, "{x:?}");
    assert_eq!(x.capability.wrapper, None, "{x:?}");
    assert!(!x.capability.wrapper_trusted, "{x:?}");
    assert!(!x.capability.dpkg_repack, "{x:?}");
    assert_eq!(x.capability.separation, None, "{x:?}");
    assert_eq!(x.capability.separation_result, None, "{x:?}");
    assert!(x.accounts.iter().all(|a| !a.user_manager), "{x:?}");
    assert!(
        store
            .host_enrolment_rev("demo-remote", 1)
            .unwrap()
            .unwrap()
            .enrolment
            .capability
            .separation_result
            .is_some()
    );
}

/// Review P418 item 1: another machine met at a host's destination, by
/// its key or its machine id, leaves none of the old machine's facts in
/// effect, within the same write that records the new identity: a stop
/// after it, or a desk without `--pi-updates` that records no probe,
/// leaves no old roots or capability behind.
#[test]
fn another_machine_met_at_a_hosts_address_inherits_none_of_its_facts() {
    let other = format!("SHA256:{}", "B".repeat(43));
    let (_d, store) = enrolled_with_a_bound_result();
    assert!(
        store
            .record_host_machine("demo-remote", Some(&other), None, t(20))
            .unwrap()
    );
    holds_nothing_of_the_old_machine(&store, &other);

    let (_d, store) = enrolled_with_a_bound_result();
    assert!(
        store
            .record_probed_machine("demo-remote", Some(FP), Some(&"bb".repeat(32)), t(20))
            .unwrap()
    );
    holds_nothing_of_the_old_machine(&store, FP);
}

/// Review P416 (P421 item 4c, coordinator's ruling): the read helper
/// staged on a host is a fact of the machine it was staged on, so another
/// machine met at the host's destination, by its key, its machine id, a
/// key another host's enrolment shares or a key trusted anew, shows none,
/// in the write that records it. Another host keeps its own.
#[test]
fn another_machine_met_at_a_hosts_address_shows_no_staged_read_helper() {
    let other = format!("SHA256:{}", "B".repeat(43));
    let helper = |host: &str| ud_store::ReadHelper {
        host: host.into(),
        platform: "linux-x86_64".into(),
        sha256: "a".repeat(64),
        path: "/var/cache/update-desk/helper/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
        staged_at: t(11),
    };
    let new_key = ud_store::HostKey {
        fingerprint: other.clone(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(20),
    };
    let mut shown = Vec::new();
    for way in ["key", "machine id", "shared key", "trusted key"] {
        let (_d, store) = enrolled_with_a_bound_result();
        store.set_read_helper(&helper("demo-local")).unwrap();
        store.set_read_helper(&helper("demo-remote")).unwrap();
        match way {
            "key" => {
                store
                    .record_host_machine("demo-remote", Some(&other), None, t(20))
                    .unwrap();
            }
            "machine id" => {
                store
                    .record_probed_machine("demo-remote", Some(FP), Some(&"bb".repeat(32)), t(20))
                    .unwrap();
            }
            "shared key" => store
                .share_host_key("demo-remote", &new_key, t(20))
                .unwrap(),
            _ => store.set_host_key("demo-remote", &new_key).unwrap(),
        }
        if store.read_helper("demo-remote").unwrap().is_some() {
            shown.push(way);
        }
        assert!(store.read_helper("demo-local").unwrap().is_some(), "{way}");
    }
    assert!(
        shown.is_empty(),
        "the old machine's helper is shown: {shown:?}"
    );
}

/// Review P421 item 4c: another machine met at a host's address, however
/// the desk learns it, leaves none of the helpers staged in the old
/// machine's accounts, in the same write; another host's stay.
#[test]
fn another_machine_met_at_a_hosts_address_keeps_no_account_read_helper() {
    let other = format!("SHA256:{}", "B".repeat(43));
    let new_key = ud_store::HostKey {
        fingerprint: other.clone(),
        key_type: "ssh-ed25519".into(),
        enrolled_at: t(20),
    };
    let mut kept = Vec::new();
    for way in ["key", "machine id", "shared key", "trusted key"] {
        let (d, store) = enrolled_with_a_bound_result();
        let raw = rusqlite::Connection::open(d.path().join("desk.db")).unwrap();
        for host in ["demo-local", "demo-remote"] {
            raw.execute(
                "INSERT INTO account_read_helpers(host_id, account, platform, sha256, path,
                     hash_program, staged_at, machine_sha256, login_key_id)
                 VALUES (?1, 'alice', 'linux-x86_64', ?2, '/home/alice/.cache/ud-read-helper',
                     'sha256sum', '2026-01-01T00:00:11Z', ?3, 'key-alice')",
                rusqlite::params![host, "a".repeat(64), "aa".repeat(32)],
            )
            .unwrap();
        }
        match way {
            "key" => {
                store
                    .record_host_machine("demo-remote", Some(&other), None, t(20))
                    .unwrap();
            }
            "machine id" => {
                store
                    .record_probed_machine("demo-remote", Some(FP), Some(&"bb".repeat(32)), t(20))
                    .unwrap();
            }
            "shared key" => store
                .share_host_key("demo-remote", &new_key, t(20))
                .unwrap(),
            _ => store.set_host_key("demo-remote", &new_key).unwrap(),
        }
        let rows = |host: &str| -> i64 {
            raw.query_row(
                "SELECT count(*) FROM account_read_helpers WHERE host_id = ?1",
                [host],
                |r| r.get(0),
            )
            .unwrap()
        };
        if rows("demo-remote") != 0 {
            kept.push(way);
        }
        assert_eq!(rows("demo-local"), 1, "{way}");
    }
    assert!(
        kept.is_empty(),
        "the old machine's account helpers are kept: {kept:?}"
    );
}

/// Review P418 item 1: a host whose destination another host's enrolment
/// gave a new key reads back with none of the old machine's facts; its
/// separation result, bound to the old configuration, is not carried into
/// a revision it no longer matches.
#[test]
fn a_host_sharing_a_replaced_key_reads_back_with_none_of_the_old_facts() {
    let other = format!("SHA256:{}", "B".repeat(43));
    let (_d, store) = enrolled_with_a_bound_result();
    store
        .share_host_key(
            "demo-remote",
            &ud_store::HostKey {
                fingerprint: other.clone(),
                key_type: "ssh-ed25519".into(),
                enrolled_at: t(20),
            },
            t(20),
        )
        .unwrap();
    holds_nothing_of_the_old_machine(&store, &other);
}
