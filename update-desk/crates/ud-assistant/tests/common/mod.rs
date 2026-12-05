//! Launching `fake_pi` with flags, and reading what it received.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use ud_assistant::rpc::{Inbound, RpcClient, RpcOptions};
use ud_core::redact::Redactor;

pub struct Fake {
    pub dir: tempfile::TempDir,
    pub redactor: Arc<Redactor>,
}

impl Fake {
    pub fn new() -> Fake {
        Fake {
            dir: tempfile::Builder::new()
                .permissions(
                    <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
                )
                .tempdir()
                .unwrap(),
            redactor: Arc::new(Redactor::new(Arc::new(ud_core::clock::TestClock::new(
                chrono::Utc::now(),
            )))),
        }
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.path().join("fake.log")
    }

    /// Spawns `fake_pi` with `flags`.
    pub fn spawn(
        &self,
        flags: &str,
        opts: RpcOptions,
        env: &[(&str, &str)],
    ) -> (RpcClient, mpsc::UnboundedReceiver<Inbound>) {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_fake_pi"));
        cmd.env_clear()
            .env("FAKE_PI_FLAGS", flags)
            .env("FAKE_PI_LOG", self.log_path());
        for (k, v) in env {
            cmd.env(k, v);
        }
        RpcClient::spawn(cmd, self.redactor.clone(), opts).unwrap()
    }

    /// The log: stdin lines (`in …`), `eof`, `term`.
    pub fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.log_path())
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The records written to stdin.
    pub fn stdin(&self) -> Vec<serde_json::Value> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("in "))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    pub fn stdin_types(&self) -> Vec<String> {
        self.stdin()
            .iter()
            .map(|r| r["type"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// Short deadlines, so timeout paths take a fraction of a second.
pub fn quick() -> RpcOptions {
    RpcOptions {
        response_timeout: Duration::from_millis(600),
        write_deadline: Duration::from_secs(5),
        term_after: Duration::from_millis(400),
        kill_after: Duration::from_millis(400),
        ..RpcOptions::default()
    }
}

/// Waits until `f` holds, up to 10 s.
pub async fn until(mut f: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached");
}
