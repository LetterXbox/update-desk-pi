//! File-based readers (DESIGN 3.7.0): where their reads go, what a
//! per-record reader finds, and running any of them as an
//! installed-version probe. The Homebrew readers are in [`crate::brew`],
//! the self-updating app readers in [`crate::app_state`].

use std::time::Duration;

use ud_core::hosts::HostSpec;
use ud_core::templates::Template;
use ud_read::{Failure, Kind, Op, OpResult, Outcome, PROTOCOL, Request};

use crate::helper::{HelperError, StagedHelper, ask};
use crate::transport::{FixedEnv, Transport};

/// Operations per request, so each answer stays well inside the
/// helper's response budget.
const BATCH: usize = 1000;

/// Where reads go: the host, and the helper staged there if any.
pub struct Reader<'a> {
    pub transport: &'a dyn Transport,
    pub host: &'a HostSpec,
    pub staged: Option<StagedHelper>,
    pub env: &'a FixedEnv,
    pub timeout: Duration,
    /// For an assistant card's installed reader: the exploration denylist
    /// (built-in and the owner's patterns), checked on the exact path of
    /// every operation immediately before it is sent, the paths the reader
    /// derives included (owner decision 53, review P244-C3). `None` for
    /// every other read.
    pub deny: Option<ReadPolicy>,
}

/// The denylist an assistant card's installed read is held to, and the one
/// path component it does not hold to the built-in patterns (review
/// P246-C6).
#[derive(Debug, Clone)]
pub struct ReadPolicy {
    /// The built-in patterns and the owner's.
    pub deny: ud_core::denylist::Denylist,
    pub exempt: Vec<Exempt>,
    /// The host's enrolled exploration roots. Every read is anchored at
    /// the longest of them that holds it, as exploration anchors a path,
    /// so the mount boundary is the enrolled root's, never a directory
    /// the card chose (review P250-C2). A read beneath none is refused.
    pub roots: Vec<String>,
}

/// The one component the desk builds itself from the card's
/// grammar-checked package name (review P246-C6, an explicit exception to
/// the provenance rule's denylist clause): matched against the owner's
/// patterns only. Every other component, and the final file name, faces
/// every pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exempt {
    /// `name` directly beneath a component `parent` (`Cellar/<formula>`,
    /// `opt/<formula>`, `Caskroom/<cask>`).
    After { parent: String, name: String },
    /// A `<name>-<version>.dist-info` directory of `package` directly
    /// beneath `site-packages`.
    DistInfo { package: String },
}

impl ReadPolicy {
    /// `deny` over the enrolled `roots`, with no exempt component.
    pub fn new(deny: ud_core::denylist::Denylist, roots: &[String]) -> ReadPolicy {
        ReadPolicy {
            deny,
            exempt: Vec::new(),
            roots: roots.to_vec(),
        }
    }

    /// The enrolled root `path` is anchored at: the longest that holds it
    /// (exploration's `Roots::locate`).
    pub fn anchor(&self, path: &str) -> Option<&str> {
        self.roots
            .iter()
            .filter(|r| ud_core::machine::path_within(path, r))
            .max_by_key(|r| r.len())
            .map(String::as_str)
    }

    /// Whether `path` may not be opened: the exempt components face the
    /// owner's patterns only, by the matcher the root wrapper's held
    /// `dist-info` read applies (`Denylist::denies_except`, review P246-C4).
    pub fn denies(&self, path: &str) -> bool {
        self.deny.denies_except(path, |comps, i| {
            i > 0
                && self.exempt.iter().any(|e| match e {
                    Exempt::After { parent, name } => comps[i - 1] == parent && comps[i] == name,
                    Exempt::DistInfo { package } => {
                        comps[i - 1] == "site-packages"
                            && ud_root_proto::rootread::dist_info_matches(comps[i], package)
                    }
                })
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Helper(#[from] HelperError),
    /// The root itself did not open.
    #[error("{0} did not open: {1}")]
    Root(String, Failure),
    /// A path the read would open is on the denylist; nothing was sent.
    /// The path is not said: it may hold a name read from the host.
    #[error("a path the reader would open is on the exploration denylist")]
    Denied,
}

/// The class of a read refused by the denylist.
pub const READER_PATH_DENIED: &str = "reader_path_denied";

/// `op` with its path moved beneath `under`.
fn rebase(op: &Op, under: &dyn Fn(&str) -> String) -> Op {
    let mut op = op.clone();
    match &mut op {
        Op::Enumerate { path, .. }
        | Op::Stat { path }
        | Op::Readlink { path }
        | Op::Read { path, .. }
        | Op::Contains { path, .. }
        | Op::FirstLine { path, .. } => *path = under(path),
    }
    op
}

fn op_path(op: &Op) -> &str {
    match op {
        Op::Enumerate { path, .. }
        | Op::Stat { path }
        | Op::Readlink { path }
        | Op::Read { path, .. }
        | Op::Contains { path, .. }
        | Op::FirstLine { path, .. } => path,
    }
}

impl Reader<'_> {
    pub(crate) async fn ask(&self, root: &str, ops: Vec<Op>) -> Result<Vec<OpResult>, ReadError> {
        if let Some(policy) = &self.deny {
            return self.ask_anchored(policy, root, ops).await;
        }
        let mut out = Vec::with_capacity(ops.len());
        for chunk in ops.chunks(BATCH) {
            let req = Request {
                protocol: PROTOCOL,
                root: root.to_owned(),
                ops: chunk.to_vec(),
                one_fs: false,
            };
            let r = ask(
                self.transport,
                self.host,
                self.staged.as_ref(),
                &req,
                self.env,
                self.timeout,
            )
            .await?;
            if let Some(f) = r.refused {
                return Err(ReadError::Root(root.to_owned(), f));
            }
            out.extend(r.results);
        }
        Ok(out)
    }

    /// [`Self::ask`] held to `policy`: every operation's exact path is
    /// checked against the denylist before anything is sent; the request
    /// is anchored at the enrolled root that holds `root` and kept to its
    /// file system, `root`'s own directories walked beneath it like any
    /// other (review P250-C2); and the answers are given back relative to
    /// `root`, as a request rooted there would give them.
    async fn ask_anchored(
        &self,
        policy: &ReadPolicy,
        root: &str,
        ops: Vec<Op>,
    ) -> Result<Vec<OpResult>, ReadError> {
        {
            for op in &ops {
                // Review P246-C3: no recursive listing, whose descents the
                // helper would make without the denylist; each directory
                // is listed by its own, checked, operation.
                if matches!(op, Op::Enumerate { depth, .. } if *depth > 0) {
                    return Err(ReadError::Denied);
                }
                let rel = op_path(op);
                let full = if rel.is_empty() {
                    root.to_owned()
                } else {
                    format!("{}/{rel}", root.trim_end_matches('/'))
                };
                if policy.denies(&full) {
                    return Err(ReadError::Denied);
                }
            }
        }
        let root = root.trim_end_matches('/');
        let root = if root.is_empty() { "/" } else { root };
        let anchor = policy.anchor(root).ok_or(ReadError::Denied)?;
        let prefix = root
            .strip_prefix(anchor)
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_owned();
        // `root` itself, as a request rooted there would open it: a real
        // directory on the enrolled root's file system, reached without a
        // link.
        if !prefix.is_empty() {
            let r = self
                .send_anchored(
                    anchor,
                    root,
                    vec![Op::Stat {
                        path: prefix.clone(),
                    }],
                )
                .await?;
            match r.first() {
                Some(OpResult::Ok(Outcome::Entry(e))) if e.kind == Kind::Dir => {}
                Some(OpResult::Ok(Outcome::Entry(e))) if e.kind == Kind::Symlink => {
                    return Err(ReadError::Root(root.to_owned(), Failure::Symlink));
                }
                Some(OpResult::Ok(_)) => {
                    return Err(ReadError::Root(root.to_owned(), Failure::NotADirectory));
                }
                Some(OpResult::Err(f)) => return Err(ReadError::Root(root.to_owned(), *f)),
                None => return Err(ReadError::Root(root.to_owned(), Failure::Io)),
            }
        }
        let under = |p: &str| match (prefix.is_empty(), p.is_empty()) {
            (true, _) => p.to_owned(),
            (false, true) => prefix.clone(),
            (false, false) => format!("{prefix}/{p}"),
        };
        let back = |p: &mut String| {
            if prefix.is_empty() {
                return;
            }
            if *p == prefix {
                p.clear();
            } else if let Some(rest) = p.strip_prefix(&format!("{prefix}/")) {
                *p = rest.to_owned();
            }
        };
        let mut out = Vec::with_capacity(ops.len());
        for chunk in ops.chunks(BATCH) {
            let moved: Vec<Op> = chunk.iter().map(|op| rebase(op, &under)).collect();
            for mut r in self.send_anchored(anchor, root, moved).await? {
                match &mut r {
                    OpResult::Ok(Outcome::Listing(l)) => {
                        for e in &mut l.entries {
                            back(&mut e.path);
                        }
                        for p in &mut l.partial {
                            back(&mut p.path);
                        }
                    }
                    OpResult::Ok(Outcome::Entry(e)) => back(&mut e.path),
                    _ => {}
                }
                out.push(r);
            }
        }
        Ok(out)
    }

    /// One request rooted at the enrolled `anchor`, kept to its file
    /// system; a refusal is `root`'s.
    async fn send_anchored(
        &self,
        anchor: &str,
        root: &str,
        ops: Vec<Op>,
    ) -> Result<Vec<OpResult>, ReadError> {
        let req = Request {
            protocol: PROTOCOL,
            root: anchor.to_owned(),
            ops,
            one_fs: true,
        };
        let r = ask(
            self.transport,
            self.host,
            self.staged.as_ref(),
            &req,
            self.env,
            self.timeout,
        )
        .await?;
        match r.refused {
            Some(f) => Err(ReadError::Root(root.to_owned(), f)),
            None => Ok(r.results),
        }
    }
}

/// What a per-record reader found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    Version(String),
    NotInstalled,
    /// `class` is one of the fixed error classes; `why` is shown with it.
    Unknown {
        class: &'static str,
        why: String,
    },
}

pub(crate) fn unknown(class: &'static str, why: impl Into<String>) -> Reading {
    Reading::Unknown {
        class,
        why: why.into(),
    }
}

/// The class of a read that failed for a reason other than the
/// transport or a missing helper: a helper that fails its hash check or
/// sits where another account could swap it is named as such (stage A
/// finding), so the owner knows to stage it again or fix the folder.
pub fn failure_class(e: &ReadError) -> &'static str {
    match e {
        ReadError::Helper(HelperError::HashMismatch) => "helper_hash_mismatch",
        ReadError::Helper(HelperError::Untrusted(_)) => "helper_untrusted",
        ReadError::Helper(HelperError::Outdated) => "helper_outdated",
        ReadError::Denied => READER_PATH_DENIED,
        _ => "read_failed",
    }
}

/// Runs a file-based reader template on `host` as an installed-version
/// probe; `staged` is the helper staged there, if any. Nothing but the
/// helper and its hash check runs on the host.
pub async fn probe(
    host: &HostSpec,
    template: &Template,
    staged: Option<StagedHelper>,
    transport: &dyn Transport,
    env: &FixedEnv,
    timeout: Duration,
) -> crate::probes::ProbeOutcome {
    probe_with(host, template, staged, transport, env, timeout, None).await
}

/// [`probe`], with `deny` checked before every operation ([`Reader::deny`]).
pub async fn probe_with(
    host: &HostSpec,
    template: &Template,
    staged: Option<StagedHelper>,
    transport: &dyn Transport,
    env: &FixedEnv,
    timeout: Duration,
    deny: Option<ReadPolicy>,
) -> crate::probes::ProbeOutcome {
    use crate::probes::{ProbeOutcome, transport_failure};
    use ud_core::evidence::ObsState;
    let r = Reader {
        transport,
        host,
        staged,
        env,
        timeout,
        deny,
    };
    let (target, read) = match template {
        Template::BrewFormulaVersion { formula, prefix } => (
            format!("{formula} beneath {prefix}"),
            crate::brew::formula_version(&r, prefix, formula).await,
        ),
        Template::BrewCaskVersion { cask, prefix } => (
            format!("{cask} beneath {prefix}"),
            crate::brew::cask_version(&r, prefix, cask).await,
        ),
        Template::RuntimeStateVersion { state_root, .. } => (
            format!("runtime state beneath {state_root}"),
            crate::app_state::runtime_state_version(&r, template).await,
        ),
        Template::ReleaseLinkVersion { prefix, .. } => (
            format!("current release beneath {prefix}"),
            crate::app_state::release_link_version(&r, template).await,
        ),
        other => {
            return ProbeOutcome::failed(ObsState::Unknown, "not_renderable", other.name().into());
        }
    };
    let target = format!("{} {} {target}", host.id, template.name());
    let mut o = ProbeOutcome::new(ObsState::Unknown, target.clone());
    match read {
        Ok(Reading::Version(v)) => {
            o.state = crate::probes::success_state(template);
            o.raw = format!("{} {v}", template.name()).into_bytes();
            o.version = Some(v);
        }
        Ok(Reading::NotInstalled) => {
            o.error_class = Some(ud_core::templates::DPKG_NOT_INSTALLED.into());
        }
        Ok(Reading::Unknown { class, why }) => {
            o.error_class = Some(class.into());
            o.raw = why.into_bytes();
        }
        Err(ReadError::Helper(HelperError::Transport(e))) => return transport_failure(&e, target),
        Err(ReadError::Helper(HelperError::Unstaged)) => {
            o.error_class = Some("reader_unavailable".into());
        }
        Err(e) => {
            o.error_class = Some(crate::readers::failure_class(&e).into());
            o.raw = e.to_string().into_bytes();
        }
    }
    o
}
