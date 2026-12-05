//! `dpkg_version`'s four results: installed, absent, unhealthy and a
//! failed query, which never reads as absence (DESIGN 3.7.2).

use std::time::Duration;

use ud_adapters::probes::{ProbeOutcome, probe_installed};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::templates::{ProbeRegistry, Template, detail_text};

const PKG: &str = "example-tool";

fn out(code: Option<i32>, stdout: &str, stderr: &str) -> Result<CmdOutput, TransportError> {
    Ok(CmdOutput {
        code,
        stdout: stdout.into(),
        stderr: stderr.into(),
        program_path: None,
    })
}

async fn probe(answer: Result<CmdOutput, TransportError>) -> ProbeOutcome {
    let transport = FakeTransport::new(move |_, argv| {
        assert_eq!(
            argv,
            [
                "dpkg-query",
                r"--showformat=${db:Status-Abbrev}\t${Version}\n",
                "--show",
                "--",
                PKG
            ]
        );
        answer.clone()
    });
    probe_installed(
        &HostSpec::local("demo-local", "Demo").unwrap(),
        &Template::DpkgVersion {
            package: PKG.into(),
        },
        &ProbeRegistry::builtin(),
        &transport,
        &FixedEnv::standard(None),
        Duration::from_secs(5),
    )
    .await
}

fn absent_or_unhealthy(o: &ProbeOutcome) -> bool {
    let c = o.error_class.as_deref().unwrap_or("");
    c.starts_with("not_installed") || c.starts_with("unhealthy_")
}

#[tokio::test]
async fn dpkg_installed_gives_metadata_only_version() {
    let o = probe(out(Some(0), "ii \t2.4.1-1\n", "")).await;
    assert_eq!(o.state, ObsState::MetadataOnly);
    assert_eq!(o.version.as_deref(), Some("2.4.1-1"));
    assert_eq!(o.error_class, None);
}

#[tokio::test]
async fn dpkg_held_accepted() {
    let o = probe(out(Some(0), "hi \t1:3.0-2\n", "")).await;
    assert_eq!(o.state, ObsState::MetadataOnly);
    assert_eq!(o.version.as_deref(), Some("1:3.0-2"));
}

#[tokio::test]
async fn dpkg_rc_is_absent_with_config() {
    let o = probe(out(Some(0), "rc \t2.4.1-1\n", "")).await;
    assert_eq!(o.version, None);
    assert_eq!(
        o.error_class.as_deref(),
        Some("not_installed_config_remains")
    );
    assert_eq!(
        detail_text(o.error_class.as_deref().unwrap()),
        "not installed on this host; configuration files remain"
    );
    for line in ["un \t\n", "pn \t\n"] {
        let o = probe(out(Some(0), line, "")).await;
        assert_eq!(o.error_class.as_deref(), Some("not_installed"), "{line:?}");
    }
}

#[tokio::test]
async fn dpkg_no_packages_found_is_absent() {
    let o = probe(out(
        Some(1),
        "",
        &format!("dpkg-query: no packages found matching {PKG}\n"),
    ))
    .await;
    assert_eq!(o.version, None);
    assert_eq!(o.error_class.as_deref(), Some("not_installed"));
    assert_eq!(detail_text("not_installed"), "not installed on this host");
}

#[tokio::test]
async fn dpkg_half_installed_and_unpacked_unhealthy() {
    for (line, abbrev) in [
        ("iH \t2.4.1-1\n", "iH"),
        ("iU \t2.4.1-1\n", "iU"),
        ("iF \t2.4.1-1\n", "iF"),
        ("iW \t2.4.1-1\n", "iW"),
        ("it \t2.4.1-1\n", "it"),
        ("iiR\t2.4.1-1\n", "iiR"),
        ("ri \t2.4.1-1\n", "ri"),
        ("pi \t2.4.1-1\n", "pi"),
    ] {
        let o = probe(out(Some(0), line, "")).await;
        assert_eq!(o.version, None, "{line:?}");
        assert_eq!(o.state, ObsState::Unknown, "{line:?}");
        assert_eq!(
            o.error_class.as_deref(),
            Some(format!("unhealthy_{abbrev}").as_str()),
            "{line:?}"
        );
    }
    assert_eq!(
        detail_text("unhealthy_iU"),
        "installed but unhealthy: dpkg state iU"
    );
}

#[tokio::test]
async fn dpkg_query_error_or_database_failure_unknown_never_absent() {
    let cases = [
        // Exit 1 without dpkg's own message, or for another package.
        out(
            Some(1),
            "",
            "dpkg-query: error: parsing file '/var/lib/dpkg/status'\n",
        ),
        out(
            Some(1),
            "",
            "dpkg-query: no packages found matching other-tool\n",
        ),
        out(
            Some(1),
            "ii \t1.0\n",
            &format!("dpkg-query: no packages found matching {PKG}\n"),
        ),
        out(Some(2), "", "dpkg-query: error: cannot access archive\n"),
        out(None, "", ""),
        // Exit 0 with anything on stderr.
        out(
            Some(0),
            "ii \t1.0\n",
            "dpkg-query: warning: database locked\n",
        ),
        Err(TransportError::Timeout),
        Err(TransportError::Connect("refused".into())),
        Err(TransportError::NotFound),
    ];
    for c in cases {
        let o = probe(c.clone()).await;
        assert_eq!(o.version, None, "{c:?}");
        assert!(
            !absent_or_unhealthy(&o),
            "{c:?} read as {:?}",
            o.error_class
        );
        assert_ne!(o.state, ObsState::MetadataOnly, "{c:?}");
    }
    let denied = probe(out(Some(2), "", "dpkg-query: Permission denied\n")).await;
    assert_eq!(denied.state, ObsState::AccessDenied);
}

#[tokio::test]
async fn dpkg_wrong_field_count_unknown() {
    for line in [
        "",
        "ii 2.4.1-1\n",
        "ii \t2.4.1-1\textra\n",
        "ii \t2.4.1-1",
        "ii \t2.4.1-1\nii \t2.4.1-2\n",
        "ii\t2.4.1-1\n",
        "xi \t2.4.1-1\n",
        "ii \t\n",
        "ii \t 2.4.1-1\n",
        "in \t\n",
        "ui \t2.4.1-1\n",
    ] {
        let o = probe(out(Some(0), line, "")).await;
        let class = o.error_class.as_deref();
        match line {
            // Selection install, status not-installed: dpkg itself says the
            // package is absent.
            "in \t\n" => assert_eq!(class, Some("not_installed")),
            _ => {
                assert_eq!(o.version, None, "{line:?}");
                assert_eq!(class, Some("unparsed"), "{line:?}");
            }
        }
    }
}
