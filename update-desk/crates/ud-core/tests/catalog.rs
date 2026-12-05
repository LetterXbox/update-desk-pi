use std::fs;
use std::path::{Path, PathBuf};

use ud_core::catalog::{Catalog, CatalogError, Kind};
use ud_core::templates::{ProbeRegistry, Template};
use ud_core::version::{Channel, Scheme};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1")
}

#[test]
fn catalog_loads_examples() {
    let c = Catalog::load(&examples()).unwrap();
    assert!(c.hosts().len() >= 2);
    assert!(c.records().len() >= 4);
    let cli = c.record("example-cli").unwrap();
    assert_eq!(cli.kind, Kind::App);
    assert_eq!(cli.host, "demo-local");
    let up = cli.upstream.as_ref().unwrap();
    assert_eq!(up.scheme, Scheme::Semver);
    assert_eq!(up.channel, Channel::Tag("latest".into()));
    assert!(up.constraint.is_some());
    assert!(matches!(
        cli.installed,
        Some(Template::NpmGlobalVersion { .. })
    ));
    assert_eq!(cli.update_plan.as_ref().unwrap().steps.len(), 1);
    // Every record's host exists and no example uses a custom command.
    for r in c.records() {
        assert!(c.host(&r.host).is_some(), "{} host", r.id);
        assert!(!r.installed.as_ref().is_some_and(|t| t.is_custom()));
    }
}

/// DESIGN 15.3's reader boundary: the shipped example catalog reads
/// every installed version with a reader the checks run, never a program
/// reader refused in system context (DESIGN 15.3). Each example with a
/// reader is a version-2 card whose reader is a file reader, or dpkg's
/// records, and whose form the checker accepts.
#[test]
fn the_shipped_examples_read_their_versions_without_a_program() {
    use ud_core::machine::InstalledReader;
    let c = Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/catalog"))
        .unwrap();
    let mut read = Vec::new();
    for r in c.records() {
        assert!(c.host(&r.host).is_some(), "{} host", r.id);
        if let Some(t) = &r.installed {
            assert!(
                t.system_context_refusal().is_none(),
                "{}: {}",
                r.id,
                t.name()
            );
        }
        if let Some(m) = &r.machine {
            match &m.installed {
                InstalledReader::FileVersion { .. } | InstalledReader::PipMetadata { .. } => {}
                InstalledReader::Template(t) => {
                    assert!(
                        t.system_context_refusal().is_none(),
                        "{}: {}",
                        r.id,
                        t.name()
                    );
                    assert!(!t.is_custom(), "{}", r.id);
                }
            }
            let input = ud_core::checker::CheckInput::new(
                &r.to_toml(),
                &r.host,
                None,
                ud_core::checker::Author::Owner,
                Vec::new(),
            );
            let reg = ProbeRegistry::builtin();
            assert!(
                ud_core::checker::parse_card(&input, &reg).is_ok(),
                "{}: {:?}",
                r.id,
                ud_core::checker::parse_card(&input, &reg).err()
            );
            assert!(
                !matches!(
                    ud_core::checker::evaluate(&input, &reg).verdict,
                    ud_core::checker::Verdict::Failed { step: 1, .. }
                ),
                "{}: {:?}",
                r.id,
                ud_core::checker::evaluate(&input, &reg).verdict
            );
            read.push(r.id.as_str());
        }
    }
    read.sort_unstable();
    assert_eq!(
        read,
        [
            "demo-node",
            "example-cli",
            "example-cli-plugin",
            "example-tool"
        ]
    );
}

const HOSTS: &str = r#"
[[host]]
id = "demo-local"
name = "Demo local"
transport = "local"
"#;

fn load_one(record: &str) -> Result<Catalog, CatalogError> {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fs::write(dir.path().join("hosts.toml"), HOSTS).unwrap();
    fs::create_dir(dir.path().join("records")).unwrap();
    fs::write(dir.path().join("records/demo-x.toml"), record).unwrap();
    Catalog::load(dir.path())
}

const BASE: &str = r#"id = "demo-x"
name = "Demo X"
kind = "app"
host = "demo-local"
"#;

#[test]
fn minimal_record_loads() {
    let c = load_one(&format!(
        "{BASE}\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n"
    ))
    .unwrap();
    assert_eq!(c.records().len(), 1);
}

#[test]
fn catalog_rejects_sh_c_without_custom_trust() {
    // Raw argv smuggled next to a built-in template.
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\nargv = [\"sh\", \"-c\", \"touch /tmp/x\"]\n"
    );
    assert!(
        load_one(&r).is_err(),
        "argv beside registry_version accepted"
    );
    // Raw argv with no template at all.
    let r = format!("{BASE}\n[installed]\nargv = [\"sh\", \"-c\", \"touch /tmp/x\"]\n");
    assert!(load_one(&r).is_err(), "bare argv accepted");
    // Custom command without trust fields.
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"custom_command\"\nargv = [\"sh\", \"-c\", \"touch /tmp/x\"]\n"
    );
    assert!(load_one(&r).is_err(), "untrusted custom command accepted");
    // Trust claimed by something other than the owner.
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"custom_command\"\nargv = [\"sh\", \"-c\", \"x\"]\ncustom_command_trusted_by = \"assistant\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\n"
    );
    assert!(load_one(&r).is_err(), "assistant trust accepted");
    // With owner trust it loads, badged custom.
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"custom_command\"\nargv = [\"sh\", \"-c\", \"x\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\n"
    );
    let c = load_one(&r).unwrap();
    assert!(
        c.record("demo-x")
            .unwrap()
            .installed
            .as_ref()
            .unwrap()
            .is_custom()
    );
}

#[test]
fn unknown_fields_rejected_everywhere() {
    assert!(load_one(&format!("{BASE}\nshell = true\n")).is_err());
    assert!(
        load_one(&format!(
            "{BASE}\n[upstream]\nadapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"\nurl = \"https://x.example\"\n"
        ))
        .is_err()
    );
    assert!(
        load_one(&format!(
            "{BASE}\n[update_plan]\nsteps = [ {{ template = \"npm_global_install\", package = \"@example/cli\", flags = \"--force\" }} ]\nrestart = []\n"
        ))
        .is_err()
    );
}

#[test]
fn roles_are_enforced() {
    // An update template as the installed probe.
    assert!(
        load_one(&format!(
            "{BASE}\n[installed]\ntemplate = \"npm_global_install\"\npackage = \"@example/cli\"\n"
        ))
        .is_err()
    );
    // A probe template as an update step.
    assert!(
        load_one(&format!(
            "{BASE}\n[update_plan]\nsteps = [ {{ template = \"npm_global_version\", package = \"@example/cli\" }} ]\nrestart = []\n"
        ))
        .is_err()
    );
    // A custom command as an update step.
    assert!(
        load_one(&format!(
            "{BASE}\n[update_plan]\nsteps = [ {{ template = \"custom_command\", argv = [\"x\"], custom_command_trusted_by = \"owner\", custom_command_trusted_at = \"2026-10-22T10:00:00Z\" }} ]\nrestart = []\n"
        ))
        .is_err()
    );
}

#[test]
fn references_are_checked() {
    let r = BASE.replace("demo-local", "demo-missing");
    assert!(matches!(
        load_one(&r),
        Err(CatalogError::UnknownHost { .. })
    ));
    let r = BASE.replace("\"app\"", "\"component\"");
    assert!(load_one(&r).is_err(), "component without parent accepted");
    let r = format!("{BASE}parent = \"demo-x\"\n");
    assert!(load_one(&r).is_err(), "app with parent accepted");
    assert!(load_one(&BASE.replace("demo-x", "Demo X!")).is_err());
}

#[test]
fn duplicate_record_ids_rejected() {
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fs::write(dir.path().join("hosts.toml"), HOSTS).unwrap();
    fs::create_dir(dir.path().join("records")).unwrap();
    fs::write(dir.path().join("records/a.toml"), BASE).unwrap();
    fs::write(dir.path().join("records/b.toml"), BASE).unwrap();
    assert!(matches!(
        Catalog::load(dir.path()),
        Err(CatalogError::Duplicate { .. })
    ));
}

#[test]
fn upstream_constraint_parsed_with_scheme() {
    let r = format!(
        "{BASE}\n[upstream]\nadapter = \"pypi\"\npackage = \"example-lib\"\nscheme = \"pep440\"\nchannel = \"stable\"\nconstraint = \">=1.0, <2\"\n"
    );
    let c = load_one(&r).unwrap();
    let up = c.record("demo-x").unwrap().upstream.as_ref().unwrap();
    assert!(up.constraint.as_ref().unwrap().matches("1.5").unwrap());
    let r = format!(
        "{BASE}\n[upstream]\nadapter = \"pypi\"\npackage = \"example-lib\"\nscheme = \"opaque\"\nchannel = \"stable\"\nconstraint = \">=1.0\"\n"
    );
    assert!(
        load_one(&r).is_err(),
        "ordering constraint on opaque accepted"
    );
}

#[test]
fn load_with_custom_registry_validates_programs() {
    let reg = ProbeRegistry::from_toml(
        r#"rev = 7
[version.demo-tool]
argv = ["--version"]
parser = "first_line"
side_effects = "Synthetic test entry: prints a version and exits."
"#,
    )
    .unwrap();
    let dir = tempfile::Builder::new()
        .permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700))
        .tempdir()
        .unwrap();
    fs::write(dir.path().join("hosts.toml"), HOSTS).unwrap();
    fs::create_dir(dir.path().join("records")).unwrap();
    fs::write(
        dir.path().join("records/demo-x.toml"),
        format!("{BASE}\n[installed]\ntemplate = \"registry_version\"\nprogram = \"demo-tool\"\n"),
    )
    .unwrap();
    assert!(
        Catalog::load(dir.path()).is_err(),
        "builtin has no demo-tool"
    );
    assert!(Catalog::load_with(dir.path(), &reg).is_ok());
}

#[test]
fn catalog_round_trips_through_sources() {
    let reg = ProbeRegistry::builtin();
    let c = Catalog::load(&examples()).unwrap();
    let src = c.to_sources();
    let back = Catalog::from_sources(&src, &reg).unwrap();
    assert_eq!(c, back);
    // Canonical: serializing again gives identical text.
    assert_eq!(back.to_sources(), src);
}

#[test]
fn custom_command_round_trips_with_trust() {
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\", \"--version\"]\nversion_regex = '^demo (\\S+)'\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\n"
    );
    let c = load_one(&r).unwrap();
    let back = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(c, back);
}

#[test]
fn probe_spec_changes_only_with_the_probe() {
    use ud_core::evidence::Axis;
    let reg = ProbeRegistry::builtin();
    let c = Catalog::load(&examples()).unwrap();
    let cli = c.record("example-cli").unwrap();
    let a = c.probe_spec(cli, Axis::Installed, &reg).unwrap();
    let up = c.probe_spec(cli, Axis::Upstream, &reg).unwrap();
    assert_ne!(a, up);
    // A pin change does not change what is fetched.
    let mut pinned = cli.clone();
    pinned.upstream.as_mut().unwrap().constraint = None;
    assert_eq!(c.probe_spec(&pinned, Axis::Upstream, &reg).unwrap(), up);
    // A package change does.
    let mut other = cli.clone();
    other.installed = Some(
        ud_core::templates::Template::from_table(
            "template = \"npm_global_version\"\npackage = \"@example/other\""
                .parse()
                .unwrap(),
            &reg,
        )
        .unwrap(),
    );
    assert_ne!(c.probe_spec(&other, Axis::Installed, &reg).unwrap(), a);
    // Moving the record to another host changes the installed probe.
    let mut moved = cli.clone();
    moved.host = "demo-remote".into();
    assert_ne!(c.probe_spec(&moved, Axis::Installed, &reg).unwrap(), a);
    // Changing only the SSH identity changes the remote record's probe.
    let tool = c.record("example-tool").unwrap();
    let before = c.probe_spec(tool, Axis::Installed, &reg).unwrap();
    let mut src = c.to_sources();
    src.hosts = src
        .hosts
        .replace("demo-remote_ed25519", "demo-remote-2_ed25519");
    let c2 = Catalog::from_sources(&src, &reg).unwrap();
    assert_ne!(c2.probe_spec(tool, Axis::Installed, &reg).unwrap(), before);
    // Renaming a host for display does not.
    let mut src = c.to_sources();
    src.hosts = src.hosts.replace("Demo remote", "Demo remote (renamed)");
    let c3 = Catalog::from_sources(&src, &reg).unwrap();
    assert_eq!(c3.probe_spec(tool, Axis::Installed, &reg).unwrap(), before);
    // No upstream adapter → no upstream probe.
    let os = c.record("demo-remote-os").unwrap();
    assert!(c.probe_spec(os, Axis::Upstream, &reg).is_none());
}

// --- Astra M1-B finding 2: custom-command trust names its context ---

#[test]
fn custom_command_trust_context_round_trips() {
    let ctx = Catalog::load(&examples())
        .unwrap()
        .trust_context("demo-local")
        .unwrap();
    let r = format!(
        "{BASE}\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    );
    let c = load_one(&r).unwrap();
    let Some(ud_core::templates::Template::Custom(cc)) = &c.record("demo-x").unwrap().installed
    else {
        panic!()
    };
    assert_eq!(cc.trusted_for(), Some(ctx.as_str()));
    assert_eq!(c.trust_context("demo-local"), Some(ctx.clone()));
    assert_eq!(
        c.execution_context("demo-local").as_deref(),
        Some("demo-local local exec-v2 cwd=/ env=PATH,LANG,HOME")
    );
    assert!(c.has_custom_commands());
    let back = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(back, c);
}

#[test]
fn execution_context_covers_account_destination_and_identity() {
    let c = Catalog::load(&examples()).unwrap();
    let ctx = c.execution_context("demo-remote").unwrap();
    assert!(ctx.contains("deploy@demo-remote.example:22"), "{ctx}");
    assert!(
        ctx.contains("identity=/srv/update-desk/ssh/demo-remote_ed25519"),
        "{ctx}"
    );
    assert!(!c.has_custom_commands());
}

// --- Astra P2-C1: the execution contract is part of probe and trust identity ---

#[test]
fn execution_contract_is_bound_into_probe_spec_and_trust_context() {
    let cat = Catalog::load(&examples()).unwrap();
    let reg = ProbeRegistry::builtin();
    let r = cat
        .records()
        .iter()
        .find(|r| r.installed.is_some())
        .unwrap();
    let spec = cat
        .probe_spec(r, ud_core::evidence::Axis::Installed, &reg)
        .unwrap();
    assert!(
        spec.contains(ud_core::catalog::EXECUTION_CONTRACT),
        "{spec}"
    );
    let ctx = cat.execution_context(&r.host).unwrap();
    assert!(ctx.contains(ud_core::catalog::EXECUTION_CONTRACT), "{ctx}");
    // Trust recorded under the previous contract no longer matches, so the
    // runner reports `custom_trust_stale`.
    let trust = cat.trust_context(&r.host).unwrap();
    assert_ne!(trust, format!("{} local", r.host));
    assert_ne!(trust, format!("{} local {}", r.host, "exec-v1"));
}

// --- Astra P3-C4: renewed trust fits whatever the context's length ---

#[test]
fn trust_context_is_fixed_length_and_reloads_for_long_identity() {
    let mut src = Catalog::load(&examples()).unwrap().to_sources();
    let long = format!("/srv/{}/id_ed25519", "k".repeat(900));
    src.hosts = src
        .hosts
        .replace("/srv/update-desk/ssh/demo-remote_ed25519", &long);
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert!(cat.execution_context("demo-remote").unwrap().len() > 512);
    let ctx = cat.trust_context("demo-remote").unwrap();
    assert_eq!(ctx.len(), "ctx1-sha256:".len() + 64);
    src.records.push(format!(
        "id = \"demo-custom\"\nname = \"Demo custom\"\nkind = \"app\"\nhost = \"demo-remote\"\n\n[installed]\ntemplate = \"custom_command\"\nargv = [\"demo-tool\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    ));
    let back = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert_eq!(back.trust_context("demo-remote"), Some(ctx));
}

// --- Task 20a: record cards (DESIGN 3.6) ---

fn with_card_section(
    mut src: ud_core::catalog::CatalogSources,
    from: &str,
    to: &str,
) -> Result<Catalog, CatalogError> {
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli\""))
        .unwrap();
    assert!(src.records[i].contains(from), "{from}");
    src.records[i] = src.records[i].replace(from, to);
    Catalog::from_sources(&src, &ProbeRegistry::builtin())
}

#[test]
fn card_round_trips_through_sources() {
    let c = Catalog::load(&examples()).unwrap();
    let r = c.record("example-cli").unwrap();
    let about = r.about.as_ref().unwrap();
    assert_eq!(about.vendor.as_deref(), Some("Example Org"));
    assert_eq!(about.docs.len(), 1);
    let expect = r.upstream.as_ref().unwrap().expect.as_ref().unwrap();
    assert_eq!(expect.example_version.as_deref(), Some("3.5.0"));
    assert_eq!(r.provenance.len(), 5);
    assert_eq!(
        r.provenance["about"].source,
        ud_core::card::Source::Assistant
    );
    assert_eq!(r.provenance["about"].evidence.len(), 1);
    let src = c.to_sources();
    let back = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert_eq!(back, c);
    assert_eq!(back.to_sources(), src);
}

#[test]
fn expect_excluded_from_adapter_params_and_probe_rev() {
    let reg = ProbeRegistry::builtin();
    let c = Catalog::load(&examples()).unwrap();
    let src = c.to_sources();
    let changed = with_card_section(
        src,
        "example_version = \"3.5.0\"",
        "example_version = \"9.9.9\"",
    )
    .unwrap();
    for axis in [
        ud_core::evidence::Axis::Installed,
        ud_core::evidence::Axis::Upstream,
        ud_core::evidence::Axis::Notes,
    ] {
        let a = c.probe_spec(c.record("example-cli").unwrap(), axis, &reg);
        let b = changed.probe_spec(changed.record("example-cli").unwrap(), axis, &reg);
        assert_eq!(a, b, "{axis:?}");
        assert!(!a.unwrap().contains("expect"));
    }
    // Adapter parameters are the same; only the descriptive part differs.
    let (ua, ub) = (
        c.record("example-cli").unwrap().upstream.as_ref().unwrap(),
        changed
            .record("example-cli")
            .unwrap()
            .upstream
            .as_ref()
            .unwrap(),
    );
    assert_eq!(ua.adapter, ub.adapter);
    assert_ne!(ua.expect, ub.expect);
}

#[test]
fn descriptive_field_bounds_enforced() {
    let src = Catalog::load(&examples()).unwrap().to_sources();
    let bad = [
        // https only, no credentials, no fragment
        (
            "\"https://example.invalid/cli\"",
            "\"http://example.invalid/cli\"",
        ),
        (
            "\"https://example.invalid/cli\"",
            "\"https://u:p@example.invalid/cli\"",
        ),
        (
            "\"https://example.invalid/cli\"",
            "\"https://example.invalid/cli#x\"",
        ),
        ("\"https://example.invalid/cli\"", "\"javascript:alert(1)\""),
        // control characters and length
        ("vendor = \"Example Org\"", "vendor = \"Example\\u0007Org\""),
        ("vendor = \"Example Org\"", "vendor = \"Example\\nOrg\""),
        (
            "vendor = \"Example Org\"",
            &format!("vendor = \"{}\"", "v".repeat(121)),
        ),
        ("vendor = \"Example Org\"", "vendor = \"\""),
        ("vendor = \"Example Org\"", "vendor = \" padded\""),
        // unknown fields stay refused
        (
            "vendor = \"Example Org\"",
            "vendor = \"Example Org\"\ncolor = \"red\"",
        ),
        (
            "example_version = \"3.5.0\"",
            "example_version = \"3.5.0 beta\"",
        ),
        (
            "example_version = \"3.5.0\"",
            "example_version = \"3.5.0\"\nurl = \"https://x.invalid\"",
        ),
        // provenance: known sources, RFC 3339, sha256 evidence
        ("source = \"owner\"", "source = \"maintainer\""),
        ("at = \"2026-10-25T10:05:00Z\"", "at = \"yesterday\""),
        (
            "\"sha256:0000000000000000000000000000000000000000000000000000000000000001\"",
            "\"md5:0\"",
        ),
    ];
    for (from, to) in bad {
        let e = with_card_section(src.clone(), from, to);
        assert!(e.is_err(), "{to:?} was accepted");
    }
    let docs: Vec<String> = (0..17)
        .map(|i| format!("\"https://example.invalid/{i}\""))
        .collect();
    assert!(
        with_card_section(
            src.clone(),
            "docs = [\"https://example.invalid/cli/docs/upgrade\"]",
            &format!("docs = [{}]", docs.join(", ")),
        )
        .is_err()
    );
    // Notes may span lines.
    let ok = with_card_section(
        src,
        "notes = \"Upgrade guide",
        "notes = \"First line\\nUpgrade guide",
    )
    .unwrap();
    assert!(
        ok.record("example-cli")
            .unwrap()
            .about
            .as_ref()
            .unwrap()
            .notes
            .as_ref()
            .unwrap()
            .contains('\n')
    );
}

#[test]
fn provenance_names_only_present_sections_and_carries_no_trust() {
    let src = Catalog::load(&examples()).unwrap().to_sources();
    // A section the record lacks, or an unknown one, is refused.
    let mut no_notes = src.clone();
    let i = no_notes
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli\""))
        .unwrap();
    let mut t: toml::Table = no_notes.records[i].parse().unwrap();
    t.remove("notes");
    no_notes.records[i] = toml::to_string(&t).unwrap();
    let e = Catalog::from_sources(&no_notes, &ProbeRegistry::builtin()).unwrap_err();
    assert!(e.to_string().contains("does not have"), "{e}");
    for to in [
        "[provenance.secrets]\nsource = \"owner\"\nat = \"2026-10-25T10:05:00Z\"\n",
        // Trust cannot be claimed through provenance.
        "[provenance.extra]\nsource = \"owner\"\nat = \"2026-10-25T10:05:00Z\"\ntrusted_by = \"owner\"\n",
    ] {
        let mut s = src.clone();
        s.records[i].push_str(to);
        assert!(
            Catalog::from_sources(&s, &ProbeRegistry::builtin()).is_err(),
            "{to}"
        );
    }
    let mut s = src.clone();
    let mut t: toml::Table = s.records[i].parse().unwrap();
    t["provenance"]["update_plan"]
        .as_table_mut()
        .unwrap()
        .insert("trusted_by".into(), "owner".into());
    s.records[i] = toml::to_string(&t).unwrap();
    assert!(Catalog::from_sources(&s, &ProbeRegistry::builtin()).is_err());
}

#[test]
fn observations_not_stored_in_card() {
    let src = Catalog::load(&examples()).unwrap().to_sources();
    // Observed versions are evidence; the card has no field for them.
    for to in [
        "vendor = \"Example Org\"\ninstalled_version = \"3.4.0\"",
        "vendor = \"Example Org\"\nlatest_version = \"3.5.0\"",
        "example_version = \"3.5.0\"\nobserved = \"3.5.0\"",
    ] {
        let from = to.split('\n').next().unwrap();
        assert!(with_card_section(src.clone(), from, to).is_err(), "{to}");
    }
    let mut s = src;
    let i = s
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli\""))
        .unwrap();
    s.records[i].push_str("\n[observed]\ninstalled = \"3.4.0\"\n");
    assert!(Catalog::from_sources(&s, &ProbeRegistry::builtin()).is_err());
}

#[test]
fn import_labels_unattributed_sections() {
    let mut c = Catalog::load(&examples()).unwrap();
    let at = chrono::DateTime::parse_from_rfc3339("2026-10-26T09:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    c.stamp_missing_provenance(ud_core::card::Source::Import, at);
    let node = c.record("demo-node").unwrap();
    assert!(!node.provenance.is_empty());
    assert!(
        node.provenance
            .values()
            .all(|p| p.source == ud_core::card::Source::Import && p.at == at)
    );
    // Attributed sections keep their provenance.
    let cli = c.record("example-cli").unwrap();
    assert_eq!(
        cli.provenance["about"].source,
        ud_core::card::Source::Assistant
    );
    let back = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(back, c);
}

/// Review P37: importing the same file again keeps each unchanged
/// section's provenance; a changed section is labelled anew.
#[test]
fn reimport_keeps_unchanged_provenance() {
    let t = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let mut old = Catalog::load(&examples()).unwrap();
    old.stamp_missing_provenance(ud_core::card::Source::Import, t("2026-10-26T09:00:00Z"));
    let mut again = Catalog::load(&examples()).unwrap();
    again.carry_provenance(&old);
    again.stamp_missing_provenance(ud_core::card::Source::Import, t("2026-10-28T09:00:00Z"));
    assert_eq!(again, old);
    let mut src = Catalog::load(&examples()).unwrap().to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"demo-node\""))
        .unwrap();
    src.records[i] = src.records[i].replace("channel = \"stable\"", "channel = \"any\"");
    let mut changed = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    changed.carry_provenance(&old);
    changed.stamp_missing_provenance(ud_core::card::Source::Import, t("2026-10-28T09:00:00Z"));
    let node = changed.record("demo-node").unwrap();
    assert_eq!(node.provenance["upstream"].at, t("2026-10-28T09:00:00Z"));
    assert_eq!(node.provenance["installed"].at, t("2026-10-26T09:00:00Z"));
}

// --- Task 20a part 2: custom update steps and their pairs (DESIGN 4.2) ---

fn ctx_local() -> String {
    Catalog::load(&examples())
        .unwrap()
        .trust_context("demo-local")
        .unwrap()
}

/// example-cli-plugin with a custom update step; `extra` is appended to
/// the step table.
fn plugin_step_src(ctx: &str, extra: &str) -> ud_core::catalog::CatalogSources {
    let mut src = Catalog::load(&examples()).unwrap().to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli-plugin\""))
        .unwrap();
    let trust = format!(
        "custom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-26T10:00:00Z\"\ncustom_command_trusted_for = \"{ctx}\"\n"
    );
    src.records[i].push_str(&format!(
        r#"
[[update_plan.custom_steps]]
id = "plugin-update"
argv = ["example-cli", "plugins", "update", "cli-plugin"]
{trust}
[update_plan.custom_steps.candidate]
argv = ["example-cli", "plugins", "outdated", "cli-plugin"]
version_regex = '^cli-plugin \S+ (\S+)$'
{trust}
[update_plan.custom_steps.collateral]
argv = ["example-cli", "plugins", "list"]
line_regex = '^(?P<name>\S+) (?P<version>\S+)$'
end_marker = "-- end --"
scope = "example-cli plugins"
{trust}
[update_plan.custom_steps.effect]
records = ["example-cli-plugin"]
resources = ["example-cli:plugins"]

[update_plan.custom_steps.source]
channel = "stable"
{extra}"#
    ));
    src
}

fn plugin_step(c: &Catalog) -> &ud_core::pair::CustomStep {
    &c.record("example-cli-plugin")
        .unwrap()
        .update_plan
        .as_ref()
        .unwrap()
        .custom_steps[0]
}

/// The plugin step, attested by the owner for `ctx`.
fn attested(ctx: &str) -> Catalog {
    let c = Catalog::from_sources(&plugin_step_src(ctx, ""), &ProbeRegistry::builtin()).unwrap();
    let mut step = plugin_step(&c).clone();
    step.attest(ctx, "2026-10-26T10:05:00Z".parse().unwrap())
        .unwrap();
    let mut src = c.to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli-plugin\""))
        .unwrap();
    let mut t: toml::Table = src.records[i].parse().unwrap();
    t["update_plan"]["custom_steps"].as_array_mut().unwrap()[0] = step.to_table().into();
    src.records[i] = toml::to_string(&t).unwrap();
    Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap()
}

#[test]
fn candidate_and_collateral_commands_round_trip_with_their_step() {
    use ud_core::pair::PairStatus;
    let ctx = ctx_local();
    let c = attested(&ctx);
    let s = plugin_step(&c);
    assert_eq!(s.command.argv()[2], "update");
    assert_eq!(
        s.candidate.as_ref().unwrap().version_regex(),
        Some(r"^cli-plugin \S+ (\S+)$")
    );
    let col = s.collateral.as_ref().unwrap();
    assert_eq!(col.scope, "example-cli plugins");
    assert_eq!(col.parser.end_marker.as_deref(), Some("-- end --"));
    assert_eq!(s.status(&ctx), PairStatus::Attested);
    let back = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(back, c);
    assert_eq!(plugin_step(&back).status(&ctx), PairStatus::Attested);
    // A custom step is unpinned and counts as a custom command.
    let plan = c
        .record("example-cli-plugin")
        .unwrap()
        .update_plan
        .as_ref()
        .unwrap();
    assert_eq!(
        plan.guarantee(),
        Some(ud_core::templates::Guarantee::Unpinned)
    );
    assert!(c.has_custom_commands());
    // Installed probes and their fingerprints are unaffected.
    let reg = ProbeRegistry::builtin();
    let plain = Catalog::load(&examples()).unwrap();
    for axis in [
        ud_core::evidence::Axis::Installed,
        ud_core::evidence::Axis::Upstream,
    ] {
        assert_eq!(
            c.probe_spec(c.record("example-cli-plugin").unwrap(), axis, &reg),
            plain.probe_spec(plain.record("example-cli-plugin").unwrap(), axis, &reg)
        );
    }
}

#[test]
fn changing_any_pair_member_or_parser_voids_attestation() {
    use ud_core::pair::PairStatus;
    let ctx = ctx_local();
    let base = attested(&ctx).to_sources();
    let i = base
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli-plugin\""))
        .unwrap();
    let edits: [(&str, &str, &str); 11] = [
        ("argv", "", "update"),
        ("candidate", "argv", "outdated"),
        ("candidate", "version_regex", ""),
        ("collateral", "argv", "list"),
        ("collateral", "line_regex", ""),
        ("collateral", "end_marker", ""),
        ("collateral", "scope", ""),
        ("effect", "records", ""),
        ("effect", "resources", ""),
        ("source", "channel", ""),
        ("source", "repository", ""),
    ];
    for (sec, key, _) in edits {
        let mut src = base.clone();
        let mut t: toml::Table = src.records[i].parse().unwrap();
        let step = t["update_plan"]["custom_steps"].as_array_mut().unwrap()[0]
            .as_table_mut()
            .unwrap();
        let target = if key.is_empty() {
            step
        } else {
            step[sec].as_table_mut().unwrap()
        };
        let k = if key.is_empty() { sec } else { key };
        let v = match k {
            "argv" => toml::Value::Array(vec!["demo".into(), "other".into()]),
            "version_regex" => r"^cli-plugin (\S+)$".into(),
            "line_regex" => r"^(?P<version>\S+) (?P<name>\S+)$".into(),
            "end_marker" => "END".into(),
            "scope" => "all plugins".into(),
            "records" => {
                toml::Value::Array(vec!["example-cli-plugin".into(), "example-cli".into()])
            }
            "resources" => toml::Value::Array(vec!["example-cli:cache".into()]),
            "channel" => "beta".into(),
            "repository" => "https://example.invalid/plugins".into(),
            _ => unreachable!(),
        };
        target.insert(k.into(), v);
        src.records[i] = toml::to_string(&t).unwrap();
        let c = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
        assert_eq!(
            plugin_step(&c).status(&ctx),
            PairStatus::Void,
            "{sec}.{key}"
        );
    }
    // A different execution context: the members' trust no longer applies.
    let c = attested(&ctx);
    assert_eq!(
        plugin_step(&c).status("ctx1-sha256:0000"),
        PairStatus::Untrusted("update")
    );
    // Renewing a member's trust for the same context keeps the attestation.
    let mut src = base.clone();
    src.records[i] = src.records[i].replace("2026-10-26T10:00:00Z", "2026-10-26T11:00:00Z");
    let c = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    assert_eq!(plugin_step(&c).status(&ctx), PairStatus::Attested);
}

#[test]
fn pair_attestation_requires_complete_pair_and_trusted_members() {
    use ud_core::pair::PairStatus;
    let ctx = ctx_local();
    let c = Catalog::from_sources(&plugin_step_src(&ctx, ""), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(plugin_step(&c).status(&ctx), PairStatus::Unattested);
    let at = "2026-10-26T10:05:00Z".parse().unwrap();
    // A member trusted for another context cannot be attested.
    let mut s = plugin_step(&c).clone();
    assert!(s.attest("ctx1-sha256:0000", at).is_err());
    // Missing members make the pair incomplete; it is still a valid record.
    for drop in ["candidate", "collateral", "effect", "source"] {
        let mut t = s.to_table();
        t.remove(drop);
        let mut partial = ud_core::pair::CustomStep::from_table(t, "example-cli-plugin").unwrap();
        assert!(
            matches!(partial.status(&ctx), PairStatus::Incomplete(_)),
            "{drop}"
        );
        assert!(partial.attest(&ctx, at).is_err(), "{drop}");
    }
    s.attest(&ctx, at).unwrap();
    assert_eq!(s.status(&ctx), PairStatus::Attested);
}

#[test]
fn orphan_candidate_or_listing_refused() {
    let ctx = ctx_local();
    let reg = ProbeRegistry::builtin();
    let mut src = Catalog::load(&examples()).unwrap().to_sources();
    let i = src
        .records
        .iter()
        .position(|r| r.contains("id = \"example-cli-plugin\""))
        .unwrap();
    // A candidate or listing outside a step has nowhere to go.
    for orphan in [
        "[update_plan]\nrestart = []\n[update_plan.candidate]\nargv = [\"x\"]\n",
        "[candidate]\nargv = [\"x\"]\n",
        "[update_plan]\nrestart = []\n[[update_plan.collateral]]\nargv = [\"x\"]\n",
    ] {
        let mut s = src.clone();
        s.records[i].push_str(orphan);
        assert!(Catalog::from_sources(&s, &reg).is_err(), "{orphan}");
    }
    // Built-in and custom steps do not mix; step ids are unique.
    let mut s = plugin_step_src(&ctx, "");
    s.records[i].push_str("[[update_plan.steps]]\ntemplate = \"npm_global_install\"\npackage = \"@example/cli-plugin\"\n");
    let e = Catalog::from_sources(&s, &reg).unwrap_err();
    assert!(e.to_string().contains("not both"), "{e}");
    let mut t: toml::Table = plugin_step_src(&ctx, "").records[i].parse().unwrap();
    let steps = t["update_plan"]["custom_steps"].as_array_mut().unwrap();
    steps.push(steps[0].clone());
    src.records[i] = toml::to_string(&t).unwrap();
    assert!(
        Catalog::from_sources(&src, &reg)
            .unwrap_err()
            .to_string()
            .contains("twice")
    );
    // The effect set names existing records and includes the step's own.
    for (from, to) in [
        (
            "records = [\"example-cli-plugin\"]",
            "records = [\"example-cli-plugin\", \"no-such\"]",
        ),
        (
            "records = [\"example-cli-plugin\"]",
            "records = [\"example-cli\"]",
        ),
        // A candidate needs a version parser; a listing needs name and version groups.
        ("version_regex = '^cli-plugin \\S+ (\\S+)$'\n", ""),
        ("'^(?P<name>\\S+) (?P<version>\\S+)$'", "'^(\\S+) (\\S+)$'"),
        // Only the owner trusts and attests.
        (
            "custom_command_trusted_by = \"owner\"",
            "custom_command_trusted_by = \"assistant\"",
        ),
    ] {
        let mut s = plugin_step_src(&ctx, "");
        assert!(s.records[i].contains(from), "{from}");
        s.records[i] = s.records[i].replacen(from, to, 1);
        assert!(Catalog::from_sources(&s, &reg).is_err(), "{to}");
    }
    let s = plugin_step_src(
        &ctx,
        "[update_plan.custom_steps.attestation]\nby = \"assistant\"\nat = \"2026-10-26T10:05:00Z\"\ndigest = \"pair1-sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n",
    );
    assert!(Catalog::from_sources(&s, &reg).is_err());
}

/// A record's `[remedy]` (DESIGN 5.3 point 9): it round-trips, renders
/// only while open, and its step ids are unique across the record, so an
/// attestation names one pair (review P85-C3).
#[test]
fn remedy_section_round_trips_and_step_ids_are_unique_in_the_record() {
    let ctx = ctx_local();
    let c = Catalog::from_sources(&plugin_step_src(&ctx, ""), &ProbeRegistry::builtin()).unwrap();
    let with_remedy = |step_id: &str| {
        let mut src = c.to_sources();
        let i = src
            .records
            .iter()
            .position(|r| r.contains("id = \"example-cli-plugin\""))
            .unwrap();
        let mut t: toml::Table = src.records[i].parse().unwrap();
        let mut step = t["update_plan"]["custom_steps"][0]
            .as_table()
            .unwrap()
            .clone();
        step.insert("id".into(), step_id.into());
        let mut rt = toml::Table::new();
        rt.insert("id".into(), "remedy-7".into());
        rt.insert("batch".into(), "b-20261028-abcd".into());
        rt.insert("item".into(), "i1".into());
        rt.insert("custom_steps".into(), toml::Value::Array(vec![step.into()]));
        t.insert("remedy".into(), rt.into());
        src.records[i] = toml::to_string(&t).unwrap();
        Catalog::from_sources(&src, &ProbeRegistry::builtin())
    };
    let e = with_remedy("plugin-update").unwrap_err().to_string();
    assert!(e.contains("used twice in the record"), "{e}");
    let c = with_remedy("plugin-fix").unwrap();
    let again = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(again, c);
    let step_of = |c: &Catalog| {
        c.record("example-cli-plugin")
            .unwrap()
            .update_plan
            .as_ref()
            .unwrap()
            .custom_steps[0]
            .id
            .clone()
    };
    assert_eq!(
        step_of(&c.with_open_remedies(&Default::default())),
        "plugin-update"
    );
    let open = std::collections::BTreeSet::from([(
        "example-cli-plugin".to_owned(),
        "remedy-7".to_owned(),
    )]);
    assert_eq!(step_of(&c.with_open_remedies(&open)), "plugin-fix");
    // Another record's obligations under the same remedy id do not
    // activate it (review P86-C1).
    let other =
        std::collections::BTreeSet::from([("example-cli".to_owned(), "remedy-7".to_owned())]);
    assert_eq!(step_of(&c.with_open_remedies(&other)), "plugin-update");
}

/// DESIGN 3.7.3: `apt_updates` is an `os_packages` record's reader and
/// only one's; its defaults are the design's paths, and the registry's
/// commands are part of its probe fingerprint.
#[test]
fn apt_updates_belongs_to_os_packages_records() {
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::templates::{ProbeRegistry, Template};
    let reg = ProbeRegistry::builtin();
    let src = |kind: &str| CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
        records: vec![format!(
            "id = \"x\"\nname = \"x\"\nkind = \"{kind}\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"apt_updates\"\n"
        )],
    };
    assert!(Catalog::from_sources(&src("app"), &reg).is_err());
    let cat = Catalog::from_sources(&src("os_packages"), &reg).unwrap();
    let r = cat.record("x").unwrap();
    assert_eq!(
        r.installed,
        Some(Template::AptUpdates {
            link_roots: vec!["/usr/share/keyrings".into()],
        })
    );
    // APT's own trees only: a record cannot point the scans at other
    // trees than the commands read (review P102-C1).
    for key in ["etc_apt", "lists", "periodic"] {
        let src = CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
            records: vec![format!(
                "id = \"x\"\nname = \"x\"\nkind = \"os_packages\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"apt_updates\"\n{key} = \"/tmp/elsewhere\"\n"
            )],
        };
        assert!(Catalog::from_sources(&src, &reg).is_err(), "{key}");
    }
    let spec = cat
        .probe_spec(r, ud_core::evidence::Axis::Installed, &reg)
        .unwrap();
    for part in [
        "apt-get",
        "Debug::NoLocking=true",
        "apt-config",
        "update-stamp",
        "/var/lib/apt/lists",
        "/usr/bin/ls",
    ] {
        assert!(spec.contains(part), "{part}: {spec}");
    }
    // The whole sudo listing, argument by argument, in order (review
    // P107-C2).
    assert!(
        spec.contains(
            r#"apt_partial = ["sudo", "-n", "/usr/bin/ls", "-1A", "/var/lib/apt/lists/partial"]"#
        ),
        "{spec}"
    );
    // Another reader on an OS row is refused too.
    let other = CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n".into(),
        records: vec!["id = \"x\"\nname = \"x\"\nkind = \"os_packages\"\nhost = \"demo-local\"\n\n[installed]\ntemplate = \"dpkg_version\"\npackage = \"bash\"\n".into()],
    };
    assert!(Catalog::from_sources(&other, &reg).is_err());
}

/// PLAN Task 27: a host's per-user account logins (`[[host.account]]`)
/// round-trip through the catalog's canonical sources; a local host has
/// none, and an invalid one is refused.
#[test]
fn host_account_logins_round_trip() {
    use ud_core::catalog::{Catalog, CatalogSources};
    use ud_core::templates::ProbeRegistry;
    let reg = ProbeRegistry::builtin();
    let hosts = |extra: &str| CatalogSources {
        hosts: format!(
            "[[host]]\nid = \"demo-remote\"\nname = \"Demo\"\ntransport = \"ssh\"\nuser = \"update-desk\"\nhost = \"192.0.2.10\"\n{extra}"
        ),
        records: vec![],
    };
    let src = hosts(
        "[[host.account]]\nuser = \"demo\"\nidentity = \"/srv/keys/demo\"\n\n[[host.account]]\nuser = \"alice\"\n",
    );
    let cat = Catalog::from_sources(&src, &reg).unwrap();
    let h = cat.host("demo-remote").unwrap();
    let logins: Vec<(&str, Option<String>)> = h
        .accounts
        .iter()
        .map(|a| {
            (
                a.user.as_str(),
                a.identity.as_ref().map(|p| p.display().to_string()),
            )
        })
        .collect();
    assert_eq!(
        logins,
        [("alice", None), ("demo", Some("/srv/keys/demo".into()))]
    );
    let again = Catalog::from_sources(&cat.to_sources(), &reg).unwrap();
    assert_eq!(again.host("demo-remote").unwrap(), h);
    // A host without logins has the same sources as before they existed.
    let plain = Catalog::from_sources(&hosts(""), &reg).unwrap();
    assert!(!plain.to_sources().hosts.contains("account"));
    for bad in [
        "[[host.account]]\nuser = \"update-desk\"\n",
        "[[host.account]]\nuser = \"demo\"\n[[host.account]]\nuser = \"demo\"\n",
        "[[host.account]]\nuser = \"Demo User\"\n",
        "[[host.account]]\nuser = \"demo\"\nidentity = \"keys/demo\"\n",
        "[[host.account]]\nuser = \"demo\"\nport = 22\n",
    ] {
        assert!(Catalog::from_sources(&hosts(bad), &reg).is_err(), "{bad}");
    }
    let local = CatalogSources {
        hosts: "[[host]]\nid = \"demo-local\"\nname = \"Demo\"\ntransport = \"local\"\n[[host.account]]\nuser = \"demo\"\n".into(),
        records: vec![],
    };
    assert!(Catalog::from_sources(&local, &reg).is_err());
}

/// Owner decision 76's reader binding (review P297 §3; PLAN Task 28b Part
/// 2 Batch 1): a custom reader's trust is bound to its execution context.
/// The control login's trust context is as before; an enrolled account's
/// own context is another, so control-context trust is never transferred
/// to it (nor the reverse), an account the host does not enrol has none,
/// and assistant-granted trust and assistant-requested re-checks stay
/// refused.
#[test]
fn custom_trust_is_bound_to_its_execution_context() {
    use ud_core::catalog::{
        Catalog, CatalogSources, ExecutionContext, TrustSource, custom_trust_holds,
    };
    use ud_core::templates::ProbeRegistry;
    let src = CatalogSources {
        hosts: "[[host]]\nid = \"demo-remote\"\nname = \"Demo\"\ntransport = \"ssh\"\nuser = \"update-desk\"\nhost = \"192.0.2.10\"\n\n[[host.account]]\nuser = \"alice\"\nidentity = \"/srv/keys/alice\"\n\n[[host.account]]\nuser = \"bob\"\n".into(),
        records: vec![],
    };
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let control = cat
        .trust_context_in("demo-remote", &ExecutionContext::Control)
        .unwrap();
    assert_eq!(Some(control.clone()), cat.trust_context("demo-remote"));
    let alice = ExecutionContext::Account("alice".into());
    let bob = ExecutionContext::Account("bob".into());
    let a = cat.trust_context_in("demo-remote", &alice).unwrap();
    let b = cat.trust_context_in("demo-remote", &bob).unwrap();
    assert!(a.starts_with("ctx2-sha256:") && a.len() == "ctx2-sha256:".len() + 64);
    assert_ne!(a, control);
    assert_ne!(a, b);
    assert!(
        cat.execution_context_in("demo-remote", &alice)
            .unwrap()
            .contains("account alice")
    );
    // Not enrolled on the host: no context, so no trust can hold.
    assert_eq!(
        cat.trust_context_in("demo-remote", &ExecutionContext::Account("mallory".into())),
        None
    );
    let owner = TrustSource::Owner;
    assert_eq!(custom_trust_holds(Some(&a), Some(&a), owner, owner), Ok(()));
    // Control-context trust does not transfer to an account, nor back.
    assert!(custom_trust_holds(Some(&control), Some(&a), owner, owner).is_err());
    assert!(custom_trust_holds(Some(&a), Some(&control), owner, owner).is_err());
    assert!(custom_trust_holds(Some(&a), Some(&b), owner, owner).is_err());
    assert!(custom_trust_holds(None, Some(&a), owner, owner).is_err());
    assert!(custom_trust_holds(Some(&a), None, owner, owner).is_err());
    // The assistant neither grants trust nor asks for a custom re-check.
    assert!(custom_trust_holds(Some(&a), Some(&a), TrustSource::Assistant, owner).is_err());
    assert!(custom_trust_holds(Some(&a), Some(&a), owner, TrustSource::Assistant).is_err());
}

/// Review P298-C7: an owner inventory record's explicit binding to an
/// enrolled account is part of the card. It round-trips through the
/// catalog's canonical sources, names the record's execution context, and
/// is refused for an account the host card does not enrol, on a host
/// without per-user accounts, and on a record with an update plan.
#[test]
fn inventory_account_binding_round_trips_and_is_validated() {
    use ud_core::catalog::{Catalog, CatalogSources, ExecutionContext};
    use ud_core::templates::ProbeRegistry;
    let reg = ProbeRegistry::builtin();
    let hosts = "[[host]]\nid = \"demo-remote\"\nname = \"Demo\"\ntransport = \"ssh\"\nuser = \"update-desk\"\nhost = \"192.0.2.10\"\n\n[[host.account]]\nuser = \"alice\"\n\n[[host]]\nid = \"demo-local\"\nname = \"Local\"\ntransport = \"local\"\n";
    let record = |host: &str, account: &str, extra: &str| {
        format!(
            "id = \"demo-tool\"\nname = \"Demo tool\"\nkind = \"app\"\nhost = \"{host}\"\naccount = \"{account}\"\n\n[installed]\ntemplate = \"npm_global_version\"\npackage = \"@example/demo\"\n{extra}"
        )
    };
    let src = CatalogSources {
        hosts: hosts.into(),
        records: vec![record("demo-remote", "alice", "")],
    };
    let cat = Catalog::from_sources(&src, &reg).unwrap();
    let r = cat.record("demo-tool").unwrap();
    assert_eq!(r.account.as_deref(), Some("alice"));
    assert_eq!(
        Catalog::record_context(r),
        ExecutionContext::Account("alice".into())
    );
    let back = Catalog::from_sources(&cat.to_sources(), &reg).unwrap();
    assert_eq!(back, cat, "round trip");
    assert!(back.to_sources().records[0].contains("account = \"alice\""));
    // Without the field: the control context, as before.
    let plain = CatalogSources {
        hosts: hosts.into(),
        records: vec![record("demo-remote", "alice", "").replace("account = \"alice\"\n", "")],
    };
    let cat = Catalog::from_sources(&plain, &reg).unwrap();
    let r = cat.record("demo-tool").unwrap();
    assert_eq!(r.account, None);
    assert_eq!(Catalog::record_context(r), ExecutionContext::Control);
    // Review P302 §3 (shape (c)): the host card's transport login itself,
    // with no duplicate per-user enrolment, in a context of its own apart
    // from the control context.
    let transport = CatalogSources {
        hosts: hosts.into(),
        records: vec![record("demo-remote", "update-desk", "")],
    };
    let cat = Catalog::from_sources(&transport, &reg).unwrap();
    let r = cat.record("demo-tool").unwrap();
    let ctx = Catalog::record_context(r);
    assert_eq!(ctx, ExecutionContext::Account("update-desk".into()));
    assert_ne!(
        cat.trust_context_in("demo-remote", &ctx),
        cat.trust_context_in("demo-remote", &ExecutionContext::Control)
    );
    // Refused: an account not enrolled, a host without per-user accounts,
    // and a record that updates.
    for bad in [
        record("demo-remote", "mallory", ""),
        record("demo-local", "alice", ""),
        record(
            "demo-remote",
            "alice",
            "\n[update_plan]\nrestart = []\nsteps = [{ template = \"npm_global_install\", package = \"demo-tool\" }]\n",
        ),
    ] {
        let src = CatalogSources {
            hosts: hosts.into(),
            records: vec![bad.clone()],
        };
        assert!(Catalog::from_sources(&src, &reg).is_err(), "{bad}");
    }
}
