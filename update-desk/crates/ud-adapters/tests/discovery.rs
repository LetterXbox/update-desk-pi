//! unit: discovery over a fake transport.

#[path = "../../../tests/support/skip.rs"]
mod skip;

use std::time::Duration;

use ud_adapters::discovery::{DISCOVERY_CAP, DiscoveryTemplate, discover};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv};
use ud_core::hosts::HostSpec;
use ud_core::suggestion::{SuggestionSource, record_id_exact, validate};
use ud_core::templates::ProbeRegistry;

fn ok(s: String) -> Result<CmdOutput, ud_adapters::transport::TransportError> {
    Ok(CmdOutput {
        code: Some(0),
        stdout: s,
        stderr: String::new(),
        program_path: None,
    })
}

async fn run(t: DiscoveryTemplate, stdout: String) -> ud_adapters::discovery::Discovered {
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let f = FakeTransport::new(move |_, _| ok(stdout.clone()));
    discover(
        &host,
        true,
        t,
        &f,
        &FixedEnv::standard(None),
        Duration::from_secs(5),
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn discovery_produces_unsaved_suggestions() {
    let npm = r#"{"dependencies":{"@example/cli":{"version":"3.4.1"},"npm":{"version":"10.9.0"}}}"#;
    let d = run(DiscoveryTemplate::NpmGlobalList, npm.into()).await;
    assert_eq!(d.suggestions.len(), 2);
    let s = &d.suggestions[0];
    assert_eq!(s.name, "@example/cli");
    assert_eq!(
        s.record_id,
        record_id_exact("demo-local", "npm", "@example/cli")
    );
    assert_eq!(s.observed_version.as_deref(), Some("3.4.1"));
    assert_eq!(s.source, SuggestionSource::Owner);
    assert_eq!(
        s.installed.as_ref().unwrap()["template"].as_str(),
        Some("npm_global_version")
    );
    assert_eq!(
        s.upstream.as_ref().unwrap()["adapter"].as_str(),
        Some("npm_registry")
    );
    for s in &d.suggestions {
        validate(s, &ProbeRegistry::builtin()).unwrap();
    }
    let pip = r#"{"entries":[{"name":"Example-Tool","version":"2.8.0"},{"name":"pip","version":"25.0"}],"truncated":false,"unreadable":0,"uncertain":0}"#;
    let d = run(DiscoveryTemplate::PipList, pip.into()).await;
    assert_eq!(
        d.suggestions[0].installed.as_ref().unwrap()["package"].as_str(),
        Some("Example-Tool")
    );
    assert_eq!(
        d.suggestions[0].record_id,
        record_id_exact("demo-local", "pip", "Example-Tool")
    );
    let dpkg = "demo-pkg\t1.2-1\tii \nremoved-pkg\t0.1\trc \nlibdemo1:amd64\t2.0-3\tii \n\
                held-pkg\t3.0-1\thi \nhalf-pkg\t4.0-1\tiU \nbroken-pkg\t5.0-1\tiiR\n";
    let d = run(DiscoveryTemplate::DpkgList, dpkg.into()).await;
    let names: Vec<&str> = d.suggestions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["demo-pkg", "libdemo1:amd64", "held-pkg"],
        "only installed, healthy packages, held ones included (DESIGN 3.7.2)"
    );
    assert!(d.suggestions[0].upstream.is_none());
}

#[tokio::test]
async fn discovery_capped_at_1000() {
    let mut dpkg = String::new();
    for i in 0..1500 {
        dpkg.push_str(&format!("demo-pkg-{i}\t1.0-1\tii \n"));
    }
    let d = run(DiscoveryTemplate::DpkgList, dpkg).await;
    assert_eq!(d.suggestions.len(), DISCOVERY_CAP);
    assert_eq!(DISCOVERY_CAP, 1000);
    assert!(d.capped);
}

#[tokio::test]
async fn discovery_skips_entries_that_do_not_validate() {
    // A package name with shell metacharacters is dropped, not passed on.
    let npm = r#"{"dependencies":{"$(id)":{"version":"1"},"-g":{"version":"1"},"ok-pkg":{"version":"1.0.0"}}}"#;
    let d = run(DiscoveryTemplate::NpmGlobalList, npm.into()).await;
    let names: Vec<&str> = d.suggestions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["ok-pkg"]);
    assert_eq!(d.skipped, 2);
}

#[tokio::test]
async fn discovery_runs_fixed_argv_only() {
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let f = FakeTransport::new(|_, _| {
        ok(r#"{"entries":[],"truncated":false,"unreadable":0,"uncertain":0}"#.into())
    });
    discover(
        &host,
        true,
        DiscoveryTemplate::PipList,
        &f,
        &FixedEnv::standard(None),
        Duration::from_secs(5),
        None,
    )
    .await
    .unwrap();
    let argv = &f.calls()[0].1;
    assert_eq!(argv[..2], ["python3", "-c"]);
    assert_eq!(argv[2], ud_core::templates::PY_METADATA_CODE);
    assert_eq!(argv[3], "list");
    assert_eq!(argv.len(), 4);
}

/// Homebrew's listing never runs `brew` (DESIGN 3.7.1): it reads install
/// records beneath one standard prefix, in the desk's process on a local
/// Linux host and through the staged helper elsewhere.
#[tokio::test]
async fn brew_list_never_runs_brew() {
    use ud_adapters::discovery::{BrewSource, DiscoveryError};
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let f = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let run = |host: HostSpec, brew: Option<BrewSource>| {
        let f = &f;
        async move {
            discover(
                &host,
                true,
                DiscoveryTemplate::BrewList,
                f,
                &FixedEnv::standard(None),
                Duration::from_secs(5),
                brew,
            )
            .await
        }
    };
    // A prefix is needed, and only a standard one.
    assert!(matches!(
        run(host.clone(), None).await,
        Err(DiscoveryError::Prefix(_))
    ));
    let other = BrewSource {
        prefix: "/home/owner".into(),
        staged: None,
    };
    assert_eq!(
        run(host.clone(), Some(other)).await.unwrap_err(),
        DiscoveryError::Prefix("/home/owner".into())
    );
    // A remote host without the helper: reader unavailable.
    let remote = HostSpec::ssh(
        "demo-mac",
        "Demo Mac",
        "owner",
        "mac.example.test",
        None,
        None,
    )
    .unwrap();
    let std = || BrewSource {
        prefix: "/opt/homebrew".into(),
        staged: None,
    };
    let e = run(remote, Some(std())).await.unwrap_err();
    assert_eq!(e, DiscoveryError::ReaderUnavailable("brew_list"));
    assert!(e.to_string().starts_with("reader unavailable"), "{e}");
    // Locally the records are read in the desk's process; a missing
    // prefix is an incomplete listing, never an empty one.
    if !std::path::Path::new("/opt/homebrew").exists() {
        let d = run(host, Some(std())).await.unwrap();
        assert!(d.suggestions.is_empty());
        assert!(d.unreadable > 0, "{d:?}");
    } else {
        skip::report(
            "the missing local prefix case",
            "/opt/homebrew exists on this machine",
        );
    }
    assert!(f.calls().is_empty());
}

/// Each formula and cask suggestion carries its per-record reader; apps
/// outside Homebrew carry their ownership (DESIGN 3.7.1).
#[tokio::test]
async fn brew_suggestions_carry_per_record_readers() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let prefix = dir.path().join("homebrew");
    let apps = dir.path().join("Applications");
    let keg = prefix.join("Cellar/wget/1.24.5");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
    let meta = prefix.join("Caskroom/example-app/.metadata");
    std::fs::create_dir_all(meta.join("2.0/20261001120000.000/Casks")).unwrap();
    std::fs::write(
        meta.join("2.0/20261001120000.000/Casks/example-app.json"),
        "{}",
    )
    .unwrap();
    std::fs::write(
        meta.join("INSTALL_RECEIPT.json"),
        r#"{"source":{"version":"2.0"},"uninstall_artifacts":[{"app":["Example.app"]}]}"#,
    )
    .unwrap();
    for b in ["Example.app", "Vendor.app"] {
        std::fs::create_dir_all(apps.join(b)).unwrap();
    }
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let f = FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
    let env = FixedEnv::standard(None);
    let r = ud_adapters::brew::Reader {
        transport: &f,
        host: &host,
        staged: None,
        env: &env,
        timeout: Duration::from_secs(5),
        deny: None,
    };
    let p = prefix.to_str().unwrap();
    let inv = ud_adapters::brew::inventory(&r, p, apps.to_str().unwrap())
        .await
        .unwrap();
    let s = ud_adapters::discovery::brew_suggestions(&host, p, &inv);
    let reg = ProbeRegistry::builtin();
    for x in &s {
        ud_core::suggestion::validate(x, &reg).unwrap();
    }
    let by = |n: &str| s.iter().find(|x| x.name == n).unwrap();
    let wget = by("wget");
    assert_eq!(wget.observed_version.as_deref(), Some("1.24.5"));
    let t = wget.installed.as_ref().unwrap();
    assert_eq!(t["template"].as_str(), Some("brew_formula_version"));
    assert_eq!(t["formula"].as_str(), Some("wget"));
    assert_eq!(t["prefix"].as_str(), Some(p));
    let cask = by("example-app (cask)");
    assert_eq!(cask.observed_version.as_deref(), Some("2.0"));
    assert_eq!(
        cask.installed.as_ref().unwrap()["template"].as_str(),
        Some("brew_cask_version")
    );
    // The cask's app is covered by the cask's suggestion. The one cask
    // names every artifact kind, so ownership is certain and the other
    // bundle is the vendor's.
    assert!(s.iter().all(|x| x.name != "Example.app"));
    let vendor = by("Vendor.app");
    assert!(vendor.installed.is_none());
    assert_eq!(
        vendor.about.as_ref().unwrap().install_method.as_deref(),
        Some("installed outside Homebrew (vendor)")
    );
    // Each reads back from the records it was suggested from.
    let cat = ud_core::catalog::Catalog::from_sources(
        &ud_core::catalog::CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
                .into(),
            records: s.iter().map(|x| x.record_toml()).collect(),
        },
        &reg,
    )
    .unwrap();
    assert_eq!(cat.records().len(), 3);
}

/// A formula and a cask whose names would make the same ID stay two
/// suggestions, through storage and once one is in the catalog (review
/// P68-C3).
#[tokio::test]
async fn brew_formula_and_cask_never_share_an_id() {
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let suggestions = [
        ("foo-cask", "1.0"),
        ("foo", "2.0"),
        ("foo (cask)", "3.0"),
        ("cask-foo (cask)", "4.0"),
    ]
    .map(|(n, v)| ud_adapters::discovery::suggestion_for(DiscoveryTemplate::BrewList, &host, n, v));
    let d = ud_adapters::discovery::Discovered {
        suggestions: suggestions.to_vec(),
        capped: false,
        skipped: 0,
        unreadable: 0,
        uncertain: 0,
    };
    let ids: Vec<String> = d.suggestions.iter().map(|s| s.record_id.clone()).collect();
    let id = |f: &str, n: &str| record_id_exact("demo-local", f, n);
    assert_eq!(
        ids,
        [
            id("brew", "foo-cask"),
            id("brew", "foo"),
            id("cask", "foo"),
            id("cask", "cask-foo")
        ]
    );
    // Stored, all four.
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = ud_store::Store::open(&dir.path().join("state")).unwrap();
    assert_eq!(
        store
            .add_suggestions(&d.suggestions, chrono::Utc::now())
            .unwrap(),
        4
    );
    // With the formula `foo-cask` in the catalog, the cask `foo` is still
    // suggested.
    let src = ud_core::catalog::CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
            .into(),
        records: vec![d.suggestions[0].record_toml()],
    };
    let cat = ud_core::catalog::Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let redactor = ud_core::redact::Redactor::new(std::sync::Arc::new(ud_core::clock::SystemClock));
    let kept = ud_adapters::discovery::screen(d.suggestions.clone(), &cat, &[], &redactor);
    let names: Vec<&str> = kept.fresh.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["foo", "foo (cask)", "cask-foo (cask)"]);
}

/// Packages of different managers never share an ID: npm's `brew-foo`
/// and Homebrew's `foo` are two suggestions, stored and screened apart
/// (review P69-C2).
#[tokio::test]
async fn listers_never_share_an_id() {
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    let run_one = |t: DiscoveryTemplate, out: &'static str| {
        let host = host.clone();
        async move {
            let f = FakeTransport::new(move |_, _| ok(out.into()));
            discover(
                &host,
                true,
                t,
                &f,
                &FixedEnv::standard(None),
                Duration::from_secs(5),
                None,
            )
            .await
            .unwrap()
            .suggestions
        }
    };
    let mut all = run_one(
        DiscoveryTemplate::NpmGlobalList,
        r#"{"dependencies":{"brew-foo":{"version":"1.0.0"},"python-3-12":{"version":"2.0.0"},"foo":{"version":"5.0.0"}}}"#,
    )
    .await;
    // Homebrew's listing is rebuilt in Task 21d; its suggestions are made
    // the same way.
    all.extend([("foo", "3.0"), ("python@3.12", "3.12.7")].map(|(n, v)| {
        ud_adapters::discovery::suggestion_for(DiscoveryTemplate::BrewList, &host, n, v)
    }));
    let ids: std::collections::BTreeSet<&str> = all.iter().map(|s| s.record_id.as_str()).collect();
    assert_eq!(ids.len(), 5, "{ids:?}");
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = ud_store::Store::open(&dir.path().join("state")).unwrap();
    assert_eq!(store.add_suggestions(&all, chrono::Utc::now()).unwrap(), 5);
    // With npm's `brew-foo` in the catalog, Homebrew's `foo` is still
    // suggested.
    let src = ud_core::catalog::CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
            .into(),
        records: vec![all[0].record_toml()],
    };
    let cat = ud_core::catalog::Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let redactor = ud_core::redact::Redactor::new(std::sync::Arc::new(ud_core::clock::SystemClock));
    let kept = ud_adapters::discovery::screen(all.clone(), &cat, &[], &redactor);
    let names: Vec<&str> = kept.fresh.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["foo", "python-3-12", "foo", "python@3.12"]);
}

/// DESIGN 3.7.6: a listed package whose record was retired is recognized
/// by its record ID or its installed reader, and is not suggested again.
#[tokio::test]
async fn retired_source_not_suggested_again() {
    let out = r#"{"dependencies":{"old-tool":{"version":"1.0.0"},"new-tool":{"version":"2.0.0"}}}"#;
    let mut d = run(DiscoveryTemplate::NpmGlobalList, out.to_owned()).await;
    d.suggestions.sort_by(|a, b| b.name.cmp(&a.name));
    assert_eq!(d.suggestions.len(), 2);
    assert_eq!(d.suggestions[0].name, "old-tool");
    let retired_by_id = ud_core::retirement::Retirement {
        record_id: d.suggestions[0].record_id.clone(),
        host: "demo-local".into(),
        retired_on: chrono::Utc::now(),
        reason: "replaced".into(),
        installed: None,
    };
    // Retired under another ID, but with the same installed reader.
    let retired_by_reader = ud_core::retirement::Retirement {
        record_id: "hand-written-id".into(),
        installed: d.suggestions[1].installed.clone(),
        ..retired_by_id.clone()
    };
    // The same reader on another host is a different source.
    let other_host = ud_core::retirement::Retirement {
        host: "demo-remote".into(),
        ..retired_by_reader.clone()
    };
    let src = ud_core::catalog::CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
            .into(),
        records: Vec::new(),
    };
    let cat = ud_core::catalog::Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let redactor = ud_core::redact::Redactor::new(std::sync::Arc::new(ud_core::clock::SystemClock));
    let screened = |retired: &[ud_core::retirement::Retirement]| {
        ud_adapters::discovery::screen(d.suggestions.clone(), &cat, retired, &redactor)
    };
    let s = screened(std::slice::from_ref(&retired_by_id));
    assert_eq!((s.fresh.len(), s.retired), (1, 1));
    assert_eq!(s.fresh[0].name, "new-tool");
    let s = screened(&[retired_by_id, retired_by_reader]);
    assert_eq!((s.fresh.len(), s.retired), (0, 2));
    let s = screened(&[other_host]);
    assert_eq!((s.fresh.len(), s.retired), (2, 0));
}

/// The retirement a store keeps matches what the lister suggests again:
/// the installed reader survives storage, so a record retired under a
/// hand-written ID is still recognized (DESIGN 3.7.6).
#[tokio::test]
async fn stored_retirement_screens_the_relisted_package() {
    let dpkg = "demo-pkg\t1.2-1\tii \nother-pkg\t2.0-1\tii \n";
    let d = run(DiscoveryTemplate::DpkgList, dpkg.into()).await;
    let first = &d.suggestions[0];
    assert_eq!(first.name, "demo-pkg");
    // The owner saved it under an ID of their own, then retired it.
    let record = first.record_toml().replace(
        &format!("id = \"{}\"", first.record_id),
        "id = \"my-demo-pkg\"",
    );
    assert!(record.contains("id = \"my-demo-pkg\""), "{record}");
    let src = ud_core::catalog::CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
            .into(),
        records: vec![record],
    };
    let cat = ud_core::catalog::Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = ud_store::Store::open(&dir.path().join("state")).unwrap();
    store.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
    let rev = store
        .retire_record(
            "my-demo-pkg",
            "replaced",
            ud_store::Actor::Owner,
            1,
            chrono::Utc::now(),
        )
        .unwrap();
    let (_, now) = store.current_catalog().unwrap().unwrap();
    assert_eq!(rev, 2);
    let retired = store.retirements().unwrap();
    let redactor = ud_core::redact::Redactor::new(std::sync::Arc::new(ud_core::clock::SystemClock));
    let s = ud_adapters::discovery::screen(d.suggestions.clone(), &now, &retired, &redactor);
    assert_eq!(s.retired, 1);
    let names: Vec<&str> = s.fresh.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["other-pkg"]);
}

/// DESIGN 15.3's reader boundary (PLAN Task 33 Batch 6): the listings that
/// run a program are refused in system context before anything is sent.
#[tokio::test]
async fn a_program_listing_in_system_context_is_refused() {
    let host = HostSpec::local("demo-local", "Demo local").unwrap();
    for t in [DiscoveryTemplate::NpmGlobalList, DiscoveryTemplate::PipList] {
        let f = FakeTransport::new(|_, _| ok(String::new()));
        let r = discover(
            &host,
            false,
            t,
            &f,
            &FixedEnv::standard(None),
            Duration::from_secs(5),
            None,
        )
        .await;
        assert!(
            matches!(
                r,
                Err(ud_adapters::discovery::DiscoveryError::SystemContext)
            ),
            "{t:?}"
        );
        assert!(f.calls().is_empty(), "{t:?}");
    }
}
