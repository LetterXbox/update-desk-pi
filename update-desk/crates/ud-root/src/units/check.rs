//! The file-by-file unit check before installation (DESIGN 14.4; see the
//! module root for the rules).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};

use ud_root_proto::grammar::{deb_package_ok, deb_version_ok};
use ud_root_proto::message::MAX_EFFECTS;
use ud_root_proto::{Effect, REBOOT_TARGETS, Refusal, SYSTEMD_SPECIAL_UNITS};

use super::layout::{Layout, Overrides, Position, at_or_above, one_hop, statoverrides};
use super::names::{self, Dep, Name, Scope};
use super::parse::{self, KeyKind};
use super::resolve::{self, Lander, Verdict};
use super::tar::{Data, Entry, Keep, Kind};
use super::{
    DEP_SUFFIXES, DROPIN_SUFFIX, GENERATOR_PATH, Place, SEARCH_PATH, SYSTEMD_PACKAGE, Source,
    UnitRefusal, dpkg, md5, owner_of_dir, place, show, trusted_exec,
};

/// Caps (**designer's calls**): entries of one unit directory, affected
/// units and templates, and rounds of the closure.
const MAX_DIR_ENTRIES: usize = 65_536;
const MAX_MEMBERS: usize = 16_384;
const MAX_ROUNDS: usize = 64;

/// A downloaded package: `--download-only` put the effect set's candidate
/// `version` of `package` at `path` (Part C2 passes the files apt fetched
/// into its archive cache; each must be root-owned and writable by no one
/// else, as [`crate::checks::trusted`] checks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub package: String,
    pub version: String,
    pub path: String,
}

/// A passed check: the affected units (and templates), for the live check
/// after the package step; how many files were judged; how many units
/// outside the set `systemctl show` read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub units: Vec<String>,
    pub files: usize,
    pub shown: usize,
}

fn refuse(code: Refusal, path: Option<&str>, source: &Source) -> UnitRefusal {
    UnitRefusal::new(code, path.map(str::to_owned), source.clone())
}

fn limit() -> UnitRefusal {
    UnitRefusal::new(Refusal::UnitCheckLimit, None, Source::System)
}

// --- disk ---

/// A directory entry, not followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ent {
    File,
    Dir,
    Link(String),
    Other,
}

/// One search directory's top-level entries.
pub(crate) struct Listing {
    pub dir: &'static str,
    pub entries: BTreeMap<String, Ent>,
}

/// The search path as it is on disk: each directory listed once (a
/// directory reached twice, such as `/lib/systemd/system` through a
/// merged-`/usr` link, is listed under its first name), and the unit
/// directories below them listed on demand.
pub(crate) struct Disk {
    pub dirs: Vec<Listing>,
    subs: BTreeMap<String, Vec<String>>,
}

pub(crate) fn list_dir(path: &str) -> Result<Option<Vec<(String, Ent)>>, UnitRefusal> {
    let rd = match std::fs::read_dir(path) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ENOTDIR) => return Ok(None),
        Err(_) => return Err(refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk)),
    };
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|_| refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk))?;
        if out.len() >= MAX_DIR_ENTRIES {
            return Err(limit());
        }
        let Ok(name) = e.file_name().into_string() else {
            // Not UTF-8: no unit name, and no `.conf` this check could
            // name; refused rather than skipped.
            return Err(refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk));
        };
        let ft = e
            .file_type()
            .map_err(|_| refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk))?;
        let ent = if ft.is_symlink() {
            let t = std::fs::read_link(e.path())
                .map_err(|_| refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk))?;
            Ent::Link(t.to_string_lossy().into_owned())
        } else if ft.is_dir() {
            Ent::Dir
        } else if ft.is_file() {
            Ent::File
        } else {
            Ent::Other
        };
        out.push((name, ent));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(out))
}

impl Disk {
    pub(crate) fn load(dirs: &[&'static str]) -> Result<Disk, UnitRefusal> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for &dir in dirs {
            let Ok(canon) = std::fs::canonicalize(dir) else {
                continue;
            };
            if !seen.insert(canon) {
                continue;
            }
            if let Some(entries) = list_dir(dir)? {
                out.push(Listing {
                    dir,
                    entries: entries.into_iter().collect(),
                });
            }
        }
        Ok(Disk {
            dirs: out,
            subs: BTreeMap::new(),
        })
    }

    /// The names in `<dir>/<sub>`, following a link to a directory; none if
    /// it is absent or not a directory.
    pub(crate) fn sub(&mut self, dir: &str, sub: &str) -> Result<Vec<String>, UnitRefusal> {
        let path = format!("{dir}/{sub}");
        if let Some(v) = self.subs.get(&path) {
            return Ok(v.clone());
        }
        let v: Vec<String> = list_dir(&path)?
            .unwrap_or_default()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        self.subs.insert(path, v.clone());
        Ok(v)
    }
}

/// A unit file or drop-in as systemd reads it: through symbolic links.
pub(crate) enum DiskFile {
    /// No file, or a dangling link: nothing systemd loads.
    Absent,
    /// A link to `/dev/null` or an empty file: masked.
    Mask,
    Bytes(Vec<u8>),
}

/// Reads `path` following links, without blocking on a FIFO: a regular
/// file of at most [`parse::MAX_FILE`] bytes, `/dev/null`, or nothing;
/// anything else cannot be read completely.
pub(crate) fn read_disk_file(path: &str) -> Result<DiskFile, UnitRefusal> {
    let bad = || refuse(Refusal::UnitUnreadable, Some(path), &Source::Disk);
    let f = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DiskFile::Absent),
        Err(_) => return Err(bad()),
    };
    let m = f.metadata().map_err(|_| bad())?;
    if m.file_type().is_char_device() {
        let null = std::fs::metadata("/dev/null").map_err(|_| bad())?;
        return if m.rdev() == null.rdev() {
            Ok(DiskFile::Mask)
        } else {
            Err(bad())
        };
    }
    if !m.file_type().is_file() {
        return Err(bad());
    }
    let mut v = Vec::new();
    f.take(parse::MAX_FILE as u64 + 1)
        .read_to_end(&mut v)
        .map_err(|_| bad())?;
    if v.len() > parse::MAX_FILE {
        return Err(bad());
    }
    Ok(if v.is_empty() {
        DiskFile::Mask
    } else {
        DiskFile::Bytes(v)
    })
}

// --- the exemption (DESIGN 14.13) ---

fn special_path(p: &str) -> bool {
    p.rsplit('/')
        .next()
        .is_some_and(|b| SYSTEMD_SPECIAL_UNITS.contains(&b))
}

/// The `md5sums` of the installed `systemd` package for its shutdown and
/// special-boot unit files, by canonical path, read once.
pub(crate) struct Exempt {
    layout: Layout,
    sums: Option<Vec<(String, String)>>,
    own_files: Option<BTreeSet<String>>,
    diverted: BTreeSet<String>,
    overrides: Option<Overrides>,
}

impl Exempt {
    pub(crate) fn new(layout: Layout) -> Exempt {
        Exempt {
            layout,
            sums: None,
            own_files: None,
            diverted: BTreeSet::new(),
            overrides: None,
        }
    }

    fn sums(&mut self) -> Result<&[(String, String)], UnitRefusal> {
        if self.sums.is_none() {
            let mut v = Vec::new();
            if dpkg::status(SYSTEMD_PACKAGE)?.is_some_and(|s| s.installed()) {
                for (sum, path) in dpkg::md5sums(SYSTEMD_PACKAGE, special_path)? {
                    v.push((self.layout.canon(&path), sum));
                }
            }
            self.sums = Some(v);
        }
        Ok(self.sums.as_deref().unwrap_or_default())
    }

    fn ownership(&mut self) -> Result<(), UnitRefusal> {
        if self.own_files.is_none() {
            let files = if dpkg::status(SYSTEMD_PACKAGE)?.is_some_and(|s| s.has_files()) {
                dpkg::own_files(SYSTEMD_PACKAGE)?
            } else {
                dpkg::OwnFiles::default()
            };
            self.diverted = files
                .diverted
                .iter()
                .chain(dpkg::diverted_paths()?.iter())
                .map(|p| self.layout.canon(p))
                .collect();
            self.own_files = Some(files.paths.iter().map(|p| self.layout.canon(p)).collect());
        }
        Ok(())
    }

    /// Both installed and candidate attribution require undiverted paths
    /// without pending statoverrides, including both supporting unit files.
    fn proof_paths(&mut self, paths: &[String]) -> Result<bool, UnitRefusal> {
        self.ownership()?;
        if self.overrides.is_none() {
            self.overrides = Some(statoverrides()?);
        }
        let overrides = self.overrides.as_ref().expect("loaded above");
        Ok(paths
            .iter()
            .all(|p| !self.diverted.contains(p) && !overrides.names_path(p)))
    }

    /// Installed vendor link of a decision-44 target. dpkg does not hash
    /// symlink text: require the exact standard relative link, systemd's own
    /// file-list membership, and matching hashes for both parent and target.
    /// An /etc entry, unowned link or changed/missing payload is not exempt.
    pub(crate) fn dep_entry(&mut self, path: &str) -> Result<bool, UnitRefusal> {
        let Ok(link) = std::fs::read_link(path) else {
            return Ok(false);
        };
        let Some((owner, target)) = self
            .layout
            .special_boot_dependency(path, &link.to_string_lossy())
        else {
            return Ok(false);
        };
        // Layout::precondition is not run by every caller (notably live).
        // Enforce the structural proof here, before trusting lexical paths.
        let Some((directory, _)) = path.rsplit_once('/') else {
            return Ok(false);
        };
        if !std::fs::symlink_metadata(directory).is_ok_and(|m| m.file_type().is_dir())
            || !std::fs::canonicalize(path).is_ok_and(|p| p == std::path::Path::new(&target))
        {
            return Ok(false);
        }
        let paths = [self.layout.canon(path), owner.clone(), target.clone()];
        if !self.proof_paths(&paths)?
            || !owned_by_root(path)
            || !self.disk(&owner)?
            || !self.disk(&target)?
        {
            return Ok(false);
        }
        let own = self.own_files.as_ref().expect("loaded above");
        Ok(paths.iter().all(|p| own.contains(p)))
    }

    /// Whether `path` is one of the shutdown and special-boot units' files
    /// at its canonical place on the search path (a first-level regular
    /// file of a canonical search directory, with its 14.13 name), exactly
    /// as the installed `systemd` package recorded it there. dpkg's paths
    /// are normalised the same way, so `/lib/systemd/system/…` in its list
    /// is the file under `/usr/lib` on a merged-`/usr` host. Nothing is
    /// followed: a link is never exempt (review P151-C5).
    pub(crate) fn disk(&mut self, path: &str) -> Result<bool, UnitRefusal> {
        let path = self.layout.canon(path);
        let at_place = matches!(
            self.layout.position(&path),
            Some((_, Position::Top, ref name)) if SYSTEMD_SPECIAL_UNITS.contains(&name.as_str())
        );
        if !at_place {
            return Ok(false);
        }
        let Some(want) = self
            .sums()?
            .iter()
            .find(|(c, _)| *c == path)
            .map(|(_, s)| s.clone())
        else {
            return Ok(false);
        };
        let Ok(f) = crate::checks::open_regular(&path) else {
            return Ok(false);
        };
        let Ok(Some(bytes)) = crate::checks::read_capped(f, parse::MAX_FILE as u64) else {
            return Ok(false);
        };
        Ok(md5::hex(&bytes) == want)
    }
}

// --- judging one file ---

/// What files say beyond their own safety: dependencies to judge, and
/// aliases.
#[derive(Default)]
pub(crate) struct Found {
    pub deps: Vec<(Dep, Option<String>, Source)>,
    pub aliases: Vec<(String, String)>,
}

/// Judges one parsed file for the unit `owner` it applies to (`scope`):
/// the four actions, and (for a drop-in of an exempt shutdown unit,
/// `strict`) any dependency at all; the dependencies and aliases it names
/// go to `found`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn assess(
    parsed: &[parse::Assignment],
    path: &str,
    source: &Source,
    scope: &Scope,
    owner: &str,
    strict: bool,
    found: &mut Found,
) -> Result<(), UnitRefusal> {
    let unreadable = || refuse(Refusal::UnitUnreadable, Some(path), source);
    for a in parsed {
        match parse::key_kind(&a.key) {
            None => {}
            Some(KeyKind::Action) => {
                if !parse::action_safe(&a.value) {
                    return Err(refuse(Refusal::UnitRebootAction, Some(path), source));
                }
            }
            Some(KeyKind::Dependency) => {
                if strict && !a.value.is_empty() {
                    return Err(refuse(Refusal::UnitSpecialDropIn, Some(path), source));
                }
                for w in parse::words(&a.value).ok_or_else(unreadable)? {
                    let d = names::resolve(w, scope).map_err(|_| unreadable())?;
                    found.deps.push((d, Some(path.to_owned()), source.clone()));
                }
            }
            Some(KeyKind::Alias) => alias_line(a, path, source, scope, owner, found)?,
        }
    }
    Ok(())
}

/// One `Alias=` line: each name joins `owner`'s aliases.
fn alias_line(
    a: &parse::Assignment,
    path: &str,
    source: &Source,
    scope: &Scope,
    owner: &str,
    found: &mut Found,
) -> Result<(), UnitRefusal> {
    let unreadable = || refuse(Refusal::UnitUnreadable, Some(path), source);
    for w in parse::words(&a.value).ok_or_else(unreadable)? {
        let alias = if w.contains('%') {
            match names::resolve(w, scope) {
                Ok(Dep::Exact(n)) => n,
                _ => return Err(unreadable()),
            }
        } else {
            Name::parse(w).ok_or_else(unreadable)?.to_string()
        };
        found.aliases.push((owner.to_owned(), alias));
    }
    Ok(())
}

/// An exempt file (DESIGN 14.13) is not judged for its actions and
/// dependencies, but the aliases it declares are still read: enabling would
/// make them names of a shutdown unit, which no dependency may name
/// (review P150-C2). A file that cannot be read completely refuses.
pub(crate) fn exempt_aliases(
    parsed: &[parse::Assignment],
    path: &str,
    source: &Source,
    scope: &Scope,
    owner: &str,
    found: &mut Found,
) -> Result<(), UnitRefusal> {
    for a in parsed {
        if parse::key_kind(&a.key) == Some(KeyKind::Alias) {
            alias_line(a, path, source, scope, owner, found)?;
        }
    }
    Ok(())
}

/// A dependency entry `<owner>.wants/<target>` read for `scope`: a
/// template target takes the unit's instance (systemd.unit(5)), or stands
/// for every instance.
fn dep_entry(target: &Name, scope: &Scope) -> Dep {
    if target.is_template() {
        if let Scope::Unit(u) = scope
            && u.is_instance()
        {
            return Dep::Exact(
                target
                    .with_instance(u.instance.as_deref().unwrap_or(""))
                    .to_string(),
            );
        }
        return Dep::Instances(target.to_string());
    }
    Dep::Exact(target.to_string())
}

// --- the affected set ---

#[derive(Default)]
struct Members {
    concrete: BTreeSet<String>,
    templates: BTreeSet<String>,
    types: BTreeSet<String>,
}

impl Members {
    fn contains(&self, s: &str) -> bool {
        self.concrete.contains(s) || self.templates.contains(s) || self.types.contains(s)
    }

    fn add(&mut self, s: &str) -> Result<bool, UnitRefusal> {
        if self.contains(s) {
            return Ok(false);
        }
        if self.concrete.len() + self.templates.len() + self.types.len() >= MAX_MEMBERS {
            return Err(limit());
        }
        if names::is_type_name(s) {
            self.types.insert(s.to_owned());
        } else {
            match Name::parse(s) {
                Some(n) if n.is_template() => {
                    self.templates.insert(s.to_owned());
                }
                Some(_) => {
                    self.concrete.insert(s.to_owned());
                }
                None => return Ok(false),
            }
        }
        Ok(true)
    }
}

/// Names linked as aliases, as groups.
#[derive(Default)]
struct Aliases {
    parent: BTreeMap<String, String>,
}

impl Aliases {
    fn root(&self, s: &str) -> String {
        let mut at = s.to_owned();
        while let Some(p) = self.parent.get(&at) {
            if *p == at {
                break;
            }
            at = p.clone();
        }
        at
    }

    /// `true` if `a` and `b` were not yet one group.
    fn join(&mut self, a: &str, b: &str) -> bool {
        for s in [a, b] {
            self.parent
                .entry(s.to_owned())
                .or_insert_with(|| s.to_owned());
        }
        let (ra, rb) = (self.root(a), self.root(b));
        if ra == rb {
            return false;
        }
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        self.parent.insert(hi, lo);
        true
    }

    fn groups(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut g: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for k in self.parent.keys() {
            g.entry(self.root(k)).or_default().insert(k.clone());
        }
        g
    }
}

/// One file of a downloaded version, at its place on the search path.
struct Cand {
    package: String,
    entry: Entry,
    place: Place,
}

struct Engine {
    disk: Disk,
    cands: Vec<Cand>,
    by_owner: BTreeMap<String, Vec<usize>>,
    members: Members,
    aliases: Aliases,
    exempt: Exempt,
    parsed: BTreeMap<String, Result<Vec<parse::Assignment>, parse::Unreadable>>,
    judged: BTreeSet<String>,
}

/// The names the check treats as reboot targets or shutdown and
/// special-boot units: the fixed lists and every alias of them it knows.
fn forbidden_set(groups: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    let mut f: BTreeSet<String> = REBOOT_TARGETS
        .iter()
        .chain(SYSTEMD_SPECIAL_UNITS.iter())
        .map(|s| (*s).to_owned())
        .collect();
    for g in groups.values() {
        if g.iter().any(|n| f.contains(n)) {
            f.extend(g.iter().cloned());
        }
    }
    f
}

fn group_of<'a>(
    groups: &'a BTreeMap<String, BTreeSet<String>>,
    aliases: &Aliases,
    name: &str,
) -> Option<&'a BTreeSet<String>> {
    groups.get(&aliases.root(name)).filter(|g| g.contains(name))
}

impl Engine {
    fn parsed(
        &mut self,
        key: String,
        bytes: &[u8],
    ) -> Result<Vec<parse::Assignment>, parse::Unreadable> {
        self.judged.insert(key.clone());
        self.parsed
            .entry(key)
            .or_insert_with(|| parse::parse(bytes))
            .clone()
    }

    /// Grows the members through aliases and the units on disk until
    /// nothing changes.
    fn discover(&mut self) -> Result<(), UnitRefusal> {
        let mut bases: BTreeSet<String> = BTreeSet::new();
        for l in &self.disk.dirs {
            for name in l.entries.keys() {
                if Name::parse(name).is_some() {
                    bases.insert(name.clone());
                } else if let Some(o) = owner_of_dir(name)
                    && Name::parse(&o).is_some()
                {
                    bases.insert(o);
                }
            }
        }
        let parsed: Vec<(String, Name, Vec<String>)> = bases
            .into_iter()
            .filter_map(|b| {
                let n = Name::parse(&b)?;
                let related = if n.is_template() {
                    names::template_names(&n).0
                } else {
                    names::dropin_names(&n)
                };
                Some((b, n, related))
            })
            .collect();
        loop {
            let mut grew = false;
            for g in self.aliases.groups().values() {
                if g.iter().any(|n| self.members.contains(n)) {
                    for n in g {
                        grew |= self.members.add(n)?;
                    }
                }
            }
            for (b, n, related) in &parsed {
                if !self.members.contains(b) && related.iter().any(|r| self.members.contains(r)) {
                    grew |= self.members.add(b)?;
                }
                if let Some(inst) = n.instance.as_deref().filter(|i| !i.is_empty()) {
                    let templates: Vec<String> = self.members.templates.iter().cloned().collect();
                    for t in templates {
                        let Some(tn) = Name::parse(&t) else { continue };
                        if tn.ty != n.ty {
                            continue;
                        }
                        let (_, bearing) = names::template_names(&tn);
                        if bearing.iter().any(|(p, ty)| *p == n.prefix && *ty == n.ty) {
                            grew |= self.members.add(&tn.with_instance(inst).to_string())?;
                        }
                    }
                }
            }
            if !grew {
                return Ok(());
            }
        }
    }

    /// Judges every file of every member; returns what they name.
    fn evaluate(&mut self) -> Result<Found, UnitRefusal> {
        let groups = self.aliases.groups();
        let mut found = Found::default();
        let members: Vec<String> = self
            .members
            .concrete
            .iter()
            .chain(&self.members.templates)
            .chain(&self.members.types)
            .cloned()
            .collect();
        for m in members {
            let group: BTreeSet<String> = group_of(&groups, &self.aliases, &m)
                .cloned()
                .unwrap_or_else(|| [m.clone()].into());
            if names::is_type_name(&m) {
                self.files(
                    &m,
                    std::slice::from_ref(&m),
                    &BTreeSet::new(),
                    &Scope::Any,
                    false,
                    &mut found,
                )?;
                continue;
            }
            let Some(n) = Name::parse(&m) else { continue };
            let mut dirs: Vec<String> = Vec::new();
            let mut unit_files: BTreeSet<String> = BTreeSet::new();
            for a in &group {
                let Some(an) = Name::parse(a) else { continue };
                if n.is_template() {
                    if an.is_template() {
                        dirs.extend(names::template_names(&an).0);
                        unit_files.insert(a.clone());
                    }
                } else if !an.is_template() {
                    dirs.extend(names::dropin_names(&an));
                    unit_files.insert(a.clone());
                    if let Some(t) = an.template() {
                        unit_files.insert(t.to_string());
                    }
                }
            }
            let mut seen = BTreeSet::new();
            dirs.retain(|d| seen.insert(d.clone()));
            if n.is_template() {
                self.files(&m, &dirs, &unit_files, &Scope::Any, false, &mut found)?;
            } else {
                let strict = group
                    .iter()
                    .any(|a| SYSTEMD_SPECIAL_UNITS.contains(&a.as_str()));
                self.files(
                    &m,
                    &dirs,
                    &unit_files,
                    &Scope::Unit(n.clone()),
                    strict,
                    &mut found,
                )?;
                // A dash-prefix name stands for every unit below it too.
                if n.prefix.ends_with('-') {
                    let generic = names::dropin_names(&n);
                    self.files(
                        &m,
                        &generic,
                        &BTreeSet::new(),
                        &Scope::Any,
                        false,
                        &mut found,
                    )?;
                }
            }
            if let Some(ty) = n.implicit_trigger() {
                let t = Name {
                    ty: ty.to_owned(),
                    ..n.clone()
                };
                let mut add = |d: Dep| found.deps.push((d, None, Source::System));
                if t.is_template() {
                    add(Dep::Instances(t.to_string()));
                } else {
                    add(Dep::Exact(t.to_string()));
                }
                if n.ty == "socket" && !n.is_instance() {
                    let per = Name {
                        instance: Some(String::new()),
                        ..t.clone()
                    };
                    add(Dep::Instances(per.to_string()));
                }
            }
        }
        Ok(found)
    }

    /// Judges the files of `dirs` (drop-ins and dependency entries) and of
    /// `unit_files` (unit files), on disk and in the downloaded versions.
    fn files(
        &mut self,
        owner: &str,
        dirs: &[String],
        unit_files: &BTreeSet<String>,
        scope: &Scope,
        strict: bool,
        found: &mut Found,
    ) -> Result<(), UnitRefusal> {
        let mut todo: Vec<(String, String, Option<String>)> = Vec::new();
        for l in &self.disk.dirs {
            for d in dirs {
                // A unit file that is a link is an alias (its target's file
                // is judged under the target's name, which the alias joins)
                // or a mask; the layout allows no other (review P151).
                if unit_files.contains(d)
                    && matches!(l.entries.get(d), Some(e) if !matches!(e, Ent::Link(_)))
                {
                    todo.push((l.dir.to_owned(), d.clone(), None));
                }
                for suffix in std::iter::once(DROPIN_SUFFIX).chain(DEP_SUFFIXES) {
                    let sub = format!("{d}{suffix}");
                    if matches!(l.entries.get(&sub), Some(Ent::Dir)) {
                        todo.push((l.dir.to_owned(), sub, Some(suffix.to_owned())));
                    }
                }
            }
        }
        for (dir, name, suffix) in todo {
            match suffix.as_deref() {
                None => {
                    let path = format!("{dir}/{name}");
                    if let DiskFile::Bytes(b) = read_disk_file(&path)? {
                        let exempt = self.exempt.disk(&path)?;
                        let p = self.parsed(path.clone(), &b).map_err(|_| {
                            refuse(Refusal::UnitUnreadable, Some(&path), &Source::Disk)
                        })?;
                        if exempt {
                            exempt_aliases(&p, &path, &Source::Disk, scope, owner, found)?;
                        } else {
                            assess(&p, &path, &Source::Disk, scope, owner, false, found)?;
                        }
                    }
                }
                Some(DROPIN_SUFFIX) => {
                    for f in self.disk.sub(&dir, &name)? {
                        if !f.ends_with(".conf") {
                            continue;
                        }
                        let path = format!("{dir}/{name}/{f}");
                        if let DiskFile::Bytes(b) = read_disk_file(&path)? {
                            let p = self.parsed(path.clone(), &b).map_err(|_| {
                                refuse(Refusal::UnitUnreadable, Some(&path), &Source::Disk)
                            })?;
                            assess(&p, &path, &Source::Disk, scope, owner, strict, found)?;
                        } else {
                            self.judged.insert(path);
                        }
                    }
                }
                Some(_) => {
                    for f in self.disk.sub(&dir, &name)? {
                        let Some(t) = Name::parse(&f) else { continue };
                        let path = format!("{dir}/{name}/{f}");
                        self.judged.insert(path.clone());
                        if !self.exempt.dep_entry(&path)? {
                            found
                                .deps
                                .push((dep_entry(&t, scope), Some(path), Source::Disk));
                        }
                    }
                }
            }
        }
        // The downloaded versions' files for the same names.
        let mut idx: Vec<usize> = Vec::new();
        for d in dirs {
            if let Some(v) = self.by_owner.get(d) {
                idx.extend(v.iter().copied());
            }
        }
        idx.sort_unstable();
        idx.dedup();
        for i in idx {
            let (package, path, kind, place) = {
                let c = &self.cands[i];
                (
                    c.package.clone(),
                    c.entry.path.clone(),
                    c.entry.kind,
                    c.place.clone(),
                )
            };
            let source = Source::Candidate(package.clone());
            let data = match &self.cands[i].entry.data {
                Data::Bytes(b) => Some(b.clone()),
                Data::TooLarge => {
                    return Err(refuse(Refusal::UnitUnreadable, Some(&path), &source));
                }
                Data::None => None,
            };
            // Archive paths are unique (the tar reader refuses a path twice).
            let key = format!("candidate:{package}:{path}");
            match place {
                Place::UnitFile { ref name, .. } if unit_files.contains(name) => {
                    let Some(b) = data.filter(|_| kind == Kind::File) else {
                        continue;
                    };
                    if b.is_empty() {
                        self.judged.insert(key);
                        continue;
                    }
                    let p = self
                        .parsed(key, &b)
                        .map_err(|_| refuse(Refusal::UnitUnreadable, Some(&path), &source))?;
                    // DESIGN 14.13: the `systemd` package's own file of a
                    // shutdown or special-boot unit, at its place on the
                    // search path (a candidate unit file is never read
                    // through a link).
                    if package == SYSTEMD_PACKAGE && special_path(&path) {
                        exempt_aliases(&p, &path, &source, scope, owner, found)?;
                    } else {
                        assess(&p, &path, &source, scope, owner, false, found)?;
                    }
                }
                Place::DropIn { .. } => {
                    let Some(b) = data.filter(|_| kind == Kind::File) else {
                        continue;
                    };
                    let p = self
                        .parsed(key, &b)
                        .map_err(|_| refuse(Refusal::UnitUnreadable, Some(&path), &source))?;
                    assess(&p, &path, &source, scope, owner, strict, found)?;
                }
                Place::DepEntry { ref target, .. } => {
                    if self.candidate_dep_exempt(i)? {
                        self.judged.insert(key);
                        continue;
                    }
                    if let Some(t) = Name::parse(target) {
                        self.judged.insert(key);
                        found
                            .deps
                            .push((dep_entry(&t, scope), Some(path.clone()), source));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A candidate's own vendor enablement link is covered only with its
    /// parent and target regular files in that same systemd archive.
    fn candidate_dep_exempt(&mut self, i: usize) -> Result<bool, UnitRefusal> {
        let c = &self.cands[i];
        if c.package != SYSTEMD_PACKAGE || c.entry.kind != Kind::Symlink || !c.entry.root_owned() {
            return Ok(false);
        }
        let Some((owner, target)) = c.entry.link.as_deref().and_then(|link| {
            self.exempt
                .layout
                .special_boot_dependency(&c.entry.path, link)
        }) else {
            return Ok(false);
        };
        if !self
            .exempt
            .proof_paths(&[c.entry.path.clone(), owner.clone(), target.clone()])?
        {
            return Ok(false);
        }
        Ok([owner, target].iter().all(|path| {
            self.cands.iter().any(|f| {
                f.package == SYSTEMD_PACKAGE
                    && f.entry.path == *path
                    && f.entry.kind == Kind::File
                    && f.entry.root_owned()
                    && matches!(&f.entry.data, Data::Bytes(b) if !b.is_empty())
            })
        }))
    }

    fn covered(&self, groups: &BTreeMap<String, BTreeSet<String>>, name: &str) -> bool {
        let Some(n) = Name::parse(name) else {
            return false;
        };
        let alias_member = group_of(groups, &self.aliases, name)
            .is_some_and(|g| g.iter().any(|a| self.members.contains(a)));
        self.members.contains(name)
            || alias_member
            || self.members.types.contains(&n.ty)
            || n.template().is_some_and(|t| {
                let t = t.to_string();
                self.members.templates.contains(&t)
                    || group_of(groups, &self.aliases, &t)
                        .is_some_and(|g| g.iter().any(|a| self.members.templates.contains(a)))
            })
    }
}

fn under_unit_dirs(p: &str) -> bool {
    SEARCH_PATH
        .iter()
        .chain(GENERATOR_PATH.iter())
        .any(|d| p == *d || p.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
}

/// What a package archive's entries are kept for: unit files and drop-ins
/// with their contents, the rest of the unit and generator directories by
/// name, every link on the search path, and anything but a directory at a
/// search directory or one of its ancestors.
fn want(path: &str, kind: Kind) -> Keep {
    // Every link on the search path or at one of its directories'
    // ancestors, whatever its place, for the layout's link rule.
    if (kind == Kind::Symlink && under_unit_dirs(path)) || (kind != Kind::Dir && at_or_above(path))
    {
        return Keep::Name;
    }
    match place(path) {
        Place::UnitFile { .. } | Place::DropIn { .. } if kind == Kind::File => {
            Keep::Content(parse::MAX_FILE)
        }
        Place::Other => Keep::Skip,
        _ => Keep::Name,
    }
}

/// [`want`], and also every link (for where it leads), every entry that
/// lands near the unit directories through a link or cannot be judged
/// (audit W-M3, [`super::resolve`]), and every entry a diversion names
/// (review P247-C4), so each is judged.
fn keep(lander: &mut Lander, diverted: &BTreeSet<String>, path: &str, kind: Kind) -> Keep {
    match want(path, kind) {
        // Every directory too, for its header's owner and mode (review
        // P249-C1).
        Keep::Skip
            if kind == Kind::Symlink
                || kind == Kind::Dir
                || diverted.contains(&crate::unpack::usr(path))
                || lander.judge(path) == Verdict::Refused =>
        {
            Keep::Name
        }
        k => k,
    }
}

/// A directory a downloaded version ships, kept only for its header
/// (review P249-C1): [`want`] skips it, and no diversion names it.
fn header_only(e: &Entry, diverted: &BTreeSet<String>) -> bool {
    e.kind == Kind::Dir
        && want(&e.path, Kind::Dir) == Keep::Skip
        && !diverted.contains(&crate::unpack::usr(&e.path))
}

/// Audit W-M3: a downloaded entry that lands on, below or above the unit
/// directories through a link other than merged `/usr`'s, that cannot be
/// judged, a hard link whose target does, or a link outside them that
/// leads there and is not already on disk.
fn lands_elsewhere(lander: &mut Lander, e: &Entry) -> bool {
    let link = e.link.as_deref().unwrap_or_default();
    lander.judge(&e.path) == Verdict::Refused
        || (e.kind == Kind::HardLink && lander.judge(link) == Verdict::Refused)
        || (e.kind == Kind::Symlink
            && !under_unit_dirs(&e.path)
            && !at_or_above(&e.path)
            && lander.judge_link(&e.path, link) == Verdict::Refused)
}

fn relevant(p: &str) -> bool {
    !matches!(place(p), Place::Other)
}

fn validate(effects: &[Effect], debs: &[Downloaded]) -> Result<(), UnitRefusal> {
    let bad = || UnitRefusal::new(Refusal::BadArgument, None, Source::System);
    let sorted = effects.windows(2).all(|w| w[0].package < w[1].package);
    let entries_ok = effects.iter().all(|e| {
        deb_package_ok(&e.package)
            && (e.installed.is_some() || e.candidate.is_some())
            && e.installed.as_deref().is_none_or(deb_version_ok)
            && e.candidate.as_deref().is_none_or(deb_version_ok)
    });
    if effects.len() > MAX_EFFECTS || !sorted || !entries_ok {
        return Err(bad());
    }
    for e in effects {
        let n = debs.iter().filter(|d| d.package == e.package).count();
        match &e.candidate {
            Some(v) => {
                let ok = n == 1
                    && debs.iter().any(|d| {
                        d.package == e.package && d.version == *v && d.path.starts_with('/')
                    });
                if !ok {
                    return Err(bad());
                }
            }
            None if n != 0 => return Err(bad()),
            None => {}
        }
    }
    if debs
        .iter()
        .any(|d| !effects.iter().any(|e| e.package == d.package))
    {
        return Err(bad());
    }
    Ok(())
}

/// The unit check for `effects` (the planned effect set: each package with
/// its installed and candidate versions) and `debs` (the downloaded
/// candidate of every package that has one). Nothing is changed; no package
/// code runs.
pub fn unit_check(effects: &[Effect], debs: &[Downloaded]) -> Result<Checked, UnitRefusal> {
    validate(effects, debs)?;
    for exe in [dpkg::DPKG_QUERY, dpkg::DPKG_DEB, crate::systemd::SYSTEMCTL] {
        trusted_exec(exe)?;
    }
    for d in debs {
        crate::checks::trusted(
            &d.path,
            crate::checks::Want::PackageFile,
            Refusal::InsecurePath,
        )
        .map_err(|_| {
            UnitRefusal::new(
                Refusal::InsecurePath,
                Some(d.path.clone()),
                Source::Candidate(d.package.clone()),
            )
        })?;
    }
    // The layout first (review P151): canonical search directories, and
    // only standard links on them.
    let layout = Layout::load()?;
    let disk = Disk::load(&layout.dirs)?;
    // Every alias or enablement link, on disk and downloaded, with the
    // place it reads, for the one-hop check across the transaction.
    let mut links: Vec<(String, String, Source)> = layout
        .precondition(&disk)?
        .into_iter()
        .map(|(l, at)| (l, at, Source::Disk))
        .collect();
    let overrides = statoverrides()?;
    let mut seeds: BTreeSet<String> = BTreeSet::new();
    let mut lander = Lander::default();
    // What dpkg will write is judged strictly: no directory on its way may
    // let another account replace an entry (review P247-C3); and every
    // directory those paths go through is recorded (review P249-C1).
    let traversed = resolve::Traversed::default();
    let mut writing = Lander::strict(&traversed);
    // Review P249-C1: each directory a downloaded version ships, where it
    // lands, with whether its header (or a statoverride) leaves it root's.
    let mut shipped: Vec<(String, String, bool, Source)> = Vec::new();
    // Review P247-C4: dpkg's diversions, and every path a package of the
    // set names that one of them could concern.
    let diversions = dpkg::diversions()?;
    let diverted: BTreeSet<String> = diversions
        .iter()
        .map(|d| crate::unpack::usr(&d.from))
        .collect();
    let mut named: Vec<(String, Source)> = Vec::new();
    // Review P247-C2: each package's conffiles, installed and downloaded.
    let mut conffiles: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // Review P251-C3: every installed conffile of the set, for its pending
    // new version.
    let mut pending_conffiles: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // The installed versions, as dpkg knows them.
    for e in effects {
        let st = dpkg::status(&e.package)?;
        let matches = match (&e.installed, &st) {
            (Some(v), Some(s)) => s.installed() && s.version == *v,
            (None, None) => true,
            (None, Some(s)) => !s.installed(),
            (Some(_), None) => false,
        };
        if !matches {
            return Err(UnitRefusal::new(
                Refusal::InstalledMismatch,
                None,
                Source::Package(e.package.clone()),
            ));
        }
        // Read after the file list (below), or here for a package dpkg
        // knows with no files (its conffiles may remain): for every package
        // dpkg knows, downloaded or not, as a configure-only repair
        // configures them (review P249-C2).
        let wants_conffiles = st.is_some();
        let mut read_conffiles = |package: &str| -> Result<(), UnitRefusal> {
            let installed = dpkg::installed_conffiles(package)?;
            pending_conffiles
                .entry(package.to_owned())
                .or_default()
                .extend(installed.iter().cloned());
            conffiles
                .entry(package.to_owned())
                .or_default()
                .extend(installed);
            Ok(())
        };
        if !st.as_ref().is_some_and(dpkg::Status::has_files) {
            if wants_conffiles {
                read_conffiles(&e.package)?;
            }
            continue;
        }
        let source = Source::Package(e.package.clone());
        // Every path on or above the search path, so a merged-`/usr` link an
        // installed version lists meets the same rule as a downloaded one
        // (review P154-C1); and every path that lands there through another
        // link, refused (audit W-M3).
        let listing = std::cell::RefCell::new(Lander::default());
        for p in dpkg::list_files(&e.package, move |p| {
            relevant(p)
                || under_unit_dirs(p)
                || at_or_above(p)
                || listing.borrow_mut().judge(p) == Verdict::Refused
        })? {
            if lander.judge(&p) == Verdict::Refused {
                return Err(refuse(Refusal::UnitLinkUnsupported, Some(&p), &source));
            }
            named.push((p.clone(), source.clone()));
            let p = layout.canon(&p);
            // A link an installed version put on the search path, as it
            // is on disk: a standard form only.
            if let Ok(t) = std::fs::read_link(&p)
                && (layout.position(&p).is_some() || at_or_above(&p))
                && layout
                    .package_link(&p, &t.to_string_lossy(), owned_by_root(&p), &overrides)
                    .is_err()
            {
                return Err(refuse(Refusal::UnitLinkUnsupported, Some(&p), &source));
            }
            match place(&p) {
                Place::Generator => {
                    if e.package != SYSTEMD_PACKAGE && generator_on_disk(&p) {
                        return Err(refuse(Refusal::UnitGenerator, Some(&p), &source));
                    }
                }
                Place::UnitFile { name: o, .. }
                | Place::DropIn { owner: o, .. }
                | Place::DepEntry { owner: o, .. }
                | Place::OwnerDir { owner: o } => {
                    seeds.insert(o);
                }
                Place::Other => {}
            }
        }
        if wants_conffiles {
            read_conffiles(&e.package)?;
        }
    }
    // The downloaded versions, all read before any is judged, so a link
    // can be checked against what every package puts at its target.
    let mut cands: Vec<Cand> = Vec::new();
    let mut tar_aliases: Vec<(String, String)> = Vec::new();
    let mut archives: Vec<(&Downloaded, Vec<Entry>)> = Vec::new();
    // Every kind a downloaded version puts at each path.
    let mut kinds: BTreeMap<String, BTreeSet<Kind>> = BTreeMap::new();
    for d in debs {
        dpkg::check_identity(&d.path, &d.package, &d.version)?;
        let source = Source::Candidate(d.package.clone());
        let mut reading = Lander::strict(&traversed);
        let for_reading = diverted.clone();
        let entries = dpkg::archive(&d.path, &d.package, move |p, k| {
            keep(&mut reading, &for_reading, p, k)
        })?;
        if let Some(e) = entries.iter().find(|e| lands_elsewhere(&mut writing, e)) {
            return Err(refuse(Refusal::UnitLinkUnsupported, Some(&e.path), &source));
        }
        // Review P247-C4: an entry a diversion moves for this package is
        // installed where the diversion says, judged as a path dpkg writes;
        // a link's target is read from there (review P249-C3).
        for e in &entries {
            let link = e.link.as_deref().unwrap_or_default();
            if diversions.iter().any(|v| {
                v.moves(&d.package, &e.path)
                    && (writing.judge_diverted(&v.to) == Verdict::Refused
                        || (e.kind == Kind::Symlink
                            && writing.judge_link(&v.to, link) == Verdict::Refused))
            }) {
                return Err(refuse(Refusal::UnitLinkUnsupported, Some(&e.path), &source));
            }
            named.push((e.path.clone(), source.clone()));
        }
        // Review P249-C1, P251-C2: every directory shipped, whatever else
        // it is kept for, by its header; those kept only for it then go.
        for h in entries.iter().filter(|e| e.kind == Kind::Dir) {
            if let Some(at) = writing.landing(&h.path).path() {
                let trusted = match overrides.dir_override(&h.path) {
                    Some(t) => t,
                    None => resolve::archive_dir_trusted(h.root_owned(), h.mode),
                };
                shipped.push((at.to_owned(), h.path.clone(), trusted, source.clone()));
            }
        }
        let mut entries: Vec<Entry> = entries
            .into_iter()
            .filter(|e| !header_only(e, &diverted))
            .collect();
        // Review P247-C2: dpkg writes a conffile through a link at its own
        // path; each one, installed or downloaded, is judged followed.
        let mut conff = conffiles.remove(&d.package).unwrap_or_default();
        conff.extend(dpkg::deb_conffiles(&d.path, &d.package)?);
        if let Some(c) = conff
            .iter()
            .find(|c| writing.judge_conffile(c) == Verdict::Refused)
        {
            return Err(refuse(Refusal::UnitLinkUnsupported, Some(c), &source));
        }
        for e in &mut entries {
            e.path = layout.canon(&e.path);
            if e.kind == Kind::HardLink {
                e.link = e.link.as_deref().map(|l| layout.canon(l));
            }
        }
        // The same path twice once normalised (`/lib/…` and `/usr/lib/…`).
        let mut seen = BTreeSet::new();
        for e in &entries {
            if !seen.insert(e.path.clone()) {
                return Err(refuse(Refusal::DebUnreadable, Some(&d.path), &source));
            }
            kinds.entry(e.path.clone()).or_default().insert(e.kind);
        }
        archives.push((d, entries));
    }
    // Review P249-C2: the conffiles of every package dpkg knows that has
    // nothing downloaded (a configure-only repair, a removal), judged as
    // where dpkg would write them.
    for (package, conff) in &conffiles {
        if let Some(c) = conff
            .iter()
            .find(|c| writing.judge_conffile(c) == Verdict::Refused)
        {
            return Err(refuse(
                Refusal::UnitLinkUnsupported,
                Some(c),
                &Source::Package(package.clone()),
            ));
        }
    }
    // Review P251-C3 (**designer's call: refuse**): dpkg's pending new
    // version of an installed conffile (`<conffile>.dpkg-new`, which
    // `--configure` installs over an unchanged old one) whose destination
    // is on or near the unit or generator directories, or cannot be
    // judged, refuses before dpkg runs; its contents are not analysed.
    for (package, conff) in &pending_conffiles {
        for c in conff {
            match writing.pending_conffile(c) {
                None => {}
                Some(Some(to)) if !resolve::near_units(&to) => {}
                Some(_) => {
                    return Err(refuse(
                        Refusal::UnitLinkUnsupported,
                        Some(&format!("{c}.dpkg-new")),
                        &Source::Package(package.clone()),
                    ));
                }
            }
        }
    }
    // Review P249-C1: a directory a downloaded version ships, that a path
    // dpkg writes goes through, must leave its entries to root, as its
    // header (or a statoverride) makes it, created or changed.
    {
        let gone_through = traversed.lock().map_err(|_| limit())?;
        if let Some((_, path, _, source)) = shipped
            .iter()
            .find(|(at, _, trusted, _)| !trusted && gone_through.contains(at))
        {
            return Err(refuse(Refusal::UnitLinkUnsupported, Some(path), source));
        }
    }
    // Review P247-C4: a diversion from or to the unit directories that
    // concerns the set (made by one of its packages, or naming a path one
    // of them has) refuses.
    for v in diversions
        .iter()
        .filter(|v| resolve::near_units(&v.from) || resolve::near_units(&v.to))
    {
        let mine = v
            .package
            .as_deref()
            .is_some_and(|p| effects.iter().any(|e| e.package == p));
        let at = named
            .iter()
            .find(|(p, _)| dpkg::same_path(p, &v.from) || dpkg::same_path(p, &v.to));
        if mine || at.is_some() {
            let source = match (at, &v.package) {
                (Some((_, s)), _) => s.clone(),
                (None, Some(p)) => Source::Package(p.clone()),
                (None, None) => Source::Disk,
            };
            return Err(refuse(Refusal::UnitLinkUnsupported, Some(&v.from), &source));
        }
    }
    for (d, entries) in archives {
        let source = Source::Candidate(d.package.clone());
        for entry in entries {
            // A search directory or one of its ancestors replaced: by a
            // directory only, or merged `/usr`'s own link (review P152-C1).
            if at_or_above(&entry.path) && !matches!(entry.kind, Kind::Dir | Kind::Symlink) {
                return Err(refuse(
                    Refusal::UnitLinkUnsupported,
                    Some(&entry.path),
                    &source,
                ));
            }
            if entry.kind == Kind::HardLink {
                let into = under_unit_dirs(&entry.path)
                    || entry.link.as_deref().is_some_and(under_unit_dirs);
                if into {
                    return Err(refuse(Refusal::DebUnreadable, Some(&entry.path), &source));
                }
                continue;
            }
            if entry.kind == Kind::Symlink {
                let t = entry.link.clone().unwrap_or_default();
                match layout.package_link(&entry.path, &t, entry.root_owned(), &overrides) {
                    Ok(Some(at)) => links.push((entry.path.clone(), at, source.clone())),
                    Ok(None) => {}
                    Err(()) => {
                        return Err(refuse(
                            Refusal::UnitLinkUnsupported,
                            Some(&entry.path),
                            &source,
                        ));
                    }
                }
            }
            let pl = place(&entry.path);
            match &pl {
                Place::Generator => {
                    let mask =
                        entry.kind == Kind::Symlink && entry.link.as_deref() == Some("/dev/null");
                    if d.package != SYSTEMD_PACKAGE && entry.kind != Kind::Dir && !mask {
                        return Err(refuse(Refusal::UnitGenerator, Some(&entry.path), &source));
                    }
                    continue;
                }
                Place::Other => continue,
                Place::UnitFile { name, .. } => {
                    seeds.insert(name.clone());
                    if entry.kind == Kind::Symlink {
                        let t = entry.link.clone().unwrap_or_default();
                        if t != "/dev/null" {
                            let base = t.rsplit('/').next().unwrap_or("");
                            tar_aliases.push((name.clone(), base.to_owned()));
                        }
                    }
                }
                Place::DropIn { owner, .. }
                | Place::DepEntry { owner, .. }
                | Place::OwnerDir { owner } => {
                    seeds.insert(owner.clone());
                }
            }
            cands.push(Cand {
                package: d.package.clone(),
                entry,
                place: pl,
            });
        }
    }
    one_hop_everywhere(&links, &kinds)?;
    let mut by_owner: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, c) in cands.iter().enumerate() {
        let o = match &c.place {
            Place::UnitFile { name, .. } => name,
            Place::DropIn { owner, .. } | Place::DepEntry { owner, .. } => owner,
            _ => continue,
        };
        by_owner.entry(o.clone()).or_default().push(i);
    }
    // Every alias known before the closure (review P151-C4): the links on
    // disk and in the packages, `Alias=` in every downloaded unit file, and
    // `Alias=` in every shutdown and special-boot unit file on disk, exempt
    // or not. The closure adds those of each affected unit's files.
    let mut aliases = Aliases::default();
    for l in &disk.dirs {
        for (name, ent) in &l.entries {
            if let (Some(_), Ent::Link(t)) = (Name::parse(name), ent) {
                let base = t.rsplit('/').next().unwrap_or("");
                if t != "/dev/null" && base != name && Name::parse(base).is_some() {
                    aliases.join(name, base);
                }
            }
        }
    }
    for (a, b) in &tar_aliases {
        aliases.join(a, b);
    }
    let mut early = Found::default();
    for c in &cands {
        if let (Place::UnitFile { name, .. }, Data::Bytes(b), Kind::File) =
            (&c.place, &c.entry.data, c.entry.kind)
        {
            let source = Source::Candidate(c.package.clone());
            let p = parse::parse(b)
                .map_err(|_| refuse(Refusal::UnitUnreadable, Some(&c.entry.path), &source))?;
            let scope = Scope::Unit(Name::parse(name).ok_or_else(limit)?);
            exempt_aliases(&p, &c.entry.path, &source, &scope, name, &mut early)?;
        }
    }
    declared_special_aliases(&disk, &mut early)?;
    for (a, b) in &early.aliases {
        aliases.join(a, b);
    }
    let mut eng = Engine {
        disk,
        cands,
        by_owner,
        members: Members::default(),
        aliases,
        exempt: Exempt::new(layout.clone()),
        parsed: BTreeMap::new(),
        judged: BTreeSet::new(),
    };
    for s in &seeds {
        eng.members.add(s)?;
    }
    for _ in 0..MAX_ROUNDS {
        eng.discover()?;
        let found = eng.evaluate()?;
        let mut grew = false;
        for (a, b) in &found.aliases {
            grew |= eng.aliases.join(a, b);
        }
        for (d, _, _) in &found.deps {
            match d {
                Dep::Instances(t) => grew |= eng.members.add(t)?,
                Dep::OfType { ty, .. } => grew |= eng.members.add(ty)?,
                Dep::Exact(_) => {}
            }
        }
        if grew {
            continue;
        }
        return judge(&eng, found);
    }
    Err(limit())
}

/// A path on disk owned by root, not followed.
fn owned_by_root(p: &str) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.uid() == 0)
}

/// One hop, across the whole transaction (review P152-C2): every alias or
/// enablement link, on disk or downloaded, reads a place that is a regular
/// file or nothing in every state apt can leave it in, the one on disk now
/// (which an installed version's file is) and every one a downloaded
/// version puts there; never a link, a directory or anything else, in any
/// mix of old and new.
fn one_hop_everywhere(
    links: &[(String, String, Source)],
    kinds: &BTreeMap<String, BTreeSet<Kind>>,
) -> Result<(), UnitRefusal> {
    for (link, at, source) in links {
        let downloaded = kinds
            .get(at)
            .is_some_and(|k| k.iter().any(|k| *k != Kind::File));
        if !one_hop(at) || downloaded {
            return Err(refuse(Refusal::UnitLinkUnsupported, Some(link), source));
        }
    }
    Ok(())
}

/// A generator an installed version lists, as it is on disk: anything but
/// a directory or a link to `/dev/null` (a masked generator). Gone from
/// disk, it runs no more.
fn generator_on_disk(p: &str) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => false,
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(p)
            .map(|t| t != std::path::Path::new("/dev/null"))
            .unwrap_or(true),
        Ok(_) => true,
        Err(_) => false,
    }
}

/// The aliases every shutdown or special-boot unit file on disk declares
/// in `[Install] Alias=`, affected or not: enabling it would make them its
/// names, and systemd reads drop-ins under every name, so they join its
/// group before the closure (review P150-C2, P151-C4).
fn declared_special_aliases(disk: &Disk, found: &mut Found) -> Result<(), UnitRefusal> {
    for l in &disk.dirs {
        for name in SYSTEMD_SPECIAL_UNITS {
            if !matches!(l.entries.get(name), Some(Ent::File)) {
                continue;
            }
            let path = format!("{}/{name}", l.dir);
            if let DiskFile::Bytes(b) = read_disk_file(&path)? {
                let p = parse::parse(&b)
                    .map_err(|_| refuse(Refusal::UnitUnreadable, Some(&path), &Source::Disk))?;
                let scope = Scope::Unit(Name::parse(name).ok_or_else(limit)?);
                exempt_aliases(&p, &path, &Source::Disk, &scope, name, found)?;
            }
        }
    }
    Ok(())
}

/// The dependencies, once the set is complete.
fn judge(eng: &Engine, found: Found) -> Result<Checked, UnitRefusal> {
    let groups = eng.aliases.groups();
    let forbidden = forbidden_set(&groups);
    let mut outside: Vec<(String, Option<String>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for (d, path, source) in found.deps {
        let hit = match &d {
            Dep::Exact(n) => {
                forbidden.contains(n)
                    || group_of(&groups, &eng.aliases, n)
                        .is_some_and(|g| g.iter().any(|a| forbidden.contains(a)))
            }
            Dep::Instances(t) => {
                let pat = t.replacen("@.", "@*.", 1);
                forbidden.iter().any(|f| names::glob(&pat, f))
            }
            Dep::OfType { pattern, .. } => forbidden.iter().any(|f| names::glob(pattern, f)),
        };
        if hit {
            return Err(UnitRefusal::new(
                Refusal::UnitRebootDependency,
                path,
                source,
            ));
        }
        if let Dep::Exact(n) = d
            && !eng.covered(&groups, &n)
            && seen.insert(n.clone())
        {
            outside.push((n, path));
        }
    }
    let covered = |n: &str| eng.covered(&groups, n);
    let shown = show::safe_outside(&outside, &covered, &forbidden)?;
    let mut units: Vec<String> = eng
        .members
        .concrete
        .iter()
        .chain(&eng.members.templates)
        .cloned()
        .collect();
    units.sort();
    Ok(Checked {
        units,
        files: eng.judged.len(),
        shown,
    })
}
