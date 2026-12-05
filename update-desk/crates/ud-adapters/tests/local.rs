//! proc: real child processes from temp-dir scripts.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use ud_adapters::probes::{ProbeOutcome, probe_installed};
use ud_adapters::transport::{FixedEnv, LocalTransport, Transport, TransportError};
use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::templates::{CustomCommand, ProbeRegistry, Template};

#[path = "../../../tests/support/skip.rs"]
mod skip;

/// Whether `/usr/bin/python3`, which the test runs, is installed. Owner
/// decision 56: without it the test **fails**, unless its skip variable
/// (`skip::PYTHON`) is exactly `1`; then `false`, after the shared `SKIPPED`
/// line.
fn python3_or_skip() -> bool {
    if Path::new("/usr/bin/python3").exists() {
        return true;
    }
    skip::or_fail(
        skip::PYTHON,
        "the whole test",
        "/usr/bin/python3 is not installed",
    );
    false
}

/// Writes an executable without this process ever holding a write handle to
/// it: a concurrently forked test child could otherwise inherit that handle
/// and make exec fail with ETXTBSY.
fn write_executable(path: &Path, content: &str) {
    let src = path.with_extension("src");
    fs::write(&src, content).unwrap();
    let _ = fs::remove_file(path);
    let ok = std::process::Command::new("/bin/cp")
        .arg(&src)
        .arg(path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    write_executable(&p, &format!("#!/bin/sh\n{body}\n"));
    p.to_string_lossy().into_owned()
}

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

fn env_with(dir: &Path) -> FixedEnv {
    FixedEnv {
        path: format!("{}:/usr/bin:/bin", dir.display()),
        lang: "C.UTF-8".into(),
        home: Some(dir.to_string_lossy().into_owned()),
    }
}

fn custom(argv: &[&str]) -> Template {
    Template::Custom(
        CustomCommand::with_parser(
            argv.iter().map(|s| s.to_string()).collect(),
            Some("owner"),
            Some("2026-10-22T10:00:00Z"),
            Some(r"^demo-tool (\S+)"),
        )
        .unwrap(),
    )
}

async fn probe(t: &Template, env: &FixedEnv) -> ProbeOutcome {
    probe_installed(
        &local(),
        t,
        &ProbeRegistry::builtin(),
        &LocalTransport,
        env,
        Duration::from_secs(2),
    )
    .await
}

#[tokio::test]
async fn command_probe_parses_version() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tool = script(dir.path(), "demo-tool", "echo 'demo-tool 1.4.2 (build 7)'");
    let out = probe(&custom(&[&tool, "--version"]), &env_with(dir.path())).await;
    assert_eq!(out.state, ObsState::Verified);
    assert_eq!(out.version.as_deref(), Some("1.4.2"));
    assert_eq!(out.observed_path.as_deref(), Some(tool.as_str()));
}

#[tokio::test]
async fn registry_program_resolved_through_fixed_path() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    // A fake `node` first on the fixed PATH stands in for the real one.
    let node = script(dir.path(), "node", "echo v22.19.0");
    let t = Template::RegistryVersion {
        program: "node".into(),
        path: None,
    };
    let out = probe(&t, &env_with(dir.path())).await;
    assert_eq!(out.state, ObsState::Verified);
    assert_eq!(out.version.as_deref(), Some("22.19.0"));
    assert_eq!(out.observed_path.as_deref(), Some(node.as_str()));
}

#[tokio::test]
async fn npm_listing_is_metadata_only() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    script(
        dir.path(),
        "npm",
        r#"echo '{"dependencies":{"@example/cli":{"version":"3.4.1"}}}'"#,
    );
    let t = Template::NpmGlobalVersion {
        package: "@example/cli".into(),
    };
    let out = probe(&t, &env_with(dir.path())).await;
    assert_eq!(out.state, ObsState::MetadataOnly);
    assert_eq!(out.version.as_deref(), Some("3.4.1"));
}

#[tokio::test]
async fn probe_timeout_is_offline() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    // The grandchild `sleep` keeps the pipe open unless the whole process
    // group is killed.
    let tool = script(
        dir.path(),
        "demo-tool",
        "sleep 30 &\nsleep 30\necho demo-tool 1.0",
    );
    let start = Instant::now();
    let out = probe(&custom(&[&tool]), &env_with(dir.path())).await;
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(out.state, ObsState::Offline);
    assert_eq!(out.error_class.as_deref(), Some("timeout"));
}

#[tokio::test]
async fn permission_denied_is_access_denied() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tool = script(dir.path(), "demo-tool", "echo demo-tool 1.0");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o644)).unwrap();
    let out = probe(&custom(&[&tool]), &env_with(dir.path())).await;
    assert_eq!(out.state, ObsState::AccessDenied);
    // A program that prints "Permission denied" and fails is access denied too.
    let tool2 = script(
        dir.path(),
        "demo-tool2",
        "echo 'demo-tool2: /var/lib/x: Permission denied' >&2\nexit 2",
    );
    let out = probe(&custom(&[&tool2]), &env_with(dir.path())).await;
    assert_eq!(out.state, ObsState::AccessDenied);
}

#[tokio::test]
async fn missing_program_is_unknown_not_found() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let t = Template::RegistryVersion {
        program: "git".into(),
        path: None,
    };
    let env = FixedEnv {
        path: dir.path().to_string_lossy().into_owned(),
        lang: "C.UTF-8".into(),
        home: None,
    };
    let out = probe(&t, &env).await;
    assert_eq!(out.state, ObsState::Unknown);
    assert_eq!(out.error_class.as_deref(), Some("not_found"));
}

#[tokio::test]
async fn probe_env_is_cleared() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tool = script(dir.path(), "demo-tool", "env | sort");
    let out = LocalTransport
        .run(
            &local(),
            &[tool],
            &env_with(dir.path()),
            1 << 20,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    let mut names: Vec<&str> = out
        .stdout
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    names.sort_unstable();
    // `sh` itself adds PWD (and some shells SHLVL/_); nothing from the parent.
    let allowed = ["HOME", "LANG", "PATH", "PWD", "SHLVL", "_", "OLDPWD"];
    for n in &names {
        assert!(allowed.contains(n), "unexpected variable {n} in {names:?}");
    }
    assert!(names.contains(&"PATH") && names.contains(&"LANG") && names.contains(&"HOME"));
    // The test process itself has variables (CARGO_*, …) that must not leak.
    assert!(std::env::vars().any(|(k, _)| k.starts_with("CARGO")));
}

#[tokio::test]
async fn output_over_limit_is_refused() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tool = script(
        dir.path(),
        "demo-tool",
        "head -c 200000 /dev/zero | tr '\\0' a",
    );
    let err = LocalTransport
        .run(
            &local(),
            &[tool],
            &env_with(dir.path()),
            4096,
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, TransportError::OutputTooLarge), "{err:?}");
}

#[tokio::test]
async fn local_transport_refuses_ssh_destination() {
    let h = HostSpec::ssh("demo-remote", "x", "deploy", "demo.example", None, None).unwrap();
    let err = LocalTransport
        .run(
            &h,
            &["true".into()],
            &FixedEnv::standard(None),
            1024,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, TransportError::Refused(_)));
}

// --- Minor 3: the timeout kills the whole process group ---

#[tokio::test]
async fn timeout_kills_descendants() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let pidfile = dir.path().join("grandchild.pid");
    let tool = script(
        dir.path(),
        "demo-tool",
        &format!(
            "sleep 30 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nsleep 30",
            pidfile.display()
        ),
    );
    let out = probe(&custom(&[&tool]), &env_with(dir.path())).await;
    assert_eq!(out.error_class.as_deref(), Some("timeout"));
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Gone (or a zombie awaiting reaping) shortly after the timeout.
    let alive = |pid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| !s.split_whitespace().nth(2).is_some_and(|st| st == "Z"))
            .unwrap_or(false)
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive(pid);
    if survived {
        let _ = std::process::Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .status();
    }
    assert!(!survived, "grandchild {pid} survived the timeout");
}

#[tokio::test]
async fn a_call_its_caller_stops_awaiting_kills_its_descendants() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let pidfile = dir.path().join("grandchild.pid");
    let tool = script(
        dir.path(),
        "demo-tool",
        &format!(
            "sleep 30 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nsleep 30",
            pidfile.display()
        ),
    );
    let env = env_with(dir.path());
    let (host, argv) = (local(), [tool]);
    let call = LocalTransport.run(&host, &argv, &env, 4096, Duration::from_secs(60));
    let cut = tokio::time::timeout(Duration::from_secs(2), call).await;
    assert!(cut.is_err(), "{cut:?}");
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = |pid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| !s.split_whitespace().nth(2).is_some_and(|st| st == "Z"))
            .unwrap_or(false)
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive(pid);
    if survived {
        let _ = std::process::Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .status();
    }
    assert!(!survived, "grandchild {pid} survived its caller");
}

// --- Astra P1-D2: commands never start in the account's home ---

#[tokio::test]
async fn commands_run_from_root_not_home() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tool = script(dir.path(), "demo-tool", "pwd");
    let out = LocalTransport
        .run(
            &local(),
            &[tool],
            &env_with(dir.path()),
            1 << 20,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(out.stdout.trim(), "/");
}

#[tokio::test]
async fn python_module_in_home_is_not_imported() {
    if !python3_or_skip() {
        return;
    }
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let marker = dir.path().join("imported");
    fs::write(
        dir.path().join("demo_udpi_mod.py"),
        format!("open({:?}, 'w').write('x')\n", marker.to_string_lossy()),
    )
    .unwrap();
    let _ = LocalTransport
        .run(
            &local(),
            &["python3".into(), "-m".into(), "demo_udpi_mod".into()],
            &env_with(dir.path()),
            1 << 20,
            Duration::from_secs(10),
        )
        .await;
    assert!(
        !marker.exists(),
        "module from the home directory was imported"
    );
}

// --- Python package versions come from the host's normal Python (owner
// decision 14; reviews P2 to P8) ---

fn home_env(home: &Path) -> FixedEnv {
    FixedEnv::standard(Some(&home.to_string_lossy()))
}

fn python_version() -> String {
    let out = std::process::Command::new("/usr/bin/python3")
        .args([
            "-I",
            "-c",
            "import sys;print('%d.%d' % sys.version_info[:2])",
        ])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn user_site(home: &Path) -> std::path::PathBuf {
    let site = home.join(format!(
        ".local/lib/python{}/site-packages",
        python_version()
    ));
    fs::create_dir_all(&site).unwrap();
    site
}

fn dist_info(site: &Path, dir: &str, name: &str, version: &str) {
    fs::create_dir_all(site.join(dir)).unwrap();
    fs::write(
        site.join(dir).join("METADATA"),
        format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"),
    )
    .unwrap();
}

async fn pip_list(env: &FixedEnv) -> ud_adapters::discovery::Discovered {
    ud_adapters::discovery::discover(
        &local(),
        true,
        ud_adapters::discovery::DiscoveryTemplate::PipList,
        &LocalTransport,
        env,
        Duration::from_secs(20),
        None,
    )
    .await
    .unwrap()
}

async fn pip_version(env: &FixedEnv, package: &str) -> ProbeOutcome {
    let t = Template::from_table(
        toml::from_str(&format!(
            "template = \"pip_version\"\npackage = \"{package}\""
        ))
        .unwrap(),
        &ProbeRegistry::builtin(),
    )
    .unwrap();
    probe(&t, env).await
}

/// A venv at `dir` with `include-system-site-packages` as given (`None`
/// omits the key); returns its environment (with `home` as HOME) and its
/// site-packages directory.
fn venv_env(dir: &Path, home: &Path, include_system: bool) -> (FixedEnv, std::path::PathBuf) {
    venv_env_with(dir, home, Some(include_system), false)
}

fn venv_env_with(
    dir: &Path,
    home: &Path,
    include_system: Option<bool>,
    cfg_in_bin: bool,
) -> (FixedEnv, std::path::PathBuf) {
    fs::create_dir_all(dir.join("bin")).unwrap();
    std::os::unix::fs::symlink("/usr/bin/python3", dir.join("bin/python3")).unwrap();
    let mut cfg = "home = /usr/bin\n".to_owned();
    if let Some(i) = include_system {
        cfg.push_str(&format!("include-system-site-packages = {i}\n"));
    }
    let at = if cfg_in_bin {
        dir.join("bin")
    } else {
        dir.to_owned()
    };
    fs::write(at.join("pyvenv.cfg"), cfg).unwrap();
    let site = dir.join(format!("lib/python{}/site-packages", python_version()));
    fs::create_dir_all(&site).unwrap();
    let env = FixedEnv {
        path: format!("{}/bin:/usr/bin:/bin", dir.display()),
        lang: "C.UTF-8".into(),
        home: Some(home.to_string_lossy().into_owned()),
    };
    (env, site)
}

/// Runs `importlib.metadata.version(name)` under a normal start-up of the
/// venv's interpreter.
fn normal_python_version(venv: &Path, env: &FixedEnv, home: &Path, name: &str) -> Option<String> {
    let out = std::process::Command::new(venv.join("bin/python3"))
        .args([
            "-c",
            "import importlib.metadata as m,sys;print(m.version(sys.argv[1]))",
            name,
        ])
        .env_clear()
        .env("PATH", &env.path)
        .env("HOME", home)
        .current_dir("/")
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
}

/// The venv layouts normal Python accepts give the same answer through the
/// application as through a normal Python start-up (review P5-C1, P5-C3).
#[tokio::test]
async fn venv_layouts_match_normal_python() {
    if !python3_or_skip() {
        return;
    }
    for (include, in_bin) in [
        (Some(true), false),
        (Some(false), false),
        (None, false),
        (Some(true), true),
    ] {
        let (venv, home) = (
            tempfile::Builder::new()
                .permissions(
                    <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
                )
                .tempdir()
                .unwrap(),
            tempfile::Builder::new()
                .permissions(
                    <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
                )
                .tempdir()
                .unwrap(),
        );
        let (env, site) = venv_env_with(venv.path(), home.path(), include, in_bin);
        dist_info(&site, "demo_pkg-2.0.dist-info", "demo-pkg", "2.0");
        // A decoy where a wrong prefix (`bin/`) would look.
        let decoy = venv
            .path()
            .join(format!("bin/lib/python{}/site-packages", python_version()));
        fs::create_dir_all(&decoy).unwrap();
        dist_info(&decoy, "demo_pkg-9.0.dist-info", "demo-pkg", "9.0");
        dist_info(
            &user_site(home.path()),
            "demo_pkg-1.0.dist-info",
            "demo-pkg",
            "1.0",
        );
        dist_info(
            &user_site(home.path()),
            "user_only-1.0.dist-info",
            "user-only",
            "1.0",
        );
        // Debian's extra venv directory, when the platform uses it.
        let local = venv.path().join(format!(
            "local/lib/python{}/dist-packages",
            python_version()
        ));
        fs::create_dir_all(&local).unwrap();
        dist_info(&local, "local_only-3.0.dist-info", "local-only", "3.0");
        for name in ["demo-pkg", "user-only", "local-only"] {
            let normal = std::process::Command::new(venv.path().join("bin/python3"))
                .args([
                    "-c",
                    "import importlib.metadata as m,sys;print(m.version(sys.argv[1]))",
                    name,
                ])
                .env_clear()
                .env("PATH", &env.path)
                .env("HOME", home.path())
                .current_dir("/")
                .output()
                .unwrap();
            let normal = normal
                .status
                .success()
                .then(|| String::from_utf8(normal.stdout).unwrap().trim().to_owned());
            let ours = pip_version(&env, name).await.version;
            assert_eq!(
                ours, normal,
                "{name} with include={include:?}, cfg in bin={in_bin}"
            );
        }
    }
}

#[tokio::test]
async fn flat_egg_info_and_misnamed_entries_select_consistently() {
    if !python3_or_skip() {
        return;
    }
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    fs::write(
        site.join("flat-pkg.egg-info"),
        "Metadata-Version: 1.1\nName: flat-pkg\nVersion: 1.2.3\n",
    )
    .unwrap();
    // Two distributions declare demo-pkg; their file names disagree.
    dist_info(&site, "aaa-1.2.3.dist-info", "demo-pkg", "1.2.3");
    dist_info(&site, "demo_pkg-9.0.0.dist-info", "demo-pkg", "9.0.0");
    let env = home_env(home.path());
    let d = pip_list(&env).await;
    let found = |n: &str| {
        d.suggestions
            .iter()
            .find(|s| s.name == n)
            .and_then(|s| s.observed_version.clone())
    };
    for name in ["flat-pkg", "demo-pkg"] {
        let probe = pip_version(&env, name).await.version;
        assert!(probe.is_some(), "{name}: probe found nothing");
        assert_eq!(probe, found(name), "{name}: discovery and probe disagree");
    }
}

#[tokio::test]
async fn metadata_listing_is_capped() {
    if !python3_or_skip() {
        return;
    }
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    for i in 0..1100 {
        dist_info(
            &site,
            &format!("pkg{i:04}-1.0.dist-info"),
            &format!("pkg{i:04}"),
            "1.0",
        );
    }
    let d = pip_list(&home_env(home.path())).await;
    assert!(d.capped);
    assert!(d.suggestions.len() <= 1000);
    // The reader bounds its own output (one past the cap, so the caller
    // sees it was exceeded), before any output limit applies.
    let out = LocalTransport
        .run(
            &local(),
            &[
                "python3".into(),
                "-c".into(),
                ud_core::templates::PY_METADATA_CODE.into(),
                "list".into(),
            ],
            &home_env(home.path()),
            1 << 20,
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["entries"].as_array().map(Vec::len), Some(1000));
    assert_eq!(v["truncated"], true);
}

#[tokio::test]
async fn truncation_reported_when_listed_entries_are_invalid() {
    if !python3_or_skip() {
        return;
    }
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    // Names the suggestion validator refuses (a space), then a valid one.
    for i in 0..1001 {
        dist_info(
            &site,
            &format!("bad{i:04}-1.0.dist-info"),
            &format!("bad {i:04}"),
            "1.0",
        );
    }
    dist_info(&site, "zzz_ok-1.0.dist-info", "zzz-ok", "1.0");
    let d = pip_list(&home_env(home.path())).await;
    assert!(d.capped, "{d:?}");
}

#[tokio::test]
async fn package_names_canonicalized_consistently() {
    if !python3_or_skip() {
        return;
    }
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    dist_info(&site, "Demo.Pkg-1.2.3.dist-info", "Demo.Pkg", "1.2.3");
    dist_info(&site, "demo_pkg-9.0.0.dist-info", "demo_pkg", "9.0.0");
    let d = pip_list(&home_env(home.path())).await;
    let list = format!("{:?}", d.suggestions);
    assert_eq!(
        list.matches("1.2.3").count() + list.matches("9.0.0").count(),
        1,
        "{list}"
    );
    let o = pip_version(&home_env(home.path()), "demo-pkg").await;
    let v = o.version.clone().unwrap();
    assert!(
        list.contains(&v),
        "probe {v} disagrees with discovery {list}"
    );
}

/// A venv with demo-pkg 99.0 in `extra` (not on any path by itself) and
/// 1.0 in the user site; `setup` decides how `extra` might come first.
/// Returns (normal Python's answer, the probe's, discovery).
async fn hook_case(
    setup: impl Fn(&Path, &Path, &Path),
) -> (
    Option<String>,
    Option<String>,
    ud_adapters::discovery::Discovered,
) {
    let (venv, home) = (
        tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap(),
        tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap(),
    );
    let (env, site) = venv_env(venv.path(), home.path(), true);
    let extra = venv.path().join("extra");
    fs::create_dir_all(&extra).unwrap();
    dist_info(&extra, "demo_pkg-99.0.dist-info", "demo-pkg", "99.0");
    let user = user_site(home.path());
    dist_info(&user, "demo_pkg-1.0.dist-info", "demo-pkg", "1.0");
    setup(&site, &user, &extra);
    let normal = normal_python_version(venv.path(), &env, home.path(), "demo-pkg");
    let ours = pip_version(&env, "demo-pkg").await.version;
    let d = pip_list(&env).await;
    (normal, ours, d)
}

/// The probe and discovery report what the host's normal Python sees,
/// whatever start-up files, `.pth` lines or root layouts decide it (owner
/// decision 14). The fixtures are those of reviews P5 to P8.
#[tokio::test]
async fn python_reports_match_normal_python() {
    if !python3_or_skip() {
        return;
    }
    type Setup = fn(&Path, &Path, &Path);
    let cases: [(&str, Setup); 10] = [
        ("plain", |_, _, _| {}),
        ("pth path line", |site, _, extra| {
            fs::write(site.join("extra.pth"), format!("{}\n", extra.display())).unwrap();
        }),
        ("pth with BOM", |site, _, extra| {
            let mut b = vec![0xEF, 0xBB, 0xBF];
            b.extend_from_slice(format!("{}\n", extra.display()).as_bytes());
            fs::write(site.join("extra.pth"), b).unwrap();
        }),
        ("symlinked pth", |site, _, extra| {
            let real = site.join("real.pth.txt");
            fs::write(&real, format!("{}\n", extra.display())).unwrap();
            std::os::unix::fs::symlink(&real, site.join("extra.pth")).unwrap();
        }),
        ("long pth", |site, _, extra| {
            let mut s = "# comment line padding\n".repeat(3000);
            s.push_str(&format!("{}\n", extra.display()));
            fs::write(site.join("extra.pth"), s).unwrap();
        }),
        ("pth import line", |site, _, extra| {
            fs::write(
                site.join("hook.pth"),
                format!(
                    "import sys; sys.path.insert(0, {:?})\n",
                    extra.to_string_lossy()
                ),
            )
            .unwrap();
        }),
        ("usercustomize", |_, user, extra| {
            fs::write(
                user.join("usercustomize.py"),
                format!(
                    "import sys\nsys.path.insert(0, {:?})\n",
                    extra.to_string_lossy()
                ),
            )
            .unwrap();
        }),
        ("archive root", |site, _, extra| {
            let zip = extra.with_extension("zip");
            let ok = std::process::Command::new("/usr/bin/python3")
                .args([
                    "-I",
                    "-c",
                    "import zipfile,sys\nwith zipfile.ZipFile(sys.argv[1],'w') as z:\n z.writestr('demo_pkg-99.0.dist-info/METADATA','Name: demo-pkg\\nVersion: 99.0\\n')",
                ])
                .arg(&zip)
                .status()
                .unwrap()
                .success();
            assert!(ok);
            fs::write(site.join("extra.pth"), format!("{}\n", zip.display())).unwrap();
        }),
        ("unpacked egg", |site, _, extra| {
            let egg = extra.with_file_name("demo_pkg-99.0-py3.egg");
            fs::create_dir_all(egg.join("EGG-INFO")).unwrap();
            fs::write(
                egg.join("EGG-INFO/PKG-INFO"),
                "Metadata-Version: 1.1\nName: demo-pkg\nVersion: 99.0\n",
            )
            .unwrap();
            fs::write(site.join("egg.pth"), format!("{}\n", egg.display())).unwrap();
        }),
        ("upper-case suffix", |site, _, _| {
            fs::create_dir_all(site.join("demo_pkg-99.0.DIST-INFO")).unwrap();
            fs::write(
                site.join("demo_pkg-99.0.DIST-INFO/METADATA"),
                "Metadata-Version: 2.1\nName: demo-pkg\nVersion: 99.0\n",
            )
            .unwrap();
        }),
    ];
    for (case, setup) in cases {
        let (normal, ours, d) = hook_case(setup).await;
        assert!(normal.is_some(), "{case}: fixture");
        assert_eq!(ours, normal, "{case}");
        let listed = d.suggestions.iter().find(|s| s.name == "demo-pkg");
        assert_eq!(
            listed.and_then(|s| s.observed_version.clone()),
            ours,
            "{case}: discovery and probe disagree"
        );
    }
}

/// A distribution whose metadata cannot be read, ahead of the match, makes
/// the probe report nothing rather than a later copy; discovery keeps the
/// name without a version.
#[tokio::test]
async fn unreadable_metadata_before_the_match_fails_closed() {
    if !python3_or_skip() {
        return;
    }
    let (venv, home) = (
        tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap(),
        tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap(),
    );
    let (env, site) = venv_env(venv.path(), home.path(), true);
    dist_info(&site, "demo_pkg-99.0.dist-info", "demo-pkg", "99.0");
    dist_info(
        &user_site(home.path()),
        "demo_pkg-1.0.dist-info",
        "demo-pkg",
        "1.0",
    );
    let meta = site.join("demo_pkg-99.0.dist-info/METADATA");
    fs::set_permissions(&meta, fs::Permissions::from_mode(0o000)).unwrap();
    let o = pip_version(&env, "demo-pkg").await;
    let d = pip_list(&env).await;
    fs::set_permissions(&meta, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(o.version, None, "{o:?}");
    assert!(d.unreadable >= 1, "{d:?}");
    let listed = d.suggestions.iter().find(|s| s.name == "demo-pkg");
    assert_eq!(listed.and_then(|s| s.observed_version.clone()), None);
}

/// Memory is capped before metadata is read: a 1.5 GiB metadata file makes
/// that distribution unreadable instead of exhausting memory.
#[tokio::test]
async fn huge_metadata_hits_the_memory_cap() {
    if !python3_or_skip() {
        return;
    }
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    fs::create_dir_all(site.join("aaa_big-1.0.dist-info")).unwrap();
    let big = fs::File::create(site.join("aaa_big-1.0.dist-info/METADATA")).unwrap();
    big.set_len(3 << 29).unwrap();
    dist_info(&site, "zzz_ok-1.0.dist-info", "zzz-ok", "1.0");
    let started = Instant::now();
    let d = pip_list(&home_env(home.path())).await;
    assert!(d.unreadable >= 1, "{d:?}");
    assert_eq!(
        pip_version(&home_env(home.path()), "aaa-big").await.version,
        None
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}

// --- Astra P9-C1: the probe accepts only the reader's exact output ---

#[tokio::test]
async fn malformed_version_and_extra_output_are_rejected() {
    if !python3_or_skip() {
        return;
    }
    // A version value with whitespace is malformed in both modes.
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    dist_info(&site, "demo_pkg-1.0.dist-info", "demo-pkg", "1.0 invalid");
    let env = home_env(home.path());
    assert_eq!(pip_version(&env, "demo-pkg").await.version, None);
    let d = pip_list(&env).await;
    assert!(d.unreadable >= 1, "{d:?}");
    assert!(
        !d.suggestions
            .iter()
            .any(|s| s.name == "demo-pkg" && s.observed_version.is_some())
    );
    // A start-up file that prints its own `Version:` line must not be read
    // as the reader's answer.
    let home = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let site = user_site(home.path());
    dist_info(&site, "demo_pkg-1.0.dist-info", "demo-pkg", "1.0");
    fs::write(site.join("usercustomize.py"), "print('Version: 99.0')\n").unwrap();
    let env = home_env(home.path());
    let o = pip_version(&env, "demo-pkg").await;
    assert_eq!(o.version, None, "{o:?}");
    let listed = ud_adapters::discovery::discover(
        &local(),
        true,
        ud_adapters::discovery::DiscoveryTemplate::PipList,
        &LocalTransport,
        &env,
        Duration::from_secs(20),
        None,
    )
    .await;
    assert!(listed.is_err(), "{listed:?}");
}

// --- Astra P9-C2: the memory cap never raises an existing lower limit ---

/// Runs the reader's set-up (everything before it imports
/// `importlib.metadata`) after `pre`, and returns the soft address-space
/// limit it leaves in place.
fn soft_limit_after_setup(pre: &str) -> u64 {
    let code = ud_core::templates::PY_METADATA_CODE;
    let setup = &code[..code.find("import importlib.metadata").unwrap()];
    let script = format!(
        "{pre}\n{setup}\nimport resource\nprint(resource.getrlimit(resource.RLIMIT_AS)[0])\n"
    );
    let out = std::process::Command::new("/usr/bin/python3")
        .args(["-c", &script])
        .env_clear()
        .current_dir("/")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn memory_cap_never_raises_a_lower_limit() {
    if !python3_or_skip() {
        return;
    }
    assert_eq!(soft_limit_after_setup(""), 1 << 30);
    let lower = "import resource\nresource.setrlimit(resource.RLIMIT_AS, (256 << 20, resource.RLIM_INFINITY))";
    assert_eq!(soft_limit_after_setup(lower), 256 << 20);
}

/// Astra P346 should-fix 7: both `npm ls` reads write nothing into the home
/// of the login they run as. The fake `npm` writes what npm 9 writes on a
/// run: its debug log beside its cache unless `--logs-max=0`, and its update
/// check's stamp beside its cache whatever `--no-update-notifier` says,
/// unless that is somewhere it cannot write.
#[tokio::test]
async fn npm_ls_reads_write_nothing_into_the_logins_home() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let home = dir.path().join("home");
    script(
        dir.path(),
        "npm",
        &format!(
            "cache='{}/.npm/_cacache'; logs=10\n\
             for a in \"$@\"; do case \"$a\" in --cache=*) cache=\"${{a#--cache=}}\";; --logs-max=0) logs=0;; esac; done\n\
             d=$(dirname \"$cache\")\n\
             if [ \"$logs\" != 0 ]; then mkdir -p \"$d/_logs\" 2>/dev/null && touch \"$d/_logs/debug-0.log\" 2>/dev/null; fi\n\
             mkdir -p \"$d\" 2>/dev/null; touch \"$d/_update-notifier-last-checked\" 2>/dev/null\n\
             echo '{{\"dependencies\":{{\"@example/cli\":{{\"version\":\"3.4.1\"}}}}}}'\n",
            home.display()
        ),
    );
    let t = Template::NpmGlobalVersion {
        package: "@example/cli".into(),
    };
    let out = probe(&t, &env_with(dir.path())).await;
    assert_eq!(out.version.as_deref(), Some("3.4.1"));
    assert!(
        !home.exists(),
        "{:?}",
        std::fs::read_dir(&home).map(|d| d.count())
    );
    let listing = ud_adapters::discovery::DiscoveryTemplate::NpmGlobalList
        .argv()
        .unwrap();
    for f in ud_core::templates::NPM_NO_WRITE {
        assert!(listing.iter().any(|a| a == f), "{listing:?}");
    }
}
