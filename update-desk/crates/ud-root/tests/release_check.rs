//! The release check of the two static programs shipped beside the desk,
//! the root wrapper (`ud-root`) and the account helper (`ud-xfer`) (owner
//! decision 56; reviews P279 to P282). `scripts/release-check.sh` runs the
//! ignored test [`release_check`]; the rest of this file is its decoding of
//! Cargo's messages, with ordinary tests on fixtures.
//!
//! **What success means (review P282 A1).** The script's exit status 0
//! **and** its final line `release-check: ok` mean that, for each program,
//! a successful plain-release Cargo invocation in this run selected the
//! reported artifact; that exact artifact passed the defined static and
//! hook-signature checks (`release_build_is_static_and_hook_free` in the
//! program's `tests/release.rs`); and no later operation of the check that
//! could modify it ran before exit. A corresponding hook-enabled artifact
//! passed its marker check (`release_build_with_hooks_holds_the_marker`)
//! in this run. Qualifications:
//! - Cargo may reuse its cache: a successful build invocation, not
//!   necessarily a new compilation.
//! - "No later operation" means no later potentially modifying operation:
//!   every build of this check (both programs' hook and plain builds, and
//!   both scanner test builds) finishes before the first check runs, and
//!   the checks run the scanner test programs directly, which only read.
//! - The marker check establishes that the marker is detectable for the
//!   selected build configuration; it does not prove that arbitrary
//!   unmarked hooks would be found. "Static and hook-free" means the ELF
//!   checks and the known signatures of the release tests, on the trusted
//!   source and feature configuration.
//!
//! **After any failure or interruption** the release paths are unspecified
//! and must not be shipped on that run's authority (A2): they may hold a
//! hook-enabled build from before, nothing, or an incomplete replacement.
//!
//! **Hygiene, not a guarantee (A3).** Hook builds use a separate
//! target-directory setting (`--target-dir <target>/ud-release-check-hooks`);
//! physical isolation is not guaranteed. The hook and plain builds
//! otherwise use the same effective target and release configuration, and
//! the check refuses a pair whose reported profiles differ, or whose
//! features differ other than by `test-hooks`.
//!
//! **Scope (A4).** The check assumes trusted Cargo, compiler, linker, build
//! scripts and test execution; stable source and configuration during the
//! run; and no independent process modifying its inputs or output trees.
//! It does not defend against maliciously prepared trees or tools that
//! falsify build or check results. Default output paths, a relative or
//! absolute `CARGO_TARGET_DIR`, `build.target-dir` and a single target
//! triple are supported; several targets are refused (more than one
//! artifact).
//!
//! **Decoding (A5).** Every line Cargo writes to standard output with
//! `--message-format=json-render-diagnostics` must be a JSON object (its
//! human diagnostics go to standard error); one that is not fails the
//! check. Exactly one `compiler-artifact` message must name the workspace
//! package (by its package id from `cargo metadata`), the binary target of
//! the program's name, and a release, non-test profile; none, several, or
//! one without an absolute `executable` fails. The decoded path is given
//! unchanged to the scanner program, as `UD_RELEASE_ARTIFACT` in its
//! environment, overriding any value there. The decoder is `serde_json`, a
//! dependency of this crate; nothing new is needed on the host. Each check
//! must run exactly its one test and pass it; a run of no test fails.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const PROGRAMS: [&str; 2] = ["ud-root", "ud-xfer"];
const HOOKS_FEATURE: &str = "test-hooks";
const MARKER_CHECK: &str = "release_build_with_hooks_holds_the_marker";
const RELEASE_CHECK: &str = "release_build_is_static_and_hook_free";

/// Cargo's standard output, one JSON object per non-empty line.
fn decode(stdout: &str) -> Result<Vec<Value>, String> {
    stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(n, l)| match serde_json::from_str::<Value>(l) {
            Ok(v) if v.is_object() && v.get("reason").is_some_and(Value::is_string) => Ok(v),
            Ok(_) => Err(format!("message {} is not a Cargo message: {l}", n + 1)),
            Err(e) => Err(format!("message {} is not JSON ({e}): {l}", n + 1)),
        })
        .collect()
}

/// The target directory and the package ids of the programs, from
/// `cargo metadata --format-version 1 --no-deps`.
fn workspace(metadata: &str) -> Result<(PathBuf, Vec<(String, String)>), String> {
    let v: Value =
        serde_json::from_str(metadata).map_err(|e| format!("cargo metadata is not JSON: {e}"))?;
    let target = v["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("cargo metadata names no absolute target directory")?;
    let members: BTreeSet<&str> = v["workspace_members"]
        .as_array()
        .ok_or("cargo metadata lists no workspace members")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut ids = Vec::new();
    for p in PROGRAMS {
        let found: Vec<&str> = v["packages"]
            .as_array()
            .ok_or("cargo metadata lists no packages")?
            .iter()
            .filter(|k| k["name"] == p)
            .filter_map(|k| k["id"].as_str())
            .filter(|id| members.contains(id))
            .collect();
        match found[..] {
            [id] => ids.push((p.to_owned(), id.to_owned())),
            _ => return Err(format!("{} workspace packages are named {p}", found.len())),
        }
    }
    Ok((target, ids))
}

/// A selected artifact: its path, profile and features as Cargo reported.
#[derive(Debug, Clone, PartialEq)]
struct Artifact {
    path: PathBuf,
    profile: Value,
    features: BTreeSet<String>,
}

/// The one artifact of `messages` for the package `id`'s target `name` of
/// kind `kind` (`bin` or `test`), with a test profile or not (`test`).
fn select(
    messages: &[Value],
    id: &str,
    kind: &str,
    name: &str,
    test: bool,
) -> Result<Artifact, String> {
    let found: Vec<&Value> = messages
        .iter()
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter(|m| m["package_id"] == id)
        .filter(|m| m["target"]["name"] == name)
        .filter(|m| {
            m["target"]["kind"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k == kind))
        })
        .filter(|m| m["profile"]["test"] == test)
        .collect();
    let [m] = found[..] else {
        return Err(format!(
            "Cargo reported {} artifacts for {kind} target {name} of {id}; exactly one is needed",
            found.len()
        ));
    };
    let path = m["executable"]
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("the artifact of {name} has no absolute executable path: {m}"))?;
    let features = m["features"]
        .as_array()
        .ok_or_else(|| format!("the artifact of {name} lists no features"))?
        .iter()
        .map(|f| {
            f.as_str()
                .map(str::to_owned)
                .ok_or("a feature is not a string")
        })
        .collect::<Result<_, _>>()?;
    Ok(Artifact {
        path,
        profile: m["profile"].clone(),
        features,
    })
}

/// The release binary of a build: not a test profile, without debug
/// assertions, with the hooks feature exactly when `hooks`.
fn release_binary(
    messages: &[Value],
    id: &str,
    bin: &str,
    hooks: bool,
) -> Result<Artifact, String> {
    let a = select(messages, id, "bin", bin, false)?;
    if a.profile["debug_assertions"] != false {
        return Err(format!(
            "{bin}'s artifact is not a release build: {}",
            a.profile
        ));
    }
    if a.features.contains(HOOKS_FEATURE) != hooks {
        return Err(format!(
            "{bin}'s artifact has features {:?}; `{HOOKS_FEATURE}` must be {}",
            a.features,
            if hooks { "on" } else { "off" }
        ));
    }
    Ok(a)
}

/// The hook and plain builds differ only by the hooks feature (and their
/// output directories).
fn same_configuration(hooked: &Artifact, plain: &Artifact) -> Result<(), String> {
    if hooked.profile != plain.profile {
        return Err(format!(
            "the hook and plain builds have different profiles: {} and {}",
            hooked.profile, plain.profile
        ));
    }
    let mut h = hooked.features.clone();
    h.remove(HOOKS_FEATURE);
    if h != plain.features {
        return Err(format!(
            "the hook and plain builds have other different features: {h:?} and {:?}",
            plain.features
        ));
    }
    Ok(())
}

/// Whether a test program's output shows that it ran exactly the test
/// `name`, and that it passed.
fn ran_exactly(stdout: &str, name: &str) -> Result<(), String> {
    let ok = format!("test {name} ... ok");
    let ran = stdout
        .lines()
        .filter(|l| l.starts_with("test ") && l.contains(" ... "))
        .count();
    if ran == 1
        && stdout.lines().any(|l| l == ok)
        && stdout
            .lines()
            .any(|l| l.starts_with("test result: ok. 1 passed; 0 failed"))
    {
        Ok(())
    } else {
        Err(format!(
            "{name} did not run exactly once and pass:\n{stdout}"
        ))
    }
}

/// The workspace root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs Cargo with `args` in the workspace, its standard output captured
/// for decoding and its standard error (the human diagnostics) passed on.
fn cargo(args: &[&str]) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO")
        .ok_or("CARGO is not set: run this through `cargo test` (scripts/release-check.sh)")?;
    let out = Command::new(&cargo)
        .args(args)
        .current_dir(root())
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo {} failed ({})", args.join(" "), out.status));
    }
    String::from_utf8(out.stdout).map_err(|_| "cargo's output is not UTF-8".to_owned())
}

/// A static release build of `bin`, with `extra` arguments.
fn build(id: &str, bin: &str, hooks: bool, extra: &[&str]) -> Result<Artifact, String> {
    let mut args = vec![
        "rustc",
        "--release",
        "--locked",
        "-p",
        bin,
        "--bin",
        bin,
        "--message-format=json-render-diagnostics",
    ];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--", "-C", "target-feature=+crt-static"]);
    release_binary(&decode(&cargo(&args)?)?, id, bin, hooks)
}

/// Runs the scanner program `exe` on `artifact`: exactly the test `name`.
fn check(exe: &Path, artifact: &Path, name: &str) -> Result<(), String> {
    let out = Command::new(exe)
        .args(["--ignored", "--exact", name, "--test-threads", "1"])
        .env("UD_RELEASE_ARTIFACT", artifact)
        .current_dir(root())
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("running {}: {e}", exe.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return Err(format!(
            "{name} failed on {} ({}):\n{stdout}",
            artifact.display(),
            out.status
        ));
    }
    ran_exactly(&stdout, name)
}

fn run_check() -> Result<(), String> {
    let (target, ids) = workspace(&cargo(&[
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
        "--locked",
    ])?)?;
    let hooks_dir = target.join("ud-release-check-hooks");
    let hooks_dir = hooks_dir
        .to_str()
        .ok_or("the target directory is not UTF-8")?;
    // Every build first: nothing that could write runs after a check.
    let mut hooked = Vec::new();
    for (bin, id) in &ids {
        println!("== {bin}: the build with the test hooks");
        let a = build(
            id,
            bin,
            true,
            &["--features", HOOKS_FEATURE, "--target-dir", hooks_dir],
        )?;
        println!("   {}", a.path.display());
        hooked.push(a);
    }
    let mut scanners = Vec::new();
    for (bin, id) in &ids {
        println!("== {bin}: the release tests' program");
        let messages = decode(&cargo(&[
            "test",
            "--no-run",
            "--locked",
            "-p",
            bin,
            "--test",
            "release",
            "--message-format=json-render-diagnostics",
        ])?)?;
        let t = select(&messages, id, "test", "release", true)?;
        println!("   {}", t.path.display());
        scanners.push(t.path);
    }
    let mut plain = Vec::new();
    for ((bin, id), h) in ids.iter().zip(&hooked) {
        println!("== {bin}: the plain release");
        let a = build(id, bin, false, &[])?;
        println!("   {}", a.path.display());
        same_configuration(h, &a)?;
        plain.push(a);
    }
    // Then the checks, which only read: the marker controls, then the
    // final scans of both programs.
    for (((bin, _), h), exe) in ids.iter().zip(&hooked).zip(&scanners) {
        println!("== {bin}: {MARKER_CHECK}");
        check(exe, &h.path, MARKER_CHECK)?;
    }
    for (((bin, _), a), exe) in ids.iter().zip(&plain).zip(&scanners) {
        println!("== {bin}: {RELEASE_CHECK}");
        check(exe, &a.path, RELEASE_CHECK)?;
    }
    println!("== both releases passed their checks");
    Ok(())
}

/// The release check (see the module's comment). It builds through Cargo
/// itself, so it runs only through `scripts/release-check.sh` (or
/// `cargo test -p ud-root --test release_check -- --ignored --exact
/// release_check --nocapture`).
#[test]
#[ignore = "builds both static releases; run by scripts/release-check.sh"]
fn release_check() {
    if let Err(e) = run_check() {
        panic!("release check failed: {e}");
    }
}

// --- the decoding, on fixtures ------------------------------------------------

const ROOT_ID: &str = "path+file:///ws/crates/ud-root#0.1.0";
const OTHER_ID: &str = "path+file:///elsewhere/ud-root#0.1.0";

fn bin_message(id: &str, path: &str, features: &[&str], profile_test: bool) -> String {
    serde_json::json!({
        "reason": "compiler-artifact",
        "package_id": id,
        "target": { "kind": ["bin"], "name": "ud-root" },
        "profile": { "opt_level": "3", "debug_assertions": false, "test": profile_test },
        "features": features,
        "executable": path,
        "fresh": true,
    })
    .to_string()
}

fn lib_message() -> String {
    serde_json::json!({
        "reason": "compiler-artifact",
        "package_id": "registry+https://x#libc@0.2.0",
        "target": { "kind": ["lib"], "name": "libc" },
        "profile": { "opt_level": "3", "debug_assertions": false, "test": false },
        "features": [],
        "executable": null,
    })
    .to_string()
}

#[test]
fn the_release_artifact_is_selected_by_package_target_and_profile() {
    let stream = [
        lib_message(),
        bin_message(OTHER_ID, "/elsewhere/target/release/ud-root", &[], false),
        bin_message(ROOT_ID, "/t/release/deps/ud-root-test", &[], true),
        bin_message(
            ROOT_ID,
            "/t/x86_64-unknown-linux-gnu/release/ud-root",
            &[],
            false,
        ),
        r#"{"reason":"build-finished","success":true}"#.to_owned(),
    ]
    .join("\n");
    let a = release_binary(&decode(&stream).unwrap(), ROOT_ID, "ud-root", false).unwrap();
    assert_eq!(
        a.path,
        Path::new("/t/x86_64-unknown-linux-gnu/release/ud-root")
    );
}

#[test]
fn several_or_no_release_artifacts_are_refused() {
    // Two targets (`build.target` with two triples) give two artifacts.
    let two = [
        bin_message(
            ROOT_ID,
            "/t/x86_64-unknown-linux-gnu/release/ud-root",
            &[],
            false,
        ),
        bin_message(
            ROOT_ID,
            "/t/aarch64-unknown-linux-gnu/release/ud-root",
            &[],
            false,
        ),
    ]
    .join("\n");
    let e = release_binary(&decode(&two).unwrap(), ROOT_ID, "ud-root", false).unwrap_err();
    assert!(e.contains("2 artifacts"), "{e}");
    // A basename alone is not enough: another package's ud-root.
    let other = bin_message(OTHER_ID, "/elsewhere/release/ud-root", &[], false);
    let e = release_binary(&decode(&other).unwrap(), ROOT_ID, "ud-root", false).unwrap_err();
    assert!(e.contains("0 artifacts"), "{e}");
    assert!(release_binary(&decode(&lib_message()).unwrap(), ROOT_ID, "ud-root", false).is_err());
}

#[test]
fn a_malformed_report_is_refused() {
    for bad in [
        "   Compiling ud-root v0.1.0".to_owned(),
        "{\"reason\":\"compiler-artifact\"".to_owned(),
        "[1, 2]".to_owned(),
        "{\"no_reason\":true}".to_owned(),
        format!(
            "{}\nwarning: a human line on the JSON stream",
            lib_message()
        ),
    ] {
        assert!(decode(&bad).is_err(), "{bad}");
    }
    // An unusable executable.
    for path in [serde_json::Value::Null, "release/ud-root".into(), 7.into()] {
        let mut m: Value = serde_json::from_str(&bin_message(ROOT_ID, "/x", &[], false)).unwrap();
        m["executable"] = path.clone();
        let e = release_binary(&[m], ROOT_ID, "ud-root", false).unwrap_err();
        assert!(e.contains("no absolute executable"), "{path}: {e}");
    }
}

#[test]
fn hook_and_plain_builds_must_match_but_for_the_hooks() {
    let msgs = |features: &[&str]| {
        decode(&bin_message(ROOT_ID, "/t/release/ud-root", features, false)).unwrap()
    };
    let hooked = release_binary(&msgs(&["test-hooks"]), ROOT_ID, "ud-root", true).unwrap();
    let plain = release_binary(&msgs(&[]), ROOT_ID, "ud-root", false).unwrap();
    same_configuration(&hooked, &plain).unwrap();
    // The hooks feature where it must not be, or missing where it must.
    assert!(release_binary(&msgs(&["test-hooks"]), ROOT_ID, "ud-root", false).is_err());
    assert!(release_binary(&msgs(&[]), ROOT_ID, "ud-root", true).is_err());
    // Another feature, or another profile.
    let other = release_binary(&msgs(&["extra"]), ROOT_ID, "ud-root", false).unwrap();
    assert!(same_configuration(&hooked, &other).is_err());
    let mut debug = plain.clone();
    debug.profile["opt_level"] = "0".into();
    assert!(same_configuration(&hooked, &debug).is_err());
    let mut asserts = msgs(&[]);
    asserts[0]["profile"]["debug_assertions"] = true.into();
    assert!(release_binary(&asserts, ROOT_ID, "ud-root", false).is_err());
}

#[test]
fn a_check_must_run_its_one_test_and_pass() {
    let name = RELEASE_CHECK;
    let passed = format!(
        "\nrunning 1 test\ntest {name} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; \
         0 measured; 9 filtered out; finished in 0.01s\n"
    );
    ran_exactly(&passed, name).unwrap();
    let none = "\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; \
                10 filtered out; finished in 0.00s\n";
    assert!(
        ran_exactly(none, name).is_err(),
        "a filter that selected nothing"
    );
    let failed = format!(
        "\nrunning 1 test\ntest {name} ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed;\n"
    );
    assert!(ran_exactly(&failed, name).is_err());
    let another = passed.replace(name, MARKER_CHECK);
    assert!(ran_exactly(&another, name).is_err(), "another test");
}

#[test]
fn the_workspace_names_one_package_per_program() {
    let meta = |packages: Value| {
        serde_json::json!({
            "packages": packages,
            "workspace_members": [ROOT_ID, "path+file:///ws/crates/ud-xfer#0.1.0"],
            "target_directory": "/ws/target",
        })
        .to_string()
    };
    let ok = meta(serde_json::json!([
        { "name": "ud-root", "id": ROOT_ID },
        { "name": "ud-xfer", "id": "path+file:///ws/crates/ud-xfer#0.1.0" },
    ]));
    let (target, ids) = workspace(&ok).unwrap();
    assert_eq!(target, Path::new("/ws/target"));
    assert_eq!(ids[0], ("ud-root".to_owned(), ROOT_ID.to_owned()));
    let missing = meta(serde_json::json!([{ "name": "ud-root", "id": ROOT_ID }]));
    assert!(workspace(&missing).is_err());
    assert!(workspace("not json").is_err());
    let relative = ok.replace("\"/ws/target\"", "\"target\"");
    assert!(workspace(&relative).is_err());
}
