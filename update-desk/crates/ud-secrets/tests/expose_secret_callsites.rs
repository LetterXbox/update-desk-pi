//! Tripwire (DESIGN 6.5): every `expose_secret` call in the workspace must
//! be in one of the audited functions, once. It does not prove there is no
//! other plaintext path; the `ApiKey` newtype and review do.
//!
//! The scan is token-based (review P24-C10): comments and string literals
//! are skipped, every `expose_secret` or `expose_secret_mut` token counts,
//! wherever it sits on a line, and each is attributed to the innermost
//! enclosing `fn` by brace depth.

use std::collections::BTreeMap;
use std::path::Path;

/// `(file under crates/, function)`, each with exactly one call.
const AUDITED: &[(&str, &str)] = &[
    ("ud-secrets/src/lib.rs", "redaction_matcher"),
    ("ud-secrets/src/lib.rs", "inject_env"),
    ("ud-secrets/src/lib.rs", "request_mac"),
    ("ud-secrets/src/lib.rs", "plain_for_store"),
    ("ud-secrets/src/lib.rs", "request_key_text"),
];

/// The code of `src` with comments and the contents of string and char
/// literals blanked out, keeping line structure.
fn code_only(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == '\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }
        if c == 'r' && (next == Some('"') || next == Some('#')) {
            // Raw string: r"…", r#"…"#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) == Some(&'"') {
                j += 1;
                'raw: while j < b.len() {
                    if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                        j += 1 + hashes;
                        break 'raw;
                    }
                    if b[j] == '\n' {
                        out.push('\n');
                    }
                    j += 1;
                }
                out.push_str("\"\"");
                i = j;
                continue;
            }
        }
        if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                if b.get(i) == Some(&'\n') {
                    out.push('\n');
                }
                i += 1;
            }
            out.push_str("\"\"");
            i += 1;
            continue;
        }
        if c == '\'' {
            // A char literal ('x', '\n', '\u{..}'), not a lifetime.
            let close = if next == Some('\\') {
                (i + 2..b.len().min(i + 12)).find(|&k| b[k] == '\'')
            } else {
                (b.get(i + 2) == Some(&'\'')).then_some(i + 2)
            };
            if let Some(k) = close {
                out.push_str("' '");
                i = k + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `(function, occurrences)` of `expose_secret` tokens in `src`.
fn calls(src: &str) -> Vec<(String, usize)> {
    let code = code_only(src);
    let chars: Vec<char> = code.chars().collect();
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut fns: Vec<(String, usize)> = Vec::new(); // (name, brace depth inside)
    let mut pending: Option<String> = None;
    let mut depth = 0usize;
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if ident(c) && (i == 0 || !ident(chars[i - 1])) {
            let start = i;
            while i < chars.len() && ident(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if word == "fn" {
                let mut j = i;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                let s = j;
                while j < chars.len() && ident(chars[j]) {
                    j += 1;
                }
                pending = Some(chars[s..j].iter().collect());
            } else if word == "expose_secret" || word == "expose_secret_mut" {
                let f = fns.last().map_or("<module>".to_owned(), |(n, _)| n.clone());
                *found.entry(f).or_default() += 1;
            }
            continue;
        }
        match c {
            '{' => {
                depth += 1;
                if let Some(n) = pending.take() {
                    fns.push((n, depth));
                }
            }
            '}' => {
                if fns.last().is_some_and(|(_, d)| *d == depth) {
                    fns.pop();
                }
                depth = depth.saturating_sub(1);
            }
            // A declaration without a body (trait method).
            ';' if pending.is_some() && fns.last().is_none_or(|(_, d)| *d <= depth) => {
                pending = None;
            }
            _ => {}
        }
        i += 1;
    }
    found.into_iter().collect()
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn expose_secret_callsites_tripwire() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    let me = Path::new(file!()).file_name().unwrap();
    let mut found = Vec::new();
    for f in files {
        if f.file_name() == Some(me) {
            continue;
        }
        let rel = f
            .strip_prefix(&crates)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for (func, n) in calls(&std::fs::read_to_string(&f).unwrap()) {
            found.push((rel.clone(), func, n));
        }
    }
    for (file, func, n) in &found {
        assert!(
            AUDITED.iter().any(|(f, a)| f == file && a == func) && *n == 1,
            "unaudited expose_secret in {file}, fn {func} ({n}×)"
        );
    }
    for (f, a) in AUDITED {
        assert!(
            found.iter().any(|(file, func, _)| file == f && func == a),
            "{f}: {a} no longer calls expose_secret; update the list"
        );
    }
}

/// The scanner itself, against the review's two bypasses and literals.
#[test]
fn tripwire_scanner_cases() {
    let src = r##"
impl ApiKey {
    pub(crate) fn plain_for_store(&self) -> &str {
        self.secret.expose_secret()
    }
    pub async fn sneaky(&self) -> String {
        self.secret.expose_secret().to_owned()
    }
    fn inline(&self) -> String { use secrecy::ExposeSecret as _; self.s.expose_secret().into() }
    fn quiet(&self) {
        // self.secret.expose_secret() in a comment
        let _ = "expose_secret() in a string";
        let _ = r#"raw expose_secret"#;
        /* block expose_secret */
        let _c = '}';
    }
    fn after_brace_char(&self) { self.x.expose_secret_mut(); }
}
trait T { fn decl(&self); }
fn free() { k.expose_secret(); k.expose_secret(); }
"##;
    let got = calls(src);
    let get = |f: &str| got.iter().find(|(n, _)| n == f).map(|(_, c)| *c);
    assert_eq!(get("plain_for_store"), Some(1));
    assert_eq!(get("sneaky"), Some(1), "attributed to its own fn: {got:?}");
    assert_eq!(get("inline"), Some(1), "same-line import: {got:?}");
    assert_eq!(get("quiet"), None, "comments and literals: {got:?}");
    assert_eq!(get("after_brace_char"), Some(1), "{got:?}");
    assert_eq!(get("free"), Some(2), "{got:?}");
}
