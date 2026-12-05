//! unit: the workspace's rule for tests that cannot run (owner decision
//! 56; reviews P279-C1, P280-C1, P282 C1 and C2), `tests/support/skip.rs`.
//! A skip variable allows a skip only when it is exactly `1`; a skip says
//! which test and which part did not run.
//!
//! **The literal guard.** No scanned source outside the shared module
//! contains the literal substring [`skip::VARIABLE_PREFIX`]. The scanned
//! sources are every `.rs` file under the workspace's `crates/` and
//! `tests/`; the one exception is the shared module, by its exact
//! workspace-relative path `tests/support/skip.rs`. Comments count, and
//! this file is scanned too: its needle, example names and fixtures come
//! from the shared module. A read, enumeration or inspection failure fails
//! the guard, and a symbolic link is refused, so every source under those
//! trees is scanned or the guard fails.
//! It does not prove that a name cannot be assembled at run time, escaped,
//! or supplied from elsewhere: it is a rule on the source text, not a
//! proof about every environment read.
//!
//! **The notice lint** is best effort: see its test.

#[path = "../../../tests/support/reopen.rs"]
mod reopen;
#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The shared module's workspace-relative path: the one exception.
const SHARED: &str = "tests/support/skip.rs";

#[test]
fn a_skip_variable_allows_a_skip_only_when_exactly_1() {
    assert!(skip::permits(Some(OsStr::new("1"))));
    for refused in ["0", "", "true", "yes", "01", " 1", "1 ", "2", "on"] {
        assert!(!skip::permits(Some(OsStr::new(refused))), "{refused:?}");
    }
    assert!(!skip::permits(None), "unset");
}

#[test]
fn a_missing_capability_fails_unless_its_variable_is_1() {
    let decide = |value: Option<&str>| {
        skip::decide(
            value.map(OsStr::new),
            skip::EXAMPLE,
            "the whole test",
            "an example capability is missing",
        )
    };
    for value in [
        None,
        Some("0"),
        Some(""),
        Some("true"),
        Some("yes"),
        Some(" 1"),
    ] {
        let failure = decide(value).expect_err("must fail");
        assert!(
            failure.contains(&format!("set {}=1", skip::EXAMPLE)),
            "{failure}"
        );
        assert!(failure.contains("the whole test"), "{failure}");
    }
    let line = decide(Some("1")).unwrap();
    let want = format!(
        ": the whole test: an example capability is missing ({}=1)",
        skip::EXAMPLE
    );
    assert!(line.ends_with(&want), "{line}");
}

#[test]
fn a_skip_names_the_test_and_the_part() {
    let line = skip::line("the ACL cases", "this file system takes no POSIX ACL");
    assert!(line.starts_with(skip::NOTICE_START), "{line}");
    assert!(
        line.contains("a_skip_names_the_test_and_the_part"),
        "{line}"
    );
    assert!(
        line.ends_with(": the ACL cases: this file system takes no POSIX ACL"),
        "{line}"
    );
}

/// Every `.rs` file under `dir`, recursively (review P283-C1). Each entry
/// is inspected with `symlink_metadata`, and an entry that cannot be
/// inspected is an error, never taken for one outside the scanned set:
/// - a directory is traversed; a regular file named `*.rs` is scanned;
/// - a symbolic link is refused, an error (designer's call: the workspace
///   has none under `crates/` or `tests/`, and following one could leave
///   the tree or loop, while skipping one could hide sources);
/// - anything else named `*.rs` (a FIFO, a device) is refused; anything
///   else not so named is outside the scanned set.
///
/// Any read, enumeration or inspection error is returned.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let kind = std::fs::symlink_metadata(&p)
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", p.display())))?
            .file_type();
        let rust = p.extension().is_some_and(|x| x == "rs");
        if kind.is_symlink() {
            return Err(std::io::Error::other(format!(
                "{}: a symbolic link, which the guard neither follows nor skips",
                p.display()
            )));
        } else if kind.is_dir() {
            rust_files(&p, out)?;
        } else if rust && kind.is_file() {
            out.push(p);
        } else if rust {
            return Err(std::io::Error::other(format!(
                "{}: named like a source but not a regular file",
                p.display()
            )));
        }
    }
    Ok(())
}

/// The scanned sources of the tree at `root` (`crates/` and `tests/`),
/// each with its text and its path relative to `root`.
fn sources(root: &Path) -> std::io::Result<Vec<(PathBuf, String)>> {
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files)?;
    rust_files(&root.join("tests"), &mut files)?;
    files
        .into_iter()
        .map(|f| {
            let text = std::fs::read_to_string(&f)?;
            let rel = f
                .strip_prefix(root)
                .map_err(std::io::Error::other)?
                .to_owned();
            Ok((rel, text))
        })
        .collect()
}

/// `path:line` of every occurrence of the prefix outside the shared module.
fn literal_hits(root: &Path) -> std::io::Result<Vec<String>> {
    let mut hits = Vec::new();
    for (rel, text) in sources(root)? {
        if rel == Path::new(SHARED) {
            continue;
        }
        for (at, _) in text.match_indices(skip::VARIABLE_PREFIX) {
            let line = text[..at].matches('\n').count() + 1;
            hits.push(format!("{}:{line}", rel.display()));
        }
    }
    hits.sort();
    Ok(hits)
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn no_scanned_source_but_the_shared_module_contains_the_prefix() {
    let root = workspace_root();
    let n = sources(&root).expect("the workspace's sources").len();
    assert!(n > 100, "only {n} sources were found");
    let hits = literal_hits(&root).expect("the workspace's sources");
    assert!(
        hits.is_empty(),
        "the skip prefix outside {SHARED}:\n{}",
        hits.join("\n")
    );
}

#[test]
fn the_literal_guard_sees_comments_multiline_uses_and_its_own_source() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let p = skip::VARIABLE_PREFIX;
    let put = |rel: &str, text: String| {
        let f = d.path().join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    put(
        SHARED,
        format!("pub const ROOT_NS: &str = \"{p}ROOT_NS\";\n"),
    );
    // A file that only ends like the shared module's path is not it.
    put(
        "crates/x/tests/support/skip.rs",
        format!("pub const ROOT_NS: &str = \"{p}ROOT_NS\";\n"),
    );
    put(
        "crates/a/src/lib.rs",
        format!("fn f() {{}}\n// set {p}ROOT_NS=1\n"),
    );
    put(
        "crates/b/tests/multi.rs",
        format!("fn f() {{\n    std::env::var_os(\n        \"{p}X\",\n    );\n}}\n"),
    );
    put(
        "crates/c/tests/named.rs",
        format!("const K: &str = \"{p}Y\";\nfn f() {{ let _ = std::env::var(K); }}\n"),
    );
    // The guard's own source is scanned like any other.
    put("crates/ud-core/tests/skip_rule.rs", format!("/* {p}Z */\n"));
    put("crates/d/src/clean.rs", "fn clean() {}\n".to_owned());
    // Outside the scanned set: not a `.rs` file.
    put("crates/e/README.md", format!("{p}DOC\n"));
    assert_eq!(
        literal_hits(d.path()).unwrap(),
        [
            "crates/a/src/lib.rs:2",
            "crates/b/tests/multi.rs:3",
            "crates/c/tests/named.rs:1",
            "crates/ud-core/tests/skip_rule.rs:1",
            "crates/x/tests/support/skip.rs:1",
        ]
    );
    // An enumeration failure fails the guard.
    let missing = d.path().join("no-such-tree");
    assert!(literal_hits(&missing).is_err());
}

/// Review P283-C1: an entry the guard cannot inspect, and a symbolic link,
/// fail it; neither is taken for an entry outside the scanned set.
#[test]
fn the_literal_guard_fails_on_an_entry_it_cannot_inspect() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = || {
        let d = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        for dir in ["crates/a/src", "tests/support"] {
            std::fs::create_dir_all(d.path().join(dir)).unwrap();
        }
        std::fs::write(d.path().join("crates/a/src/lib.rs"), "fn f() {}\n").unwrap();
        d
    };
    // The fixture itself passes.
    let d = fixture();
    assert_eq!(literal_hits(d.path()).unwrap(), Vec::<String>::new());
    // A crate directory that can be listed but not searched: its entries
    // `src` and the like are seen, but cannot be inspected.
    let crate_dir = d.path().join("crates/a");
    // The guard opens it again if the case fails.
    let _open = reopen::Reopen::close(&crate_dir, 0o600, 0o700);
    if std::fs::symlink_metadata(crate_dir.join("src")).is_ok() {
        // Permissions do not bind this account (root): the case cannot be
        // made here.
        skip::report(
            "the unsearchable directory case",
            "this account inspects entries whatever the directory's mode",
        );
    } else {
        let e = literal_hits(d.path()).unwrap_err();
        assert!(e.to_string().contains("crates/a/src"), "{e}");
    }
    std::fs::set_permissions(&crate_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // A symbolic link, to a directory or to a source, is refused.
    for (link, to) in [("crates/b", "a"), ("crates/a/src/link.rs", "lib.rs")] {
        let d = fixture();
        std::os::unix::fs::symlink(to, d.path().join(link)).unwrap();
        let e = literal_hits(d.path()).unwrap_err();
        assert!(e.to_string().contains("symbolic link"), "{link}: {e}");
    }
}

/// The printing macro invocations of `text` with parentheses
/// (`println!`, `eprintln!`, `print!`, `eprint!`, `writeln!`, `write!`),
/// each to its matching parenthesis, however many lines it takes.
fn printing_calls(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    for name in ["println!", "print!", "writeln!", "write!"] {
        let mut from = 0;
        while let Some(i) = text[from..].find(name) {
            let start = from + i;
            from = start + name.len();
            let rest = text[from..].trim_start();
            if !rest.starts_with('(') {
                continue;
            }
            let open = text.len() - rest.len();
            let (mut depth, mut in_str, mut escaped, mut end) = (0usize, false, false, text.len());
            for (k, c) in text[open..].char_indices() {
                match (in_str, escaped, c) {
                    (true, true, _) => escaped = false,
                    (true, false, '\\') => escaped = true,
                    (true, false, '"') => in_str = false,
                    (false, _, '"') => in_str = true,
                    (false, _, '(') => depth += 1,
                    (false, _, ')') => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + k + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let line = text[..start].matches('\n').count() + 1;
            out.push((line, &text[start..end]));
        }
    }
    out
}

/// The notice lint, best effort (review P282 C2): outside the shared
/// module, no printing macro with parentheses whose arguments mention a
/// skip or [`skip::NOTICE_WORD`], and no string literal starting like a skip notice
/// ([`skip::NOTICE_NEEDLES`]). It does not see other macro delimiters
/// (`eprintln! { … }` or `[ … ]`), messages built elsewhere and passed in,
/// custom logging (`tracing` and the like), a character literal `'"'`
/// inside a macro's arguments (which can end its reading early or late),
/// or a capability-dependent early return that prints nothing. It is not a
/// proof that every skip uses the shared rule; the inventory of
/// capability-dependent skips comes from reading the tests.
#[test]
fn notice_lint_best_effort_finds_no_known_notice_form() {
    // The lint finds its fixture.
    let calls = printing_calls(skip::NOTICE_FIXTURE);
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.to_lowercase().contains("skip"));
    let mut found = Vec::new();
    for (rel, text) in sources(&workspace_root()).expect("the workspace's sources") {
        if rel == Path::new(SHARED) {
            continue;
        }
        for (line, call) in printing_calls(&text) {
            if call.to_lowercase().contains("skip") || call.contains(skip::NOTICE_WORD) {
                found.push(format!("{}:{line}: prints a skip notice", rel.display()));
            }
        }
        for needle in skip::NOTICE_NEEDLES {
            for (at, _) in text.match_indices(needle) {
                let line = text[..at].matches('\n').count() + 1;
                found.push(format!("{}:{line}: a skip notice's text", rel.display()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "notice forms outside {SHARED}:\n{}",
        found.join("\n")
    );
}
