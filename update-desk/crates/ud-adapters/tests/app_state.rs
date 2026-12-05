//! PLAN Task 21c, on synthetic app trees in a temporary directory: the
//! runtime-state and release-link readers (DESIGN 3.7.4). The app never
//! runs.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ud_adapters::app_state::{release_link_version, runtime_state_version};
use ud_adapters::readers::{Reader, Reading, probe};
use ud_adapters::transport::{FakeTransport, FixedEnv};
use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::templates::Template;

const T: Duration = Duration::from_secs(20);
const ID: &str = "0123456789ab";

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

fn nothing_runs() -> FakeTransport {
    FakeTransport::new(|_, argv| panic!("ran {argv:?}"))
}

fn write(p: &Path, body: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

/// The app's program: running it would leave a marker.
fn program(p: &Path, marker: &Path) {
    write(p, &format!("#!/bin/sh\ntouch '{}'\n", marker.display()));
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Runtime {
    _d: tempfile::TempDir,
    state: PathBuf,
    versions: PathBuf,
    marker: PathBuf,
}

impl Runtime {
    fn new(state_json: &str) -> Runtime {
        let d = tmp();
        let state = d.path().join("state");
        let versions = d.path().join("versions");
        let marker = d.path().join("ran");
        write(&state.join("runtime.json"), state_json);
        program(&versions.join("2.4.0/bin/app"), &marker);
        Runtime {
            _d: d,
            state,
            versions,
            marker,
        }
    }

    fn template(&self) -> Template {
        Template::RuntimeStateVersion {
            state_root: self.state.to_str().unwrap().into(),
            state_file: "runtime.json".into(),
            versions_root: self.versions.to_str().unwrap().into(),
            bin: "bin/app".into(),
        }
    }
}

async fn read_runtime(rt: &Runtime) -> Reading {
    let (fake, host, env) = (nothing_runs(), local(), FixedEnv::standard(None));
    let r = Reader {
        transport: &fake,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    let got = runtime_state_version(&r, &rt.template()).await.unwrap();
    assert!(fake.calls().is_empty());
    got
}

fn class(r: &Reading) -> &str {
    match r {
        Reading::Unknown { class, .. } => class,
        Reading::NotInstalled => "not_installed",
        Reading::Version(_) => "version",
    }
}

#[tokio::test]
async fn runtime_state_reads_the_active_version() {
    for state in [
        r#"{"activeVersion":"2.4.0"}"#,
        r#"{"activeVersion":"2.4.0","update":null}"#,
        r#"{"activeVersion":"2.4.0","update":{"status":"committed","targetVersion":"2.4.0"}}"#,
    ] {
        let rt = Runtime::new(state);
        assert_eq!(
            read_runtime(&rt).await,
            Reading::Version("2.4.0".into()),
            "{state}"
        );
    }
    // No state file: not installed.
    let rt = Runtime::new("{}");
    std::fs::remove_file(rt.state.join("runtime.json")).unwrap();
    assert_eq!(read_runtime(&rt).await, Reading::NotInstalled);
}

#[tokio::test]
async fn runtime_state_uncommitted_update_unknown() {
    for update in [
        r#"{"status":"downloading","targetVersion":"2.5.0"}"#,
        r#"{"status":"staged","targetVersion":"2.4.0"}"#,
        r#"{"targetVersion":"2.4.0"}"#,
    ] {
        let rt = Runtime::new(&format!(r#"{{"activeVersion":"2.4.0","update":{update}}}"#));
        assert_eq!(class(&read_runtime(&rt).await), "uncertain", "{update}");
    }
}

#[tokio::test]
async fn runtime_state_target_mismatch_parse_failed() {
    for state in [
        r#"{"activeVersion":"2.4.0","update":{"status":"committed","targetVersion":"2.5.0"}}"#,
        r#"{"activeVersion":"2.4.0","update":{"status":"committed"}}"#,
        r#"{"activeVersion":"2.4.0","update":"committed"}"#,
        r#"{"activeVersion":"../2.4.0"}"#,
        r#"{"activeVersion":2}"#,
        r#"["2.4.0"]"#,
        "not json",
    ] {
        let rt = Runtime::new(state);
        assert_eq!(class(&read_runtime(&rt).await), "parse_failed", "{state}");
    }
}

#[tokio::test]
async fn runtime_state_bin_must_open_without_symlinks() {
    // The program itself a link.
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    let bin = rt.versions.join("2.4.0/bin/app");
    std::fs::rename(&bin, rt.versions.join("app-elsewhere")).unwrap();
    std::os::unix::fs::symlink(rt.versions.join("app-elsewhere"), &bin).unwrap();
    assert_eq!(class(&read_runtime(&rt).await), "uncertain");
    // A version directory that is a link.
    let rt = Runtime::new(r#"{"activeVersion":"2.5.0"}"#);
    std::os::unix::fs::symlink(rt.versions.join("2.4.0"), rt.versions.join("2.5.0")).unwrap();
    assert_eq!(class(&read_runtime(&rt).await), "uncertain");
    // Missing, or a directory.
    let rt = Runtime::new(r#"{"activeVersion":"2.6.0"}"#);
    assert_eq!(class(&read_runtime(&rt).await), "uncertain");
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    std::fs::remove_file(rt.versions.join("2.4.0/bin/app")).unwrap();
    std::fs::create_dir(rt.versions.join("2.4.0/bin/app")).unwrap();
    assert_eq!(class(&read_runtime(&rt).await), "uncertain");
}

struct Release {
    _d: tempfile::TempDir,
    prefix: PathBuf,
    marker: PathBuf,
}

impl Release {
    fn new(version: &str) -> Release {
        let d = tmp();
        let prefix = d.path().join("app");
        let marker = d.path().join("ran");
        let dir = prefix.join(format!("releases/{version}-{ID}"));
        write(
            &dir.join("manifest.json"),
            &format!(r#"{{"format":1,"platform":"linux-x64","version":"{version}"}}"#),
        );
        program(&dir.join("bin/app"), &marker);
        std::os::unix::fs::symlink(format!("releases/{version}-{ID}"), prefix.join("current"))
            .unwrap();
        Release {
            _d: d,
            prefix,
            marker,
        }
    }

    fn template(&self) -> Template {
        Template::ReleaseLinkVersion {
            prefix: self.prefix.to_str().unwrap().into(),
            platform: "linux-x64".into(),
            manifest: "manifest.json".into(),
            launcher: "bin/app".into(),
        }
    }

    fn relink(&self, to: &str) {
        std::fs::remove_file(self.prefix.join("current")).unwrap();
        std::os::unix::fs::symlink(to, self.prefix.join("current")).unwrap();
    }
}

async fn read_release(rl: &Release) -> Reading {
    let (fake, host, env) = (nothing_runs(), local(), FixedEnv::standard(None));
    let r = Reader {
        transport: &fake,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    let got = release_link_version(&r, &rl.template()).await.unwrap();
    assert!(fake.calls().is_empty());
    got
}

#[tokio::test]
async fn release_link_shape_manifest_and_launcher_checked() {
    let rl = Release::new("1.8.2");
    assert_eq!(read_release(&rl).await, Reading::Version("1.8.2".into()));
    // The link's shape.
    for to in [
        "/abs/releases/1.8.2-0123456789ab",
        "releases/1.8.2-0123456789ab/",
        "releases/1.8-0123456789ab",
        "releases/1.8.2-0123456789AB",
        "releases/1.8.2-0123456789a",
        "../releases/1.8.2-0123456789ab",
        "other/1.8.2-0123456789ab",
    ] {
        rl.relink(to);
        assert_eq!(class(&read_release(&rl).await), "parse_failed", "{to}");
    }
    rl.relink(&format!("releases/1.8.2-{ID}"));
    // The manifest.
    let manifest = rl.prefix.join(format!("releases/1.8.2-{ID}/manifest.json"));
    for body in [
        r#"{"format":2,"platform":"linux-x64","version":"1.8.2"}"#,
        r#"{"format":1,"platform":"darwin-arm64","version":"1.8.2"}"#,
        r#"{"format":1,"platform":"linux-x64","version":"1.8.3"}"#,
        r#"{"format":"1","platform":"linux-x64","version":"1.8.2"}"#,
        "[]",
    ] {
        std::fs::write(&manifest, body).unwrap();
        assert_eq!(class(&read_release(&rl).await), "parse_failed", "{body}");
    }
    std::fs::write(
        &manifest,
        r#"{"format":1,"platform":"linux-x64","version":"1.8.2"}"#,
    )
    .unwrap();
    // The launcher.
    let launcher = rl.prefix.join(format!("releases/1.8.2-{ID}/bin/app"));
    for body in ["#!/bin/bash\nexit 0\n", "#!/bin/sh -e\n", "\n#!/bin/sh\n"] {
        std::fs::write(&launcher, body).unwrap();
        assert_eq!(class(&read_release(&rl).await), "parse_failed", "{body:?}");
    }
    // Not a link at all, or absent.
    std::fs::remove_file(rl.prefix.join("current")).unwrap();
    assert_eq!(read_release(&rl).await, Reading::NotInstalled);
    std::fs::create_dir(rl.prefix.join("current")).unwrap();
    assert_eq!(class(&read_release(&rl).await), "parse_failed");
}

/// The readers read files; the app's programs, which would leave a
/// marker, never run, and through the probe the result is
/// `metadata_only`.
#[tokio::test]
async fn readers_never_run_the_app() {
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    let rl = Release::new("1.8.2");
    let (fake, host, env) = (nothing_runs(), local(), FixedEnv::standard(None));
    for (t, want) in [(rt.template(), "2.4.0"), (rl.template(), "1.8.2")] {
        let o = probe(&host, &t, None, &fake, &env, T).await;
        assert_eq!(o.state, ObsState::MetadataOnly, "{o:?}");
        assert_eq!(o.version.as_deref(), Some(want));
    }
    assert!(fake.calls().is_empty());
    assert!(!rt.marker.exists() && !rl.marker.exists());
    // A remote host without the helper: reader unavailable, nothing runs.
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "mac.example.test",
        None,
        None,
    )
    .unwrap();
    let o = probe(&remote, &rt.template(), None, &fake, &env, T).await;
    assert_eq!(o.error_class.as_deref(), Some("reader_unavailable"));
    assert!(fake.calls().is_empty());
}

/// The files these readers name, replaced by a link or a FIFO before
/// the read, are refused, and what a link points to is never read. The
/// read contract's own tests swap them during a read.
#[tokio::test]
async fn reader_files_swapped_refused() {
    let elsewhere = tmp();
    let decoy = elsewhere.path().join("decoy.json");
    std::fs::write(
        &decoy,
        r#"{"activeVersion":"9.9.9","format":1,"platform":"linux-x64","version":"1.8.2"}"#,
    )
    .unwrap();
    for how in ["symlink", "fifo"] {
        let swap = |p: &Path| {
            std::fs::remove_file(p).unwrap();
            if how == "symlink" {
                std::os::unix::fs::symlink(&decoy, p).unwrap();
            } else {
                nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits(0o600).unwrap()).unwrap();
            }
        };
        let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
        swap(&rt.state.join("runtime.json"));
        let got = read_runtime(&rt).await;
        assert!(matches!(got, Reading::Unknown { .. }), "{how}: {got:?}");
        let rl = Release::new("1.8.2");
        swap(&rl.prefix.join(format!("releases/1.8.2-{ID}/manifest.json")));
        assert_eq!(class(&read_release(&rl).await), "parse_failed", "{how}");
        let rl = Release::new("1.8.2");
        swap(&rl.prefix.join(format!("releases/1.8.2-{ID}/bin/app")));
        assert_eq!(class(&read_release(&rl).await), "parse_failed", "{how}");
    }
}

/// VM stage A finding, review P104-C1: a helper whose hash could not be
/// verified, or that sits where another account could swap it, is named
/// as such on the row, through both probe paths; any other helper failure
/// stays `read_failed`.
#[tokio::test]
async fn helper_failures_named_on_the_row() {
    use ud_adapters::helper::{Platform, StagedHelper};
    use ud_adapters::transport::CmdOutput;
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "mac.example.test",
        None,
        None,
    )
    .unwrap();
    let sha = "a".repeat(64);
    let staged = StagedHelper {
        platform: Platform::MacosAarch64,
        sha256: sha.clone(),
        path: "/Users/owner/.cache/update-desk/helper/aaaa/ud-read-helper".into(),
        hash_program: "shasum".into(),
    };
    let out = |code, stdout: String, stderr: &str| {
        Ok(CmdOutput {
            code: Some(code),
            stdout,
            stderr: stderr.into(),
            program_path: None,
        })
    };
    // The hash program answers `hash`; the use script exits `use_code`.
    let fake = |hash: String, use_code: i32| {
        FakeTransport::new(move |_, argv| {
            assert_eq!(argv[0], "shasum", "only the hash check runs: {argv:?}");
            out(0, format!("{hash} *x\n"), "")
        })
        .with_input_handler(move |_, argv, _| {
            assert_eq!(argv[0], "sh");
            out(
                use_code,
                String::new(),
                "/Users/owner/.cache could be replaced by another account",
            )
        })
    };
    let env = FixedEnv::standard(None);
    let apt_roots = ud_adapters::apt::AptRoots {
        etc_apt: "/etc/apt".into(),
        lists: "/var/lib/apt/lists".into(),
        periodic: "/var/lib/apt/periodic".into(),
        link_roots: vec!["/usr/share/keyrings".into()],
    };
    for (hash, use_code, want) in [
        ("b".repeat(64), 0, "helper_hash_mismatch"),
        (sha.clone(), 67, "helper_untrusted"),
        (sha.clone(), 1, "read_failed"),
    ] {
        let f = fake(hash.clone(), use_code);
        let o = probe(&remote, &rt.template(), Some(staged.clone()), &f, &env, T).await;
        assert_eq!(o.error_class.as_deref(), Some(want), "reader, {want}");
        let f = fake(hash, use_code);
        let o = ud_adapters::apt::probe_at(
            &remote,
            &apt_roots,
            Some(staged.clone()),
            &f,
            &env,
            T,
            chrono::Utc::now(),
        )
        .await;
        assert_eq!(o.error_class.as_deref(), Some(want), "apt, {want}");
    }
    assert!(
        ud_core::templates::detail_text("helper_hash_mismatch").contains("could not be verified")
    );
    assert!(
        ud_core::templates::detail_text("helper_untrusted").contains("or a folder containing it")
    );
}

/// Review P244-C3: with a denylist, every path the reader derives is
/// checked before it is opened: an owner pattern on `releases` stops the
/// release reader before the manifest beneath `releases/<version>-<id>/`,
/// and one on the active version's directory stops the runtime reader
/// before its program. Nothing is sent or run.
#[tokio::test]
async fn p244_c3_derived_reader_paths_are_held_to_the_denylist() {
    use ud_adapters::readers::ReadError;
    use ud_core::denylist::Denylist;
    let (fake, host, env) = (nothing_runs(), local(), FixedEnv::standard(None));
    let reader = |deny: Option<Denylist>, root: &std::path::Path| Reader {
        transport: &fake,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: deny.map(|d| {
            ud_adapters::readers::ReadPolicy::new(d, &[root.to_str().unwrap().to_owned()])
        }),
    };
    let rl = Release::new("1.8.2");
    let open = reader(
        Some(Denylist::new(&[]).unwrap()),
        rl.prefix.parent().unwrap(),
    );
    assert_eq!(
        release_link_version(&open, &rl.template()).await,
        Ok(Reading::Version("1.8.2".into()))
    );
    let held = reader(
        Some(Denylist::new(&["releases".into()]).unwrap()),
        rl.prefix.parent().unwrap(),
    );
    assert_eq!(
        release_link_version(&held, &rl.template()).await,
        Err(ReadError::Denied)
    );
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    let held = reader(
        Some(Denylist::new(&["2.4.0".into()]).unwrap()),
        rt.state.parent().unwrap(),
    );
    let got = runtime_state_version(&held, &rt.template()).await;
    assert!(!matches!(got, Ok(Reading::Version(_))), "{got:?}");
    assert!(!rt.marker.exists());
    assert!(fake.calls().is_empty());
}

/// Review P246-C1: a runtime reader's value is a directory entry name
/// beneath its versions root (what `list_dir` returns there): an
/// `activeVersion` that names no entry is not a version.
#[tokio::test]
async fn p246_runtime_active_version_must_name_an_entry() {
    let rt = Runtime::new(r#"{"activeVersion":"9.9.9"}"#);
    let got = read_runtime(&rt).await;
    assert!(!matches!(got, Reading::Version(_)), "{got:?}");
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    assert_eq!(read_runtime(&rt).await, Reading::Version("2.4.0".into()));
}

/// Review P248-C4: a directory-entry reader returns a name only from a
/// directory exploration lists whole: with more than 500 entries, hidden
/// ones included, in the versions root or `releases`, nothing is returned;
/// the ordinary case still reads.
#[tokio::test]
async fn p248_c4_a_parent_beyond_the_listing_bound_is_refused() {
    let rt = Runtime::new(r#"{"activeVersion":"2.4.0"}"#);
    assert_eq!(read_runtime(&rt).await, Reading::Version("2.4.0".into()));
    for n in 0..500 {
        std::fs::write(rt.versions.join(format!(".pad-{n:03}")), "").unwrap();
    }
    let got = read_runtime(&rt).await;
    assert!(!matches!(got, Reading::Version(_)), "{got:?}");
    let rl = Release::new("1.8.2");
    assert_eq!(read_release(&rl).await, Reading::Version("1.8.2".into()));
    for n in 0..500 {
        std::fs::write(rl.prefix.join(format!("releases/.pad-{n:03}")), "").unwrap();
    }
    let got = read_release(&rl).await;
    assert!(!matches!(got, Reading::Version(_)), "{got:?}");
}
