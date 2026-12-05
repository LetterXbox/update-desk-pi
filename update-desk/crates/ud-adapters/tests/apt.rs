//! PLAN Task 21c: OS package evidence (DESIGN 3.7.3). Synthetic APT trees
//! in a temporary directory stand for `/etc/apt`, the lists and the
//! periodic stamps; the two commands answer through a fake transport.
//!
//! A file's change time cannot be set back without privileges, so a tree
//! made by a test always has settings newer than its stamp. Where a test
//! needs settings older than the refresh, it scans the real tree and then
//! sets only `settings_time` back, saying so.

#[path = "../../../tests/support/reopen.rs"]
mod reopen;
#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use ud_adapters::apt::{
    AptReads, AptRoots, Settings, Simulation, evidence, judge, parse_settings, parse_simulation,
    reasons, scan,
};
use ud_adapters::readers::Reader;
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_core::evidence::OsClaim;
use ud_core::hosts::HostSpec;
use ud_core::templates::ProbeRegistry;
use ud_read::{Entry, Kind, Time};

const T: Duration = Duration::from_secs(20);
const SUMMARY_ZERO: &str = "0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
const SETTINGS_OK: &str =
    "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Update::Error-Mode \"any\";\n";

struct Tree {
    _d: tempfile::TempDir,
    etc: PathBuf,
    lists: PathBuf,
    periodic: PathBuf,
    keyrings: PathBuf,
}

fn dir(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn ctime(p: &Path) -> (i64, i64) {
    let m = std::fs::symlink_metadata(p).unwrap();
    (m.ctime(), m.ctime_nsec())
}

/// Touches `p`'s change time until it is strictly later than each of
/// `refs`' (file times come from a coarse clock).
fn later_than(p: &Path, refs: &[&Path]) {
    let newest = refs.iter().map(|r| ctime(r)).max().unwrap();
    for i in 0..400 {
        if ctime(p) > newest {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
        let mode = if i % 2 == 0 { 0o600 } else { 0o644 };
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    panic!("{} did not become later", p.display());
}

impl Tree {
    fn new() -> Tree {
        let d = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let (etc, lists, periodic, keyrings) = (
            d.path().join("etc-apt"),
            d.path().join("lists"),
            d.path().join("periodic"),
            d.path().join("usr-share-keyrings"),
        );
        for p in [
            etc.join("apt.conf.d"),
            etc.join("sources.list.d"),
            etc.join("trusted.gpg.d"),
            etc.join("keyrings"),
            lists.join("partial"),
            periodic.clone(),
            keyrings.clone(),
        ] {
            dir(&p);
        }
        std::fs::write(
            etc.join("sources.list"),
            "deb http://example.invalid stable main\n",
        )
        .unwrap();
        std::fs::write(etc.join("apt.conf.d/50example"), "APT::Example \"1\";\n").unwrap();
        std::fs::write(lists.join("lock"), "").unwrap();
        std::fs::write(
            lists.join("example.invalid_dists_stable_InRelease"),
            "index",
        )
        .unwrap();
        Tree {
            _d: d,
            etc,
            lists,
            periodic,
            keyrings,
        }
    }

    fn roots(&self) -> AptRoots {
        AptRoots {
            etc_apt: self.etc.to_str().unwrap().into(),
            lists: self.lists.to_str().unwrap().into(),
            periodic: self.periodic.to_str().unwrap().into(),
            link_roots: vec![self.keyrings.to_str().unwrap().into()],
        }
    }

    /// The periodic job's stamp, later than every lists entry.
    fn stamp(&self) -> PathBuf {
        let s = self.periodic.join("update-stamp");
        std::fs::write(&s, "").unwrap();
        let mut refs: Vec<PathBuf> = std::fs::read_dir(&self.lists)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        refs.push(self.lists.clone());
        let refs: Vec<&Path> = refs.iter().map(PathBuf::as_path).collect();
        later_than(&s, &refs);
        s
    }
}

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

/// Answers `apt-config` and the simulation with fixed text; `during`
/// runs while the simulation runs.
fn commands(
    settings: &'static str,
    sim: &'static str,
    code: i32,
    during: impl Fn() + Send + Sync + 'static,
) -> FakeTransport {
    FakeTransport::new(move |_, argv| {
        let out = |s: &str, c| {
            Ok(CmdOutput {
                code: Some(c),
                stdout: s.into(),
                stderr: String::new(),
                program_path: None,
            })
        };
        match argv[0].as_str() {
            "apt-config" => out(settings, 0),
            "env" => {
                assert_eq!(argv[1..4], ["LC_ALL=C", "apt-get", "-s"]);
                during();
                out(sim, code)
            }
            other => panic!("ran {other}"),
        }
    })
}

async fn scan_tree(t: &Tree) -> AptReads {
    let f = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let (host, env) = (local(), FixedEnv::standard(None));
    let r = Reader {
        transport: &f,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    scan(&r, &t.roots(), ProbeRegistry::builtin().apt_stamps(), None)
        .await
        .unwrap()
}

async fn run(t: &Tree, f: &FakeTransport, now: DateTime<Utc>) -> OsClaim {
    let (host, env) = (local(), FixedEnv::standard(None));
    let r = Reader {
        transport: f,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    evidence(&r, &t.roots(), &ProbeRegistry::builtin(), now)
        .await
        .unwrap()
}

fn reason(c: &OsClaim) -> &str {
    match c {
        OsClaim::CantVerify { reason } | OsClaim::Unknown { reason } => reason,
        _ => "",
    }
}

/// Real reads with only `settings_time` set back three hours: the claim
/// for a zero-update simulation.
async fn zero_with_old_settings(t: &Tree, settings: &str) -> OsClaim {
    let mut r = scan_tree(t).await;
    let s = r.stamp.as_ref().expect("a stamp").ctime;
    r.settings_time = Some(Time {
        sec: s.sec - 3 * 3600,
        nsec: 0,
    });
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    judge(&r, &r, &parse_settings(settings), &sim, Utc::now())
}

// --- On a real filesystem --------------------------------------------------------

#[tokio::test]
async fn indexes_from_before_the_stamp_allow_no_newer() {
    let t = Tree::new();
    t.stamp();
    let r = scan_tree(&t).await;
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert!(matches!(
        zero_with_old_settings(&t, SETTINGS_OK).await,
        OsClaim::NoNewer { .. }
    ));
}

#[tokio::test]
async fn failed_refresh_with_preserved_mtimes_blocks_no_newer() {
    let t = Tree::new();
    let stamp = t.stamp();
    // A later refresh failed after writing an index whose modification
    // time is the server's, older than the stamp; its change time is
    // later.
    let index = t
        .lists
        .join("example.invalid_dists_stable_main_binary-amd64_Packages");
    std::fs::write(&index, "packages").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&index)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(86_400))
        .unwrap();
    later_than(&index, &[&stamp]);
    assert!(
        std::fs::metadata(&index).unwrap().mtime() < std::fs::metadata(&stamp).unwrap().mtime()
    );
    assert_eq!(
        reason(&zero_with_old_settings(&t, SETTINGS_OK).await),
        reasons::LISTS
    );
}

#[tokio::test]
async fn stamp_with_mtime_after_ctime_counts_as_missing() {
    let t = Tree::new();
    let s = t.stamp();
    std::fs::File::options()
        .write(true)
        .open(&s)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let r = scan_tree(&t).await;
    assert_eq!(r.stamp, None);
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let c = judge(&r, &r, &parse_settings(SETTINGS_OK), &sim, Utc::now());
    assert_eq!(reason(&c), reasons::NOT_RECORDED);
}

#[tokio::test]
async fn unsupported_stamp_never_read() {
    let t = Tree::new();
    std::fs::write(t.periodic.join("update-success-stamp"), "").unwrap();
    std::fs::write(t.periodic.join("download-upgradeable-stamp"), "").unwrap();
    let r = scan_tree(&t).await;
    assert_eq!(r.stamp, None);
    assert!(!r.stamp_unreadable);
}

#[tokio::test]
async fn lists_entry_replaced_with_same_name_size_mtime_changes_identity() {
    let t = Tree::new();
    let index = t.lists.join("example.invalid_dists_stable_InRelease");
    let mtime = std::fs::metadata(&index).unwrap().modified().unwrap();
    let a = scan_tree(&t).await.lists_identity;
    let fresh = t.lists.join("fresh");
    std::fs::write(&fresh, "INDEX").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&fresh)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    std::fs::rename(&fresh, &index).unwrap();
    let m = std::fs::metadata(&index).unwrap();
    assert_eq!((m.len(), m.modified().unwrap()), (5, mtime));
    let b = scan_tree(&t).await.lists_identity;
    assert_ne!(a, b);
    assert_eq!(a.len(), 64);
}

#[tokio::test]
async fn apt_settings_link_outside_authorized_roots_incomplete() {
    let t = Tree::new();
    let outside = t.etc.parent().unwrap().join("outside.gpg");
    std::fs::write(&outside, "key").unwrap();
    std::os::unix::fs::symlink(&outside, t.etc.join("trusted.gpg.d/outside.gpg")).unwrap();
    std::os::unix::fs::symlink("relative.gpg", t.etc.join("keyrings/relative.gpg")).unwrap();
    let r = scan_tree(&t).await;
    let p = r.problems.join("\n");
    assert!(p.contains("trusted.gpg.d/outside.gpg links outside"), "{p}");
    assert!(p.contains("keyrings/relative.gpg links outside"), "{p}");
}

#[tokio::test]
async fn apt_settings_link_into_keyring_root_counts_target_time() {
    let t = Tree::new();
    let target = t.keyrings.join("example-archive-keyring.gpg");
    std::fs::write(&target, "key").unwrap();
    std::os::unix::fs::symlink(&target, t.etc.join("keyrings/example.gpg")).unwrap();
    let before = scan_tree(&t).await;
    assert!(before.problems.is_empty(), "{:?}", before.problems);
    later_than(
        &target,
        &[
            &t.etc,
            &t.etc.join("keyrings/example.gpg"),
            &t.etc.join("keyrings"),
        ],
    );
    let after = scan_tree(&t).await;
    let (sec, nsec) = ctime(&target);
    assert_eq!(after.settings_time, Some(Time { sec, nsec }));
    assert!(after.settings_time > before.settings_time);
}

#[tokio::test]
async fn linked_config_file_with_include_incomplete() {
    let t = Tree::new();
    let target = t.keyrings.join("included.conf");
    std::fs::write(&target, "#include \"/somewhere/else.conf\";\n").unwrap();
    std::os::unix::fs::symlink(&target, t.etc.join("apt.conf.d/99linked")).unwrap();
    let r = scan_tree(&t).await;
    assert!(
        r.problems
            .iter()
            .any(|p| p.contains("apt.conf.d/99linked is a link")),
        "{:?}",
        r.problems
    );
    // The link was not followed: its target's text was not searched.
    assert!(!r.include);
}

#[tokio::test]
async fn keyring_link_outside_keyring_dirs_incomplete() {
    let t = Tree::new();
    let target = t.keyrings.join("k.gpg");
    std::fs::write(&target, "key").unwrap();
    dir(&t.etc.join("trusted.gpg.d/sub"));
    std::os::unix::fs::symlink(&target, t.etc.join("trusted.gpg.d/sub/k.gpg")).unwrap();
    std::os::unix::fs::symlink(&target, t.etc.join("sources.list.d/k.gpg")).unwrap();
    let p = scan_tree(&t).await.problems.join("\n");
    assert!(p.contains("trusted.gpg.d/sub/k.gpg is a link"), "{p}");
    assert!(p.contains("sources.list.d/k.gpg is a link"), "{p}");
}

#[tokio::test]
async fn keyring_target_of_wrong_type_incomplete() {
    for how in ["dir", "fifo", "missing", "link"] {
        let t = Tree::new();
        let target = t.keyrings.join("k.gpg");
        match how {
            "dir" => dir(&target),
            "fifo" => nix::unistd::mkfifo(&target, nix::sys::stat::Mode::from_bits(0o600).unwrap())
                .unwrap(),
            "link" => std::os::unix::fs::symlink("/nonexistent", &target).unwrap(),
            _ => {}
        }
        std::os::unix::fs::symlink(&target, t.etc.join("trusted.gpg.d/k.gpg")).unwrap();
        let p = scan_tree(&t).await.problems.join("\n");
        assert!(p.contains("missing or not a regular file"), "{how}: {p}");
    }
}

#[tokio::test]
async fn apt_config_entry_of_wrong_type_incomplete() {
    for how in ["fifo", "symlink"] {
        let t = Tree::new();
        let f = t.etc.join("apt.conf.d/50example");
        std::fs::remove_file(&f).unwrap();
        if how == "fifo" {
            nix::unistd::mkfifo(&f, nix::sys::stat::Mode::from_bits(0o600).unwrap()).unwrap();
        } else {
            std::os::unix::fs::symlink(t.etc.join("sources.list"), &f).unwrap();
        }
        let p = scan_tree(&t).await.problems.join("\n");
        assert!(p.contains("apt.conf.d/50example"), "{how}: {p}");
    }
}

#[tokio::test]
async fn apt_lists_entry_replaced_during_scan_incomplete() {
    let t = Tree::new();
    t.stamp();
    let index = t.lists.join("example.invalid_dists_stable_InRelease");
    let f = commands(SETTINGS_OK, SUMMARY_ZERO, 0, move || {
        std::fs::write(index.with_extension("new"), "index").unwrap();
        std::fs::rename(index.with_extension("new"), &index).unwrap();
    });
    assert_eq!(reason(&run(&t, &f, Utc::now()).await), reasons::CHANGED);
}

#[tokio::test]
async fn include_search_over_cap_incomplete() {
    let t = Tree::new();
    std::fs::write(t.etc.join("apt.conf.d/90big"), vec![b'#'; 1024 * 1024 + 1]).unwrap();
    let p = scan_tree(&t).await.problems.join("\n");
    assert!(p.contains("90big is over 1 MiB"), "{p}");
}

/// What a desk not running as root meets on a real host: `partial/` is
/// `_apt`'s, mode `0700`. The scan is incomplete, so *No newer* is never
/// claimed (DESIGN 3.7.3 as built).
#[tokio::test]
async fn unreadable_partial_makes_the_scan_incomplete() {
    if nix::unistd::geteuid().is_root() {
        skip::report(
            "the whole test",
            "it runs as root, which reads `partial/` whatever its mode, so the case does not arise",
        );
        return;
    }
    let t = Tree::new();
    t.stamp();
    // The guard opens it again if the scan fails.
    let _open = reopen::Reopen::close(t.lists.join("partial"), 0o000, 0o755);
    let r = scan_tree(&t).await;
    std::fs::set_permissions(
        t.lists.join("partial"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert!(
        r.problems.iter().any(|p| p.contains("partial")),
        "{:?}",
        r.problems
    );
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let c = judge(&r, &r, &parse_settings(SETTINGS_OK), &sim, Utc::now());
    assert!(
        reason(&c).starts_with("the APT scan was incomplete"),
        "{c:?}"
    );
}

// --- With synthetic read results ---------------------------------------------------

fn entry(path: &str, kind: Kind, dev: u64, ctime: Time) -> Entry {
    Entry {
        path: path.into(),
        kind,
        size: 0,
        mtime: ctime,
        ctime,
        ino: 1,
        dev,
        nlink: 1,
        uid: None,
        gid: None,
        mode: None,
    }
}

const STAMP: Time = Time {
    sec: 1_800_000_000,
    nsec: 500,
};

fn base() -> AptReads {
    let before = Time {
        sec: STAMP.sec - 60,
        nsec: 0,
    };
    AptReads {
        stamp: Some(entry("update-stamp", Kind::File, 1, STAMP)),
        stamp_unreadable: false,
        settings_time: Some(Time {
            sec: STAMP.sec - 3 * 3600,
            nsec: 0,
        }),
        lists_root: Some(entry("", Kind::Dir, 1, before)),
        partial: Some(entry("partial", Kind::Dir, 1, before)),
        lists: vec![
            entry("lock", Kind::File, 1, before),
            entry("partial", Kind::Dir, 1, before),
            entry("example_InRelease", Kind::File, 1, before),
        ],
        lists_identity: "x".repeat(64),
        include: false,
        partial_nonempty: false,
        problems: Vec::new(),
    }
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(STAMP.sec + 3600, 0).unwrap()
}

fn zero(r: &AptReads) -> OsClaim {
    judge(
        r,
        r,
        &parse_settings(SETTINGS_OK),
        &parse_simulation(SUMMARY_ZERO, Some(0), false),
        now(),
    )
}

#[test]
fn synthetic_base_is_no_newer() {
    assert!(matches!(zero(&base()), OsClaim::NoNewer { .. }));
}

#[test]
fn lists_ctime_equal_to_stamp_blocks_no_newer() {
    let mut r = base();
    r.lists[2].ctime = STAMP;
    assert_eq!(reason(&zero(&r)), reasons::LISTS);
    let mut r = base();
    r.lists_root.as_mut().unwrap().ctime = STAMP;
    assert_eq!(reason(&zero(&r)), reasons::LISTS);
}

#[test]
fn nanoseconds_kept_one_ns_earlier_allows_no_newer() {
    let mut r = base();
    r.lists[2].ctime = Time {
        sec: STAMP.sec,
        nsec: STAMP.nsec - 1,
    };
    assert!(matches!(zero(&r), OsClaim::NoNewer { .. }));
}

#[test]
fn stamp_and_lists_on_different_devices_cant_verify() {
    // A coarser filesystem's later time can read as earlier than a finer
    // one's: different devices are never compared.
    let mut r = base();
    for e in [r.lists_root.as_mut().unwrap(), r.partial.as_mut().unwrap()] {
        e.dev = 2;
    }
    for e in &mut r.lists {
        e.dev = 2;
    }
    assert_eq!(reason(&zero(&r)), reasons::DEVICES);
}

#[test]
fn mount_point_inside_lists_cant_verify() {
    let mut r = base();
    r.lists
        .push(entry("mounted", Kind::Dir, 7, Time { sec: 1, nsec: 0 }));
    assert_eq!(reason(&zero(&r)), reasons::DEVICES);
}

// --- With synthetic command outputs -----------------------------------------------

const SIM_TWO: &str = "Inst libexample1 [2.0-1] (2.0-2 Example:12/stable [amd64])\n\
Inst newexample (1.0-1 Example:12/stable [all])\n\
Conf libexample1 (2.0-2 Example:12/stable [amd64])\n\
1 upgraded, 1 newly installed, 0 to remove and 0 not upgraded.\n";

#[tokio::test]
async fn apt_updates_found_shown_with_missing_stale_or_future_stamp() {
    let t = Tree::new();
    let f = commands(SETTINGS_OK, SIM_TWO, 0, || {});
    // No stamp: found all the same, refresh not recorded.
    assert_eq!(
        run(&t, &f, Utc::now()).await,
        OsClaim::Updates {
            count: 2,
            held: 0,
            refreshed: None
        }
    );
    let s = t.stamp();
    let (sec, nsec) = ctime(&s);
    let stamped = DateTime::from_timestamp(sec, u32::try_from(nsec).unwrap()).unwrap();
    for (now, refreshed) in [
        (stamped + TimeDelta::hours(1), Some(stamped)),
        (stamped + TimeDelta::hours(37), None),
        (stamped - TimeDelta::hours(1), None),
    ] {
        assert_eq!(
            run(&t, &f, now).await,
            OsClaim::Updates {
                count: 2,
                held: 0,
                refreshed
            },
            "{now}"
        );
    }
}

#[test]
fn held_and_phased_count_as_updates() {
    let out = "The following packages have been kept back:\n  held-one held-two\n\
The following upgrades have been deferred due to phasing:\n  phased-one\n\
0 upgraded, 0 newly installed, 0 to remove and 3 not upgraded.\n";
    let s = parse_simulation(out, Some(0), false);
    assert_eq!(s.unusable, None);
    assert_eq!(s.updates(), Some((3, 3)));
    assert_eq!(s.held, ["held-one", "held-two", "phased-one"]);
    let c = judge(&base(), &base(), &Settings::default(), &s, now());
    assert!(matches!(
        c,
        OsClaim::Updates {
            count: 3,
            held: 3,
            ..
        }
    ));
}

#[test]
fn simulation_failure_truncation_or_inconsistent_summary_is_unknown() {
    for (out, code, cut) in [
        (SIM_TWO, Some(100), false),
        (SIM_TWO, None, false),
        (SIM_TWO, Some(0), true),
        (
            "Inst a (1 X [all])\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n",
            Some(0),
            false,
        ),
        (
            "Remv a [1]\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n",
            Some(0),
            false,
        ),
        (
            "0 upgraded, 0 newly installed, 0 to remove and 1 not upgraded.\n",
            Some(0),
            false,
        ),
        ("Inst a (1 X [all])\n", Some(0), false),
        (
            "1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\nInst a [0] (1 X [all])\n1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n",
            Some(0),
            false,
        ),
        (
            "Inst x\n1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n",
            Some(0),
            false,
        ),
    ] {
        let s = parse_simulation(out, code, cut);
        assert!(s.unusable.is_some(), "{out:?} {code:?} {cut}");
        assert!(matches!(
            judge(&base(), &base(), &parse_settings(SETTINGS_OK), &s, now()),
            OsClaim::Unknown { .. }
        ));
    }
}

#[tokio::test]
async fn simulation_output_over_its_cap_is_unknown() {
    let t = Tree::new();
    let f = FakeTransport::new(|_, argv| match argv[0].as_str() {
        "apt-config" => Ok(CmdOutput {
            code: Some(0),
            stdout: SETTINGS_OK.into(),
            stderr: String::new(),
            program_path: None,
        }),
        _ => Err(TransportError::OutputTooLarge),
    });
    assert!(matches!(
        run(&t, &f, Utc::now()).await,
        OsClaim::Unknown { .. }
    ));
}

#[tokio::test]
async fn zero_summary_then_nonzero_exit_is_unknown() {
    let t = Tree::new();
    t.stamp();
    let f = commands(SETTINGS_OK, SUMMARY_ZERO, 1, || {});
    assert!(matches!(
        run(&t, &f, Utc::now()).await,
        OsClaim::Unknown { .. }
    ));
}

#[tokio::test]
async fn no_newer_needs_error_mode_any() {
    let t = Tree::new();
    t.stamp();
    for settings in [
        "APT::Periodic::Update-Package-Lists \"1\";\n",
        "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Update::Error-Mode \"continue\";\n",
        // A key in unusual case reads as missing.
        "APT::Periodic::Update-Package-Lists \"1\";\napt::update::error-mode \"any\";\n",
    ] {
        assert_eq!(
            reason(&zero_with_old_settings(&t, settings).await),
            reasons::ERROR_MODE,
            "{settings}"
        );
    }
}

#[tokio::test]
async fn per_program_error_mode_override_blocks_no_newer() {
    let t = Tree::new();
    t.stamp();
    for line in [
        "Binary::apt::APT::Update::Error-Mode \"continue\";\n",
        "binary::apt-get::apt::update::error-mode \"any\";\n",
        "BINARY::apt::APT::UPDATE::ERROR-MODE \"x\";\n",
    ] {
        let settings: &'static str = Box::leak(format!("{SETTINGS_OK}{line}").into_boxed_str());
        assert_eq!(
            reason(&zero_with_old_settings(&t, settings).await),
            reasons::OVERRIDE,
            "{line}"
        );
    }
}

#[tokio::test]
async fn settings_newer_than_stamp_minus_2h_blocks_no_newer() {
    // A tree made now has settings as new as its stamp.
    let t = Tree::new();
    t.stamp();
    let f = commands(SETTINGS_OK, SUMMARY_ZERO, 0, || {});
    assert_eq!(reason(&run(&t, &f, Utc::now()).await), reasons::SETTINGS);
    // One second under two hours is refused too.
    let mut r = base();
    r.settings_time = Some(Time {
        sec: STAMP.sec - 2 * 3600 + 1,
        nsec: STAMP.nsec,
    });
    assert_eq!(reason(&zero(&r)), reasons::SETTINGS);
}

#[tokio::test]
async fn lists_changed_with_unchanged_stamp_blocks_no_newer() {
    let t = Tree::new();
    let stamp = t.stamp();
    let index = t.lists.join("example.invalid_dists_stable_InRelease");
    std::fs::write(&index, "newer").unwrap();
    later_than(&index, &[&stamp]);
    assert_eq!(
        reason(&zero_with_old_settings(&t, SETTINGS_OK).await),
        reasons::LISTS
    );
}

#[tokio::test]
async fn partial_files_block_no_newer() {
    let t = Tree::new();
    std::fs::write(t.lists.join("partial/example_Packages"), "partial").unwrap();
    t.stamp();
    later_than(
        &t.periodic.join("update-stamp"),
        &[&t.lists.join("partial/example_Packages")],
    );
    assert_eq!(
        reason(&zero_with_old_settings(&t, SETTINGS_OK).await),
        reasons::LISTS
    );
}

#[tokio::test]
async fn include_blocks_no_newer() {
    let t = Tree::new();
    std::fs::write(
        t.etc.join("apt.conf.d/60include"),
        "  #include \"/etc/apt/other.conf\";\n",
    )
    .unwrap();
    t.stamp();
    assert!(scan_tree(&t).await.include);
    assert_eq!(
        reason(&zero_with_old_settings(&t, SETTINGS_OK).await),
        reasons::INCLUDE
    );
}

#[tokio::test]
async fn incomplete_scan_blocks_no_newer() {
    // A cap reached, a type change and an unreadable entry are each a
    // problem in the scan; a helper error is an error of the pass.
    for problem in [
        "/etc/apt: too many entries",
        "/etc/apt/apt.conf.d: TypeChanged",
        "/var/lib/apt/lists/partial: Unreadable",
    ] {
        let mut r = base();
        r.problems.push(problem.into());
        assert!(reason(&zero(&r)).ends_with(problem), "{problem}");
    }
    let t = Tree::new();
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "host.example.test",
        None,
        None,
    )
    .unwrap();
    let f = commands(SETTINGS_OK, SUMMARY_ZERO, 0, || {});
    let env = FixedEnv::standard(None);
    let r = Reader {
        transport: &f,
        host: &remote,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    assert!(
        evidence(&r, &t.roots(), &ProbeRegistry::builtin(), Utc::now())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn no_daily_refresh_reason() {
    let t = Tree::new();
    for settings in [
        "APT::Update::Error-Mode \"any\";\n",
        "APT::Periodic::Update-Package-Lists \"0\";\nAPT::Update::Error-Mode \"any\";\n",
    ] {
        let mut r = scan_tree(&t).await;
        r.settings_time = None;
        let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
        let c = judge(&r, &r, &parse_settings(settings), &sim, Utc::now());
        assert_eq!(reason(&c), reasons::NO_DAILY, "{settings}");
    }
    // With a daily refresh set but no stamp: not recorded.
    let r = scan_tree(&t).await;
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let c = judge(&r, &r, &parse_settings(SETTINGS_OK), &sim, Utc::now());
    assert_eq!(reason(&c), reasons::NOT_RECORDED);
}

#[test]
fn simulation_lists_bounded_but_counted() {
    let mut out = String::new();
    for i in 0..600 {
        out.push_str(&format!("Inst p{i} [1] (2 X [all])\n"));
    }
    out.push_str("600 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n");
    let s: Simulation = parse_simulation(&out, Some(0), false);
    assert_eq!(s.unusable, None);
    assert_eq!((s.installs.len(), s.install_lines), (500, 600));
    assert_eq!(s.updates(), Some((600, 0)));
}

// --- Review P102 ---------------------------------------------------------------

/// Review P102-C2: an index reached through a link could change behind an
/// unchanged link, so a link in the lists makes the scan incomplete.
#[tokio::test]
async fn linked_list_index_refused() {
    let t = Tree::new();
    let target = t.keyrings.join("index-elsewhere");
    std::fs::write(&target, "index").unwrap();
    std::fs::remove_file(t.lists.join("example.invalid_dists_stable_InRelease")).unwrap();
    std::os::unix::fs::symlink(
        &target,
        t.lists.join("example.invalid_dists_stable_InRelease"),
    )
    .unwrap();
    t.stamp();
    let before = zero_with_old_settings(&t, SETTINGS_OK).await;
    assert!(
        reason(&before).starts_with("the APT scan was incomplete"),
        "{before:?}"
    );
    assert!(reason(&before).contains("not a regular file or a directory"));
    // The target changes; the link does not. Still never *No newer*.
    std::fs::write(&target, "INDEX").unwrap();
    assert!(!matches!(
        zero_with_old_settings(&t, SETTINGS_OK).await,
        OsClaim::NoNewer { .. }
    ));
}

/// Review P102-C3: a directory at the last level read is not covered, so
/// the scan is incomplete; what lies beneath it is neither searched for
/// `#include` nor timed.
#[tokio::test]
async fn directories_beyond_the_depth_limit_incomplete() {
    let t = Tree::new();
    let deep = t.etc.join("apt.conf.d/a/b/c/d/e/f/g/h");
    dir(&deep);
    std::fs::write(deep.join("hidden.conf"), "#include \"/elsewhere\";\n").unwrap();
    let r = scan_tree(&t).await;
    assert!(
        r.problems
            .iter()
            .any(|p| p.contains("apt.conf.d/a/b/c/d/e/f/g/h is a directory too deep")),
        "{:?}",
        r.problems
    );
    // One level less is read whole.
    let t = Tree::new();
    let shallow = t.etc.join("apt.conf.d/a/b/c/d/e/f/g");
    dir(&shallow);
    std::fs::write(shallow.join("seen.conf"), "#include \"/elsewhere\";\n").unwrap();
    let r = scan_tree(&t).await;
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert!(r.include);
    // In the lists, a directory inside `partial/` is not entered.
    let t = Tree::new();
    dir(&t.lists.join("partial/sub"));
    assert!(
        scan_tree(&t)
            .await
            .problems
            .iter()
            .any(|p| p.contains("partial/sub is a directory too deep"))
    );
}

/// Review P102-C4: a keyring target that changes type while the
/// simulation runs leaves the second scan incomplete.
#[tokio::test]
async fn keyring_target_changing_type_during_the_pass_incomplete() {
    let t = Tree::new();
    let target = t.keyrings.join("k.gpg");
    std::fs::write(&target, "key").unwrap();
    std::os::unix::fs::symlink(&target, t.etc.join("trusted.gpg.d/k.gpg")).unwrap();
    t.stamp();
    assert!(scan_tree(&t).await.problems.is_empty());
    let moved = target.clone();
    let f = commands(SETTINGS_OK, SUMMARY_ZERO, 0, move || {
        std::fs::remove_file(&moved).unwrap();
        std::fs::create_dir(&moved).unwrap();
    });
    let c = run(&t, &f, Utc::now()).await;
    assert!(
        reason(&c).contains("missing or not a regular file"),
        "{c:?}"
    );
}

#[test]
fn held_and_removal_lists_bounded_but_counted() {
    let mut out = String::from("The following packages have been kept back:\n");
    for i in 0..250 {
        out.push_str(&format!("  held{i}\n"));
    }
    for i in 0..250 {
        out.push_str(&format!("Remv gone{i} [1]\n"));
    }
    out.push_str("0 upgraded, 0 newly installed, 250 to remove and 250 not upgraded.\n");
    let s = parse_simulation(&out, Some(0), false);
    assert_eq!(s.unusable, None);
    assert_eq!((s.held.len(), s.held_count), (200, 250));
    assert_eq!((s.removals.len(), s.removal_lines), (200, 250));
}

/// The windows' edges: a refresh exactly 36 hours old is still current,
/// and settings exactly 2 hours older than the stamp are old enough.
#[test]
fn refresh_and_settings_windows_inclusive() {
    let stamp_at = DateTime::from_timestamp(STAMP.sec, u32::try_from(STAMP.nsec).unwrap()).unwrap();
    let mut r = base();
    r.settings_time = Some(Time {
        sec: STAMP.sec - 2 * 3600,
        nsec: STAMP.nsec,
    });
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let at = |now| judge(&r, &r, &parse_settings(SETTINGS_OK), &sim, now);
    assert!(matches!(
        at(stamp_at + TimeDelta::hours(36)),
        OsClaim::NoNewer { .. }
    ));
    assert_eq!(
        reason(&at(stamp_at
            + TimeDelta::hours(36)
            + TimeDelta::nanoseconds(1))),
        reasons::STALE
    );
    assert!(matches!(at(stamp_at), OsClaim::NoNewer { .. }));
    assert_eq!(
        reason(&at(stamp_at - TimeDelta::nanoseconds(1))),
        reasons::FUTURE
    );
}

// --- VM stage A: `auxfiles/` ---------------------------------------------------

/// A tree as Debian 13's `mirror+file` sources leave it: a mirror list
/// under `/etc/apt/mirrors/`, and a link to it in `lists/auxfiles/`.
fn mirror_tree() -> (Tree, PathBuf) {
    let t = Tree::new();
    dir(&t.etc.join("mirrors"));
    std::fs::write(
        t.etc.join("mirrors/debian.list"),
        "http://example.invalid/debian\n",
    )
    .unwrap();
    dir(&t.lists.join("auxfiles"));
    let link = t.lists.join("auxfiles/_etc_apt_mirrors_debian.list");
    std::os::unix::fs::symlink(t.etc.join("mirrors/debian.list"), &link).unwrap();
    (t, link)
}

/// Links in `auxfiles/` to a mirror list the settings scan read are
/// accepted, and apt recreating them after the stamp does not stop *No
/// newer*.
#[tokio::test]
async fn auxfiles_links_to_settings_read_accepted() {
    let (t, link) = mirror_tree();
    let stamp = t.stamp();
    let r = scan_tree(&t).await;
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    // apt recreates the link, and so changes its directory, after the
    // stamp.
    for _ in 0..400 {
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(t.etc.join("mirrors/debian.list"), &link).unwrap();
        if ctime(&link) > ctime(&stamp) && ctime(&t.lists.join("auxfiles")) > ctime(&stamp) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ctime(&link) > ctime(&stamp));
    assert!(ctime(&t.lists.join("auxfiles")) > ctime(&stamp));
    assert!(matches!(
        zero_with_old_settings(&t, SETTINGS_OK).await,
        OsClaim::NoNewer { .. }
    ));
    // An index written after the stamp still blocks it.
    let index = t.lists.join("example.invalid_dists_stable_InRelease");
    std::fs::write(&index, "newer").unwrap();
    later_than(&index, &[&stamp]);
    assert_eq!(
        reason(&zero_with_old_settings(&t, SETTINGS_OK).await),
        reasons::LISTS
    );
}

/// Anything else in or as `auxfiles/` makes the scan incomplete, or is
/// held to the rule for every other entry.
#[tokio::test]
async fn auxfiles_anything_else_refused() {
    fn outside(t: &Tree) -> PathBuf {
        t.etc.parent().unwrap().join("outside.list")
    }
    type Make = Box<dyn Fn(&Tree, &Path)>;
    let cases: Vec<(&str, Make)> = vec![
        (
            "outside /etc/apt",
            Box::new(|t, l| {
                std::fs::write(outside(t), "x").unwrap();
                std::os::unix::fs::symlink(outside(t), l).unwrap();
            }),
        ),
        (
            "missing in /etc/apt",
            Box::new(|t, l| {
                std::os::unix::fs::symlink(t.etc.join("mirrors/absent.list"), l).unwrap();
            }),
        ),
        (
            "relative",
            Box::new(|_, l| {
                std::os::unix::fs::symlink("../../etc-apt/mirrors/debian.list", l).unwrap();
            }),
        ),
        (
            "to a directory in /etc/apt",
            Box::new(|t, l| {
                std::os::unix::fs::symlink(t.etc.join("mirrors"), l).unwrap();
            }),
        ),
        (
            "a regular file",
            Box::new(|_, l| std::fs::write(l, "index").unwrap()),
        ),
        ("a directory", Box::new(|_, l| dir(l))),
    ];
    for (name, make) in cases {
        let (t, link) = mirror_tree();
        std::fs::remove_file(&link).unwrap();
        make(&t, &link);
        let r = scan_tree(&t).await;
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("auxfiles/_etc_apt_mirrors_debian.list")),
            "{name}: {:?}",
            r.problems
        );
    }
    // Link texts that only resemble an exact absolute path, or that name a
    // sibling of `/etc/apt` sharing its prefix.
    for text in [
        |t: &Tree| format!("{}//mirrors/debian.list", t.etc.display()),
        |t: &Tree| format!("{}/./mirrors/debian.list", t.etc.display()),
        |t: &Tree| format!("{}/mirrors/../mirrors/debian.list", t.etc.display()),
        |t: &Tree| format!("{}-other/mirrors/debian.list", t.etc.display()),
    ] {
        let (t, link) = mirror_tree();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(text(&t), &link).unwrap();
        let r = scan_tree(&t).await;
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("does not link to an APT setting")),
            "{}: {:?}",
            text(&t),
            r.problems
        );
    }
    // `auxfiles` itself a link, or a regular file made before the stamp:
    // the scan is incomplete (review P105-C1).
    let t = Tree::new();
    std::os::unix::fs::symlink(t.etc.clone(), t.lists.join("auxfiles")).unwrap();
    assert!(
        scan_tree(&t)
            .await
            .problems
            .iter()
            .any(|p| p.contains("auxfiles is not a directory"))
    );
    let t = Tree::new();
    std::fs::write(t.lists.join("auxfiles"), "index").unwrap();
    t.stamp();
    let c = zero_with_old_settings(&t, SETTINGS_OK).await;
    assert!(
        reason(&c).starts_with("the APT scan was incomplete") && reason(&c).contains("auxfiles"),
        "{c:?}"
    );
}

/// Review P105-C2: recreating links inside `auxfiles/` leaves the lists
/// root's own times alone; a change to `auxfiles/` between the scans
/// changes the identity; its entries are held to the one-filesystem
/// check; and a linked setting is covered by the settings scan.
#[tokio::test]
async fn auxfiles_stays_in_identity_device_and_settings() {
    use std::os::unix::fs::MetadataExt;
    let (t, link) = mirror_tree();
    let stamp = t.stamp();
    let root_times = |t: &Tree| {
        let m = std::fs::metadata(&t.lists).unwrap();
        (m.ctime(), m.ctime_nsec(), m.mtime(), m.mtime_nsec())
    };
    let before_root = root_times(&t);
    let before = scan_tree(&t).await;
    std::thread::sleep(Duration::from_millis(20));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(t.etc.join("mirrors/debian.list"), &link).unwrap();
    assert_eq!(root_times(&t), before_root, "the lists root is untouched");
    let after = scan_tree(&t).await;
    assert_ne!(before.lists_identity, after.lists_identity);
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let mut b = before.clone();
    let mut a = after.clone();
    for r in [&mut b, &mut a] {
        r.settings_time = Some(Time {
            sec: r.stamp.as_ref().unwrap().ctime.sec - 3 * 3600,
            nsec: 0,
        });
    }
    let c = judge(&b, &a, &parse_settings(SETTINGS_OK), &sim, Utc::now());
    assert_eq!(reason(&c), reasons::CHANGED);
    // An `auxfiles/` entry on another device.
    let mut r = after.clone();
    r.settings_time = a.settings_time;
    if let Some(e) = r.lists.iter_mut().find(|e| e.path.starts_with("auxfiles/")) {
        e.dev += 1;
    }
    assert_eq!(
        reason(&judge(
            &r,
            &r,
            &parse_settings(SETTINGS_OK),
            &sim,
            Utc::now()
        )),
        reasons::DEVICES
    );
    // The linked setting's `#include` and times are the settings scan's.
    std::fs::write(
        t.etc.join("mirrors/debian.list"),
        "#include \"/elsewhere\";\n",
    )
    .unwrap();
    later_than(&t.etc.join("mirrors/debian.list"), &[&stamp]);
    let r = scan_tree(&t).await;
    assert!(r.include);
    let (sec, nsec) = ctime(&t.etc.join("mirrors/debian.list"));
    assert!(r.settings_time >= Some(Time { sec, nsec }));
}

// --- Owner decision 2026-10-29: `partial/` through one sudo rule ----------------

/// Scans `t` with `partial/` unreadable to this account, the sudo listing
/// answering `answer`; the claim for a zero-update simulation.
async fn with_sudo_partial(
    answer: Result<CmdOutput, TransportError>,
) -> (AptReads, OsClaim, Vec<Vec<String>>) {
    let t = Tree::new();
    // As apt leaves it, before the refresh is recorded (the guard opens it
    // again if the case fails).
    let _open = reopen::Reopen::close(t.lists.join("partial"), 0o000, 0o755);
    t.stamp();
    let cmd = ProbeRegistry::builtin().os_argv("apt-partial").unwrap();
    let f = FakeTransport::new(move |_, argv| {
        assert_eq!(argv[0], "sudo", "only the sudo listing runs: {argv:?}");
        answer.clone()
    });
    let (host, env) = (local(), FixedEnv::standard(None));
    let r = Reader {
        transport: &f,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    let mut reads = scan(
        &r,
        &t.roots(),
        ProbeRegistry::builtin().apt_stamps(),
        Some(&cmd),
    )
    .await
    .unwrap();
    std::fs::set_permissions(
        t.lists.join("partial"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let s = reads.stamp.as_ref().expect("a stamp").ctime;
    reads.settings_time = Some(Time {
        sec: s.sec - 3 * 3600,
        nsec: 0,
    });
    let sim = parse_simulation(SUMMARY_ZERO, Some(0), false);
    let c = judge(
        &reads,
        &reads,
        &parse_settings(SETTINGS_OK),
        &sim,
        Utc::now(),
    );
    let calls = f.calls().into_iter().map(|(_, a)| a).collect();
    (reads, c, calls)
}

fn sudo_out(code: i32, stdout: &str, stderr: &str) -> Result<CmdOutput, TransportError> {
    Ok(CmdOutput {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
        program_path: None,
    })
}

/// An empty listing through the owner's rule allows *No newer*; the
/// command is exactly the registry's.
#[tokio::test]
async fn partial_listed_with_sudo_rule_empty_allows_no_newer() {
    if nix::unistd::geteuid().is_root() {
        skip::report(
            "the whole test",
            "it runs as root, which reads `partial/` whatever its mode, so the case does not arise",
        );
        return;
    }
    let (reads, c, calls) = with_sudo_partial(sudo_out(0, "", "")).await;
    assert!(reads.problems.is_empty(), "{:?}", reads.problems);
    assert!(matches!(c, OsClaim::NoNewer { .. }), "{c:?}");
    assert_eq!(
        calls,
        [[
            "sudo",
            "-n",
            "/usr/bin/ls",
            "-1A",
            "/var/lib/apt/lists/partial"
        ]]
    );
}

#[tokio::test]
async fn partial_listed_with_sudo_rule_not_empty_blocks_no_newer() {
    if nix::unistd::geteuid().is_root() {
        skip::report(
            "the whole test",
            "it runs as root, which reads `partial/` whatever its mode, so the case does not arise",
        );
        return;
    }
    let (reads, c, _) = with_sudo_partial(sudo_out(0, "example_Packages\n", "")).await;
    assert!(reads.partial_nonempty);
    assert_eq!(reason(&c), reasons::LISTS);
}

/// Without the rule, sudo -n refuses: the scan is incomplete and says
/// which command to allow.
#[tokio::test]
async fn partial_without_sudo_rule_names_the_command() {
    if nix::unistd::geteuid().is_root() {
        skip::report(
            "the whole test",
            "it runs as root, which reads `partial/` whatever its mode, so the case does not arise",
        );
        return;
    }
    for answer in [
        sudo_out(1, "", "sudo: a password is required\n"),
        Err(TransportError::NotFound),
    ] {
        let (_, c, _) = with_sudo_partial(answer).await;
        assert!(
            reason(&c).contains("sudo -n /usr/bin/ls -1A /var/lib/apt/lists/partial"),
            "{c:?}"
        );
    }
}

/// A readable `partial/` never runs sudo.
#[tokio::test]
async fn readable_partial_never_runs_sudo() {
    let t = Tree::new();
    let cmd = ProbeRegistry::builtin().os_argv("apt-partial").unwrap();
    let f = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let (host, env) = (local(), FixedEnv::standard(None));
    let r = Reader {
        transport: &f,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: None,
    };
    let reads = scan(
        &r,
        &t.roots(),
        ProbeRegistry::builtin().apt_stamps(),
        Some(&cmd),
    )
    .await
    .unwrap();
    assert!(reads.problems.is_empty(), "{:?}", reads.problems);
}

// --- Reviews P107, P108: the sudo listing through a whole pass ----------------

/// A whole evidence pass on a simulated SSH host, as any account sees it.
/// The staged helper reads the synthetic trees, but reports `partial/` as
/// unreadable, so the sudo listing is needed in each scan whatever account
/// runs the test. It also reports `/etc/apt` three hours older than the
/// stamp, as on a settled host, so every other condition for *No newer*
/// holds (review P108-C1). With `other_problem`, it also marks another
/// lists entry unreadable (review P108-C2). `answers` are the sudo
/// listing's, in order. Returns the claim, and each sudo call's
/// destination (`user@host:port`) and argv.
async fn remote_pass(
    answers: Vec<Result<CmdOutput, TransportError>>,
    other_problem: bool,
) -> (OsClaim, Vec<(String, Vec<String>)>) {
    use std::sync::Mutex;
    use ud_adapters::helper::{Platform, StagedHelper};
    let t = Tree::new();
    let stamp = t.stamp();
    let (sec, _) = ctime(&stamp);
    let old = Time {
        sec: sec - 3 * 3600,
        nsec: 0,
    };
    let lists = t.lists.to_str().unwrap().to_owned();
    let etc = t.etc.to_str().unwrap().to_owned();
    let sha = "c".repeat(64);
    let staged = StagedHelper {
        platform: Platform::LinuxX86_64,
        sha256: sha.clone(),
        path: "/home/deploy/.cache/update-desk/helper/cccc/ud-read-helper".into(),
        hash_program: "sha256sum".into(),
    };
    let answers = Mutex::new(answers.into_iter());
    type Calls = std::sync::Arc<Mutex<Vec<(String, Vec<String>)>>>;
    let sudo_to: Calls = Default::default();
    let seen = sudo_to.clone();
    let ok = |s: &str| sudo_out(0, s, "");
    let f = FakeTransport::new(move |dest, argv| match argv[0].as_str() {
        "sha256sum" => ok(&format!("{sha} *x\n")),
        "apt-config" => ok(SETTINGS_OK),
        "env" => ok(SUMMARY_ZERO),
        "sudo" => {
            let to = match &dest.transport {
                ud_core::hosts::Transport::Ssh {
                    user, host, port, ..
                } => format!("{user}@{}:{port}", host.argv_form()),
                ud_core::hosts::Transport::Local => "local".into(),
            };
            seen.lock().unwrap().push((to, argv.to_vec()));
            answers
                .lock()
                .unwrap()
                .next()
                .expect("no more sudo listings expected")
        }
        other => panic!("ran {other}"),
    })
    .with_input_handler(move |_, argv, input| {
        use ud_read::{OpResult, Outcome};
        assert_eq!(argv[0], "sh", "the helper's use script");
        let req: ud_read::Request = serde_json::from_slice(input).unwrap();
        let mut resp = ud_read::serve(&req);
        for r in &mut resp.results {
            match r {
                OpResult::Ok(Outcome::Listing(l)) if req.root == lists => {
                    l.entries.retain(|e| !e.path.starts_with("partial/"));
                    l.partial.push(ud_read::Partial {
                        path: "partial".into(),
                        problem: ud_read::Problem::Unreadable,
                    });
                    if other_problem {
                        l.partial.push(ud_read::Partial {
                            path: "example.invalid_dists_stable_InRelease".into(),
                            problem: ud_read::Problem::Unreadable,
                        });
                    }
                }
                OpResult::Ok(Outcome::Listing(l)) if req.root == etc => {
                    for e in &mut l.entries {
                        e.mtime = old;
                        e.ctime = old;
                    }
                }
                OpResult::Ok(Outcome::Entry(e)) if req.root == etc => {
                    e.mtime = old;
                    e.ctime = old;
                }
                _ => {}
            }
        }
        ok(&serde_json::to_string(&resp).unwrap())
    });
    let remote = HostSpec::ssh(
        "demo-remote",
        "Demo remote",
        "deploy",
        "remote.example.test",
        Some(2222),
        None,
    )
    .unwrap();
    let env = FixedEnv::standard(None);
    let r = Reader {
        transport: &f,
        host: &remote,
        staged: Some(staged),
        env: &env,
        timeout: T,
        deny: None,
    };
    let c = evidence(&r, &t.roots(), &ProbeRegistry::builtin(), Utc::now())
        .await
        .unwrap();
    let calls = sudo_to.lock().unwrap().clone();
    (c, calls)
}

const SUDO_ARGV: [&str; 5] = [
    "sudo",
    "-n",
    "/usr/bin/ls",
    "-1A",
    "/var/lib/apt/lists/partial",
];

/// Each scan runs the listing on the row's own host and account, so twice
/// in a pass. Empty in both allows *No newer*; not empty in both refuses
/// it for the lists.
#[tokio::test]
async fn sudo_listing_runs_in_both_scans_on_the_rows_host() {
    let (c, sudo) = remote_pass(vec![sudo_out(0, "", ""), sudo_out(0, "", "")], false).await;
    assert!(matches!(c, OsClaim::NoNewer { .. }), "{c:?}");
    assert_eq!(sudo.len(), 2);
    for (to, argv) in &sudo {
        assert_eq!(to, "deploy@remote.example.test:2222");
        assert_eq!(argv, &SUDO_ARGV);
    }
    let not_empty = || sudo_out(0, "example_Packages\n", "");
    let (c, _) = remote_pass(vec![not_empty(), not_empty()], false).await;
    assert_eq!(reason(&c), reasons::LISTS, "{c:?}");
}

/// partial/ empty in one scan and not in the other: the scans disagree.
#[tokio::test]
async fn sudo_listing_changing_between_scans_blocks_no_newer() {
    for answers in [
        vec![sudo_out(0, "", ""), sudo_out(0, "x_Packages\n", "")],
        vec![sudo_out(0, "x_Packages\n", ""), sudo_out(0, "", "")],
    ] {
        let (c, _) = remote_pass(answers, false).await;
        assert_eq!(reason(&c), reasons::CHANGED, "{c:?}");
    }
}

/// Anything but exit 0 with output captured whole leaves the scan
/// incomplete, naming the command.
#[tokio::test]
async fn sudo_listing_failures_leave_the_scan_incomplete() {
    for fail in [
        Err(TransportError::OutputTooLarge),
        Err(TransportError::Timeout),
        Ok(CmdOutput {
            code: None,
            stdout: String::new(),
            stderr: String::new(),
            program_path: None,
        }),
        sudo_out(2, "", "ls: cannot open directory\n"),
    ] {
        let (c, _) = remote_pass(vec![fail.clone(), fail], false).await;
        assert!(
            reason(&c).contains("sudo -n /usr/bin/ls -1A /var/lib/apt/lists/partial"),
            "{c:?}"
        );
    }
}

/// Only partial/'s own unreadable mark is replaced: another problem in
/// the same listing still makes the pass incomplete, though the sudo
/// listing succeeded empty (review P108-C2).
#[tokio::test]
async fn other_listing_problems_still_block_with_sudo() {
    let (c, sudo) = remote_pass(vec![sudo_out(0, "", ""), sudo_out(0, "", "")], true).await;
    assert_eq!(sudo.len(), 2);
    assert!(
        reason(&c).starts_with("the APT scan was incomplete")
            && reason(&c).contains("example.invalid_dists_stable_InRelease"),
        "{c:?}"
    );
}
