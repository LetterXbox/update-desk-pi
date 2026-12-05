//! PLAN Task 21d, on synthetic Homebrew trees in a temporary directory:
//! the Cellar and Caskroom readers, the receipt checks and app ownership
//! (DESIGN 3.7.1). Nothing runs `brew`.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use ud_adapters::brew::{
    AppOwner, CaskReceipt, CaskState, Reader, Reading, app_owner, app_record_owner, apps,
    cask_index, cask_ownership_certain, cask_version, formula_inventory, formula_version,
    inventory,
};
use ud_adapters::helper::{Platform, StagedHelper};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv};
use ud_core::hosts::HostSpec;

const T: Duration = Duration::from_secs(20);

struct Tree {
    _dir: tempfile::TempDir,
    prefix: PathBuf,
    apps: PathBuf,
}

impl Tree {
    fn new() -> Tree {
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let prefix = dir.path().join("homebrew");
        let apps = dir.path().join("Applications");
        for d in ["Cellar", "Caskroom", "opt"] {
            std::fs::create_dir_all(prefix.join(d)).unwrap();
        }
        std::fs::create_dir_all(&apps).unwrap();
        Tree {
            _dir: dir,
            prefix,
            apps,
        }
    }

    fn p(&self) -> &str {
        self.prefix.to_str().unwrap()
    }

    fn a(&self) -> &str {
        self.apps.to_str().unwrap()
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.prefix.join(rel)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.at(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn formula(&self, name: &str, keg: &str) {
        let v = keg.split('_').next().unwrap();
        self.write(
            &format!("Cellar/{name}/{keg}/INSTALL_RECEIPT.json"),
            &format!(
                r#"{{"source":{{"spec":"stable","versions":{{"stable":"{v}"}}}},"installed_on_request":true,"poured_from_bottle":true}}"#
            ),
        );
        std::fs::create_dir_all(self.at(&format!("Cellar/{name}/{keg}/bin"))).unwrap();
    }

    /// A cask with a caskfile and, if given, a receipt.
    fn cask(&self, token: &str, version: &str, ts: &str, receipt: Option<&str>) {
        self.write(
            &format!("Caskroom/{token}/.metadata/{version}/{ts}/Casks/{token}.json"),
            "{}",
        );
        if let Some(r) = receipt {
            self.write(
                &format!("Caskroom/{token}/.metadata/INSTALL_RECEIPT.json"),
                r,
            );
        }
    }

    fn app(&self, bundle: &str) {
        std::fs::create_dir_all(self.apps.join(bundle).join("Contents")).unwrap();
    }
}

fn cask_receipt(version: &str, artifacts: &str) -> String {
    format!(r#"{{"source":{{"version":"{version}"}},"uninstall_artifacts":{artifacts}}}"#)
}

const TS: &str = "20261001120000.000";

fn local() -> HostSpec {
    HostSpec::local("demo-local", "Demo local").unwrap()
}

fn nothing_runs() -> FakeTransport {
    FakeTransport::new(|_, argv| panic!("ran {argv:?}"))
}

fn env() -> FixedEnv {
    FixedEnv::standard(None)
}

macro_rules! reader {
    ($t:expr, $host:expr, $staged:expr, $env:expr) => {
        Reader {
            transport: $t,
            host: $host,
            staged: $staged,
            env: $env,
            timeout: T,
            deny: None,
        }
    };
}

#[tokio::test]
async fn formula_and_cask_read_from_records() {
    let t = Tree::new();
    t.formula("wget", "1.24.5_1");
    t.cask(
        "example-app",
        "2.1.0,4567",
        TS,
        Some(&cask_receipt("2.1.0,4567", r#"[{"app":["Example.app"]}]"#)),
    );
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    assert_eq!(
        formula_version(&r, t.p(), "wget").await.unwrap(),
        Reading::Version("1.24.5".into())
    );
    assert_eq!(
        cask_version(&r, t.p(), "example-app").await.unwrap(),
        Reading::Version("2.1.0".into())
    );
    assert_eq!(
        formula_version(&r, t.p(), "absent").await.unwrap(),
        Reading::NotInstalled
    );
    assert_eq!(
        cask_version(&r, t.p(), "absent").await.unwrap(),
        Reading::NotInstalled
    );
    let inv = formula_inventory(&r, t.p()).await.unwrap();
    assert!(inv.complete(), "{inv:?}");
    assert_eq!(inv.formulae[0].version.as_deref(), Some("1.24.5"));
}

/// Locally nothing runs at all; on a remote host only the hash check and
/// the staged helper run, and the helper is given requests on stdin.
#[tokio::test]
async fn brew_reads_never_run_brew() {
    let t = Tree::new();
    t.formula("wget", "1.24.5");
    t.cask("example-app", "2.1.0", TS, None);
    t.app("Example.app");
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    inventory(&r, t.p(), t.a()).await.unwrap();
    formula_version(&r, t.p(), "wget").await.unwrap();
    cask_version(&r, t.p(), "example-app").await.unwrap();
    assert!(fake.calls().is_empty());
    // A remote host: a fake that answers the hash program and serves the
    // helper's requests from the same tree.
    let staged = StagedHelper {
        platform: Platform::MacosAarch64,
        sha256: "a".repeat(64),
        path: "/Users/owner/.cache/update-desk/helper/aaaa/ud-read-helper".into(),
        hash_program: "shasum".into(),
    };
    let path = staged.path.clone();
    let sha = staged.sha256.clone();
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "mac.example.test",
        None,
        None,
    )
    .unwrap();
    let fake = FakeTransport::new(move |_, argv| {
        assert_eq!(argv[0], "shasum", "only the hash check runs: {argv:?}");
        Ok(CmdOutput {
            code: Some(0),
            stdout: format!("{sha} *x\n"),
            stderr: String::new(),
            program_path: None,
        })
    })
    .with_input_handler(move |_, argv, input| {
        // Only the helper reads, started by the fixed use script.
        assert_eq!((argv[0].as_str(), argv.last()), ("sh", Some(&path)));
        let req: ud_read::Request = serde_json::from_slice(input).unwrap();
        Ok(CmdOutput {
            code: Some(0),
            stdout: serde_json::to_string(&ud_read::serve(&req)).unwrap(),
            stderr: String::new(),
            program_path: None,
        })
    });
    let r = reader!(&fake, &remote, Some(staged), &env);
    let inv = inventory(&r, t.p(), t.a()).await.unwrap();
    assert_eq!(inv.formulae.formulae[0].name, "wget");
    assert_eq!(
        formula_version(&r, t.p(), "wget").await.unwrap(),
        Reading::Version("1.24.5".into())
    );
    let calls = fake.calls();
    assert!(!calls.is_empty());
    assert!(
        calls
            .iter()
            .all(|(_, a)| a[0] == "shasum" || (a[0] == "sh" && a[4].ends_with("/ud-read-helper")))
    );
    // Each helper run is preceded by its hash check.
    for w in calls.windows(2) {
        if w[1].1[0] == "sh" {
            assert_eq!(w[0].1[0], "shasum");
        }
    }
    // Unstaged: reader unavailable, nothing runs.
    let none = nothing_runs();
    let r = reader!(&none, &remote, None, &env);
    assert!(formula_version(&r, t.p(), "wget").await.is_err());
    assert!(none.calls().is_empty());
}

#[tokio::test]
async fn symlinked_or_missing_cellar_or_caskroom_incomplete() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for how in ["missing", "symlink"] {
        let t = Tree::new();
        let elsewhere = t.prefix.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("wget/1.0")).unwrap();
        for d in ["Cellar", "Caskroom"] {
            std::fs::remove_dir(t.at(d)).unwrap();
            if how == "symlink" {
                std::os::unix::fs::symlink(&elsewhere, t.at(d)).unwrap();
            }
        }
        let inv = formula_inventory(&r, t.p()).await.unwrap();
        assert!(!inv.complete() && inv.formulae.is_empty(), "{how}");
        let idx = cask_index(&r, t.p()).await.unwrap();
        assert!(!idx.complete() && !idx.root_ok, "{how}");
        assert!(!cask_ownership_certain(&idx));
        // An empty result never stands for an empty Cellar.
        assert!(matches!(
            formula_version(&r, t.p(), "wget").await.unwrap(),
            Reading::Unknown {
                class: "partial",
                ..
            }
        ));
        assert!(matches!(
            cask_version(&r, t.p(), "example").await.unwrap(),
            Reading::Unknown {
                class: "partial",
                ..
            }
        ));
    }
    // A prefix that is itself a link is never entered.
    let t = Tree::new();
    let link = t.prefix.parent().unwrap().join("linked-prefix");
    std::os::unix::fs::symlink(&t.prefix, &link).unwrap();
    let inv = formula_inventory(&r, link.to_str().unwrap()).await.unwrap();
    assert!(!inv.complete());
}

#[tokio::test]
async fn rack_or_keg_of_wrong_type_partial() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    t.formula("good", "1.0");
    // A file where a rack should be; a rack with an invalid name; a link
    // and a file where kegs should be.
    t.write("Cellar/stray-file", "");
    std::fs::create_dir_all(t.at("Cellar/Bad_Name")).unwrap();
    t.formula("mixed", "2.0");
    std::os::unix::fs::symlink("/nonexistent", t.at("Cellar/mixed/2.1")).unwrap();
    t.write("Cellar/mixed/notes.txt", "");
    let inv = formula_inventory(&r, t.p()).await.unwrap();
    assert!(!inv.complete());
    let joined = inv.problems.join("\n");
    for p in [
        "Cellar/stray-file",
        "Cellar/Bad_Name",
        "Cellar/mixed/2.1",
        "Cellar/mixed/notes.txt",
    ] {
        assert!(joined.contains(p), "{p}: {joined}");
    }
    let good = inv.formulae.iter().find(|f| f.name == "good").unwrap();
    assert_eq!(good.version.as_deref(), Some("1.0"));
    assert!(matches!(
        formula_version(&r, t.p(), "mixed").await.unwrap(),
        Reading::Unknown {
            class: "partial",
            ..
        }
    ));
}

#[tokio::test]
async fn nonregular_or_linked_receipt_partial() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for how in ["symlink", "fifo", "dir", "hardlink", "missing"] {
        let t = Tree::new();
        t.formula("wget", "1.0");
        let receipt = t.at("Cellar/wget/1.0/INSTALL_RECEIPT.json");
        let other = t.prefix.parent().unwrap().join("other.json");
        std::fs::write(&other, r#"{"source":{"versions":{"stable":"1.0"}}}"#).unwrap();
        std::fs::remove_file(&receipt).unwrap();
        match how {
            "symlink" => std::os::unix::fs::symlink(&other, &receipt).unwrap(),
            "fifo" => {
                nix::unistd::mkfifo(&receipt, nix::sys::stat::Mode::from_bits(0o600).unwrap())
                    .unwrap()
            }
            "dir" => std::fs::create_dir(&receipt).unwrap(),
            "hardlink" => std::fs::hard_link(&other, &receipt).unwrap(),
            _ => {}
        }
        let inv = formula_inventory(&r, t.p()).await.unwrap();
        assert!(!inv.complete(), "{how}");
        assert_eq!(inv.formulae[0].version, None, "{how}");
        assert!(
            matches!(
                formula_version(&r, t.p(), "wget").await.unwrap(),
                Reading::Unknown {
                    class: "parse_failed",
                    ..
                }
            ),
            "{how}"
        );
    }
}

#[tokio::test]
async fn rack_and_keg_caps_partial() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    for i in 0..21 {
        t.formula("many", &format!("1.{i}"));
    }
    let inv = formula_inventory(&r, t.p()).await.unwrap();
    assert!(!inv.complete());
    let many = &inv.formulae[0];
    assert_eq!((many.version.as_ref(), many.kegs.len()), (None, 20));
    assert!(inv.problems.join(" ").contains("more than 20 kegs"));
    assert!(matches!(
        formula_version(&r, t.p(), "many").await.unwrap(),
        Reading::Unknown {
            class: "partial",
            ..
        }
    ));
    // More than 2000 racks: the rest is not read.
    let t = Tree::new();
    for i in 0..2001 {
        std::fs::create_dir(t.at(&format!("Cellar/f{i:04}"))).unwrap();
    }
    let inv = formula_inventory(&r, t.p()).await.unwrap();
    assert!(!inv.complete());
    assert!(
        inv.problems.iter().any(|p| p.contains("Capped")),
        "{:?}",
        &inv.problems[..1]
    );
    assert!(inv.formulae.len() <= 2000);
}

#[tokio::test]
async fn multiple_kegs_need_opt_link() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    t.formula("python", "3.12.1");
    t.formula("python", "3.13.0_1");
    // No link: unknown.
    assert!(matches!(
        formula_version(&r, t.p(), "python").await.unwrap(),
        Reading::Unknown {
            class: "opt_link_missing",
            ..
        }
    ));
    // A link of any other shape: unknown.
    for wrong in [
        "/opt/homebrew/Cellar/python/3.13.0_1",
        "../Cellar/python/3.13.0_1/",
        "../Cellar/python/3.14",
        "../../Cellar/python/3.13.0_1",
    ] {
        let _ = std::fs::remove_file(t.at("opt/python"));
        std::os::unix::fs::symlink(wrong, t.at("opt/python")).unwrap();
        assert!(
            matches!(
                formula_version(&r, t.p(), "python").await.unwrap(),
                Reading::Unknown { .. }
            ),
            "{wrong}"
        );
    }
    std::fs::remove_file(t.at("opt/python")).unwrap();
    std::os::unix::fs::symlink("../Cellar/python/3.13.0_1", t.at("opt/python")).unwrap();
    assert_eq!(
        formula_version(&r, t.p(), "python").await.unwrap(),
        Reading::Version("3.13.0".into())
    );
    // The inventory lists it without a version.
    let inv = formula_inventory(&r, t.p()).await.unwrap();
    assert_eq!(inv.formulae[0].version, None);
    assert_eq!(inv.formulae[0].kegs.len(), 2);
}

#[tokio::test]
async fn receipt_only_or_empty_cask_uncertain() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    // Receipt only.
    t.write(
        "Caskroom/receipt-only/.metadata/INSTALL_RECEIPT.json",
        &cask_receipt("1.0", "[]"),
    );
    // Empty token directory.
    std::fs::create_dir_all(t.at("Caskroom/empty")).unwrap();
    // Hidden entries only.
    std::fs::create_dir_all(t.at("Caskroom/hidden-only/.metadata/.cache")).unwrap();
    // A symlinked `.metadata`.
    std::fs::create_dir_all(t.at("Caskroom/linked-meta")).unwrap();
    std::os::unix::fs::symlink(
        t.at("Caskroom/receipt-only/.metadata"),
        t.at("Caskroom/linked-meta/.metadata"),
    )
    .unwrap();
    // A version entry that is a file.
    std::fs::create_dir_all(t.at("Caskroom/file-version/.metadata")).unwrap();
    t.write("Caskroom/file-version/.metadata/1.0", "");
    // Two versions with the same latest timestamp.
    t.cask("tie", "1.0", TS, None);
    t.cask("tie", "2.0", TS, None);
    // A bad timestamp name.
    t.write(
        "Caskroom/bad-ts/.metadata/1.0/yesterday/Casks/bad-ts.json",
        "{}",
    );
    let idx = cask_index(&r, t.p()).await.unwrap();
    for token in [
        "receipt-only",
        "empty",
        "hidden-only",
        "linked-meta",
        "file-version",
        "tie",
        "bad-ts",
    ] {
        let c = idx.casks.iter().find(|c| c.token == token).unwrap();
        assert!(matches!(c.state, CaskState::Uncertain(_)), "{token}: {c:?}");
        assert!(
            matches!(
                cask_version(&r, t.p(), token).await.unwrap(),
                Reading::Unknown {
                    class: "uncertain",
                    ..
                }
            ),
            "{token}"
        );
    }
    assert!(!cask_ownership_certain(&idx));
    // A symlinked token directory is reported, not a cask.
    std::os::unix::fs::symlink(t.at("Caskroom/tie"), t.at("Caskroom/linked-token")).unwrap();
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert_eq!(idx.symlinked, ["linked-token"]);
    assert!(idx.casks.iter().all(|c| c.token != "linked-token"));
}

#[tokio::test]
async fn caskfile_symlink_or_dir_uncertain() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for how in ["symlink", "dir", "none"] {
        let t = Tree::new();
        t.cask("example", "1.0", TS, None);
        let f = t.at(&format!(
            "Caskroom/example/.metadata/1.0/{TS}/Casks/example.json"
        ));
        std::fs::remove_file(&f).unwrap();
        match how {
            "symlink" => std::os::unix::fs::symlink("/nonexistent", &f).unwrap(),
            "dir" => std::fs::create_dir(&f).unwrap(),
            _ => {}
        }
        // A regular `.rb` after the first present caskfile does not help.
        t.write(
            &format!("Caskroom/example/.metadata/1.0/{TS}/Casks/example.rb"),
            "",
        );
        let got = cask_version(&r, t.p(), "example").await.unwrap();
        if how == "none" {
            // The first present one is then the `.rb`, which is regular.
            assert_eq!(got, Reading::Version("1.0".into()));
        } else {
            assert!(
                matches!(
                    got,
                    Reading::Unknown {
                        class: "uncertain",
                        ..
                    }
                ),
                "{how}: {got:?}"
            );
        }
    }
}

#[tokio::test]
async fn cask_record_reads_selected_version_or_uncertain() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    // An older version left behind; the greatest timestamp selects.
    t.cask("example", "1.0", "20250101000000.000", None);
    t.cask(
        "example",
        "2.0,99",
        "20260101000000.000",
        Some(&cask_receipt("2.0,99", "[]")),
    );
    assert_eq!(
        cask_version(&r, t.p(), "example").await.unwrap(),
        Reading::Version("2.0".into())
    );
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert!(matches!(
        &idx.casks[0].state,
        CaskState::Installed { version, version_dir, .. } if version == "2.0" && version_dir == "2.0,99"
    ));
    // Without a receipt the version stands.
    let t = Tree::new();
    t.cask("example", "3.1", TS, None);
    assert_eq!(
        cask_version(&r, t.p(), "example").await.unwrap(),
        Reading::Version("3.1".into())
    );
}

#[tokio::test]
async fn stale_or_wrong_typed_receipt_claims_nothing() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for receipt in [
        // Stale: for another version.
        cask_receipt("1.0", r#"[{"app":["Example.app"]}]"#),
        // Wrong-typed fields.
        r#"{"source":"2.0","uninstall_artifacts":[{"app":["Example.app"]}]}"#.into(),
        r#"{"source":{"version":2},"uninstall_artifacts":[]}"#.into(),
        // Not an object.
        r#"[{"app":["Example.app"]}]"#.into(),
        // Not JSON.
        "not json".into(),
    ] {
        let t = Tree::new();
        t.cask("example", "2.0", TS, Some(&receipt));
        t.app("Example.app");
        let idx = cask_index(&r, t.p()).await.unwrap();
        assert!(
            matches!(
                &idx.casks[0].state,
                CaskState::Installed {
                    receipt: CaskReceipt::Invalid(_),
                    ..
                }
            ),
            "{receipt}"
        );
        assert!(!idx.complete());
        assert_eq!(
            app_owner(&idx, "Example.app"),
            AppOwner::Unverified,
            "{receipt}"
        );
        assert!(matches!(
            cask_version(&r, t.p(), "example").await.unwrap(),
            Reading::Unknown {
                class: "parse_failed",
                ..
            }
        ));
    }
    // A formula receipt whose stable version contradicts its keg.
    let t = Tree::new();
    t.formula("wget", "1.0");
    t.write(
        "Cellar/wget/1.0/INSTALL_RECEIPT.json",
        r#"{"source":{"spec":"stable","versions":{"stable":"9.9"}}}"#,
    );
    assert!(matches!(
        formula_version(&r, t.p(), "wget").await.unwrap(),
        Reading::Unknown {
            class: "parse_failed",
            ..
        }
    ));
    // A legacy receipt with no fields is accepted for the version.
    t.write("Cellar/wget/1.0/INSTALL_RECEIPT.json", "{}");
    assert_eq!(
        formula_version(&r, t.p(), "wget").await.unwrap(),
        Reading::Version("1.0".into())
    );
}

/// A tree where ownership is certain: every cask states, explicitly and
/// completely, what it installs.
fn certain_tree() -> Tree {
    let t = Tree::new();
    t.cask(
        "example-app",
        "2.0",
        TS,
        Some(&cask_receipt(
            "2.0",
            r#"[{"app":["Example.app",{"target":"/Applications/Example Pro.app"}]},{"uninstall":[{"quit":"com.example.app"}]},{"zap":[{"trash":"~/Library/Example"}]}]"#,
        )),
    );
    t.cask(
        "tool-cask",
        "1.0",
        TS,
        Some(&cask_receipt("1.0", r#"[{"binary":["tool"]}]"#)),
    );
    t.app("Example Pro.app");
    t.app("Vendor.app");
    t
}

#[tokio::test]
async fn app_owned_by_cask_or_vendor_only_when_complete() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = certain_tree();
    let inv = inventory(&r, t.p(), t.a()).await.unwrap();
    assert!(inv.complete(), "{inv:?}");
    assert!(cask_ownership_certain(&inv.casks));
    assert_eq!(
        inv.apps,
        [
            (
                "Example Pro.app".to_owned(),
                AppOwner::HomebrewCask("example-app".into())
            ),
            ("Vendor.app".to_owned(), AppOwner::Vendor),
        ]
    );
    // One uncertain cask and nothing is vendor any more.
    std::fs::create_dir_all(t.at("Caskroom/half-installed")).unwrap();
    let inv = inventory(&r, t.p(), t.a()).await.unwrap();
    assert!(!cask_ownership_certain(&inv.casks));
    assert_eq!(inv.apps[1], ("Vendor.app".to_owned(), AppOwner::Unverified));
    // A claimed app is still the cask's.
    assert_eq!(inv.apps[0].1, AppOwner::HomebrewCask("example-app".into()));
}

#[tokio::test]
async fn missing_or_symlinked_caskroom_never_vendor() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for how in ["missing", "symlink"] {
        let t = certain_tree();
        let moved = t.prefix.parent().unwrap().join("moved");
        std::fs::rename(t.at("Caskroom"), &moved).unwrap();
        if how == "symlink" {
            std::os::unix::fs::symlink(&moved, t.at("Caskroom")).unwrap();
        }
        let inv = inventory(&r, t.p(), t.a()).await.unwrap();
        assert!(!inv.complete());
        assert!(
            inv.apps.iter().all(|(_, o)| *o == AppOwner::Unverified),
            "{how}"
        );
    }
}

#[tokio::test]
async fn receiptless_installed_cask_blocks_vendor() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = certain_tree();
    t.cask("no-receipt", "1.0", TS, None);
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert!(idx.complete(), "the version stands: {idx:?}");
    assert!(matches!(
        idx.casks
            .iter()
            .find(|c| c.token == "no-receipt")
            .unwrap()
            .state,
        CaskState::Installed {
            receipt: CaskReceipt::Absent,
            ..
        }
    ));
    assert!(!cask_ownership_certain(&idx));
    assert_eq!(app_owner(&idx, "Vendor.app"), AppOwner::Unverified);
}

#[tokio::test]
async fn malformed_app_list_blocks_vendor() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for list in [
        r#"{"app":["Example.app"]}"#,
        r#"[{"app":"Example.app"}]"#,
        r#"[{"app":[""]}]"#,
        r#"[{"app":["Example"]}]"#,
        r#"[{"app":["Example.app",{"target":"/Applications/Sub/Example.app"}]}]"#,
        r#"[{"app":["Example.app",{"target":"x.app","extra":1}]}]"#,
        r#"[{"app":[{"target":"Example.app"}]}]"#,
        r#"["app"]"#,
    ] {
        let t = certain_tree();
        t.cask("bad-list", "1.0", TS, Some(&cask_receipt("1.0", list)));
        let idx = cask_index(&r, t.p()).await.unwrap();
        assert!(!cask_ownership_certain(&idx), "{list}");
        assert_eq!(
            app_owner(&idx, "Vendor.app"),
            AppOwner::Unverified,
            "{list}"
        );
    }
}

#[tokio::test]
async fn empty_receipt_or_absent_or_null_artifacts_blocks_vendor() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for receipt in [
        "{}".to_owned(),
        r#"{"source":{"version":"1.0"}}"#.into(),
        r#"{"source":{"version":"1.0"},"uninstall_artifacts":null}"#.into(),
    ] {
        let t = certain_tree();
        t.cask("legacy", "1.0", TS, Some(&receipt));
        let idx = cask_index(&r, t.p()).await.unwrap();
        // Legacy: the version stands, but ownership is not stated.
        assert!(idx.complete(), "{receipt}");
        assert_eq!(
            cask_version(&r, t.p(), "legacy").await.unwrap(),
            Reading::Version("1.0".into())
        );
        assert!(!cask_ownership_certain(&idx), "{receipt}");
        // Record and listing alike.
        assert_eq!(app_owner(&idx, "Vendor.app"), AppOwner::Unverified);
        assert_eq!(
            app_record_owner(&idx, None, "Vendor.app"),
            AppOwner::Unverified
        );
    }
}

#[tokio::test]
async fn valid_empty_artifacts_list_accepted() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = certain_tree();
    t.cask("empty-list", "1.0", TS, Some(&cask_receipt("1.0", "[]")));
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert!(cask_ownership_certain(&idx));
    assert_eq!(app_owner(&idx, "Vendor.app"), AppOwner::Vendor);
}

#[tokio::test]
async fn pkg_installer_or_delete_artifacts_block_vendor() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for list in [
        r#"[{"pkg":["Example.pkg"]}]"#,
        r#"[{"installer":[{"script":"install.sh"}]}]"#,
        r#"[{"suite":["Example Suite"]}]"#,
        r#"[{"artifact":["Example.app",{"target":"/Applications/Example.app"}]}]"#,
        r#"[{"uninstall":[{"pkgutil":"com.example.pkg"}]}]"#,
        r#"[{"uninstall":[{"quit":"com.example","delete":"/Applications/Example.app"}]}]"#,
        r#"[{"something_new":["x"]}]"#,
    ] {
        let t = certain_tree();
        t.cask(
            "installer-cask",
            "1.0",
            TS,
            Some(&cask_receipt("1.0", list)),
        );
        let idx = cask_index(&r, t.p()).await.unwrap();
        assert!(idx.complete(), "{list}");
        assert!(!cask_ownership_certain(&idx), "{list}");
        assert_eq!(
            app_owner(&idx, "Vendor.app"),
            AppOwner::Unverified,
            "{list}"
        );
    }
}

/// One predicate decides for the per-record rule and the listing.
#[tokio::test]
async fn record_and_listing_ownership_agree() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    for broken in [false, true] {
        let t = certain_tree();
        if broken {
            t.cask("no-receipt", "1.0", TS, None);
        }
        let inv = inventory(&r, t.p(), t.a()).await.unwrap();
        for (bundle, listed) in &inv.apps {
            assert_eq!(
                app_record_owner(&inv.casks, None, bundle),
                *listed,
                "{bundle} broken={broken}"
            );
        }
    }
    // The per-record rule also needs the record's own token to be absent.
    let t = certain_tree();
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert_eq!(
        app_record_owner(&idx, Some("tool-cask"), "Vendor.app"),
        AppOwner::Unverified
    );
    assert_eq!(
        app_record_owner(&idx, Some("other"), "Vendor.app"),
        AppOwner::Vendor
    );
}

#[tokio::test]
async fn apps_beyond_the_cap_partial() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    for i in 0..201 {
        t.app(&format!("App{i:03}.app"));
    }
    let l = apps(&r, t.a()).await.unwrap();
    assert!(!l.problems.is_empty());
    assert_eq!(l.bundles.len(), 200);
}

/// Review P97-C4: a cask's `.metadata` holds at most 1,000 entries in
/// all, even when every directory in it is under that.
#[tokio::test]
async fn metadata_beyond_its_aggregate_cap_uncertain() {
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    let t = Tree::new();
    for v in ["1.0", "2.0"] {
        for i in 0..600 {
            std::fs::create_dir_all(t.at(&format!(
                "Caskroom/example/.metadata/{v}/20250101{i:06}.000"
            )))
            .unwrap();
        }
    }
    t.cask("example", "2.0", "20261001120000.000", None);
    assert!(matches!(
        cask_version(&r, t.p(), "example").await.unwrap(),
        Reading::Unknown {
            class: "uncertain",
            ..
        }
    ));
    let idx = cask_index(&r, t.p()).await.unwrap();
    assert!(matches!(idx.casks[0].state, CaskState::Uncertain(_)));
    assert!(!cask_ownership_certain(&idx));
}

/// Review P246-C3, C6: an assistant card's Homebrew reads are held to the
/// denylist directory by directory (a recursive listing is never sent),
/// so an owner pattern on a `.metadata` child is not entered; and the
/// formula or cask name the desk builds is held to the owner's patterns
/// only, so `git-credential-manager` reads again, while an owner pattern
/// naming it refuses and a built-in pattern on any other component holds.
#[tokio::test]
async fn p246_cask_and_formula_reads_under_the_policy() {
    use ud_adapters::readers::{Exempt, ReadError, ReadPolicy};
    use ud_core::denylist::Denylist;
    let t = Tree::new();
    t.formula("git-credential-manager", "2.6.0");
    t.cask(
        "example",
        "1.0",
        TS,
        Some(&cask_receipt("1.0", r#"[{"app":["Example.app"]}]"#)),
    );
    let (fake, host, env) = (nothing_runs(), local(), env());
    let policy = |owner: &[&str], exempt: Vec<Exempt>| ReadPolicy {
        deny: Denylist::new(&owner.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>()).unwrap(),
        exempt,
        roots: vec![t.p().to_owned()],
    };
    let after = |parent: &str, name: &str| Exempt::After {
        parent: parent.into(),
        name: name.into(),
    };
    let held = |p: ReadPolicy| Reader {
        transport: &fake,
        host: &host,
        staged: None,
        env: &env,
        timeout: T,
        deny: Some(p),
    };
    // The cask reads one directory at a time and gives what it gave.
    let r = held(policy(&[], vec![after("Caskroom", "example")]));
    assert_eq!(
        cask_version(&r, t.p(), "example").await.unwrap(),
        Reading::Version("1.0".into())
    );
    // An owner pattern on a `.metadata` child: refused before it is entered.
    let r = held(policy(
        &["Caskroom/example/.metadata/1.0"],
        vec![after("Caskroom", "example")],
    ));
    assert_eq!(
        cask_version(&r, t.p(), "example").await,
        Err(ReadError::Denied)
    );
    // The formula's own name faces the owner's patterns only.
    let exempt = || {
        vec![
            after("Cellar", "git-credential-manager"),
            after("opt", "git-credential-manager"),
        ]
    };
    let r = held(policy(&[], exempt()));
    assert_eq!(
        formula_version(&r, t.p(), "git-credential-manager")
            .await
            .unwrap(),
        Reading::Version("2.6.0".into())
    );
    let r = held(policy(&["git-credential-manager"], exempt()));
    assert_eq!(
        formula_version(&r, t.p(), "git-credential-manager").await,
        Err(ReadError::Denied)
    );
    // Without the exemption the built-in `*credential*` holds.
    let r = held(policy(&[], vec![]));
    assert_eq!(
        formula_version(&r, t.p(), "git-credential-manager").await,
        Err(ReadError::Denied)
    );
    // A built-in pattern on another component, or on the file opened, holds.
    let p = policy(&[], exempt());
    assert!(p.denies("/opt/homebrew/Cellar/git-credential-manager/2.6.0/secrets.json"));
    assert!(p.denies("/opt/homebrew/.ssh/Cellar/git-credential-manager"));
    assert!(!p.denies("/opt/homebrew/Cellar/git-credential-manager/2.6.0/INSTALL_RECEIPT.json"));
    assert!(fake.calls().is_empty());
}

/// Review P248-C4: a cask's `.metadata` with more than 500 entries,
/// hidden ones included, is not listed whole as exploration lists it, so
/// no version is read from it; at 500 it reads.
#[tokio::test]
async fn p248_c4_a_cask_metadata_beyond_the_listing_bound_is_refused() {
    let t = Tree::new();
    t.cask(
        "example",
        "1.0",
        TS,
        Some(&cask_receipt("1.0", r#"[{"app":["Example.app"]}]"#)),
    );
    // With the receipt and the version directory, 498 more make 500.
    for n in 0..498 {
        t.write(&format!("Caskroom/example/.metadata/.pad-{n:03}"), "");
    }
    let (fake, host, env) = (nothing_runs(), local(), env());
    let r = reader!(&fake, &host, None, &env);
    assert_eq!(
        cask_version(&r, t.p(), "example").await.unwrap(),
        Reading::Version("1.0".into())
    );
    t.write("Caskroom/example/.metadata/.pad-last", "");
    let got = cask_version(&r, t.p(), "example").await.unwrap();
    assert!(!matches!(got, Reading::Version(_)), "{got:?}");
}
