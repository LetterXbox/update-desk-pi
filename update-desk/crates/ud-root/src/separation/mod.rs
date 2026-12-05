//! Root's system-item control separation check (PLAN Task 28b Part 2,
//! Batch 2: *root's checks*), which extends Part 1's [`crate::accounts`]
//! check and will be answered in the capability probe's `status`.
//!
//! **Batch 2 Part A** builds the recognisers of items 2.1 to 2.5 as pure
//! functions over what root has read ([`Snapshot`]) and what the
//! trusted-base queries answered ([`Answer`]):
//! - [`identity`]: identity, NSS and shadow (2.1);
//! - [`pam`]: the PAM profile (2.2);
//! - [`ssh`]: the SSH server's files and effective settings (2.3);
//! - [`systemd`]: the unit graph and the control-manager masks (2.4);
//! - [`polkit`]: the polkit authority (2.5).
//!
//! **Group facts come in two kinds** (review P308-C1), the same for every
//! recogniser ([`identity::Creds`]): the authority an identity could
//! acquire (group and `gshadow` membership and administration, a union
//! used only to refuse), and the credentials a service is launched with
//! (as systemd forms them from its unit and NSS `/etc/group`, used for
//! positive access claims).
//!
//! Each recogniser accepts the captured form of its profile family
//! ([`ud_root_proto::fixtures`]) and refuses everything else, adding one
//! [`CheckRefusal`] per finding. **Nothing here reads a file or runs a
//! program yet, and nothing calls it**: the readers, the queries (2.11) and
//! the assembled check join in Part B, so the wrapper still answers
//! `separation: None` and no host can produce a result.

use std::collections::BTreeMap;

use ud_root_proto::reply::{CheckRefusal, CheckRefusalCode};

pub mod identity;
pub mod pam;
pub mod polkit;
pub mod ssh;
pub mod systemd;

#[cfg(test)]
mod testkit;

/// What root found at one path, without following a final link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// The path does not exist.
    Absent,
    /// Root could not read it, or its form was out of bounds.
    Unreadable,
    /// A regular file's text.
    File(String),
    /// A directory's entry names.
    Dir(Vec<String>),
    /// A symbolic link's target.
    Link(String),
}

/// An entry's owner, group, permission bits and links, and whether it
/// carries an extended POSIX ACL (one naming a user or a group).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub nlink: u64,
    pub acl: bool,
}

/// Everything root read for the check, by absolute path. A path the
/// readers did not record is [`Node::Unreadable`]: missing evidence never
/// reads as absence.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    entries: BTreeMap<String, (Node, Option<Meta>)>,
}

const UNREADABLE: Node = Node::Unreadable;

impl Snapshot {
    pub fn set(&mut self, path: &str, node: Node, meta: Option<Meta>) {
        self.entries.insert(path.to_owned(), (node, meta));
    }

    pub fn get(&self, path: &str) -> &Node {
        self.entries.get(path).map_or(&UNREADABLE, |(n, _)| n)
    }

    pub fn meta(&self, path: &str) -> Option<Meta> {
        self.entries.get(path).and_then(|(_, m)| *m)
    }

    /// Whether the readers recorded `path` at all.
    pub fn recorded(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    /// Every entry beneath the directory `dir`, found through the
    /// directories' own listings, at most `depth` levels down. A listed
    /// name the readers did not record, or recorded as absent or
    /// unreadable, is in the second list: missing evidence, never skipped.
    /// A directory deeper than `depth` that lists anything is too.
    pub fn walk(&self, dir: &str, depth: usize) -> (Vec<(String, &Node)>, Vec<String>) {
        let mut found = Vec::new();
        let mut missing = Vec::new();
        let mut todo = vec![(dir.trim_end_matches('/').to_owned(), 0usize)];
        while let Some((d, level)) = todo.pop() {
            let Node::Dir(names) = self.get(&d) else {
                continue;
            };
            if level == depth {
                if !names.is_empty() {
                    missing.push(d);
                }
                continue;
            }
            for n in names {
                let p = format!("{d}/{n}");
                match self.get(&p) {
                    Node::Absent | Node::Unreadable => missing.push(p),
                    node => {
                        if matches!(node, Node::Dir(_)) {
                            todo.push((p.clone(), level + 1));
                        }
                        found.push((p, node));
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        (found, missing)
    }
}

/// A trusted-base query's answer (PLAN 2.11): its output, or why there is
/// none. An unknown, error or incomplete answer refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The query was not run.
    Missing,
    /// The program failed, timed out or answered out of bounds.
    Failed,
    /// Its standard output.
    Text(String),
}

/// The refusals one check collects, each with its reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refusals(pub Vec<CheckRefusal>);

impl Refusals {
    pub fn push(&mut self, code: CheckRefusalCode, detail: &str) {
        let r = CheckRefusal {
            code,
            detail: (!detail.is_empty()).then(|| detail.to_owned()),
        };
        if !self.0.contains(&r) {
            self.0.push(r);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a refusal with `code` and `detail` was found.
    pub fn has(&self, code: CheckRefusalCode, detail: &str) -> bool {
        self.0
            .iter()
            .any(|r| r.code == code && r.detail.as_deref().unwrap_or("") == detail)
    }

    /// Whether any refusal has `code`.
    pub fn any(&self, code: CheckRefusalCode) -> bool {
        self.0.iter().any(|r| r.code == code)
    }
}

/// The account names the check is about, from Part 1's accounts file.
#[derive(Debug, Clone, Copy)]
pub struct Names<'a> {
    pub control: &'a str,
    pub pi: &'a str,
    pub enrolled: &'a [String],
}

impl<'a> Names<'a> {
    /// The fixtures' placeholder values for these names.
    pub fn vars(&self) -> ud_root_proto::fixtures::Vars<'a> {
        ud_root_proto::fixtures::Vars::names(self.control, self.pi)
    }
}

/// Judges the file at `path` against a fixture's kept `lines`:
/// unreadable evidence is [`CheckRefusalCode::Unreadable`], anything else
/// that differs (absence included) is `code`.
pub(crate) fn judge_file(
    snap: &Snapshot,
    path: &str,
    form: ud_root_proto::fixtures::Form,
    lines: &[&str],
    names: Names<'_>,
    code: CheckRefusalCode,
    r: &mut Refusals,
) {
    match snap.get(path) {
        Node::File(text) => {
            if !ud_root_proto::fixtures::same_directives(form, text, lines, &names.vars()) {
                r.push(code, path);
            }
        }
        Node::Unreadable => r.push(CheckRefusalCode::Unreadable, path),
        _ => r.push(code, path),
    }
}

/// Judges the directory at `path` against a fixture listing.
pub(crate) fn judge_listing(
    snap: &Snapshot,
    path: &str,
    names: &[&str],
    code: CheckRefusalCode,
    r: &mut Refusals,
) {
    match snap.get(path) {
        Node::Dir(got) => {
            let mut got: Vec<&str> = got.iter().map(String::as_str).collect();
            got.sort_unstable();
            let mut want = names.to_vec();
            want.sort_unstable();
            if got != want {
                r.push(code, path);
            }
        }
        Node::Unreadable => r.push(CheckRefusalCode::Unreadable, path),
        _ => r.push(code, path),
    }
}

/// Judges that `path` is absent.
pub(crate) fn judge_absent(snap: &Snapshot, path: &str, code: CheckRefusalCode, r: &mut Refusals) {
    match snap.get(path) {
        Node::Absent => {}
        Node::Unreadable => r.push(CheckRefusalCode::Unreadable, path),
        _ => r.push(code, path),
    }
}

/// Judges every file, listing and absence of a fixture set.
pub(crate) fn judge_set(
    snap: &Snapshot,
    set: &ud_root_proto::fixtures::Set,
    names: Names<'_>,
    code: CheckRefusalCode,
    r: &mut Refusals,
) {
    for (path, form, lines) in set.files() {
        judge_file(snap, path, form, lines, names, code, r);
    }
    for (path, list) in set.listings() {
        judge_listing(snap, path, list, code, r);
    }
    for path in set.absent() {
        judge_absent(snap, path, code, r);
    }
}

/// The non-empty lines of a query's output, or the refusal for its
/// missing or failed answer (`program`, a fixed path, is its detail).
pub(crate) fn answer_lines<'a>(
    a: &'a Answer,
    program: &str,
    r: &mut Refusals,
) -> Option<Vec<&'a str>> {
    match a {
        Answer::Text(t) if ud_root_proto::fixtures::plain(t) => {
            Some(t.lines().filter(|l| !l.is_empty()).collect())
        }
        Answer::Text(_) => {
            r.push(CheckRefusalCode::TrustedBase, program);
            None
        }
        Answer::Missing | Answer::Failed => {
            r.push(CheckRefusalCode::TrustedBase, program);
            None
        }
    }
}
