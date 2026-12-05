//! sqlite + filesystem: the private artifacts directory (DESIGN 4.2).

mod common;

use std::os::unix::fs::PermissionsExt;

use common::private_tempdir;
use ud_store::{Store, StoreError, sha512_hex};

#[test]
fn artifact_stored_by_hash_private_and_idempotent() {
    let dir = private_tempdir();
    let store = Store::open(&dir.path().join("state")).unwrap();
    let dmode = std::fs::metadata(store.artifacts_dir())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dmode, 0o700);
    let (sha, path) = store.put_artifact(b"bytes", "tgz").unwrap();
    assert_eq!(sha, sha512_hex(b"bytes"));
    assert_eq!(path, store.artifacts_dir().join(format!("{sha}.tgz")));
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(store.put_artifact(b"bytes", "tgz").unwrap().1, path);
    assert!(matches!(
        store.put_artifact(b"bytes", "../x"),
        Err(StoreError::Invalid(_))
    ));
}

#[test]
fn tampered_artifact_is_replaced_and_symlink_refused() {
    let dir = private_tempdir();
    let store = Store::open(&dir.path().join("state")).unwrap();
    let (_, path) = store.put_artifact(b"good", "tgz").unwrap();
    std::fs::write(&path, b"tampered").unwrap();
    store.put_artifact(b"good", "tgz").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"good");
    // A symlink in place of an artifact is refused, not followed.
    let sha = sha512_hex(b"other");
    std::os::unix::fs::symlink(
        "/etc/hostname",
        store.artifacts_dir().join(format!("{sha}.tgz")),
    )
    .unwrap();
    assert!(matches!(
        store.put_artifact(b"other", "tgz"),
        Err(StoreError::InsecureStateDir(_))
    ));
}

#[test]
fn artifacts_dir_must_be_a_real_directory() {
    let dir = private_tempdir();
    let state = dir.path().join("state");
    drop(Store::open(&state).unwrap());
    std::fs::remove_dir(state.join("artifacts")).unwrap();
    std::os::unix::fs::symlink(dir.path(), state.join("artifacts")).unwrap();
    assert!(matches!(
        Store::open(&state),
        Err(StoreError::InsecureStateDir(_))
    ));
}

#[test]
fn relative_state_directory_gives_absolute_artifact_paths() {
    // Review P15-C3: steps run from `/`, so a relative path would break.
    let dir = private_tempdir();
    let cwd = std::env::current_dir().unwrap();
    let up = "../".repeat(cwd.components().count() - 1);
    let relative = format!(
        "{up}{}/state",
        dir.path().strip_prefix("/").unwrap().display()
    );
    assert!(std::path::Path::new(&relative).is_relative());
    let store = Store::open(std::path::Path::new(&relative)).unwrap();
    assert!(store.artifacts_dir().is_absolute());
    let (_, path) = store.put_artifact(b"x", "tgz").unwrap();
    assert!(path.is_absolute(), "{}", path.display());
    assert_eq!(std::fs::read(&path).unwrap(), b"x");
}
