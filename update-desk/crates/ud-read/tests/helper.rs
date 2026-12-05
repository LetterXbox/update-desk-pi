//! PLAN Task 21d: the helper program speaks the request and response
//! protocol, and refuses what the library refuses.

#[path = "../../../tests/support/skip.rs"]
mod skip;

#[cfg(target_os = "linux")]
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::process::Command;

use ud_read::{Failure, OpResult, Outcome, PROTOCOL, Response};

fn helper(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ud-read-helper"))
        .args(args)
        .env_clear()
        .current_dir("/")
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

fn response(args: &[&str]) -> Response {
    let (code, out) = helper(args);
    assert_eq!(code, Some(0), "{out}");
    serde_json::from_str(&out).unwrap()
}

#[test]
fn helper_answers_one_request() {
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    std::fs::write(d.path().join("r.json"), br#"{"source":{"version":"1.2"}}"#).unwrap();
    let req = serde_json::json!({
        "protocol": PROTOCOL,
        "root": d.path(),
        "ops": [
            {"op": "read", "path": "r.json", "cap": 1024,
             "extract": {"kind": "json_pointers", "pointers": ["/source/version"]}},
            {"op": "stat", "path": "absent"},
        ],
    })
    .to_string();
    let r = response(&[&req]);
    assert_eq!(r.refused, None);
    match &r.results[0] {
        OpResult::Ok(Outcome::Fields { fields, .. }) => {
            assert_eq!(fields[0].value, serde_json::json!("1.2"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(r.results[1], OpResult::Err(Failure::NotFound));
}

#[test]
fn helper_refuses_malformed_or_other_protocol_requests() {
    for req in [
        "not json".to_owned(),
        serde_json::json!({"protocol": PROTOCOL + 1, "root": "/", "ops": []}).to_string(),
        // Unknown fields cannot be smuggled in.
        serde_json::json!({"protocol": PROTOCOL, "root": "/", "ops": [], "exec": "x"}).to_string(),
        serde_json::json!({"protocol": PROTOCOL, "root": "/",
            "ops": [{"op": "stat", "path": "etc", "follow": true}]})
        .to_string(),
        serde_json::json!({"protocol": PROTOCOL, "root": "/", "ops": [{"op": "write", "path": "x"}]})
            .to_string(),
    ] {
        assert_eq!(response(&[&req]).refused, Some(Failure::BadRequest), "{req}");
    }
    // At most one argument.
    assert_eq!(helper(&["{}", "{}"]).0, Some(2));
}

#[test]
fn helper_reads_the_request_from_stdin_with_a_cap() {
    use std::io::Write;
    let send = |input: Vec<u8>| -> Response {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ud-read-helper"))
            .env_clear()
            .current_dir("/")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = c.stdin.take().unwrap();
        // The helper may stop reading once over the cap.
        let _ = stdin.write_all(&input);
        drop(stdin);
        let out = c.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let ok = serde_json::json!({"protocol": PROTOCOL, "root": "/", "ops": [{"op": "stat", "path": "etc"}]});
    let r = send(ok.to_string().into_bytes());
    assert_eq!(r.refused, None);
    assert!(matches!(r.results[0], OpResult::Ok(Outcome::Entry(_))));
    // A request larger than the cap is refused, not read in part.
    let mut big = ok.to_string().into_bytes();
    big.resize(ud_read::limits::REQUEST_BYTES + 1, b' ');
    assert_eq!(send(big).refused, Some(Failure::BadRequest));
}

/// The desk reads every result kind back from a remote helper's output.
#[test]
fn every_result_kind_round_trips_through_json() {
    use ud_read::{Entry, Field, Kind, Listing, Partial, Problem, Time};
    let e = Entry {
        path: "a/b".into(),
        kind: Kind::Dir,
        size: 3,
        mtime: Time { sec: 1, nsec: 2 },
        ctime: Time { sec: -3, nsec: 4 },
        ino: u64::MAX,
        dev: 7,
        nlink: 2,
        uid: None,
        gid: None,
        mode: None,
    };
    let mut results = vec![
        OpResult::Ok(Outcome::Listing(Listing {
            entries: vec![e.clone()],
            partial: vec![Partial {
                path: "a".into(),
                problem: Problem::TypeChanged,
            }],
            capped: true,
        })),
        OpResult::Ok(Outcome::Entry(e)),
        OpResult::Ok(Outcome::Link {
            target: "../Cellar/x/1.0".into(),
        }),
        OpResult::Ok(Outcome::Fields {
            document: ud_read::JsonKind::Array,
            fields: vec![Field {
                pointer: "/a".into(),
                present: false,
                value: serde_json::Value::Null,
            }],
        }),
        OpResult::Ok(Outcome::Contains { found: true }),
        OpResult::Ok(Outcome::FirstLine { matches: false }),
        OpResult::Ok(Outcome::Text {
            text: "1.2.3".into(),
        }),
    ];
    for p in [Problem::Unreadable, Problem::Capped, Problem::BadName] {
        results.push(OpResult::Ok(Outcome::Listing(Listing {
            entries: vec![],
            partial: vec![Partial {
                path: String::new(),
                problem: p,
            }],
            capped: false,
        })));
    }
    for f in [
        Failure::BadRequest,
        Failure::NotFound,
        Failure::Symlink,
        Failure::NotADirectory,
        Failure::NotRegular,
        Failure::Linked,
        Failure::NotASymlink,
        Failure::TooLarge,
        Failure::Unparsable,
        Failure::Io,
    ] {
        results.push(OpResult::Err(f));
    }
    for k in [Kind::File, Kind::Symlink, Kind::Other] {
        results.push(OpResult::Ok(Outcome::Listing(Listing {
            entries: vec![Entry {
                path: "x".into(),
                kind: k,
                size: 0,
                mtime: Time { sec: 0, nsec: 0 },
                ctime: Time { sec: 0, nsec: 0 },
                ino: 0,
                dev: 0,
                nlink: 1,
                uid: None,
                gid: None,
                mode: None,
            }],
            partial: vec![],
            capped: false,
        })));
    }
    let r = Response {
        protocol: PROTOCOL,
        refused: Some(Failure::Io),
        results,
    };
    let back: Response = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
}

/// An older helper predates `first_line` and `capture`: it answers a kind it
/// does not know, as this one answers a kind newer than it, by refusing
/// the whole request, so a desk never reads a partial or guessed answer
/// (PLAN Task 25; a new desk stages its own helper by hash).
#[test]
fn unknown_extraction_kind_refused_whole() {
    let req = serde_json::json!({
        "protocol": ud_read::PROTOCOL,
        "root": "/",
        "ops": [
            { "op": "stat", "path": "" },
            { "op": "read", "path": "etc/hostname", "cap": 64, "extract": { "kind": "future_extract" } },
        ],
    });
    let out: ud_read::Response =
        serde_json::from_str(&ud_read::serve_json(&req.to_string())).unwrap();
    assert_eq!(out.refused, Some(ud_read::Failure::BadRequest));
    assert!(out.results.is_empty());
}

// --- review P250-C3: a bind mount on the last component -----------------------

/// How a namespace with mounts of its own is had here: as the root-ns
/// tests have it (`ud-root/tests/root_ns.rs`), `unshare` where allowed,
/// else `bwrap`.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ns {
    Unshare,
    Bwrap,
}

#[cfg(target_os = "linux")]
fn ns() -> Option<Ns> {
    let ok = |c: &mut Command| {
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if ok(Command::new("unshare").args(["--user", "--map-root-user", "--mount", "true"])) {
        return Some(Ns::Unshare);
    }
    if ok(Command::new("bwrap").args(["--unshare-user", "--uid", "0", "--bind", "/", "/", "true"]))
    {
        return Some(Ns::Bwrap);
    }
    None
}

/// The helper's answer to `req`, run in a mount namespace where each
/// `(source, target)` of `binds` is bind-mounted first.
#[cfg(target_os = "linux")]
fn in_ns(ns: Ns, binds: &[(&Path, &Path)], req: &ud_read::Request) -> ud_read::Response {
    let helper = env!("CARGO_BIN_EXE_ud-read-helper");
    let mut c = match ns {
        Ns::Unshare => {
            let mut script = String::new();
            for i in 0..binds.len() {
                script.push_str(&format!(
                    "mount --bind \"${}\" \"${}\" && ",
                    2 * i + 1,
                    2 * i + 2
                ));
            }
            script.push_str(&format!("exec \"${}\"", 2 * binds.len() + 1));
            let mut c = Command::new("unshare");
            c.args([
                "--user",
                "--map-root-user",
                "--mount",
                "sh",
                "-c",
                &script,
                "sh",
            ]);
            for (s, t) in binds {
                c.arg(s).arg(t);
            }
            c.arg(helper);
            c
        }
        Ns::Bwrap => {
            let mut c = Command::new("bwrap");
            c.args(["--unshare-user", "--uid", "0", "--bind", "/", "/"]);
            for (s, t) in binds {
                c.arg("--bind").arg(s).arg(t);
            }
            c.arg("--").arg(helper);
            c
        }
    };
    let mut child = c
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(req).unwrap())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Owner decision 56: a test that cannot run never passes silently. On a
/// system other than Linux `same_device_bind_mount_on_the_last_component_refused` is compiled out; this ignored test stands
/// in for it, so the run reports it skipped, with the reason.
/// Checked by reading: the build host has no other target installed.
#[cfg(not(target_os = "linux"))]
#[test]
#[ignore = "Linux only: same_device_bind_mount_on_the_last_component_refused needs a Linux mount namespace and openat2"]
fn bind_mount_test_is_linux_only() {}

/// Review P250-C3: a same-device bind mount onto the last component of a
/// read (a file onto `tool/VERSION`, a directory onto `tool/sub`) is
/// refused for a request kept to the root's file system, as exploration
/// refuses it (`RESOLVE_NO_XDEV`); a request not kept to it reads through
/// the mount, which shows the mount is there.
#[test]
#[cfg(target_os = "linux")]
fn same_device_bind_mount_on_the_last_component_refused() {
    use ud_read::{Extract, Failure, Op, OpResult, Outcome, PROTOCOL, Request};
    let Some(ns) = ns() else {
        skip::or_fail(
            skip::ROOT_NS,
            "the whole test",
            "user namespaces are unavailable here (neither `unshare --user --map-root-user \
             --mount` nor `bwrap --unshare-user` works)",
        );
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir_all(root.join("tool/sub")).unwrap();
    std::fs::create_dir_all(root.join("other-dir")).unwrap();
    std::fs::write(root.join("tool/VERSION"), "1.2.3\n").unwrap();
    std::fs::write(root.join("other"), "9.9.9\n").unwrap();
    std::fs::write(root.join("other-dir/f"), "x").unwrap();
    let binds = [
        (root.join("other"), root.join("tool/VERSION")),
        (root.join("other-dir"), root.join("tool/sub")),
    ];
    let binds: Vec<(&Path, &Path)> = binds
        .iter()
        .map(|(s, t)| (s.as_path(), t.as_path()))
        .collect();
    let req = |one_fs: bool, ops: Vec<Op>| Request {
        protocol: PROTOCOL,
        root: root.to_str().unwrap().to_owned(),
        ops,
        one_fs,
    };
    let ops = || {
        vec![
            Op::Read {
                path: "tool/VERSION".into(),
                cap: 64,
                extract: Extract::FirstLine,
            },
            Op::Stat {
                path: "tool/VERSION".into(),
            },
            Op::FirstLine {
                path: "tool/VERSION".into(),
                read: 64,
                line: "9.9.9".into(),
            },
            Op::Enumerate {
                path: "tool/sub".into(),
                depth: 0,
                per_dir_cap: 10,
                total_cap: 10,
            },
        ]
    };
    let free = in_ns(ns, &binds, &req(false, ops()));
    assert_eq!(free.refused, None);
    assert_eq!(
        free.results[0],
        OpResult::Ok(Outcome::Text {
            text: "9.9.9".into()
        }),
        "the bind mount is in place"
    );
    let kept = in_ns(ns, &binds, &req(true, ops()));
    assert_eq!(kept.refused, None);
    for (i, r) in kept.results.iter().enumerate() {
        assert_eq!(r, &OpResult::Err(Failure::OtherFilesystem), "op {i}");
    }
}
