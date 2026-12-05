//! proc: a child launched with the old key prints it after the key was
//! replaced (DESIGN 9.4; PLAN Task 13). Its output is still redacted while
//! its `KeyUse` is held, even past ten minutes.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use ud_core::clock::TestClock;
use ud_core::redact::{REDACTED, Redactor, StreamRedactor};
use ud_secrets::{EnvVarName, normalize_key_input};

const OLD: &str = "sk-old-key-0123456789ABCD";
const NEW: &str = "sk-new-key-9876543210WXYZ";

#[test]
fn late_old_child_output_redacted() {
    let clock = Arc::new(TestClock::new(
        chrono::DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    ));
    let r = Arc::new(Redactor::new(clock.clone()));
    let old = normalize_key_input(OLD).unwrap();
    let g_old = r.add(old.redaction_matcher());
    // Launch: the child holds a use of its key.
    let using = r.key_use(g_old).unwrap();
    let var = EnvVarName::new("UD_TEST_KEY").unwrap();
    let mut cmd = std::process::Command::new("/bin/sh");
    // The child prints only after the parent says so: after the replace
    // (a handshake, not a sleep).
    cmd.args(["-c", "read go; printf 'late: %s\\n' \"$UD_TEST_KEY\""])
        .env_clear()
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    old.inject_env(&mut cmd, &var);
    let mut child = cmd.spawn().unwrap();
    // The key is replaced while the child runs, and time passes.
    let new = normalize_key_input(NEW).unwrap();
    r.add(new.redaction_matcher());
    r.retire(g_old);
    clock.advance(Duration::from_secs(15 * 60));
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"go\n").unwrap();
    }
    let mut out = child.stdout.take().unwrap();
    let mut s = StreamRedactor::new(r.clone());
    let mut shown = String::new();
    let mut buf = [0u8; 5];
    loop {
        let n = out.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        shown.push_str(&s.push(std::str::from_utf8(&buf[..n]).unwrap()));
    }
    shown.push_str(&s.finish());
    child.wait().unwrap();
    assert_eq!(shown, format!("late: {REDACTED}\n"));
    // Output drained and child gone: the use ends, and so does the old
    // key's redaction (ten minutes have passed).
    // (`contains_secret` looks at saved keys only, not the `sk-` pattern.)
    assert!(r.contains_secret(OLD));
    drop(using);
    assert!(!r.contains_secret(OLD));
    assert!(r.contains_secret(NEW));
}
