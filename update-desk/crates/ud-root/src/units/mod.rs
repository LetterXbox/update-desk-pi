//! The unit check of DESIGN 14.4 *Units an apt change brings in*, run by
//! the wrapper as root (PLAN Task 27 Part C1). Part C2's apt verbs call
//! [`unit_check`] before anything is installed, and [`live_check`] after
//! the package step.
//!
//! **Why file by file.** apt unpacks and configures packages one by one, so
//! a unit can be live with some of its files new and others old or absent.
//! The check therefore judges **every file on its own**: every file that
//! any version (installed or downloaded) of an effect-set package ships on
//! an affected unit's search path, and every file of that path now on disk,
//! whoever owns it. Because each file is safe alone, every mix of them is,
//! whatever order apt uses, and neither precedence nor overriding matters:
//! a protective override never counts.
//!
//! **The affected set** ([`check`]) starts from the unit names the
//! packages' files define or extend (unit files, `.d/` drop-ins,
//! `.wants/`, `.requires/` and `.upholds/` entries, in any version,
//! including files a version removes), and grows, until nothing changes,
//! by:
//! - every unit on disk whose drop-in names ([`names::dropin_names`]: the
//!   unit, its template, its dash-prefix parents, its type) include an
//!   affected name, so a template, prefix or type-wide change reaches every
//!   unit it applies to;
//! - every instance on disk of an affected template, also through the
//!   instance-bearing names of its dash-prefix parents;
//! - aliases both ways: symbolic links in the unit directories and in the
//!   packages, and `[Install] Alias=` (read from exempt files too, and
//!   from every shutdown unit file on disk, before the closure);
//! - the targets of wildcard dependencies: `foo@%i.service` read for any
//!   instance makes the template `foo@.service` affected; any other
//!   wildcard (`dev-%i.device`) makes its whole type affected.
//!
//! **The layout first** ([`layout`]): the search path must hold only
//! regular files, real directories, masks and one-hop alias or enablement
//! links, so the check follows no other link; anything else refuses.
//!
//! **What makes a file unsafe** ([`check`]): one of the four actions set to
//! anything but `none` or empty; a dependency on a reboot target or on a
//! shutdown or special-boot unit under any of its names (never exempt as a
//! dependency, DESIGN 14.13); for a drop-in of an exempt shutdown unit, any
//! dependency at all; a dependency on a unit outside the affected set that
//! `systemctl show` does not show safe ([`show`]); and a file the parser
//! cannot read completely ([`parse`]). A package of the effect set that
//! ships a systemd generator refuses the set, except `systemd` itself
//! (DESIGN 14.13's bounded rule). The unit files of the shutdown and
//! special-boot units are exempt when they are `systemd`'s and unmodified:
//! on disk, the canonical path is in `systemd`'s `md5sums` with the same
//! MD5; in a downloaded package, it is the `systemd` package's own file.
//! Their drop-ins are still checked.
//!
//! **Honest limits** (DESIGN 14.4): the guarantee rests on the parser
//! reading each directive as systemd does and on the search path matching
//! systemd's. Dependencies systemd adds by itself (default dependencies,
//! the slice tree, `Type=dbus`, `RequiresMountsFor=`, devices of `What=`)
//! are not derived from files; they name systemd's infrastructure units,
//! and [`live_check`] reads them through `systemctl show`. A file another
//! process writes between the check and the installation is outside it.

use ud_root_proto::Refusal;

use crate::Fail;

mod check;
pub(crate) mod dpkg;
pub(crate) mod layout;
pub(crate) mod md5;
pub(crate) mod names;
pub(crate) mod parse;
pub(crate) mod resolve;
pub(crate) mod run;
pub(crate) mod show;
pub(crate) mod tar;

pub use check::{Checked, Downloaded, unit_check};
pub use show::{LiveChecked, live_check};

/// The system manager's unit search path (**designer's call**): what
/// `systemd-analyze unit-paths` lists for systemd 257, plus
/// `/lib/systemd/system`, which split-`/usr` builds (Debian before 13)
/// searched and which a merged-`/usr` host links to `/usr/lib`. The check
/// is a union over files, so the order does not matter and a directory
/// more is only stricter. The user managers' paths are out of scope: a user
/// manager accepts only `none`, `exit` and `exit-force` as actions
/// (systemd.unit(5)), so a user unit cannot reboot the host.
pub const SEARCH_PATH: [&str; 13] = [
    "/etc/systemd/system.control",
    "/run/systemd/system.control",
    "/run/systemd/transient",
    "/run/systemd/generator.early",
    "/etc/systemd/system",
    "/etc/systemd/system.attached",
    "/run/systemd/system",
    "/run/systemd/system.attached",
    "/run/systemd/generator",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/lib/systemd/system",
    "/run/systemd/generator.late",
];

/// Where systemd looks for the system manager's generators
/// (`generator_binary_paths`), and `/lib`'s for split `/usr`. Environment
/// and user generators are out of scope: they write no system units.
pub const GENERATOR_PATH: [&str; 5] = [
    "/run/systemd/system-generators",
    "/etc/systemd/system-generators",
    "/usr/local/lib/systemd/system-generators",
    "/usr/lib/systemd/system-generators",
    "/lib/systemd/system-generators",
];

/// What generators write, which the live check reads (DESIGN 14.13).
pub const GENERATED_PATH: [&str; 3] = [
    "/run/systemd/generator.early",
    "/run/systemd/generator",
    "/run/systemd/generator.late",
];

/// The package whose shutdown units and generators the bounded rules of
/// DESIGN 14.13 cover.
pub(crate) const SYSTEMD_PACKAGE: &str = "systemd";

/// Where a refused file or fact came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file now on disk.
    Disk,
    /// A file of the named package's downloaded version.
    Candidate(String),
    /// The named package as dpkg knows it, or a file its installed version
    /// lists.
    Package(String),
    /// What `systemctl` reports, or a fixed executable.
    System,
}

/// A refusal of the unit check: a fixed code, the path it is about (a unit
/// file, drop-in, entry, package file or fixed executable), and where that
/// came from. No file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitRefusal {
    pub code: Refusal,
    pub path: Option<String>,
    pub source: Source,
}

impl UnitRefusal {
    pub(crate) fn new(code: Refusal, path: Option<String>, source: Source) -> UnitRefusal {
        UnitRefusal { code, path, source }
    }
}

impl From<UnitRefusal> for Fail {
    fn from(r: UnitRefusal) -> Fail {
        match r.path {
            Some(p) => Fail::at(r.code, &p),
            None => Fail::new(r.code),
        }
    }
}

/// A fixed executable, checked as Part B checks its own.
pub(crate) fn trusted_exec(path: &str) -> Result<(), UnitRefusal> {
    crate::checks::trusted(path, crate::checks::Want::Executable, Refusal::InsecurePath)
        .map_err(|_| UnitRefusal::new(Refusal::InsecurePath, Some(path.to_owned()), Source::System))
}

/// The suffixes of a unit's directories.
pub(crate) const DROPIN_SUFFIX: &str = ".d";
pub(crate) const DEP_SUFFIXES: [&str; 3] = [".wants", ".requires", ".upholds"];

/// A name a directory can belong to: a unit, template, dash-prefix name or
/// type.
pub(crate) fn owner_ok(s: &str) -> bool {
    names::is_type_name(s) || names::Name::parse(s).is_some()
}

/// A path's place on the search path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// `<dir>/<unit>`.
    UnitFile { dir: &'static str, name: String },
    /// `<dir>/<owner>.d/<file>.conf`.
    DropIn { dir: &'static str, owner: String },
    /// `<dir>/<owner>.wants/<unit>` (or `.requires`, `.upholds`).
    DepEntry {
        dir: &'static str,
        owner: String,
        target: String,
    },
    /// `<dir>/<owner>.d` and the like, as a directory.
    OwnerDir { owner: String },
    /// Anywhere under a generator directory.
    Generator,
    /// Something systemd does not read as a unit's.
    Other,
}

/// Where `path` (absolute, normalised) lies.
pub(crate) fn place(path: &str) -> Place {
    for g in GENERATOR_PATH {
        if path
            .strip_prefix(g)
            .is_some_and(|r| r.len() > 1 && r.starts_with('/'))
        {
            return Place::Generator;
        }
    }
    for dir in SEARCH_PATH {
        let Some(rest) = path.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) else {
            continue;
        };
        let parts: Vec<&str> = rest.split('/').collect();
        return match parts[..] {
            [c] if names::Name::parse(c).is_some() => Place::UnitFile {
                dir,
                name: c.to_owned(),
            },
            [c] => match owner_of_dir(c) {
                Some(o) => Place::OwnerDir { owner: o },
                None => Place::Other,
            },
            [c, f] => match (c.strip_suffix(DROPIN_SUFFIX), owner_of_dep_dir(c)) {
                (Some(o), _) if owner_ok(o) && f.ends_with(".conf") => Place::DropIn {
                    dir,
                    owner: o.to_owned(),
                },
                (_, Some(o)) if names::Name::parse(f).is_some() => Place::DepEntry {
                    dir,
                    owner: o,
                    target: f.to_owned(),
                },
                _ => Place::Other,
            },
            _ => Place::Other,
        };
    }
    Place::Other
}

/// The owner of `<owner>.d`, `<owner>.wants`, `.requires` or `.upholds`.
pub(crate) fn owner_of_dir(c: &str) -> Option<String> {
    c.strip_suffix(DROPIN_SUFFIX)
        .filter(|o| owner_ok(o))
        .map(str::to_owned)
        .or_else(|| owner_of_dep_dir(c))
}

fn owner_of_dep_dir(c: &str) -> Option<String> {
    DEP_SUFFIXES
        .iter()
        .find_map(|s| c.strip_suffix(s))
        .filter(|o| owner_ok(o))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_on_the_search_path() {
        assert_eq!(
            place("/usr/lib/systemd/system/demo.service"),
            Place::UnitFile {
                dir: "/usr/lib/systemd/system",
                name: "demo.service".into()
            }
        );
        assert_eq!(
            place("/lib/systemd/system/demo@.service"),
            Place::UnitFile {
                dir: "/lib/systemd/system",
                name: "demo@.service".into()
            }
        );
        assert_eq!(
            place("/etc/systemd/system/demo.service.d/x.conf"),
            Place::DropIn {
                dir: "/etc/systemd/system",
                owner: "demo.service".into()
            }
        );
        assert_eq!(
            place("/etc/systemd/system/service.d/x.conf"),
            Place::DropIn {
                dir: "/etc/systemd/system",
                owner: "service".into()
            }
        );
        assert_eq!(
            place("/usr/lib/systemd/system/multi-user.target.wants/demo.service"),
            Place::DepEntry {
                dir: "/usr/lib/systemd/system",
                owner: "multi-user.target".into(),
                target: "demo.service".into()
            }
        );
        assert_eq!(
            place("/usr/lib/systemd/system/demo.service.d"),
            Place::OwnerDir {
                owner: "demo.service".into()
            }
        );
        assert_eq!(
            place("/usr/lib/systemd/system-generators/demo"),
            Place::Generator
        );
        for other in [
            "/usr/lib/systemd/system",
            "/usr/lib/systemd/system-generators",
            "/usr/lib/systemd/system/README",
            "/usr/lib/systemd/system/demo.service.d/x.txt",
            "/usr/lib/systemd/system/demo.service.d/a/b.conf",
            "/usr/lib/systemd/user/demo.service",
            "/usr/lib/systemd/system-preset/90-demo.preset",
            "/usr/bin/demo",
        ] {
            assert_eq!(place(other), Place::Other, "{other}");
        }
    }
}
