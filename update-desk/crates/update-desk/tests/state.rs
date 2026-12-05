//! proc: `update-desk state adopt` (DESIGN 5.7).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str], state: &Path, stdin: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_update-desk"))
        .args(args)
        .arg("--state")
        .arg(state)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn private_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// A copied state directory is refused until adopted, and adoption asks
/// first.
#[test]
fn adopt_asks_then_adopts_a_copied_state_directory() {
    let d = private_tempdir();
    let a = d.path().join("a");
    drop(ud_store::Store::open(&a).unwrap());
    let b = d.path().join("b");
    std::fs::create_dir(&b).unwrap();
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::copy(a.join("desk.db"), b.join("desk.db")).unwrap();
    assert!(ud_store::Store::open(&b).is_err());
    // Anything but `adopt` changes nothing.
    let out = run(&["state", "adopt"], &b, "no\n");
    assert!(!out.status.success());
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains("recorded:") && shown.contains("current:"),
        "{shown}"
    );
    assert!(ud_store::Store::open(&b).is_err());
    let out = run(&["state", "adopt"], &b, "adopt\n");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    ud_store::Store::open(&b).unwrap();
}

#[test]
fn state_commands_refused_while_the_desk_runs() {
    let d = private_tempdir();
    let state = d.path().join("state");
    let running = ud_store::Store::open(&state).unwrap();
    let out = run(&["state", "adopt", "--yes"], &state, "");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    drop(running);
}
