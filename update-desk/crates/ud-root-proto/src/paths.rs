//! The refused backup paths (DESIGN 14.5 *Backups*), shared by the desk's
//! card validation (`ud_core::machine::backup_path_refusal`) and the
//! wrapper (PLAN Task 27 Part D2a), so the two cannot drift: one list and
//! one rule, here.
//!
//! A path is refused when it is `/`, `/usr` as a whole, a home directory
//! root (an entry of [`HOME_PARENTS`]), or contains one, names a `.ssh`
//! component, or is, lies beneath or contains one of [`REFUSED_TREES`]:
//! restoring `/etc` whole would put back an old `/etc/shadow` and
//! `/etc/sudoers`. The wrapper applies the rule to every named path and
//! again to every entry it finds while walking one, which also finds a
//! `.ssh` directory beneath it. The desk adds the host's account homes
//! (the enrolment's account database), which the wrapper does not read.

/// Trees a backup never names, lies beneath, or contains:
/// - DESIGN 14.5's list: `/etc/sudoers` and `/etc/sudoers.d`,
///   `/etc/shadow`, `/etc/gshadow`, `/etc/ssh`, `/root`, the wrapper's
///   directory and its state;
/// - `/etc/shadow-` and `/etc/gshadow-`, the copies `shadow`'s tools keep
///   (**designer's addition**, as the card validation had them);
/// - `/etc/update-desk`, which holds the request key file and the host id
///   (DESIGN 14.4 *As built (Part B)*): 14.5's "the request key file";
/// - `/proc`, `/sys`, `/dev` and `/run` (**designer's call**, PLAN Task 27
///   Part D2a): kernel and runtime state, never restore material.
pub const REFUSED_TREES: [&str; 15] = [
    "/etc/sudoers",
    "/etc/sudoers.d",
    "/etc/shadow",
    "/etc/shadow-",
    "/etc/gshadow",
    "/etc/gshadow-",
    "/etc/ssh",
    "/root",
    "/usr/local/libexec/update-desk",
    "/var/lib/update-desk",
    "/etc/update-desk",
    "/proc",
    "/sys",
    "/dev",
    "/run",
];

/// The prefix of the names the wrapper's rename probe makes beside a
/// backed-up path (PLAN Task 27 review P173): no component of a backed-up
/// path may start with it (review P174-C4), so no path, nor any directory
/// on its way, is ever a probe's name.
pub const PROBE_PREFIX: &str = ".ud-probe-";

/// The directories under which each entry is a home directory.
pub const HOME_PARENTS: [&str; 3] = ["/home", "/Users", "/var/home"];

/// Why a path is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefusal {
    /// `/` itself.
    Root,
    /// A `.ssh` component.
    Ssh,
    /// A component starting with [`PROBE_PREFIX`].
    Probe,
    /// `/usr` as a whole.
    UsrWhole,
    /// An entry of one of [`HOME_PARENTS`].
    HomeRoot,
    /// One of [`HOME_PARENTS`], or above it.
    ContainsHomes(&'static str),
    /// One of [`REFUSED_TREES`], or beneath it.
    Protected(&'static str),
    /// Above one of [`REFUSED_TREES`].
    ContainsProtected(&'static str),
}

/// Whether `path` is `root` or lies beneath it.
pub fn within(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Why the absolute, normalised path `p` may not be backed up, if it may
/// not (the caller checks the grammar first).
pub fn path_refusal(p: &str) -> Option<PathRefusal> {
    if p == "/" {
        return Some(PathRefusal::Root);
    }
    if p.split('/').any(|c| c == ".ssh") {
        return Some(PathRefusal::Ssh);
    }
    if p.split('/').any(|c| c.starts_with(PROBE_PREFIX)) {
        return Some(PathRefusal::Probe);
    }
    if p == "/usr" {
        return Some(PathRefusal::UsrWhole);
    }
    for home in HOME_PARENTS {
        let child = p
            .strip_prefix(home)
            .and_then(|r| r.strip_prefix('/'))
            .is_some_and(|r| !r.contains('/'));
        if child {
            return Some(PathRefusal::HomeRoot);
        }
        if within(home, p) {
            return Some(PathRefusal::ContainsHomes(home));
        }
    }
    for r in REFUSED_TREES {
        if within(p, r) {
            return Some(PathRefusal::Protected(r));
        }
        if within(r, p) {
            return Some(PathRefusal::ContainsProtected(r));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_paths() {
        for (p, why) in [
            ("/", PathRefusal::Root),
            ("/srv/app/.ssh", PathRefusal::Ssh),
            ("/srv/app/.ssh/known_hosts", PathRefusal::Ssh),
            ("/opt/.ud-probe-run-1-a", PathRefusal::Probe),
            ("/opt/.ud-probe-run-1-a/child", PathRefusal::Probe),
            ("/usr", PathRefusal::UsrWhole),
            ("/home/alice", PathRefusal::HomeRoot),
            ("/var/home/alice", PathRefusal::HomeRoot),
            ("/home", PathRefusal::ContainsHomes("/home")),
            ("/var", PathRefusal::ContainsHomes("/var/home")),
            ("/etc/shadow", PathRefusal::Protected("/etc/shadow")),
            ("/etc/ssh/sshd_config", PathRefusal::Protected("/etc/ssh")),
            (
                "/etc/update-desk/request-key",
                PathRefusal::Protected("/etc/update-desk"),
            ),
            ("/proc/1", PathRefusal::Protected("/proc")),
            ("/sys", PathRefusal::Protected("/sys")),
            ("/dev/null", PathRefusal::Protected("/dev")),
            ("/run/demo", PathRefusal::Protected("/run")),
            ("/etc", PathRefusal::ContainsProtected("/etc/sudoers")),
            (
                "/usr/local",
                PathRefusal::ContainsProtected("/usr/local/libexec/update-desk"),
            ),
        ] {
            assert_eq!(path_refusal(p), Some(why), "{p}");
        }
        for ok in [
            "/srv/example",
            "/etc/sshd-example",
            "/etc/shadowsocks",
            "/etc/demo",
            "/home/alice/app",
            "/opt/demo",
            "/usr/lib/node_modules/demo-tool",
            "/srv/runner",
            "/devel",
            "/opt/ud-probe-x",
            "/opt/x.ud-probe-y",
        ] {
            assert_eq!(path_refusal(ok), None, "{ok}");
        }
    }
}
