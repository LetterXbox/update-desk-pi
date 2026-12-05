//! The PAM profile (PLAN Task 28b Part 2, Batch 2.2; C3, P290's PAM row):
//! "Accept only exact, versioned authentication/session fixtures and their
//! complete declared dependencies"; "Unknown modules, controls, includes,
//! configuration dependencies, or unreadable files **refuse**."
//!
//! What is judged (**designer's calls**):
//! - `/etc/pam.d` and `/usr/lib/pam.d` hold exactly the family's files
//!   (an extra file is another stack, and one in `/etc/pam.d` would
//!   override its vendor counterpart), and each file is the captured one,
//!   directive for directive. That covers every checked stack (`sshd`,
//!   `systemd-user`, `su`, `su-l`, `sudo`, `sudo-i`, `runuser`,
//!   `runuser-l`, `login`, `other`, `polkit-1` on `cloud`, `cron` on
//!   `netinst`) and every file they include, and the stock `pam_permit`
//!   and success-jump sequences as whole accepted files (P290 §4). A
//!   reordered control, an extra include, a permissive module, a session
//!   `pam_group` or an unknown module is a different directive sequence;
//! - the configuration files the stacks' modules declare: `pam_env`'s
//!   (`/etc/security/pam_env.conf`, `/etc/environment`), `pam_limits`'s
//!   (`limits.conf` and `limits.d`), `pam_group`'s (`group.conf`),
//!   `pam_unix` and `pam_umask`'s (`/etc/login.defs`) and `pam_systemd`'s
//!   (`logind.conf` and its drop-in directories), and the absence of
//!   `/etc/nologin`, `/run/nologin`, `/etc/securetty`, SELinux's
//!   configuration and the motd and access drop-in directories, as
//!   captured;
//! - `/etc/default/locale` (`pam_env`'s `envfile`) records the installer's
//!   locale choice (`cloud`: `LANG=C.UTF-8`; `netinst`:
//!   `LANG="en_US.UTF-8"`), so it is judged by rule, not by fixture: it is
//!   the captured link to `../locale.conf`, root's, and `/etc/locale.conf`
//!   holds only `LANG`, `LANGUAGE` and `LC_*` assignments of a locale-name
//!   value;
//! - the module objects themselves are the trusted base's (their files
//!   are the account-and-policy class, Batch 2.8).
//!
//! The polkit stack is accepted as captured but is not the barrier
//! protecting Pi (P290 §4: "Polkit PAM is not the barrier protecting Pi
//! under unconditional denial").

use ud_root_proto::fixtures::{self, Area, Form};
use ud_root_proto::profile::Family;
use ud_root_proto::reply::CheckRefusalCode as C;

use super::{Names, Node, Refusals, Snapshot, judge_set};

pub const LOCALE: &str = "/etc/default/locale";
/// What [`LOCALE`] links to on both baselines (VM-0), relative to
/// `/etc/default`.
pub const LOCALE_LINK: &str = "../locale.conf";
pub const LOCALE_CONF: &str = "/etc/locale.conf";

/// Whether the family's `su` authentication path keeps `nullok`, read from
/// its PAM fixture: `su`'s `auth` lines and every file they include
/// (P291-Q6's condition, so the empty-password rule rests on the fixture
/// that is accepted, not on a constant).
pub fn su_keeps_nullok(family: Family) -> bool {
    let set = fixtures::set(family, Area::Pam);
    let mut todo = vec!["/etc/pam.d/su".to_owned()];
    let mut seen = Vec::new();
    while let Some(path) = todo.pop() {
        if seen.contains(&path) {
            continue;
        }
        let Some((_, lines)) = set.file(&path) else {
            continue;
        };
        for l in lines {
            let t: Vec<&str> = l.split_whitespace().collect();
            match t.as_slice() {
                ["@include", f] => todo.push(format!("/etc/pam.d/{f}")),
                ["auth", "include" | "substack", f] => todo.push(format!("/etc/pam.d/{f}")),
                // A control in brackets is several tokens, so the module is
                // found by name.
                ["auth", rest @ ..] => {
                    if let Some(i) = rest.iter().position(|w| *w == "pam_unix.so")
                        && rest[i + 1..].contains(&"nullok")
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        seen.push(path);
    }
    false
}

/// `pam_env`'s `envfile` form, judged in its canonical subset: comment
/// lines, and otherwise only lines that are exactly `KEY=VALUE`, no space,
/// TAB or other byte around them (P307's lesson: nothing is normalised).
fn locale_ok(text: &str) -> bool {
    Form::Hash.kept(text).is_some_and(|lines| {
        lines.iter().all(|w| {
            if w.contains([' ', '\t']) {
                return false;
            }
            let Some((k, v)) = w.split_once('=') else {
                return false;
            };
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            (k == "LANG"
                || k == "LANGUAGE"
                || k.strip_prefix("LC_")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase())))
                && !v.is_empty()
                && v.len() <= 64
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._@-:".contains(&b))
        })
    })
}

/// The check of 2.2 for `family` on the files in `snap`.
pub fn check(family: Family, snap: &Snapshot, names: Names<'_>, r: &mut Refusals) {
    judge_set(snap, &fixtures::set(family, Area::Pam), names, C::Pam, r);
    // The captured link, root's, then its target judged by rule.
    match snap.get(LOCALE) {
        Node::Link(t) if t == LOCALE_LINK && snap.meta(LOCALE).is_some_and(|m| m.uid == 0) => {
            match snap.get(LOCALE_CONF) {
                Node::File(t) if locale_ok(t) => {}
                Node::Unreadable => r.push(C::Unreadable, LOCALE_CONF),
                _ => r.push(C::Pam, LOCALE_CONF),
            }
        }
        Node::Unreadable => r.push(C::Unreadable, LOCALE),
        _ => r.push(C::Pam, LOCALE),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Host;
    use super::*;

    #[test]
    fn pam_profile_accepts_the_stock_stacks() {
        for f in Family::ALL {
            let h = Host::stock(f);
            let mut r = Refusals::default();
            check(f, &h.snap, h.names(), &mut r);
            assert!(r.is_empty(), "{}: {r:?}", f.as_str());
        }
        // Each family's own locale form passes on either (the installer's
        // choice), and the stacks are the family's own: netinst's
        // common-session is not cloud's.
        assert!(locale_ok("LANG=C.UTF-8\n"));
        assert!(locale_ok(
            "#  File generated by update-locale\nLANG=\"en_US.UTF-8\"\n"
        ));
        let mut h = Host::stock(Family::Cloud);
        h.copy_from(&Host::stock(Family::Netinst), "/etc/pam.d/common-session");
        let mut r = Refusals::default();
        check(Family::Cloud, &h.snap, h.names(), &mut r);
        assert!(r.has(C::Pam, "/etc/pam.d/common-session"), "{r:?}");
    }

    #[test]
    fn pam_profile_refuses_altered_stacks() {
        for f in Family::ALL {
            let refused = |h: &Host, code: C, detail: &str| {
                let mut r = Refusals::default();
                check(f, &h.snap, h.names(), &mut r);
                assert!(
                    r.has(code, detail),
                    "{} {code:?} {detail}: {r:?}",
                    f.as_str()
                );
            };
            let auth = "/etc/pam.d/common-auth";
            // A reordered control: the deny before the unix jump.
            let mut h = Host::stock(f);
            h.edit(auth, |t| {
                let mut v: Vec<&str> = t.lines().collect();
                let i = v.iter().position(|l| l.contains("pam_unix.so")).unwrap();
                v.swap(i, i + 1);
                v.join("\n") + "\n"
            });
            refused(&h, C::Pam, auth);
            // A changed control word.
            let mut h = Host::stock(f);
            h.edit(auth, |t| t.replace("requisite", "optional"));
            refused(&h, C::Pam, auth);
            // An extra include, in sshd.
            let mut h = Host::stock(f);
            h.append("/etc/pam.d/sshd", "@include common-extra\n");
            refused(&h, C::Pam, "/etc/pam.d/sshd");
            // Permissive authentication.
            let mut h = Host::stock(f);
            h.edit(auth, |t| format!("auth sufficient pam_permit.so\n{t}"));
            refused(&h, C::Pam, auth);
            // Session-time group grants: pam_group for SSH and for the
            // user manager, and a grant in group.conf itself.
            let mut h = Host::stock(f);
            h.append("/etc/pam.d/sshd", "auth optional pam_group.so\n");
            refused(&h, C::Pam, "/etc/pam.d/sshd");
            let mut h = Host::stock(f);
            h.append(
                "/usr/lib/pam.d/systemd-user",
                "session optional pam_group.so\n",
            );
            refused(&h, C::Pam, "/usr/lib/pam.d/systemd-user");
            let mut h = Host::stock(f);
            h.append("/etc/security/group.conf", "*;*;*;Al0000-2400;sudo\n");
            refused(&h, C::Pam, "/etc/security/group.conf");
            // An override of the vendor stack in /etc, and an extra stack.
            let mut h = Host::stock(f);
            h.add_entry(
                "/etc/pam.d",
                "systemd-user",
                "session optional pam_permit.so\n",
            );
            refused(&h, C::Pam, "/etc/pam.d");
            // An unknown module.
            let mut h = Host::stock(f);
            h.edit("/etc/pam.d/su", |t| {
                t.replace("pam_rootok.so", "pam_exec.so /x")
            });
            refused(&h, C::Pam, "/etc/pam.d/su");
            // An environment injection through pam_env's files.
            let mut h = Host::stock(f);
            h.append("/etc/environment", "LD_PRELOAD=/tmp/x.so\n");
            refused(&h, C::Pam, "/etc/environment");
            let mut h = Host::stock(f);
            h.append(LOCALE_CONF, "LD_PRELOAD=/tmp/x.so\n");
            refused(&h, C::Pam, LOCALE_CONF);
            // The locale link elsewhere, or a plain file in its place.
            for target in ["/tmp/locale", "../environment"] {
                let mut h = Host::stock(f);
                h.link(LOCALE, target);
                refused(&h, C::Pam, LOCALE);
            }
            let mut h = Host::stock(f);
            h.file(LOCALE, "LANG=C.UTF-8\n");
            refused(&h, C::Pam, LOCALE);
            // A present nologin or SELinux configuration is not the form.
            let mut h = Host::stock(f);
            h.file("/etc/selinux/config", "SELINUX=permissive\n");
            refused(&h, C::Pam, "/etc/selinux/config");
            // P307-C7: a captured directive prefixed with U+2003 EM SPACE
            // (Linux-PAM denies it), its TABs respaced, or a line continued
            // by a backslash: none is the captured line, and none matches.
            let mut h = Host::stock(f);
            h.edit(auth, |t| t.replacen("auth\t", "\u{2003}auth\t", 1));
            refused(&h, C::Pam, auth);
            let mut h = Host::stock(f);
            h.edit(auth, |t| t.replacen("auth\t", "auth    ", 1));
            refused(&h, C::Pam, auth);
            let mut h = Host::stock(f);
            h.edit(auth, |t| t.replacen("pam_deny.so", "pam_deny.so \\\n", 1));
            refused(&h, C::Pam, auth);
            let mut h = Host::stock(f);
            h.edit(LOCALE_CONF, |t| t.replacen("LANG=", "LANG = ", 1));
            refused(&h, C::Pam, LOCALE_CONF);
            // Unreadable files and directories.
            for p in [
                auth,
                "/etc/pam.d",
                "/usr/lib/pam.d/systemd-user",
                LOCALE,
                LOCALE_CONF,
            ] {
                let mut h = Host::stock(f);
                h.unreadable(p);
                refused(&h, C::Unreadable, p);
            }
        }
    }
}
