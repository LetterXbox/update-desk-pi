//! The strict patterns every identifier and argument must match before the
//! wrapper lets it near a path, a unit name or an argv (DESIGN 14.4 §2).
//!
//! No pattern accepts a leading `-`, whitespace, a control character or a
//! path separator, so no value can become an option or a path. Where a
//! pattern has a separator of its own (`=` in `apt-keep`, `@` in
//! `npm-global`), the parts on either side exclude it, so it cannot be
//! smuggled into another argument.

fn lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// A request id: exactly 32 lower-case hex digits, 128 random bits
/// (**designer's call**). It names `/var/lib/update-desk/requests/<id>`
/// and `ud-req-<id>.service`.
pub fn request_id_ok(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(lower_hex)
}

/// A claim nonce (PLAN Task 28 review P229): exactly 32 lower-case hex
/// digits, 128 bits from the host's CSPRNG, made by the wrapper's `act`
/// and named by the desk's `go` (**designer's call**).
pub fn nonce_ok(s: &str) -> bool {
    request_id_ok(s)
}

/// A host id, as the desk's catalog spells it:
/// `^[a-z0-9][a-z0-9-]{0,62}$` (`ud_core::hosts::validate_id`).
pub fn host_id_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// A run, item or approval id, as the desk spells them
/// (`ud_core::click::id_ok`): 1-128 of `[A-Za-z0-9._-]`. Only recorded,
/// never used in a path or an argv.
pub fn record_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

/// A run id that names a directory of the wrapper's backup store (PLAN
/// Task 27 Part D1, **designer's call**): [`record_id_ok`], and neither
/// starting with `.` nor holding `..`, so it is one plain path component
/// and never `.`, `..` or a hidden name.
pub fn path_id_ok(s: &str) -> bool {
    record_id_ok(s) && !s.starts_with('.') && !s.contains("..")
}

/// A SHA-256 as 64 lower-case hex digits.
pub fn sha256_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(lower_hex)
}

/// An item's stable key, `item1-sha256:<64 lower-case hex digits>`, as
/// `ud_core::machine::item_key_ok` spells it (a test in `ud-adapters`
/// keeps the two equal): what a run's backup is kept under, across runs
/// (PLAN Task 27 Part D1), since a click's item ids are its own.
pub fn item_key_ok(s: &str) -> bool {
    s.strip_prefix(ITEM_KEY_PREFIX).is_some_and(sha256_ok)
}

/// The prefix of [`item_key_ok`].
pub const ITEM_KEY_PREFIX: &str = "item1-sha256:";

/// A verb name: `^[a-z][a-z-]{0,31}$`.
pub fn verb_name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || *c == b'-')
}

/// A Debian package name, `^[a-z0-9][a-z0-9+.-]+$` (Debian Policy 5.6.1),
/// at most 128 characters.
pub fn deb_package_ok(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b.len() <= 128
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(c))
}

/// A Debian architecture, `^[a-z0-9][a-z0-9-]*$`, at most 64 characters.
pub fn deb_arch_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// A Debian version, `^[0-9][A-Za-z0-9.+~:-]*$` (Debian Policy 5.6.12: an
/// optional numeric epoch, an upstream version starting with a digit, an
/// optional revision), at most 128 characters.
pub fn deb_version_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_digit()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+~:-".contains(c))
}

fn npm_part_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-._~".contains(c))
}

/// An npm package name, `name` or `@scope/name`, each part
/// `^[a-z0-9][a-z0-9._~-]*$`, at most 214 characters in all.
pub fn npm_package_ok(s: &str) -> bool {
    if s.len() > 214 {
        return false;
    }
    match s.strip_prefix('@') {
        Some(scoped) => match scoped.split_once('/') {
            Some((scope, name)) => npm_part_ok(scope) && npm_part_ok(name),
            None => false,
        },
        None => npm_part_ok(s),
    }
}

fn numeric_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

fn ident_list_ok(s: &str) -> bool {
    s.split('.')
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// An exact npm version: SemVer 2.0 `MAJOR.MINOR.PATCH`, with an optional
/// pre-release and build, at most 128 characters. No ranges or tags.
pub fn npm_version_ok(s: &str) -> bool {
    if s.is_empty() || s.len() > 128 {
        return false;
    }
    let (rest, build) = match s.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (s, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let mut parts = core.split('.');
    let core_ok = (0..3).all(|_| parts.next().is_some_and(numeric_ok)) && parts.next().is_none();
    core_ok && pre.is_none_or(ident_list_ok) && build.is_none_or(ident_list_ok)
}

/// A Compose service name, `^[A-Za-z0-9][A-Za-z0-9_.-]{0,62}$`.
pub fn compose_service_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

/// A concrete service, with the card's grammar: ASCII alphanumeric or
/// `:_.@-`, not starting with `-`, at most 255 bytes, no empty instance.
/// The verb parser separately refuses shutdown and special-boot units.
pub fn service_unit_ok(s: &str) -> bool {
    let Some(stem) = s.strip_suffix(".service") else {
        return false;
    };
    s.len() <= 255
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_.@-".contains(&b))
        && match stem.split_once('@') {
            None => !stem.is_empty(),
            Some((prefix, instance)) => {
                !prefix.is_empty() && !instance.is_empty() && !instance.contains('@')
            }
        }
}

/// systemd's `SERVICE_RESULT`: `^[a-z][a-z-]{0,31}$` (`success`,
/// `exit-code`, `timeout`, `oom-kill`, …).
pub fn service_result_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || *c == b'-')
}

/// systemd's `EXIT_CODE`: `^[a-z]{1,16}$` (`exited`, `killed`, `dumped`).
pub fn exit_code_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|c| c.is_ascii_lowercase())
}

/// systemd's `EXIT_STATUS`: a number or a signal name, `^[A-Z0-9]{1,16}$`.
pub fn exit_status_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 16
        && s.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// A refusal's detail: one of the wrapper's fixed absolute paths or an
/// ancestor, or a unit file's path (PLAN Task 27 Part C1),
/// `^/[A-Za-z0-9._/@:\\-]{0,255}$` with no `..`. `@`, `:` and `\` occur
/// in systemd unit names (templates, escapes); nothing else is added.
pub fn detail_path_ok(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 256
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._/@:\\-".contains(&c))
}

/// The elements of a list property as `systemctl show` prints it (DESIGN
/// 14.4 *As built (Part C1)*, review P188), decoded exactly. systemd 257
/// prints each element through `shell_maybe_quote` with no flags and
/// separates them by one space. An element with nothing to quote is
/// printed bare; any other (one holding a space, an ASCII control, DEL,
/// invalid UTF-8, or one of ``"\`$*?['()<>|&;!``) is printed as one whole
/// double-quoted word in which `"`, `\`, `` ` `` and `$` take a backslash
/// and each ASCII control, DEL or invalid byte is a C escape: `\a`, `\b`,
/// `\f`, `\n`, `\r`, `\t`, `\v`, or three octal digits. A unit name with
/// an escape (`a\x2db.service`) is printed `"a\\x2db.service"`; a drop-in
/// `/etc/x.d/50-$y z.conf` is printed `"/etc/x.d/50-\$y z.conf"`.
///
/// Words are split on unquoted spaces. A word is bare (no `"` and no ASCII
/// control) and kept as it is, as older systemd prints every element, or
/// one whole double-quoted string, decoded by exactly those escapes and
/// followed by a space or the end. Anything else is `None`: an
/// unterminated quote, a backslash before anything else, a `$` or `` ` ``
/// that is not escaped inside quotes, a quote in mid-word, a raw control,
/// or bytes that decode to invalid UTF-8. This decodes systemd's output;
/// it is no argument pattern, and an element may hold a space. Whatever
/// else the caller needs of an element (a unit name, [`show_path_ok`]) it
/// checks on the result.
pub fn show_list(v: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = v;
    loop {
        rest = rest.trim_start_matches(' ');
        let Some(quoted) = rest.strip_prefix('"') else {
            if rest.is_empty() {
                return Some(out);
            }
            let end = rest.find(' ').unwrap_or(rest.len());
            let w = &rest[..end];
            if w.contains('"') || w.bytes().any(|b| b.is_ascii_control()) {
                return None;
            }
            out.push(w.to_owned());
            rest = &rest[end..];
            continue;
        };
        let mut word = Vec::new();
        let mut chars = quoted.char_indices();
        let end = loop {
            let (i, c) = chars.next()?;
            match c {
                '"' => break i + 1,
                '\\' => {
                    let (_, e) = chars.next()?;
                    let b = match e {
                        '"' | '\\' | '`' | '$' => e as u8,
                        'a' => 0x07,
                        'b' => 0x08,
                        'f' => 0x0c,
                        'n' => b'\n',
                        'r' => b'\r',
                        't' => b'\t',
                        'v' => 0x0b,
                        '0'..='3' => {
                            let mut n = e as u8 - b'0';
                            for _ in 0..2 {
                                let (_, d) = chars.next()?;
                                if !('0'..='7').contains(&d) {
                                    return None;
                                }
                                n = n * 8 + (d as u8 - b'0');
                            }
                            n
                        }
                        _ => return None,
                    };
                    word.push(b);
                }
                '`' | '$' => return None,
                c if c.is_ascii_control() => return None,
                c => word.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        };
        rest = &quoted[end..];
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        out.push(String::from_utf8(word).ok()?);
    }
}

/// A `DropInPaths` element, decoded by [`show_list`]: absolute, and with
/// no control character (C0, DEL or C1). Spaces, `$`, `` ` ``, quotes and
/// other characters a file name may hold pass. **Designer's call (review
/// P188):** a control character refuses, whether or not systemd escaped
/// it: systemd escapes C0 controls and DEL in this output but may print a
/// C1 control as it is (review P190); either way the decoded path is
/// refused. Such a name can be shown neither on a card nor in a refusal
/// faithfully, and neither a package nor a generator writes one; refusing
/// fails closed (the wrapper's `unit_query_failed`, the checker's
/// unavailable step 7).
pub fn show_path_ok(p: &str) -> bool {
    p.starts_with('/') && !p.chars().any(char::is_control)
}

/// The longest path a `backup path` names (PLAN Task 27 Part D2a): one
/// argument of a message ([`crate::message::MAX_ARG_BYTES`]) less one.
pub const MAX_BACKUP_PATH_BYTES: usize = 255;

/// A path a `backup path` names (PLAN Task 27 Part D2a, **designer's
/// call**): absolute and normalised (`/`-separated components, none empty
/// or `.`, no `..` anywhere, no trailing `/`, not `/` itself), at most
/// [`MAX_BACKUP_PATH_BYTES`], every byte of `[A-Za-z0-9._@:-]`. It is a
/// subset of [`detail_path_ok`], so a refusal can always name it. Refusing
/// a stranger name is safe: the card names it, and the owner can name its
/// parent instead.
pub fn backup_path_ok(s: &str) -> bool {
    s.len() >= 2
        && s.len() <= MAX_BACKUP_PATH_BYTES
        && detail_path_ok(s)
        && !s.contains('\\')
        && s[1..].split('/').all(|c| !c.is_empty() && c != ".")
}

/// The wrapper's version: `^[0-9A-Za-z.+~-]{1,64}$`, as the capability
/// record keeps it.
pub fn wrapper_version_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+~-".contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_lists_decode_systemds_quoting_exactly() {
        let one = |w: &str| {
            show_list(w)
                .filter(|v| v.len() == 1)
                .map(|mut v| v.remove(0))
        };
        // As systemd 257 prints them (from its `shell_maybe_quote`): bare,
        // or one whole quoted word with `\"`, `\\`, `` \` ``, `\$`, the C
        // escapes and three-digit octal.
        for (w, want) in [
            ("demo.service", "demo.service"),
            // Older systemd prints an escaped name bare.
            ("a\\x2db.service", "a\\x2db.service"),
            ("\"a\\\\x2db.service\"", "a\\x2db.service"),
            (
                "\"systemd-fsck@dev-disk-by\\\\x2duuid-0000\\\\x2d1111.service\"",
                "systemd-fsck@dev-disk-by\\x2duuid-0000\\x2d1111.service",
            ),
            (
                "\"/run/a\\\\x2db.device.d/x.conf\"",
                "/run/a\\x2db.device.d/x.conf",
            ),
            // "/etc/systemd/system/demo.service.d/50-\$local.conf"
            (
                "\"/etc/systemd/system/demo.service.d/50-\\$local.conf\"",
                "/etc/systemd/system/demo.service.d/50-$local.conf",
            ),
            ("\"/etc/a b.conf\"", "/etc/a b.conf"),
            ("\"/etc/a\\`b\\`.conf\"", "/etc/a`b`.conf"),
            ("\"/etc/a\\\"b.conf\"", "/etc/a\"b.conf"),
            ("\"/etc/a'b (1).conf\"", "/etc/a'b (1).conf"),
            ("\"/etc/a b\u{e9}.conf\"", "/etc/a b\u{e9}.conf"),
            ("/etc/\u{e9}.conf", "/etc/\u{e9}.conf"),
            (
                "\"/a\\a\\b\\f\\n\\r\\t\\v.conf\"",
                "/a\u{7}\u{8}\u{c}\n\r\t\u{b}.conf",
            ),
            ("\"/a\\001\\033\\177.conf\"", "/a\u{1}\u{1b}\u{7f}.conf"),
            // Bytes systemd escapes although they decode as UTF-8 (it
            // escapes noncharacters such as U+FFFE): decoded exactly.
            ("\"/a\\357\\277\\276\"", "/a\u{fffe}"),
            ("\"\"", ""),
        ] {
            assert_eq!(one(w).as_deref(), Some(want), "{w}");
        }
        // Split on unquoted spaces only; a quoted space stays in its word.
        assert_eq!(
            show_list("a.service  \"/x y/\\$z.conf\" \"b\\\\x2dc.service\" d.service").unwrap(),
            ["a.service", "/x y/$z.conf", "b\\x2dc.service", "d.service"]
        );
        assert_eq!(show_list("").unwrap(), Vec::<String>::new());
        assert_eq!(show_list(" ").unwrap(), Vec::<String>::new());
        // An unterminated quote, a lone or unknown escape, a raw `$`, `` ` ``
        // or control, a quote in mid-word, text after the closing quote,
        // a short or out-of-range octal escape, or invalid UTF-8: refused.
        for bad in [
            "\"a\\x2db.service\"",
            "\"a\\\\\\x2db.service\"",
            "\"a$b.service\"",
            "\"a`b.service\"",
            "\"a\\\"",
            "\"a.service",
            "\"a b.service",
            "a.service\"",
            "a\"b.service",
            "\"a\"b",
            "\"a\"\"b\"",
            "\"",
            "\"a\\'b\"",
            "\"a\\0\"",
            "\"a\\01\"",
            "\"a\\08x\"",
            "\"a\\400\"",
            "\"a\\377\"",
            "\"a\\e\"",
            "\"a\\\"",
            "\"a\tb\"",
            "a\tb",
            "a\u{1}b",
            "\"a\u{7f}b\"",
            "ok.service \"bad",
        ] {
            assert_eq!(show_list(bad), None, "{bad}");
        }
        // Paths: absolute and with no control character.
        for p in ["/etc/a b.conf", "/etc/50-$x`y`\"z'.conf", "/etc/\u{e9}"] {
            assert!(show_path_ok(p), "{p}");
        }
        for p in ["", "x.conf", "/a\nb", "/a\tb", "/a\u{7f}", "/a\u{85}b"] {
            assert!(!show_path_ok(p), "{p:?}");
        }
    }

    #[test]
    fn request_ids() {
        assert!(request_id_ok("0123456789abcdef0123456789abcdef"));
        for bad in [
            "",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "../23456789abcdef0123456789abcdef",
            "-123456789abcdef0123456789abcdef",
        ] {
            assert!(!request_id_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn packages_and_versions() {
        for ok in ["demo-tool", "libc6", "g++", "python3.12", "0ad"] {
            assert!(deb_package_ok(ok), "{ok:?}");
        }
        for bad in [
            "-o",
            "a",
            "Demo",
            "pkg=1.0",
            "pkg:amd64",
            "pkg/x",
            "a b",
            "--x",
        ] {
            assert!(!deb_package_ok(bad), "{bad:?}");
        }
        for ok in ["1.0", "1:2.3-4", "2.0~rc1+dfsg-1ubuntu2"] {
            assert!(deb_version_ok(ok), "{ok:?}");
        }
        for bad in ["", "-1", "a1.0", "1.0=2", "1 0", "1/0"] {
            assert!(!deb_version_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn npm() {
        for ok in ["left-pad", "@demo/tool", "a.b_c~d"] {
            assert!(npm_package_ok(ok), "{ok:?}");
        }
        for bad in ["-g", "@demo", "@/x", "Demo", "a/b", "@demo/-x", "a@1"] {
            assert!(!npm_package_ok(bad), "{bad:?}");
        }
        for ok in [
            "1.2.3",
            "0.0.0",
            "1.2.3-rc.1",
            "1.2.3+build.5",
            "1.2.3-0-a+b",
        ] {
            assert!(npm_version_ok(ok), "{ok:?}");
        }
        for bad in [
            "1.2", "^1.2.3", "01.2.3", "latest", "1.2.3-", "1.2.3+", "1.2.3 4", ">=1.0.0",
        ] {
            assert!(!npm_version_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn result_and_detail_fields() {
        assert!(service_result_ok("exit-code") && service_result_ok("success"));
        assert!(
            !service_result_ok("Success") && !service_result_ok("a b") && !service_result_ok("")
        );
        assert!(exit_code_ok("killed") && !exit_code_ok("killed1"));
        assert!(exit_status_ok("TERM") && exit_status_ok("203") && !exit_status_ok("term"));
        assert!(detail_path_ok("/usr/bin") && detail_path_ok("/"));
        assert!(detail_path_ok(
            "/etc/systemd/system/getty@tty1.service.d/a.conf"
        ));
        assert!(detail_path_ok(
            "/run/systemd/generator/dev-disk-by\\x2duuid-a.swap"
        ));
        for bad in ["usr/bin", "/a/../b", "/a b", "/a\nb", "/é", "/a\"b", "/a%b"] {
            assert!(!detail_path_ok(bad), "{bad:?}");
        }
        assert!(wrapper_version_ok("0.1.0") && !wrapper_version_ok("0.1.0 beta"));
    }

    /// PLAN Task 27 Part D1: what may name a backup's directories.
    #[test]
    fn backup_names() {
        let hex = "0a".repeat(32);
        assert!(sha256_ok(&hex) && !sha256_ok(&hex.to_uppercase()) && !sha256_ok(&hex[1..]));
        assert!(item_key_ok(&format!("item1-sha256:{hex}")));
        for bad in [
            hex.clone(),
            format!("item2-sha256:{hex}"),
            format!("item1-sha256:{}", &hex[2..]),
            "apt:demo-tool".to_owned(),
        ] {
            assert!(!item_key_ok(&bad), "{bad:?}");
        }
        for ok in ["run-1", "batch_7.b", "R2"] {
            assert!(path_id_ok(ok), "{ok:?}");
        }
        for bad in [".", "..", ".hidden", "a..b", "a/b", "", "a b"] {
            assert!(!path_id_ok(bad), "{bad:?}");
        }
    }

    /// PLAN Task 27 Part D2a: what a `backup path` may name.
    #[test]
    fn backup_paths() {
        for ok in [
            "/opt/demo",
            "/srv/stack/.env",
            "/usr/lib/node_modules/@demo/cli",
            "/opt/venvs/demo-3.12",
            "/etc/demo:a",
        ] {
            assert!(backup_path_ok(ok), "{ok:?}");
            assert!(detail_path_ok(ok), "{ok:?}");
        }
        let long = format!("/{}", "a".repeat(MAX_BACKUP_PATH_BYTES - 1));
        assert!(backup_path_ok(&long));
        for bad in [
            "/".to_owned(),
            "".to_owned(),
            "opt/demo".to_owned(),
            "/opt/demo/".to_owned(),
            "/opt//demo".to_owned(),
            "/opt/./demo".to_owned(),
            "/opt/../etc".to_owned(),
            "/opt/a..b".to_owned(),
            "/opt/de mo".to_owned(),
            "/opt/demo\n".to_owned(),
            "/opt/dé".to_owned(),
            "/opt/a\\x2d".to_owned(),
            "/opt/a+b".to_owned(),
            format!("{long}a"),
        ] {
            assert!(!backup_path_ok(&bad), "{bad:?}");
        }
    }

    #[test]
    fn compose_services() {
        assert!(compose_service_ok("web_1.a-b"));
        for bad in ["", "-web", "_web", "a/b", "a b"] {
            assert!(!compose_service_ok(bad), "{bad:?}");
        }
    }
}
