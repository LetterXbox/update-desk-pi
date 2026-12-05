//! The desk's own runs as an item's account make nothing its group may
//! write (PLAN Task 33 Batch 6): an account's own umask (0002 on Debian)
//! never reaches what a transient user unit makes. The launcher's own text
//! runs under `/bin/sh`, its home a temporary directory, with
//! `systemd-run` replaced by a program that records its arguments and runs
//! the unit's command as a user manager would: under the `UMask=` it was
//! given, or else the account's own (0002). Everything here is synthetic.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Stdio};

use ud_exec::commands::LAUNCH_UNIT;

const FAKE_SYSTEMD_RUN: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$HOME/args"
mask=0002
while [ $# -gt 0 ]; do
  case "$1" in
    --) shift; break;;
    UMask=*) mask=${1#UMask=};;
  esac
  shift
done
umask "$mask"
exec "$@"
"#;

#[test]
fn an_account_unit_runs_under_umask_0022() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("systemd-run");
    std::fs::write(&fake, FAKE_SYSTEMD_RUN).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let status = Command::new("/bin/sh")
        .args(["-c", LAUNCH_UNIT, "sh", "c1", "mkdir \"$HOME/made\"", "60"])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", &path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status:?}");
    let args = std::fs::read_to_string(home.join("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let at = args.iter().position(|a| *a == "UMask=0022");
    assert!(
        at.is_some_and(|i| i > 0
            && args[i - 1] == "-p"
            && args.iter().position(|a| *a == "--") > Some(i)),
        "{args:?}"
    );
    let mode = std::fs::metadata(home.join("made"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755, "the unit's command made {mode:o}");
}
