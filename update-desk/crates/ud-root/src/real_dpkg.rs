use std::path::{Path, PathBuf};
use std::process::Command;

use crate::apt::{self, PackageStatus};

#[path = "../../../tests/support/skip.rs"]
mod skip;
pub(crate) fn have(paths: &[&str]) -> bool {
    match paths.iter().find(|p| !Path::new(p).exists()) {
        None => true,
        Some(p) => {
            skip::or_fail(skip::DPKG, "the whole test", &format!("{p} is missing"));
            false
        }
    }
}

pub(crate) const DPKG_FAMILY: [&str; 4] = [
    "/usr/bin/dpkg",
    "/usr/bin/dpkg-query",
    "/usr/bin/dpkg-deb",
    "/usr/bin/dpkg-trigger",
];
#[derive(Default)]
pub(crate) struct Deb<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub arch: &'a str,
    pub control: &'a str,
    pub triggers: &'a str,
    pub files: &'a [&'a str],
    pub conffiles: &'a str,
    pub postinst: &'a str,
}

pub(crate) struct Tree {
    dir: tempfile::TempDir,
}

fn write(p: &Path, text: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let parent = p.parent().unwrap();
    std::fs::create_dir_all(parent).unwrap();
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn open_dirs(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        if e.is_dir() {
            open_dirs(&e);
        }
    }
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Tree {
    pub(crate) fn new() -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let admin = dir.path().join("root/var/lib/dpkg");
        for d in ["info", "updates", "triggers"] {
            std::fs::create_dir_all(admin.join(d)).unwrap();
        }
        std::fs::write(admin.join("status"), "").unwrap();
        std::fs::create_dir(dir.path().join("debs")).unwrap();
        Tree { dir }
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    pub(crate) fn admin(&self) -> PathBuf {
        self.root().join("var/lib/dpkg")
    }
    pub(crate) fn deb(&self, d: &Deb<'_>) -> String {
        let src = self
            .dir
            .path()
            .join(format!("src/{}_{}_{}", d.name, d.version, d.arch));
        write(
            &src.join("DEBIAN/control"),
            &format!(
                "Package: {}\nVersion: {}\nArchitecture: {}\nMaintainer: Demo <demo@example.invalid>\nDescription: demo\n{}",
                d.name, d.version, d.arch, d.control
            ),
            0o644,
        );
        for (name, text, mode) in [
            ("triggers", d.triggers, 0o644),
            ("conffiles", d.conffiles, 0o644),
            ("postinst", d.postinst, 0o755),
        ] {
            if !text.is_empty() {
                write(&src.join("DEBIAN").join(name), text, mode);
            }
        }
        for f in d.files {
            write(&src.join(f.trim_start_matches('/')), d.version, 0o644);
        }
        open_dirs(&src);
        let out = self
            .dir
            .path()
            .join(format!("debs/{}_{}_{}.deb", d.name, d.version, d.arch));
        let o = Command::new("/usr/bin/dpkg-deb")
            .args(["--root-owner-group", "-b"])
            .arg(&src)
            .arg(&out)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        out.to_str().unwrap().to_owned()
    }
    pub(crate) fn dpkg(&self, args: &[&str]) -> String {
        let o = Command::new("/usr/bin/dpkg")
            .arg(format!("--root={}", self.root().display()))
            .args([
                "--force-not-root",
                "--force-script-chrootless",
                "--force-bad-path",
                "--force-architecture",
                "--log=/dev/null",
            ])
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(
            o.status.success(),
            "{args:?}: {text}{}",
            String::from_utf8_lossy(&o.stderr)
        );
        text
    }
    pub(crate) fn query(&self, args: &[&str]) -> (Option<i32>, String) {
        let o = Command::new("/usr/bin/dpkg-query")
            .arg(format!("--admindir={}", self.admin().display()))
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (o.status.code(), String::from_utf8(o.stdout).unwrap())
    }
    pub(crate) fn statuses(&self) -> Vec<PackageStatus> {
        let (code, text) = self.query(&apt::STATUSES_QUERY);
        assert_eq!(code, Some(0));
        apt::parse_statuses(&text).unwrap_or_else(|| panic!("not read: {text:?}"))
    }
    pub(crate) fn await_interests(&self) -> std::collections::BTreeSet<String> {
        let mut all = std::collections::BTreeSet::new();
        for e in std::fs::read_dir(self.admin().join("triggers")).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            let body = std::fs::read(e.path()).unwrap();
            match name.as_str() {
                "Lock" => {}
                "Unincorp" => assert!(body.is_empty(), "unincorporated: {body:?}"),
                n => all.extend(
                    crate::interest::parse_interests(&body, n == "File")
                        .unwrap_or_else(|| panic!("{n}: {:?}", String::from_utf8_lossy(&body))),
                ),
            }
        }
        all
    }
}
