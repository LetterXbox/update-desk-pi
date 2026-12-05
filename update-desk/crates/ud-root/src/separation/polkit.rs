//! Polkit (PLAN Task 28b Part 2, Batch 2.5; C2, P290 §1, C6, P293 ruling
//! 1, P299 and P299-C1).
//!
//! Root identifies the authority implementation, the owner of its bus
//! name and that owner's process, unit and executable, the process's start
//! against the transition record and the boot, and the build's load report
//! for that process. **Designer's calls** where PLAN leaves the how open:
//! - **`cloud`** (polkitd installed): the four rule directories, in the
//!   build's order (`/etc`, `/run`, `/usr/local/share`, `/usr/share`), are
//!   the captured forms: `/etc/polkit-1/rules.d` (root's, 0750, polkitd's
//!   group) holds the product rule alone, `/run` and `/usr/local/share`
//!   are absent, and `/usr/share` holds the two stock rules; every rule
//!   file is its fixture, the product rule its exact form (unconditional
//!   denial for Pi's name, which 2.1 makes unambiguous for Pi's UID). No
//!   `.pkla` or local-authority directory exists. The activation file, the
//!   bus policy and `polkit.service` are the captured ones, and systemd
//!   reports the unit's captured properties. Then exactly one of:
//!   - **inactive** (the ordinary state at a subsequent check, P293 ruling
//!     1): no owner of the bus name, the name activatable, no polkitd
//!     process, and a **complete** transition record;
//!   - **active**: the bus name's owner is `polkit.service`'s main process,
//!     the captured executable, command line, unit and control group,
//!     running as polkitd's UID; no other polkitd process; it started after
//!     the product rule's installation in this boot, or in a later boot;
//!     and its messages begin with the build's load report for the
//!     checked rule set.
//! - **`netinst`** (the absence form, VM-0): no polkitd package, the unit
//!   not found, no activation file or bus policy, `/etc/polkit-1` absent,
//!   and the stray stock files shipped by systemd and dpkg exactly as
//!   captured. The surrounding checks stay (P299): no owner of the bus
//!   name, no activatable name, no polkitd process. Absence is never
//!   inferred from one missing path. The product rule is not installed
//!   there (a polkitd package arriving later makes the marker set mixed,
//!   so the host unsupported).
//!
//! **Rule order** (P299-C1): polkit runs rule files in the lexical order
//! of their basenames across all directories, a directory's priority only
//! breaking ties. The product rule's basename must sort strictly before
//! every other rule file's, and no other directory may hold the same
//! basename ([`rule_order`]).
//!
//! The load report's rule count with the product rule (3) is **derived**:
//! VM-0 captured the stock set's "executing 2 rules". E3 confirms it.

use ud_root_proto::fixtures::{self, Area};
use ud_root_proto::profile::{Family, PRODUCT_POLKIT_RULE};
use ud_root_proto::reply::{CheckRefusalCode as C, PolkitFacts, PolkitState};

use super::identity::Identities;
use super::{Answer, Names, Node, Refusals, Snapshot, answer_lines, judge_set};

/// The rule directories, in the build's scanning order (VM-0).
pub const RULE_DIRS: [&str; 4] = [
    "/etc/polkit-1/rules.d",
    "/run/polkit-1/rules.d",
    "/usr/local/share/polkit-1/rules.d",
    "/usr/share/polkit-1/rules.d",
];
pub const DAEMON: &str = "/usr/lib/polkit-1/polkitd";
pub const BUSCTL: &str = "/usr/bin/busctl";
pub const JOURNALCTL: &str = "/usr/bin/journalctl";

/// The bus name's owner, as `busctl --system status` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The name has no owner ("Failed to get credentials: No such device
    /// or address").
    None,
    /// Its `Key=value` lines.
    Owned(String),
    /// No answer, or one the check does not know.
    Unknown,
}

/// When the transition installed the product rule: the boot it happened
/// in and the boot clock then, in clock ticks (Batch 3 records it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInstalled {
    pub boot_id: String,
    pub ticks: u64,
}

/// What root observed of the authority.
#[derive(Debug, Clone)]
pub struct Authority {
    /// polkitd is installed (dpkg: install ok installed).
    pub installed: bool,
    /// `systemctl show` of `polkit.service`.
    pub unit: Answer,
    pub owner: Owner,
    /// `busctl --system list --activatable`: whether the name is listed.
    pub activatable: Option<bool>,
    /// Every process whose executable is [`DAEMON`] or whose name is
    /// `polkitd`: its PID and its start, in clock ticks since boot.
    pub processes: Vec<(u32, u64)>,
    /// The messages, text only, that the owner process logged this boot.
    pub journal: Answer,
    /// This boot's id.
    pub boot_id: String,
    /// The transition record: complete, and the product rule's installation.
    pub transition_complete: bool,
    pub rule_installed: Option<RuleInstalled>,
}

/// P299-C1: the product rule runs first. `files` are every rule file found,
/// as (directory, basename).
pub fn rule_order(files: &[(&str, &str)], r: &mut Refusals) {
    let product = PRODUCT_POLKIT_RULE.rsplit('/').next().unwrap_or_default();
    let product_dir = &PRODUCT_POLKIT_RULE[..PRODUCT_POLKIT_RULE.len() - product.len() - 1];
    let mine = files
        .iter()
        .filter(|(d, b)| *d == product_dir && *b == product)
        .count();
    if mine != 1 {
        r.push(C::Polkit, PRODUCT_POLKIT_RULE);
    }
    for (d, b) in files {
        if (*d, *b) == (product_dir, product) {
            continue;
        }
        if *b <= product {
            r.push(C::Polkit, &format!("{d}/{b}"));
        }
    }
}

/// `/` and every directory down to `dir`, `dir` included.
fn ancestors(dir: &str) -> Vec<String> {
    let mut out = vec!["/".to_owned()];
    let mut cur = String::new();
    for c in dir.split('/').filter(|c| !c.is_empty()) {
        cur.push('/');
        cur.push_str(c);
        out.push(cur.clone());
    }
    out
}

/// Whether an account with credentials `c` gets `want` (`4` read, `1`
/// search, `5` both) on the entry with metadata `m`, by its permission bits: the
/// owner's, else the group's (its primary or a supplementary GID), else
/// the others'. An extended ACL, or missing metadata, never grants.
fn can(m: Option<super::Meta>, c: &super::identity::Creds, want: u32) -> bool {
    let Some(m) = m else { return false };
    if m.acl {
        return false;
    }
    let bits = if m.uid == c.uid {
        m.mode >> 6
    } else if m.gid == c.gid || c.groups.contains(&m.gid) {
        m.mode >> 3
    } else {
        m.mode
    };
    bits & want == want
}

pub const UNIT: &str = "/usr/lib/systemd/system/polkit.service";

/// polkitd's launch credentials: `polkit.service`'s `User=` (the last),
/// `Group=` (the last) and `SupplementaryGroups=` (accumulated, an empty
/// assignment resetting them), read with systemd's rules, then
/// [`Identities::launch`]. `None` for anything else: no `User=`, a
/// `DynamicUser=` but `no`, an unreadable unit or an unresolved name.
fn launch_credentials(snap: &Snapshot, ids: &Identities) -> Option<super::identity::Creds> {
    let Node::File(text) = snap.get(UNIT) else {
        return None;
    };
    let (mut user, mut group, mut supp) = (None, None, Vec::new());
    for a in super::systemd::assignments(text)? {
        match a.key.as_str() {
            "User" => user = Some(a.value),
            "Group" => group = Some(a.value),
            "SupplementaryGroups" if a.value.is_empty() => supp.clear(),
            "SupplementaryGroups" => supp.extend(
                a.value
                    .split([' ', '\t'])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            ),
            "DynamicUser" if a.value != "no" => return None,
            _ => {}
        }
    }
    let supp: Vec<&str> = supp.iter().map(String::as_str).collect();
    ids.launch(&user?, group.as_deref().filter(|g| !g.is_empty()), &supp)
}

fn kv<'a>(lines: &[&'a str], key: &str) -> Option<&'a str> {
    lines
        .iter()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
}

/// The check of 2.5 for `family`. The polkit facts the result carries.
pub fn check(
    family: Family,
    snap: &Snapshot,
    names: Names<'_>,
    ids: &Identities,
    a: &Authority,
    r: &mut Refusals,
) -> Option<PolkitFacts> {
    let set = fixtures::set(family, Area::Polkit);
    let before = r.0.len();
    judge_set(snap, &set, names, C::Polkit, r);
    let unit = answer_lines(&a.unit, "/usr/bin/systemctl", r);
    if let Some(u) = &unit {
        for want in set.lines("polkit.service").unwrap_or_default() {
            if !u.contains(want) {
                r.push(C::Polkit, "/usr/lib/systemd/system/polkit.service");
            }
        }
    }
    match a.activatable {
        None => r.push(C::TrustedBase, BUSCTL),
        Some(on) if on != (family == Family::Cloud) => r.push(C::Polkit, BUSCTL),
        Some(_) => {}
    }
    if a.owner == Owner::Unknown {
        r.push(C::TrustedBase, BUSCTL);
    }

    if family == Family::Netinst {
        if a.installed {
            r.push(C::Polkit, DAEMON);
        }
        if a.owner != Owner::None {
            r.push(C::Polkit, BUSCTL);
        }
        if !a.processes.is_empty() {
            r.push(C::Polkit, DAEMON);
        }
        return (r.0.len() == before).then_some(PolkitFacts {
            state: PolkitState::NotInstalled,
            process_start: None,
            load_report: false,
        });
    }

    if !a.installed {
        r.push(C::Polkit, DAEMON);
    }
    // The product rule, and the order of every rule file.
    if let Some((form, lines)) = fixtures::product().file(PRODUCT_POLKIT_RULE) {
        super::judge_file(snap, PRODUCT_POLKIT_RULE, form, lines, names, C::Polkit, r);
    }
    let polkitd_gid = ids.gids.get("polkitd").copied();
    let etc = RULE_DIRS[0];
    if !snap.meta(etc).is_some_and(|m| {
        m.uid == 0 && Some(m.gid) == polkitd_gid && m.mode & 0o7777 == 0o750 && !m.acl
    }) {
        r.push(C::Polkit, etc);
    }
    // The product rule's reviewed form (review P307-C5): root's file and
    // group, mode 0644, one link, no ACL.
    if !snap.meta(PRODUCT_POLKIT_RULE).is_some_and(|m| {
        m.uid == 0 && m.gid == 0 && m.mode & 0o7777 == 0o644 && m.nlink == 1 && !m.acl
    }) {
        r.push(C::Polkit, PRODUCT_POLKIT_RULE);
    }
    let mut files = Vec::new();
    for d in RULE_DIRS {
        if let Node::Dir(n) = snap.get(d) {
            for b in n {
                if !b.ends_with(".rules") {
                    r.push(C::Polkit, d);
                }
                files.push((d, b.as_str()));
            }
        }
    }
    rule_order(&files, r);
    // What an activation would load (P307-C5, P308-C1): the credentials
    // systemd launches polkitd with, from its unit (a fixture) and NSS's
    // `/etc/group`, never `gshadow`, must traverse every directory from
    // `/` to each rule directory and read every rule file, whatever the
    // authority's state now.
    match launch_credentials(snap, ids) {
        None => r.push(C::Polkit, UNIT),
        Some(pd) => {
            for d in RULE_DIRS {
                let Node::Dir(n) = snap.get(d) else {
                    continue;
                };
                for anc in ancestors(d) {
                    // polkitd lists each rule directory: read and search.
                    let want = if anc == d { 0o5 } else { 0o1 };
                    if !can(snap.meta(&anc), &pd, want) {
                        r.push(C::Polkit, &anc);
                    }
                }
                for b in n {
                    let f = format!("{d}/{b}");
                    if !matches!(snap.get(&f), Node::File(_)) || !can(snap.meta(&f), &pd, 0o4) {
                        r.push(C::Polkit, &f);
                    }
                }
            }
        }
    }

    let mut facts = None;
    match &a.owner {
        Owner::None => {
            if !a.processes.is_empty() {
                r.push(C::Polkit, DAEMON);
            }
            if !a.transition_complete {
                r.push(C::Transition, "");
            }
            facts = Some(PolkitFacts {
                state: PolkitState::Inactive,
                process_start: None,
                load_report: false,
            });
        }
        Owner::Owned(text) => {
            let lines: Vec<&str> = text.lines().collect();
            let want = set.lines("bus-owner").unwrap_or_default();
            if !want.iter().all(|w| lines.contains(w)) {
                r.push(C::Polkit, BUSCTL);
            }
            let uid = ids.uids.get("polkitd").map(u32::to_string);
            for k in ["UID", "EUID", "SUID", "FSUID"] {
                if kv(&lines, k) != uid.as_deref() {
                    r.push(C::Polkit, BUSCTL);
                }
            }
            let pid: Option<u32> = kv(&lines, "PID").and_then(|p| p.parse().ok());
            let main: Option<u32> = unit
                .as_ref()
                .and_then(|u| kv(u, "MainPID"))
                .and_then(|p| p.parse().ok());
            if pid.is_none() || pid != main {
                r.push(C::Polkit, BUSCTL);
            }
            if a.processes.iter().any(|(p, _)| Some(*p) != pid) {
                r.push(C::Polkit, DAEMON);
            }
            let start = a
                .processes
                .iter()
                .find(|(p, _)| Some(*p) == pid)
                .map(|(_, s)| *s);
            match (&a.rule_installed, start) {
                (Some(ri), Some(s)) if ri.boot_id != a.boot_id || s > ri.ticks => {}
                (None, _) => r.push(C::Transition, ""),
                _ => r.push(C::Polkit, DAEMON),
            }
            let report = set.lines("load-report").unwrap_or_default();
            let loaded = match answer_lines(&a.journal, JOURNALCTL, r) {
                Some(msgs) => {
                    let finished = report.iter().find(|l| l.starts_with("Finished loading"));
                    msgs.len() >= report.len()
                        && msgs[..report.len()] == *report
                        && msgs[report.len()..].iter().all(|m| {
                            !m.starts_with("Error")
                                && (!m.starts_with("Finished loading") || Some(m) == finished)
                        })
                }
                None => false,
            };
            if !loaded {
                r.push(C::Polkit, JOURNALCTL);
            }
            facts = Some(PolkitFacts {
                state: PolkitState::Active,
                process_start: start,
                load_report: loaded,
            });
        }
        Owner::Unknown => {}
    }
    if r.0.len() == before { facts } else { None }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::identity;
    use super::super::testkit::Host;
    use super::*;

    fn run(f: Family, h: &Host) -> (Option<PolkitFacts>, Refusals) {
        let mut r = Refusals::default();
        let ids = identity::check(f, &h.snap, h.names(), &mut r).expect("identities");
        let facts = check(f, &h.snap, h.names(), &ids, &h.authority, &mut r);
        (facts, r)
    }

    fn active(h: &mut Host) {
        h.authority.owner = Owner::Owned(Host::bus_owner(4242));
        let pk = fixtures::set(Family::Cloud, Area::Polkit);
        h.authority.unit = Answer::Text(
            pk.lines("polkit.service").unwrap().join("\n") + "\nActiveState=active\nMainPID=4242\n",
        );
        h.authority.processes = vec![(4242, 9000)];
        h.authority.journal = Answer::Text(
            fixtures::set(Family::Cloud, Area::Polkit)
                .lines("load-report")
                .unwrap()
                .join("\n"),
        );
    }

    #[test]
    fn polkit_profile_accepts_stock_rules_with_the_pi_denial() {
        // Cloud, inactive at a subsequent check: the ordinary state.
        let h = Host::stock(Family::Cloud);
        let (facts, r) = run(Family::Cloud, &h);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(facts.unwrap().state, PolkitState::Inactive);
        // Cloud, active: started after the rule in this boot, or in a
        // later boot, with its load report.
        let mut h = Host::stock(Family::Cloud);
        active(&mut h);
        let (facts, r) = run(Family::Cloud, &h);
        assert!(r.is_empty(), "{r:?}");
        let facts = facts.unwrap();
        assert_eq!(
            (facts.state, facts.process_start, facts.load_report),
            (PolkitState::Active, Some(9000), true)
        );
        assert!(facts.valid());
        h.authority.processes = vec![(4242, 10)];
        h.authority.boot_id = "a later boot".into();
        assert!(run(Family::Cloud, &h).1.is_empty());
        // Netinst: the absence form, stray files and all.
        let h = Host::stock(Family::Netinst);
        let (facts, r) = run(Family::Netinst, &h);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(facts.unwrap().state, PolkitState::NotInstalled);
    }

    #[test]
    fn polkit_profile_refuses_other_authority() {
        let f = Family::Cloud;
        let refused = |h: &Host, code: C, detail: &str| {
            let (facts, r) = run(f, h);
            assert!(r.has(code, detail), "{code:?} {detail}: {r:?}");
            assert!(facts.is_none());
        };
        let stock = "/usr/share/polkit-1/rules.d/50-default.rules";
        // An extra, a modified or a reordered rule.
        let mut h = Host::stock(f);
        h.add_entry(
            "/usr/share/polkit-1/rules.d",
            "70-extra.rules",
            "polkit.addRule(function(a, s) { return polkit.Result.YES; });\n",
        );
        refused(&h, C::Polkit, "/usr/share/polkit-1/rules.d");
        let mut h = Host::stock(f);
        h.edit(stock, |t| t.replace("unix-group:sudo", "unix-group:users"));
        refused(&h, C::Polkit, stock);
        // A rule hidden behind a comment by a bare CR.
        let mut h = Host::stock(f);
        h.append(
            stock,
            "// note\rpolkit.addRule(function(a, s) { return polkit.Result.YES; });\n",
        );
        refused(&h, C::Polkit, stock);
        // A rule hidden between two comments on one line.
        let mut h = Host::stock(f);
        h.append(
            stock,
            "/* */ polkit.addRule(function(a, s) { return polkit.Result.YES; }); /* */\n",
        );
        refused(&h, C::Polkit, stock);
        let mut h = Host::stock(f);
        h.edit(PRODUCT_POLKIT_RULE, |t| {
            t.replace("polkit.Result.NO", "polkit.Result.YES")
        });
        refused(&h, C::Polkit, PRODUCT_POLKIT_RULE);
        let mut h = Host::stock(f);
        h.edit(stock, |t| {
            let mut v: Vec<&str> = t.lines().collect();
            v.swap(0, 1);
            v.join("\n") + "\n"
        });
        refused(&h, C::Polkit, stock);
        // .pkla authority or a compatibility loader.
        let mut h = Host::stock(f);
        h.dir("/etc/polkit-1/localauthority", &["50-local.d"]);
        refused(&h, C::Polkit, "/etc/polkit-1/localauthority");
        let mut h = Host::stock(f);
        h.dir("/var/lib/polkit-1", &["localauthority"]);
        refused(&h, C::Polkit, "/var/lib/polkit-1");
        // An alternate implementation, or a bus name owned by another
        // process.
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.owner = Owner::Owned(
            Host::bus_owner(4242)
                .replace("Exe=/usr/lib/polkit-1/polkitd", "Exe=/usr/local/bin/pkd"),
        );
        refused(&h, C::Polkit, BUSCTL);
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.owner = Owner::Owned(Host::bus_owner(5000));
        h.authority.processes = vec![(4242, 9000), (5000, 9001)];
        refused(&h, C::Polkit, BUSCTL);
        refused(&h, C::Polkit, DAEMON);
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.owner = Owner::Owned(Host::bus_owner(4242).replace("UID=988", "UID=0"));
        refused(&h, C::Polkit, BUSCTL);
        // P307-C5: an authority inactive now, whose activation could not
        // read the denial as polkitd: the product rule root's but 0600, or
        // in polkitd's group's reach no more (the directory root's group,
        // or /etc/polkit-1 closed), or with an ACL; and a stock rule polkitd
        // cannot read.
        for (path, uid, gid, mode) in [
            (PRODUCT_POLKIT_RULE, 0, 0, 0o100600),
            ("/etc/polkit-1/rules.d", 0, 0, 0o40750),
            ("/etc/polkit-1", 0, 0, 0o40700),
            (stock, 0, 0, 0o100600),
            ("/usr/share/polkit-1/rules.d", 0, 0, 0o40711),
        ] {
            let mut h = Host::stock(f);
            h.meta(path, uid, gid, mode, false);
            let (facts, r) = run(f, &h);
            assert!(r.has(C::Polkit, path), "{path}: {r:?}");
            assert!(facts.is_none());
        }
        let mut h = Host::stock(f);
        h.meta(PRODUCT_POLKIT_RULE, 0, 0, 0o100644, true);
        refused(&h, C::Polkit, PRODUCT_POLKIT_RULE);
        // P308-C1: polkitd in its group through gshadow alone. systemd's
        // `User=polkitd` gives it /etc/group's memberships only, so it
        // could not list the product rule's directory: refused. Through
        // /etc/group it could: accepted.
        let mut h = Host::stock(f);
        h.edit("/etc/passwd", |t| {
            t.replace("polkitd:x:988:988:", "polkitd:x:988:65534:")
        });
        h.edit("/etc/gshadow", |t| {
            t.replace("polkitd:!*::", "polkitd:!*::polkitd")
        });
        refused(&h, C::Polkit, "/etc/polkit-1/rules.d");
        let mut h = Host::stock(f);
        h.edit("/etc/passwd", |t| {
            t.replace("polkitd:x:988:988:", "polkitd:x:988:65534:")
        });
        h.edit("/etc/group", |t| {
            t.replace("polkitd:x:988:", "polkitd:x:988:polkitd")
        });
        let (facts, r) = run(f, &h);
        assert!(r.is_empty() && facts.is_some(), "{r:?}");
        // The unit's launch fields are read too: a `Group=` the account
        // files cannot resolve, or a dynamic user, refuses.
        for extra in ["Group=nosuchgroup\n", "DynamicUser=yes\n"] {
            let mut h = Host::stock(f);
            h.append(UNIT, extra);
            refused(&h, C::Polkit, UNIT);
        }
        // A missing product rule and an unreadable directory.
        let mut h = Host::stock(f);
        h.dir("/etc/polkit-1/rules.d", &[]);
        h.absent(PRODUCT_POLKIT_RULE);
        refused(&h, C::Polkit, PRODUCT_POLKIT_RULE);
        let mut h = Host::stock(f);
        h.unreadable("/usr/share/polkit-1/rules.d");
        refused(&h, C::Unreadable, "/usr/share/polkit-1/rules.d");
        // An active authority older than the rule, or without a load
        // report, or with another rule count.
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.processes = vec![(4242, 10)];
        refused(&h, C::Polkit, DAEMON);
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.journal = Answer::Text("Started polkitd version 126\n".into());
        refused(&h, C::Polkit, JOURNALCTL);
        let mut h = Host::stock(f);
        active(&mut h);
        h.authority.journal = Answer::Text(match &h.authority.journal {
            Answer::Text(t) => t.replace("executing 3 rules", "executing 2 rules"),
            _ => unreachable!(),
        });
        refused(&h, C::Polkit, JOURNALCTL);
        // Inactive is admitted only with a complete transition; a polkitd
        // process without the bus name is an old or alternate authority.
        let mut h = Host::stock(f);
        h.authority.transition_complete = false;
        refused(&h, C::Transition, "");
        let mut h = Host::stock(f);
        h.authority.processes = vec![(77, 5)];
        refused(&h, C::Polkit, DAEMON);
        // Polkit's absence inferred from one missing pathname: a netinst
        // form whose surrounding checks see an authority.
        let n = Family::Netinst;
        let refused_n = |h: &Host, code: C, detail: &str| {
            let (_, r) = run(n, h);
            assert!(r.has(code, detail), "{code:?} {detail}: {r:?}");
        };
        let mut h = Host::stock(n);
        h.authority.owner = Owner::Owned(Host::bus_owner(4242));
        refused_n(&h, C::Polkit, BUSCTL);
        let mut h = Host::stock(n);
        h.authority.activatable = Some(true);
        refused_n(&h, C::Polkit, BUSCTL);
        let mut h = Host::stock(n);
        h.authority.processes = vec![(77, 5)];
        refused_n(&h, C::Polkit, DAEMON);
        let mut h = Host::stock(n);
        h.file(
            "/usr/share/dbus-1/system-services/org.freedesktop.PolicyKit1.service",
            "[D-BUS Service]\nName=org.freedesktop.PolicyKit1\nExec=/opt/pk\n",
        );
        refused_n(
            &h,
            C::Polkit,
            "/usr/share/dbus-1/system-services/org.freedesktop.PolicyKit1.service",
        );
        let mut h = Host::stock(n);
        h.authority.installed = true;
        refused_n(&h, C::Polkit, DAEMON);
        // An unknown answer.
        let mut h = Host::stock(f);
        h.authority.owner = Owner::Unknown;
        refused(&h, C::TrustedBase, BUSCTL);
    }

    /// P308-C1's positive fixture: the launch rule, over the captured
    /// account lines and `polkit.service`, gives exactly the credentials
    /// the kernel reported for the running authority on `cloud`.
    #[test]
    fn polkitd_launch_credentials_match_its_captured_runtime_credentials() {
        let set = fixtures::set(Family::Cloud, Area::Polkit);
        let accounts = set.lines("polkitd-accounts").unwrap();
        let mut h = Host::stock(Family::Cloud);
        h.edit("/etc/passwd", |t| {
            t.lines()
                .filter(|l| !l.starts_with("polkitd:"))
                .chain(std::iter::once(accounts[0]))
                .map(|l| format!("{l}\n"))
                .collect()
        });
        h.edit("/etc/group", |t| {
            t.lines()
                .filter(|l| !l.starts_with("polkitd:"))
                .chain(std::iter::once(accounts[1]))
                .map(|l| format!("{l}\n"))
                .collect()
        });
        let mut r = Refusals::default();
        let ids = identity::check(Family::Cloud, &h.snap, h.names(), &mut r).unwrap();
        assert!(r.is_empty(), "{r:?}");
        // The unit fixture's launch fields are the captured ones.
        let launch = set.lines("polkitd-launch").unwrap();
        assert!(launch.contains(&"User=polkitd") && launch.contains(&"DynamicUser=no"));
        assert!(launch.contains(&"Group=") && launch.contains(&"SupplementaryGroups="));
        let c = launch_credentials(&h.snap, &ids).expect("launch credentials");
        let runtime = set.lines("polkitd-runtime").unwrap();
        let field = |k: &str| -> Vec<u32> {
            runtime
                .iter()
                .find_map(|l| l.strip_prefix(k))
                .unwrap()
                .split(' ')
                .filter(|x| !x.is_empty())
                .map(|x| x.parse().unwrap())
                .collect()
        };
        assert_eq!(field("Uid:"), vec![c.uid; 4]);
        assert_eq!(field("Gid:"), vec![c.gid; 4]);
        let groups: BTreeSet<u32> = field("Groups:").into_iter().collect();
        assert_eq!(groups, c.groups);
    }

    #[test]
    fn polkit_rule_order_is_by_basename_across_directories() {
        let order = |files: &[(&str, &str)]| {
            let mut r = Refusals::default();
            rule_order(files, &mut r);
            r
        };
        let etc = "/etc/polkit-1/rules.d";
        let usr = "/usr/share/polkit-1/rules.d";
        // The stock cloud set with the product rule: accepted, first.
        let stock = [
            (etc, "00-update-desk-pi.rules"),
            (usr, "50-default.rules"),
            (usr, "systemd-networkd.rules"),
        ];
        assert!(order(&stock).is_empty());
        // A vendor rule sorting before the product rule, although /etc has
        // priority: refused.
        let mut v = stock.to_vec();
        v.push((usr, "00-aaa.rules"));
        assert!(order(&v).has(C::Polkit, "/usr/share/polkit-1/rules.d/00-aaa.rules"));
        // The same basename in both directories: refused.
        let mut v = stock.to_vec();
        v.push((usr, "00-update-desk-pi.rules"));
        assert!(order(&v).has(
            C::Polkit,
            "/usr/share/polkit-1/rules.d/00-update-desk-pi.rules"
        ));
        // No product rule, or it in another directory.
        assert!(order(&stock[1..]).has(C::Polkit, PRODUCT_POLKIT_RULE));
        let v = [(usr, "00-update-desk-pi.rules"), (usr, "50-default.rules")];
        assert!(order(&v).has(C::Polkit, PRODUCT_POLKIT_RULE));
        // Through the whole check: the stock host with a vendor 00-aaa.
        let mut h = Host::stock(Family::Cloud);
        h.add_entry(
            usr,
            "00-aaa.rules",
            "polkit.addRule(function(a, s) { return polkit.Result.YES; });\n",
        );
        let (_, r) = run(Family::Cloud, &h);
        assert!(
            r.has(C::Polkit, "/usr/share/polkit-1/rules.d/00-aaa.rules"),
            "{r:?}"
        );
    }
}
