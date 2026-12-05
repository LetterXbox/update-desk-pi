//! `npm-global <pkg>@<version>` (PLAN Task 27 Part D2b; DESIGN 14.4's
//! table, 14.13 decision 40): `npm install --global` of one package at an
//! exact version into the root global prefix.
//!
//! **The program** (**designer's calls**): npm is a script, and Debian's
//! `/usr/bin/npm` is a link to it, which the ownership check refuses (it
//! follows no link). So the wrapper runs the script under its interpreter,
//! both fixed paths recorded when the wrapper is generated (Debian's
//! layout, the one release build's; Part E lists them on each host's
//! install page), as `dpkg-repack` is run with
//! `perl` checked (Part D1): [`NODE`] and [`NPM_CLI`], each and every
//! directory above it root's alone. The modules npm loads from its own
//! directory are not checked one by one (an honest limit, as for `perl`'s).
//!
//! **The command:** `node npm-cli.js install --global
//! --userconfig=/etc/update-desk/npm-user.npmrc
//! --globalconfig=/etc/update-desk/npm-global.npmrc --prefix=/usr/local
//! --no-audit --no-fund --no-update-notifier
//! <pkg>@<version>`, with the fixed environment ([`crate::program`]). The
//! prefix is passed explicitly, so no `npmrc` can move the install; the
//! last three suppress audit, funding and update-notifier requests. They
//! do not restrict lifecycle scripts' network access. The package and version are within their grammars (no `-`
//! first, an exact SemVer version, never a range or a tag), so neither is
//! an option. npm runs the package's install scripts as root: DESIGN
//! 14.13's honest limit.
//!
//! **Order:** the prefix and its `lib`, `lib/node_modules` and `bin`
//! (where they exist) root's alone; the provisional outcome (changed,
//! incomplete), durable before npm runs; npm; then the check after it: the
//! package's directory a real directory whose `package.json` names this
//! package at this version (`npm_unverified` otherwise), and every link in
//! the prefix's `bin` that points into that directory, reported
//! ([`ud_root_proto::NpmReport`]): the links npm actually made, whatever
//! `bin` or `directories.bin` said, which the desk compares with the run's
//! covered set (DESIGN 14.5 *Coverage*). Which paths are covered first is
//! the desk's gate (`ud_adapters::root`), not the wrapper's: the wrapper
//! does not read the run's manifest here.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use ud_root_proto::kinds::{NPM_PREFIX, npm_bin_name_ok, npm_package_dir};
use ud_root_proto::{NpmReport, Outcome, Refusal, Refused};

use crate::Fail;
use crate::checks::{self, Want};
use crate::program::{self, Ran};

/// npm's interpreter and npm itself (Debian's `nodejs` and `npm`
/// packages).
pub(crate) const NODE: &str = "/usr/bin/node";
pub(crate) const NPM_CLI: &str = "/usr/share/nodejs/npm/bin/npm-cli.js";

/// What `act` and the step check for `npm-global`: the interpreter an
/// executable, the script a file no one but root can write (it is read,
/// not executed).
pub(crate) const USER_CONFIG: &str = "/etc/update-desk/npm-user.npmrc";
pub(crate) const GLOBAL_CONFIG: &str = "/etc/update-desk/npm-global.npmrc";
pub(crate) const PROGRAMS: [(&str, Want); 4] = [
    (NODE, Want::Executable),
    (NPM_CLI, Want::PackageFile),
    (USER_CONFIG, Want::EmptyFile),
    (GLOBAL_CONFIG, Want::EmptyFile),
];

/// Bounds (**designer's calls**): the install's time (the unit's deadline,
/// 15 minutes, bounds the whole step); a `package.json` read; the entries
/// of the prefix's `bin` listed.
const INSTALL_TIME: Duration = Duration::from_secs(600);
const MAX_PACKAGE_JSON: u64 = 1 << 20;
const MAX_BIN_ENTRIES: usize = 65_536;

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: npm: {line}");
}

/// npm's arguments, its script first.
pub(crate) fn args(package: &str, version: &str) -> Vec<String> {
    vec![
        NPM_CLI.to_owned(),
        "install".to_owned(),
        "--global".to_owned(),
        format!("--userconfig={USER_CONFIG}"),
        format!("--globalconfig={GLOBAL_CONFIG}"),
        format!("--prefix={NPM_PREFIX}"),
        "--no-audit".to_owned(),
        "--no-fund".to_owned(),
        "--no-update-notifier".to_owned(),
        format!("{package}@{version}"),
    ]
}

fn refuse(o: &mut Outcome, f: Fail) {
    note(&format!(
        "refused: {} {}",
        f.code.as_str(),
        f.detail.as_deref().unwrap_or("-")
    ));
    o.refused = Some(Refused {
        code: f.code,
        detail: f
            .detail
            .filter(|d| ud_root_proto::grammar::detail_path_ok(d)),
    });
    o.complete = true;
}

/// The prefix, and those of its directories npm writes that exist, root's
/// alone.
fn prefix_ok(package: &str) -> Result<(), Fail> {
    checks::trusted(NPM_PREFIX, Want::RootDir, Refusal::InsecurePath)?;
    for sub in ["lib", "lib/node_modules", "bin"] {
        let p = format!("{NPM_PREFIX}/{sub}");
        if std::fs::symlink_metadata(&p).is_ok() {
            checks::trusted(&p, Want::RootDir, Refusal::InsecurePath)?;
        }
    }
    let dir = npm_package_dir(package).ok_or_else(|| Fail::new(Refusal::BadArgument))?;
    let mut check = format!("{NPM_PREFIX}/lib/node_modules");
    for part in package.split('/') {
        check.push('/');
        check.push_str(part);
        match std::fs::symlink_metadata(&check) {
            Ok(_) => checks::trusted(&check, Want::RootDir, Refusal::InsecurePath)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return Err(Fail::at(Refusal::Io, &dir)),
        }
    }
    Ok(())
}

/// `npm-global` (see the module).
pub(crate) fn install(id: &str, package: &str, version: &str) -> Outcome {
    let mut o = crate::step::outcome("npm-global");
    let Some(dir) = npm_package_dir(package) else {
        refuse(&mut o, Fail::new(Refusal::BadArgument));
        return o;
    };
    if let Err(f) = prefix_ok(package) {
        refuse(&mut o, f);
        return o;
    }
    // Durable before npm runs, so a step stopped during it reads as
    // changed.
    o.changed = true;
    o.complete = false;
    if crate::state::write_outcome(id, &o).is_err() {
        o.changed = false;
        refuse(&mut o, Fail::new(Refusal::Io));
        return o;
    }
    note(&format!("installing {package}@{version} into {NPM_PREFIX}"));
    match program::run(NODE, &args(package, version), None, INSTALL_TIME) {
        Ok(_) => {}
        Err(Ran::Start | Ran::Timeout | Ran::Failed | Ran::TooLarge) => {
            refuse(&mut o, Fail::new(Refusal::NpmFailed));
            return o;
        }
    }
    match verify(package, version, &dir) {
        Ok(report) => {
            note(&format!(
                "{package}@{version} installed, {} bin links",
                report.bin_links.len()
            ));
            o.npm = Some(report);
            o.complete = true;
        }
        Err(f) => refuse(&mut o, f),
    }
    o
}

/// The check after npm (see the module).
fn verify(package: &str, version: &str, dir: &str) -> Result<NpmReport, Fail> {
    let unverified = |p: &str| Fail::at(Refusal::NpmUnverified, p);
    let m = std::fs::symlink_metadata(dir).map_err(|_| unverified(dir))?;
    if !m.file_type().is_dir() || m.uid() != 0 {
        return Err(unverified(dir));
    }
    let manifest = format!("{dir}/package.json");
    let raw = checks::open_regular(&manifest)
        .and_then(|f| checks::read_capped(f, MAX_PACKAGE_JSON))
        .ok()
        .flatten()
        .ok_or_else(|| unverified(&manifest))?;
    let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| unverified(&manifest))?;
    if v.get("name").and_then(|x| x.as_str()) != Some(package)
        || v.get("version").and_then(|x| x.as_str()) != Some(version)
    {
        return Err(unverified(&manifest));
    }
    Ok(NpmReport {
        package: package.to_owned(),
        version: version.to_owned(),
        bin_links: bin_links(package)?,
    })
}

/// Every link in the prefix's `bin` pointing into the package's
/// directory, as npm writes them (`../lib/node_modules/<pkg>/…`, or the
/// same place absolutely), sorted.
fn bin_links(package: &str) -> Result<Vec<String>, Fail> {
    let bin = format!("{NPM_PREFIX}/bin");
    let rd = match std::fs::read_dir(&bin) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Fail::at(Refusal::Io, &bin)),
    };
    let relative = format!("../lib/node_modules/{package}/");
    let absolute = format!("{NPM_PREFIX}/lib/node_modules/{package}/");
    let mut links = Vec::new();
    for (n, e) in rd.enumerate() {
        if n >= MAX_BIN_ENTRIES {
            return Err(Fail::at(Refusal::NpmUnverified, &bin));
        }
        let e = e.map_err(|_| Fail::at(Refusal::Io, &bin))?;
        let path = e.path();
        let Ok(target) = std::fs::read_link(&path) else {
            continue;
        };
        let target = target.to_string_lossy();
        if !(target.starts_with(&relative) || target.starts_with(&absolute)) {
            continue;
        }
        let name = e.file_name();
        match name.to_str() {
            Some(n) if npm_bin_name_ok(n) => links.push(format!("{bin}/{n}")),
            _ => return Err(Fail::at(Refusal::NpmUnverified, &bin)),
        }
    }
    links.sort();
    if links.len() > ud_root_proto::reply::MAX_BIN_LINKS {
        return Err(Fail::at(Refusal::NpmUnverified, &bin));
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_names_the_prefix_and_one_exact_spec() {
        assert_eq!(
            args("@demo/cli", "2.0.1"),
            [
                NPM_CLI,
                "install",
                "--global",
                "--userconfig=/etc/update-desk/npm-user.npmrc",
                "--globalconfig=/etc/update-desk/npm-global.npmrc",
                "--prefix=/usr/local",
                "--no-audit",
                "--no-fund",
                "--no-update-notifier",
                "@demo/cli@2.0.1"
            ]
        );
    }
}
