//! proc/sqlite: the frozen Node engine check is re-run before dispatch
//! (owner decision 16; DESIGN 4.2).

mod common;

use std::os::unix::fs::PermissionsExt;

use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_core::plan::EngineCheck;
use ud_exec::run_batch;

fn exe(path: &std::path::Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A `node` in `<dir>/<sub>/` that reports `<dir>/<sub>/version` and runs
/// any script it is given with `sh`.
fn node(dir: &std::path::Path, sub: &str, version: &str) -> String {
    let at = dir.join(sub);
    exe(
        &at.join("node"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then cat '{v}'; else exec /bin/sh \"$@\"; fi\n",
            v = at.join("version").display()
        ),
    );
    std::fs::write(at.join("version"), version).unwrap();
    at.join("node").to_string_lossy().into_owned()
}

/// What changes after approval.
enum Change {
    Nothing,
    Version(&'static str),
    /// A Node appears earlier on the frozen PATH.
    EarlierOnPath,
    /// npm's `#!` line names another Node.
    Shebang,
    /// The Node probe's result carries no path, or another one.
    ProbePath(Option<&'static str>),
    /// The frozen PATH has a relative entry.
    RelativePath,
}

/// Local execution, except that the Node probe reports `path`.
struct ProbePathAs<'a> {
    node: String,
    path: Option<&'a str>,
}

#[async_trait::async_trait]
impl ud_adapters::transport::Transport for ProbePathAs<'_> {
    async fn run(
        &self,
        host: &ud_core::hosts::HostSpec,
        argv: &[String],
        env: &ud_adapters::transport::FixedEnv,
        limit: usize,
        timeout: std::time::Duration,
    ) -> Result<ud_adapters::transport::CmdOutput, ud_adapters::transport::TransportError> {
        let mut out = LocalTransport.run(host, argv, env, limit, timeout).await?;
        if argv[0] == self.node {
            out.program_path = self.path.map(str::to_owned);
        }
        Ok(out)
    }
}

async fn run(change: Change) -> (String, String, Option<String>, i64, usize) {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let approved = node(d.path(), "nodebin", "20.19.2");
    // npm stand-in: a `#!/usr/bin/env node` script that runs the install.
    let npm = d.path().join("npm");
    exe(
        &npm,
        &format!("#!/usr/bin/env node\nexec '{}' \"$@\"\n", t.install()),
    );
    let path = format!(
        "{early}:{bin}:/usr/bin:/bin",
        early = d.path().join("early").display(),
        bin = d.path().join("nodebin").display()
    );
    let mut i = item(
        "a",
        &t,
        "1.0.0",
        "1.1.0",
        vec![vec![npm.to_string_lossy().into_owned(), "1.1.0".into()]],
    );
    i.steps[0].env.path = if matches!(change, Change::RelativePath) {
        format!("relative/bin:{path}")
    } else {
        path
    };
    i.engine = Some(EngineCheck {
        requirement: ">=20".into(),
        node_path: approved.clone(),
        node_version: "20.19.2".into(),
        probe: probe(vec![approved, "--version".into()]),
    });
    let b = approve(&s, vec![i], t0(), 24);
    let mut probe_path = None;
    match change {
        Change::Nothing => {}
        Change::Version(v) => std::fs::write(d.path().join("nodebin/version"), v).unwrap(),
        Change::EarlierOnPath => {
            node(d.path(), "early", "18.20.0");
        }
        Change::Shebang => {
            let other = node(d.path(), "other", "18.20.0");
            exe(&npm, &format!("#!{other}\nexec '{}' \"$@\"\n", t.install()));
        }
        Change::ProbePath(p) => probe_path = Some(p),
        Change::RelativePath => {}
    }
    let clock = clock_at(t0());
    let fetch = FixtureFetch::new();
    let node_exe = d.path().join("nodebin/node").to_string_lossy().into_owned();
    let out = match probe_path {
        Some(path) => {
            let t = ProbePathAs {
                node: node_exe,
                path,
            };
            run_batch(&ctx(&s, &t, &fetch, &*clock), &b).await
        }
        None => run_batch(&ctx(&s, &LocalTransport, &fetch, &*clock), &b).await,
    }
    .unwrap();
    let it = s.batch_item(&b, "i1").unwrap().unwrap();
    (
        out.state,
        it.state,
        it.detail,
        s.dispatch_count(&b, "i1.s1").unwrap(),
        t.log_lines(),
    )
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn unchanged_node_runs() {
    let (batch, item, d, dispatches, installs) = run(Change::Nothing).await;
    assert_eq!(
        (batch.as_str(), item.as_str()),
        ("completed", "verified_installed"),
        "{d:?}"
    );
    assert_eq!((dispatches, installs), (1, 1));
}

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn changed_node_stops_before_dispatch() {
    let (_, item, d, dispatches, installs) = run(Change::Version("22.0.0")).await;
    assert_eq!(item, "needs_decision");
    let d = d.unwrap();
    assert!(
        d.starts_with("Node changed since approval: Node 22.0.0 at")
            && d.contains("approved with 20.19.2"),
        "{d}"
    );
    assert_eq!((dispatches, installs), (0, 0));
}

/// Review P21-C2: the Node npm would run on is resolved again, so another
/// Node earlier on the frozen PATH, or a changed `#!` line, stops the item
/// even though the approved Node is unchanged.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn npm_rebound_to_another_node_stops_before_dispatch() {
    for change in [Change::EarlierOnPath, Change::Shebang] {
        let (_, item, d, dispatches, installs) = run(change).await;
        assert_eq!(item, "needs_decision");
        let d = d.unwrap();
        assert!(
            d.starts_with("Node changed since approval: npm now runs on"),
            "{d}"
        );
        assert_eq!((dispatches, installs), (0, 0));
    }
}

/// Snapshots carry the check; one without it encodes without the key.
#[test]
fn engine_is_part_of_the_snapshot_hash() {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let plain = item(
        "a",
        &t,
        "1.0.0",
        "1.1.0",
        vec![vec![t.install(), "1.1.0".into()]],
    );
    let b = approve(&s, vec![plain], t0(), 24);
    let (snap, sha) = s.load_snapshot(&b).unwrap().unwrap();
    let v = serde_json::to_value(&snap).unwrap();
    assert!(v["items"][0].get("engine").is_none());
    let mut with = snap.clone();
    with.items[0].engine = Some(EngineCheck {
        requirement: ">=20".into(),
        node_path: "/usr/bin/node".into(),
        node_version: "20.19.2".into(),
        probe: probe(vec!["/usr/bin/node".into(), "--version".into()]),
    });
    assert_ne!(ud_core::snapshot::snapshot_sha256(&with).unwrap(), sha);
}

/// Review P22-C4: the Node probe must report the approved path; none or
/// another stops the item.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn node_probe_path_must_be_the_approved_one() {
    for path in [None, Some("/usr/bin/node")] {
        let (_, item, d, dispatches, installs) = run(Change::ProbePath(path)).await;
        assert_eq!(item, "needs_decision", "{path:?}");
        let d = d.unwrap();
        assert!(
            d.starts_with("Node changed since approval: the Node probe ran"),
            "{d}"
        );
        assert_eq!((dispatches, installs), (0, 0));
    }
}

/// Review P22-C2: a frozen PATH with a relative entry stops the item.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn relative_path_entry_stops_before_dispatch() {
    let (_, item, d, dispatches, installs) = run(Change::RelativePath).await;
    assert_eq!(item, "needs_decision");
    assert!(d.unwrap().contains("relative or empty entry"));
    assert_eq!((dispatches, installs), (0, 0));
}
