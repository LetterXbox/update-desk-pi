use ud_core::templates::{
    Capability, CustomCommand, Parser, ProbeRegistry, Rendered, Role, Template, TemplateError,
    render,
};

fn reg() -> ProbeRegistry {
    ProbeRegistry::builtin()
}

fn table(src: &str) -> toml::Table {
    src.parse().unwrap()
}

#[test]
fn builtin_registry_loads_with_rev() {
    let r = reg();
    assert!(r.rev() >= 1);
    assert!(r.version_entry("node").is_ok());
}

#[test]
fn template_param_rejects_leading_dash() {
    for src in [
        r#"template = "npm_global_version"
package = "--prefix=/tmp""#,
        r#"template = "pip_version"
package = "-r""#,
        r#"template = "dpkg_version"
package = "-x""#,
        r#"template = "registry_version"
program = "-node""#,
        r#"template = "npm_global_install"
package = "-g""#,
        r#"template = "apt_install_exact"
packages = ["-o=APT::x=1"]"#,
    ] {
        assert!(
            Template::from_table(table(src), &reg()).is_err(),
            "accepted {src}"
        );
    }
}

#[test]
fn registry_version_rejects_unknown_program() {
    let t = table(
        r#"template = "registry_version"
program = "definitely-not-reviewed""#,
    );
    assert!(matches!(
        Template::from_table(t, &reg()),
        Err(TemplateError::NotInRegistry { .. })
    ));
}

#[test]
fn registry_version_rejects_touch_version_counterexample() {
    // `/usr/bin/touch version` would create a file: there is no generic
    // executable-plus-flag template, and touch is not in the registry.
    let t = table(
        r#"template = "registry_version"
program = "touch""#,
    );
    assert!(Template::from_table(t, &reg()).is_err());
    let t = table(
        r#"template = "registry_version"
program = "touch"
path = "/usr/bin/touch""#,
    );
    assert!(Template::from_table(t, &reg()).is_err());
    let t = table(
        r#"template = "registry_version"
program = "node"
argv = ["version"]"#,
    );
    assert!(Template::from_table(t, &reg()).is_err());
}

#[test]
fn owner_path_basename_must_match_registry_program() {
    let ok = table(
        r#"template = "registry_version"
program = "node"
path = "/opt/node/bin/node""#,
    );
    let t = Template::from_table(ok, &reg()).unwrap();
    match render(&t, &reg()).unwrap() {
        Rendered::Argv { argv, .. } => {
            assert_eq!(argv[0], "/opt/node/bin/node");
            assert_eq!(&argv[1..], ["--version"]);
        }
        other => panic!("{other:?}"),
    }
    for bad in [
        "/usr/bin/touch",
        "node",
        "bin/node",
        "/opt/../usr/bin/node",
        "/opt/node/bin/node2",
    ] {
        let t = table(&format!(
            "template = \"registry_version\"\nprogram = \"node\"\npath = \"{bad}\""
        ));
        assert!(Template::from_table(t, &reg()).is_err(), "accepted {bad}");
    }
}

#[test]
fn registry_entries_have_side_effect_notes() {
    let r = reg();
    let mut n = 0;
    for (program, cap) in r.entries() {
        let note = r.side_effect_note(cap, program).unwrap();
        assert!(
            note.trim().len() >= 20,
            "{cap:?}.{program} has no meaningful side-effect note"
        );
        n += 1;
    }
    assert!(n >= 3);
}

#[test]
fn registry_program_refused_outside_declared_capability() {
    let r = reg();
    assert!(r.hash_entry("sha512sum").is_ok());
    assert!(matches!(
        r.version_entry("sha512sum"),
        Err(TemplateError::WrongCapability {
            declared: Capability::Hash,
            ..
        })
    ));
    assert!(matches!(
        r.hash_entry("node"),
        Err(TemplateError::WrongCapability {
            declared: Capability::Version,
            ..
        })
    ));
    let t = table(
        r#"template = "registry_version"
program = "sha512sum""#,
    );
    assert!(Template::from_table(t, &reg()).is_err());
}

#[test]
fn registry_rejects_bad_files() {
    // Missing side-effect note.
    assert!(
        ProbeRegistry::from_toml(
            r#"rev = 1
[version.x]
argv = ["--version"]
parser = "first_line""#
        )
        .is_err()
    );
    // A program declared in two capabilities.
    assert!(
        ProbeRegistry::from_toml(
            r#"rev = 1
[version.x]
argv = ["--version"]
parser = "first_line"
side_effects = "Prints the version only and exits."
[hash.x]
argv = ["{file}"]
algorithm = "sha256"
parser = "first_line"
side_effects = "Reads the named file and prints a hash."
"#
        )
        .is_err()
    );
    // A regex parser without exactly one capture group.
    assert!(
        ProbeRegistry::from_toml(
            r#"rev = 1
[version.x]
argv = ["--version"]
parser = { regex = 'v\d+' }
side_effects = "Prints the version only and exits."
"#
        )
        .is_err()
    );
    // Unknown key.
    assert!(
        ProbeRegistry::from_toml(
            r#"rev = 1
[version.x]
argv = ["--version"]
parser = "first_line"
shell = true
side_effects = "Prints the version only and exits."
"#
        )
        .is_err()
    );
}

#[test]
fn raw_argv_requires_custom_trust_fields() {
    assert!(CustomCommand::new(vec!["demo-tool".into(), "--version".into()], None, None).is_err());
    assert!(
        CustomCommand::new(
            vec!["demo-tool".into(), "--version".into()],
            Some("owner"),
            None
        )
        .is_err()
    );
    assert!(
        CustomCommand::new(
            vec!["demo-tool".into()],
            Some("assistant"),
            Some("2026-10-22T10:00:00Z")
        )
        .is_err()
    );
    assert!(CustomCommand::new(vec![], Some("owner"), Some("2026-10-22T10:00:00Z")).is_err());
    let c = CustomCommand::new(
        vec!["demo-tool".into(), "--version".into()],
        Some("owner"),
        Some("2026-10-22T10:00:00Z"),
    )
    .unwrap();
    assert_eq!(c.argv(), ["demo-tool", "--version"]);

    let t = table(
        r#"template = "custom_command"
argv = ["demo-tool", "--version"]"#,
    );
    assert!(Template::from_table(t, &reg()).is_err());
    let t = table(
        r#"template = "custom_command"
argv = ["demo-tool", "--version"]
custom_command_trusted_by = "owner"
custom_command_trusted_at = "2026-10-22T10:00:00Z""#,
    );
    let t = Template::from_table(t, &reg()).unwrap();
    assert!(t.is_custom());
}

#[test]
fn templates_have_roles() {
    let probe = Template::from_table(
        table(
            r#"template = "npm_global_version"
package = "@example/cli""#,
        ),
        &reg(),
    )
    .unwrap();
    assert_eq!(probe.role(), Role::Probe);
    let upd = Template::from_table(
        table(
            r#"template = "npm_global_install"
package = "@example/cli""#,
        ),
        &reg(),
    )
    .unwrap();
    assert_eq!(upd.role(), Role::Update);
    assert!(
        render(&upd, &reg()).is_err(),
        "update templates render in Task 9"
    );
}

#[test]
fn renders_probe_argv_without_shell() {
    let t = Template::from_table(
        table(
            r#"template = "npm_global_version"
package = "@example/cli""#,
        ),
        &reg(),
    )
    .unwrap();
    match render(&t, &reg()).unwrap() {
        Rendered::Argv { argv, .. } => {
            assert_eq!(argv[0], "npm");
            assert_eq!(argv.last().unwrap(), "@example/cli");
            assert_eq!(argv[argv.len() - 2], "--");
            assert!(!argv.iter().any(|a| a == "sh" || a == "-c"));
        }
        other => panic!("{other:?}"),
    }
    let t = Template::from_table(
        table(
            r#"template = "http_json_version"
url = "https://demo.example/release.json"
pointer = "/version""#,
        ),
        &reg(),
    )
    .unwrap();
    assert!(matches!(
        render(&t, &reg()).unwrap(),
        Rendered::HttpGet { .. }
    ));
}

#[test]
fn http_json_version_validates_url_and_pointer() {
    for (url, pointer) in [
        ("file:///etc/passwd", "/version"),
        ("ftp://demo.example/x", "/version"),
        ("https://user:pw@demo.example/x", "/version"),
        ("https://demo.example/x", "version"),
    ] {
        let t = table(&format!(
            "template = \"http_json_version\"\nurl = \"{url}\"\npointer = \"{pointer}\""
        ));
        assert!(Template::from_table(t, &reg()).is_err(), "accepted {url}");
    }
}

#[test]
fn parsers_extract_versions() {
    let node = reg().version_entry("node").unwrap().parser.clone();
    assert_eq!(node.parse("v22.19.0\n").as_deref(), Some("22.19.0"));
    assert_eq!(
        Parser::FirstLine.parse("  1.2.3  \nmore").as_deref(),
        Some("1.2.3")
    );
    assert_eq!(Parser::FirstLine.parse("\n"), None);
    let npm = Parser::NpmLsJson {
        package: "@example/cli".into(),
    };
    assert_eq!(
        npm.parse(r#"{"dependencies":{"@example/cli":{"version":"3.5.0"}}}"#)
            .as_deref(),
        Some("3.5.0")
    );
    assert_eq!(npm.parse(r#"{"dependencies":{}}"#), None);
    assert_eq!(npm.parse("not json"), None);
}

#[test]
fn update_templates_declare_guarantees() {
    use ud_core::templates::Guarantee;
    let g = |src: &str| {
        let t = Template::from_table(table(src), &reg()).unwrap();
        (t.guarantee(), t.needs_artifact_delivery())
    };
    assert_eq!(
        g("template = \"npm_global_install\"\npackage = \"@example/cli\""),
        (Some(Guarantee::EnforcedTopLevel), true)
    );
    assert_eq!(
        g("template = \"apt_install_exact\"\npackages = [\"demo-pkg=1.0-1\"]"),
        (Some(Guarantee::IndexChecked), false)
    );
    assert_eq!(
        g("template = \"apt_install_debs\"\npackages = [\"demo-pkg=1.0-1\"]"),
        (Some(Guarantee::EnforcedTopLevel), true)
    );
    assert_eq!(
        g("template = \"docker_pull_digest\"\nimage = \"registry.example/demo\""),
        (Some(Guarantee::Enforced), false)
    );
    assert_eq!(
        g("template = \"vendor_archive\"\nurl = \"https://releases.example/demo.tar.gz\""),
        (Some(Guarantee::Enforced), true)
    );
    assert_eq!(
        g("template = \"pip_install\"\npackage = \"example-tool\""),
        (Some(Guarantee::VersionOnly), false)
    );
    assert_eq!(
        g("template = \"npm_global_version\"\npackage = \"x\""),
        (None, false)
    );
}

// --- Python package versions come from the host's normal Python through
// importlib.metadata; pip itself never runs (owner decision 14) ---

#[test]
fn pip_version_argv_is_a_fixed_metadata_read() {
    let t = Template::from_table(
        table(
            r#"template = "pip_version"
package = "example-tool""#,
        ),
        &reg(),
    )
    .unwrap();
    match render(&t, &reg()).unwrap() {
        Rendered::Argv { argv, .. } => assert_eq!(
            argv,
            [
                "python3",
                "-c",
                ud_core::templates::PY_METADATA_CODE,
                "version",
                "example-tool"
            ]
        ),
        other => panic!("{other:?}"),
    }
}

/// DESIGN 3.7.1: the Homebrew readers' names and prefix are checked
/// before any I/O, and the prefix is part of the probe's fingerprint.
#[test]
fn brew_reader_templates_checked_and_rendered_as_file_reads() {
    for bad in [
        r#"template = "brew_formula_version"
formula = "Wget"
prefix = "/opt/homebrew""#,
        r#"template = "brew_formula_version"
formula = "a..b"
prefix = "/opt/homebrew""#,
        r#"template = "brew_formula_version"
formula = "-x"
prefix = "/opt/homebrew""#,
        r#"template = "brew_cask_version"
cask = "example"
prefix = "opt/homebrew""#,
        r#"template = "brew_cask_version"
cask = "example"
prefix = "/opt/../homebrew""#,
        r#"template = "brew_cask_version"
cask = "example"
prefix = "/opt//homebrew""#,
        r#"template = "brew_cask_version"
cask = "example"
prefix = "/opt/homebrew/""#,
        r#"template = "brew_cask_version"
cask = "example"
prefix = "/opt/homebrew"
argv = ["brew", "info"]"#,
    ] {
        assert!(
            Template::from_table(table(bad), &reg()).is_err(),
            "accepted {bad}"
        );
    }
    let t = Template::from_table(
        table(
            r#"template = "brew_formula_version"
formula = "python@3.13"
prefix = "/opt/homebrew""#,
        ),
        &reg(),
    )
    .unwrap();
    assert_eq!(t.role(), Role::Probe);
    assert_eq!(
        render(&t, &reg()).unwrap(),
        Rendered::FileRead {
            reader: "brew_formula_version",
            root: "/opt/homebrew".into(),
            target: "python@3.13".into(),
        }
    );
    // It round-trips through its table.
    assert_eq!(Template::from_table(t.to_table(), &reg()).unwrap(), t);
    let c = Template::from_table(
        table(
            r#"template = "brew_cask_version"
cask = "example-app"
prefix = "/usr/local""#,
        ),
        &reg(),
    )
    .unwrap();
    assert!(matches!(
        render(&c, &reg()).unwrap(),
        Rendered::FileRead {
            reader: "brew_cask_version",
            ..
        }
    ));
}

/// Review P97: a Homebrew reader's prefix, name and kind are part of the
/// record's probe fingerprint, so changing any of them refuses a check
/// started under the old one.
#[test]
fn brew_reader_changes_move_the_probe_fingerprint() {
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::evidence::Axis;
    let spec = |installed: &str| {
        let src = CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo local\"\ntransport = \"local\"\n"
                .into(),
            records: vec![format!(
                "id = \"x\"\nname = \"x\"\nkind = \"app\"\nhost = \"demo-local\"\n\n[installed]\n{installed}\n"
            )],
        };
        let cat = Catalog::from_sources(&src, &reg()).unwrap();
        cat.probe_spec(cat.record("x").unwrap(), Axis::Installed, &reg())
            .unwrap()
    };
    let base =
        spec("template = \"brew_formula_version\"\nformula = \"wget\"\nprefix = \"/opt/homebrew\"");
    assert!(
        base.contains("read 3.7.0") || base.contains("read contract"),
        "{base}"
    );
    for other in [
        "template = \"brew_formula_version\"\nformula = \"wget\"\nprefix = \"/usr/local\"",
        "template = \"brew_formula_version\"\nformula = \"curl\"\nprefix = \"/opt/homebrew\"",
        "template = \"brew_cask_version\"\ncask = \"wget\"\nprefix = \"/opt/homebrew\"",
    ] {
        assert_ne!(spec(other), base, "{other}");
    }
    assert_eq!(
        spec("template = \"brew_formula_version\"\nformula = \"wget\"\nprefix = \"/opt/homebrew\""),
        base
    );
}

/// DESIGN 3.7.4: the app readers' roots and paths are checked before any
/// I/O, render as file reads and round-trip.
#[test]
fn app_reader_templates_checked_and_rendered_as_file_reads() {
    let good_runtime = r#"template = "runtime_state_version"
state_root = "/home/owner/.example"
state_file = "state/runtime.json"
versions_root = "/home/owner/.example/versions"
bin = "bin/example""#;
    let good_release = r#"template = "release_link_version"
prefix = "/opt/example"
platform = "linux-x64"
manifest = "manifest.json"
launcher = "bin/example""#;
    for src in [good_runtime, good_release] {
        let t = Template::from_table(table(src), &reg()).unwrap();
        assert_eq!(t.role(), Role::Probe);
        assert!(matches!(
            render(&t, &reg()).unwrap(),
            Rendered::FileRead { .. }
        ));
        assert_eq!(Template::from_table(t.to_table(), &reg()).unwrap(), t);
    }
    for (from, to) in [
        (
            "state_root = \"/home/owner/.example\"",
            "state_root = \"home/owner\"",
        ),
        (
            "state_file = \"state/runtime.json\"",
            "state_file = \"../runtime.json\"",
        ),
        (
            "state_file = \"state/runtime.json\"",
            "state_file = \"/etc/passwd\"",
        ),
        ("bin = \"bin/example\"", "bin = \"bin//example\""),
    ] {
        let src = good_runtime.replace(from, to);
        assert!(Template::from_table(table(&src), &reg()).is_err(), "{src}");
    }
    for (from, to) in [
        ("prefix = \"/opt/example\"", "prefix = \"/opt/../example\""),
        ("platform = \"linux-x64\"", "platform = \"linux x64\""),
        (
            "manifest = \"manifest.json\"",
            "manifest = \"./manifest.json\"",
        ),
        (
            "launcher = \"bin/example\"",
            "launcher = \"bin/example\"\nargv = [\"x\"]",
        ),
    ] {
        let src = good_release.replace(from, to);
        assert!(Template::from_table(table(&src), &reg()).is_err(), "{src}");
    }
}
