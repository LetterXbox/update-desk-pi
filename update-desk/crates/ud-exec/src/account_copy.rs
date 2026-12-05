//! User-level backups kept on the desk, and their restore as the item's
//! account (DESIGN 14.5 *Backups*, *Replacing a path*; *As built (PLAN
//! Task 28 Part B2)*): the desk's side of the account helper
//! ([`ud_xfer`]).
//!
//! **What runs.** The installed helper ([`HELPER_PATH`]), as the item's
//! account through its checked login, never through sudo, one request per
//! run of it, over the transport's bounded stream
//! ([`Transport::run_stream`]): backup bytes and restore input travel
//! there, never in a [`ud_adapters::transport::CmdOutput`], a ledger
//! output, a step record or Pi's tools. These are the desk's own steps
//! (14.5 step 2 and step 6), like its wrapper verbs: none of Pi's tools
//! offers them, and the screen answers a command naming the helper as the
//! desk's own tool. **Honest limit** (review P219's note): Pi could still
//! start the program through a script or a command built at run time (the
//! screen catches mistakes, not intent). That grants nothing more: the
//! helper runs as the account, with no privilege its own commands lack,
//! and the backups and the journal it would need are on the desk.
//!
//! **The release** (**designer's call**). Before the item's first helper
//! request, the desk checks the installed program as the account: every
//! directory from `/` to it and the program itself root's and writable by
//! no group or other, not a link, and its SHA-256 the release the desk
//! trusts ([`AccountHelper`]). Only root can change it after that check.
//! Then it is run once as the account with an empty request
//! ([`exec_probe`], review P223-C1), which it must answer as the helper
//! does: a file with the trusted bytes that cannot execute (no execute
//! permission, a `noexec` mount) does not pass on its hash alone.
//! The release is the desk's trusted one (Part B2b: the install bundle's
//! `ud-xfer`, read at start); without one, or with another installed, a
//! user-level item ends *not started: backup failed* before anything is
//! done on the host (the check comes before the health unit's stop).
//!
//! **The journal is the desk's** (P205's direction): before each `stage`
//! the desk records the copies' names, and after it their inodes; before
//! each `rename` it journals that one rename (`ud_xfer::desk::Record`,
//! synced); after the answer it records the sibling the rename left. A
//! lost answer, or a journalled rename an interrupted desk left, is
//! settled through the helper's read-only `status`, by inode, without
//! renaming anything ([`reconcile`]): done, not done, or uncertain. A
//! `status` reads under the item's lock (review P219-C2), so it settles
//! nothing while a helper of the item may still run (*busy*): the journal
//! then stays, and the item is not restored. It syncs each path's parent
//! before it answers (review P221-C1), so a rename it finds done is durable;
//! one it cannot sync, or whose lock was replaced (review P221-C3), is
//! *unsettled*, and the journal stays likewise. Every path the record names
//! is one of the manifest's, checked before anything is sent (review
//! P219-C6).
//!
//! **Admission** (review P221-C2): a mutating request (`stage`, `rename`,
//! `discard`) is sent as its `hello` alone; its body follows only once the
//! helper has answered `locked`, holding the item's lock. A helper that
//! never says so is sent nothing more, so no `status` that had the lock
//! after a lost request can be overtaken by that request's mutation.
//!
//! **Stop** (review P219-C7): the run's gate is asked before every request
//! that may change the host (`stage`, `rename`, `discard`), the cleanup's
//! included, each time; a Stop leaves what is left recorded.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, DuplexStream};
use ud_adapters::transport::{FixedEnv, StreamIo, Transport};
use ud_core::hosts::HostSpec;
use ud_root_proto::Refusal;
use ud_xfer::desk::{Manifest, Pending, Record, Role, RunDir, Sibling};
use ud_xfer::proto::{
    Budget, Entry, Frame, How, Ident, KeptPath, MAX_BACKUP_BYTES, MAX_DATA_FRAME, MAX_LOCK_WAIT_MS,
    Msg, Op, PROTOCOL, encode, header, msg_frame, parse, total_bytes,
};

pub use ud_xfer::proto::HELPER_PATH;

/// The release of the account helper the desk trusts: its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountHelper {
    pub sha256: String,
}

/// The most bytes one answer streams (**designer's call**): the 2 GiB
/// limit and room for the entries.
pub const STREAM_LIMIT: u64 = MAX_BACKUP_BYTES + (128 << 20);

/// Each helper request's bound (**designer's call**: the command limit).
pub const CALL_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The longest a request waits for the item's lock on the host
/// (**designer's call**, review P219-C2): 2 minutes, and never more than
/// the desk's per-call bound (`CommandDeps::call_timeout`) during a run or
/// half the given bound in [`reconcile`].
pub const LOCK_WAIT: Duration = Duration::from_secs(120);

/// The pipe between the transport and the desk's reader or writer.
const PIPE: usize = 256 * 1024;

/// The bound of the helper's exec probe ([`exec_probe`], review P223-C1;
/// **designer's call**): it reads nothing and changes nothing, so a minute
/// is for a slow link only.
pub const PROBE_LIMIT: Duration = Duration::from_secs(60);

/// The most a probe's answer may be: its `ready` and one refusal.
const PROBE_OUTPUT: u64 = 64 * 1024;

/// Runs `program` on `login`'s host as that account, over the stream the
/// helper's requests use, with an empty request (review P223-C1,
/// **designer's call**): the program the hash check found must actually
/// start and be the helper. The helper answers `ready` (naming
/// `ud-xfer/1`) before it reads anything, then finds no request and
/// refuses it (`bad_message`, exit 1) without taking a lock, opening a
/// path or touching its runtime directory, so the probe changes nothing.
/// Anything else (a file that is not executable, a `noexec` mount, a
/// missing loader, another program, no answer within `timeout`) is the
/// reason the item does not start.
pub async fn exec_probe(
    transport: &dyn Transport,
    login: &HostSpec,
    env: &FixedEnv,
    program: &str,
    timeout: Duration,
) -> Result<(), String> {
    let (w_out, mut r) = tokio::io::duplex(PIPE);
    let argv = vec![program.to_owned()];
    let run = transport.run_stream(
        login,
        &argv,
        env,
        StreamIo {
            input: Box::new(tokio::io::empty()),
            output: Box::new(w_out),
            limit: PROBE_OUTPUT,
        },
        timeout,
    );
    let read = async move {
        let mut frames = Vec::new();
        while let Some(f) = read_frame(&mut r).await? {
            frames.push(f);
            if frames.len() > 2 {
                break;
            }
        }
        Ok::<_, String>(frames)
    };
    let (exit, frames) = tokio::join!(run, read);
    let not_run = |why: String| {
        format!(
            "the account helper at {program} did not run as the account ({why}); check that it \
             is executable (0755) on a file system mounted with exec, or run the host's install \
             command again"
        )
    };
    let exit = exit.map_err(|e| not_run(e.to_string()))?;
    let frames = frames.map_err(not_run)?;
    let stderr = exit
        .stderr
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    match (exit.code, frames.as_slice()) {
        (
            Some(1),
            [
                Frame::Msg(Msg::Ready { protocol, .. }),
                Frame::Msg(Msg::Refused {
                    code: Refusal::BadMessage,
                    ..
                }),
            ],
        ) if protocol == PROTOCOL => Ok(()),
        (code, []) => Err(not_run(format!(
            "it answered nothing, status {code:?}{}",
            if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            }
        ))),
        (code, _) => Err(not_run(format!(
            "it did not answer as the helper does, status {code:?}"
        ))),
    }
}

/// Checks the installed helper as the account (`sh -c HELPER_CHECK sh
/// <path>`): every directory from `/` to it, and it, not a link, root's
/// and writable by no group or other; then `sha256=<hex>` of its bytes.
pub const HELPER_CHECK: &str = r#"set -u
p=$1
chk() {
  [ ! -L "$1" ] || { echo "link=$1"; exit 3; }
  m=$(stat -c '%u %a' -- "$1") || { echo "unreadable=$1"; exit 3; }
  [ "${m%% *}" = 0 ] || { echo "owner=$1"; exit 3; }
  [ $(( 0${m#* } & 022 )) -eq 0 ] || { echo "writable=$1"; exit 3; }
}
chk /
q=''
rest=${p#/}
while [ -n "$rest" ]; do
  case $rest in
    */*) part=${rest%%/*}; rest=${rest#*/} ;;
    *) part=$rest; rest='' ;;
  esac
  q=$q/$part
  [ -e "$q" ] || [ -L "$q" ] || { echo "missing=$q"; exit 4; }
  chk "$q"
done
[ -f "$p" ] || { echo "missing=$p"; exit 4; }
s=$(sha256sum < "$p") || { echo "unreadable=$p"; exit 3; }
echo "sha256=${s%% *}""#;

/// `systemctl --user` as the account (the checker's form): its user
/// manager, through `XDG_RUNTIME_DIR` (`sh -c USER_SYSTEMCTL sh <args>`).
pub const USER_SYSTEMCTL: &str =
    "XDG_RUNTIME_DIR=/run/user/$(id -u); export XDG_RUNTIME_DIR; exec systemctl --user \"$@\"";

/// How one helper request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Done,
    /// Nothing the request was to change has changed.
    Refused(Refusal, Option<String>),
    /// A rename left something else than planned.
    Uncertain(String),
    /// A rename was made, but what it left or its durability could not be
    /// established (review P219-C1): the path and why.
    Unsettled(String, String),
    /// Another helper of the item holds its lock: nothing done.
    Busy,
}

fn refusal_text(code: Refusal, detail: &Option<String>) -> String {
    match detail {
        Some(d) => format!("{} ({d})", code.as_str()),
        None => code.as_str().to_owned(),
    }
}

/// Why a `status` settled nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StatusErr {
    /// Another helper of the item may still be running on the host.
    Busy,
    /// What it read could not be made durable (a parent it could not
    /// sync), or the item's lock was replaced while it read (review
    /// P221-C1, C3): nothing may be concluded from it.
    Unsettled(String),
    Failed(String),
}

impl std::fmt::Display for StatusErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StatusErr::Busy => f.write_str(
                "another helper of the item is still running on the host (its lock is held)",
            ),
            StatusErr::Unsettled(why) => {
                write!(f, "the helper's status could not be made final ({why})")
            }
            StatusErr::Failed(s) => f.write_str(s),
        }
    }
}

/// What follows a request's `hello` (review P221-C2): sent at once for a
/// `backup` or a `status`, and for a mutating request only once the helper
/// has answered `locked`.
enum Body<'a> {
    Bytes(Vec<u8>),
    /// A `stage`'s copies, streamed from the desk's store.
    Stage(&'a RunDir, &'a [&'a KeptPath]),
}

impl Body<'_> {
    async fn send(self, w: &mut DuplexStream) -> Result<(), String> {
        let io = |e: std::io::Error| format!("streaming the request: {e}");
        match self {
            Body::Bytes(b) => w.write_all(&b).await.map_err(io)?,
            Body::Stage(dir, kept) => {
                for k in kept {
                    w.write_all(&msg_frame(&Msg::Stage {
                        path: k.path.clone(),
                        entries: k.entries.len() as u64,
                    }))
                    .await
                    .map_err(io)?;
                    for e in &k.entries {
                        w.write_all(&msg_frame(&Msg::Entry { entry: e.clone() }))
                            .await
                            .map_err(io)?;
                        let Some(sha) = &e.sha256 else { continue };
                        let mut f = dir.blob(sha).map_err(|e| e.to_string())?;
                        let mut buf = vec![0u8; MAX_DATA_FRAME];
                        let mut left = e.size.unwrap_or_default();
                        while left > 0 {
                            let want = buf.len().min(usize::try_from(left).unwrap_or(buf.len()));
                            let n = f.read(&mut buf[..want]).map_err(|e| e.to_string())?;
                            if n == 0 {
                                return Err(format!("the kept file {sha} ended early"));
                            }
                            w.write_all(&encode(ud_xfer::proto::TAG_DATA, &buf[..n]))
                                .await
                                .map_err(io)?;
                            left -= n as u64;
                        }
                    }
                }
                w.write_all(&msg_frame(&Msg::End)).await.map_err(io)?;
            }
        }
        w.shutdown().await.map_err(io)
    }
}

/// What a `stage` answered.
enum Staging {
    /// Every copy built: each copy's inode and what its destination held.
    Built(BTreeMap<String, (Ident, Option<Ident>)>),
    /// Refused or busy: whatever it built it removed.
    NotBuilt(String),
    /// Built, but its lock was replaced while it worked (review P221-C3):
    /// the copies it named stay, recorded, for the owner.
    Unsettled(BTreeMap<String, (Ident, Option<Ident>)>, String),
}

/// What `status` says of one path now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Now {
    pub dest: Option<Ident>,
    pub sibling: Option<Ident>,
    pub parent: bool,
    pub entries: Vec<Entry>,
    /// The destination is identified but its contents cannot be compared
    /// (review P219-C8): the refusal its walk met.
    pub unreadable: Option<String>,
}

/// One item's helper: the account's login, its run.
pub(crate) struct Xfer<'a> {
    pub transport: &'a dyn Transport,
    pub login: HostSpec,
    pub env: &'a FixedEnv,
    pub run: &'a str,
    /// The item's stable key's hex ([`ud_xfer::desk::key_dir`]): its lock
    /// on the host.
    pub item: &'a str,
    /// How long a request waits for the item's lock.
    pub lock_wait: Duration,
    pub timeout: Duration,
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<Frame>, String> {
    let mut h = [0u8; 5];
    let n = r
        .read(&mut h[..1])
        .await
        .map_err(|e| format!("reading the helper's answer: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    r.read_exact(&mut h[1..])
        .await
        .map_err(|_| "the helper's answer ended inside a frame".to_owned())?;
    let (tag, len) = header(h).map_err(|e| e.to_string())?;
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)
        .await
        .map_err(|_| "the helper's answer ended inside a frame".to_owned())?;
    parse(tag, payload).map(Some).map_err(|e| e.to_string())
}

impl Xfer<'_> {
    /// A request's first frame.
    fn hello(&self, op: Op) -> Vec<u8> {
        let wait = self.lock_wait.min(self.timeout / 2);
        msg_frame(&Msg::Hello {
            protocol: PROTOCOL.into(),
            op,
            run: self.run.into(),
            item: self.item.into(),
            wait_ms: u64::try_from(wait.as_millis())
                .unwrap_or(MAX_LOCK_WAIT_MS)
                .min(MAX_LOCK_WAIT_MS),
        })
    }

    /// The installed helper run once, as the account, after its hash was
    /// checked ([`exec_probe`], review P223-C1).
    pub async fn check_runs(&self) -> Result<(), String> {
        exec_probe(
            self.transport,
            &self.login,
            self.env,
            HELPER_PATH,
            PROBE_LIMIT.min(self.timeout),
        )
        .await
    }

    /// Checks the installed release (see the module).
    pub async fn check_release(&self, want: &AccountHelper) -> Result<(), String> {
        let argv: Vec<String> = ["sh", "-c", HELPER_CHECK, "sh", HELPER_PATH]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let out = self
            .transport
            .run(&self.login, &argv, self.env, 4096, self.timeout)
            .await
            .map_err(|e| format!("the account helper could not be checked: {e}"))?;
        let line = out.stdout.lines().last().unwrap_or_default().trim();
        match (out.code, line.strip_prefix("sha256=")) {
            (Some(0), Some(sha)) if sha == want.sha256 => Ok(()),
            (Some(0), Some(sha)) => Err(format!(
                "the account helper at {HELPER_PATH} is not the desk's release (SHA-256 {sha}, \
                 not {}); run the host's install command again",
                want.sha256
            )),
            _ => Err(format!(
                "the account helper at {HELPER_PATH} is not installed safely ({}); run the \
                 host's install command",
                if line.is_empty() { "no answer" } else { line }
            )),
        }
    }

    /// One request of `op`: its `hello`, then `body` (for a mutating
    /// request only once the helper has answered `locked`, review
    /// P221-C2), each frame of its answer between its first message and its
    /// last, `locked` aside, given to `on`. A mutating request's answer
    /// says nothing before `locked`, and is never done without it.
    async fn call<F>(&self, op: Op, body: Body<'_>, mut on: F) -> Result<Answer, String>
    where
        F: FnMut(Frame) -> Result<(), String> + Send,
    {
        let mutating = matches!(op, Op::Stage | Op::Rename | Op::Discard);
        let (mut w_in, r_in) = tokio::io::duplex(PIPE);
        let (w_out, r) = tokio::io::duplex(PIPE);
        let (admit, admitted) = tokio::sync::oneshot::channel::<()>();
        let hello = self.hello(op);
        let feed = async move {
            w_in.write_all(&hello)
                .await
                .map_err(|e| format!("streaming the request: {e}"))?;
            if mutating && admitted.await.is_err() {
                // Never admitted: its body is never sent.
                return Ok(());
            }
            body.send(&mut w_in).await
        };
        let argv = vec![HELPER_PATH.to_owned()];
        let run = self.transport.run_stream(
            &self.login,
            &argv,
            self.env,
            StreamIo {
                input: Box::new(r_in),
                output: Box::new(w_out),
                limit: STREAM_LIMIT,
            },
            self.timeout,
        );
        let read = async move {
            let mut r = r;
            let mut admit = mutating.then_some(admit);
            match read_frame(&mut r).await? {
                Some(Frame::Msg(Msg::Ready { protocol, .. })) if protocol == PROTOCOL => {}
                _ => return Err("the account helper does not speak ud-xfer/1".to_owned()),
            }
            let mut end: Option<Answer> = None;
            while let Some(f) = read_frame(&mut r).await? {
                if end.is_some() {
                    return Err("the helper's answer went on past its end".into());
                }
                match f {
                    Frame::Msg(Msg::Locked) => match admit.take() {
                        Some(a) => {
                            let _ = a.send(());
                        }
                        None => return Err("an unexpected admission in the helper's answer".into()),
                    },
                    Frame::Msg(Msg::Done) if admit.is_some() => {
                        return Err("the helper answered done without the item's lock".into());
                    }
                    Frame::Msg(Msg::Done) => end = Some(Answer::Done),
                    Frame::Msg(Msg::Refused { code, detail }) => {
                        end = Some(Answer::Refused(code, detail));
                    }
                    Frame::Msg(Msg::Uncertain { path }) => end = Some(Answer::Uncertain(path)),
                    Frame::Msg(Msg::Unsettled { path, detail }) => {
                        end = Some(Answer::Unsettled(path, detail));
                    }
                    Frame::Msg(Msg::Busy) => end = Some(Answer::Busy),
                    _ if admit.is_some() => {
                        return Err("the helper answered before it held the item's lock".into());
                    }
                    other => on(other)?,
                }
                if end.is_some() {
                    // Answered without `locked` (busy, refused): its body
                    // is never sent, and its input ends now.
                    admit = None;
                }
            }
            drop(admit);
            end.ok_or_else(|| "the helper's answer ended before its last message".to_owned())
        };
        let (exit, answer, fed) = tokio::join!(run, read, feed);
        let answer = answer?;
        let exit = exit.map_err(|e| format!("the account helper did not answer: {e}"))?;
        if answer == Answer::Done {
            fed?;
        }
        match (exit.code, &answer) {
            (Some(0), Answer::Done)
            | (Some(1 | 2), Answer::Refused(..))
            | (Some(2), Answer::Uncertain(_) | Answer::Unsettled(..) | Answer::Busy) => Ok(answer),
            _ => Err(format!(
                "the account helper ended with status {:?}",
                exit.code
            )),
        }
    }

    /// `status`: each path now; with `entries`, what it holds. The answer
    /// is read strictly (review P219-C4, C6): each path asked, in order,
    /// once; entries and [`Msg::Unreadable`] only inside a path that has a
    /// destination, only when asked, within one [`Budget`].
    pub async fn status(
        &self,
        paths: &[String],
        entries: bool,
    ) -> Result<BTreeMap<String, Now>, StatusErr> {
        let mut input = msg_frame(&Msg::Paths {
            paths: paths.to_vec(),
            entries,
        });
        input.extend(msg_frame(&Msg::End));
        let mut out: BTreeMap<String, Now> = BTreeMap::new();
        let mut current: Option<String> = None;
        let mut budget = Budget::new();
        let answer = self
            .call(Op::Status, Body::Bytes(input), |f| match f {
                Frame::Msg(Msg::Path {
                    path,
                    dest,
                    sibling,
                    parent,
                }) => {
                    if current.is_some() || paths.get(out.len()) != Some(&path) {
                        return Err("the helper's status answered a path not asked for".into());
                    }
                    if !parent && (dest.is_some() || sibling.is_some()) {
                        return Err("the helper's status found entries in a missing parent".into());
                    }
                    out.insert(
                        path.clone(),
                        Now {
                            dest,
                            sibling,
                            parent,
                            entries: Vec::new(),
                            unreadable: None,
                        },
                    );
                    current = Some(path);
                    Ok(())
                }
                Frame::Msg(Msg::Entry { entry }) => {
                    let n = current
                        .as_ref()
                        .and_then(|c| out.get_mut(c))
                        .ok_or("an entry outside a path")?;
                    if !entries || n.dest.is_none() || n.unreadable.is_some() {
                        return Err("an entry the status was not asked for".into());
                    }
                    if !budget.entry(&entry) {
                        return Err("the helper's status is larger than its bounds".into());
                    }
                    n.entries.push(entry);
                    Ok(())
                }
                Frame::Msg(Msg::Unreadable { code, detail }) => {
                    let n = current
                        .as_ref()
                        .and_then(|c| out.get_mut(c))
                        .ok_or("an answer outside a path")?;
                    if !entries
                        || n.dest.is_none()
                        || n.unreadable.is_some()
                        || !n.entries.is_empty()
                    {
                        return Err("an unexpected message in the helper's status".into());
                    }
                    n.unreadable = Some(refusal_text(code, &detail));
                    Ok(())
                }
                Frame::Msg(Msg::PathEnd { path }) => {
                    if current.as_ref() != Some(&path) {
                        return Err("a path's end outside it".into());
                    }
                    current = None;
                    Ok(())
                }
                _ => Err("an unexpected message in the helper's status".into()),
            })
            .await
            .map_err(StatusErr::Failed)?;
        match answer {
            Answer::Done if current.is_none() && out.len() == paths.len() => Ok(out),
            Answer::Done => Err(StatusErr::Failed(
                "the helper's status left a path out".into(),
            )),
            Answer::Busy => Err(StatusErr::Busy),
            Answer::Unsettled(_, why) => Err(StatusErr::Unsettled(why)),
            Answer::Refused(c, d) => Err(StatusErr::Failed(format!(
                "the helper's status was refused: {}",
                refusal_text(c, &d)
            ))),
            Answer::Uncertain(_) => {
                Err(StatusErr::Failed("an unexpected answer to a status".into()))
            }
        }
    }

    /// `rename`: the one rename of `p`, with the path's kept entries.
    async fn rename(&self, p: &Pending, entries: &[Entry]) -> Result<Answer, String> {
        let mut input = msg_frame(&Msg::Rename {
            path: p.path.clone(),
            how: p.how,
            copy: p.copy,
            planned: p.planned,
            entries: entries.len() as u64,
        });
        for e in entries {
            input.extend(msg_frame(&Msg::Entry { entry: e.clone() }));
        }
        input.extend(msg_frame(&Msg::End));
        let path = p.path.clone();
        let mut renamed = false;
        let answer = self
            .call(Op::Rename, Body::Bytes(input), |f| match f {
                Frame::Msg(Msg::Renamed { path: got }) if got == path && !renamed => {
                    renamed = true;
                    Ok(())
                }
                _ => Err("an unexpected message in the helper's rename".into()),
            })
            .await?;
        match answer {
            Answer::Done if !renamed => Err("the helper's rename said nothing".into()),
            Answer::Uncertain(ref got) | Answer::Unsettled(ref got, _) if *got != path => {
                Err("the helper's rename answered for another path".into())
            }
            a => Ok(a),
        }
    }

    /// `discard`: `path`'s sibling removed if it is still `sibling`.
    async fn discard(&self, path: &str, sibling: Ident) -> Result<Answer, String> {
        let mut input = msg_frame(&Msg::Discard {
            path: path.to_owned(),
            sibling,
        });
        input.extend(msg_frame(&Msg::End));
        let mut said = false;
        let answer = self
            .call(Op::Discard, Body::Bytes(input), |f| match f {
                Frame::Msg(Msg::Discarded { path: got }) if got == path && !said => {
                    said = true;
                    Ok(())
                }
                _ => Err("an unexpected message in the helper's discard".into()),
            })
            .await?;
        match answer {
            Answer::Done if !said => Err("the helper's discard said nothing".into()),
            a => Ok(a),
        }
    }

    /// `stage`: each of `kept`'s copies built from the desk's store; each
    /// copy's inode and what its destination held. The answer must name
    /// exactly the paths asked, in order, once each (review P219-C6).
    async fn stage(&self, dir: &RunDir, kept: &[&KeptPath]) -> Result<Staging, String> {
        let mut staged = BTreeMap::new();
        let answer = self
            .call(Op::Stage, Body::Stage(dir, kept), |f| match f {
                Frame::Msg(Msg::Staged { path, copy, now }) => {
                    if kept.get(staged.len()).map(|k| &k.path) != Some(&path) {
                        return Err(format!(
                            "the helper's stage answered a path not asked for: {path}"
                        ));
                    }
                    staged.insert(path, (copy, now));
                    Ok(())
                }
                _ => Err("an unexpected message in the helper's stage".into()),
            })
            .await?;
        match answer {
            Answer::Done if staged.len() == kept.len() => Ok(Staging::Built(staged)),
            Answer::Done => Err("the helper's stage left a path out".into()),
            Answer::Refused(c, d) => Ok(Staging::NotBuilt(format!(
                "the copies were not built: {}",
                refusal_text(c, &d)
            ))),
            Answer::Busy => Ok(Staging::NotBuilt(format!(
                "the copies were not built: {}",
                StatusErr::Busy
            ))),
            Answer::Unsettled(_, why) => Ok(Staging::Unsettled(staged, why)),
            Answer::Uncertain(_) => Err("an unexpected answer to a stage".into()),
        }
    }
}

/// Takes the user-level backup of `paths` into the fresh run directory
/// `dir`: each file's bytes kept as they arrive, checked against the
/// helper's SHA-256 by the desk's own hash, each path's entries checked as
/// a backup records them, then the manifest written last. The manifest and
/// its SHA-256; `Err(why)` if the helper refused or anything did not
/// check, the caller removing the directory (and with it whatever was
/// kept).
///
/// **Bounds and binding** (review P219-C4, C5): the entries and their
/// metadata are charged to one [`Budget`] before they are kept; the bytes
/// streamed, a duplicate content each time, are at most 2 GiB; file bytes
/// and their `hashed` come only inside a path, at most as many as entries
/// may still be kept; and at the path's end the files streamed in it,
/// each content and size as often as streamed, must be exactly the files
/// its entries name. Content no entry names fails the backup.
pub(crate) async fn back_up(
    x: &Xfer<'_>,
    dir: &RunDir,
    paths: &[String],
    account: &str,
    item_key: &str,
    created_at: &str,
) -> Result<(Manifest, String), String> {
    let mut input = msg_frame(&Msg::Paths {
        paths: paths.to_vec(),
        entries: false,
    });
    input.extend(msg_frame(&Msg::End));
    let mut kept: Vec<KeptPath> = Vec::new();
    let mut current: Option<KeptPath> = None;
    let mut hashed: Vec<(String, u64)> = Vec::new();
    let mut incoming = None;
    let mut streamed = 0u64;
    let mut budget = Budget::new();
    let answer = x
        .call(Op::Backup, Body::Bytes(input), |f| match f {
            Frame::Msg(Msg::Path { path, .. }) => {
                if current.is_some() || paths.get(kept.len()) != Some(&path) {
                    return Err("the helper answered another path".into());
                }
                current = Some(KeptPath {
                    path,
                    entries: Vec::new(),
                });
                Ok(())
            }
            Frame::Data(b) => {
                if current.is_none() {
                    return Err("file bytes outside a path".into());
                }
                streamed += b.len() as u64;
                if streamed > MAX_BACKUP_BYTES {
                    return Err("the backup is larger than 2 GiB".into());
                }
                if incoming.is_none() {
                    incoming = Some(dir.incoming().map_err(|e| e.to_string())?);
                }
                incoming
                    .as_mut()
                    .map_or(Ok(()), |i| i.write(&b))
                    .map_err(|e| e.to_string())
            }
            Frame::Msg(Msg::Hashed { sha256 }) => {
                if current.is_none() {
                    return Err("a file's hash outside a path".into());
                }
                if hashed.len() >= budget.entries {
                    return Err("the backup streams more files than it may hold entries".into());
                }
                let inc = match incoming.take() {
                    Some(i) => i,
                    None => dir.incoming().map_err(|e| e.to_string())?,
                };
                let (sha, size) = dir.keep(inc, &sha256).map_err(|e| e.to_string())?;
                hashed.push((sha, size));
                Ok(())
            }
            Frame::Msg(Msg::Entry { entry }) => {
                let k = current.as_mut().ok_or("an entry outside a path")?;
                if !budget.entry(&entry) {
                    return Err(
                        "the backup is larger than its bounds (100 000 entries, 40 MiB of them)"
                            .into(),
                    );
                }
                k.entries.push(entry);
                Ok(())
            }
            Frame::Msg(Msg::PathEnd { path }) => {
                let k = current.take().ok_or("a path's end outside it")?;
                if k.path != path || !k.valid() {
                    return Err(format!("the helper's entries of {path} do not check"));
                }
                let mut named: Vec<(String, u64)> =
                    k.blobs().map(|(s, n)| (s.to_owned(), n)).collect();
                named.sort();
                let mut got = std::mem::take(&mut hashed);
                got.sort();
                if named != got {
                    return Err(format!(
                        "the files streamed for {path} are not the files its entries name"
                    ));
                }
                kept.push(k);
                Ok(())
            }
            _ => Err("an unexpected message in the helper's backup".into()),
        })
        .await;
    if let Some(i) = incoming.take() {
        dir.abandon(i);
    }
    match answer? {
        Answer::Done => {}
        Answer::Refused(c, d) => return Err(format!("refused: {}", refusal_text(c, &d))),
        Answer::Busy => return Err(StatusErr::Busy.to_string()),
        Answer::Unsettled(_, why) => return Err(format!("not kept: {why}")),
        Answer::Uncertain(_) => return Err("an unexpected answer to a backup".into()),
    }
    if current.is_some() || !hashed.is_empty() || kept.len() != paths.len() {
        return Err("the helper's backup left a path out".into());
    }
    if total_bytes(&kept).is_none_or(|b| b > MAX_BACKUP_BYTES) {
        return Err("the backup is larger than 2 GiB".into());
    }
    dir.sync().map_err(|e| e.to_string())?;
    let m = Manifest {
        format: 1,
        item_key: item_key.to_owned(),
        run_id: x.run.to_owned(),
        account: account.to_owned(),
        created_at: created_at.to_owned(),
        paths: kept,
    };
    let sha = dir.write_manifest(&m).map_err(|e| e.to_string())?;
    Ok((m, sha))
}

/// What a journalled rename's status says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Done,
    NotDone,
    Unknown,
}

/// The journalled rename `p`, judged by its destination and sibling now
/// (the wrapper's reconcile, review P173: by inode, renaming nothing).
fn judge(p: &Pending, now: &Now) -> Settled {
    let (done, not_done) = match p.how {
        How::Exchange => ((p.copy, p.planned), (p.planned, p.copy)),
        How::Put => ((p.copy, None), (None, p.copy)),
        How::Remove => ((None, p.planned), (p.planned, None)),
    };
    let found = (now.dest, now.sibling);
    if found == done {
        Settled::Done
    } else if found == not_done {
        Settled::NotDone
    } else {
        Settled::Unknown
    }
}

/// What the record keeps once `p` is done: the entry it set aside, or
/// nothing for a put; the journal cleared.
fn settle(rec: &mut Record, p: &Pending) {
    match p.how {
        How::Exchange | How::Remove => {
            rec.siblings.insert(
                p.path.clone(),
                Sibling {
                    role: Role::Replaced,
                    ident: p.planned,
                },
            );
        }
        How::Put => {
            rec.siblings.remove(&p.path);
        }
    }
    rec.pending = None;
}

/// What a reconciliation found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconciled {
    /// No rename was journalled.
    Nothing,
    /// The journalled rename of this path had happened (now recorded).
    Done(String),
    /// It had not (the journal cleared).
    NotDone(String),
    /// Neither: the run's restores and discards refuse until the owner has
    /// looked (the journal marked uncertain).
    Uncertain(String),
    /// Another helper of the item still holds its lock on the host (review
    /// P219-C2): nothing is concluded, the journal stays as it was.
    Busy(String),
    /// The status could not be made final (review P221-C1, C3): a parent
    /// it could not sync, so what it read is not known to be durable, or
    /// the item's lock replaced while it read. Nothing is concluded, the
    /// journal stays as it was. The path, and why.
    Unsettled(String, String),
}

/// Settles the rename the run's record journals, through the helper's
/// read-only `status`, renaming nothing; the record follows what it
/// finds. Called at the start of every restore, after a lost answer, and,
/// for an interrupted desk's run, before any continuation the owner
/// authorizes (Task 29). The `status` reads under the item's lock, so a
/// helper that may still be running (a request whose answer was lost, its
/// SSH connection ended but not, necessarily, the program) leaves it
/// [`Reconciled::Busy`]; and it syncs the path's parent first (review
/// P221-C1), so a rename it finds done is durable, or it is
/// [`Reconciled::Unsettled`].
pub(crate) async fn reconcile_pending(
    x: &Xfer<'_>,
    dir: &RunDir,
    rec: &mut Record,
) -> Result<Reconciled, String> {
    let Some(p) = rec.pending.clone() else {
        return Ok(Reconciled::Nothing);
    };
    if p.uncertain {
        return Ok(Reconciled::Uncertain(p.path));
    }
    let now = match x.status(std::slice::from_ref(&p.path), false).await {
        Ok(n) => n,
        Err(StatusErr::Busy) => return Ok(Reconciled::Busy(p.path)),
        Err(StatusErr::Unsettled(why)) => return Ok(Reconciled::Unsettled(p.path, why)),
        Err(StatusErr::Failed(e)) => return Err(e),
    };
    let n = now.get(&p.path).cloned().unwrap_or_default();
    let found = match judge(&p, &n) {
        Settled::Done => {
            settle(rec, &p);
            Reconciled::Done(p.path.clone())
        }
        Settled::NotDone => {
            rec.pending = None;
            Reconciled::NotDone(p.path.clone())
        }
        Settled::Unknown => {
            if let Some(q) = rec.pending.as_mut() {
                q.uncertain = true;
            }
            Reconciled::Uncertain(p.path.clone())
        }
    };
    dir.write_record(rec).map_err(|e| e.to_string())?;
    Ok(found)
}

/// [`reconcile_pending`] for the run `run` of `item_key`, as the owner's
/// continuation will call it: the desk's store opened, the record read and
/// checked against the run's manifest (review P219-C6), the journalled
/// rename settled.
pub async fn reconcile(
    store: &ud_store::Store,
    transport: &dyn Transport,
    login: HostSpec,
    env: &FixedEnv,
    item_key: &str,
    run: &str,
    timeout: Duration,
) -> Result<Reconciled, String> {
    let item = ud_xfer::desk::key_dir(item_key).ok_or("not an item key")?;
    let (base, _) = store.user_backups().map_err(|e| e.to_string())?;
    let Some(dir) =
        RunDir::open(std::os::fd::AsFd::as_fd(&base), item_key, run).map_err(|e| e.to_string())?
    else {
        return Ok(Reconciled::Nothing);
    };
    let mut rec = dir.read_record().map_err(|e| e.to_string())?;
    if rec.pending.is_none() {
        return Ok(Reconciled::Nothing);
    }
    match dir.read_manifest().map_err(|e| e.to_string())? {
        Some((m, _)) if rec.fits(&m) => {}
        _ => return Err("the restore record does not fit the run's manifest".into()),
    }
    let x = Xfer {
        transport,
        login,
        env,
        run,
        item,
        lock_wait: LOCK_WAIT.min(timeout / 2),
        timeout,
    };
    reconcile_pending(&x, &dir, &mut rec).await
}

/// One path's plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    Skip,
    Rename(How),
}

/// The run's gate (the owner's Stop, the run's state).
type Gate<'g, E> = dyn FnMut() -> Result<(), E> + Send + 'g;

/// Removes the copies the record names by inode (a stage that failed, or
/// one a stopped restore left), best effort, the gate asked before each
/// `discard` (review P219-C7); each removed leaves the record, which is
/// written whatever happens. `Ok(Err(..))` with what is left; `Err` when
/// the gate stopped it.
async fn drop_copies<E>(
    x: &Xfer<'_>,
    dir: &RunDir,
    rec: &mut Record,
    gate: &mut Gate<'_, E>,
) -> Result<Result<(), String>, E> {
    let copies: Vec<(String, Option<Ident>)> = rec
        .siblings
        .iter()
        .filter(|(_, s)| s.role == Role::Copy)
        .map(|(p, s)| (p.clone(), s.ident))
        .collect();
    let mut left = Vec::new();
    for (path, ident) in copies {
        let gone = match ident {
            Some(id) => {
                if let Err(stop) = gate() {
                    let _ = dir.write_record(rec);
                    return Err(stop);
                }
                matches!(x.discard(&path, id).await, Ok(Answer::Done))
            }
            // Named only: gone if nothing is at the sibling's name.
            None => x
                .status(std::slice::from_ref(&path), false)
                .await
                .is_ok_and(|n| n.get(&path).is_some_and(|n| n.sibling.is_none())),
        };
        if gone {
            rec.siblings.remove(&path);
        } else {
            left.push(path);
        }
    }
    if let Err(e) = dir.write_record(rec) {
        return Ok(Err(e.to_string()));
    }
    Ok(if left.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "a copy is left beside {} on the host",
            left.join(", ")
        ))
    })
}

/// Restores the run's user-level paths as `m` records them, by one rename
/// each (14.5 *Replacing a path*; see the module). `gate` is asked before
/// each request that changes the host (the owner's Stop, the run's state),
/// the cleanup's included. The paths changed; `Err(why)`: not restored.
pub(crate) async fn restore<E>(
    x: &Xfer<'_>,
    dir: &RunDir,
    m: &Manifest,
    settle_tries: u32,
    gate: &mut Gate<'_, E>,
) -> Result<Result<Vec<String>, String>, E> {
    macro_rules! fail {
        ($e:expr) => {
            return Ok(Err($e))
        };
    }
    if let Err(e) = dir.check_blobs(m) {
        fail!(format!("the backup on the desk is not usable: {e}"));
    }
    let paths: Vec<String> = m.paths.iter().map(|k| k.path.clone()).collect();
    let mut rec = match dir.read_record() {
        Ok(r) => r,
        Err(e) => fail!(e.to_string()),
    };
    // Nothing the record names beyond the manifest is ever sent (review
    // P219-C6).
    if !rec.fits(m) {
        fail!(
            "the restore record names a path beyond the run's manifest; the owner must look".into()
        );
    }
    match reconcile_pending(x, dir, &mut rec).await {
        Ok(Reconciled::Uncertain(p)) => fail!(format!(
            "an earlier rename of {p} left something else than planned; the owner must look \
             first"
        )),
        Ok(Reconciled::Busy(p)) => fail!(format!(
            "the rename of {p} is still journalled and {}; it stays for the owner",
            StatusErr::Busy
        )),
        Ok(Reconciled::Unsettled(p, why)) => fail!(format!(
            "the rename of {p} is still journalled and could not be settled durably ({why}); \
             it stays for the owner"
        )),
        Ok(_) => {}
        Err(e) => fail!(e),
    }
    // Copies a stopped restore left are removed first (by inode).
    if let Err(e) = drop_copies(x, dir, &mut rec, gate).await? {
        fail!(e);
    }
    let now = match x.status(&paths, true).await {
        Ok(n) => n,
        Err(e) => fail!(e.to_string()),
    };
    let mut plan: Vec<(&KeptPath, Plan, Option<Ident>)> = Vec::new();
    for k in &m.paths {
        let n = now.get(&k.path).cloned().unwrap_or_default();
        // A destination whose contents cannot be compared is not as kept,
        // and is replaced whole like any other (review P219-C8).
        let as_kept = n.unreadable.is_none()
            && n.entries == k.entries
            && (n.dest.is_some() == !k.entries.is_empty());
        match (rec.siblings.get(&k.path), n.sibling) {
            (None, Some(_)) => fail!(format!(
                "{} on the host: {}",
                Refusal::StagingEntry.as_str(),
                k.path
            )),
            (Some(s), Some(id)) if s.ident == Some(id) && as_kept => {}
            (Some(_), Some(_)) => fail!(format!(
                "{}: the entry an earlier restore set aside beside {} is still there",
                Refusal::ReplacedEntry.as_str(),
                k.path
            )),
            (Some(_), None) => {
                rec.siblings.remove(&k.path);
            }
            (None, None) => {}
        }
        let p = if as_kept {
            Plan::Skip
        } else if k.entries.is_empty() {
            Plan::Rename(How::Remove)
        } else if n.dest.is_some() {
            Plan::Rename(How::Exchange)
        } else if !n.parent {
            fail!(format!(
                "{}: the parent of {} is missing",
                Refusal::PathParentUnusable.as_str(),
                k.path
            ))
        } else {
            Plan::Rename(How::Put)
        };
        plan.push((k, p, n.dest));
    }
    let copies: Vec<&KeptPath> = plan
        .iter()
        .filter(|(_, p, _)| matches!(p, Plan::Rename(How::Exchange | How::Put)))
        .map(|(k, _, _)| *k)
        .collect();
    let mut staged = BTreeMap::new();
    if !copies.is_empty() {
        gate()?;
        for k in &copies {
            rec.siblings.insert(
                k.path.clone(),
                Sibling {
                    role: Role::Copy,
                    ident: None,
                },
            );
        }
        if let Err(e) = dir.write_record(&rec) {
            fail!(e.to_string());
        }
        staged = match x.stage(dir, &copies).await {
            Ok(Staging::Built(s)) => s,
            // The copies stay where the stage left them, recorded by inode
            // (review P221-C3); nothing more is sent.
            Ok(Staging::Unsettled(s, why)) => {
                for (path, (copy, _)) in &s {
                    rec.siblings.insert(
                        path.clone(),
                        Sibling {
                            role: Role::Copy,
                            ident: Some(*copy),
                        },
                    );
                }
                let _ = dir.write_record(&rec);
                fail!(format!(
                    "the copies were built, but the stage could not be made final ({why}); \
                     they stay recorded for the owner"
                ))
            }
            Ok(Staging::NotBuilt(why)) | Err(why) => {
                let left = drop_copies(x, dir, &mut rec, gate).await?.err();
                fail!(match left {
                    Some(l) => format!("{why}; {l}"),
                    None => why,
                })
            }
        };
        for (path, (copy, _)) in &staged {
            rec.siblings.insert(
                path.clone(),
                Sibling {
                    role: Role::Copy,
                    ident: Some(*copy),
                },
            );
        }
        if let Err(e) = dir.write_record(&rec) {
            fail!(e.to_string());
        }
    }
    let mut changed = Vec::new();
    for (k, p, planned) in &plan {
        let Plan::Rename(how) = *p else { continue };
        // A Stop admits nothing more: copies left stay recorded by inode,
        // for the next restore or the owner.
        gate()?;
        let copy = staged.get(&k.path).map(|(c, _)| *c);
        if let Some((_, was)) = staged.get(&k.path)
            && was != planned
        {
            let _ = drop_copies(x, dir, &mut rec, gate).await?;
            fail!(format!(
                "{}: {} changed while its copy was built",
                Refusal::DestinationChanged.as_str(),
                k.path
            ));
        }
        let pending = Pending {
            path: k.path.clone(),
            how,
            copy,
            planned: *planned,
            uncertain: false,
        };
        rec.pending = Some(pending.clone());
        if let Err(e) = dir.write_record(&rec) {
            fail!(e.to_string());
        }
        let answer = x.rename(&pending, &k.entries).await;
        match answer {
            Ok(Answer::Done) => {
                rec.siblings.remove(&k.path);
                settle(&mut rec, &pending);
                if let Err(e) = dir.write_record(&rec) {
                    fail!(e.to_string());
                }
            }
            Ok(Answer::Refused(c, d)) => {
                // Refused before anything was renamed: the journal
                // cleared, the copies removed.
                rec.pending = None;
                let _ = drop_copies(x, dir, &mut rec, gate).await?;
                fail!(format!(
                    "{} was not put back: {}",
                    k.path,
                    refusal_text(c, &d)
                ));
            }
            Ok(Answer::Uncertain(path)) => {
                if let Some(q) = rec.pending.as_mut() {
                    q.uncertain = true;
                }
                let _ = dir.write_record(&rec);
                fail!(format!(
                    "the rename of {path} left something else than planned; the owner must look"
                ));
            }
            // The rename was made, but what it left or its durability is
            // not established (review P219-C1): the journal stays, nothing
            // more is sent.
            Ok(Answer::Unsettled(path, detail)) => fail!(format!(
                "the rename of {path} was made, but {detail}; its journal stays for the owner"
            )),
            // Another helper of the item holds its lock: this rename was
            // not made, but what that helper does is not known (review
            // P219-C2): the journal stays, nothing more is sent.
            Ok(Answer::Busy) => fail!(format!(
                "{} was not put back: {}; its journal stays for the owner",
                k.path,
                StatusErr::Busy
            )),
            Err(lost) => {
                // The answer is lost: settled through `status`, which
                // waits for the item's lock.
                let mut found = Err(lost.clone());
                for _ in 0..settle_tries.max(1) {
                    found = reconcile_pending(x, dir, &mut rec).await;
                    if found.is_ok() {
                        break;
                    }
                }
                match found {
                    // Recorded as done (the sibling it left) by the
                    // reconciliation itself.
                    Ok(Reconciled::Done(_)) => {}
                    Ok(Reconciled::NotDone(_)) => {
                        let _ = drop_copies(x, dir, &mut rec, gate).await?;
                        fail!(format!(
                            "{} was not put back: the helper's answer was lost ({lost}), and \
                             the rename had not happened",
                            k.path
                        ));
                    }
                    Ok(Reconciled::Uncertain(_)) => fail!(format!(
                        "the rename of {} could not be settled; the owner must look",
                        k.path
                    )),
                    Ok(Reconciled::Busy(_)) => fail!(format!(
                        "the rename of {} could not be settled ({lost}): {}; its journal stays \
                         for the owner",
                        k.path,
                        StatusErr::Busy
                    )),
                    // Not known to be durable (review P221-C1): never
                    // concluded done.
                    Ok(Reconciled::Unsettled(_, why)) => fail!(format!(
                        "the rename of {} could not be settled ({lost}): {why}; its journal \
                         stays for the owner",
                        k.path
                    )),
                    Ok(Reconciled::Nothing) | Err(_) => fail!(format!(
                        "the rename of {} could not be settled ({lost}); its journal stays for \
                         the owner",
                        k.path
                    )),
                }
            }
        }
        changed.push(k.path.clone());
    }
    let now = match x.status(&paths, true).await {
        Ok(n) => n,
        Err(e) => fail!(format!("the restore could not be checked: {e}")),
    };
    for k in &m.paths {
        let n = now.get(&k.path).cloned().unwrap_or_default();
        if n.unreadable.is_some()
            || n.entries != k.entries
            || n.dest.is_some() == k.entries.is_empty()
        {
            fail!(format!(
                "{}: {} does not read as it was backed up",
                Refusal::RestoreUnverified.as_str(),
                k.path
            ));
        }
    }
    Ok(Ok(changed))
}

/// Removes what the run's restore set aside on the host (each sibling the
/// record names by inode), once the item ends; a journalled rename, or a
/// record naming a path beyond the manifest (review P219-C6), refuses it.
/// The gate is asked before each `discard` (review P219-C7): a Stop leaves
/// the rest recorded.
pub(crate) async fn discard<E>(
    x: &Xfer<'_>,
    dir: &RunDir,
    gate: &mut Gate<'_, E>,
) -> Result<Result<(), String>, E> {
    let m = match dir.read_manifest() {
        Ok(Some((m, _))) => m,
        Ok(None) => return Ok(Err("the run's manifest is not on the desk".into())),
        Err(e) => return Ok(Err(e.to_string())),
    };
    let mut rec = match dir.read_record() {
        Ok(r) => r,
        Err(e) => return Ok(Err(e.to_string())),
    };
    if !rec.fits(&m) {
        return Ok(Err(
            "the restore record names a path beyond the run's manifest".into(),
        ));
    }
    if rec.pending.is_some() {
        return Ok(Err("a rename of the restore is still journalled".into()));
    }
    let named: Vec<(String, Ident)> = rec
        .siblings
        .iter()
        .filter_map(|(p, s)| Some((p.clone(), s.ident?)))
        .collect();
    let mut left = Vec::new();
    for (path, id) in named {
        if let Err(stop) = gate() {
            let _ = dir.write_record(&rec);
            return Err(stop);
        }
        match x.discard(&path, id).await {
            Ok(Answer::Done) => {
                rec.siblings.remove(&path);
            }
            Ok(Answer::Refused(c, d)) => left.push(format!("{path}: {}", refusal_text(c, &d))),
            Ok(Answer::Busy) => left.push(format!("{path}: {}", StatusErr::Busy)),
            Ok(Answer::Uncertain(_) | Answer::Unsettled(..)) => left.push(path),
            Err(e) => left.push(format!("{path}: {e}")),
        }
    }
    if let Err(e) = dir.write_record(&rec) {
        return Ok(Err(e.to_string()));
    }
    Ok(if left.is_empty() {
        Ok(())
    } else {
        Err(left.join("; "))
    })
}
