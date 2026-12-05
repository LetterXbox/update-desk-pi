//! The SSH profile (PLAN Task 28b Part 2, Batch 2.3; P290's SSH row, C5,
//! P291-C5, P293-C1 and ruling 2, P299).
//!
//! Root reads the files and asks `sshd` for the effective settings of Pi,
//! of the control account and of a synthetic other account (P291-Q3). What
//! is judged (**designer's calls** where PLAN leaves the how open):
//! - the main file is the family's captured one, directive for directive
//!   (its `Include` of `sshd_config.d/*.conf` first; `cloud` adds
//!   `PasswordAuthentication no` and `ClientAliveInterval 120`);
//! - `sshd_config.d` holds the product drop-in alone, in its exact form
//!   (`Match User <pi>` with the product key file and Pi's password and
//!   keyboard-interactive authentication off). Any other file refuses,
//!   whatever its name: an earlier one could win OpenSSH's first
//!   assignment (P299), and any other `Match`, an `AuthorizedKeysCommand`
//!   or another `AuthorizedKeysFile` is another file or another form;
//! - Pi's product key file is the only entry of `/etc/ssh/update-desk`,
//!   root's, 0755; the file is root's, 0644, one link, one line
//!   `restrict <type> <base64>`; `/etc/ssh`, `/etc` and `/` are root's
//!   directories, not writable by group or others; none has an extended
//!   ACL. So Pi can traverse and read the path, and replace nothing on it
//!   (P293-C1);
//! - `sshd -T`'s global answer, the control account's and the other
//!   account's are each exactly the family's captured global answer, and
//!   Pi's is exactly the captured product form (only `authorizedkeysfile`
//!   differs, and on `netinst` `passwordauthentication`). VM-0 found the
//!   three byte-identical with the product drop-in installed, so the
//!   drop-in changes no one else's login. An unknown, failed or missing
//!   answer refuses.

use ud_root_proto::fixtures::{self, Area};
use ud_root_proto::profile::{Family, PI_KEY_DIR, PRODUCT_SSH_DROPIN, pi_key_file};
use ud_root_proto::reply::CheckRefusalCode as C;

use super::{Answer, Meta, Names, Node, Refusals, Snapshot, answer_lines, judge_file};

pub const SSHD: &str = "/usr/sbin/sshd";
pub const MAIN: &str = "/etc/ssh/sshd_config";
pub const DROPINS: &str = "/etc/ssh/sshd_config.d";

/// `sshd -T`'s answers: globally, and for each account by `-C user=…`.
#[derive(Debug, Clone)]
pub struct Effective {
    pub global: Answer,
    pub control: Answer,
    pub pi: Answer,
    pub other: Answer,
}

/// Key types `ssh-keygen` writes that the product key line may name.
const KEY_TYPES: [&str; 6] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "ssh-rsa",
];

fn key_line_ok(text: &str) -> bool {
    // Exactly one line, in the canonical subset, single spaces (P307's
    // lesson: `sshd` is the consumer, so nothing is normalised).
    let Some(line) = text.strip_suffix('\n') else {
        return false;
    };
    if !fixtures::canonical(text) || line.contains('\n') || line.contains('\t') {
        return false;
    }
    let t: Vec<&str> = line.split(' ').collect();
    matches!(t.as_slice(), ["restrict", kind, b64]
        if KEY_TYPES.contains(kind)
            && !b64.is_empty()
            && b64.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)))
}

fn meta_is(m: Option<Meta>, uid: u32, gid: u32, mode: u32) -> bool {
    m.is_some_and(|m| m.uid == uid && m.gid == gid && m.mode & 0o7777 == mode && !m.acl)
}

fn root_dir(m: Option<Meta>) -> bool {
    m.is_some_and(|m| m.uid == 0 && m.mode & 0o022 == 0 && !m.acl)
}

/// The check of 2.3 for `family`.
pub fn check(family: Family, snap: &Snapshot, names: Names<'_>, eff: &Effective, r: &mut Refusals) {
    let set = fixtures::set(family, Area::Ssh);
    let product = fixtures::product();
    if let Some((form, lines)) = set.file(MAIN) {
        judge_file(snap, MAIN, form, lines, names, C::Ssh, r);
    }
    if let Some(list) = set.listing(DROPINS) {
        super::judge_listing(snap, DROPINS, list, C::Ssh, r);
    }
    if let Some((form, lines)) = product.file(PRODUCT_SSH_DROPIN) {
        judge_file(snap, PRODUCT_SSH_DROPIN, form, lines, names, C::Ssh, r);
    }

    // Pi's product key file and its directories.
    let key = pi_key_file(names.pi);
    let key_name = key.rsplit('/').next().unwrap_or_default();
    match snap.get(PI_KEY_DIR) {
        Node::Dir(n) if n.len() == 1 && n[0] == key_name => {}
        Node::Unreadable => r.push(C::Unreadable, PI_KEY_DIR),
        _ => r.push(C::Ssh, PI_KEY_DIR),
    }
    if !meta_is(snap.meta(PI_KEY_DIR), 0, 0, 0o755) {
        r.push(C::Ssh, PI_KEY_DIR);
    }
    match snap.get(&key) {
        Node::File(t) if key_line_ok(t) => {}
        Node::Unreadable => r.push(C::Unreadable, &key),
        _ => r.push(C::Ssh, &key),
    }
    if !meta_is(snap.meta(&key), 0, 0, 0o644) || snap.meta(&key).is_some_and(|m| m.nlink != 1) {
        r.push(C::Ssh, &key);
    }
    for dir in ["/etc/ssh", "/etc", "/"] {
        if !matches!(snap.get(dir), Node::Dir(_)) || !root_dir(snap.meta(dir)) {
            r.push(C::Ssh, dir);
        }
    }

    // The effective settings, from sshd itself.
    let global = set.lines("sshd-T-global").unwrap_or_default();
    let pi = set.lines("sshd-T-pi").unwrap_or_default();
    for (answer, want, who) in [
        (&eff.global, global, SSHD),
        (&eff.control, global, names.control),
        (&eff.other, global, SSHD),
        (&eff.pi, pi, names.pi),
    ] {
        if let Some(got) = answer_lines(answer, SSHD, r) {
            let want: Vec<String> = want
                .iter()
                .map(|l| fixtures::templated(l, &names.vars()))
                .collect();
            if got != want {
                r.push(C::Ssh, who);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Host;
    use super::*;

    fn run(f: Family, h: &Host) -> Refusals {
        let mut r = Refusals::default();
        check(f, &h.snap, h.names(), &h.effective, &mut r);
        r
    }

    #[test]
    fn ssh_profile_accepts_stock_and_cloud_forms() {
        for f in Family::ALL {
            let h = Host::stock(f);
            let r = run(f, &h);
            assert!(r.is_empty(), "{}: {r:?}", f.as_str());
        }
        // Each family's form is its own: cloud's main file (password
        // authentication off) is not netinst's, nor its effective settings.
        let mut h = Host::stock(Family::Netinst);
        h.copy_from(&Host::stock(Family::Cloud), MAIN);
        h.effective = Host::stock(Family::Cloud).effective;
        let r = run(Family::Netinst, &h);
        assert!(r.has(C::Ssh, MAIN) && r.has(C::Ssh, SSHD), "{r:?}");
    }

    #[test]
    fn ssh_profile_refuses_hooks_and_match() {
        for f in Family::ALL {
            let refused = |h: &Host, code: C, detail: &str| {
                let r = run(f, h);
                assert!(
                    r.has(code, detail),
                    "{} {code:?} {detail}: {r:?}",
                    f.as_str()
                );
            };
            let pi = "update-desk-pi";
            let key = pi_key_file(pi);
            // Any other Match, in the main file or a drop-in.
            let mut h = Host::stock(f);
            h.append(MAIN, "Match Group sudo\n\tPermitRootLogin yes\n");
            refused(&h, C::Ssh, MAIN);
            // An AuthorizedKeysCommand, in effect for everyone.
            let mut h = Host::stock(f);
            h.append(
                PRODUCT_SSH_DROPIN,
                "AuthorizedKeysCommand /usr/local/bin/keys\n",
            );
            h.effective.pi = h.edit_answer(&h.effective.pi.clone(), |t| {
                t.replace(
                    "authorizedkeyscommand none",
                    "authorizedkeyscommand /usr/local/bin/keys",
                )
            });
            refused(&h, C::Ssh, PRODUCT_SSH_DROPIN);
            refused(&h, C::Ssh, pi);
            // Another AuthorizedKeysFile, globally.
            let mut h = Host::stock(f);
            h.effective.global = h.edit_answer(&h.effective.global.clone(), |t| {
                t.replace(
                    "authorizedkeysfile .ssh/authorized_keys .ssh/authorized_keys2",
                    "authorizedkeysfile /var/keys/%u",
                )
            });
            refused(&h, C::Ssh, SSHD);
            // An unknown drop-in; and an earlier competing one (P299) that
            // sets Pi's key file first, whatever its name.
            for name in ["50-cloud-init.conf", "00-early.conf"] {
                let mut h = Host::stock(f);
                h.add_entry(
                    DROPINS,
                    name,
                    &format!("Match User {pi}\n\tAuthorizedKeysFile .ssh/authorized_keys\n"),
                );
                refused(&h, C::Ssh, DROPINS);
            }
            // Pi's effective key file under Pi's home: the drop-in missing.
            let mut h = Host::stock(f);
            h.absent(PRODUCT_SSH_DROPIN);
            h.dir(DROPINS, &[]);
            h.effective.pi = h.effective.global.clone();
            refused(&h, C::Ssh, PRODUCT_SSH_DROPIN);
            refused(&h, C::Ssh, pi);
            // The product key file in a directory Pi can write (mode, or
            // Pi's ownership, or an ACL), and in one Pi cannot traverse.
            for (uid, mode, acl) in [(0, 0o777, false), (989, 0o755, false), (0, 0o755, true)] {
                let mut h = Host::stock(f);
                h.meta(PI_KEY_DIR, uid, 0, 0o40000 | mode, acl);
                refused(&h, C::Ssh, PI_KEY_DIR);
            }
            let mut h = Host::stock(f);
            h.meta(PI_KEY_DIR, 0, 0, 0o40700, false);
            refused(&h, C::Ssh, PI_KEY_DIR);
            // The key file writable, unreadable by Pi, or holding more.
            for mode in [0o666, 0o600] {
                let mut h = Host::stock(f);
                h.meta(&key, 0, 0, 0o100000 | mode, false);
                refused(&h, C::Ssh, &key);
            }
            let mut h = Host::stock(f);
            h.append(&key, "ssh-ed25519 c3ludGhldGljLWV4dHJh\n");
            refused(&h, C::Ssh, &key);
            let mut h = Host::stock(f);
            h.edit(&key, |t| t.replacen("restrict ", "", 1));
            refused(&h, C::Ssh, &key);
            // A writable parent.
            let mut h = Host::stock(f);
            h.meta("/etc/ssh", 0, 0, 0o40775, false);
            refused(&h, C::Ssh, "/etc/ssh");
            // The other account's settings changed by the drop-in.
            let mut h = Host::stock(f);
            h.effective.other = h.effective.pi.clone();
            refused(&h, C::Ssh, SSHD);
            // A missing or failed answer.
            let mut h = Host::stock(f);
            h.effective.control = Answer::Failed;
            refused(&h, C::TrustedBase, SSHD);
            // Unreadable files.
            for p in [MAIN, DROPINS, key.as_str()] {
                let mut h = Host::stock(f);
                h.unreadable(p);
                refused(&h, C::Unreadable, p);
            }
        }
    }
}
