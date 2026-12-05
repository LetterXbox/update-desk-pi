//! PLAN Task 21d, on a real filesystem: the read contract (DESIGN 3.7.0)
//! and the helper's requests. A hook between steps changes the tree.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ud_read::{
    Extract, Failure, Kind, Op, OpResult, Outcome, PROTOCOL, Problem, Request, Response, Step,
    Walk, serve_with,
};

const WALKS: [Walk; 2] = [Walk::Native, Walk::PerComponent];

fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn req(root: &Path, ops: Vec<Op>) -> Request {
    Request {
        protocol: PROTOCOL,
        root: root.to_str().unwrap().to_owned(),
        ops,
        one_fs: false,
    }
}

fn run(root: &Path, walk: Walk, ops: Vec<Op>, hook: &dyn Fn(&Step<'_>)) -> Response {
    serve_with(&req(root, ops), walk, hook)
}

fn one(root: &Path, walk: Walk, op: Op, hook: &dyn Fn(&Step<'_>)) -> OpResult {
    let r = run(root, walk, vec![op], hook);
    assert_eq!(r.refused, None);
    r.results.into_iter().next().unwrap()
}

fn read_json(path: &str, cap: u64) -> Op {
    Op::Read {
        path: path.into(),
        cap,
        extract: Extract::JsonPointers {
            pointers: vec!["/a".into(), "/missing".into()],
        },
    }
}

fn contains(path: &str, cap: u64, needle: &str) -> Op {
    Op::Contains {
        path: path.into(),
        cap,
        needle: needle.into(),
    }
}

fn enumerate(path: &str, depth: u32) -> Op {
    Op::Enumerate {
        path: path.into(),
        depth,
        per_dir_cap: 100,
        total_cap: 1000,
    }
}

fn fifo(p: &Path) {
    nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits(0o600).unwrap()).unwrap();
}

fn listing(r: OpResult) -> ud_read::Listing {
    match r {
        OpResult::Ok(Outcome::Listing(l)) => l,
        other => panic!("{other:?}"),
    }
}

fn nothing(_: &Step<'_>) {}

#[test]
fn reads_extract_fields_only() {
    let d = tmp();
    std::fs::write(
        d.path().join("f.json"),
        br#"{"a":{"b":[1,2]},"secret":"x"}"#,
    )
    .unwrap();
    for walk in WALKS {
        match one(d.path(), walk, read_json("f.json", 1024), &nothing) {
            OpResult::Ok(Outcome::Fields { fields, .. }) => {
                assert_eq!(fields.len(), 2);
                assert!(fields[0].present);
                assert_eq!(fields[0].value, serde_json::json!({"b":[1,2]}));
                assert!(!fields[1].present);
                assert!(!format!("{fields:?}").contains("secret"));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn regular_file_swapped_for_symlink_fifo_or_dir_refused() {
    for walk in WALKS {
        for (swap, want) in [
            ("symlink", Failure::Symlink),
            ("fifo", Failure::NotRegular),
            ("dir", Failure::NotRegular),
        ] {
            let d = tmp();
            let root = d.path().join("root");
            std::fs::create_dir_all(root.join("sub")).unwrap();
            let outside = d.path().join("outside.json");
            std::fs::write(&outside, br#"{"a":"outside"}"#).unwrap();
            let f = root.join("sub/f.json");
            std::fs::write(&f, br#"{"a":"inside"}"#).unwrap();
            for op in [
                read_json("sub/f.json", 1024),
                contains("sub/f.json", 1024, "a"),
            ] {
                std::fs::write(&f, br#"{"a":"inside"}"#).unwrap();
                let (f2, o2) = (f.clone(), outside.clone());
                let hook = move |s: &Step<'_>| {
                    if *s == (Step::BeforeOpen { path: "sub/f.json" }) {
                        std::fs::remove_file(&f2).unwrap();
                        match swap {
                            "symlink" => std::os::unix::fs::symlink(&o2, &f2).unwrap(),
                            "fifo" => fifo(&f2),
                            _ => std::fs::create_dir(&f2).unwrap(),
                        }
                    }
                };
                assert_eq!(
                    one(&root, walk, op, &hook),
                    OpResult::Err(want),
                    "{walk:?} {swap}"
                );
                match swap {
                    "dir" => std::fs::remove_dir(&f).unwrap(),
                    _ => std::fs::remove_file(&f).unwrap(),
                }
            }
        }
    }
}

#[test]
fn hard_linked_file_refused() {
    let d = tmp();
    std::fs::write(d.path().join("f"), b"{}").unwrap();
    std::fs::hard_link(d.path().join("f"), d.path().join("g")).unwrap();
    assert_eq!(
        one(d.path(), Walk::Native, read_json("f", 64), &nothing),
        OpResult::Err(Failure::Linked)
    );
}

#[test]
fn entry_type_change_during_listing_partial() {
    for walk in WALKS {
        for replace_with_dir in [false, true] {
            let d = tmp();
            let root = d.path().join("root");
            std::fs::create_dir_all(root.join("a/inner")).unwrap();
            std::fs::create_dir_all(root.join("b")).unwrap();
            std::fs::write(root.join("a/inner/x"), b"").unwrap();
            let elsewhere = d.path().join("elsewhere");
            std::fs::create_dir_all(elsewhere.join("planted")).unwrap();
            let (a, moved, e2) = (root.join("a"), d.path().join("moved"), elsewhere.clone());
            let hook = move |s: &Step<'_>| {
                if *s == (Step::BeforeDescend { path: "a" }) {
                    std::fs::rename(&a, &moved).unwrap();
                    if replace_with_dir {
                        std::fs::create_dir(&a).unwrap();
                        std::fs::create_dir(a.join("planted")).unwrap();
                    } else {
                        std::os::unix::fs::symlink(&e2, &a).unwrap();
                    }
                }
            };
            let l = listing(one(&root, walk, enumerate("", 2), &hook));
            assert!(!l.complete());
            assert!(
                l.partial
                    .iter()
                    .any(|p| p.path == "a" && p.problem == Problem::TypeChanged),
                "{l:?}"
            );
            // Nothing beneath the changed entry is listed; the rest is.
            assert!(l.entries.iter().all(|e| !e.path.starts_with("a/")), "{l:?}");
            assert!(l.entries.iter().any(|e| e.path == "b"));
        }
    }
}

#[test]
fn listing_reports_types_times_and_identity() {
    let d = tmp();
    std::fs::create_dir_all(d.path().join("dir/sub")).unwrap();
    std::fs::write(d.path().join("dir/file"), b"12345").unwrap();
    std::os::unix::fs::symlink("/nonexistent", d.path().join("dir/link")).unwrap();
    fifo(&d.path().join("dir/pipe"));
    let l = listing(one(d.path(), Walk::Native, enumerate("dir", 0), &nothing));
    assert!(l.complete());
    let kinds: Vec<_> = l
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("dir/file", Kind::File),
            ("dir/link", Kind::Symlink),
            ("dir/pipe", Kind::Other),
            ("dir/sub", Kind::Dir),
        ]
    );
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(d.path().join("dir/file")).unwrap();
    let f = &l.entries[0];
    assert_eq!((f.size, f.ino, f.dev, f.nlink), (5, m.ino(), m.dev(), 1));
    assert_eq!((f.mtime.sec, f.mtime.nsec), (m.mtime(), m.mtime_nsec()));
    assert_eq!((f.ctime.sec, f.ctime.nsec), (m.ctime(), m.ctime_nsec()));
}

#[test]
fn read_never_leaves_configured_root() {
    for walk in WALKS {
        let d = tmp();
        let root = d.path().join("root");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::write(d.path().join("outside.json"), br#"{"a":"outside"}"#).unwrap();
        std::fs::create_dir(d.path().join("outdir")).unwrap();
        std::fs::write(d.path().join("outdir/x.json"), br#"{"a":"outside"}"#).unwrap();
        std::os::unix::fs::symlink(d.path().join("outside.json"), root.join("l.json")).unwrap();
        std::os::unix::fs::symlink(d.path().join("outdir"), root.join("dl")).unwrap();
        std::os::unix::fs::symlink("../outdir", root.join("real/up")).unwrap();
        let r = run(
            &root,
            walk,
            vec![
                read_json("l.json", 1024),
                read_json("dl/x.json", 1024),
                read_json("real/up/x.json", 1024),
                enumerate("dl", 0),
                contains("l.json", 1024, "outside"),
                Op::Stat {
                    path: "l.json".into(),
                },
                Op::Readlink { path: "dl".into() },
            ],
            &nothing,
        );
        assert_eq!(r.refused, None);
        let res = r.results;
        for (i, want) in [
            Failure::Symlink,
            Failure::Symlink,
            Failure::Symlink,
            Failure::Symlink,
            Failure::Symlink,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(res[i], OpResult::Err(want), "{walk:?} op {i}");
        }
        // A link is described, never followed.
        match &res[5] {
            OpResult::Ok(Outcome::Entry(e)) => assert_eq!(e.kind, Kind::Symlink),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            res[6],
            OpResult::Ok(Outcome::Link {
                target: d.path().join("outdir").to_str().unwrap().to_owned()
            })
        );
        // Paths that would leave the root are refused outright.
        for bad in [
            "../outside.json",
            "/etc/passwd",
            "real/../l.json",
            "real//x",
            "./x",
        ] {
            let r = run(&root, walk, vec![read_json(bad, 1024)], &nothing);
            assert_eq!(r.refused, Some(Failure::BadRequest), "{bad}");
        }
    }
}

#[test]
fn oversized_file_refused_not_truncated() {
    let d = tmp();
    let body = br#"{"a":"0123456789"}"#;
    std::fs::write(d.path().join("f.json"), body).unwrap();
    let n = body.len() as u64;
    assert!(matches!(
        one(d.path(), Walk::Native, read_json("f.json", n), &nothing),
        OpResult::Ok(Outcome::Fields { .. })
    ));
    for op in [read_json("f.json", n - 1), contains("f.json", n - 1, "a")] {
        assert_eq!(
            one(d.path(), Walk::Native, op, &nothing),
            OpResult::Err(Failure::TooLarge)
        );
    }
    // A file that grows after its size was checked is refused too.
    let f = d.path().join("g.json");
    std::fs::write(&f, body).unwrap();
    let f2 = f.clone();
    let grow = move |s: &Step<'_>| {
        if *s == (Step::BeforeOpen { path: "g.json" }) {
            std::fs::write(&f2, br#"{"a":"0123456789","b":"more"}"#).unwrap();
        }
    };
    assert_eq!(
        one(d.path(), Walk::Native, read_json("g.json", n), &grow),
        OpResult::Err(Failure::TooLarge)
    );
}

#[test]
fn fifo_does_not_block() {
    let d = tmp();
    fifo(&d.path().join("p"));
    let root = d.path().to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = run(
            &root,
            Walk::Native,
            vec![read_json("p", 64), contains("p", 64, "x")],
            &nothing,
        );
        tx.send(r).unwrap();
    });
    let r = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the read returned without a writer");
    assert_eq!(
        r.results,
        [
            OpResult::Err(Failure::NotRegular),
            OpResult::Err(Failure::NotRegular)
        ]
    );
}

#[test]
fn helper_refuses_path_outside_root() {
    let d = tmp();
    std::fs::write(d.path().join("f.json"), b"{}").unwrap();
    for walk in WALKS {
        for root in ["relative", "/a/../b", "/a/", "//a", "/a/./b", ""] {
            let r = serve_with(
                &Request {
                    protocol: PROTOCOL,
                    root: root.into(),
                    ops: vec![read_json("f.json", 64)],
                    one_fs: false,
                },
                walk,
                &nothing,
            );
            assert_eq!(r.refused, Some(Failure::BadRequest), "{root:?}");
        }
        for path in ["..", "../f.json", "/f.json", "a/", "a\0b"] {
            for op in [
                read_json(path, 64),
                enumerate(path, 0),
                Op::Stat { path: path.into() },
                Op::Readlink { path: path.into() },
                contains(path, 64, "x"),
            ] {
                let r = run(d.path(), walk, vec![op], &nothing);
                assert_eq!(r.refused, Some(Failure::BadRequest), "{path:?}");
            }
        }
    }
}

#[test]
fn helper_refuses_symlink_components() {
    for walk in WALKS {
        let d = tmp();
        let real = d.path().join("real");
        std::fs::create_dir_all(real.join("a/b")).unwrap();
        std::fs::write(real.join("a/b/f.json"), br#"{"a":1}"#).unwrap();
        // A link in the root's own path.
        std::os::unix::fs::symlink(&real, d.path().join("link")).unwrap();
        let r = run(
            &d.path().join("link"),
            walk,
            vec![read_json("a/b/f.json", 64)],
            &nothing,
        );
        assert_eq!(r.refused, Some(Failure::Symlink), "{walk:?}");
        let r = run(
            &d.path().join("link/a"),
            walk,
            vec![enumerate("", 0)],
            &nothing,
        );
        assert_eq!(r.refused, Some(Failure::Symlink), "{walk:?}");
        // A link in a component beneath the root.
        std::os::unix::fs::symlink(real.join("a/b"), real.join("a/lb")).unwrap();
        for op in [read_json("a/lb/f.json", 64), enumerate("a/lb", 0)] {
            assert_eq!(
                one(&real, walk, op, &nothing),
                OpResult::Err(Failure::Symlink),
                "{walk:?}"
            );
        }
    }
}

#[test]
fn helper_symlink_swap_race_refused() {
    for walk in WALKS {
        let d = tmp();
        let root = d.path().join("root");
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/f.json"), br#"{"a":"inside"}"#).unwrap();
        std::fs::create_dir(d.path().join("evil")).unwrap();
        std::fs::write(d.path().join("evil/f.json"), br#"{"a":"evil"}"#).unwrap();
        // The directory is swapped for a link once it is open: the read
        // stays on the held directory.
        let (dir, aside, evil) = (
            root.join("dir"),
            d.path().join("aside"),
            d.path().join("evil"),
        );
        let hook = move |s: &Step<'_>| {
            if *s == (Step::BeforeOpen { path: "dir/f.json" }) {
                std::fs::rename(&dir, &aside).unwrap();
                std::os::unix::fs::symlink(&evil, &dir).unwrap();
            }
        };
        match one(&root, walk, read_json("dir/f.json", 64), &hook) {
            OpResult::Ok(Outcome::Fields { fields, .. }) => {
                assert_eq!(fields[0].value, serde_json::json!("inside"), "{walk:?}");
            }
            other => panic!("{other:?}"),
        }
        // Now the link is in place before the walk: refused.
        assert_eq!(
            one(&root, walk, read_json("dir/f.json", 64), &nothing),
            OpResult::Err(Failure::Symlink),
            "{walk:?}"
        );
    }
}

#[test]
fn helper_caps_size_and_entries() {
    let d = tmp();
    std::fs::create_dir(d.path().join("big")).unwrap();
    for i in 0..10 {
        std::fs::create_dir(d.path().join(format!("big/d{i}"))).unwrap();
        for j in 0..3 {
            std::fs::write(d.path().join(format!("big/d{i}/f{j}")), b"").unwrap();
        }
    }
    for walk in WALKS {
        // Per directory: the rest of that directory is not read.
        let l = listing(one(
            d.path(),
            walk,
            Op::Enumerate {
                path: "big".into(),
                depth: 1,
                per_dir_cap: 2,
                total_cap: 1000,
            },
            &nothing,
        ));
        assert!(
            l.partial
                .iter()
                .any(|p| p.path == "big" && p.problem == Problem::Capped)
        );
        assert_eq!(l.entries.iter().filter(|e| e.kind == Kind::Dir).count(), 2);
        assert_eq!(l.entries.iter().filter(|e| e.kind == Kind::File).count(), 4);
        // In all.
        let l = listing(one(
            d.path(),
            walk,
            Op::Enumerate {
                path: "big".into(),
                depth: 1,
                per_dir_cap: 100,
                total_cap: 7,
            },
            &nothing,
        ));
        assert!(l.capped && !l.complete());
        assert_eq!(l.entries.len(), 7);
        // Requests beyond the fixed limits are refused.
        for op in [
            read_json("x", ud_read::limits::READ_CAP + 1),
            Op::Enumerate {
                path: String::new(),
                depth: ud_read::limits::DEPTH + 1,
                per_dir_cap: 1,
                total_cap: 1,
            },
            Op::Enumerate {
                path: String::new(),
                depth: 0,
                per_dir_cap: 1,
                total_cap: ud_read::limits::ENTRIES + 1,
            },
            Op::Read {
                path: "x".into(),
                cap: 1,
                extract: Extract::JsonPointers {
                    pointers: vec![String::new()],
                },
            },
        ] {
            let r = run(d.path(), walk, vec![op], &nothing);
            assert_eq!(r.refused, Some(Failure::BadRequest));
        }
    }
}

#[test]
fn response_budget_caps_a_large_listing() {
    let d = tmp();
    let names = 40_000;
    for i in 0..names {
        std::fs::File::create(d.path().join(format!("entry-with-a-longer-name-{i:06}"))).unwrap();
    }
    for walk in WALKS {
        let r = run(
            d.path(),
            walk,
            vec![
                Op::Enumerate {
                    path: String::new(),
                    depth: 0,
                    per_dir_cap: 100_000,
                    total_cap: 100_000,
                },
                Op::Stat {
                    path: String::new(),
                },
            ],
            &nothing,
        );
        let size = serde_json::to_vec(&r).unwrap().len();
        assert!(size <= ud_read::limits::RESPONSE_BYTES, "{size}");
        let l = listing(r.results[0].clone());
        assert!(l.capped && !l.complete());
        assert!(!l.entries.is_empty() && l.entries.len() < names);
        // The next operation keeps its place: answered if what is left
        // holds it, otherwise a failure, for which room was kept.
        assert!(
            matches!(
                r.results[1],
                OpResult::Ok(Outcome::Entry(_)) | OpResult::Err(Failure::TooLarge)
            ),
            "{:?}",
            r.results[1]
        );
    }
}

/// Review P97-C2: one large result does not push the response past its
/// bound however many operations follow, and every operation still has
/// its result, in order.
#[test]
fn response_bound_holds_for_a_full_batch() {
    let d = tmp();
    for i in 0..40_000 {
        std::fs::File::create(d.path().join(format!("entry-with-a-longer-name-{i:06}"))).unwrap();
    }
    for walk in WALKS {
        let mut ops = vec![Op::Enumerate {
            path: String::new(),
            depth: 0,
            per_dir_cap: 100_000,
            total_cap: 100_000,
        }];
        let n = ud_read::limits::OPS - 2;
        for i in 0..n {
            ops.push(Op::Stat {
                path: format!("absent-{i}"),
            });
        }
        ops.push(Op::Stat {
            path: String::new(),
        });
        let r = run(d.path(), walk, ops, &nothing);
        let size = serde_json::to_vec(&r).unwrap().len();
        assert!(size <= ud_read::limits::RESPONSE_BYTES, "{size}");
        assert_eq!(r.results.len(), ud_read::limits::OPS);
        assert!(listing(r.results[0].clone()).capped);
        assert!(
            r.results[1..=n]
                .iter()
                .all(|x| *x == OpResult::Err(Failure::NotFound))
        );
        assert!(matches!(r.results[n + 1], OpResult::Ok(Outcome::Entry(_))));
    }
}

/// Review P97-C3: names that are not UTF-8 count toward the caps, mark
/// the listing once, and a small total never scans a large directory
/// whole.
#[test]
fn enumeration_bounded_by_its_caps_whatever_the_names() {
    use std::os::unix::ffi::OsStrExt;
    let d = tmp();
    std::fs::create_dir(d.path().join("bad")).unwrap();
    for i in 0..50u8 {
        let name = [b'x', 0xff, b'a' + i % 26, b'a' + i / 26];
        std::fs::File::create(
            d.path()
                .join("bad")
                .join(std::ffi::OsStr::from_bytes(&name)),
        )
        .unwrap();
    }
    std::fs::create_dir(d.path().join("many")).unwrap();
    for i in 0..1000 {
        std::fs::File::create(d.path().join(format!("many/f{i:04}"))).unwrap();
    }
    for walk in WALKS {
        let l = listing(one(
            d.path(),
            walk,
            Op::Enumerate {
                path: "bad".into(),
                depth: 0,
                per_dir_cap: 10,
                total_cap: 1000,
            },
            &nothing,
        ));
        assert!(l.entries.is_empty());
        let marks: Vec<_> = l.partial.iter().map(|p| p.problem).collect();
        assert_eq!(marks, [Problem::BadName, Problem::Capped], "{l:?}");
        let l = listing(one(
            d.path(),
            walk,
            Op::Enumerate {
                path: "many".into(),
                depth: 0,
                per_dir_cap: 100_000,
                total_cap: 1,
            },
            &nothing,
        ));
        assert_eq!(l.entries.len(), 1);
        assert!(l.capped && l.partial.is_empty());
        // A per-directory cap past the fixed limit is refused.
        let r = run(
            d.path(),
            walk,
            vec![Op::Enumerate {
                path: "many".into(),
                depth: 0,
                per_dir_cap: ud_read::limits::ENTRIES + 1,
                total_cap: 1,
            }],
            &nothing,
        );
        assert_eq!(r.refused, Some(Failure::BadRequest));
    }
}

/// Reviews P98-C1, P99-C1: the names a listing meets, valid or not, use
/// up one budget shared by every directory in it. Counted with the
/// `NameRead` hook, the names read are at most the total plus one probe
/// per directory opened, whatever the names.
#[test]
fn scan_budget_shared_across_directories() {
    use std::cell::RefCell;
    use std::os::unix::ffi::OsStrExt;
    // `a` holds `in_a` names that are not UTF-8, `b` eight.
    for (in_a, reads, listed, marks) in [
        // `a` meets exactly what is left (8 of 10): it ends normally.
        // `b` is opened and read once, as a probe, and the listing is
        // capped there.
        (
            8u8,
            [("top", 2), ("top/a", 8), ("top/b", 1)].as_slice(),
            2,
            [("top/a", Problem::BadName)].as_slice(),
        ),
        // `a` reads one name past what is left: the budget is used up
        // inside it, the listing stops, and `b`, already met in `top`,
        // is dropped unread.
        (
            9,
            [("top", 2), ("top/a", 9)].as_slice(),
            1,
            [("top/a", Problem::BadName)].as_slice(),
        ),
    ] {
        let d = tmp();
        for (sub, n) in [("a", in_a), ("b", 8)] {
            std::fs::create_dir_all(d.path().join("top").join(sub)).unwrap();
            for i in 0..n {
                let name = [b'x', 0xff, b'a' + i];
                std::fs::File::create(
                    d.path()
                        .join("top")
                        .join(sub)
                        .join(std::ffi::OsStr::from_bytes(&name)),
                )
                .unwrap();
            }
        }
        for walk in WALKS {
            let read: RefCell<Vec<String>> = RefCell::new(Vec::new());
            let count = |s: &Step<'_>| {
                if let Step::NameRead { dir } = s {
                    read.borrow_mut().push((*dir).to_owned());
                }
            };
            let l = listing(one(
                d.path(),
                walk,
                Op::Enumerate {
                    path: "top".into(),
                    depth: 1,
                    per_dir_cap: 10,
                    total_cap: 10,
                },
                &count,
            ));
            let read = read.into_inner();
            let per_dir: Vec<(&str, usize)> = ["top", "top/a", "top/b"]
                .into_iter()
                .map(|d| (d, read.iter().filter(|r| *r == d).count()))
                .filter(|(_, n)| *n > 0)
                .collect();
            assert_eq!(per_dir, reads, "{walk:?} {in_a}");
            // Never more than the total and one probe per directory.
            assert!(read.len() <= 10 + 3, "{walk:?} {in_a}");
            assert_eq!(l.entries.len(), listed, "{walk:?} {in_a}: {l:?}");
            assert!(l.capped, "{walk:?} {in_a}");
            let got: Vec<_> = l
                .partial
                .iter()
                .map(|p| (p.path.as_str(), p.problem))
                .collect();
            assert_eq!(got, marks, "{walk:?} {in_a}");
        }
    }
}

/// Review P100-C1: when what is left of the budget equals the directory's
/// own cap, a probe past both marks the directory and caps the listing,
/// and nothing beneath is entered.
#[test]
fn budget_equal_to_the_directory_cap_stops_the_listing() {
    use std::cell::RefCell;
    let d = tmp();
    for sub in ["a", "b", "c"] {
        std::fs::create_dir_all(d.path().join("top").join(sub)).unwrap();
    }
    for walk in WALKS {
        let read: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let descended: RefCell<usize> = RefCell::new(0);
        let count = |s: &Step<'_>| match s {
            Step::NameRead { dir } => read.borrow_mut().push((*dir).to_owned()),
            Step::BeforeDescend { .. } => *descended.borrow_mut() += 1,
            _ => {}
        };
        let l = listing(one(
            d.path(),
            walk,
            Op::Enumerate {
                path: "top".into(),
                depth: 1,
                per_dir_cap: 2,
                total_cap: 2,
            },
            &count,
        ));
        assert_eq!(read.into_inner(), ["top", "top", "top"], "{walk:?}");
        assert_eq!(*descended.borrow(), 0, "{walk:?}");
        assert_eq!(l.entries.len(), 2);
        assert!(l.capped, "{walk:?}: {l:?}");
        let got: Vec<_> = l
            .partial
            .iter()
            .map(|p| (p.path.as_str(), p.problem))
            .collect();
        assert_eq!(got, [("top", Problem::Capped)], "{walk:?}");
    }
}

/// PLAN Task 21c (DESIGN 3.7.4): a launcher's first line is checked
/// reading only its first bytes, whatever its size; nothing of it is
/// returned, and the read contract still holds.
#[test]
fn first_line_checked_without_reading_the_file() {
    let d = tmp();
    let big = format!("#!/bin/sh\n{}", "x".repeat(4 * 1024 * 1024));
    std::fs::write(d.path().join("launcher"), &big).unwrap();
    std::fs::write(d.path().join("exact"), "#!/bin/sh").unwrap();
    std::fs::write(d.path().join("bash"), "#!/bin/bash\n").unwrap();
    std::fs::write(d.path().join("longer"), "#!/bin/shx\n").unwrap();
    std::os::unix::fs::symlink(d.path().join("launcher"), d.path().join("link")).unwrap();
    fifo(&d.path().join("pipe"));
    let first = |path: &str| Op::FirstLine {
        path: path.into(),
        read: 64,
        line: "#!/bin/sh".into(),
    };
    for walk in WALKS {
        for (path, want) in [
            (
                "launcher",
                OpResult::Ok(Outcome::FirstLine { matches: true }),
            ),
            ("exact", OpResult::Ok(Outcome::FirstLine { matches: true })),
            ("bash", OpResult::Ok(Outcome::FirstLine { matches: false })),
            (
                "longer",
                OpResult::Ok(Outcome::FirstLine { matches: false }),
            ),
            ("link", OpResult::Err(Failure::Symlink)),
            ("pipe", OpResult::Err(Failure::NotRegular)),
        ] {
            assert_eq!(
                one(d.path(), walk, first(path), &nothing),
                want,
                "{walk:?} {path}"
            );
        }
    }
    // The request's own limits.
    for op in [
        Op::FirstLine {
            path: "launcher".into(),
            read: ud_read::limits::HEAD + 1,
            line: "#!/bin/sh".into(),
        },
        Op::FirstLine {
            path: "launcher".into(),
            read: 9,
            line: "#!/bin/sh".into(),
        },
        Op::FirstLine {
            path: "launcher".into(),
            read: 64,
            line: "a\nb".into(),
        },
    ] {
        assert_eq!(
            run(d.path(), Walk::Native, vec![op], &nothing).refused,
            Some(Failure::BadRequest)
        );
    }
}

/// The card checker's additions (PLAN Task 25): an entry's owner and
/// permission bits, and a file's first line or one captured group, never
/// more than a short text.
#[test]
fn entries_carry_owner_and_mode_and_text_extractions_stay_short() {
    let d = tmp();
    let root = d.path();
    std::fs::write(root.join("VERSION"), "1.4.2\r\nrest of the file\n").unwrap();
    std::fs::write(root.join("app.txt"), "name: demo\nversion = \"2.0.1\"\n").unwrap();
    std::fs::write(root.join("long"), "x".repeat(400)).unwrap();
    std::fs::set_permissions(root.join("VERSION"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let uid =
        std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(root.join("VERSION")).unwrap());
    for walk in WALKS {
        match one(
            root,
            walk,
            Op::Stat {
                path: "VERSION".into(),
            },
            &|_| {},
        ) {
            OpResult::Ok(Outcome::Entry(e)) => {
                assert_eq!((e.uid, e.mode), (Some(uid), Some(0o640)));
            }
            other => panic!("{other:?}"),
        }
        let read = |path: &str, extract: Extract| Op::Read {
            path: path.into(),
            cap: 4096,
            extract,
        };
        assert_eq!(
            one(root, walk, read("VERSION", Extract::FirstLine), &|_| {}),
            OpResult::Ok(Outcome::Text {
                text: "1.4.2".into()
            })
        );
        let cap = |p: &str| Extract::Capture { pattern: p.into() };
        assert_eq!(
            one(
                root,
                walk,
                read("app.txt", cap(r#"version = "([^"]+)""#)),
                &|_| {}
            ),
            OpResult::Ok(Outcome::Text {
                text: "2.0.1".into()
            })
        );
        assert_eq!(
            one(root, walk, read("app.txt", cap(r"release (\d+)")), &|_| {}),
            OpResult::Err(Failure::Unparsable)
        );
        assert_eq!(
            one(root, walk, read("long", Extract::FirstLine), &|_| {}),
            OpResult::Err(Failure::TooLarge)
        );
    }
    // A pattern without exactly one group, or too long, is refused whole.
    for p in ["no group", "(a)(b)", &format!("({})", "a".repeat(250))] {
        let r = run(
            root,
            Walk::Native,
            vec![Op::Read {
                path: "app.txt".into(),
                cap: 4096,
                extract: Extract::Capture { pattern: p.into() },
            }],
            &|_| {},
        );
        assert_eq!(r.refused, Some(Failure::BadRequest), "{p}");
    }
}

/// A file's whole text, within the cap; not text, or larger, is refused.
#[test]
fn text_extraction_bounded() {
    let d = tmp();
    let root = d.path();
    std::fs::write(root.join("unit"), "[Service]\nExecStart=/bin/true\n").unwrap();
    std::fs::write(root.join("bin"), [0xff, 0xfe, 0x00]).unwrap();
    let read = |path: &str, cap: u64| Op::Read {
        path: path.into(),
        cap,
        extract: Extract::Text,
    };
    for walk in WALKS {
        assert_eq!(
            one(root, walk, read("unit", 4096), &|_| {}),
            OpResult::Ok(Outcome::Text {
                text: "[Service]\nExecStart=/bin/true\n".into()
            })
        );
        assert_eq!(
            one(root, walk, read("unit", 8), &|_| {}),
            OpResult::Err(Failure::TooLarge)
        );
        assert_eq!(
            one(root, walk, read("bin", 4096), &|_| {}),
            OpResult::Err(Failure::Unparsable)
        );
    }
}

/// Owner decision 56: a test that cannot run never passes silently. On a
/// system other than Linux `other_filesystem_under_a_root_refused` is compiled out; this ignored test stands
/// in for it, so the run reports it skipped, with the reason.
/// Checked by reading: the build host has no other target installed.
#[cfg(not(target_os = "linux"))]
#[test]
#[ignore = "Linux only: other_filesystem_under_a_root_refused needs Linux mounts and openat2"]
fn other_filesystem_test_is_linux_only() {}

/// Review P248-C3: a request that keeps to the root's file system
/// (`one_fs`, an assistant card's installed read) enters no other beneath
/// it, exploration's mount boundary: here `/proc` under a root of `/`, as
/// exploration's own test uses it; a bind mount is refused the same way.
/// The way to the root itself may cross mounts, and a request without it
/// (the checker's host facts) reads across them as before.
#[test]
#[cfg(target_os = "linux")]
fn other_filesystem_under_a_root_refused() {
    let one_fs = |root: &str, walk: Walk, op: Op| -> OpResult {
        let r = serve_with(
            &Request {
                protocol: PROTOCOL,
                root: root.into(),
                ops: vec![op],
                one_fs: true,
            },
            walk,
            &nothing,
        );
        assert_eq!(r.refused, None);
        r.results.into_iter().next().unwrap()
    };
    for walk in WALKS {
        for op in [
            Op::Read {
                path: "proc/version".into(),
                cap: 4096,
                extract: Extract::FirstLine,
            },
            Op::FirstLine {
                path: "proc/version".into(),
                read: 64,
                line: "x".into(),
            },
            Op::Stat {
                path: "proc".into(),
            },
            enumerate("proc", 0),
            enumerate("proc/self", 0),
        ] {
            assert_eq!(
                one_fs("/", walk, op.clone()),
                OpResult::Err(Failure::OtherFilesystem),
                "{walk:?} {op:?}"
            );
        }
        // A root on that file system is read as usual.
        assert!(matches!(
            one_fs("/proc", walk, enumerate("", 0)),
            OpResult::Ok(Outcome::Listing(_))
        ));
        // Without the boundary, as the host facts read, `/proc` is read.
        assert!(matches!(
            one(
                Path::new("/"),
                walk,
                Op::Stat {
                    path: "proc".into()
                },
                &nothing
            ),
            OpResult::Ok(Outcome::Entry(_))
        ));
    }
}

/// Review P252-C2: a request of another protocol is refused before
/// anything is opened (a root that is not there answers `BadRequest`,
/// not `NotFound`), so a helper of another build reads nothing.
#[test]
fn another_protocol_is_refused_before_anything_is_opened() {
    for protocol in [PROTOCOL - 1, PROTOCOL + 1] {
        let r = serve_with(
            &Request {
                protocol,
                root: "/nonexistent-root-for-this-test".into(),
                ops: vec![enumerate("", 0)],
                one_fs: true,
            },
            Walk::Native,
            &|s| panic!("{s:?}: nothing is opened"),
        );
        assert_eq!(r.refused, Some(Failure::BadRequest), "{protocol}");
    }
}
