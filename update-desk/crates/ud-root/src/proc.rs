//! `proc-read <path>` (PLAN Task 33 Batch 3; DESIGN 15.2.7, the `process
//! { exe }` check): which processes of the host's own root run the
//! executable `path`, or one under the directory `path` (written with a
//! final `/`). Only reads `/proc`.
//!
//! Review P324-C3: a process counts only on its identity, never on path
//! text alone.
//! - **One process, pinned:** each is read through one open descriptor of
//!   its `/proc/<pid>` directory, so every read names that process; once
//!   it exits, the reads fail rather than reaching a later process given
//!   the same pid. Its start time is read before and after, and must not
//!   change.
//! - **The executable's file:** the file its `exe` link opens (device and
//!   inode) must be the host's current file at that path, as the wrapper
//!   sees it. A process whose executable was replaced or removed since it
//!   started, or one in another mount namespace that binds other bytes at
//!   the same path, has another file and never counts.
//! - **The host's own root:** its `root` must be the host's `/` (device
//!   and inode), read through the same descriptor.

use rustix::fs::{self as rfs, AtFlags, Mode, OFlags};
use ud_root_proto::{MAX_PROCESSES, Outcome, ProcessReport};

/// A file's identity: device and inode.
pub(crate) type FileId = (u64, u64);

/// What one process showed through its pinned `/proc` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    /// Its `exe` link's text.
    pub exe: String,
    /// The file its `exe` link opens, read first and last (review P325:
    /// an `exec` keeps the start time, not the executable).
    pub exe_id: FileId,
    pub exe_id_after: FileId,
    /// The directory its `root` link opens.
    pub root_id: FileId,
    /// Its start time (`stat` field 22), read first and last.
    pub start_before: u64,
    pub start_after: u64,
}

/// Where the read takes its facts: the host (`/proc` and the file system
/// as the wrapper sees it), or a test's.
pub(crate) trait Source {
    fn pids(&self) -> Vec<u32>;
    /// One process, every read through one descriptor; `None` when it
    /// cannot be read whole (gone, or not readable).
    fn inspect(&self, pid: u32) -> Option<Seen>;
    /// The host's current file at `path`, followed.
    fn file_id(&self, path: &str) -> Option<FileId>;
}

/// Whether the executable `exe` (a `/proc/<pid>/exe` target) names `path`:
/// equal to it, or, for a directory written with a final `/`, under it. A
/// replaced or removed executable never does.
pub(crate) fn matches(exe: &str, path: &str) -> bool {
    if exe.ends_with(" (deleted)") {
        return false;
    }
    match path.strip_suffix('/') {
        Some(dir) => exe.strip_prefix(dir).is_some_and(|r| r.starts_with('/')),
        None => exe == path,
    }
}

/// Whether process `s` runs `path` as the host has it: named by its text,
/// the same file as the host's at that name, in the host's own root
/// (`root`), and the same process throughout.
pub(crate) fn counts(src: &dyn Source, s: &Seen, path: &str, root: FileId) -> bool {
    matches(&s.exe, path)
        && s.start_before == s.start_after
        && s.exe_id == s.exe_id_after
        && s.root_id == root
        && src.file_id(&s.exe) == Some(s.exe_id)
}

/// The pids of the host's own root whose executable is `path`, or under
/// it, as [`counts`] has it, at most [`MAX_PROCESSES`], sorted. With the
/// host's root unreadable, none.
pub(crate) fn scan_with(src: &dyn Source, path: &str) -> Vec<u32> {
    let Some(root) = src.file_id("/") else {
        return Vec::new();
    };
    let mut pids: Vec<u32> = src
        .pids()
        .into_iter()
        .filter(|pid| {
            src.inspect(*pid)
                .is_some_and(|s| counts(src, &s, path, root))
        })
        .collect();
    pids.sort_unstable();
    pids.truncate(MAX_PROCESSES);
    pids
}

/// The host.
struct Host;

fn id_of(st: &rfs::Stat) -> FileId {
    (st.st_dev, st.st_ino)
}

/// Field 22 of a `/proc/<pid>/stat` text (after the parenthesised name,
/// which may hold spaces and parentheses).
fn start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

impl Host {
    fn read_stat(dir: &rustix::fd::OwnedFd) -> Option<u64> {
        use std::io::Read as _;
        let fd = rfs::openat(
            dir,
            "stat",
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .ok()?;
        let mut text = String::new();
        std::fs::File::from(fd)
            .take(4096)
            .read_to_string(&mut text)
            .ok()?;
        start_time(&text)
    }
}

impl Source for Host {
    fn pids(&self) -> Vec<u32> {
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|p| *p > 0)
            .collect()
    }

    fn inspect(&self, pid: u32) -> Option<Seen> {
        Host::inspect_with(pid, &|| {})
    }

    fn file_id(&self, path: &str) -> Option<FileId> {
        rfs::stat(path).ok().map(|st| id_of(&st))
    }
}

impl Host {
    /// [`Source::inspect`], `between` run after the first reads and before
    /// the last (a test's `exec` during the inspection).
    fn inspect_with(pid: u32, between: &dyn Fn()) -> Option<Seen> {
        let dir = rfs::open(
            format!("/proc/{pid}"),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .ok()?;
        let start_before = Host::read_stat(&dir)?;
        let exe = rfs::readlinkat(&dir, "exe", Vec::new()).ok()?;
        let exe = exe.into_string().ok()?;
        let exe_id = id_of(&rfs::statat(&dir, "exe", AtFlags::empty()).ok()?);
        let root_id = id_of(&rfs::statat(&dir, "root", AtFlags::empty()).ok()?);
        between();
        let exe_id_after = id_of(&rfs::statat(&dir, "exe", AtFlags::empty()).ok()?);
        let start_after = Host::read_stat(&dir)?;
        Some(Seen {
            exe,
            exe_id,
            exe_id_after,
            root_id,
            start_before,
            start_after,
        })
    }
}

/// The pids of the host's own root running `path` ([`scan_with`]).
pub(crate) fn scan(path: &str) -> Vec<u32> {
    scan_with(&Host, path)
}

/// Runs the read; the outcome.
pub(crate) fn read(path: &str) -> Outcome {
    let mut o = crate::step::outcome("proc-read");
    o.process = Some(ProcessReport {
        path: path.to_owned(),
        pids: scan(path),
    });
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const ROOT: FileId = (1, 2);
    const EXE: &str = "/usr/bin/demo-agent";

    /// A host of synthetic processes and files.
    #[derive(Default)]
    struct Fake {
        procs: BTreeMap<u32, Seen>,
        files: BTreeMap<String, FileId>,
    }

    impl Source for Fake {
        fn pids(&self) -> Vec<u32> {
            self.procs.keys().copied().collect()
        }
        fn inspect(&self, pid: u32) -> Option<Seen> {
            self.procs.get(&pid).cloned()
        }
        fn file_id(&self, path: &str) -> Option<FileId> {
            self.files.get(path).copied()
        }
    }

    fn seen(exe: &str, exe_id: FileId) -> Seen {
        Seen {
            exe: exe.into(),
            exe_id,
            exe_id_after: exe_id,
            root_id: ROOT,
            start_before: 100,
            start_after: 100,
        }
    }

    fn host() -> Fake {
        let mut f = Fake::default();
        f.files.insert("/".into(), ROOT);
        f.files.insert(EXE.into(), (1, 50));
        f.files.insert("/opt/demo/bin/run".into(), (1, 60));
        f
    }

    #[test]
    fn a_replaced_executable_never_matches() {
        assert!(matches("/usr/bin/demo-agent", "/usr/bin/demo-agent"));
        assert!(!matches(
            "/usr/bin/demo-agent (deleted)",
            "/usr/bin/demo-agent"
        ));
        assert!(!matches("/usr/bin/demo-agent2", "/usr/bin/demo-agent"));
        assert!(matches("/opt/demo/bin/run", "/opt/demo/"));
        assert!(!matches("/opt/demo2/bin/run", "/opt/demo/"));
        assert!(!matches("/opt/demo/bin/run (deleted)", "/opt/demo/"));
    }

    /// Review P324-C3: the process running the host's file counts; one in
    /// another mount namespace with other bytes bound at the same path
    /// does not, nor one whose executable was replaced since it started
    /// (its file is no longer the host's at that name).
    #[test]
    fn only_the_hosts_own_executable_counts() {
        let mut f = host();
        f.procs.insert(10, seen(EXE, (1, 50)));
        // Mount substitution: same text, same root, another file.
        f.procs.insert(11, seen(EXE, (7, 50)));
        // Replaced: the old inode, now no file of the host's.
        f.procs.insert(12, seen(EXE, (1, 49)));
        f.procs
            .insert(13, seen(&format!("{EXE} (deleted)"), (1, 49)));
        assert_eq!(scan_with(&f, EXE), vec![10]);
        // The install root: each executable under it, by its own file.
        f.procs.insert(20, seen("/opt/demo/bin/run", (1, 60)));
        f.procs.insert(21, seen("/opt/demo/bin/run", (9, 9)));
        assert_eq!(scan_with(&f, "/opt/demo/"), vec![20]);
    }

    /// Another root (a container, a chroot) never counts, whatever its
    /// executable; nor does a process whose start time changed while it
    /// was read (its pid given to another process), nor one that cannot
    /// be read whole.
    #[test]
    fn other_roots_and_reused_pids_never_count() {
        let mut f = host();
        let mut other_root = seen(EXE, (1, 50));
        other_root.root_id = (3, 4);
        f.procs.insert(30, other_root);
        let mut reused = seen(EXE, (1, 50));
        reused.start_after = 101;
        f.procs.insert(31, reused);
        assert!(scan_with(&f, EXE).is_empty());
        // The host's root unreadable: none.
        let mut f = host();
        f.procs.insert(10, seen(EXE, (1, 50)));
        f.files.remove("/");
        assert!(scan_with(&f, EXE).is_empty());
    }

    #[test]
    fn the_start_time_is_field_22_after_the_name() {
        let stat =
            "4242 (demo (x) y) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 10";
        assert_eq!(start_time(stat), Some(98765));
        assert_eq!(start_time("4242 (demo"), None);
    }

    /// Review P325 (P324-C3's real-kernel case): a process that `exec`s
    /// another program while it is read keeps its pid and start time, but
    /// not its executable, so it never counts. A real child: `sh` that
    /// `exec`s `sleep` once told to, between the inspection's reads.
    #[test]
    fn an_exec_during_the_read_never_counts() {
        use std::io::Write as _;
        let Ok(sleep) = std::fs::canonicalize("/bin/sleep") else {
            return;
        };
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("read x; exec {} 30", sleep.display())])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let stdin = std::cell::RefCell::new(child.stdin.take().unwrap());
        let exe_of = |pid: u32| std::fs::read_link(format!("/proc/{pid}/exe")).ok();
        let seen = Host::inspect_with(pid, &|| {
            let mut i = stdin.borrow_mut();
            i.write_all(b"go\n").unwrap();
            i.flush().unwrap();
            for _ in 0..200 {
                if exe_of(pid).as_deref() == Some(sleep.as_path()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
        .unwrap();
        assert_eq!(
            seen.start_before, seen.start_after,
            "exec keeps the start time"
        );
        assert_ne!(seen.exe_id, seen.exe_id_after, "but not the executable");
        assert!(!counts(&Host, &seen, &seen.exe, Host.file_id("/").unwrap()));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn this_process_is_found_by_its_executable() {
        let me = std::fs::read_link("/proc/self/exe").unwrap();
        let me = me.to_str().unwrap();
        assert!(scan(me).contains(&std::process::id()));
    }
}
