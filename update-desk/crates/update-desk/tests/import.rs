//! proc: `update-desk import-catalog` refuses self-declared custom-command
//! trust (Astra M1-B finding 3).

use std::path::Path;
use std::process::Command;

fn import(state: &Path, catalog: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_update-desk"))
        .args(["import-catalog"])
        .arg(catalog)
        .arg("--state")
        .arg(state)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap()
}

fn examples() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/catalog")
}

#[test]
fn import_accepts_built_in_templates() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let out = import(&dir.path().join("state"), &examples());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn import_refuses_custom_commands() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let cat = dir.path().join("catalog");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    std::fs::copy(examples().join("hosts.toml"), cat.join("hosts.toml")).unwrap();
    std::fs::write(
        cat.join("records/demo-custom.toml"),
        "id = \"demo-custom\"\nname = \"Demo custom\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2000-01-01T00:00:00Z\"\n",
    )
    .unwrap();
    let state = dir.path().join("state");
    let out = import(&state, &cat);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("custom command"));
    // Nothing was saved.
    let store = ud_store::Store::open(&state).unwrap();
    assert!(store.current_catalog().unwrap().is_none());
}

// --- Astra M1-B4: import voids obsolete enrollment -------------------------

#[test]
fn import_clears_enrollment_of_changed_hosts() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    // Simulate an earlier enrollment of demo-remote.
    {
        let store = ud_store::Store::open(&state).unwrap();
        let at = chrono::Utc::now();
        store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: "SHA256:synthetic".into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: at,
                },
            )
            .unwrap();
    }
    std::fs::create_dir_all(state.join("ssh")).unwrap();
    std::fs::write(
        state.join("ssh/known_hosts"),
        "demo-remote.example ssh-ed25519 AAAA\nother.example ssh-ed25519 BBBB\n",
    )
    .unwrap();
    // Re-importing the same catalog keeps it.
    assert!(import(&state, &examples()).status.success());
    assert!(
        ud_store::Store::open(&state)
            .unwrap()
            .host_key("demo-remote")
            .unwrap()
            .is_some()
    );
    // Importing a catalog where demo-remote moved voids it.
    let cat = dir.path().join("catalog");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    let hosts = std::fs::read_to_string(examples().join("hosts.toml")).unwrap();
    std::fs::write(
        cat.join("hosts.toml"),
        hosts.replace("demo-remote.example", "demo-moved.example"),
    )
    .unwrap();
    for e in std::fs::read_dir(examples().join("records")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), cat.join("records").join(e.file_name())).unwrap();
    }
    let out = import(&state, &cat);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = ud_store::Store::open(&state).unwrap();
    assert!(store.host_key("demo-remote").unwrap().is_none());
    let kh = std::fs::read_to_string(state.join("ssh/known_hosts")).unwrap();
    assert!(!kh.contains("demo-remote.example"), "{kh}");
    assert!(
        kh.contains("other.example"),
        "unrelated entry removed: {kh}"
    );
}

// --- Astra P35-C3: import checks new text against saved keys -----------------

#[test]
fn import_waits_for_unreadable_saved_keys() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    // A saved key in a private file store that is no longer there.
    {
        let store = ud_store::Store::open(&state).unwrap();
        let now = chrono::Utc::now();
        let id = ud_secrets::StoreId::parse("store-0123456789abcdef0123456789abcdef").unwrap();
        store
            .record_secret_store(ud_secrets::SecretBackend::PrivateFile, &id, now)
            .unwrap();
        let slot = ud_secrets::ops::SlotRef {
            slot: ud_secrets::SlotId::parse("cred-0123456789abcdef0123456789abcdef").unwrap(),
            backend: ud_secrets::SecretBackend::PrivateFile,
            store: id,
        };
        store
            .save_config(
                0,
                &ud_store::ConfigFields {
                    provider_id: "openai".into(),
                    base_url: None,
                    origin: "https://api.openai.com".into(),
                    model: "synthetic-model".into(),
                },
                ud_store::KeyChange::New { slot, hint: None },
                None,
                ud_store::Actor::Owner,
                now,
            )
            .unwrap();
    }
    // The same catalog adds no text and is accepted.
    let out = import(&state, &examples());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // New text cannot be checked against the unreadable key, so it waits.
    let cat = dir.path().join("catalog");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    let hosts = std::fs::read_to_string(examples().join("hosts.toml")).unwrap();
    std::fs::write(
        cat.join("hosts.toml"),
        hosts.replacen("name = \"Demo local\"", "name = \"Demo local renamed\"", 1),
    )
    .unwrap();
    for e in std::fs::read_dir(examples().join("records")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), cat.join("records").join(e.file_name())).unwrap();
    }
    let out = import(&state, &cat);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot be read right now"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = ud_store::Store::open(&state).unwrap();
    let (_, saved) = store.current_catalog().unwrap().unwrap();
    assert!(!saved.to_sources().hosts.contains("renamed"));
}

// --- Astra P37: import checks the catalog as it will be saved -----------------

#[test]
fn import_checks_the_stamped_catalog() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    // A readable saved key that equals the import label.
    {
        let store = ud_store::Store::open(&state).unwrap();
        let now = chrono::Utc::now();
        let fs = ud_secrets::file::FileStore::create(&state.join("secrets")).unwrap();
        let slot = ud_secrets::SlotId::new().unwrap();
        use ud_secrets::SecretStore;
        fs.put(&slot, &ud_secrets::normalize_key_input("imported").unwrap())
            .unwrap();
        store
            .record_secret_store(ud_secrets::SecretBackend::PrivateFile, &fs.store_id(), now)
            .unwrap();
        store
            .save_config(
                0,
                &ud_store::ConfigFields {
                    provider_id: "openai-compatible".into(),
                    base_url: Some("https://llm.example/v1".into()),
                    origin: "https://llm.example".into(),
                    model: "synthetic-model".into(),
                },
                ud_store::KeyChange::New {
                    slot: ud_secrets::ops::SlotRef::new(&slot, &fs),
                    hint: None,
                },
                None,
                ud_store::Actor::Owner,
                now,
            )
            .unwrap();
    }
    // The same file again keeps its provenance and adds nothing.
    let out = import(&state, &examples());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A new record's section would be shown as `imported · …`.
    let cat = dir.path().join("catalog");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    std::fs::copy(examples().join("hosts.toml"), cat.join("hosts.toml")).unwrap();
    for e in std::fs::read_dir(examples().join("records")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), cat.join("records").join(e.file_name())).unwrap();
    }
    std::fs::write(
        cat.join("records/plain-new.toml"),
        "id = \"plain-new\"\nname = \"Plain new\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[about]\nsummary = \"A plain record.\"\n",
    )
    .unwrap();
    let out = import(&state, &cat);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("must not contain an API key"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = ud_store::Store::open(&state).unwrap();
    let (_, saved) = store.current_catalog().unwrap().unwrap();
    assert!(saved.record("plain-new").is_none());
}

// --- Review P409 Majors 1 and 2: import retires a removed host's bindings ---

/// A catalog importing which removes `demo-remote` and its records, and
/// so adds no text.
fn without_demo_remote(dir: &Path) -> std::path::PathBuf {
    let cat = dir.join("without-remote");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    let hosts = std::fs::read_to_string(examples().join("hosts.toml")).unwrap();
    let cut = hosts.rfind("[[host]]").unwrap();
    assert!(hosts[cut..].contains("id = \"demo-remote\""));
    std::fs::write(cat.join("hosts.toml"), &hosts[..cut]).unwrap();
    for e in std::fs::read_dir(examples().join("records")).unwrap() {
        let e = e.unwrap();
        if !std::fs::read_to_string(e.path())
            .unwrap()
            .contains("host = \"demo-remote\"")
        {
            std::fs::copy(e.path(), cat.join("records").join(e.file_name())).unwrap();
        }
    }
    cat
}

#[test]
fn import_retires_a_removed_hosts_request_key_sessions_and_storage_setting() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    let session = {
        let store = ud_store::Store::open(&state).unwrap();
        let now = chrono::Utc::now();
        let id = ud_secrets::StoreId::parse("store-0123456789abcdef0123456789abcdef").unwrap();
        store
            .record_secret_store(ud_secrets::SecretBackend::PrivateFile, &id, now)
            .unwrap();
        let slot = ud_secrets::ops::SlotRef {
            slot: ud_secrets::SlotId::parse("cred-0123456789abcdef0123456789abcdef").unwrap(),
            backend: ud_secrets::SecretBackend::PrivateFile,
            store: id,
        };
        store
            .record_host_request_key("demo-remote", &slot, now)
            .unwrap();
        store
            .set_user_files_on_network("demo-remote", true, now)
            .unwrap();
        let session = store
            .start_discovery(
                "demo-remote",
                None,
                "launch-a",
                ud_store::Budget::default(),
                now,
            )
            .unwrap();
        store.request_consent(session, "/srv/app", now).unwrap();
        assert!(
            store
                .answer_consent(
                    session,
                    "/srv/app",
                    store
                        .pending_consent(session, "/srv/app")
                        .unwrap()
                        .unwrap_or(0),
                    true,
                    now
                )
                .unwrap()
        );
        session
    };
    let out = import(&state, &without_demo_remote(dir.path()));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let gone = |store: &ud_store::Store| {
        assert!(store.host_request_key("demo-remote").unwrap().is_none());
        assert!(!store.user_files_on_network("demo-remote").unwrap());
        assert!(
            !store
                .take_consent(session, "/srv/app", chrono::Utc::now())
                .unwrap()
        );
    };
    gone(&ud_store::Store::open(&state).unwrap());
    let out = import(&state, &examples());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    gone(&ud_store::Store::open(&state).unwrap());
}

/// `examples()` with `demo-remote` at another address.
fn with_demo_remote_moved(dir: &Path) -> std::path::PathBuf {
    let cat = dir.join("remote-moved");
    std::fs::create_dir_all(cat.join("records")).unwrap();
    let hosts = std::fs::read_to_string(examples().join("hosts.toml")).unwrap();
    assert!(hosts.contains("demo-remote.example"));
    std::fs::write(
        cat.join("hosts.toml"),
        hosts.replace("demo-remote.example", "demo-moved.example"),
    )
    .unwrap();
    for e in std::fs::read_dir(examples().join("records")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), cat.join("records").join(e.file_name())).unwrap();
    }
    cat
}

/// Review P410 Major 2 (DESIGN 2.1 item 12): an import that moves a host
/// turns its discovery off and clears its roots, keeping the owner's
/// denylist, as the editor's move does, so roots approved for the old
/// destination cannot apply to the new one.
#[test]
fn import_of_a_moved_host_resets_its_discovery_permission() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    {
        let store = ud_store::Store::open(&state).unwrap();
        for host in ["demo-local", "demo-remote"] {
            store
                .set_discovery_host(&ud_store::DiscoveryHost {
                    host_id: host.into(),
                    enabled: true,
                    roots: vec!["/srv".into()],
                    denylist: vec!["*.key".into()],
                })
                .unwrap();
        }
    }
    let out = import(&state, &with_demo_remote_moved(dir.path()));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let store = ud_store::Store::open(&state).unwrap();
    let moved = store.discovery_host("demo-remote").unwrap().unwrap();
    assert!(!moved.enabled);
    assert!(moved.roots.is_empty());
    assert_eq!(moved.denylist, vec!["*.key".to_owned()]);
    let kept = store.discovery_host("demo-local").unwrap().unwrap();
    assert!(kept.enabled);
    assert_eq!(kept.roots, vec!["/srv".to_owned()]);
}

/// Review P411: `update-desk state migration-62-preview` names, per host
/// in fixed words, what migration 62 will keep or retire on a desk at
/// schema 61, from its state directory or from a copy of its database,
/// and writes nothing.
#[test]
fn the_migration_62_preview_reports_each_host_and_writes_nothing() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    {
        let store = ud_store::Store::open(&state).unwrap();
        let now = chrono::Utc::now();
        let id = ud_secrets::StoreId::parse("store-0123456789abcdef0123456789abcdef").unwrap();
        store
            .record_secret_store(ud_secrets::SecretBackend::PrivateFile, &id, now)
            .unwrap();
        let slot = ud_secrets::ops::SlotRef {
            slot: ud_secrets::SlotId::parse("cred-0123456789abcdef0123456789abcdef").unwrap(),
            backend: ud_secrets::SecretBackend::PrivateFile,
            store: id,
        };
        store
            .record_host_request_key("demo-remote", &slot, now)
            .unwrap();
        store
            .start_discovery(
                "demo-remote",
                None,
                "launch-a",
                ud_store::Budget::default(),
                now,
            )
            .unwrap();
        for host in ["demo-local", "demo-remote"] {
            store.set_user_files_on_network(host, true, now).unwrap();
        }
    }
    let db = state.join("desk.db");
    {
        let raw = rusqlite::Connection::open(&db).unwrap();
        let (rev, sources): (i64, String) = raw
            .query_row(
                "SELECT rev, sources FROM catalog_revs ORDER BY rev DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        raw.execute(
            "INSERT INTO catalog_revs (rev, created_at, actor, sources)
             VALUES (?1, '2000-01-01T00:00:00.000000Z', 'owner', ?2)",
            rusqlite::params![
                rev + 1,
                sources.replace("demo-remote.example", "demo-moved.example")
            ],
        )
        .unwrap();
        raw.execute_batch(
            "DROP TABLE IF EXISTS host_request_key_retirements;
             PRAGMA user_version = 61;",
        )
        .unwrap();
    }
    let copy = dir.path().join("copy.db");
    std::fs::copy(&db, &copy).unwrap();
    let before = std::fs::read(&db).unwrap();
    let names = || {
        let mut n: Vec<_> = std::fs::read_dir(&state)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        n.sort();
        n
    };
    let listed = names();
    let want = "schema 61\n\
        host demo-local keep history=unchanged request-key=none open-sessions=none \
        network-storage=kept discovery=none\n\
        host demo-remote retire history=moved request-key=retired open-sessions=1/ended \
        network-storage=reset discovery=none\n\
        summary keep 1 retire 1\n";
    for file in [None, Some(&copy)] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_update-desk"));
        cmd.args(["state", "migration-62-preview"]);
        if let Some(f) = file {
            cmd.arg(f);
        }
        let out = cmd
            .arg("--state")
            .arg(&state)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8(out.stdout).unwrap(), want, "{file:?}");
    }
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert_eq!(names(), listed);
    let raw = rusqlite::Connection::open(&db).unwrap();
    let version: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 61);
}

/// Review P416: `update-desk state migration-63-preview` names, per host
/// in the same fixed words as migration 62's preview, what migration 63
/// will keep or retire on a desk at schema 62: here `demo-remote`, whose
/// trusted host key and recorded machine key differ (a machine replaced
/// at the same address), retires, and the desk's own machine keeps.
#[test]
fn the_migration_63_preview_reports_a_replaced_machine_and_writes_nothing() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let state = dir.path().join("state");
    assert!(import(&state, &examples()).status.success());
    {
        let store = ud_store::Store::open(&state).unwrap();
        let now = chrono::Utc::now();
        store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: "SHA256:first-machine".into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: now,
                },
            )
            .unwrap();
        store
            .record_host_machine("demo-remote", Some("SHA256:second-machine"), None, now)
            .unwrap();
        let id = ud_secrets::StoreId::parse("store-0123456789abcdef0123456789abcdef").unwrap();
        store
            .record_secret_store(ud_secrets::SecretBackend::PrivateFile, &id, now)
            .unwrap();
        let slot = ud_secrets::ops::SlotRef {
            slot: ud_secrets::SlotId::parse("cred-0123456789abcdef0123456789abcdef").unwrap(),
            backend: ud_secrets::SecretBackend::PrivateFile,
            store: id,
        };
        store
            .record_host_request_key("demo-remote", &slot, now)
            .unwrap();
        for host in ["demo-local", "demo-remote"] {
            store.set_user_files_on_network(host, true, now).unwrap();
        }
    }
    let db = state.join("desk.db");
    {
        let raw = rusqlite::Connection::open(&db).unwrap();
        raw.execute_batch(
            "DROP TABLE IF EXISTS host_binding_epochs;
             PRAGMA user_version = 62;",
        )
        .unwrap();
    }
    let before = std::fs::read(&db).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_update-desk"))
        .args(["state", "migration-63-preview", "--state"])
        .arg(&state)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "schema 62\n\
         host demo-local keep history=unchanged request-key=none open-sessions=none \
         network-storage=kept discovery=none\n\
         host demo-remote retire history=replaced request-key=retired open-sessions=none \
         network-storage=reset discovery=none\n\
         summary keep 1 retire 1\n"
    );
    assert_eq!(std::fs::read(&db).unwrap(), before);
}
