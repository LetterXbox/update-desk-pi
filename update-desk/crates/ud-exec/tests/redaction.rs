//! proc/sqlite: free text the executor writes passes the redactor (review
//! P24-C4; DESIGN 9.4).

mod common;

use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::{CmdOutput, FakeTransport, TransportError};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_exec::run_batch;

const SECRET: &str = "synthetic-transport-secret123";

async fn run(probe_says: &'static str) -> (String, Vec<String>) {
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &s,
        vec![item(
            "a",
            &t,
            "1.0.0",
            "1.1.0",
            vec![vec![t.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let install = t.install();
    let (user, uid) = me();
    let fake = FakeTransport::new(move |_, argv| {
        if argv[0] == install {
            return Err(TransportError::Connect(SECRET.into()));
        }
        let out = if argv[0] == "id" {
            if argv[1] == "-un" {
                user.clone()
            } else {
                uid.to_string()
            }
        } else {
            probe_says.replace("{SECRET}", SECRET)
        };
        Ok(CmdOutput {
            code: Some(0),
            stdout: out,
            stderr: String::new(),
            program_path: None,
        })
    });
    let clock = clock_at(t0());
    let r = Redactor::new(clock.clone());
    r.add(SecretMatcher::new(SECRET));
    let redact = move |x: &str| r.redact(x);
    let fetch = FixtureFetch::new();
    let mut c = ctx(&s, &fake, &fetch, &*clock);
    c.redact = &redact;
    let out = run_batch(&c, &b).await.unwrap();
    assert_eq!(out.items[0].1, "needs_decision");
    let detail = s.batch_item(&b, "i1").unwrap().unwrap().detail.unwrap();
    let events = s
        .item_events(&b)
        .unwrap()
        .into_iter()
        .map(|e| e.3)
        .collect();
    (detail, events)
}

/// The step's transport error quotes the secret: the uncertain path.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn transport_errors_are_redacted_before_storage() {
    let (detail, events) = run("1.0.0").await;
    assert!(detail.starts_with("outcome unknown"), "{detail}");
    assert!(
        detail.contains("[REDACTED]") && !detail.contains(SECRET),
        "{detail}"
    );
    for e in events {
        assert!(!e.contains(SECRET), "{e}");
    }
}

/// A probe's output quotes the secret: the preflight path.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn probe_output_is_redacted_before_storage() {
    let (detail, events) = run("1.0.0 {SECRET}").await;
    assert!(!detail.contains(SECRET), "{detail}");
    for e in events {
        assert!(!e.contains(SECRET), "{e}");
    }
}

/// Review P25-C4: a verification result that needed redaction is not
/// evidence: the item is verify_unavailable and nothing is published.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn tainted_verification_is_not_evidence() {
    verification(format!("1.1.0+{SECRET}"), None).await;
}

/// Review P26-C5: a clean version found at a path that needed redaction is
/// not evidence either.
#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn tainted_verification_path_is_not_evidence() {
    verification("1.1.0".into(), Some(format!("/opt/{SECRET}/bin/a"))).await;
}

/// Runs an install whose verification probe answers `version` from `path`.
async fn verification(version: String, path: Option<String>) {
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::evidence::Axis;
    let d = private_tempdir();
    let s = reopen(&d.path().join("state"));
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
            records: vec!["id = \"a\"\nname = \"A\"\nkind = \"app\"\nhost = \"demo-local\"\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n".into()],
        },
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    s.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
    s.save_scope(
        &ud_store::ScopeSet::draft_from(&cat),
        ud_store::Actor::Owner,
        0,
    )
    .unwrap();
    let t = Tool::new(d.path(), "a", "1.0.0", "");
    let b = approve(
        &s,
        vec![item(
            "a",
            &t,
            "1.0.0",
            "1.1.0",
            vec![vec![t.install(), "1.1.0".into()]],
        )],
        t0(),
        24,
    );
    let install = t.install();
    let (user, uid) = me();
    let installed = std::sync::atomic::AtomicBool::new(false);
    let fake = FakeTransport::new(move |_, argv| {
        let after = installed.load(std::sync::atomic::Ordering::SeqCst);
        let out = if argv[0] == "id" {
            if argv[1] == "-un" {
                user.clone()
            } else {
                uid.to_string()
            }
        } else if argv[0] == install {
            installed.store(true, std::sync::atomic::Ordering::SeqCst);
            String::new()
        } else if after {
            version.clone()
        } else {
            "1.0.0".into()
        };
        Ok(CmdOutput {
            code: Some(0),
            stdout: out,
            stderr: String::new(),
            program_path: if after && argv[0] != "id" {
                path.clone()
            } else {
                None
            },
        })
    });
    let clock = clock_at(t0());
    let r = Redactor::new(clock.clone());
    r.add(SecretMatcher::new(SECRET));
    let redact = move |x: &str| r.redact(x);
    let fetch = FixtureFetch::new();
    let mut c = ctx(&s, &fake, &fetch, &*clock);
    c.redact = &redact;
    let out = run_batch(&c, &b).await.unwrap();
    assert_eq!(out.items[0].1, "verify_unavailable");
    assert!(s.published("a", Axis::Installed).unwrap().is_none());
    let detail = s.batch_item(&b, "i1").unwrap().unwrap().detail.unwrap();
    assert!(!detail.contains(SECRET), "{detail}");
}
