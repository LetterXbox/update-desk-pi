//! PLAN Task 24b: the host capability record's validation and revision
//! content (DESIGN 14.1 item 3, 14.4), and the click snapshot's rows
//! (14.1 item 5).

use chrono::{DateTime, Utc};
use ud_core::click::{ClickItem, ClickSnapshot, ObservedVersion};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::hosts::HostSpec;

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn account(name: &str, dedicated: bool) -> EnrolledAccount {
    EnrolledAccount {
        name: name.into(),
        dedicated,
        login_key_id: format!("key-{name}"),
        user_manager: true,
    }
}

fn enrolment() -> HostEnrolment {
    HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "192.0.2.10".into(),
            port: 22,
        },
        host_key: Some(FP.into()),
        accounts: vec![account("alice", false), account("update-desk", true)],
        exploration_roots: vec!["/etc/example".into(), "/opt/example".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1.0.0".into(),
                sha256: "ab".repeat(32),
            }),
            wrapper_trusted: true,
            dpkg_repack: true,
            clock_offset_ms: 120,
            observed_at: at("2026-11-01T10:00:00Z"),
            separation: None,
            separation_result: None,
        },
    }
}

#[test]
fn enrolment_validates() {
    enrolment().validate().unwrap();
    let local = HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        ..enrolment()
    };
    local.validate().unwrap();
}

#[test]
fn enrolment_refusals() {
    let bad = |f: &dyn Fn(&mut HostEnrolment), needle: &str| {
        let mut e = enrolment();
        f(&mut e);
        let msg = e.validate().unwrap_err().0;
        assert!(msg.contains(needle), "{needle:?} not in {msg:?}");
    };
    bad(&|e| e.host_id = "Demo".into(), "invalid host id");
    bad(
        &|e| {
            e.destination = Destination::Ssh {
                address: "[192.0.2.10".into(),
                port: 22,
            }
        },
        "not a canonical host name",
    );
    bad(
        &|e| {
            e.destination = Destination::Ssh {
                address: "Host.Example.Lan".into(),
                port: 22,
            }
        },
        "not a canonical host name",
    );
    bad(
        &|e| {
            e.destination = Destination::Ssh {
                address: "host.example.lan".into(),
                port: 0,
            }
        },
        "port",
    );
    bad(&|e| e.host_key = None, "needs its host key");
    bad(
        &|e| e.host_key = Some("MD5:aa".into()),
        "needs its host key",
    );
    bad(
        &|e| e.destination = Destination::Local,
        "a local host has no host key",
    );
    bad(&|e| e.accounts.clear(), "1-16 accounts");
    bad(
        &|e| e.accounts.push(account("alice", false)),
        "enrolled twice",
    );
    bad(&|e| e.accounts[0].name = "Alice".into(), "invalid user");
    bad(
        &|e| e.accounts[0].dedicated = true,
        "exactly one dedicated account",
    );
    bad(
        &|e| e.accounts[1].dedicated = false,
        "exactly one dedicated account",
    );
    bad(
        &|e| e.accounts[0].name = "update-desk-pi".into(),
        "update-desk-pi is Pi's account, which is never enrolled as a per-user account",
    );
    bad(
        &|e| e.accounts.push(account("update-desk-pi", false)),
        "update-desk-pi is Pi's account",
    );
    bad(
        &|e| e.accounts[0].name = "root".into(),
        "root is never enrolled as a per-user account",
    );
    bad(
        &|e| e.accounts[0].login_key_id = "key with space".into(),
        "invalid login key id",
    );
    bad(
        &|e| e.capability.systemd = false,
        "user manager on a host without systemd",
    );
    bad(
        &|e| e.exploration_roots.push("relative".into()),
        "not an absolute normalised path",
    );
    bad(
        &|e| e.exploration_roots.push("/etc/example".into()),
        "listed twice",
    );
    bad(
        &|e| e.capability.wrapper.as_mut().unwrap().sha256 = "AB".repeat(32),
        "64 lower-case hex",
    );
    bad(
        &|e| e.capability.wrapper.as_mut().unwrap().version = "1.0 beta".into(),
        "wrapper version",
    );
    bad(
        &|e| e.capability.wrapper = None,
        "trusts a wrapper only when it observed one",
    );
}

#[test]
fn revision_content_ignores_order_clock_and_time() {
    let a = enrolment();
    let mut b = enrolment();
    b.accounts.reverse();
    b.exploration_roots.reverse();
    b.capability.clock_offset_ms = -4000;
    b.capability.observed_at = at("2026-11-02T10:00:00Z");
    assert_eq!(a.revision_content(), b.revision_content());
    assert_eq!(a.content_sha256(), b.content_sha256());
    // Each covered field changes it.
    let changes: [&dyn Fn(&mut HostEnrolment); 9] = [
        &|e| {
            e.destination = Destination::Ssh {
                address: "192.0.2.11".into(),
                port: 22,
            }
        },
        &|e| {
            e.destination = Destination::Ssh {
                address: "192.0.2.10".into(),
                port: 2222,
            }
        },
        &|e| e.host_key = Some(format!("SHA256:{}", "B".repeat(43))),
        &|e| e.accounts.push(account("bob", false)),
        &|e| e.accounts[0].user_manager = false,
        &|e| {
            e.exploration_roots.pop();
        },
        &|e| (e.capability.wrapper, e.capability.wrapper_trusted) = (None, false),
        &|e| e.capability.wrapper_trusted = false,
        &|e| e.capability.dpkg_repack = false,
    ];
    for f in changes {
        let mut c = enrolment();
        f(&mut c);
        assert_ne!(c.content_sha256(), a.content_sha256(), "{c:?}");
    }
    // Content reads back, with the observation supplied separately.
    let back = HostEnrolment::from_revision_content(
        &a.revision_content(),
        a.capability.clock_offset_ms,
        a.capability.observed_at,
    )
    .unwrap();
    assert_eq!(back, a);
}

#[test]
fn destination_of_host_card() {
    let h = HostSpec::ssh(
        "demo-remote",
        "Demo",
        "update-desk",
        "[2001:db8::1]",
        Some(2222),
        None,
    )
    .unwrap();
    let d = Destination::of(&h);
    assert_eq!(
        d,
        Destination::Ssh {
            address: "2001:db8::1".into(),
            port: 2222
        }
    );
    d.validate().unwrap();
    assert_eq!(
        Destination::of(&HostSpec::local("demo-local", "Local").unwrap()),
        Destination::Local
    );
}

fn item(id: &str, key_digit: char) -> ClickItem {
    ClickItem {
        item_id: id.into(),
        item_key: format!("item1-sha256:{}", key_digit.to_string().repeat(64)),
        host_id: "demo-remote".into(),
        enrolment_rev: 1,
        destination: Destination::Ssh {
            address: "192.0.2.10".into(),
            port: 22,
        },
        host_key: Some(FP.into()),
        account: "update-desk".into(),
        login_key_id: "key-update-desk".into(),
        record_id: "example-cli".into(),
        catalog_rev: 3,
        card_sha256: "cd".repeat(32),
        installed: ObservedVersion {
            observation: 10,
            version: "3.4.0".into(),
        },
        upstream: ObservedVersion {
            observation: 11,
            version: "3.5.0".into(),
        },
        target_version: "3.5.0".into(),
        wrapper: None,
        user_files_on_network: false,
        apt_origins: Vec::new(),
        npm_origin: None,
        command_approval: None,
        system: None,
    }
}

fn snapshot() -> ClickSnapshot {
    ClickSnapshot {
        batch_id: "pb-1".into(),
        click_id: "click-1".into(),
        created_at: at("2026-11-01T10:00:00Z"),
        items: vec![item("i1", 'a'), item("i2", 'b')],
    }
}

#[test]
fn click_snapshot_validates() {
    snapshot().validate().unwrap();
    let bad = |f: &dyn Fn(&mut ClickSnapshot), needle: &str| {
        let mut s = snapshot();
        f(&mut s);
        let msg = s.validate().unwrap_err().0;
        assert!(msg.contains(needle), "{needle:?} not in {msg:?}");
    };
    bad(&|s| s.items.clear(), "1-256 items");
    bad(&|s| s.click_id = "a b".into(), "invalid batch or click id");
    bad(&|s| s.items[1].item_id = "i1".into(), "appears twice");
    bad(
        &|s| s.items[1].item_key = s.items[0].item_key.clone(),
        "same item as another",
    );
    bad(&|s| s.items[0].item_key = "x".into(), "invalid item key");
    bad(&|s| s.items[0].enrolment_rev = 0, "revisions start at 1");
    bad(&|s| s.items[0].host_key = None, "needs a host key");
    bad(&|s| s.items[0].account = "Root".into(), "invalid user");
    bad(&|s| s.items[0].card_sha256 = "x".into(), "card_sha256");
    bad(
        &|s| s.items[0].installed.version = "3.4.0 beta".into(),
        "invalid installed observation",
    );
    bad(&|s| s.items[0].upstream.observation = 0, "invalid upstream");
    bad(&|s| s.items[0].target_version = String::new(), "target");
}

/// PLAN Task 27: every account's home, normalised as the account database
/// states it; one that cannot be compared leaves the homes unknown.
#[test]
fn account_homes_normalised_or_unknown() {
    use ud_core::enrolment::{Home, account_homes, normalise_home};
    assert_eq!(
        normalise_home("/home/demo/"),
        Home::Path("/home/demo".into())
    );
    assert_eq!(
        normalise_home("//srv//./other-user"),
        Home::Path("/srv/other-user".into())
    );
    assert_eq!(
        normalise_home("/srv/tmp/../gone"),
        Home::Path("/srv/gone".into())
    );
    assert_eq!(normalise_home("/../../srv/x"), Home::Path("/srv/x".into()));
    for nothing in ["", "relative/home", "/", "//", "/srv/.."] {
        assert_eq!(normalise_home(nothing), Home::Nothing, "{nothing:?}");
    }
    assert_eq!(normalise_home("/srv/a\u{7}b"), Home::Unusable);
    assert_eq!(
        normalise_home(&format!("/{}", "x".repeat(5000))),
        Home::Unusable
    );
    assert_eq!(
        account_homes(["/var/www", "/home/demo/", "/home/demo", "", "/"]),
        Some(vec!["/home/demo".to_owned(), "/var/www".to_owned()])
    );
    assert_eq!(account_homes(["/home/demo", "/srv/\nx"]), None);
    let many: Vec<String> = (0..=ud_core::enrolment::MAX_HOMES)
        .map(|i| format!("/home/u{i}"))
        .collect();
    assert_eq!(account_homes(many.iter().map(String::as_str)), None);
    // In the record: validated, sorted in the revision content, and
    // revision content.
    let mut e = enrolment();
    e.account_homes = Some(vec!["/srv/b".into(), "/home/a".into()]);
    e.validate().unwrap();
    let mut sorted = e.clone();
    sorted.account_homes = Some(vec!["/home/a".into(), "/srv/b".into()]);
    assert_eq!(e.revision_content(), sorted.revision_content());
    let mut other = e.clone();
    other.account_homes = Some(vec!["/home/a".into()]);
    assert_ne!(e.content_sha256(), other.content_sha256());
    other.account_homes = None;
    assert_ne!(e.content_sha256(), other.content_sha256());
    for bad in ["relative", "/srv/../x", "/srv/", "/"] {
        let mut b = enrolment();
        b.account_homes = Some(vec![bad.into()]);
        assert!(b.validate().is_err(), "{bad}");
    }
    let mut dup = enrolment();
    dup.account_homes = Some(vec!["/home/a".into(), "/home/a".into()]);
    assert!(dup.validate().is_err());
    // Stored and read back.
    let back = HostEnrolment::from_revision_content(
        &e.revision_content(),
        e.capability.clock_offset_ms,
        e.capability.observed_at,
    )
    .unwrap();
    assert_eq!(back.account_homes, sorted.account_homes);
    // Content recorded before the field existed reads as unknown.
    let old = e
        .revision_content()
        .replace(r#""account_homes":["/home/a","/srv/b"],"#, "");
    assert!(!old.contains("account_homes"), "{old}");
    let back = HostEnrolment::from_revision_content(&old, 0, e.capability.observed_at).unwrap();
    assert_eq!(back.account_homes, None);
}

/// Review P194-C1: only an observed wrapper that is trusted is
/// actionable. Trust is revision content, but a record without it has the
/// content it had before the field existed, and content recorded before it
/// reads as untrusted.
#[test]
fn only_a_trusted_wrapper_is_actionable() {
    let e = enrolment();
    assert_eq!(
        e.capability.actionable_wrapper(),
        e.capability.wrapper.as_ref()
    );
    assert!(e.revision_content().contains(r#""wrapper_trusted":true"#));
    let mut u = enrolment();
    u.capability.wrapper_trusted = false;
    u.validate().unwrap();
    assert_eq!(u.capability.actionable_wrapper(), None);
    assert_eq!(u.capability.wrapper, e.capability.wrapper, "still observed");
    assert!(!u.revision_content().contains("wrapper_trusted"));
    // Content recorded before the field: the same text, read as untrusted.
    let old = e
        .revision_content()
        .replace(r#","wrapper_trusted":true"#, "");
    assert_eq!(old, u.revision_content());
    let back = HostEnrolment::from_revision_content(&old, 0, e.capability.observed_at).unwrap();
    assert!(!back.capability.wrapper_trusted);
    assert_eq!(back.capability.actionable_wrapper(), None);
}

/// PLAN Task 28b Part 1: a separated record names the dedicated account's
/// Pi account, not an enrolled one, on an SSH host with the trusted
/// wrapper; it is revision content, and a record without it reads and
/// hashes as before.
#[test]
fn a_separated_record_holds_pis_account() {
    use ud_core::enrolment::Separation;
    let sep = Separation {
        pi_account: "update-desk-pi".into(),
        login_key_id: "key-update-desk".into(),
        user_manager: true,
    };
    let mut e = enrolment();
    e.capability.separation = Some(sep.clone());
    e.validate().unwrap();
    let content = e.revision_content();
    assert!(content.contains(r#""separation":{"#), "{content}");
    let back = HostEnrolment::from_revision_content(&content, 0, e.capability.observed_at).unwrap();
    assert_eq!(back.capability.separation, Some(sep.clone()));
    assert_ne!(e.content_sha256(), enrolment().content_sha256());
    assert!(!enrolment().revision_content().contains("separation"));
    type Change = dyn Fn(&mut HostEnrolment);
    let bad: [(&str, &Change); 6] = [
        ("another name", &|e| {
            e.capability.separation.as_mut().unwrap().pi_account = "other-pi".into()
        }),
        ("an enrolled account", &|e| {
            e.accounts.push(account("update-desk-pi", false))
        }),
        ("a bad key id", &|e| {
            e.capability.separation.as_mut().unwrap().login_key_id = "a b".into()
        }),
        ("a user manager without systemd", &|e| {
            e.capability.systemd = false;
            for a in &mut e.accounts {
                a.user_manager = false;
            }
        }),
        ("an untrusted wrapper", &|e| {
            e.capability.wrapper_trusted = false
        }),
        ("a local host", &|e| {
            e.destination = Destination::Local;
            e.host_key = None;
        }),
    ];
    for (what, f) in bad {
        let mut x = e.clone();
        f(&mut x);
        assert!(x.validate().is_err(), "{what}");
    }
}

/// PLAN Task 27: the settings hash covers each per-user login, and a host
/// without one hashes as it did before they existed.
#[test]
fn settings_hash_covers_per_user_logins() {
    use ud_core::enrolment::settings_sha256;
    let plain = HostSpec::ssh(
        "demo-remote",
        "Demo",
        "update-desk",
        "192.0.2.10",
        None,
        Some("/srv/keys/desk"),
    )
    .unwrap();
    // The Task 25 form, computed independently.
    let legacy = serde_json::json!([
        "settings1",
        "demo-remote",
        "ssh",
        "update-desk",
        "192.0.2.10",
        22,
        "/srv/keys/desk"
    ]);
    let want: String = <sha2::Sha256 as sha2::Digest>::digest(legacy.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(settings_sha256(&plain), want);
    let with = plain
        .clone()
        .with_accounts(&[("demo", Some("/srv/keys/demo"))])
        .unwrap();
    let other_key = plain
        .clone()
        .with_accounts(&[("demo", Some("/srv/keys/demo2"))])
        .unwrap();
    let no_key = plain.clone().with_accounts(&[("demo", None)]).unwrap();
    let hashes = [
        settings_sha256(&plain),
        settings_sha256(&with),
        settings_sha256(&other_key),
        settings_sha256(&no_key),
    ];
    for (i, a) in hashes.iter().enumerate() {
        for b in &hashes[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // Order does not matter: logins are kept sorted.
    let ab = plain
        .clone()
        .with_accounts(&[("alice", None), ("demo", None)])
        .unwrap();
    let ba = plain
        .clone()
        .with_accounts(&[("demo", None), ("alice", None)])
        .unwrap();
    assert_eq!(settings_sha256(&ab), settings_sha256(&ba));
}

/// PLAN Task 27: per-user logins are validated like the transport login,
/// SSH only, never the transport account or twice; each logs in to the
/// same destination as itself.
#[test]
fn per_user_logins_validated() {
    let h = HostSpec::ssh(
        "demo-remote",
        "Demo",
        "update-desk",
        "192.0.2.10",
        Some(2222),
        None,
    )
    .unwrap();
    for bad in [
        vec![("update-desk", None)],
        vec![("demo", None), ("demo", Some("/srv/k"))],
        vec![("-oProxyCommand=x", None)],
        vec![("demo", Some("relative/key"))],
    ] {
        assert!(h.clone().with_accounts(&bad).is_err(), "{bad:?}");
    }
    let too_many: Vec<String> = (0..=ud_core::hosts::MAX_ACCOUNT_LOGINS)
        .map(|i| format!("u{i}"))
        .collect();
    let refs: Vec<(&str, Option<&str>)> = too_many.iter().map(|u| (u.as_str(), None)).collect();
    assert!(h.clone().with_accounts(&refs).is_err());
    let local = HostSpec::local("demo-local", "Demo").unwrap();
    assert!(local.clone().with_accounts(&[("demo", None)]).is_err());
    assert!(local.login_as("demo").is_none());
    let h = h
        .with_accounts(&[("demo", Some("/srv/keys/demo"))])
        .unwrap();
    let l = h.login_as("demo").unwrap();
    assert_eq!(l.destination_display(), "demo@192.0.2.10:2222");
    assert!(l.accounts.is_empty());
    assert!(h.login_as("update-desk").is_none());
    assert!(h.login_as("other").is_none());
}
