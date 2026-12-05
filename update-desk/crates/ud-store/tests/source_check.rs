//! PLAN Task 21b `no_deferred_close_or_raw_handles_in_source` (review
//! P93-C1). A regression tripwire, not a proof of ownership: connections
//! close only with `sqlite3_close` (rusqlite's `Connection::close` and
//! `Drop`), and raw statements, BLOB handles and backups, which would keep
//! a connection open, are made nowhere but in one named test of the
//! store's VFS module, which uses them on purpose (review P95-C2).

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_deferred_close_or_raw_handles_in_source() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    assert!(files.len() > 50, "found {} source files", files.len());
    let vfs = crates.join("ud-store/src/vfs.rs");
    let raws = [
        "sqlite3_prepare",
        "sqlite3_blob_open",
        "sqlite3_backup_init",
    ];
    for f in files {
        let mut text = std::fs::read_to_string(&f).unwrap();
        assert!(
            !text.contains(&["sqlite3_close", "_v2"].concat()),
            "{} defers a close",
            f.display()
        );
        if f == vfs {
            let (exempt, rest) = without_exempt_test(&text);
            assert!(
                exempt.contains("sqlite3_prepare") && exempt.contains("sqlite3_backup_init"),
                "the exempt test no longer makes the raw handles it is exempt for"
            );
            text = rest;
        }
        for raw in raws {
            assert!(!text.contains(raw), "{} makes a raw {raw}", f.display());
        }
    }
}

/// The one test allowed raw handles, and the rest of `vfs.rs` without it.
fn without_exempt_test(text: &str) -> (String, String) {
    let tests = text
        .find("#[cfg(test)]\nmod tests {")
        .expect("vfs.rs has its test module");
    let start = text
        .find("    fn busy_close_keeps_registration()")
        .expect("vfs.rs has the exempt test");
    assert!(start > tests, "the exempt test is inside the test module");
    let end = start
        + ["\n    #[test]", "\n    /// "]
            .iter()
            .filter_map(|m| text[start..].find(m))
            .min()
            .expect("another item follows the exempt test");
    (
        text[start..end].to_owned(),
        format!("{}{}", &text[..start], &text[end..]),
    )
}
