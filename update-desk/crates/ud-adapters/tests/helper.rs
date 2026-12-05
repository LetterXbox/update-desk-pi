//! PLAN Task 21d: staging the read helper, its hash check before each use,
//! and where reads run (DESIGN 3.7.0).

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use ud_adapters::helper::{
    HelperBuild, HelperBuilds, HelperError, Platform, StagedHelper, ask, ask_helper, verify,
};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, LocalTransport, Transport};
use ud_core::hosts::HostSpec;
use ud_read::{Failure, Op, OpResult, Outcome, PROTOCOL, Request, Response};

const T: Duration = Duration::from_secs(20);

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

fn remote() -> HostSpec {
    HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "mac.example.test",
        None,
        None,
    )
    .unwrap()
}

fn env(home: &Path) -> FixedEnv {
    FixedEnv::standard(Some(home.to_str().unwrap()))
}

fn request() -> Request {
    Request {
        protocol: PROTOCOL,
        root: "/".into(),
        ops: vec![Op::Stat {
            path: "absent-entry".into(),
        }],
        one_fs: false,
    }
}

/// A stand-in helper: a script that reads its request and prints a fixed
/// answer, so staging and use can be shown with the real transport.
fn script_build() -> (HelperBuild, Response) {
    let resp = Response {
        protocol: PROTOCOL,
        refused: None,
        results: vec![OpResult::Err(Failure::NotFound)],
    };
    let body = format!(
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{}'\n",
        serde_json::to_string(&resp).unwrap()
    );
    (
        HelperBuild::new(Platform::LinuxX86_64, body.into_bytes()),
        resp,
    )
}

fn ok(stdout: &str) -> Result<CmdOutput, ud_adapters::transport::TransportError> {
    Ok(CmdOutput {
        code: Some(0),
        stdout: stdout.into(),
        stderr: String::new(),
        program_path: None,
    })
}

#[tokio::test]
async fn helper_staged_with_hash_check() {
    let home = tmp();
    let (build, resp) = script_build();
    let t = LocalTransport;
    let staged = t
        .stage_helper(&local(), &build, &env(home.path()), T)
        .await
        .unwrap();
    let dir = home
        .path()
        .join(".cache/update-desk/helper")
        .join(&build.sha256);
    assert_eq!(staged.path, dir.join("ud-read-helper").to_str().unwrap());
    assert_eq!(staged.hash_program, "sha256sum");
    assert_eq!(std::fs::read(&staged.path).unwrap(), build.bytes);
    // Private all the way down, and nothing else left in the directory.
    for d in [
        home.path().join(".cache/update-desk"),
        home.path().join(".cache/update-desk/helper"),
        dir.clone(),
    ] {
        assert_eq!(
            std::fs::metadata(&d).unwrap().mode() & 0o777,
            0o700,
            "{d:?}"
        );
    }
    assert_eq!(
        std::fs::metadata(&staged.path).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // The request goes by standard input; the answer is checked.
    let got = ask_helper(
        &t,
        &local(),
        Some(&staged),
        &request(),
        &env(home.path()),
        T,
    )
    .await
    .unwrap();
    assert_eq!(got, resp);
    // Staging again replaces it in place.
    let again = t
        .stage_helper(&local(), &build, &env(home.path()), T)
        .await
        .unwrap();
    assert_eq!(again, staged);
}

#[tokio::test]
async fn helper_hash_mismatch_refuses_use() {
    let home = tmp();
    let (build, _) = script_build();
    let t = LocalTransport;
    let staged = t
        .stage_helper(&local(), &build, &env(home.path()), T)
        .await
        .unwrap();
    // Changed after staging: refused before it runs.
    let marker = home.path().join("ran");
    std::fs::write(
        &staged.path,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    assert_eq!(
        ask_helper(
            &t,
            &local(),
            Some(&staged),
            &request(),
            &env(home.path()),
            T
        )
        .await,
        Err(HelperError::HashMismatch)
    );
    assert!(!marker.exists(), "the changed helper never ran");
    // Through any transport: only the hash program runs.
    let staged = StagedHelper {
        platform: Platform::MacosAarch64,
        sha256: build.sha256.clone(),
        path: "/Users/owner/.cache/update-desk/helper/x/ud-read-helper".into(),
        hash_program: "shasum".into(),
    };
    let fake = FakeTransport::new(|_, argv| {
        assert_eq!(argv[0], "shasum", "only the hash check runs");
        ok(&format!("{} *file\n", "0".repeat(64)))
    });
    assert_eq!(
        ask_helper(
            &fake,
            &remote(),
            Some(&staged),
            &request(),
            &env(home.path()),
            T
        )
        .await,
        Err(HelperError::HashMismatch)
    );
    assert_eq!(
        fake.calls()[0].1,
        ["shasum", "-a", "256", "-b", "--", staged.path.as_str()]
    );
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test]
async fn unstaged_helper_reader_unavailable_and_nothing_runs() {
    let home = tmp();
    let fake = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    assert_eq!(
        ask(&fake, &remote(), None, &request(), &env(home.path()), T).await,
        Err(HelperError::Unstaged)
    );
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn local_linux_reads_in_process() {
    let home = tmp();
    let fake = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let r = ask(&fake, &local(), None, &request(), &env(home.path()), T)
        .await
        .unwrap();
    assert_eq!(r.results, [OpResult::Err(Failure::NotFound)]);
    let r = ask(
        &fake,
        &local(),
        None,
        &Request {
            protocol: PROTOCOL,
            root: "/".into(),
            ops: vec![Op::Stat { path: "etc".into() }],
            one_fs: false,
        },
        &env(home.path()),
        T,
    )
    .await
    .unwrap();
    assert!(matches!(r.results[0], OpResult::Ok(Outcome::Entry(_))));
    assert!(fake.calls().is_empty());
}

/// Review P97-C1: the helper is staged only where no other account could
/// swap it. A link at `.cache` or at `update-desk`, or a directory on the
/// way writable by group or others, refuses staging, and nothing is
/// written where a link points. A directory of another account needs a
/// second account; it is checked on the VM (PLAN VM stage A).
#[tokio::test]
async fn staging_refuses_linked_or_loose_ancestors() {
    let (build, _) = script_build();
    let stage = |home: std::path::PathBuf| {
        let build = build.clone();
        async move {
            LocalTransport
                .stage_helper(&local(), &build, &env(&home), T)
                .await
        }
    };
    // A link at `update-desk`.
    let home = tmp();
    let elsewhere = tmp();
    std::fs::create_dir_all(home.path().join(".cache")).unwrap();
    std::fs::set_permissions(
        home.path().join(".cache"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), home.path().join(".cache/update-desk")).unwrap();
    match stage(home.path().to_owned()).await {
        Err(HelperError::Staging(m)) => assert!(m.contains("not a plain directory"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    // A link at `.cache`.
    let home = tmp();
    let elsewhere = tmp();
    std::os::unix::fs::symlink(elsewhere.path(), home.path().join(".cache")).unwrap();
    assert!(matches!(
        stage(home.path().to_owned()).await,
        Err(HelperError::Untrusted(_))
    ));
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    // `.cache`, or the home itself, writable by group or others.
    for (dir, mode) in [(".cache", 0o770), (".cache", 0o707), ("", 0o775)] {
        let home = tmp();
        let d = home.path().join(dir);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
        match stage(home.path().to_owned()).await {
            Err(HelperError::Untrusted(m)) => {
                assert!(
                    m.contains("chmod go-w") && m.contains("owned by another account"),
                    "{m}"
                );
            }
            other => panic!("{dir} {mode:o}: {other:?}"),
        }
        assert!(
            !home.path().join(".cache/update-desk").exists(),
            "nothing written"
        );
    }
}

/// Review P97-C1: each use checks the way to the helper again, just
/// before starting it.
#[tokio::test]
async fn use_refused_once_the_way_to_the_helper_is_loosened() {
    let home = tmp();
    let marker = home.path().join("ran");
    let body = format!(
        "#!/bin/sh\ncat >/dev/null\ntouch '{}'\nprintf '%s\\n' '{}'\n",
        marker.display(),
        serde_json::to_string(&Response {
            protocol: PROTOCOL,
            refused: None,
            results: vec![OpResult::Err(Failure::NotFound)],
        })
        .unwrap()
    );
    let build = HelperBuild::new(Platform::LinuxX86_64, body.into_bytes());
    let t = LocalTransport;
    let staged = t
        .stage_helper(&local(), &build, &env(home.path()), T)
        .await
        .unwrap();
    ask_helper(
        &t,
        &local(),
        Some(&staged),
        &request(),
        &env(home.path()),
        T,
    )
    .await
    .unwrap();
    std::fs::remove_file(&marker).unwrap();
    std::fs::set_permissions(
        home.path().join(".cache"),
        std::fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert!(matches!(
        ask_helper(
            &t,
            &local(),
            Some(&staged),
            &request(),
            &env(home.path()),
            T
        )
        .await,
        Err(HelperError::Untrusted(_))
    ));
    assert!(!marker.exists(), "the helper did not start");
}

/// The request is fed on standard input: a program that never reads it
/// is stopped at the timeout, not waited on.
#[tokio::test]
async fn unread_input_ends_at_the_timeout() {
    let d = tmp();
    let script = d.path().join("ignore-input");
    std::fs::write(d.path().join("src"), "#!/bin/sh\nsleep 30\n").unwrap();
    assert!(
        std::process::Command::new("/bin/cp")
            .arg(d.path().join("src"))
            .arg(&script)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = std::time::Instant::now();
    let got = LocalTransport
        .run_with_input(
            &local(),
            &[script.to_str().unwrap().to_owned()],
            &env(d.path()),
            &vec![b'x'; 4 * 1024 * 1024],
            1024,
            Duration::from_secs(1),
        )
        .await;
    assert_eq!(got, Err(ud_adapters::transport::TransportError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn staging_checks_the_written_hash() {
    // The host's hash program reports something else: the staging fails.
    let (build, _) = script_build();
    let sha = build.sha256.clone();
    let fake = FakeTransport::new(move |_, argv| match argv[0].as_str() {
        "sh" => ok(&format!(
            "/home/owner/.cache/update-desk/helper/{sha}/ud-read-helper\n"
        )),
        "sha256sum" => ok(&format!("{} *f\n", "1".repeat(64))),
        other => panic!("ran {other}"),
    });
    assert_eq!(
        fake.stage_helper(&remote(), &build, &FixedEnv::standard(None), T)
            .await,
        Err(HelperError::HashMismatch)
    );
    // The build went by standard input, with only its hash as an argument.
    let inputs = fake.inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].2, build.bytes);
    assert_eq!(&inputs[0].1[..2], ["sh", "-c"]);
    assert_eq!(inputs[0].1[3..], ["sh".to_owned(), build.sha256.clone()]);
    // A matching hash verifies.
    let staged = StagedHelper {
        platform: Platform::LinuxX86_64,
        sha256: build.sha256.clone(),
        path: "/x".into(),
        hash_program: "sha256sum".into(),
    };
    let sha = build.sha256.clone();
    let good = FakeTransport::new(move |_, _| ok(&format!("{sha} */x\n")));
    verify(&good, &remote(), &staged, &FixedEnv::standard(None), T)
        .await
        .unwrap();
}

#[test]
fn shipped_builds_load_by_platform() {
    let d = tmp();
    std::fs::write(d.path().join("ud-read-helper-linux-x86_64"), b"build").unwrap();
    std::os::unix::fs::symlink(
        d.path().join("ud-read-helper-linux-x86_64"),
        d.path().join("ud-read-helper-macos-aarch64"),
    )
    .unwrap();
    let b = HelperBuilds::new(d.path());
    let l = b.load(Platform::LinuxX86_64).unwrap();
    assert_eq!(l.bytes, b"build");
    assert_eq!(l.sha256.len(), 64);
    assert_eq!(
        b.load(Platform::MacosAarch64),
        Err(HelperError::NoBuild("macos-aarch64"))
    );
    assert_eq!(
        b.load(Platform::LinuxAarch64),
        Err(HelperError::NoBuild("linux-aarch64"))
    );
}

/// PLAN Task 33 Batch 6 (DESIGN 3.7.0, 15.2.4): an enrolled per-user
/// account's own read helper is staged through its own login only after
/// the checks, in order: a login, the machine decision *different*, the
/// enrolled key, the machine id read again through the control login, and
/// the identity rule. A refusal before the identity rule sends nothing
/// through the account's login, and no refusal stages anything.
#[tokio::test]
async fn an_accounts_own_helper_is_staged_only_after_its_checks() {
    use ud_adapters::helper::{AccountStaging, stage_for_account};
    use ud_core::enrolment::{DEFAULT_IDENTITY_KEY, EnrolledAccount};
    use ud_core::identity::{DeskMachine, machine_id_sha256};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Staged,
        NoLogin,
        SameMachine,
        UnknownMachine,
        OtherKey,
        ReimagedId,
        DesksOwnId,
        SharedUid,
    }
    let host_id = "0123456789abcdef0123456789abcdef";
    let other_id = "fedcba9876543210fedcba9876543210";
    let desk_id = "00112233445566778899aabbccddeeff";
    let recorded = machine_id_sha256(host_id).unwrap();
    let desk = machine_id_sha256(desk_id).unwrap();
    for case in [
        Case::Staged,
        Case::NoLogin,
        Case::SameMachine,
        Case::UnknownMachine,
        Case::OtherKey,
        Case::ReimagedId,
        Case::DesksOwnId,
        Case::SharedUid,
    ] {
        let (build, _) = script_build();
        let sha = build.sha256.clone();
        let control = HostSpec::ssh(
            "demo-remote",
            "Demo",
            "update-desk",
            "192.0.2.10",
            None,
            None,
        )
        .unwrap();
        let login = HostSpec::ssh("demo-remote", "Demo", "demo", "192.0.2.10", None, None).unwrap();
        let read_id = match case {
            Case::ReimagedId => other_id,
            Case::DesksOwnId => desk_id,
            _ => host_id,
        };
        let passwd = if case == Case::SharedUid {
            "update-desk:x:990:990::/var/lib/update-desk:/bin/sh\ndemo:x:1001:1001::/home/demo:/bin/sh\nalias:x:1001:1001::/home/alias:/bin/sh\n"
        } else {
            "update-desk:x:990:990::/var/lib/update-desk:/bin/sh\ndemo:x:1001:1001::/home/demo:/bin/sh\n"
        };
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let log = sent.clone();
        let fake = FakeTransport::new(move |spec: &HostSpec, argv| {
            let user = match &spec.transport {
                ud_core::hosts::Transport::Ssh { user, .. } => user.clone(),
                ud_core::hosts::Transport::Local => "local".into(),
            };
            log.lock().unwrap().push((user, argv.join(" ")));
            match argv[0].as_str() {
                "cat" => ok(&format!("{read_id}\n")),
                "id" => ok("1001\n"),
                "getent" => ok(passwd),
                "sh" => ok(&format!(
                    "/home/demo/.cache/update-desk/helper/{sha}/ud-read-helper\n"
                )),
                "sha256sum" => ok(&format!("{sha} */x\n")),
                other => panic!("ran {other}"),
            }
        });
        let account = EnrolledAccount {
            name: "demo".into(),
            dedicated: false,
            login_key_id: if case == Case::OtherKey {
                "SHA256:another".into()
            } else {
                DEFAULT_IDENTITY_KEY.into()
            },
            user_manager: true,
        };
        let s = AccountStaging {
            control: &control,
            control_account: "update-desk",
            account: &account,
            login: (case != Case::NoLogin).then_some(&login),
            machine: match case {
                Case::SameMachine => DeskMachine::Same,
                Case::UnknownMachine => DeskMachine::Unknown,
                _ => DeskMachine::Different,
            },
            desk_id: Some(&desk),
            recorded_id: Some(&recorded),
        };
        let r = stage_for_account(&fake, &s, &build, &FixedEnv::standard(None), T).await;
        let sent = sent.lock().unwrap().clone();
        let through_account: Vec<&String> = sent
            .iter()
            .filter(|(u, _)| u == "demo")
            .map(|(_, a)| a)
            .collect();
        if case == Case::Staged {
            let staged = r.unwrap();
            assert_eq!(staged.sha256, build.sha256);
            assert!(
                fake.inputs()
                    .iter()
                    .any(|(_, a, i)| a[0] == "sh" && *i == build.bytes)
            );
            continue;
        }
        let why = r.unwrap_err();
        assert!(fake.inputs().is_empty(), "{case:?}: staged: {why}");
        let expect_account = if case == Case::SharedUid {
            vec!["id -u"]
        } else {
            vec![]
        };
        assert_eq!(
            through_account, expect_account,
            "{case:?}: sent through the account's login before refusing: {why}"
        );
        let expect = match case {
            Case::NoLogin => "no login",
            Case::SameMachine => "desk's own machine",
            Case::UnknownMachine => "cannot establish",
            Case::OtherKey => "key enrolled",
            Case::ReimagedId => "no longer the one",
            Case::DesksOwnId => "desk's own machine id",
            Case::SharedUid => "shares uid 1001",
            Case::Staged => unreachable!(),
        };
        assert!(why.contains(expect), "{case:?}: {why}");
        if matches!(
            case,
            Case::NoLogin | Case::SameMachine | Case::UnknownMachine | Case::OtherKey
        ) {
            assert!(sent.is_empty(), "{case:?}: {sent:?}");
        }
    }
}
