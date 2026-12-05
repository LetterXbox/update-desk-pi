//! web: hosts' root wrapper request keys (DESIGN 14.4 §2; PLAN Task 27
//! Part B): made lazily behind `--pi-updates`, kept in the secret store,
//! redacted before they are stored and again after a restart, and never in
//! the desk's database.

mod common;

use std::sync::Arc;

use common::{Options, restart, start};
use ud_root_proto::{KeyBytes, RequestMac};
use ud_secrets::SecretStore;
use ud_secrets::memory::MemoryStore;
use ud_web::RequestKeyError;

/// The plaintext of `key`, through its audited environment injection.
fn plain_of(key: &ud_secrets::ApiKey) -> String {
    let mut c = std::process::Command::new("true");
    key.inject_env(&mut c, &ud_secrets::EnvVarName::new("K").unwrap());
    c.get_envs()
        .find_map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .unwrap()
}

fn files_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[tokio::test]
async fn request_key_made_lazily_redacted_and_kept_out_of_the_database() {
    let mem = Arc::new(MemoryStore::new());
    let opts = || Options {
        pi_updates: true,
        secret_store: Some(mem.clone() as Arc<dyn SecretStore>),
        ..Options::default()
    };
    let app = start(opts()).await;
    let st = &app.state;
    assert_eq!(
        st.with_request_key("demo-local", |_| ()),
        Err(RequestKeyError::Missing)
    );
    assert_eq!(
        st.ensure_request_key_shown("../x", ""),
        Err(RequestKeyError::InvalidHost)
    );
    assert_eq!(
        st.ensure_request_key_shown(
            "demo-local",
            &app.store.destination_token("demo-local").unwrap().unwrap()
        ),
        Ok(true)
    );
    assert_eq!(
        st.ensure_request_key_shown(
            "demo-local",
            &app.store.destination_token("demo-local").unwrap().unwrap()
        ),
        Ok(false),
        "made once"
    );
    let slot = app.store.host_request_key("demo-local").unwrap().unwrap();
    let plain = plain_of(&mem.get(&slot.slot).unwrap());
    assert!(
        st.redactor().contains_secret(&format!("key {plain} here")),
        "redacted from the moment it was made"
    );
    let want = KeyBytes(ud_root_proto::message::parse_hex32(plain.as_bytes()).unwrap())
        .request_mac(&[b"message"]);
    assert_eq!(
        st.with_request_key("demo-local", |k| k.request_mac(&[b"message"])),
        Ok(want)
    );
    // One host's key is not another's.
    assert_eq!(
        st.ensure_request_key_shown(
            "demo-remote",
            &app.store.destination_token("demo-remote").unwrap().unwrap()
        ),
        Ok(true)
    );
    assert_ne!(
        st.with_request_key("demo-remote", |k| k.request_mac(&[b"message"])),
        Ok(want)
    );
    // Only the slot is in the database, never the key.
    let mut files = Vec::new();
    files_under(&app.dir.path().join("state"), &mut files);
    for f in &files {
        let bytes = std::fs::read(f).unwrap();
        assert!(
            !bytes.windows(plain.len()).any(|w| w == plain.as_bytes()),
            "{} holds the key",
            f.display()
        );
    }
    // After a restart the saved keys, this one included, join the
    // redactor again.
    let dir = app.stop().await;
    let app = restart(dir, opts()).await;
    assert!(!app.state.redactor().contains_secret(&plain));
    assert_eq!(app.state.load_saved_keys(), 0);
    assert!(app.state.redactor().contains_secret(&plain));
    let _ = app.stop().await;
}

#[tokio::test]
async fn request_keys_need_the_switch() {
    let app = start(Options::default()).await;
    assert_eq!(
        app.state.ensure_request_key_shown(
            "demo-local",
            &app.store.destination_token("demo-local").unwrap().unwrap()
        ),
        Err(RequestKeyError::Disabled)
    );
    assert_eq!(
        app.state.with_request_key("demo-local", |_| ()),
        Err(RequestKeyError::Disabled)
    );
    assert!(app.store.host_request_keys().unwrap().is_empty());
}

/// Review P196-C1: the desk's signer signs a check's root request only
/// while the scope's enrolment revision is the host's latest and its
/// wrapper the trusted release. After a re-check records another wrapper,
/// or a new release withdraws trust, the same scope gets
/// `stale_host_scope`, for an `act` and for a `status` alike. So does a
/// re-check that keeps the revision but records a clock offset beyond 2
/// minutes (review P198): the gate reads the latest record's offset.
#[tokio::test]
async fn signer_refuses_a_scope_a_newer_record_replaced() {
    use ud_adapters::checker_root::{CheckMessage, CheckSigner};
    use ud_adapters::root::{ActRequest, Context, RequestId, Scope, SignError};
    use ud_core::enrolment::{
        Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
    };
    let app = start(Options {
        pi_updates: true,
        secret_store: Some(Arc::new(MemoryStore::new()) as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    assert_eq!(
        app.state.ensure_request_key_shown(
            "demo-local",
            &app.store.destination_token("demo-local").unwrap().unwrap()
        ),
        Ok(true)
    );
    let release = WrapperInstall {
        version: "1".into(),
        sha256: "ab".repeat(32),
    };
    app.store
        .trust_wrapper_release(&release, common::t0())
        .unwrap();
    let enrolment = |sha: &str, trusted: bool, secs: i64, offset_ms: i64| HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts: vec![EnrolledAccount {
            name: "update-desk".into(),
            dedicated: true,
            login_key_id: "local".into(),
            user_manager: true,
        }],
        exploration_roots: vec![],
        account_homes: Some(vec![]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1".into(),
                sha256: sha.into(),
            }),
            wrapper_trusted: trusted,
            dpkg_repack: false,
            clock_offset_ms: offset_ms,
            observed_at: common::t0() + chrono::Duration::seconds(secs),
            separation: None,
            separation_result: None,
        },
    };
    let current = enrolment(&"ab".repeat(32), true, 0, 0);
    assert_eq!(app.store.record_host_enrolment(&current).unwrap(), 1);
    let update = ud_core::machine::Update::Apt {
        packages: vec!["demo-tool".into()],
    };
    let scope = |rev: i64| Scope {
        context: Context::Check {
            check_id: "check-1",
            host_id: "demo-local",
            record_id: "demo-tool",
            enrolment_rev: rev,
        },
        update: &update,
        capability: &current.capability,
        installed: &[],
        covered: None,
        account_homes: None,
        upstream: None,
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    };
    let req = ActRequest {
        id: RequestId::random().unwrap(),
        verb: ud_root_proto::Verb::AptRefresh,
        effect_set: None,
        approval_id: None,
        origins: None,
        vector: None,
    };
    let signer: &dyn CheckSigner = &app.state;
    let stale = |r: Result<_, SignError>| matches!(r, Err(SignError::StaleHostScope(_)));
    assert!(signer.sign(&req, &scope(1), CheckMessage::Act).is_ok());
    assert!(signer.sign(&req, &scope(1), CheckMessage::Status).is_ok());
    // Review P229: the check's `go` and `cancel` pass the same gate.
    let go = CheckMessage::Go {
        nonce: "0f1e2d3c4b5a69788796a5b4c3d2e1f0",
        not_after: signer.now() + chrono::Duration::seconds(900),
    };
    assert_eq!(
        signer.sign(&req, &scope(1), go).unwrap().kind,
        ud_root_proto::Kind::Go
    );
    assert!(signer.sign(&req, &scope(1), CheckMessage::Cancel).is_ok());
    // A re-check that changes only the clock offset keeps revision 1, and
    // the scope taken from it still has offset 0, so its own capability
    // passes. Beyond 2 minutes either way the latest record's offset
    // refuses it; at exactly 2 minutes it signs again.
    let clock = |r: &Result<_, SignError>| matches!(r, Err(SignError::StaleHostScope(why)) if why.contains("clock offset"));
    for (secs, offset_ms) in [(2, 120_001), (4, -120_001)] {
        let moved = enrolment(&"ab".repeat(32), true, secs, offset_ms);
        assert_eq!(app.store.record_host_enrolment(&moved).unwrap(), 1);
        assert!(
            clock(&signer.sign(&req, &scope(1), CheckMessage::Act)),
            "{offset_ms}"
        );
        assert!(
            clock(&signer.sign(&req, &scope(1), CheckMessage::Status)),
            "{offset_ms}"
        );
    }
    let back = enrolment(&"ab".repeat(32), true, 6, -120_000);
    assert_eq!(app.store.record_host_enrolment(&back).unwrap(), 1);
    assert!(signer.sign(&req, &scope(1), CheckMessage::Act).is_ok());
    assert!(signer.sign(&req, &scope(1), CheckMessage::Status).is_ok());
    // Review P229: the check's `go` and `cancel` pass the same gate.
    let go = CheckMessage::Go {
        nonce: "0f1e2d3c4b5a69788796a5b4c3d2e1f0",
        not_after: signer.now() + chrono::Duration::seconds(900),
    };
    assert_eq!(
        signer.sign(&req, &scope(1), go).unwrap().kind,
        ud_root_proto::Kind::Go
    );
    assert!(signer.sign(&req, &scope(1), CheckMessage::Cancel).is_ok());
    // A re-check records the host's wrapper replaced by an untrusted one.
    let replaced = enrolment(&"cd".repeat(32), false, 10, 0);
    assert_eq!(app.store.record_host_enrolment(&replaced).unwrap(), 2);
    assert!(stale(signer.sign(&req, &scope(1), CheckMessage::Act)));
    assert!(stale(signer.sign(&req, &scope(1), CheckMessage::Status)));
    assert!(stale(signer.sign(&req, &scope(1), go)));
    // Back on the trusted release, as revision 3; a new release then
    // withdraws trust with revision 4, and revision 3's scope is stale.
    assert_eq!(
        app.store
            .record_host_enrolment(&enrolment(&"ab".repeat(32), true, 20, 0))
            .unwrap(),
        3
    );
    assert!(signer.sign(&req, &scope(3), CheckMessage::Act).is_ok());
    let newer = WrapperInstall {
        version: "2".into(),
        sha256: "ef".repeat(32),
    };
    app.store
        .trust_wrapper_release(&newer, common::t0() + chrono::Duration::seconds(30))
        .unwrap();
    assert!(stale(signer.sign(&req, &scope(3), CheckMessage::Act)));
    assert!(
        stale(signer.sign(&req, &scope(4), CheckMessage::Act)),
        "not trusted"
    );
    let _ = app.stop().await;
}

/// PLAN Task 28 Part A: the application's run signer signs a run-scoped
/// message only through the run gate. A check's scope, and a run the
/// ledger does not hold, are refused as `run_gate` with nothing signed;
/// the checker's signer still refuses every run. (Signing for a run the
/// ledger holds is proved over the same gate in `ud-exec`'s
/// `run_gate_signs_only_admitted_commands_of_a_running_run`.)
#[tokio::test]
async fn run_signer_signs_only_through_the_run_gate() {
    use ud_adapters::checker_root::{CheckMessage, CheckSigner};
    use ud_adapters::root::{
        ActRequest, Context, RequestId, RunMessage, RunSigner, Scope, SignError,
    };
    use ud_core::click::{ClickItem, ObservedVersion};
    use ud_core::enrolment::{
        Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
    };
    let app = start(Options {
        pi_updates: true,
        secret_store: Some(Arc::new(MemoryStore::new()) as Arc<dyn SecretStore>),
        ..Options::default()
    })
    .await;
    assert_eq!(
        app.state.ensure_request_key_shown(
            "demo-local",
            &app.store.destination_token("demo-local").unwrap().unwrap()
        ),
        Ok(true)
    );
    let release = WrapperInstall {
        version: "1".into(),
        sha256: "ab".repeat(32),
    };
    app.store
        .trust_wrapper_release(&release, common::t0())
        .unwrap();
    let enrolment = HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts: vec![EnrolledAccount {
            name: "update-desk".into(),
            dedicated: true,
            login_key_id: "local".into(),
            user_manager: true,
        }],
        exploration_roots: vec![],
        account_homes: Some(vec![]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(release.clone()),
            wrapper_trusted: true,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: common::t0(),
            separation: None,
            separation_result: None,
        },
    };
    assert_eq!(app.store.record_host_enrolment(&enrolment).unwrap(), 1);
    let update = ud_core::machine::Update::Apt {
        packages: vec!["demo-tool".into()],
    };
    let item = ClickItem {
        item_id: "i1".into(),
        item_key: "k".repeat(64),
        host_id: "demo-local".into(),
        enrolment_rev: 1,
        destination: Destination::Local,
        host_key: None,
        account: "update-desk".into(),
        login_key_id: "local".into(),
        record_id: "demo-tool".into(),
        catalog_rev: 1,
        card_sha256: "cd".repeat(32),
        installed: ObservedVersion {
            observation: 1,
            version: "1.0.0".into(),
        },
        upstream: ObservedVersion {
            observation: 2,
            version: "1.1.0".into(),
        },
        target_version: "1.1.0".into(),
        wrapper: Some(release.clone()),
        user_files_on_network: false,
        apt_origins: Vec::new(),
        npm_origin: None,
        command_approval: None,
        system: None,
    };
    let scope = |context| Scope {
        context,
        update: &update,
        capability: &enrolment.capability,
        installed: &[],
        covered: None,
        account_homes: None,
        upstream: None,
        npm: None,
        health_unit: None,
        health_process: None,
        health_account: None,
        item_paths: &[],
        reader: None,
    };
    let run = scope(Context::Run {
        run_id: "0123456789abcdef0123456789abcdef",
        item: &item,
    });
    let check = scope(Context::Check {
        check_id: "check-1",
        host_id: "demo-local",
        record_id: "demo-tool",
        enrolment_rev: 1,
    });
    let req = ActRequest {
        id: RequestId::random().unwrap(),
        verb: ud_root_proto::Verb::AptRefresh,
        effect_set: None,
        approval_id: None,
        origins: None,
        vector: None,
    };
    let signer: &dyn RunSigner = &app.state;
    let gate = |r: Result<_, SignError>| match r {
        Err(SignError::RunGate(why)) => why,
        other => panic!("{other:?}"),
    };
    assert!(gate(signer.sign_run(RunMessage::Act(&req), &check)).contains("not a run"));
    assert!(gate(signer.sign_run(RunMessage::Act(&req), &run)).contains("unknown"));
    let status = RunMessage::Status {
        id: &req.id,
        output_from: None,
    };
    assert!(gate(signer.sign_run(status, &run)).contains("unknown"));
    // The checker's signer signs the check and never the run.
    let checker: &dyn CheckSigner = &app.state;
    assert!(checker.sign(&req, &check, CheckMessage::Act).is_ok());
    assert!(checker.sign(&req, &run, CheckMessage::Act).is_err());
}
