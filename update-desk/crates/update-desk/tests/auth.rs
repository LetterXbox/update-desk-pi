//! proc: `update-desk auth reset` and the refused `--auth password`
//! (DESIGN 14.13).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str], state: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_update-desk"))
        .args(args)
        .arg("--state")
        .arg(state)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", state.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn private_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn t0() -> chrono::DateTime<chrono::Utc> {
    "2026-11-01T10:00:00Z".parse().unwrap()
}

/// Lockout recovery: the password and every session go, and the desk runs
/// without a password. A running desk refuses it.
#[test]
fn auth_reset_clears_password() {
    let d = private_tempdir();
    let state = d.path().join("state");
    {
        let s = ud_store::Store::open(&state).unwrap();
        assert!(
            s.enable_password("$argon2id$synthetic", "kept", "token", t0())
                .unwrap()
        );
        assert!(s.session("kept").unwrap().is_some());
        assert!(s.owner_exists().unwrap());
        // While the desk holds the state, nothing changes.
        let out = run(&["auth", "reset"], &state);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("already running"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(s.owner_exists().unwrap());
    }
    let out = run(&["auth", "reset"], &state);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(
            "Password removed. Update Desk now runs without a password; set one again in Settings."
        ),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let s = ud_store::Store::open(&state).unwrap();
    assert!(!s.owner_exists().unwrap());
    assert!(s.session("kept").unwrap().is_none());
    // The no-password realm is already bound: the next start keeps what
    // it then makes.
    assert!(!s.bind_session_realm("open").unwrap());
    drop(s);
    // Anything else after `auth` is refused.
    let out = run(&["auth", "show"], &state);
    assert!(!out.status.success());
}

/// The password is chosen in Settings, never on the command line.
#[test]
fn auth_password_flag_refused() {
    let d = private_tempdir();
    let state = d.path().join("state");
    let out = run(&["serve", "--auth", "password"], &state);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "the password is set in Settings (Require a password); --auth takes only proxy"
        ),
        "{err}"
    );
    // Nothing was started or created.
    assert!(!state.exists());
}
