//! The profile's accepted fixtures (PLAN Task 28b Part 2, Batch 2; *Where
//! the fixtures come from*): the captured forms of the two Debian 13
//! baselines, turned into synthetic text under `fixtures/debian13-stock/`
//! and compiled into the desk and the wrapper alike.
//!
//! **The form** (coordinator's ruling 2, as review P307-C7 corrects it):
//! the recogniser must never parse a file more loosely than its consumer
//! (Linux-PAM, glibc, `sshd`, systemd, polkitd's JavaScript engine, D-Bus).
//! So it parses nothing: a configuration file is accepted only in a
//! **strictly canonical subset** (printable ASCII, TAB and LF only, and no
//! line continued by a backslash), and then compared with the fixture
//! **byte for byte**, line for line, after dropping only the lines its
//! consumer itself reads as blank or as a comment ([`Form`]). Anything
//! else refuses, never normalises. Where the consumer's own output is the
//! evidence (`sshd -T`, unit properties, the polkit load report,
//! listings), the exact lines are kept. Each fixture file starts with `##`
//! lines naming its source, family, owning package and versions; the files
//! are made by `scripts/gen-profile-fixtures.py` from the capture.
//!
//! The sections of a fixture file are:
//! - `### file <form> <path>`: the file's kept lines, byte for byte;
//! - `### listing <dir>`: the directory's entry names, sorted;
//! - `### absent <path>`: a path the captured form does not have;
//! - `### lines <key>`: exact lines.
//!
//! The placeholders ([`Vars`]) stand for the host's values, substituted by
//! [`templated`] before comparison.

use crate::profile::Family;

/// Pi's account name in a fixture.
pub const PI: &str = "@PI@";
/// The control account's name in a fixture.
pub const CONTROL: &str = "@CONTROL@";

/// A fixture area: one recogniser's fixtures (Batch 2's items).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// PAM stacks and their module configuration (2.2).
    Pam,
    /// The name service switch and userdb (2.1).
    Nss,
    /// The SSH server configuration and effective settings (2.3).
    Ssh,
    /// The unit search path and the user-manager template (2.4).
    Systemd,
    /// The polkit authority (2.5).
    Polkit,
}

/// The product's own installed forms, the same on both families.
const PRODUCT: &str = include_str!("../fixtures/debian13-stock/common/product.txt");

fn raw(family: Family, area: Area) -> &'static str {
    match (family, area) {
        (Family::Cloud, Area::Pam) => include_str!("../fixtures/debian13-stock/cloud/pam.txt"),
        (Family::Cloud, Area::Nss) => include_str!("../fixtures/debian13-stock/cloud/nss.txt"),
        (Family::Cloud, Area::Ssh) => include_str!("../fixtures/debian13-stock/cloud/ssh.txt"),
        (Family::Cloud, Area::Systemd) => {
            include_str!("../fixtures/debian13-stock/cloud/systemd.txt")
        }
        (Family::Cloud, Area::Polkit) => {
            include_str!("../fixtures/debian13-stock/cloud/polkit.txt")
        }
        (Family::Netinst, Area::Pam) => include_str!("../fixtures/debian13-stock/netinst/pam.txt"),
        (Family::Netinst, Area::Nss) => include_str!("../fixtures/debian13-stock/netinst/nss.txt"),
        (Family::Netinst, Area::Ssh) => include_str!("../fixtures/debian13-stock/netinst/ssh.txt"),
        (Family::Netinst, Area::Systemd) => {
            include_str!("../fixtures/debian13-stock/netinst/systemd.txt")
        }
        (Family::Netinst, Area::Polkit) => {
            include_str!("../fixtures/debian13-stock/netinst/polkit.txt")
        }
    }
}

/// Which lines a file's consumer reads as comments. A blank line (only
/// spaces and TABs) is dropped in every form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// A line whose first character after spaces and TABs is `#` (PAM,
    /// glibc's NSS, `sshd`, login.defs, `pam_env`, `pam_limits`,
    /// `pam_group`, logind).
    Hash,
    /// systemd unit syntax: `#` or `;` first after spaces and TABs.
    Unit,
    /// JavaScript (polkit rules): a line starting with `//`, or one whose
    /// only `*/` ends the `/*` that starts it. A comment spanning lines is
    /// kept, so it must match.
    Js,
    /// XML (D-Bus bus policy): only blank lines are dropped.
    Xml,
    /// Only blank lines are dropped, every other line kept (the D-Bus
    /// activation file, whose comment rule this check does not rely on).
    Lines,
}

impl Form {
    pub fn parse(s: &str) -> Option<Form> {
        match s {
            "hash" => Some(Form::Hash),
            "unit" => Some(Form::Unit),
            "js" => Some(Form::Js),
            "xml" => Some(Form::Xml),
            "lines" => Some(Form::Lines),
            _ => None,
        }
    }

    fn comment(self, line: &str) -> bool {
        let s = line.trim_start_matches([' ', '\t']);
        let s_end = s.trim_end_matches([' ', '\t']);
        match self {
            Form::Hash => s.starts_with('#'),
            Form::Unit => s.starts_with('#') || s.starts_with(';'),
            // A one-line block comment only if its first `*/` ends the
            // line: `/* */ code /* */` is code.
            Form::Js => {
                s.starts_with("//")
                    || (s_end.len() >= 4
                        && s_end.starts_with("/*")
                        && s_end[2..].find("*/") == Some(s_end.len() - 4))
            }
            Form::Xml | Form::Lines => false,
        }
    }

    /// The lines of `text` its consumer does not read as blank or comment,
    /// byte for byte; `None` if `text` is outside the canonical subset
    /// ([`canonical`]) or, for the `#` and unit forms, continues a line with
    /// a backslash (Linux-PAM and systemd join such lines).
    pub fn kept(self, text: &str) -> Option<Vec<&str>> {
        if !canonical(text) {
            return None;
        }
        let mut out = Vec::new();
        for l in text.split('\n') {
            if l.trim_matches([' ', '\t']).is_empty() || self.comment(l) {
                continue;
            }
            if matches!(self, Form::Hash | Form::Unit)
                && l.trim_end_matches([' ', '\t']).ends_with('\\')
            {
                return None;
            }
            out.push(l);
        }
        Some(out)
    }
}

/// The canonical subset every compared configuration file must keep:
/// printable ASCII, TAB and LF, nothing else (review P307-C7: Linux-PAM
/// does not read U+2003 as a space, `str::trim` does).
pub fn canonical(text: &str) -> bool {
    text.bytes()
        .all(|b| b == b'\n' || b == b'\t' || (0x20..=0x7e).contains(&b))
}

/// Whether `text` holds no line terminator or control character but LF,
/// and TAB: no CR, NUL, other C0 or C1 control, DEL, or U+2028 and U+2029.
/// A parser that ends a line where [`str::lines`] does not (JavaScript at
/// a bare CR or U+2028, systemd's at CR or NUL) could otherwise read a
/// directive the comparison never sees, so such text never matches.
pub fn plain(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\n' || c == '\t' || !(c.is_control() || c == '\u{2028}' || c == '\u{2029}'))
}

/// The control account's UID, home, session and a unit spelling in a
/// fixture.
pub const CONTROL_UID: &str = "@CONTROL_UID@";
pub const CONTROL_HOME: &str = "@CONTROL_HOME@";
pub const SESSION: &str = "@SESSION@";
pub const SPELLING: &str = "@SPELLING@";

/// The host's values for a fixture's placeholders. An empty value leaves
/// its placeholder unmatched: a line needing it never matches.
#[derive(Debug, Clone, Copy, Default)]
pub struct Vars<'a> {
    pub control: &'a str,
    pub pi: &'a str,
    pub control_uid: &'a str,
    pub control_home: &'a str,
    pub session: &'a str,
    pub spelling: &'a str,
}

impl<'a> Vars<'a> {
    pub fn names(control: &'a str, pi: &'a str) -> Vars<'a> {
        Vars {
            control,
            pi,
            ..Vars::default()
        }
    }
}

/// `line` with the fixture's placeholders replaced by `v`'s values. A
/// placeholder without a value gives a line holding NUL, which no
/// canonical text has.
pub fn templated(line: &str, v: &Vars<'_>) -> String {
    let mut out = line.to_owned();
    for (k, val) in [
        (CONTROL_UID, v.control_uid),
        (CONTROL_HOME, v.control_home),
        (SESSION, v.session),
        (SPELLING, v.spelling),
        (CONTROL, v.control),
        (PI, v.pi),
    ] {
        if out.contains(k) {
            if val.is_empty() {
                return "\0".to_owned();
            }
            out = out.replace(k, val);
        }
    }
    out
}

/// One section of a fixture file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    File {
        form: Form,
        path: &'static str,
        lines: Vec<&'static str>,
    },
    Listing {
        path: &'static str,
        names: Vec<&'static str>,
    },
    Absent {
        path: &'static str,
    },
    Lines {
        key: &'static str,
        lines: Vec<&'static str>,
    },
}

/// A parsed fixture file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub sections: Vec<Section>,
}

fn parse(text: &'static str) -> Set {
    let mut sections = Vec::new();
    for l in text.lines() {
        if let Some(head) = l.strip_prefix("### ") {
            let mut w = head.splitn(3, ' ');
            let s = match (w.next(), w.next(), w.next()) {
                (Some("file"), Some(form), Some(path)) => Section::File {
                    form: Form::parse(form).expect("a fixture's form"),
                    path,
                    lines: Vec::new(),
                },
                (Some("listing"), Some(path), None) => Section::Listing {
                    path,
                    names: Vec::new(),
                },
                (Some("absent"), Some(path), None) => Section::Absent { path },
                (Some("lines"), Some(key), None) => Section::Lines {
                    key,
                    lines: Vec::new(),
                },
                _ => panic!("a fixture section header: {head}"),
            };
            sections.push(s);
        } else if l.starts_with("##") {
            continue;
        } else {
            match sections.last_mut() {
                Some(Section::File { lines, .. }) | Some(Section::Lines { lines, .. }) => {
                    lines.push(l)
                }
                Some(Section::Listing { names, .. }) => names.push(l),
                _ => panic!("a fixture line outside a section: {l}"),
            }
        }
    }
    Set { sections }
}

/// The fixtures of `area` for `family`.
pub fn set(family: Family, area: Area) -> Set {
    parse(raw(family, area))
}

/// The product's own installed forms.
pub fn product() -> Set {
    parse(PRODUCT)
}

impl Set {
    /// The form and directive lines of the file at `path`.
    pub fn file(&self, path: &str) -> Option<(Form, &[&'static str])> {
        self.sections.iter().find_map(|s| match s {
            Section::File {
                form,
                path: p,
                lines,
            } if *p == path => Some((*form, lines.as_slice())),
            _ => None,
        })
    }

    /// Every file section: its path, form and lines.
    pub fn files(&self) -> impl Iterator<Item = (&'static str, Form, &[&'static str])> {
        self.sections.iter().filter_map(|s| match s {
            Section::File { form, path, lines } => Some((*path, *form, lines.as_slice())),
            _ => None,
        })
    }

    /// The entry names of the directory at `path`.
    pub fn listing(&self, path: &str) -> Option<&[&'static str]> {
        self.sections.iter().find_map(|s| match s {
            Section::Listing { path: p, names } if *p == path => Some(names.as_slice()),
            _ => None,
        })
    }

    /// Every listing section: its path and names.
    pub fn listings(&self) -> impl Iterator<Item = (&'static str, &[&'static str])> {
        self.sections.iter().filter_map(|s| match s {
            Section::Listing { path, names } => Some((*path, names.as_slice())),
            _ => None,
        })
    }

    /// Every path the captured form does not have.
    pub fn absent(&self) -> impl Iterator<Item = &'static str> {
        self.sections.iter().filter_map(|s| match s {
            Section::Absent { path } => Some(*path),
            _ => None,
        })
    }

    /// The exact lines kept under `key`.
    pub fn lines(&self, key: &str) -> Option<&[&'static str]> {
        self.sections.iter().find_map(|s| match s {
            Section::Lines { key: k, lines } if *k == key => Some(lines.as_slice()),
            _ => None,
        })
    }
}

/// Whether `text` is canonical and its kept lines are exactly a fixture's
/// `lines`, byte for byte, placeholders replaced.
pub fn same_directives(form: Form, text: &str, lines: &[&str], v: &Vars<'_>) -> bool {
    let want: Vec<String> = lines.iter().map(|l| templated(l, v)).collect();
    form.kept(text)
        .is_some_and(|got| got.len() == want.len() && got.iter().zip(&want).all(|(g, w)| g == w))
}

/// Whether `text`'s lines are exactly the fixture `lines`, placeholders
/// replaced. A final newline is allowed; nothing else is.
pub fn same_lines(text: &str, lines: &[&str], v: &Vars<'_>) -> bool {
    let got: Vec<&str> = text.split('\n').collect();
    let got = match got.split_last() {
        Some((&"", rest)) => rest,
        _ => &got[..],
    };
    plain(text)
        && got.len() == lines.len()
        && got.iter().zip(lines).all(|(g, w)| *g == templated(w, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<(&'static str, Set)> {
        let mut v = Vec::new();
        for f in Family::ALL {
            for a in [Area::Pam, Area::Nss, Area::Ssh, Area::Systemd, Area::Polkit] {
                v.push((f.as_str(), set(f, a)));
            }
        }
        v.push(("product", product()));
        v
    }

    /// Every fixture file parses, names each path once, and holds nothing
    /// that a public fixture must not: no address but documentation ones,
    /// no account but the placeholders and stock system accounts, no host
    /// key or identifier.
    #[test]
    fn the_fixtures_parse_and_are_synthetic() {
        for (name, s) in all() {
            assert!(!s.sections.is_empty(), "{name}");
            let mut seen = std::collections::BTreeSet::new();
            for sec in &s.sections {
                let key = match sec {
                    Section::File { path, .. }
                    | Section::Listing { path, .. }
                    | Section::Absent { path } => format!("p {path}"),
                    Section::Lines { key, .. } => format!("l {key}"),
                };
                assert!(seen.insert(key.clone()), "{name}: {key} twice");
            }
        }
        for f in Family::ALL {
            for a in [Area::Pam, Area::Nss, Area::Ssh, Area::Systemd, Area::Polkit] {
                // The product rule's file name is not an account name.
                let text = raw(f, a).replace("00-update-desk-pi.rules", "");
                for bad in [
                    "/home/",
                    "update-desk-pi",
                    // A private range, spelt so that it is not itself a hit.
                    concat!("192", ".168."),
                    "10.0.2.",
                    "PARTUUID",
                    "machine-id",
                    "SHA256:",
                    "AAAA",
                    "LOCKMARKER",
                ] {
                    assert!(!text.contains(bad), "{} {a:?}: {bad}", f.as_str());
                }
            }
        }
        // Review P308-C3: no captured identifier is named here either; the
        // permitted forms are checked instead. Every UUID-shaped token left
        // in a fixture or in the stock unit tree is the zero form, or
        // systemd's public EFI vendor GUID for the hibernation location.
        const PUBLIC: &str = "8cf2644b-4b0b-428f-9387-6d876050dc67";
        let corpus = include_str!("../fixtures/debian13-stock/common/stock-units.txt");
        let mut texts: Vec<&str> = vec![corpus, PRODUCT];
        for f in Family::ALL {
            for a in [Area::Pam, Area::Nss, Area::Ssh, Area::Systemd, Area::Polkit] {
                texts.push(raw(f, a));
            }
        }
        let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
        for t in texts {
            let t = t.replace("\\x2d", "-");
            let b = t.as_bytes();
            for win in b.windows(36) {
                let Ok(w) = std::str::from_utf8(win) else {
                    continue;
                };
                let parts: Vec<&str> = w.split('-').collect();
                let shaped = parts.len() == 5
                    && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(n, p)| hex(p, *n));
                if shaped {
                    assert!(
                        w == PUBLIC || w.bytes().all(|c| c == b'0' || c == b'-'),
                        "a UUID"
                    );
                }
            }
            let unescaped = t.replace("\\x2d", "-");
            for (i, _) in unescaped.match_indices("by-uuid") {
                let serial = unescaped.get(i + 8..i + 17).unwrap_or("");
                let parts: Vec<&str> = serial.split('-').collect();
                if parts.len() == 2 && hex(parts[0], 4) && hex(parts[1], 4) {
                    assert_eq!(serial, "0000-0000", "a file system serial");
                }
            }
        }
    }

    #[test]
    fn kept_lines_are_compared_byte_for_byte_in_the_canonical_subset() {
        let v = Vars::names("c", "p");
        let t = "# c\n\n \t\nauth\t[success=1 default=ignore]\tpam_unix.so nullok\n";
        assert_eq!(
            Form::Hash.kept(t),
            Some(vec!["auth\t[success=1 default=ignore]\tpam_unix.so nullok"])
        );
        assert!(same_directives(
            Form::Hash,
            t,
            &["auth\t[success=1 default=ignore]\tpam_unix.so nullok"],
            &v
        ));
        // Another spacing is another line: never normalised.
        assert!(!same_directives(
            Form::Hash,
            t,
            &["auth [success=1 default=ignore] pam_unix.so nullok"],
            &v
        ));
        // P307-C7: a U+2003 EM SPACE before a directive, a NBSP, a CR, a
        // NUL, U+2028, or a backslash continuation: outside the subset.
        for bad in [
            "\u{2003}auth required pam_permit.so\n",
            "auth\u{a0}required pam_permit.so\n",
            "auth required pam_permit.so\r\n",
            "# x\0auth required pam_permit.so\n",
            "// x\u{2028}f();\n",
            "auth required \\\n pam_permit.so\n",
        ] {
            assert_eq!(Form::Hash.kept(bad), None, "{bad:?}");
            assert!(!same_directives(
                Form::Hash,
                bad,
                &["auth required pam_permit.so"],
                &v
            ));
        }
        assert_eq!(Form::Js.kept("// x\rf();\n"), None);
        assert_eq!(
            Form::Unit.kept("; x\n  # y\n[Unit]\n"),
            Some(vec!["[Unit]"])
        );
        assert_eq!(Form::Unit.kept("X=a \\\nb\n"), None);
        assert_eq!(
            Form::Js.kept("/* a */\n  // b\nf();\n/* c\n*/\n"),
            Some(vec!["f();", "/* c", "*/"])
        );
        // Code between two block comments on one line is kept.
        assert_eq!(
            Form::Js.kept("/* */ polkit.addRule(f); /* */\n/* -*- mode: js -*- */\n"),
            Some(vec!["/* */ polkit.addRule(f); /* */"])
        );
        assert_eq!(Form::Xml.kept("<!-- x -->\n\n"), Some(vec!["<!-- x -->"]));
        assert!(same_lines("a @x\nb\n", &["a @x", "b"], &v));
        assert!(!same_lines("a\r\nb\n", &["a", "b"], &v));
        assert!(!same_lines("a\n\nb\n", &["a", "b"], &v));
        assert!(plain("a\tb\n\u{201c}x\u{201d}\n"));
        assert!(same_lines("k.p\n", &["k.@PI@"], &v));
        assert!(!same_lines("a\nb\nc\n", &["a", "b"], &v));
        // A placeholder without a value never matches.
        assert!(!same_lines(
            "user@.service\n",
            &["user@@CONTROL_UID@.service"],
            &v
        ));
        let w = Vars {
            control_uid: "990",
            ..v
        };
        assert!(same_lines(
            "user@990.service\n",
            &["user@@CONTROL_UID@.service"],
            &w
        ));
    }

    /// The committed fixtures are exactly what the committed generator
    /// wrote: every fixture file's SHA-256, and the generator's own, are
    /// the ones its manifest records (the capture itself stays outside the
    /// repository, so the generator cannot be rerun here). Editing a
    /// fixture by hand, or the generator without regenerating, fails.
    #[test]
    fn the_fixtures_are_the_generators_output() {
        use crate::accounts::sha256_hex;
        const MANIFEST: &str = include_str!("../fixtures/debian13-stock/MANIFEST.sha256");
        const GENERATOR: &str = include_str!("../../../scripts/gen-profile-fixtures.py");
        let mut want: Vec<(String, String)> = Vec::new();
        for f in Family::ALL {
            for (a, name) in [
                (Area::Nss, "nss.txt"),
                (Area::Pam, "pam.txt"),
                (Area::Polkit, "polkit.txt"),
                (Area::Ssh, "ssh.txt"),
                (Area::Systemd, "systemd.txt"),
            ] {
                want.push((
                    format!("{}/{name}", f.as_str()),
                    sha256_hex(raw(f, a).as_bytes()),
                ));
            }
        }
        want.push(("common/product.txt".into(), sha256_hex(PRODUCT.as_bytes())));
        want.push((
            "common/stock-units.txt".into(),
            sha256_hex(
                include_str!("../fixtures/debian13-stock/common/stock-units.txt").as_bytes(),
            ),
        ));
        want.push((
            "generator:scripts/gen-profile-fixtures.py".into(),
            sha256_hex(GENERATOR.as_bytes()),
        ));
        want.sort();
        let mut got: Vec<(String, String)> = MANIFEST
            .lines()
            .map(|l| {
                let (h, p) = l.split_once("  ").expect("a manifest line");
                (p.to_owned(), h.to_owned())
            })
            .collect();
        got.sort();
        assert_eq!(got, want);
    }

    /// The fixtures hold the facts PLAN records from VM-0.
    #[test]
    fn the_fixtures_hold_vm0s_recorded_facts() {
        let c = set(Family::Cloud, Area::Ssh);
        let n = set(Family::Netinst, Area::Ssh);
        let (_, main) = c.file("/etc/ssh/sshd_config").unwrap();
        assert_eq!(main[0], "Include /etc/ssh/sshd_config.d/*.conf");
        assert!(main.contains(&"PasswordAuthentication no"));
        assert!(main.contains(&"ClientAliveInterval 120"));
        let (_, main) = n.file("/etc/ssh/sshd_config").unwrap();
        assert!(!main.contains(&"PasswordAuthentication no"));
        let words = |l: &&str| l.split_whitespace().collect::<Vec<_>>().join(" ");
        let nss = |f| -> Vec<String> {
            set(f, Area::Nss)
                .file("/etc/nsswitch.conf")
                .unwrap()
                .1
                .iter()
                .map(words)
                .collect()
        };
        assert!(nss(Family::Cloud).contains(&"passwd: files".to_owned()));
        assert!(nss(Family::Netinst).contains(&"passwd: files systemd".to_owned()));
        assert!(
            !nss(Family::Netinst)
                .iter()
                .any(|l| l.starts_with("initgroups"))
        );
        let pam = set(Family::Netinst, Area::Pam);
        assert!(
            pam.file("/etc/pam.d/common-session")
                .unwrap()
                .1
                .iter()
                .map(words)
                .any(|l| l == "session optional pam_wtmpdb.so skip_if=sshd")
        );
        // Every fixture file's kept lines are in the canonical subset.
        for f in Family::ALL {
            for a in [Area::Pam, Area::Nss, Area::Ssh, Area::Systemd, Area::Polkit] {
                for (path, _, lines) in set(f, a).files() {
                    assert!(lines.iter().all(|l| canonical(l)), "{path}");
                }
            }
        }
        let sd = set(Family::Cloud, Area::Systemd);
        assert_eq!(sd.lines("unit-path").unwrap().len(), 12);
        let pk = set(Family::Cloud, Area::Polkit);
        assert_eq!(
            pk.listing("/usr/share/polkit-1/rules.d").unwrap(),
            ["50-default.rules", "systemd-networkd.rules"]
        );
        let pn = set(Family::Netinst, Area::Polkit);
        assert!(pn.absent().any(|p| p == "/etc/polkit-1"));
        assert_eq!(
            pn.lines("polkit.service")
                .unwrap()
                .iter()
                .find(|l| l.starts_with("LoadState=")),
            Some(&"LoadState=not-found")
        );
        let p = product();
        assert!(p.file(crate::profile::PRODUCT_SSH_DROPIN).is_some());
        assert!(p.file(crate::profile::PRODUCT_POLKIT_RULE).is_some());
    }
}
