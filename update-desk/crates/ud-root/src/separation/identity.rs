//! Identity, NSS and shadow (PLAN Task 28b Part 2, Batch 2.1; C5, P290's
//! NSS row, P291-Q5 and Q6).
//!
//! Root reads the account files and `nsswitch.conf` itself and computes,
//! by number, each named account's UID, primary group and supplementary
//! groups, and the password-field rules (**designer's calls** where PLAN
//! leaves the how open):
//! - `nsswitch.conf` is the family's captured file, directive for
//!   directive (`files` on `cloud`, `files systemd` on `netinst`, no
//!   `initgroups` line). The userdb record directories are absent and
//!   `/run/systemd/userdb` holds only `io.systemd.DynamicUser`, as
//!   captured; so no userdb record can name a protected identity, and the
//!   `systemd` source adds nothing but dynamic users, whose range must not
//!   hold a protected UID;
//! - `/etc/passwd`, `/etc/group`, `/etc/shadow` and `/etc/gshadow` parse
//!   whole, each name once; a compat (`+`/`-`) line is another provider;
//! - the control account and Pi exist once, are not UID 0, differ, and
//!   have no second local name (an alias refuses, P291-Q5). An enrolled
//!   account exists and collides with neither; its aliases are resolved
//!   and reported;
//! - supplementary groups are those whose member list, in `/etc/group` or
//!   in `/etc/gshadow` (which `newgrp` honours), names the account or an
//!   alias;
//! - Pi holds no group but its own: its primary group exists, is not GID 0
//!   or a listed group, is no other account's primary group, names no
//!   member but Pi, and Pi is a member of no other group;
//! - where the family's `su` path keeps `nullok`
//!   ([`super::pam::su_keeps_nullok`]), any empty shadow password field
//!   refuses the host; every passwd field is `x`, as captured (`pam_unix`
//!   would use any other as the password); an unreadable or incomplete
//!   shadow refuses; a locked field (`*`, or one starting with `!`) is not
//!   empty. The control account's and Pi's fields must be locked.

use std::collections::{BTreeMap, BTreeSet};

use ud_root_proto::fixtures::{self, Area};
use ud_root_proto::profile::{Family, LISTED_GROUPS};
use ud_root_proto::reply::{CheckRefusalCode as C, CheckedIdentity};

use super::{Names, Node, Refusals, Snapshot, judge_set};

pub const PASSWD: &str = "/etc/passwd";
pub const GROUP: &str = "/etc/group";
pub const SHADOW: &str = "/etc/shadow";
pub const GSHADOW: &str = "/etc/gshadow";

/// systemd's dynamic-user UID range (`DynamicUser=`), which the `systemd`
/// NSS source may resolve on `netinst`.
const DYNAMIC_UIDS: std::ops::RangeInclusive<u32> = 61184..=65519;

/// An account as root resolved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    /// Every other local name with this UID.
    pub aliases: Vec<String>,
    /// The supplementary GIDs, primary GID excluded.
    pub groups: BTreeSet<u32>,
    /// The GIDs whose `gshadow` administrator list names it or an alias
    /// (review P307-C4: `gpasswd` lets an administrator add members).
    pub admin_of: BTreeSet<u32>,
    /// Its home, as `/etc/passwd` gives it.
    pub home: String,
}

impl Resolved {
    pub fn checked(&self) -> CheckedIdentity {
        CheckedIdentity {
            name: self.name.clone(),
            uid: self.uid,
            aliases: self.aliases.clone(),
        }
    }
}

/// The identities the rest of the check uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identities {
    pub control: Resolved,
    pub pi: Resolved,
    pub enrolled: Vec<Resolved>,
    /// Every local account name's UID (for the polkit and `sshd` users).
    pub uids: BTreeMap<String, u32>,
    /// Every local group name's GID.
    pub gids: BTreeMap<String, u32>,
    /// Every local account's UID and primary GID, and the GIDs whose
    /// `/etc/group` member list names it exactly: what NSS `initgroups`
    /// gives a process started as it (review P308-C1). No `gshadow` entry
    /// counts here.
    pub accounts: BTreeMap<String, (u32, u32, BTreeSet<u32>)>,
}

/// The two kinds of group facts (review P308-C1; one rule for every
/// recogniser):
/// - **authority an identity could acquire** ([`Resolved::groups`] and
///   [`Resolved::admin_of`]): the conservative union of `/etc/group`
///   membership, `gshadow` membership and `gshadow` administration, every
///   name of its UID counted, since `newgrp` and `gpasswd` can turn each
///   into a group it holds. Used only to **refuse**: Pi's groups, and the
///   enrolled accounts' listed groups (Part B);
/// - **credentials a service is launched with** ([`Identities::launch`]):
///   exactly as systemd forms them for `User=`, `Group=` and
///   `SupplementaryGroups=`: the user's UID, the `Group=` or else the
///   user's primary GID, `initgroups` over the profile's NSS group source
///   (`/etc/group` alone on both families: `files`, and on `netinst`
///   `systemd`, which adds only dynamic users' groups, absent here), and
///   the `SupplementaryGroups=`. Used for **positive** access claims (what
///   polkitd can read when it activates), never widened by `gshadow`.
///
/// A service's numeric credentials: its UID, its GID and its supplementary
/// GIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creds {
    pub uid: u32,
    pub gid: u32,
    pub groups: BTreeSet<u32>,
}

struct Pw<'a> {
    name: &'a str,
    pass: &'a str,
    uid: u32,
    gid: u32,
    home: &'a str,
}

struct Gr<'a> {
    name: &'a str,
    gid: u32,
    members: Vec<&'a str>,
}

fn text<'a>(snap: &'a Snapshot, path: &str, r: &mut Refusals) -> Option<&'a str> {
    match snap.get(path) {
        Node::File(t) => Some(t),
        Node::Unreadable => {
            r.push(C::Unreadable, path);
            None
        }
        _ => {
            r.push(C::Identity, path);
            None
        }
    }
}

/// Splits each line of `t` into exactly `n` `:`-fields; any other line, a
/// compat (`+`/`-`) entry or a repeated name refuses with `code`.
///
/// Review P307's lesson: root must not parse these files more loosely than
/// glibc's `files` source, so it accepts only their canonical subset and
/// refuses the rest, rather than normalising: printable ASCII and LF only
/// (no TAB, CR or other byte), a final newline, and no blank line, no line
/// starting with a space or `#` (glibc skips leading blanks and comment
/// lines; `str::lines` would read them otherwise). A file outside the
/// subset gives no fields at all.
fn fields<'a>(t: &'a str, n: usize, path: &str, code: C, r: &mut Refusals) -> Vec<Vec<&'a str>> {
    let mut out: Vec<Vec<&'a str>> = Vec::new();
    let mut seen = BTreeSet::new();
    let canonical = t.bytes().all(|b| b == b'\n' || (0x20..=0x7e).contains(&b))
        && (t.is_empty() || t.ends_with('\n'))
        && t.split_terminator('\n')
            .all(|l| !l.is_empty() && !l.starts_with(' ') && !l.starts_with('#'));
    if !canonical {
        r.push(code, path);
        return out;
    }
    for l in t.split_terminator('\n') {
        let f: Vec<&str> = l.split(':').collect();
        if f.len() != n || f[0].is_empty() || !seen.insert(f[0]) {
            r.push(code, path);
            continue;
        }
        if f[0].starts_with('+') || f[0].starts_with('-') {
            r.push(C::Nss, path);
            continue;
        }
        out.push(f);
    }
    out
}

fn members(s: &str) -> Vec<&str> {
    s.split(',').filter(|m| !m.is_empty()).collect()
}

/// A locked password field: `*`, or one starting with `!` (P291-Q6: a
/// locked field is not an empty one).
pub fn locked(field: &str) -> bool {
    field == "*" || field.starts_with('!')
}

/// The check of 2.1 for `family`, on the files in `snap`, about `names`.
/// The identities, when every named account resolved.
pub fn check(
    family: Family,
    snap: &Snapshot,
    names: Names<'_>,
    r: &mut Refusals,
) -> Option<Identities> {
    judge_set(snap, &fixtures::set(family, Area::Nss), names, C::Nss, r);

    let passwd = text(snap, PASSWD, r);
    let group = text(snap, GROUP, r);
    let gshadow = text(snap, GSHADOW, r);
    let shadow = text(snap, SHADOW, r);

    let pw: Vec<Pw<'_>> = passwd
        .map(|t| fields(t, 7, PASSWD, C::Identity, r))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| match (number(f[2]), number(f[3])) {
            (Some(uid), Some(gid)) => Some(Pw {
                name: f[0],
                pass: f[1],
                uid,
                gid,
                home: f[5],
            }),
            _ => {
                r.push(C::Identity, PASSWD);
                None
            }
        })
        .collect();
    let gr: Vec<Gr<'_>> = group
        .map(|t| fields(t, 4, GROUP, C::Identity, r))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| match number(f[2]) {
            Some(gid) => Some(Gr {
                name: f[0],
                gid,
                members: members(f[3]),
            }),
            None => {
                r.push(C::Identity, GROUP);
                None
            }
        })
        .collect();
    // gshadow: name, password, administrators, members.
    let gs: BTreeMap<&str, Vec<&str>> = gshadow
        .map(|t| fields(t, 4, GSHADOW, C::Identity, r))
        .unwrap_or_default()
        .into_iter()
        .map(|f| (f[0], members(f[3])))
        .collect();
    let gs_admins: BTreeMap<&str, Vec<&str>> = gshadow
        .map(|t| fields(t, 4, GSHADOW, C::Identity, &mut Refusals::default()))
        .unwrap_or_default()
        .into_iter()
        .map(|f| (f[0], members(f[2])))
        .collect();

    // The password fields (P291-Q6).
    let nullok = super::pam::su_keeps_nullok(family);
    let mut sh: BTreeMap<&str, &str> = BTreeMap::new();
    if let Some(t) = shadow {
        for f in fields(t, 9, SHADOW, C::Shadow, r) {
            sh.insert(f[0], f[1]);
        }
        for p in &pw {
            match sh.get(p.name) {
                None => r.push(C::Shadow, SHADOW),
                Some(field) if nullok && field.is_empty() => r.push(C::Shadow, p.name),
                Some(_) => {}
            }
            // `pam_unix` uses passwd's own field unless it is `x`: the
            // captured form has `x` on every line.
            if p.pass != "x" {
                r.push(C::Shadow, p.name);
            }
        }
        for n in [names.control, names.pi] {
            if sh.get(n).is_some_and(|f| !locked(f)) {
                r.push(C::Shadow, n);
            }
        }
    }

    let uids: BTreeMap<String, u32> = pw.iter().map(|p| (p.name.to_owned(), p.uid)).collect();
    let gids: BTreeMap<String, u32> = gr.iter().map(|g| (g.name.to_owned(), g.gid)).collect();
    // Membership is judged per numeric GID: every name of a GID counts
    // (review P307-C3).
    let groups_of = |all: &[&str], primary: u32| -> (BTreeSet<u32>, BTreeSet<u32>) {
        let named =
            |ms: Option<&Vec<&str>>| ms.is_some_and(|ms| ms.iter().any(|m| all.contains(m)));
        let mut groups: BTreeSet<u32> = gr
            .iter()
            .filter(|g| g.members.iter().any(|m| all.contains(m)) || named(gs.get(g.name)))
            .map(|g| g.gid)
            .collect();
        groups.remove(&primary);
        let admin_of = gr
            .iter()
            .filter(|g| named(gs_admins.get(g.name)))
            .map(|g| g.gid)
            .chain(
                // An administrator entry for a name /etc/group lacks.
                gs_admins
                    .iter()
                    .filter(|(n, ms)| !gr.iter().any(|g| g.name == **n) && named(Some(ms)))
                    .map(|_| u32::MAX),
            )
            .collect();
        (groups, admin_of)
    };
    let accounts: BTreeMap<String, (u32, u32, BTreeSet<u32>)> = pw
        .iter()
        .map(|p| {
            let listed: BTreeSet<u32> = gr
                .iter()
                .filter(|g| g.members.contains(&p.name))
                .map(|g| g.gid)
                .collect();
            (p.name.to_owned(), (p.uid, p.gid, listed))
        })
        .collect();
    let resolve = |name: &str, r: &mut Refusals| -> Option<Resolved> {
        let Some(p) = pw.iter().find(|p| p.name == name) else {
            r.push(C::Identity, name);
            return None;
        };
        let aliases: Vec<String> = pw
            .iter()
            .filter(|o| o.uid == p.uid && o.name != name)
            .map(|o| o.name.to_owned())
            .collect();
        let all: Vec<&str> = std::iter::once(name)
            .chain(aliases.iter().map(String::as_str))
            .collect();
        let (groups, admin_of) = groups_of(&all, p.gid);
        Some(Resolved {
            name: name.to_owned(),
            uid: p.uid,
            gid: p.gid,
            aliases,
            groups,
            admin_of,
            home: p.home.to_owned(),
        })
    };

    let control = resolve(names.control, r);
    let pi = resolve(names.pi, r);
    let enrolled: Vec<Option<Resolved>> = names.enrolled.iter().map(|n| resolve(n, r)).collect();

    for id in [&control, &pi].into_iter().flatten() {
        if id.uid == 0 {
            r.push(C::Identity, &id.name);
        }
        for a in &id.aliases {
            r.push(C::Aliases, a);
        }
        if DYNAMIC_UIDS.contains(&id.uid) {
            r.push(C::Nss, &id.name);
        }
    }
    if let (Some(c), Some(p)) = (&control, &pi)
        && c.uid == p.uid
    {
        r.push(C::Identity, &p.name);
    }
    for e in enrolled.iter().flatten() {
        let hits = |o: &Option<Resolved>| o.as_ref().is_some_and(|o| o.uid == e.uid);
        if hits(&control) || hits(&pi) {
            r.push(C::Identity, &e.name);
        }
    }

    // Pi holds no group but its own (C5), judged per numeric GID: its
    // primary GID has exactly one name in /etc/group (a second name for it
    // is ambiguous and refuses, review P307-C3), which is no listed group
    // and no other account's primary group, names no member but Pi in
    // group or gshadow, and has no gshadow administrator; Pi is a member
    // of no other group and administers none (P307-C4).
    if let Some(p) = &pi {
        let names: Vec<&Gr<'_>> = gr.iter().filter(|g| g.gid == p.gid).collect();
        match names.as_slice() {
            [g] => {
                let shared = pw.iter().any(|o| o.gid == p.gid && o.uid != p.uid);
                let foreign = g.members.iter().any(|m| *m != p.name)
                    || gs
                        .get(g.name)
                        .is_some_and(|ms| ms.iter().any(|m| *m != p.name));
                let administered = gs_admins.get(g.name).is_some_and(|a| !a.is_empty());
                if p.gid == 0
                    || LISTED_GROUPS.contains(&g.name)
                    || shared
                    || foreign
                    || administered
                {
                    r.push(C::Groups, &p.name);
                }
            }
            _ => r.push(C::Groups, &p.name),
        }
        if !p.groups.is_empty() || !p.admin_of.is_empty() {
            r.push(C::Groups, &p.name);
        }
    }

    Some(Identities {
        control: control?,
        pi: pi?,
        enrolled: enrolled.into_iter().collect::<Option<Vec<_>>>()?,
        uids,
        gids,
        accounts,
    })
}

impl Identities {
    /// The credentials systemd launches a service with, for its `User=`,
    /// `Group=` and `SupplementaryGroups=` (names or canonical numbers), as
    /// [`Identities`]' second kind of group fact says; `None` when the user
    /// or a group does not resolve.
    pub fn launch(&self, user: &str, group: Option<&str>, supplementary: &[&str]) -> Option<Creds> {
        let gid_of = |g: &str| number(g).or_else(|| self.gids.get(g).copied());
        let (uid, primary, listed) = self.accounts.get(user)?;
        let gid = match group {
            Some(g) => gid_of(g)?,
            None => *primary,
        };
        let mut groups = listed.clone();
        groups.insert(gid);
        for g in supplementary {
            groups.insert(gid_of(g)?);
        }
        Some(Creds {
            uid: *uid,
            gid,
            groups,
        })
    }
}

/// A canonical decimal ID: digits only, no sign or leading zero.
fn number(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0')))
        .then(|| s.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{self, Host};
    use super::*;

    /// The stock forms of both families pass, with the identities resolved
    /// by number.
    #[test]
    fn nss_profile_accepts_the_stock_forms() {
        for f in Family::ALL {
            let h = Host::stock(f);
            let mut r = Refusals::default();
            let ids = check(f, &h.snap, h.names(), &mut r).expect("resolved");
            assert!(r.is_empty(), "{}: {r:?}", f.as_str());
            assert_eq!((ids.control.uid, ids.control.gid), (990, 990));
            assert_eq!((ids.pi.uid, ids.pi.gid), (989, 989));
            assert!(ids.pi.groups.is_empty() && ids.pi.aliases.is_empty());
            assert_eq!(ids.enrolled[0].name, "alice");
            assert_eq!(ids.enrolled[0].groups, BTreeSet::from([27]));
            assert_eq!(ids.uids["polkitd"], 988);
        }
    }

    #[test]
    fn nss_profile_refuses_other_sources() {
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
            let nss = "/etc/nsswitch.conf";
            // initgroups: sss.
            let mut h = Host::stock(f);
            h.append(nss, "initgroups: files sss\n");
            refused(&h, C::Nss, nss);
            // An extra provider for passwd.
            let mut h = Host::stock(f);
            h.edit(nss, |t| {
                t.lines()
                    .map(|l| match l.starts_with("passwd:") {
                        true => format!("{l} sss\n"),
                        false => format!("{l}\n"),
                    })
                    .collect()
            });
            refused(&h, C::Nss, nss);
            // The other family's form is not this one's.
            let mut h = Host::stock(f);
            let other = Family::ALL.into_iter().find(|o| *o != f).unwrap();
            h.copy_from(&Host::stock(other), nss);
            refused(&h, C::Nss, nss);
            // A userdb record, for a protected UID or any other.
            let mut h = Host::stock(f);
            h.dir("/etc/userdb", &["update-desk.user", "990.user"]);
            refused(&h, C::Nss, "/etc/userdb");
            let mut h = Host::stock(f);
            h.dir(
                "/run/systemd/userdb",
                &["io.systemd.DynamicUser", "io.systemd.Multiplexer"],
            );
            refused(&h, C::Nss, "/run/systemd/userdb");
            // A compat entry is another provider.
            let mut h = Host::stock(f);
            h.append(PASSWD, "+::::::\n");
            refused(&h, C::Nss, PASSWD);
            // A second name for the control UID, or for Pi's.
            for (alias, uid) in [("ud-alias", 990), ("pi-alias", 989)] {
                let mut h = Host::stock(f);
                h.add_user(alias, uid, uid, "*");
                refused(&h, C::Aliases, alias);
            }
            // An enrolled account sharing the control UID or Pi's.
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| t.replace("alice:x:1001:", "alice:x:989:"));
            refused(&h, C::Identity, "alice");
            // A missing account, a UID 0 control account, malformed lines.
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| {
                t.replace("update-desk:x:990:", "update-desk:x:0:")
            });
            refused(&h, C::Identity, "update-desk");
            let mut h = Host::stock(f);
            h.append(PASSWD, "broken:x:12\n");
            refused(&h, C::Identity, PASSWD);
            // Pi in another group (a stale or extra membership), a
            // dangerous or shared primary group, a foreign member of its
            // own group, in group or gshadow.
            let mut h = Host::stock(f);
            h.edit(GROUP, |t| {
                t.replace("users:x:100:", "users:x:100:update-desk-pi")
            });
            refused(&h, C::Groups, "update-desk-pi");
            let mut h = Host::stock(f);
            h.edit(GSHADOW, |t| {
                t.replace("staff:*::", "staff:*::update-desk-pi")
            });
            refused(&h, C::Groups, "update-desk-pi");
            for (from, to) in [
                ("update-desk-pi:x:989:989:", "update-desk-pi:x:989:0:"),
                ("update-desk-pi:x:989:989:", "update-desk-pi:x:989:50:"),
                ("update-desk-pi:x:989:989:", "update-desk-pi:x:989:990:"),
            ] {
                let mut h = Host::stock(f);
                h.edit(PASSWD, |t| t.replace(from, to));
                refused(&h, C::Groups, "update-desk-pi");
            }
            let mut h = Host::stock(f);
            h.edit(GROUP, |t| {
                t.replace("update-desk-pi:x:989:", "update-desk-pi:x:989:alice")
            });
            refused(&h, C::Groups, "update-desk-pi");
            // P307-C3: a second name for Pi's primary GID, before a listed
            // group (Pi would hold the numeric disk group), and a foreign
            // member under that second name only.
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| {
                t.replace("update-desk-pi:x:989:989:", "update-desk-pi:x:989:6:")
            });
            h.edit(GROUP, |t| {
                t.replace("disk:x:6:", "pi-private:x:6:\ndisk:x:6:")
            });
            refused(&h, C::Groups, "update-desk-pi");
            let mut h = Host::stock(f);
            h.append(GROUP, "pi-twin:x:989:alice\n");
            refused(&h, C::Groups, "update-desk-pi");
            // P307-C4: Pi as a gshadow administrator of another group, and
            // an administrator of Pi's own group.
            let mut h = Host::stock(f);
            h.edit(GSHADOW, |t| {
                t.replace("sudo:*::alice", "sudo:*:update-desk-pi:alice")
            });
            refused(&h, C::Groups, "update-desk-pi");
            let mut h = Host::stock(f);
            h.edit(GSHADOW, |t| {
                t.replace("update-desk-pi:!::", "update-desk-pi:!:alice:")
            });
            refused(&h, C::Groups, "update-desk-pi");
            // The files' canonical subset (P307's lesson): glibc skips a
            // leading blank and a comment line, and reads no TAB or CR.
            for (path, from, to) in [
                (PASSWD, "alice:x:", " alice:x:"),
                (PASSWD, "alice:x:", "#\nalice:x:"),
                (GROUP, "users:x:100:", "users:x:100:\t"),
                (GSHADOW, "staff:*::", "staff:*::\r"),
                (PASSWD, "alice:x:1001:", "alice:x:01001:"),
            ] {
                let mut h = Host::stock(f);
                h.edit(path, |t| t.replace(from, to));
                refused(&h, C::Identity, path);
            }
            // A protected UID in the dynamic-user range.
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| {
                t.replace("update-desk-pi:x:989:", "update-desk-pi:x:61200:")
            });
            refused(&h, C::Nss, "update-desk-pi");
            // Unreadable inputs.
            for p in [nss, PASSWD, GROUP, GSHADOW, "/run/systemd/userdb"] {
                let mut h = Host::stock(f);
                h.unreadable(p);
                refused(&h, C::Unreadable, p);
            }
        }
    }

    #[test]
    fn empty_password_refused_while_su_keeps_nullok() {
        for f in Family::ALL {
            // VM-0: both families keep `nullok` on su's path, read from the
            // family's own PAM fixture.
            assert!(super::super::pam::su_keeps_nullok(f), "{}", f.as_str());
            let run = |h: &Host| {
                let mut r = Refusals::default();
                check(f, &h.snap, h.names(), &mut r);
                r
            };
            // An empty field refuses, for any account.
            let mut h = Host::stock(f);
            h.edit(SHADOW, |t| t.replace("alice:!:", "alice::"));
            assert!(run(&h).has(C::Shadow, "alice"));
            // So does an empty passwd field, and a password in passwd
            // itself, whatever shadow says.
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| t.replace("daemon:x:", "daemon::"));
            assert!(run(&h).has(C::Shadow, "daemon"));
            let mut h = Host::stock(f);
            h.edit(PASSWD, |t| {
                t.replace("update-desk:x:", "update-desk:$y$j9T$a$b:")
            });
            assert!(run(&h).has(C::Shadow, "update-desk"));
            // A locked field passes: `*`, `!`, `!*` and a `!`-prefixed hash.
            let mut h = Host::stock(f);
            h.edit(SHADOW, |t| t.replace("alice:!:", "alice:!$y$j9T$abc$def:"));
            assert!(run(&h).is_empty(), "{:?}", run(&h));
            // A usable hash for the control account or Pi refuses.
            for n in ["update-desk", "update-desk-pi"] {
                let mut h = Host::stock(f);
                h.edit(SHADOW, |t| {
                    t.replace(&format!("{n}:*:"), &format!("{n}:$y$j9T$a$b:"))
                });
                assert!(run(&h).has(C::Shadow, n), "{n}");
            }
            // An unreadable or incomplete shadow refuses.
            let mut h = Host::stock(f);
            h.unreadable(SHADOW);
            assert!(run(&h).has(C::Unreadable, SHADOW));
            let mut h = Host::stock(f);
            h.edit(SHADOW, |t| {
                t.lines()
                    .filter(|l| !l.starts_with("alice:"))
                    .map(|l| format!("{l}\n"))
                    .collect()
            });
            assert!(run(&h).has(C::Shadow, SHADOW));
            let mut h = Host::stock(f);
            h.append(SHADOW, "short:*:1\n");
            assert!(run(&h).has(C::Shadow, SHADOW));
        }
    }

    /// P308-C1: the two kinds of group facts. What an identity could
    /// acquire counts gshadow; what a service is launched with does not.
    #[test]
    fn launch_credentials_are_formed_as_systemd_forms_them() {
        let f = Family::Cloud;
        let mut h = Host::stock(f);
        h.edit(GSHADOW, |t| t.replace("staff:*::", "staff:*::polkitd"));
        h.edit(GROUP, |t| t.replace("adm:x:4:", "adm:x:4:polkitd"));
        let mut r = Refusals::default();
        let ids = check(f, &h.snap, h.names(), &mut r).unwrap();
        let c = ids.launch("polkitd", None, &[]).unwrap();
        assert_eq!((c.uid, c.gid), (988, 988));
        assert_eq!(c.groups, BTreeSet::from([4, 988]));
        let c = ids
            .launch("polkitd", Some("staff"), &["disk", "100"])
            .unwrap();
        assert_eq!(c.gid, 50);
        assert_eq!(c.groups, BTreeSet::from([4, 6, 50, 100]));
        assert_eq!(ids.launch("polkitd", Some("nosuch"), &[]), None);
        assert_eq!(ids.launch("nosuch", None, &[]), None);
        // The authority Pi could acquire still counts gshadow (refusing).
        let mut h = Host::stock(f);
        h.edit(GSHADOW, |t| {
            t.replace("staff:*::", "staff:*::update-desk-pi")
        });
        let mut r = Refusals::default();
        let ids = check(f, &h.snap, h.names(), &mut r).unwrap();
        assert!(ids.pi.groups.contains(&50) && r.has(C::Groups, "update-desk-pi"));
        assert!(ids.launch("update-desk-pi", None, &[]).unwrap().groups == BTreeSet::from([989]));
    }

    #[test]
    fn the_stock_host_has_the_captured_shadow_forms() {
        let h = Host::stock(Family::Cloud);
        let Node::File(t) = h.snap.get(SHADOW) else {
            panic!()
        };
        assert!(t.contains("root:*:") && t.contains("sshd:!*:"));
        assert_eq!(testkit::PI, "update-desk-pi");
    }
}
