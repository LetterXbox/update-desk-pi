//! The supported host profile of Task 28b Part 2 (PLAN Task 28b Part 2,
//! *The profile*; reviews P288 §5 and P290): a versioned table, compiled
//! into the desk and the wrapper alike, so the two cannot drift.
//!
//! It holds the profile's identity (name, version and its two families),
//! the resource classes of the protected-asset inventory, and decision 69's
//! listed groups and sockets. Anything the profile does not name refuses:
//! "It must not silently discover additional mechanisms and then claim
//! general privilege analysis" (P288 §5).
//!
//! **Placeholders until Batch 2 is assembled** (PLAN Task 28b Part 2). The
//! fixtures captured in VM-0 are in [`crate::fixtures`]: PAM, NSS, SSH,
//! systemd and polkit since Batch 2 Part A. The socket paths (Batch 2.7)
//! are still [`Captured::Pending`], and so is [`fixtures`], which says
//! whether the whole set is in place: until the wrapper's check is
//! assembled and answers (Batch 2 Part B), no check under this profile can
//! pass.

/// The profile's name (**designer's call**, PLAN Task 28b Part 2).
pub const NAME: &str = "debian13-stock";

/// The profile's version.
pub const VERSION: u32 = 1;

/// A family of the profile: one of the two Debian 13 baselines it is
/// captured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Cloud,
    Netinst,
}

impl Family {
    pub const ALL: [Family; 2] = [Family::Cloud, Family::Netinst];

    pub fn as_str(self) -> &'static str {
        match self {
            Family::Cloud => "cloud",
            Family::Netinst => "netinst",
        }
    }

    pub fn parse(s: &str) -> Option<Family> {
        Family::ALL.into_iter().find(|f| f.as_str() == s)
    }
}

/// The family of a supported profile `name`, `version` and `family`, or
/// `None` for anything else (an unknown profile, another version or
/// family).
pub fn supported(name: &str, version: u32, family: &str) -> Option<Family> {
    (name == NAME && version == VERSION)
        .then(|| Family::parse(family))
        .flatten()
}

/// The marker packages that pick a host's **candidate** family (PLAN Task
/// 28b Part 2 Batch 2; coordinator's ruling 1, a **designer's call** for
/// review): `polkitd` for `cloud`; `libnss-systemd`, `libpam-wtmpdb`,
/// `dbus-user-session` and `cron` for `netinst`. Only the installed set
/// counts, never a version, so a security update does not refuse a host.
pub const CLOUD_MARKERS: [&str; 1] = ["polkitd"];
pub const NETINST_MARKERS: [&str; 4] = [
    "libnss-systemd",
    "libpam-wtmpdb",
    "dbus-user-session",
    "cron",
];

/// The candidate family of a host whose installed packages (dpkg's
/// *install ok installed*) are `installed`: every marker of one family and
/// none of the other's. Mixed or missing markers give `None`
/// (unsupported). A candidate is supported only if every recogniser then
/// matches that family's fixtures.
pub fn candidate_family<'a>(installed: impl IntoIterator<Item = &'a str>) -> Option<Family> {
    let set: std::collections::BTreeSet<&str> = installed.into_iter().collect();
    let cloud = CLOUD_MARKERS.iter().filter(|m| set.contains(*m)).count();
    let netinst = NETINST_MARKERS.iter().filter(|m| set.contains(*m)).count();
    match (cloud, netinst) {
        (1, 0) => Some(Family::Cloud),
        (0, 4) => Some(Family::Netinst),
        _ => None,
    }
}

/// The product's SSH drop-in for Pi (PLAN C5; VM-0's `Match User` form;
/// the name is a **designer's call**: VM-0 passed `10-` and `90-` alike,
/// and E3 confirms the final name).
pub const PRODUCT_SSH_DROPIN: &str = "/etc/ssh/sshd_config.d/90-update-desk.conf";
/// The directory of Pi's product key file (P293-C1): root's, 0755.
pub const PI_KEY_DIR: &str = "/etc/ssh/update-desk";

/// Pi's product key file, root's, 0644: `authorized_keys.<pi>`.
pub fn pi_key_file(pi: &str) -> String {
    format!("{PI_KEY_DIR}/authorized_keys.{pi}")
}

/// The product's polkit denial rule (P299-C1, **designer's call**): its
/// basename sorts before every other rule file's.
pub const PRODUCT_POLKIT_RULE: &str = "/etc/polkit-1/rules.d/00-update-desk-pi.rules";

/// The protected-asset inventory's resource classes (PLAN *Rules by
/// resource class*, P291-C3): each inventory entry names its class, and
/// each class has its own rule (Batch 2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceClass {
    /// The wrapper, its configuration and state, the transition record,
    /// the sudoers drop-in, the product SSH and polkit files, Pi's product
    /// key file.
    InstalledFile,
    /// Part 1's sealed layout, with its own check.
    ControlHome,
    /// Persistent masks of the control instances: links to `/dev/null`.
    PersistentMask,
    /// systemd's and logind's stock runtime directories under `/run`.
    RuntimeInfrastructure,
    /// The cron and `at` spools.
    Spool,
    /// The usrmerge and shell link chains.
    FilesystemAlias,
    /// `/etc/passwd`, `/etc/group`, `/etc/nsswitch.conf`, PAM, SSH, the
    /// sudo policy, unit files and polkit rules.
    AccountPolicy,
    /// The request key, the request state, the transition record,
    /// `/etc/shadow`, `/etc/gshadow` and sudo's timestamp state.
    Secret,
}

impl ResourceClass {
    pub const ALL: [ResourceClass; 8] = [
        ResourceClass::InstalledFile,
        ResourceClass::ControlHome,
        ResourceClass::PersistentMask,
        ResourceClass::RuntimeInfrastructure,
        ResourceClass::Spool,
        ResourceClass::FilesystemAlias,
        ResourceClass::AccountPolicy,
        ResourceClass::Secret,
    ];
}

/// The GID of `root`, which decision 69 lists by number too.
pub const ROOT_GID: u32 = 0;

/// Decision 69's listed groups (P288 §5): effective membership, primary or
/// supplementary, of any of these, where the host defines it, makes an
/// enrolled identity watch-only. `podman` stands for P288's "rootful
/// `podman`". This is "a conservative admission policy, not proof that
/// every such membership currently yields root."
pub const LISTED_GROUPS: [&str; 10] = [
    "root",
    "disk",
    "staff",
    "shadow",
    "docker",
    "podman",
    "containerd",
    "lxd",
    "incus",
    "libvirt",
];

/// A value VM-0 captures (PLAN Task 28b Part 2, VM-0). `Pending` has no
/// value, so nothing that needs it can pass; Batch 2 replaces each with
/// the captured form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured<T> {
    Pending,
    Known(T),
}

impl<T> Captured<T> {
    /// The captured value, or `None` while it is pending.
    pub fn known(self) -> Option<T> {
        match self {
            Captured::Pending => None,
            Captured::Known(v) => Some(v),
        }
    }
}

/// Decision 69's listed sockets (P288 §5): the daemons whose canonical
/// socket a checked identity must not reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ListedSocket {
    Docker,
    Podman,
    Containerd,
    Lxd,
    Incus,
    Libvirt,
}

impl ListedSocket {
    pub const ALL: [ListedSocket; 6] = [
        ListedSocket::Docker,
        ListedSocket::Podman,
        ListedSocket::Containerd,
        ListedSocket::Lxd,
        ListedSocket::Incus,
        ListedSocket::Libvirt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ListedSocket::Docker => "docker",
            ListedSocket::Podman => "podman",
            ListedSocket::Containerd => "containerd",
            ListedSocket::Lxd => "lxd",
            ListedSocket::Incus => "incus",
            ListedSocket::Libvirt => "libvirt",
        }
    }

    /// Its canonical socket path: a profile constant established in VM-0
    /// ("Missing sockets do not establish absence of alternate
    /// endpoints"). **Pending until VM-0** (Batch 2).
    pub fn path(self) -> Captured<&'static str> {
        Captured::Pending
    }
}

/// Whether every fixture the profile needs is in place. **Pending until
/// Batch 2 Part B** (the sockets, sudo, the inventory, the processes and
/// the aliases, and the wrapper's assembled check), so no check under this
/// profile can pass yet.
pub fn fixtures() -> Captured<()> {
    Captured::Pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_names_itself_and_refuses_everything_else() {
        assert_eq!(supported("debian13-stock", 1, "cloud"), Some(Family::Cloud));
        assert_eq!(
            supported("debian13-stock", 1, "netinst"),
            Some(Family::Netinst)
        );
        for (n, v, f) in [
            ("debian13-stock", 2, "cloud"),
            ("debian13-stock", 0, "cloud"),
            ("debian12-stock", 1, "cloud"),
            ("debian13-stock", 1, "desktop"),
            ("debian13-stock", 1, "Cloud"),
            ("", 1, ""),
        ] {
            assert_eq!(supported(n, v, f), None, "{n} {v} {f}");
        }
        assert_eq!(LISTED_GROUPS.len(), 10);
        assert!(LISTED_GROUPS.contains(&"docker"));
        assert_eq!(ResourceClass::ALL.len(), 8);
    }

    /// Until VM-0, no socket path or fixture is known, so nothing that
    /// needs one can pass.
    #[test]
    fn captured_values_are_pending_until_vm0() {
        for s in ListedSocket::ALL {
            assert_eq!(s.path(), Captured::Pending, "{}", s.as_str());
            assert_eq!(s.path().known(), None);
        }
        assert_eq!(fixtures().known(), None);
        assert_eq!(Captured::Known(3).known(), Some(3));
    }

    /// The candidate family comes from the marker packages alone: every
    /// marker of one family and none of the other's (coordinator's ruling
    /// 1). Versions play no part, so they are not even passed.
    #[test]
    fn family_is_chosen_by_marker_packages_only() {
        let base = ["openssh-server", "systemd", "sudo", "libpam-modules"];
        let with = |extra: &[&'static str]| -> Vec<&'static str> {
            base.iter().chain(extra).copied().collect()
        };
        assert_eq!(candidate_family(with(&["polkitd"])), Some(Family::Cloud));
        assert_eq!(
            candidate_family(with(&NETINST_MARKERS)),
            Some(Family::Netinst)
        );
        // Missing markers, mixed markers and a partial netinst set.
        assert_eq!(candidate_family(with(&[])), None);
        assert_eq!(candidate_family(with(&["polkitd", "libnss-systemd"])), None);
        assert_eq!(
            candidate_family(with(&["libnss-systemd", "libpam-wtmpdb", "cron"])),
            None
        );
        let mut all = with(&NETINST_MARKERS);
        all.push("polkitd");
        assert_eq!(candidate_family(all), None);
        assert_eq!(
            pi_key_file("update-desk-pi"),
            "/etc/ssh/update-desk/authorized_keys.update-desk-pi"
        );
    }
}
