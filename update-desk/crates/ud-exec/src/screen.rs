//! `ud_host_run`'s mistake-catcher (DESIGN 14.4 item 3; PLAN Task 28 Part
//! C). An account command line that would ask for root (`sudo`, `su`,
//! `doas`, `pkexec`, `run0`) is answered *use `ud_root`*; one that would
//! reboot the host or remove a package is answered *not available*: both
//! need the owner's new approval (14.6), which this version does not offer
//! yet (Task 29).
//!
//! **These patterns catch mistakes, not intent** (14.4). The line is split
//! as a shell would only roughly: quotes are dropped, the line is cut at
//! `;`, `&`, `|`, newlines, parentheses, braces and backquotes, and each
//! piece's program is the first word after variable assignments and the
//! wrappers of [`WRAPPERS`] (with `sh -c` and the like read again after
//! `-c`). A command built at run time (`$(printf sudo)`, an alias, a
//! script that calls `sudo`) is not seen. For a system item the wrapper is
//! the hard limit, and the dedicated account's sudo rule names only the
//! wrapper; for a user-level item the account owns its install, which the
//! run's coverage and inventory report (14.5 *Coverage*).

/// Why a command line is refused before it is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screened {
    /// It asks for root: root actions go through `ud_root`.
    UseRoot,
    /// It would reboot, power off, suspend or hibernate the host (a
    /// suspended host is down until woken, owner decision 54).
    Reboot,
    /// It would run the account helper, the desk's own tool for the
    /// item's backup and restore (PLAN Task 28 Part B2).
    DeskTool,
    /// It would remove a package.
    Removal,
}

impl Screened {
    /// What the desk answers, as the step's record keeps it.
    pub fn reason(self) -> &'static str {
        match self {
            Screened::UseRoot => {
                "`ud_host_run` runs as the item's account and never as root: \
                 use `ud_root` with one of the wrapper's verbs for a root action"
            }
            Screened::Reboot => {
                "rebooting, powering off, suspending or hibernating the host needs a new \
                 approval from the owner, which is not available in this version; report that \
                 the item needs it"
            }
            Screened::Removal => {
                "removing a package needs a new approval from the owner, which is not \
                 available in this version; report that the item needs it"
            }
            Screened::DeskTool => {
                "`ud-xfer` is the desk's own tool: the desk backs up and restores the item \
                 itself, before and after your steps"
            }
        }
    }

    /// Whether only the owner's new approval could allow it (a reboot or a
    /// removal), as opposed to a call made the wrong way.
    pub fn needs_approval(self) -> bool {
        matches!(self, Screened::Reboot | Screened::Removal)
    }
}

/// Programs that run the next word as a command: their own options are
/// skipped (a word starting with `-`, and for `timeout` its duration).
pub const WRAPPERS: [&str; 10] = [
    "env", "nohup", "exec", "command", "builtin", "time", "nice", "ionice", "timeout", "xargs",
];

/// Shells whose `-c` argument is a command line of its own.
const SHELLS: [&str; 6] = ["sh", "bash", "dash", "zsh", "ksh", "busybox"];

const ROOT: [&str; 5] = ["sudo", "su", "doas", "pkexec", "run0"];

const POWER: [&str; 4] = ["reboot", "shutdown", "poweroff", "halt"];

/// The account helper's program name ([`crate::account_copy::HELPER_PATH`]).
const DESK_TOOL: &str = "ud-xfer";

/// Why `command` is refused, if it is (see the module's comment).
pub fn host_command(command: &str) -> Option<Screened> {
    let unquoted: String = command
        .chars()
        .map(|c| match c {
            '\'' | '"' | '\\' => ' ',
            ';' | '&' | '|' | '\n' | '\r' | '(' | ')' | '{' | '}' | '`' | '<' | '>' => '\n',
            c => c,
        })
        .collect();
    // `$(` leaves `$` at the end of the word before it; harmless.
    let mut worst: Option<Screened> = None;
    for piece in unquoted.split('\n') {
        let words: Vec<&str> = piece.split_whitespace().collect();
        if let Some(s) = simple(&words, 0) {
            // A root request outranks the others: its answer names the
            // tool to use.
            worst = Some(match (worst, s) {
                (Some(Screened::UseRoot), _) | (_, Screened::UseRoot) => Screened::UseRoot,
                (Some(w), _) => w,
                (None, s) => s,
            });
        }
    }
    worst
}

/// The word's program name: its last path component.
fn program(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    })
}

/// One simple command's words.
fn simple(words: &[&str], depth: usize) -> Option<Screened> {
    if depth > 8 {
        return None;
    }
    let mut i = 0;
    while i < words.len() && is_assignment(words[i]) {
        i += 1;
    }
    let first = *words.get(i)?;
    let name = program(first);
    let rest = &words[i + 1..];
    if ROOT.contains(&name) {
        return Some(Screened::UseRoot);
    }
    if name == DESK_TOOL {
        return Some(Screened::DeskTool);
    }
    if WRAPPERS.contains(&name) {
        let mut j = 0;
        while j < rest.len() && (rest[j].starts_with('-') || is_assignment(rest[j])) {
            j += 1;
        }
        // `timeout`'s duration, `nice -n 5`'s value and the like: a word
        // starting with a digit is not a program.
        while j < rest.len() && rest[j].starts_with(|c: char| c.is_ascii_digit()) {
            j += 1;
        }
        return simple(&rest[j..], depth + 1);
    }
    if SHELLS.contains(&name) {
        if let Some(p) = rest.iter().position(|w| {
            *w == "-c" || (w.starts_with('-') && !w.starts_with("--") && w.ends_with('c'))
        }) {
            return simple(&rest[p + 1..], depth + 1);
        }
        return None;
    }
    if POWER.contains(&name) {
        return Some(Screened::Reboot);
    }
    let args: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|w| !w.starts_with('-'))
        .collect();
    let flags: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|w| w.starts_with('-'))
        .collect();
    let sub = args.first().copied().unwrap_or_default();
    match name {
        "systemctl" | "loginctl"
            if args.iter().any(|a| {
                matches!(
                    *a,
                    "reboot"
                        | "poweroff"
                        | "halt"
                        | "kexec"
                        | "soft-reboot"
                        | "sleep"
                        | "suspend"
                        | "hibernate"
                        | "hybrid-sleep"
                        | "suspend-then-hibernate"
                )
            }) =>
        {
            Some(Screened::Reboot)
        }
        "init" | "telinit" if matches!(sub, "0" | "6") => Some(Screened::Reboot),
        "apt-get" | "apt" | "aptitude"
            if matches!(sub, "remove" | "purge" | "autoremove" | "autopurge") =>
        {
            Some(Screened::Removal)
        }
        "dpkg"
            if flags.iter().any(|f| {
                matches!(*f, "-r" | "-P" | "--remove" | "--purge")
                    || (!f.starts_with("--")
                        && (f.contains('r') || f.contains('P'))
                        && f.len() <= 3)
            }) =>
        {
            Some(Screened::Removal)
        }
        "npm" | "pnpm" | "yarn"
            if matches!(sub, "uninstall" | "un" | "remove" | "rm" | "r" | "unlink") =>
        {
            Some(Screened::Removal)
        }
        "pip" | "pip3" | "pipx" | "uv" if args.contains(&"uninstall") => Some(Screened::Removal),
        n if n.starts_with("python") && args.contains(&"pip") && args.contains(&"uninstall") => {
            Some(Screened::Removal)
        }
        "brew" if matches!(sub, "uninstall" | "remove" | "rm" | "autoremove") => {
            Some(Screened::Removal)
        }
        "snap" | "flatpak" if matches!(sub, "remove" | "uninstall") => Some(Screened::Removal),
        "yum" | "dnf" | "zypper" | "apk" | "pacman"
            if matches!(sub, "remove" | "erase" | "autoremove" | "del" | "rm")
                || flags.iter().any(|f| f.starts_with("-R")) =>
        {
            Some(Screened::Removal)
        }
        "rpm" if flags.iter().any(|f| *f == "-e" || *f == "--erase") => Some(Screened::Removal),
        "docker" | "podman"
            if matches!(sub, "rmi")
                || (sub == "image"
                    && args.get(1).is_some_and(|a| matches!(*a, "rm" | "prune"))) =>
        {
            Some(Screened::Removal)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_requests_are_answered_use_ud_root() {
        for c in [
            "sudo apt-get install demo-agent",
            "/usr/bin/sudo -n true",
            "su -c 'apt-get upgrade'",
            "doas apt-get upgrade",
            "pkexec apt-get upgrade",
            "run0 systemctl restart demo",
            "true && sudo true",
            "echo x | sudo tee /etc/demo",
            "LANG=C sudo true",
            "env FOO=1 sudo true",
            "nohup sudo true &",
            "timeout 10 sudo true",
            "sh -c 'sudo true'",
            "bash -lc \"sudo true\"",
            "(cd /tmp; sudo true)",
            "$(sudo true)",
            "`sudo true`",
            "sudo reboot",
        ] {
            assert_eq!(host_command(c), Some(Screened::UseRoot), "{c}");
        }
    }

    #[test]
    fn reboots_and_removals_are_not_available() {
        for c in [
            "reboot",
            "/sbin/shutdown -r now",
            "poweroff",
            "halt",
            "systemctl reboot",
            "systemctl --no-wall poweroff",
            "loginctl reboot",
            "init 6",
            "sh -c reboot",
            // Owner decision 54: every sleep verb of systemd 257's
            // `systemctl`.
            "systemctl sleep",
            "systemctl suspend",
            "systemctl hibernate",
            "systemctl hybrid-sleep",
            "systemctl suspend-then-hibernate",
            "systemctl -i suspend-then-hibernate",
        ] {
            assert_eq!(host_command(c), Some(Screened::Reboot), "{c}");
        }
        for c in [
            "apt-get remove demo-agent",
            "apt-get -y purge demo-agent",
            "apt autoremove",
            "dpkg -r demo-agent",
            "dpkg -P demo-agent",
            "dpkg --purge demo-agent",
            "npm uninstall -g demo-cli",
            "npm rm -g demo-cli",
            "pip uninstall -y demo",
            "pip3 uninstall demo",
            "python3 -m pip uninstall demo",
            "brew uninstall demo",
            "dnf remove demo",
            "rpm -e demo",
            "docker rmi demo:1",
            "docker image rm demo:1",
            "true; apt-get remove demo",
        ] {
            assert_eq!(host_command(c), Some(Screened::Removal), "{c}");
        }
        assert!(Screened::Reboot.needs_approval());
        assert!(Screened::Removal.needs_approval());
        assert!(!Screened::UseRoot.needs_approval());
    }

    #[test]
    fn the_account_helper_is_the_desks_alone() {
        assert_eq!(
            crate::account_copy::HELPER_PATH.rsplit('/').next(),
            Some(DESK_TOOL)
        );
        for c in [
            "/usr/local/libexec/update-desk/ud-xfer < req",
            "env A=1 ud-xfer",
            "sh -c 'ud-xfer'",
        ] {
            assert_eq!(host_command(c), Some(Screened::DeskTool), "{c}");
        }
        assert!(!Screened::DeskTool.needs_approval());
    }

    #[test]
    fn ordinary_commands_pass() {
        for c in [
            "npm install -g demo-cli@1.3.0",
            "demo-agent --version",
            "systemctl --user restart demo",
            "systemctl --user status demo",
            "apt-cache policy demo-agent",
            "dpkg -l demo-agent",
            "dpkg-query -W demo-agent",
            "grep sudo /home/demo/notes.txt",
            "echo sudoku",
            "ls /usr/bin/sudoedit-like",
            "pip install --upgrade demo",
            "brew upgrade demo",
            "journalctl --user -u demo -n 50",
            "cat /var/log/demo/reboot-notes.log",
            "docker compose pull",
            // The shell's `sleep` is not `systemctl sleep`.
            "sleep 5",
            "systemctl --user restart demo; sleep 5",
            "systemctl --user restart demo && sleep 5 && systemctl --user status demo",
            "timeout 30 sleep 1",
            "",
        ] {
            assert_eq!(host_command(c), None, "{c}");
        }
    }
}
