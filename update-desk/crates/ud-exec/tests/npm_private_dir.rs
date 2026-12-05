//! Review P348 finding 5 (PLAN Task 33 Batch 6): the account npm commands'
//! private directory is removed on every exit. The commands' own text runs
//! under `/bin/sh`, with the directory made in the test's temporary
//! directory and `npm` replaced by a program that fails, waits or is never
//! reached because the setup fails first. Everything here is synthetic.

#![cfg(unix)]

use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ud_exec::driver::{NPM_VERSION_DOCUMENT, npm_install_command};

/// `script` as it would run, its directory made beneath `tmp` and the
/// program it runs (`npm` or `node`) replaced by `npm`; `setup_fails`: its
/// `cd` into the directory fails.
fn adapted(script: &str, tmp: &Path, npm: &str, setup_fails: bool) -> String {
    let made = format!("TMPDIR={}", tmp.display());
    assert!(script.contains("TMPDIR=/tmp "), "{script}");
    let program = ["LC_ALL=C npm ", "LC_ALL=C node "]
        .into_iter()
        .find(|p| script.contains(p))
        .unwrap_or_else(|| panic!("{script}"));
    let mut s = script
        .replace("TMPDIR=/tmp", &made)
        .replace(program, &format!("LC_ALL=C {npm} "));
    if setup_fails {
        assert!(s.contains("cd \"$d\" || exit 1"), "{script}");
        s = s.replace("cd \"$d\" || exit 1", "cd \"$d/absent\" || exit 1");
    }
    s
}

fn left(tmp: &Path) -> Vec<String> {
    std::fs::read_dir(tmp)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn run(script: &str) -> Option<i32> {
    Command::new("/bin/sh")
        .args([
            "-c",
            script,
            "sh",
            "http://registry.example/",
            "demo-tool@1.3.0",
            "name",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .code()
}

fn scripts() -> [(&'static str, String); 2] {
    [
        ("document", NPM_VERSION_DOCUMENT.to_owned()),
        (
            "install",
            npm_install_command(
                "/srv/demo/npm",
                "http://registry.example/",
                "demo-tool",
                "1.3.0",
            ),
        ),
    ]
}

#[test]
fn the_private_directory_goes_after_a_setup_or_npm_failure() {
    for (what, script) in scripts() {
        for (npm, setup_fails, code) in [
            ("/bin/false", false, 1),
            ("/bin/true", false, 0),
            ("/bin/true", true, 1),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let status = run(&adapted(&script, tmp.path(), npm, setup_fails));
            assert_eq!(status, Some(code), "{what} {npm} {setup_fails}");
            assert!(
                left(tmp.path()).is_empty(),
                "{what} {npm} {setup_fails}: {:?}",
                left(tmp.path())
            );
        }
    }
}

#[test]
fn the_private_directory_goes_when_the_command_is_terminated() {
    for (what, script) in scripts() {
        let tmp = tempfile::tempdir().unwrap();
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                &adapted(
                    &script,
                    tmp.path(),
                    "/bin/sh -c 'exec /bin/sleep 30' sh",
                    false,
                ),
                "sh",
                "http://registry.example/",
                "demo-tool@1.3.0",
                "name",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while left(tmp.path()).is_empty() {
            assert!(Instant::now() < until, "{what}: no directory made");
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = || {
            std::fs::read_dir(tmp.path())
                .unwrap()
                .flatten()
                .any(|e| e.path().join("global.npmrc").exists())
        };
        while !ready() {
            assert!(Instant::now() < until, "{what}: setup did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        let group = format!("-{}", child.id());
        let killed = Command::new("kill")
            .args(["-TERM", "--", &group])
            .status()
            .unwrap();
        assert!(killed.success(), "{what}");
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(143), "{what}: {status:?}");
        assert!(
            left(tmp.path()).is_empty(),
            "{what}: {:?}",
            left(tmp.path())
        );
    }
}
