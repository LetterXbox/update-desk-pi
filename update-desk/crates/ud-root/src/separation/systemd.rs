//! systemd and the user-manager template (PLAN Task 28b Part 2, Batch 2.4;
//! C4, P290 §2, P291-Q5; reviewed at P307).
//!
//! The stock generic `user@.service` stays unmasked; every spelling that
//! resolves to the control UID is persistently masked. With aliases
//! refused (2.1), the spellings are the numeric UID and the account name,
//! and the account name in systemd's escaped form
//! (`user@update\x2ddesk.service`), which the supplementary capture shows
//! loads from the template (**designer's call**: masked like the others,
//! since this check cannot show it never resolves to the control account);
//! an alias the identities do report is a spelling too, so an alias added
//! after a passed result also leaves an unmasked spelling and refuses.
//!
//! What is judged (**designer's calls** where PLAN leaves the how open):
//! - the manager's unit search path is the captured twelve entries, in
//!   order (from systemd itself);
//! - the template and its stock drop-ins are the captured ones, and the
//!   drop-in and generator directories are the captured listings and
//!   absences;
//! - each protected spelling `S`: `/etc/systemd/system/S` is root's link
//!   to exactly `/dev/null`; systemd's own answer for `S` is the captured
//!   masked form after the reload (`LoadState=masked`, the mask as its
//!   fragment, no drop-in, inactive, no main process, control group or job,
//!   `NeedDaemonReload=no`); no other entry in any search-path directory is
//!   named `S` or `S.<suffix>`; no pending job names `S`;
//! - outside `/usr/lib/systemd/system`, no entry is the template or its
//!   drop-in directory; every other link is followed, hop by hop, to a
//!   file in the search path or to `/dev/null` (review P307-C2: a linked
//!   unit outside the search path, or a link whose target was not read,
//!   refuses), and no hop names the template or a protected spelling;
//! - every unit file is read with systemd's own assignment rules
//!   (P307-C1): continuation lines joined, whitespace around `=` and the
//!   value dropped as systemd drops it (spaces and TABs), sections, comment
//!   lines; anything it cannot classify (a line without `=`, a comment or
//!   blank inside a continuation, an escaped trailing backslash, another
//!   whitespace character) refuses the file. Then a value naming a
//!   protected spelling or `user@%…` refuses, and so does a `User=` naming
//!   a control spelling, holding anything but an account name or a plain
//!   number, or holding a specifier outside the two reviewed stock ones:
//!   the template's `User=%i`, and `capsule@.service`'s `User=c-%i`, which
//!   is accepted only while no protected name starts with `c-` (P307-C6:
//!   the specifier's own string, `c-` and the instance, can only name an
//!   account whose name starts `c-`; the template's other lines, such as
//!   whether it allocates a dynamic user, are not captured and not relied
//!   on);
//! - **the checking connection's own scope** (P307's ruling on P290 §2):
//!   root binds its own process to a control-UID session scope (its own
//!   control group), logind's record of that session (the captured user,
//!   name, service, type, class, remote and state, and a leader that is a
//!   root `sshd-session` among the wrapper's own ancestors), and systemd's
//!   properties of the scope (the captured ones, lists as sets of words);
//!   the scope's file must be the captured logind form, with no drop-in and
//!   no other unit of its name. Then, and only in that file, its `Wants=`
//!   and `After=` on the numeric control-manager instance are not refused.
//!   Every other reference (another control session's scope included)
//!   refuses, and so does a binding that fails. The exemption is complete
//!   only with the process census (2.9, Part B), which must show no
//!   control manager and no retained descendant.
//!
//! The walk goes by the directories' own listings: every listed name must
//! have been read, so an entry the readers missed is unreadable, never
//! skipped. Generated and transient units are scanned, not matched against
//! a list: their names depend on the host (its mounts, consoles and
//! sessions). Retained control processes are the process census's (2.9).

use ud_root_proto::fixtures::{self, Area, Form, Vars};
use ud_root_proto::profile::Family;
use ud_root_proto::reply::CheckRefusalCode as C;

use super::identity::Identities;
use super::{Answer, Names, Node, Refusals, Snapshot, answer_lines, judge_set};

pub const SYSTEMCTL: &str = "/usr/bin/systemctl";
pub const LOGINCTL: &str = "/usr/bin/loginctl";
/// The persistent directory that holds the masks.
pub const MASK_DIR: &str = "/etc/systemd/system";
/// The vendor directory that holds the stock template.
pub const VENDOR_DIR: &str = "/usr/lib/systemd/system";
pub const TEMPLATE: &str = "/usr/lib/systemd/system/user@.service";
/// The stock capsule manager template (systemd 257).
pub const CAPSULE: &str = "/usr/lib/systemd/system/capsule@.service";
pub const TRANSIENT_DIR: &str = "/run/systemd/transient";
/// The SSH session process that leads a login's logind session.
pub const SSHD_SESSION: &str = "/usr/lib/openssh/sshd-session";
/// The deepest entry walked below a search-path directory (`x.d/y.conf`
/// and `x.wants/y` are two levels).
const MAX_DEPTH: usize = 4;
/// The most links followed from one entry.
const MAX_HOPS: usize = 8;

/// systemd's own answers.
#[derive(Debug, Clone)]
pub struct Graph {
    /// The manager's unit search path, one directory per line.
    pub unit_path: Answer,
    /// `systemctl show` of each protected spelling.
    pub shows: Vec<(String, Answer)>,
    /// `systemctl list-jobs`.
    pub jobs: Answer,
    /// The checking connection itself.
    pub probe: Probe,
}

/// What root found of its own process and session (P290 §2's binding).
#[derive(Debug, Clone)]
pub struct Probe {
    /// The wrapper's own control group: the unified line of
    /// `/proc/self/cgroup`.
    pub cgroup: Option<String>,
    /// The wrapper's ancestors, nearest first: PID, executable and real UID
    /// from `/proc`.
    pub ancestors: Vec<(u32, String, u32)>,
    /// `loginctl show-session` of the session that control group names.
    pub session: Answer,
    /// `systemctl show` of that session's scope.
    pub scope: Answer,
}

/// systemd's unit-name escaping of an instance string (`systemd-escape`):
/// every byte outside `[A-Za-z0-9:_.]`, and a leading `.`, as `\xNN`.
pub fn escaped(s: &str) -> String {
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || b == b':' || b == b'_' || (b == b'.' && i > 0) {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// The unit names that may resolve to the control account's manager: its
/// numeric UID, its name and its name escaped, and every alias root
/// resolved.
pub fn protected_spellings(ids: &Identities) -> Vec<String> {
    let c = &ids.control;
    let mut v: Vec<String> = Vec::new();
    for s in std::iter::once(c.uid.to_string())
        .chain(std::iter::once(c.name.clone()))
        .chain(c.aliases.iter().cloned())
    {
        for t in [s.clone(), escaped(&s)] {
            let u = format!("user@{t}.service");
            if !v.contains(&u) {
                v.push(u);
            }
        }
    }
    v
}

fn mask_path(s: &str) -> String {
    format!("{MASK_DIR}/{s}")
}

/// One assignment of a unit file, as systemd reads it.
pub(crate) struct Assign {
    pub(crate) key: String,
    pub(crate) value: String,
}

/// The assignments of a unit file under systemd's syntax, or `None` for
/// anything the scan cannot classify exactly as systemd would.
pub(crate) fn assignments(text: &str) -> Option<Vec<Assign>> {
    const WS: [char; 2] = [' ', '\t'];
    if !fixtures::plain(text)
        || text
            .chars()
            .any(|c| (c.is_whitespace() && !matches!(c, ' ' | '\t' | '\n')) || c == '\u{feff}')
    {
        return None;
    }
    let mut out = Vec::new();
    let mut cont: Option<String> = None;
    for raw in text.split('\n') {
        // A backslash continues a line only as the raw line's last byte; a
        // backslash followed by blanks is refused, not guessed.
        if !raw.ends_with('\\') && raw.trim_end_matches(WS).ends_with('\\') {
            return None;
        }
        let t = raw.trim_matches(WS);
        let comment = t.starts_with('#') || t.starts_with(';');
        let line = match cont.take() {
            None if t.is_empty() || comment => continue,
            None => t.to_owned(),
            // A blank or comment line inside a continuation: refused.
            Some(_) if t.is_empty() || comment => return None,
            Some(c) => c + t,
        };
        if let Some(head) = line.strip_suffix('\\') {
            if head.ends_with('\\') {
                return None;
            }
            cont = Some(format!("{head} "));
            continue;
        }
        if line.starts_with('[') {
            if !(line.ends_with(']')
                && line[1..line.len() - 1]
                    .bytes()
                    .all(|b| b != b'[' && b != b']'))
            {
                return None;
            }
            continue;
        }
        let (k, v) = line.split_once('=')?;
        let key = k.trim_matches(WS);
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        out.push(Assign {
            key: key.to_owned(),
            value: v.trim_matches(WS).to_owned(),
        });
    }
    if cont.is_some() {
        return None;
    }
    Some(out)
}

/// What the scan needs to know of the host's names.
struct Protected<'a> {
    spell: &'a [String],
    /// The control account's `User=` spellings: its name, UID and aliases.
    users: Vec<String>,
    /// Whether every protected name stays off `capsule@`'s `c-` prefix.
    capsule_ok: bool,
    /// The bound scope of the checking connection, and the only two lines
    /// it may hold on the numeric control-manager instance.
    exempt: Option<(String, [String; 2])>,
}

/// The textual scan of one unit file: it only adds refusals.
fn scan(path: &str, text: &str, p: &Protected<'_>, r: &mut Refusals) {
    let Some(assigns) = assignments(text) else {
        r.push(C::Systemd, path);
        return;
    };
    for a in &assigns {
        let line = format!("{}={}", a.key, a.value);
        let exempt = p
            .exempt
            .as_ref()
            .is_some_and(|(sp, lines)| sp == path && lines.contains(&line));
        if !exempt && (p.spell.iter().any(|s| line.contains(s.as_str())) || line.contains("user@%"))
        {
            r.push(C::Systemd, path);
        }
        if a.key == "User" {
            let v = a.value.as_str();
            let plain_name = ud_root_proto::bundle::account_ok(v)
                || (!v.is_empty()
                    && v.bytes().all(|b| b.is_ascii_digit())
                    && (v == "0" || !v.starts_with('0')));
            let reviewed =
                (path == TEMPLATE && v == "%i") || (path == CAPSULE && v == "c-%i" && p.capsule_ok);
            if !(plain_name || reviewed) || p.users.iter().any(|u| u == v) {
                r.push(C::Systemd, path);
            }
        }
    }
}

/// Resolves a link target `t` of the entry at `from` (relative to its
/// directory), `..` and `.` folded, `/lib/` read as `/usr/lib/` (the
/// captured usrmerge link).
fn resolve(from: &str, t: &str) -> String {
    let base = if t.starts_with('/') {
        String::new()
    } else {
        from.rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default()
    };
    let mut parts: Vec<&str> = Vec::new();
    let joined = format!("{base}/{t}");
    for c in joined.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let p = format!("/{}", parts.join("/"));
    match p.strip_prefix("/lib/") {
        Some(rest) => format!("/usr/lib/{rest}"),
        None => p,
    }
}

/// Whether `systemctl show`'s answer `lines` holds every fixture property
/// `want`, placeholders replaced: each value decoded as systemd prints a
/// list ([`ud_root_proto::grammar::show_list`]: a name with an escape is
/// printed quoted, its backslashes doubled) and compared as a set of
/// elements (their order differs by family).
fn props_match(lines: &[&str], want: &[&str], v: &Vars<'_>) -> bool {
    use ud_root_proto::grammar::show_list;
    want.iter().all(|w| {
        let w = fixtures::templated(w, v);
        let Some((k, val)) = w.split_once('=') else {
            return false;
        };
        let got = lines
            .iter()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
        match (got.and_then(show_list), show_list(val)) {
            (Some(mut g), Some(mut x)) => {
                g.sort_unstable();
                x.sort_unstable();
                g == x
            }
            _ => false,
        }
    })
}

/// Binds the checking connection to its control-UID session scope (P307's
/// P290 §2 conditions). The scope's path and its two permitted lines, or a
/// refusal and `None`.
fn bind_probe(
    set: &fixtures::Set,
    snap: &Snapshot,
    ids: &Identities,
    probe: &Probe,
    r: &mut Refusals,
) -> Option<(String, [String; 2])> {
    let uid = ids.control.uid.to_string();
    let Some(cg) = probe.cgroup.as_deref() else {
        r.push(C::Systemd, "/proc/self/cgroup");
        return None;
    };
    let id = cg
        .strip_prefix(&format!("/user.slice/user-{uid}.slice/session-"))
        .and_then(|s| s.strip_suffix(".scope"))
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    let Some(id) = id else {
        r.push(C::Systemd, "/proc/self/cgroup");
        return None;
    };
    let scope_path = format!("{TRANSIENT_DIR}/session-{id}.scope");
    let v = Vars {
        control: &ids.control.name,
        control_uid: &uid,
        control_home: &ids.control.home,
        session: id,
        ..Vars::default()
    };
    let mut ok = true;
    // logind's record, and its leader among the wrapper's ancestors.
    match answer_lines(&probe.session, LOGINCTL, r) {
        Some(lines) => {
            for w in set.lines("session-logind").unwrap_or_default() {
                if !lines.contains(&fixtures::templated(w, &v).as_str()) {
                    ok = false;
                }
            }
            let leader: Option<u32> = lines
                .iter()
                .find_map(|l| l.strip_prefix("Leader="))
                .and_then(|p| p.parse().ok());
            let bound = leader.is_some_and(|l| {
                probe
                    .ancestors
                    .iter()
                    .any(|(pid, exe, ruid)| *pid == l && exe == SSHD_SESSION && *ruid == 0)
            });
            ok &= bound;
        }
        None => ok = false,
    }
    // systemd's properties of the scope: each list a set of words.
    match answer_lines(&probe.scope, SYSTEMCTL, r) {
        Some(lines) => {
            ok &= props_match(
                &lines,
                set.lines("session-scope-show").unwrap_or_default(),
                &v,
            );
        }
        None => ok = false,
    }
    // The scope's file: the captured logind form exactly.
    let text_ok = match snap.get(&scope_path) {
        Node::File(t) => fixtures::same_directives(
            Form::Unit,
            t,
            set.lines("session-scope-text").unwrap_or_default(),
            &v,
        ),
        _ => false,
    };
    if !(ok && text_ok) {
        r.push(C::Systemd, &scope_path);
        return None;
    }
    Some((
        scope_path,
        [
            format!("Wants=user@{uid}.service"),
            format!("After=user@{uid}.service"),
        ],
    ))
}

/// The check of 2.4 for `family`.
pub fn check(
    family: Family,
    snap: &Snapshot,
    names: Names<'_>,
    ids: &Identities,
    graph: &Graph,
    r: &mut Refusals,
) {
    let set = fixtures::set(family, Area::Systemd);
    judge_set(snap, &set, names, C::Systemd, r);
    let dirs = set.lines("unit-path").unwrap_or_default();
    if let Some(got) = answer_lines(&graph.unit_path, SYSTEMCTL, r)
        && got != dirs
    {
        r.push(C::Systemd, SYSTEMCTL);
    }
    let spell = protected_spellings(ids);
    let users: Vec<String> = std::iter::once(ids.control.uid.to_string())
        .chain(std::iter::once(ids.control.name.clone()))
        .chain(ids.control.aliases.iter().cloned())
        .collect();
    let capsule_ok = users
        .iter()
        .chain(std::iter::once(&ids.pi.name))
        .chain(ids.pi.aliases.iter())
        .all(|n| !n.starts_with("c-"));
    let exempt = bind_probe(&set, snap, ids, &graph.probe, r);
    let session_unit = exempt
        .as_ref()
        .and_then(|(p, _)| p.rsplit('/').next())
        .map(str::to_owned);
    let prot = Protected {
        spell: &spell,
        users,
        capsule_ok,
        exempt,
    };

    // The masks, and systemd's own answer for each after the reload.
    let masked = set.lines("masked-show").unwrap_or_default();
    for s in &spell {
        let p = mask_path(s);
        let root = snap.meta(&p).is_some_and(|m| m.uid == 0);
        match snap.get(&p) {
            Node::Link(t) if t == "/dev/null" && root => {}
            Node::Unreadable => r.push(C::Unreadable, &p),
            _ => r.push(C::Systemd, &p),
        }
        match graph.shows.iter().find(|(n, _)| n == s) {
            Some((_, a)) => {
                if let Some(lines) = answer_lines(a, SYSTEMCTL, r) {
                    let v = Vars {
                        spelling: s,
                        ..Vars::default()
                    };
                    if !props_match(&lines, masked, &v) {
                        r.push(C::Systemd, &p);
                    }
                }
            }
            None => r.push(C::TrustedBase, SYSTEMCTL),
        }
    }
    if let Some(lines) = answer_lines(&graph.jobs, SYSTEMCTL, r) {
        for s in &spell {
            if lines.iter().any(|l| l.split_whitespace().any(|w| w == s)) {
                r.push(C::Systemd, &mask_path(s));
            }
        }
    }

    // Every entry of the search path.
    for d in dirs {
        match snap.get(d) {
            Node::Absent | Node::Dir(_) => {}
            Node::Unreadable => {
                r.push(C::Unreadable, d);
                continue;
            }
            _ => {
                r.push(C::Systemd, d);
                continue;
            }
        }
        let (entries, missing) = snap.walk(d, MAX_DEPTH);
        for p in &missing {
            r.push(C::Unreadable, p);
        }
        for (p, node) in &entries {
            let (p, node) = (p.as_str(), *node);
            let rel = &p[d.len() + 1..];
            let is_mask = *d == MASK_DIR
                && spell.iter().any(|s| rel == s)
                && matches!(node, Node::Link(t) if t == "/dev/null");
            for c in rel.split('/') {
                let protected = spell.iter().any(|s| {
                    c == s
                        || c.strip_prefix(s.as_str())
                            .is_some_and(|x| x.starts_with('.'))
                });
                if protected && !is_mask {
                    r.push(C::Systemd, p);
                }
                if *d != VENDOR_DIR && (c == "user@.service" || c == "user@.service.d") {
                    r.push(C::Systemd, p);
                }
                // The bound scope: no drop-in, and no other unit of its name.
                if let Some(u) = &session_unit
                    && (c == format!("{u}.d") || (c == u && *d != TRANSIENT_DIR))
                {
                    r.push(C::Systemd, p);
                }
            }
            match node {
                Node::Link(t) if !is_mask => match dependency_entry(p, t) {
                    Some(name) => follow_name(snap, dirs, p, &name, &spell, &prot, r),
                    None => follow(snap, dirs, p, &spell, &prot, r),
                },
                Node::File(text) => scan(p, text, &prot, r),
                _ => {}
            }
        }
    }
}

/// A link in a dependency directory (`<unit>.wants/`, `.requires/`,
/// `.upholds/`) adds a dependency **by its name**: systemd loads the unit
/// of that name from the search path, and the link's target only has to
/// name the same unit (or, for an instance, its template). The supplementary
/// capture's netplan generator writes such a link whose relative target
/// does not exist (`multi-user.target.wants/systemd-networkd.service ->
/// ../systemd-networkd.service`), while the unit is in the vendor
/// directory. The unit name it adds, if the link has that narrow form; any
/// other link is followed as a file (C2's rule, unchanged).
fn dependency_entry(p: &str, target: &str) -> Option<String> {
    let (dir, name) = p.rsplit_once('/')?;
    let parent = dir.rsplit('/').next()?;
    if !(parent.ends_with(".wants")
        || parent.ends_with(".requires")
        || parent.ends_with(".upholds"))
    {
        return None;
    }
    let base = target.rsplit('/').next()?;
    let template = name
        .split_once('@')
        .and_then(|(pre, rest)| Some(format!("{pre}@{}", &rest[rest.rfind('.')?..])));
    (base == name || template.as_deref() == Some(base)).then(|| name.to_owned())
}

/// Resolves the unit `name` as systemd loads it, the first search-path
/// directory holding it in order (an instance falling back to its
/// template), and follows that entry; a name no directory holds refuses.
fn follow_name(
    snap: &Snapshot,
    dirs: &[&str],
    p: &str,
    name: &str,
    spell: &[String],
    prot: &Protected<'_>,
    r: &mut Refusals,
) {
    let template = name
        .split_once('@')
        .and_then(|(pre, rest)| Some(format!("{pre}@{}", &rest[rest.rfind('.')?..])));
    for n in std::iter::once(name.to_owned()).chain(template) {
        if n == "user@.service" || spell.contains(&n) {
            r.push(C::Systemd, p);
            return;
        }
        for d in dirs {
            // Each directory's own listing says whether it holds the name.
            match snap.get(d) {
                Node::Absent => continue,
                Node::Dir(names) if !names.contains(&n) => continue,
                Node::Dir(_) => {}
                _ => {
                    r.push(C::Unreadable, d);
                    return;
                }
            }
            let at = format!("{d}/{n}");
            match snap.get(&at) {
                Node::File(text) => {
                    scan(&at, text, prot, r);
                    return;
                }
                Node::Link(_) => {
                    follow(snap, dirs, &at, spell, prot, r);
                    return;
                }
                _ => {
                    r.push(C::Unreadable, &at);
                    return;
                }
            }
        }
    }
    r.push(C::Systemd, p);
}

/// Follows the link at `p` to a file in the search path or `/dev/null`,
/// refusing a hop outside it, a missing target and a hop naming the
/// template or a protected spelling (review P307-C2).
fn follow(
    snap: &Snapshot,
    dirs: &[&str],
    p: &str,
    spell: &[String],
    prot: &Protected<'_>,
    r: &mut Refusals,
) {
    let mut at = p.to_owned();
    for _ in 0..MAX_HOPS {
        let Node::Link(t) = snap.get(&at) else {
            break;
        };
        let next = resolve(&at, t);
        if next == "/dev/null" {
            return;
        }
        let base = next.rsplit('/').next().unwrap_or_default();
        if base == "user@.service" || spell.iter().any(|s| base == s) {
            r.push(C::Systemd, p);
            return;
        }
        if !dirs.iter().any(|d| next.starts_with(&format!("{d}/"))) {
            r.push(C::Systemd, p);
            return;
        }
        match snap.get(&next) {
            Node::File(text) => {
                scan(&next, text, prot, r);
                return;
            }
            Node::Link(_) => at = next,
            Node::Absent | Node::Unreadable => {
                r.push(C::Unreadable, &next);
                return;
            }
            Node::Dir(_) => {
                r.push(C::Systemd, p);
                return;
            }
        }
    }
    r.push(C::Systemd, p);
}

#[cfg(test)]
mod tests {
    use super::super::identity;
    use super::super::testkit::{self, Host};
    use super::*;

    fn run(f: Family, h: &Host) -> Refusals {
        let mut r = Refusals::default();
        let ids = identity::check(f, &h.snap, h.names(), &mut r).expect("identities");
        check(f, &h.snap, h.names(), &ids, &h.graph, &mut r);
        r
    }

    /// The stock graph of both families passes, with the three control
    /// spellings masked. What it covers: the captured unit search path,
    /// the template and its stock drop-ins and listings, the generator
    /// listings, the captured generated links (their targets synthetic),
    /// the captured `ssh.service`, `sshd-keygen.service` and (cloud)
    /// `polkit.service` texts, **every stock `User=` assignment** the
    /// supplementary grep of the twelve directories found (each in a
    /// synthetic unit holding the captured line; `capsule@.service`'s
    /// `User=c-%i` among them, P307-C6), the checking connection's own
    /// captured session scope with its binding, another account's scope,
    /// the masks and systemd's captured answers. The grep found no other
    /// `user@` reference but the scopes' and the template's own.
    #[test]
    fn stock_systemd_graph_passes() {
        for f in Family::ALL {
            let h = Host::stock(f);
            let r = run(f, &h);
            assert!(r.is_empty(), "{}: {r:?}", f.as_str());
        }
    }

    #[test]
    fn control_manager_cannot_be_activated_by_any_spelling() {
        let numeric = "/etc/systemd/system/user@990.service";
        let named = "/etc/systemd/system/user@update-desk.service";
        for f in Family::ALL {
            let refused = |h: &Host, code: C, detail: &str| {
                let r = run(f, h);
                assert!(
                    r.has(code, detail),
                    "{} {code:?} {detail}: {r:?}",
                    f.as_str()
                );
            };
            // P264: a dependency on the named instance while only the
            // numeric one is masked.
            let mut h = Host::stock(f);
            h.absent(named);
            h.graph
                .shows
                .retain(|(s, _)| s != "user@update-desk.service");
            h.add_entry(
                "/etc/systemd/system",
                "backup.service",
                "[Unit]\nWants=user@update-desk.service\n[Service]\nExecStart=/bin/true\n",
            );
            refused(&h, C::Systemd, named);
            refused(&h, C::Systemd, "/etc/systemd/system/backup.service");
            refused(&h, C::TrustedBase, SYSTEMCTL);
            // An instance alias (another name linked to a control
            // instance), and an alias of the template (whose instances
            // would be the same manager).
            let mut h = Host::stock(f);
            h.link(
                "/etc/systemd/system/mgr.service",
                "/etc/systemd/system/user@990.service",
            );
            refused(&h, C::Systemd, "/etc/systemd/system/mgr.service");
            let mut h = Host::stock(f);
            h.link("/etc/systemd/system/mgr@.service", TEMPLATE);
            refused(&h, C::Systemd, "/etc/systemd/system/mgr@.service");
            // Template and instance drop-ins.
            let mut h = Host::stock(f);
            h.dir("/etc/systemd/system/user@.service.d", &["override.conf"]);
            h.file(
                "/etc/systemd/system/user@.service.d/override.conf",
                "[Service]\nUser=%i\n",
            );
            refused(&h, C::Systemd, "/etc/systemd/system/user@.service.d");
            let mut h = Host::stock(f);
            h.dir("/run/systemd/system/user@990.service.d", &["x.conf"]);
            h.file("/run/systemd/system/user@990.service.d/x.conf", "[Unit]\n");
            refused(&h, C::Systemd, "/run/systemd/system/user@990.service.d");
            // Generated and transient references, and a pending job.
            let mut h = Host::stock(f);
            h.link(
                "/run/systemd/generator/multi-user.target.wants/user@990.service",
                TEMPLATE,
            );
            refused(
                &h,
                C::Systemd,
                "/run/systemd/generator/multi-user.target.wants/user@990.service",
            );
            let mut h = Host::stock(f);
            h.file(
                "/run/systemd/transient/run-u7.service",
                "[Unit]\nRequires=user@update-desk.service\n",
            );
            refused(&h, C::Systemd, "/run/systemd/transient/run-u7.service");
            let mut h = Host::stock(f);
            h.graph.jobs = Answer::Text(
                "JOB UNIT TYPE STATE\n41 user@990.service start waiting\n\n1 jobs listed.\n".into(),
            );
            refused(&h, C::Systemd, numeric);
            // A mask only in /run, and a "mask" linking anywhere but
            // /dev/null; and systemd not saying masked.
            let mut h = Host::stock(f);
            h.absent(numeric);
            h.link("/run/systemd/system/user@990.service", "/dev/null");
            refused(&h, C::Systemd, numeric);
            refused(&h, C::Systemd, "/run/systemd/system/user@990.service");
            for target in [TEMPLATE, "/dev/zero", "../../../dev/null"] {
                let mut h = Host::stock(f);
                h.link(numeric, target);
                refused(&h, C::Systemd, numeric);
            }
            let mut h = Host::stock(f);
            h.graph.shows[0].1 = Answer::Text("LoadState=loaded\n".into());
            refused(&h, C::Systemd, numeric);
            // A unit or timer whose User= names a control spelling, or a
            // specifier outside the stock template (P261-C7, kept).
            for (unit, user) in [
                ("job.service", "update-desk"),
                ("job.service", "990"),
                ("job@.service", "%i"),
            ] {
                let mut h = Host::stock(f);
                h.file(
                    &format!("/etc/systemd/system/{unit}"),
                    &format!("[Service]\nUser={user}\nExecStart=/bin/true\n"),
                );
                refused(&h, C::Systemd, &format!("/etc/systemd/system/{unit}"));
            }
            // The search path or the template changed.
            let mut h = Host::stock(f);
            h.graph.unit_path =
                Answer::Text("/etc/systemd/system\n/usr/lib/systemd/system\n".into());
            refused(&h, C::Systemd, SYSTEMCTL);
            let mut h = Host::stock(f);
            h.append(TEMPLATE, "Environment=X=1\n");
            refused(&h, C::Systemd, TEMPLATE);
            // A directive hidden behind a comment by a bare CR: in the
            // template, and in another unit the scan reads.
            let mut h = Host::stock(f);
            h.append(TEMPLATE, "# note\rUser=update-desk\n");
            refused(&h, C::Systemd, TEMPLATE);
            let mut h = Host::stock(f);
            h.file(
                "/etc/systemd/system/job.service",
                "[Service]\n# note\rUser=update-desk\nExecStart=/bin/true\n",
            );
            refused(&h, C::Systemd, "/etc/systemd/system/job.service");
            // Unreadable evidence: a directory, and a listed entry the
            // readers did not record (never skipped).
            let mut h = Host::stock(f);
            h.unreadable("/etc/systemd/system");
            refused(&h, C::Unreadable, "/etc/systemd/system");
            let mut h = Host::stock(f);
            h.listed_unread("/run/systemd/transient", "run-u9.service");
            refused(&h, C::Unreadable, "/run/systemd/transient/run-u9.service");
            let mut h = Host::stock(f);
            h.graph.jobs = Answer::Failed;
            refused(&h, C::TrustedBase, SYSTEMCTL);
        }
    }

    /// Q5: an alias added after a passed result makes the next check
    /// refuse, twice over: the alias itself (2.1) and its unmasked
    /// spelling (2.4).
    #[test]
    fn an_added_uid_alias_invalidates_admission() {
        for f in Family::ALL {
            let mut h = Host::stock(f);
            assert!(run(f, &h).is_empty());
            h.add_user("ud-alias", 990, 990, "*");
            // The readers record each protected spelling's mask path; this
            // one is not there.
            h.absent("/etc/systemd/system/user@ud-alias.service");
            let r = run(f, &h);
            assert!(r.has(C::Aliases, "ud-alias"), "{r:?}");
            assert!(
                r.has(C::Systemd, "/etc/systemd/system/user@ud-alias.service"),
                "{r:?}"
            );
            // Masking the alias's spelling too does not make it pass.
            h.link("/etc/systemd/system/user@ud-alias.service", "/dev/null");
            h.graph.shows.push((
                "user@ud-alias.service".into(),
                Answer::Text("LoadState=masked\n".into()),
            ));
            let r = run(f, &h);
            assert!(r.has(C::Aliases, "ud-alias"), "{r:?}");
        }
    }

    fn unit(f: Family, text: &str) -> Refusals {
        let mut h = Host::stock(f);
        h.file("/etc/systemd/system/job.service", text);
        run(f, &h)
    }

    /// P307-C1: a unit is read as systemd reads it, and what the scan
    /// cannot classify refuses.
    #[test]
    fn user_assignments_are_read_as_systemd_reads_them() {
        let job = "/etc/systemd/system/job.service";
        for f in Family::ALL {
            for text in [
                "[Service]\nUser = update-desk\n",
                "[Service]\nUser=\tupdate-desk \n",
                "[Service]\n  User=update-desk\n",
                "[Service]\nUser =990\n",
                // Continued, quoted, escaped, unclassifiable forms.
                "[Service]\nUser=update\\\n-desk\n",
                "[Service]\nUser=\"update-desk\"\n",
                "[Service]\nUser=update-desk\\\\\n",
                "[Service]\nUser\n",
                "[Service]\nExecStart=/bin/true \\\n# comment\n  -x\n",
                "[Service]\nExecStart=/bin/true \\\n",
                "[Service\nUser=nobody\n",
                "[Service]\nUser=\u{2003}update-desk\n",
                // A backslash then a blank (the next line is not joined by
                // the scan, nor guessed), and a BOM before a key.
                "[Unit]\nDescription=x \\ \nUser=update-desk\n",
                "[Service]\n\u{feff}User=update-desk\n",
                "[Service]\nUs\u{e9}r=x\n",
                // A dependency with spaces around `=`.
                "[Unit]\nWants = user@990.service\n",
                "[Unit]\nWants=x.service \\\n  user@update-desk.service\n",
            ] {
                let r = unit(f, text);
                assert!(r.has(C::Systemd, job), "{text:?}: {r:?}");
            }
            // Ordinary forms of other accounts pass.
            for text in [
                "[Service]\nUser = nobody\n",
                "[Service]\nExecStart=/bin/echo a \\\n  b\nUser=nobody\n",
                "; c\n[Service]\n# c\nUser=1001\n",
            ] {
                let r = unit(f, text);
                assert!(r.is_empty(), "{text:?}: {r:?}");
            }
        }
    }

    /// P307-C2: a link is followed to a file in the search path or refused.
    #[test]
    fn linked_units_are_followed_or_refused() {
        for f in Family::ALL {
            // A linked unit outside the search path, dormant behind a timer.
            let mut h = Host::stock(f);
            h.link(
                "/etc/systemd/system/persist.service",
                "/opt/persist.service",
            );
            h.file("/opt/persist.service", "[Service]\nUser=update-desk\n");
            h.link(
                "/etc/systemd/system/timers.target.wants/persist.timer",
                "/etc/systemd/system/persist.timer",
            );
            h.file(
                "/etc/systemd/system/persist.timer",
                "[Timer]\nOnCalendar=daily\n",
            );
            let r = run(f, &h);
            assert!(
                r.has(C::Systemd, "/etc/systemd/system/persist.service"),
                "{r:?}"
            );
            // A target in the search path is read: a control `User=` there
            // refuses, through a relative chain of two links.
            let mut h = Host::stock(f);
            h.file(
                "/usr/lib/systemd/system/evil.service",
                "[Service]\nUser=update-desk\n",
            );
            h.link("/etc/systemd/system/a.service", "b.service");
            h.link(
                "/etc/systemd/system/b.service",
                "/lib/systemd/system/evil.service",
            );
            let r = run(f, &h);
            assert!(
                r.has(C::Systemd, "/usr/lib/systemd/system/evil.service"),
                "{r:?}"
            );
            // A target that was not read: missing evidence, refused.
            let mut h = Host::stock(f);
            h.link(
                "/etc/systemd/system/c.service",
                "/usr/lib/systemd/system/unread.service",
            );
            let r = run(f, &h);
            assert!(
                r.has(C::Unreadable, "/usr/lib/systemd/system/unread.service"),
                "{r:?}"
            );
            // A link loop never ends in acceptance.
            let mut h = Host::stock(f);
            h.link("/etc/systemd/system/d.service", "e.service");
            h.link("/etc/systemd/system/e.service", "d.service");
            let r = run(f, &h);
            assert!(r.has(C::Systemd, "/etc/systemd/system/d.service"), "{r:?}");
            // An ordinary chain to a stock unit passes.
            let mut h = Host::stock(f);
            h.link("/etc/systemd/system/x.service", "y.service");
            h.link(
                "/etc/systemd/system/y.service",
                "/lib/systemd/system/ssh.service",
            );
            assert!(run(f, &h).is_empty());
        }
    }

    /// P307-C6: `capsule@.service`'s `User=c-%i` is accepted only there,
    /// only in that form, and only while no protected name starts `c-`.
    #[test]
    fn capsule_instances_cannot_resolve_to_a_protected_identity() {
        for f in Family::ALL {
            // In the stock graph: accepted.
            let h = Host::stock(f);
            assert!(matches!(h.snap.get(CAPSULE), Node::File(t) if t.contains("User=c-%i")));
            assert!(run(f, &h).is_empty());
            // Another value there, or that value elsewhere: refused.
            let mut h = Host::stock(f);
            h.file(CAPSULE, "[Service]\nUser=%i\n");
            assert!(run(f, &h).has(C::Systemd, CAPSULE));
            let r = unit(f, "[Service]\nUser=c-%i\n");
            assert!(r.has(C::Systemd, "/etc/systemd/system/job.service"));
            // A protected name with the `c-` prefix (here a control alias,
            // itself refused by 2.1): the capsule template refuses too.
            let mut h = Host::stock(f);
            h.add_user("c-desk", 990, 990, "*");
            h.absent("/etc/systemd/system/user@c-desk.service");
            h.absent("/etc/systemd/system/user@c\\x2ddesk.service");
            let r = run(f, &h);
            assert!(r.has(C::Systemd, CAPSULE), "{r:?}");
        }
    }

    /// P307's ruling on P290 §2: the checking connection's own logind
    /// scope may name the masked numeric instance, bound exactly; nothing
    /// else may.
    #[test]
    fn the_checking_sessions_own_scope_is_bound_narrowly() {
        let scope = "/run/systemd/transient/session-7.scope";
        for f in Family::ALL {
            let refused = |h: &Host, code: C, detail: &str| {
                let r = run(f, h);
                assert!(
                    r.has(code, detail),
                    "{} {code:?} {detail}: {r:?}",
                    f.as_str()
                );
            };
            // Another control session's scope is not the bound one.
            let mut h = Host::stock(f);
            let other = match h.snap.get(scope) {
                Node::File(t) => t
                    .replace("session-7", "session-8")
                    .replace("Session 7", "Session 8"),
                _ => unreachable!(),
            };
            h.file("/run/systemd/transient/session-8.scope", &other);
            refused(&h, C::Systemd, "/run/systemd/transient/session-8.scope");
            // The bound scope with a stronger dependency, or another form.
            let mut h = Host::stock(f);
            h.append(scope, "Requires=user@990.service\n");
            refused(&h, C::Systemd, scope);
            let mut h = Host::stock(f);
            h.edit(scope, |t| {
                t.replace("Wants=user@990.service", "Wants=user@update-desk.service")
            });
            refused(&h, C::Systemd, scope);
            // A drop-in for it, or a unit of its name elsewhere.
            let mut h = Host::stock(f);
            h.dir("/run/systemd/transient/session-7.scope.d", &["50-x.conf"]);
            h.file(
                "/run/systemd/transient/session-7.scope.d/50-x.conf",
                "[Unit]\n",
            );
            refused(&h, C::Systemd, "/run/systemd/transient/session-7.scope.d");
            let mut h = Host::stock(f);
            h.file("/etc/systemd/system/session-7.scope", "[Scope]\n");
            refused(&h, C::Systemd, "/etc/systemd/system/session-7.scope");
            // The binding: the leader not among the wrapper's ancestors, or
            // not root's sshd-session; another control group; another
            // logind record; other properties.
            let mut h = Host::stock(f);
            h.graph.probe.ancestors.retain(|(p, _, _)| *p != 1429);
            refused(&h, C::Systemd, scope);
            let mut h = Host::stock(f);
            for a in &mut h.graph.probe.ancestors {
                if a.0 == 1429 {
                    a.2 = 990;
                }
            }
            refused(&h, C::Systemd, scope);
            for cg in [
                "/user.slice/user-1001.slice/session-7.scope",
                "/system.slice/ssh.service",
                "/user.slice/user-990.slice/user@990.service/app.slice/x.service",
            ] {
                let mut h = Host::stock(f);
                h.graph.probe.cgroup = Some(cg.into());
                refused(&h, C::Systemd, "/proc/self/cgroup");
                refused(&h, C::Systemd, scope);
            }
            for (from, to) in [
                ("Class=user", "Class=manager"),
                ("Remote=yes", "Remote=no"),
                ("Service=sshd", "Service=login"),
            ] {
                let mut h = Host::stock(f);
                h.graph.probe.session =
                    h.edit_answer(&h.graph.probe.session.clone(), |t| t.replace(from, to));
                refused(&h, C::Systemd, scope);
            }
            let mut h = Host::stock(f);
            h.graph.probe.scope = h.edit_answer(&h.graph.probe.scope.clone(), |t| {
                t.replace(
                    "Wants=user@990.service",
                    "Wants=user@990.service extra.service",
                )
            });
            refused(&h, C::Systemd, scope);
            let mut h = Host::stock(f);
            h.graph.probe.session = Answer::Failed;
            refused(&h, C::TrustedBase, LOGINCTL);
            // P308-C2: the desk's transport opens no PTY, and logind records
            // it exactly as a forced PTY (`Type=tty`, `Class=user`, an empty
            // `TTY=`; the third supplementary capture). The binding judges
            // nothing that differs between the two: neither the `TTY=` value
            // nor the connection process's title (not an input), nor
            // `XDG_SESSION_ID` (not an input: the probe's own control group
            // names the session).
            for tty in ["TTY=\n", "TTY=pts/0\n", ""] {
                let mut h = Host::stock(f);
                h.graph.probe.session =
                    h.edit_answer(&h.graph.probe.session.clone(), |t| format!("{t}{tty}"));
                assert!(run(f, &h).is_empty(), "{tty:?}");
            }
            // The masked manager after the reload: no reload pending, not
            // active, no job.
            for (from, to) in [
                ("NeedDaemonReload=no", "NeedDaemonReload=yes"),
                ("ActiveState=inactive", "ActiveState=active"),
                ("Job=", "Job=41"),
                (
                    "FragmentPath=/etc/systemd/system/user@990.service",
                    "FragmentPath=/run/systemd/system/user@990.service",
                ),
            ] {
                let mut h = Host::stock(f);
                h.graph.shows[0].1 =
                    h.edit_answer(&h.graph.shows[0].1.clone(), |t| t.replace(from, to));
                refused(&h, C::Systemd, "/etc/systemd/system/user@990.service");
            }
        }
    }

    /// The second supplementary capture: every stock unit file and link of
    /// the twelve directories, on both families, passes the strict reader
    /// and the whole check, the netplan generator's dependency link whose
    /// relative target does not exist included (resolved by unit name, as
    /// systemd does).
    #[test]
    fn every_captured_stock_unit_passes_the_strict_reader() {
        for f in Family::ALL {
            let entries: Vec<_> = testkit::corpus()
                .into_iter()
                .filter(|e| e.families.contains(&f.as_str()))
                .collect();
            let units = entries.iter().filter(|e| !e.link).count();
            let links = entries.iter().filter(|e| e.link).count();
            assert!(
                units > 240 && links > 110,
                "{}: {units} {links}",
                f.as_str()
            );
            for e in entries.iter().filter(|e| !e.link) {
                assert!(assignments(e.body).is_some(), "{}", e.path);
            }
            let h = Host::stock_tree(f);
            let r = run(f, &h);
            assert!(r.is_empty(), "{}: {r:?}", f.as_str());
        }
        let netplan = "/run/systemd/generator/multi-user.target.wants/systemd-networkd.service";
        let h = Host::stock_tree(Family::Cloud);
        assert_eq!(
            h.snap.get(netplan),
            &Node::Link("../systemd-networkd.service".into())
        );
        assert_eq!(
            h.snap
                .get("/run/systemd/generator/systemd-networkd.service"),
            &Node::Unreadable
        );
    }

    /// A dependency link is resolved by its unit name, narrowly: the name
    /// must be held by the search path, and the target must name the same
    /// unit or its template; otherwise C2's rule applies.
    #[test]
    fn dependency_links_resolve_by_unit_name_only_narrowly() {
        for f in Family::ALL {
            let wants = "/etc/systemd/system/multi-user.target.wants";
            // A name no directory holds: refused.
            let mut h = Host::stock(f);
            h.link(&format!("{wants}/ghost.service"), "../ghost.service");
            assert!(run(f, &h).has(C::Systemd, &format!("{wants}/ghost.service")));
            // A linked unit reached by name: C2 still refuses it.
            let mut h = Host::stock(f);
            h.link(
                "/etc/systemd/system/persist.service",
                "/opt/persist.service",
            );
            h.file("/opt/persist.service", "[Service]\nUser=update-desk\n");
            h.link(&format!("{wants}/persist.service"), "/opt/persist.service");
            let r = run(f, &h);
            assert!(
                r.has(C::Systemd, "/etc/systemd/system/persist.service"),
                "{r:?}"
            );
            // A target naming another unit: not the dependency form, so
            // followed as a link (outside the search path: refused).
            let mut h = Host::stock(f);
            h.link(&format!("{wants}/ssh.service"), "/opt/other.service");
            assert!(run(f, &h).has(C::Systemd, &format!("{wants}/ssh.service")));
            // The name resolving to a control `User=`: refused there.
            let mut h = Host::stock(f);
            h.file(
                "/usr/lib/systemd/system/evil.service",
                "[Service]\nUser=update-desk\n",
            );
            h.link(&format!("{wants}/evil.service"), "../evil.service");
            assert!(run(f, &h).has(C::Systemd, "/usr/lib/systemd/system/evil.service"));
            // An instance link to its template, resolved by name: passes.
            let mut h = Host::stock(f);
            h.file(
                "/usr/lib/systemd/system/getty@.service",
                "[Unit]\nDescription=Synthetic\n",
            );
            h.link(
                "/etc/systemd/system/getty.target.wants/getty@tty1.service",
                "/usr/lib/systemd/system/getty@.service",
            );
            assert!(run(f, &h).is_empty());
        }
    }

    /// The escaped spelling of the control name loads from the template
    /// (the supplementary capture), so it is masked like the others.
    #[test]
    fn the_escaped_spelling_is_masked_too() {
        assert_eq!(escaped("update-desk"), "update\\x2ddesk");
        assert_eq!(escaped(".a.b"), "\\x2ea.b");
        for f in Family::ALL {
            let p = "/etc/systemd/system/user@update\\x2ddesk.service";
            let mut h = Host::stock(f);
            h.absent(p);
            assert!(run(f, &h).has(C::Systemd, p));
            // systemd's answer names it quoted (decoded as systemd prints
            // lists); an answer that does not decode refuses.
            let h = Host::stock(f);
            let i = h
                .graph
                .shows
                .iter()
                .position(|(n, _)| n.contains('\\'))
                .unwrap();
            assert!(
                matches!(&h.graph.shows[i].1, Answer::Text(t) if t.contains("Names=\"user@update\\\\x2ddesk.service\""))
            );
            let mut h = Host::stock(f);
            h.graph.shows[i].1 = h.edit_answer(&h.graph.shows[i].1.clone(), |t| {
                t.replace(".service\"", ".service")
            });
            assert!(run(f, &h).has(C::Systemd, p));
            let mut h = Host::stock(f);
            h.file(
                "/etc/systemd/system/job.service",
                "[Unit]\nWants=user@update\\x2ddesk.service\n",
            );
            assert!(run(f, &h).has(C::Systemd, "/etc/systemd/system/job.service"));
        }
    }
}
