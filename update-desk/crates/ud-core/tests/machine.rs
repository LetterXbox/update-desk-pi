//! PLAN Task 24b: version-2 card machine sections (DESIGN 14.2), card
//! versions side by side, item identity and recorded resources (14.5).

use std::path::Path;

use ud_core::catalog::{Catalog, CatalogError, CatalogSources};
use ud_core::machine::{
    self, FileParser, Health, InstalledReader, ItemIdentity, MachineSections, Resource, Update,
    UpdateKind, UpstreamSource,
};
use ud_core::templates::{ProbeRegistry, Template};
use ud_core::version::Scheme;

const HOSTS: &str = r#"
[[host]]
id = "demo-local"
name = "Demo local"
transport = "local"

[[host]]
id = "demo-remote"
name = "Demo remote"
transport = "ssh"
user = "update-desk"
host = "192.0.2.10"
"#;

const INSTALLED: &str = "template = \"npm_global_version\"\npackage = \"@example/cli\"\n";
const UPSTREAM: &str = "adapter = \"npm_registry\"\npackage = \"@example/cli\"\nscheme = \"semver\"\nchannel = \"latest\"\npin = \">=3, <4\"\n";
const UPDATE: &str = "kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n";

/// A version-2 card with the default sections, each replaced by `over`
/// (`None` drops it).
fn v2(over: &[(&str, Option<&str>)]) -> String {
    let mut s = String::from(
        "card_version = 2\nid = \"demo-x\"\nname = \"Demo X\"\nkind = \"app\"\nhost = \"demo-local\"\n",
    );
    for (sec, default) in [
        ("installed", INSTALLED),
        ("upstream", UPSTREAM),
        ("update", UPDATE),
        ("health", ""),
        ("backup", ""),
    ] {
        let body = match over.iter().find(|(k, _)| *k == sec) {
            Some((_, Some(b))) => *b,
            Some((_, None)) => continue,
            None => default,
        };
        s.push_str(&format!("\n[{sec}]\n{body}\n"));
    }
    s
}

fn load(record: &str) -> Result<Catalog, CatalogError> {
    Catalog::from_sources(
        &CatalogSources {
            hosts: HOSTS.into(),
            records: vec![record.into()],
        },
        &ProbeRegistry::builtin(),
    )
}

fn machine(record: &str) -> MachineSections {
    let c = load(record).unwrap_or_else(|e| panic!("{e}\n{record}"));
    c.record("demo-x").unwrap().machine.clone().unwrap()
}

fn with(sec: &str, body: &str) -> MachineSections {
    machine(&v2(&[(sec, Some(body))]))
}

#[track_caller]
fn refused(record: &str, needle: &str) {
    match load(record) {
        Ok(_) => panic!("accepted:\n{record}"),
        Err(e) => {
            let e = e.to_string();
            assert!(e.contains(needle), "{needle:?} not in {e:?}\n{record}");
        }
    }
}

#[track_caller]
fn refused_in(sec: &str, body: &str, needle: &str) {
    refused(&v2(&[(sec, Some(body))]), needle);
}

fn examples() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"))
        .unwrap()
}

// --- versions ---------------------------------------------------------------

#[test]
fn version_2_card_parses_and_round_trips() {
    let src = v2(&[
        (
            "health",
            Some(
                "unit = { name = \"example.service\" }\n\
                 http = { port = 8080, path = \"/healthz?full=1\", expect = { statuses = [200, 204], body_contains = \"ok\" } }\n",
            ),
        ),
        (
            "backup",
            Some("paths = [\"/etc/example\"]\nstop_unit = true\n"),
        ),
    ]);
    let c = load(&src).unwrap();
    let r = c.record("demo-x").unwrap();
    assert_eq!(r.card_version(), 2);
    assert!(r.installed.is_none() && r.upstream.is_none() && r.update_plan.is_none());
    let m = r.machine.as_ref().unwrap();
    assert!(matches!(
        &m.installed,
        InstalledReader::Template(Template::NpmGlobalVersion { package }) if package == "@example/cli"
    ));
    assert_eq!(m.upstream.scheme, Scheme::Semver);
    assert_eq!(m.upstream.pin.as_ref().unwrap().as_str(), ">=3, <4");
    assert_eq!(m.health.unit.as_deref(), Some("example.service"));
    assert_eq!(
        m.health.http.as_ref().unwrap().expect.statuses,
        vec![200, 204]
    );
    assert!(m.backup.stop_unit);
    assert_eq!(
        r.present_sections(),
        vec!["installed", "upstream", "update", "health", "backup"]
    );
    // The canonical text parses back to the same card, still version 2.
    let text = r.to_toml();
    assert!(text.contains("card_version = 2"), "{text}");
    let again = load(&text).unwrap();
    assert_eq!(again.record("demo-x").unwrap(), r);
    assert_eq!(again.record("demo-x").unwrap().to_toml(), text);
}

#[test]
fn version_1_cards_unchanged() {
    let c = examples();
    for r in c.records() {
        assert_eq!(r.card_version(), 1, "{}", r.id);
        assert!(r.machine.is_none());
        let text = r.to_toml();
        assert!(!text.contains("card_version"), "{text}");
        for sec in ["[update]", "[health]", "[backup]"] {
            assert!(!text.contains(sec), "{text}");
        }
    }
    let again = Catalog::from_sources(&c.to_sources(), &ProbeRegistry::builtin()).unwrap();
    assert_eq!(again, c);
    assert_eq!(again.to_sources(), c.to_sources());
}

#[test]
fn explicit_version_1_is_the_default() {
    let base = "id = \"demo-x\"\nname = \"Demo X\"\nkind = \"app\"\nhost = \"demo-local\"\n\
                [installed]\ntemplate = \"registry_version\"\nprogram = \"node\"\n";
    let plain = load(base).unwrap();
    let explicit = load(&format!("card_version = 1\n{base}")).unwrap();
    assert_eq!(plain, explicit);
    assert_eq!(explicit.record("demo-x").unwrap().card_version(), 1);
}

#[test]
fn unknown_card_version_refused() {
    let src = v2(&[]).replace("card_version = 2", "card_version = 3");
    refused(&src, "card_version 3 is not supported");
}

#[test]
fn mixing_versions_refused() {
    // Version-2 sections in a version-1 card.
    let v1 = "id = \"demo-x\"\nname = \"Demo X\"\nkind = \"app\"\nhost = \"demo-local\"\n";
    for sec in ["update", "health", "backup"] {
        refused(
            &format!("{v1}\n[{sec}]\n"),
            "belong to version-2 cards: set card_version = 2",
        );
    }
    // Version-1 update sections in a version-2 card.
    let plan = "\n[update_plan]\nsteps = [ { template = \"npm_global_install\", package = \"@example/cli\" } ]\n";
    refused(
        &format!("{}{plan}", v2(&[])),
        "[update_plan] and [remedy] belong to version-1 cards",
    );
    // Version-1 upstream fields are not version-2 fields.
    refused_in(
        "upstream",
        "adapter = \"npm_registry\"\npackage = \"x\"\nscheme = \"semver\"\nchannel = \"latest\"\nconstraint = \">=3\"\n",
        "constraint",
    );
    refused_in(
        "upstream",
        "adapter = \"npm_registry\"\npackage = \"x\"\nscheme = \"semver\"\nchannel = \"latest\"\ninstalled_part = \"debian_upstream\"\n",
        "installed_part",
    );
    // The version-1 `http_json` adapter is `http_json_version` here.
    refused_in(
        "upstream",
        "adapter = \"http_json\"\nurl = \"https://example.invalid/v\"\npointer = \"/v\"\nscheme = \"semver\"\nchannel = \"stable\"\n",
        "unknown adapter \"http_json\"",
    );
}

#[test]
fn every_section_is_required() {
    for sec in machine::V2_SECTIONS {
        refused(
            &v2(&[(sec, None)]),
            &format!("a version-2 card needs [{sec}]"),
        );
    }
}

#[test]
fn os_packages_record_stays_version_1() {
    let src = v2(&[]).replace("kind = \"app\"", "kind = \"os_packages\"");
    refused(&src, "os_packages record is a version-1 card");
}

#[test]
fn provenance_names_version_2_sections() {
    let at = "{ source = \"assistant\", at = \"2026-11-01T10:00:00Z\" }";
    let src = format!(
        "{}\n[provenance]\nupdate = {at}\nhealth = {at}\nbackup = {at}\n",
        v2(&[])
    );
    let c = load(&src).unwrap();
    assert_eq!(c.record("demo-x").unwrap().provenance.len(), 3);
    // A version-1 card has no such section to describe.
    let v1 = format!(
        "id = \"demo-x\"\nname = \"Demo X\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         [provenance]\nupdate = {at}\n"
    );
    refused(&v1, "which the record does not have");
}

#[test]
fn unknown_fields_refused_in_every_section() {
    refused_in("installed", &format!("{INSTALLED}extra = 1\n"), "extra");
    refused_in("upstream", &format!("{UPSTREAM}extra = 1\n"), "extra");
    refused_in("update", &format!("{UPDATE}extra = 1\n"), "extra");
    refused_in("health", "extra = 1\n", "extra");
    refused_in(
        "health",
        "unit = { name = \"a.service\", extra = 1 }\n",
        "extra",
    );
    refused_in("backup", "extra = 1\n", "extra");
}

// --- [installed] ------------------------------------------------------------

#[test]
fn registry_version_takes_program_only() {
    let m = with(
        "installed",
        "template = \"registry_version\"\nprogram = \"node\"\n",
    );
    assert!(matches!(
        m.installed,
        InstalledReader::Template(Template::RegistryVersion { ref program, path: None }) if program == "node"
    ));
    refused_in(
        "installed",
        "template = \"registry_version\"\nprogram = \"node\"\npath = \"/usr/bin/node\"\n",
        "path",
    );
    refused_in(
        "installed",
        "template = \"registry_version\"\nprogram = \"not-a-registered-program\"\n",
        "not in the probe registry",
    );
}

#[test]
fn file_version_reader_validated() {
    let m = with(
        "installed",
        "template = \"file_version\"\nroot = \"/opt/example\"\npath = \"app/package.json\"\nparser = { kind = \"json_pointer\", pointer = \"/version\" }\n",
    );
    let InstalledReader::FileVersion { root, path, parser } = &m.installed else {
        panic!("{:?}", m.installed);
    };
    assert_eq!(
        (root.as_str(), path.as_str()),
        ("/opt/example", "app/package.json")
    );
    assert_eq!(
        parser,
        &FileParser::JsonPointer {
            pointer: "/version".into()
        }
    );
    for p in [
        "{ kind = \"first_line\" }",
        "{ kind = \"version_regex\", pattern = 'v(\\S+)' }",
    ] {
        with(
            "installed",
            &format!(
                "template = \"file_version\"\nroot = \"/opt/x\"\npath = \"VERSION\"\nparser = {p}\n"
            ),
        );
    }
    let fv = |root: &str, path: &str, parser: &str| {
        format!(
            "template = \"file_version\"\nroot = \"{root}\"\npath = \"{path}\"\nparser = {parser}\n"
        )
    };
    let fl = "{ kind = \"first_line\" }";
    refused_in("installed", &fv("opt/x", "VERSION", fl), "installed.root");
    refused_in(
        "installed",
        &fv("/opt/../x", "VERSION", fl),
        "installed.root",
    );
    refused_in("installed", &fv("/opt/x/", "VERSION", fl), "installed.root");
    refused_in(
        "installed",
        &fv("/opt/x", "/etc/VERSION", fl),
        "installed.path",
    );
    refused_in(
        "installed",
        &fv("/opt/x", "../VERSION", fl),
        "installed.path",
    );
    refused_in(
        "installed",
        &fv(
            "/opt/x",
            "VERSION",
            "{ kind = \"first_line\", pattern = \"x\" }",
        ),
        "pattern",
    );
    refused_in(
        "installed",
        &fv("/opt/x", "VERSION", "{ kind = \"shell\" }"),
        "unknown kind \"shell\"",
    );
    refused_in(
        "installed",
        &fv(
            "/opt/x",
            "VERSION",
            "{ kind = \"version_regex\", pattern = '(\\d+)\\.(\\d+)' }",
        ),
        "exactly one capture group",
    );
    let long = format!("({})", "a".repeat(200));
    refused_in(
        "installed",
        &fv(
            "/opt/x",
            "VERSION",
            &format!("{{ kind = \"version_regex\", pattern = \"{long}\" }}"),
        ),
        "longer than 200 bytes",
    );
    refused_in(
        "installed",
        &fv(
            "/opt/x",
            "VERSION",
            "{ kind = \"json_pointer\", pointer = \"version\" }",
        ),
        "pointer",
    );
}

#[test]
fn installed_must_be_a_version_reader() {
    refused_in(
        "installed",
        "template = \"npm_global_install\"\npackage = \"@example/cli\"\n",
        "does not read a version",
    );
    refused_in(
        "installed",
        "template = \"apt_updates\"\n",
        "apt_updates is an os_packages row's evidence",
    );
    refused_in(
        "installed",
        "template = \"no_such_reader\"\n",
        "unknown template",
    );
    refused_in(
        "installed",
        "argv = [\"sh\", \"-c\", \"true\"]\n",
        "missing `template` key",
    );
}

// --- [upstream] -------------------------------------------------------------

fn up(adapter: &str, scheme: &str) -> String {
    format!("{adapter}scheme = \"{scheme}\"\nchannel = \"stable\"\n")
}

#[test]
fn every_upstream_adapter_parses() {
    let cases: [(&str, &str, &str); 6] = [
        (
            "adapter = \"npm_registry\"\npackage = \"@example/cli\"\n",
            "semver",
            "npm_registry",
        ),
        (
            "adapter = \"pypi\"\npackage = \"Example_Tool\"\n",
            "pep440",
            "pypi",
        ),
        (
            "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\ntag_pattern = '^v(\\S+)$'\n",
            "semver",
            "github_releases",
        ),
        (
            "adapter = \"apt_candidate\"\npackage = \"example-daemon\"\n",
            "debian",
            "apt_candidate",
        ),
        (
            "adapter = \"container_registry\"\nimage = \"registry.example.lan:5000/example/app\"\ntag = \"stable\"\n",
            "docker_digest",
            "container_registry",
        ),
        (
            "adapter = \"http_json_version\"\nurl = \"https://example.invalid/version.json\"\npointer = \"/version\"\n",
            "semver",
            "http_json_version",
        ),
    ];
    for (body, scheme, name) in cases {
        let m = with("upstream", &up(body, scheme));
        assert_eq!(m.upstream.source.name(), name);
        // Each round-trips through its table.
        let again = with(
            "upstream",
            &toml::to_string(&m.upstream.to_table()).unwrap(),
        );
        assert_eq!(again.upstream, m.upstream);
    }
    let m = with(
        "upstream",
        &up(
            "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\n",
            "semver",
        ),
    );
    assert!(matches!(
        m.upstream.source,
        UpstreamSource::GithubReleases {
            tag_pattern: None,
            ..
        }
    ));
}

#[test]
fn upstream_refusals() {
    let r =
        |body: &str, scheme: &str, needle: &str| refused_in("upstream", &up(body, scheme), needle);
    r(
        "adapter = \"npm_registry\"\npackage = \"-oops\"\n",
        "semver",
        "upstream.package",
    );
    r(
        "adapter = \"npm_registry\"\npackage = \"Bad Name\"\n",
        "semver",
        "upstream.package",
    );
    r(
        "adapter = \"pypi\"\npackage = \"bad name\"\n",
        "pep440",
        "upstream.package",
    );
    r(
        "adapter = \"github_releases\"\nowner = \"example/x\"\nrepo = \"tool\"\n",
        "semver",
        "must name a GitHub repository",
    );
    r(
        "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\ntag_pattern = \"^v.*$\"\n",
        "semver",
        "exactly one capture group",
    );
    r(
        "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\n",
        "semver\"\nextra = \"1",
        "extra",
    );
    r(
        "adapter = \"apt_candidate\"\npackage = \"example:amd64\"\n",
        "debian",
        "not a Debian package name",
    );
    r(
        "adapter = \"apt_candidate\"\npackage = \"-o\"\n",
        "debian",
        "not a Debian package name",
    );
    r(
        "adapter = \"container_registry\"\nimage = \"example/app:1.0\"\ntag = \"stable\"\n",
        "docker_digest",
        "without a tag",
    );
    r(
        "adapter = \"container_registry\"\nimage = \"example/app\"\ntag = \"-bad\"\n",
        "docker_digest",
        "upstream.tag",
    );
    r(
        "adapter = \"container_registry\"\nimage = \"example/app@sha256:00\"\ntag = \"x\"\n",
        "docker_digest",
        "upstream.image",
    );
    r(
        "adapter = \"http_json_version\"\nurl = \"http://example.invalid/v\"\npointer = \"/v\"\n",
        "semver",
        "upstream.url must be an https URL",
    );
    r(
        "adapter = \"http_json_version\"\nurl = \"https://user:pw@example.invalid/v\"\npointer = \"/v\"\n",
        "semver",
        "no credentials",
    );
    r("adapter = \"ftp\"\n", "semver", "unknown adapter \"ftp\"");
    r("package = \"x\"\n", "semver", "needs a `adapter` string");
    // The pin is parsed under the scheme.
    refused_in(
        "upstream",
        "adapter = \"npm_registry\"\npackage = \"x\"\nscheme = \"semver\"\nchannel = \"latest\"\npin = \"newest\"\n",
        "upstream.pin",
    );
    refused_in(
        "upstream",
        "adapter = \"npm_registry\"\npackage = \"x\"\nscheme = \"semver\"\nchannel = \"-x\"\n",
        "upstream.channel",
    );
    refused_in(
        "upstream",
        "adapter = \"npm_registry\"\npackage = \"x\"\nchannel = \"latest\"\n",
        "scheme",
    );
}

#[test]
fn upstream_expect_stays_descriptive() {
    let m = with(
        "upstream",
        &format!("{UPSTREAM}[upstream.expect]\nexample_version = \"3.5.0\"\n"),
    );
    assert_eq!(
        m.upstream.expect.unwrap().example_version.as_deref(),
        Some("3.5.0")
    );
    refused_in(
        "upstream",
        &format!("{UPSTREAM}[upstream.expect]\ntrusted_by = \"owner\"\n"),
        "trusted_by",
    );
}

// --- [update] ---------------------------------------------------------------

#[test]
fn every_update_kind_parses() {
    let cases: [(&str, UpdateKind); 7] = [
        (
            "kind = \"apt\"\npackages = [\"example-daemon\", \"libexample1\"]\n",
            UpdateKind::Apt,
        ),
        (
            "kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/home/alice/.local\"\n",
            UpdateKind::Npm,
        ),
        (
            "kind = \"pip\"\npackage = \"example-tool\"\nvenv = \"/opt/example/venv\"\n",
            UpdateKind::Pip,
        ),
        (
            "kind = \"brew\"\nformula = \"example@2\"\n",
            UpdateKind::Brew,
        ),
        (
            "kind = \"container\"\ncompose_file = \"/srv/example/compose.yaml\"\nservices = [\"web\", \"worker\"]\n",
            UpdateKind::Container,
        ),
        (
            "kind = \"self_update\"\ninstall_root = \"/opt/example\"\n",
            UpdateKind::SelfUpdate,
        ),
        (
            "kind = \"script\"\ninstall_root = \"/opt/example-script\"\n",
            UpdateKind::Script,
        ),
    ];
    for (body, kind) in cases {
        let m = with("update", body);
        assert_eq!(m.update.kind(), kind);
        let again = with("update", &toml::to_string(&m.update.to_table()).unwrap());
        assert_eq!(again.update, m.update);
    }
}

#[test]
fn update_refusals() {
    let r = |body: &str, needle: &str| refused_in("update", body, needle);
    r(
        "kind = \"apt\"\npackages = []\n",
        "update.packages must list 1-64 packages",
    );
    r(
        "kind = \"apt\"\npackages = [\"a1\", \"a1\"]\n",
        "names \"a1\" twice",
    );
    r(
        "kind = \"apt\"\npackages = [\"example:amd64\"]\n",
        "not a Debian package name",
    );
    r(
        "kind = \"apt\"\npackages = [\"-oAPT::Update::Pre-Invoke::=x\"]\n",
        "not a Debian package name",
    );
    r(
        "kind = \"apt\"\npackages = [\"Example\"]\n",
        "not a Debian package name",
    );
    let many: Vec<String> = (0..65).map(|i| format!("\"pkg{i}\"")).collect();
    r(
        &format!("kind = \"apt\"\npackages = [{}]\n", many.join(",")),
        "1-64 packages",
    );
    r(
        "kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"usr/local\"\n",
        "update.prefix",
    );
    r(
        "kind = \"npm\"\npackage = \"--global\"\nprefix = \"/usr/local\"\n",
        "update.package",
    );
    r("kind = \"npm\"\npackage = \"@example/cli\"\n", "prefix");
    r(
        "kind = \"pip\"\npackage = \"x\"\nvenv = \"/opt/x/../y\"\n",
        "update.venv",
    );
    r(
        "kind = \"pip\"\npackage = \"-r\"\nvenv = \"/opt/x\"\n",
        "update.package",
    );
    r("kind = \"brew\"\nformula = \"../evil\"\n", "update.formula");
    r(
        "kind = \"container\"\ncompose_file = \"/srv/x/compose.yaml\"\nservices = []\n",
        "update.services must name 1-32 compose services",
    );
    r(
        "kind = \"container\"\ncompose_file = \"/srv/x/compose.yaml\"\nservices = [\"-d\"]\n",
        "not a compose service name",
    );
    r(
        "kind = \"container\"\ncompose_file = \"/srv/x/compose.yaml\"\nservices = [\"web\", \"web\"]\n",
        "names \"web\" twice",
    );
    r(
        "kind = \"container\"\ncompose_file = \"compose.yaml\"\nservices = [\"web\"]\n",
        "update.compose_file",
    );
    r(
        "kind = \"self_update\"\ninstall_root = \"/opt/x/\"\n",
        "update.install_root",
    );
    r(
        "kind = \"script\"\ninstall_root = \"/\"\n",
        "update.install_root",
    );
    r(
        "kind = \"script\"\ninstall_root = \"/opt/x\"\nargv = [\"sh\"]\n",
        "argv",
    );
    r("kind = \"exec\"\n", "unknown kind \"exec\"");
    r("packages = [\"x1\"]\n", "needs a `kind` string");
}

// --- [health] ---------------------------------------------------------------

#[test]
fn empty_health_is_version_only() {
    let m = machine(&v2(&[]));
    assert_eq!(m.health, Health::default());
    let m = with("health", "unit = { name = \"example@blue.service\" }\n");
    assert_eq!(m.health.unit.as_deref(), Some("example@blue.service"));
}

#[test]
fn health_refusals() {
    let r = |body: &str, needle: &str| refused_in("health", body, needle);
    let unit = "unit = { name = \"example.service\" }\n";
    r(
        "unit = { name = \"example.socket\" }\n",
        "not a service unit",
    );
    r("unit = { name = \"example\" }\n", "not a service unit");
    r(
        "unit = { name = \"example@.service\" }\n",
        "not a service unit",
    );
    r(
        "unit = { name = \"-example.service\" }\n",
        "not a service unit",
    );
    r(
        "unit = { name = \"ex ample.service\" }\n",
        "not a service unit",
    );
    r("unit = { name = \"../x.service\" }\n", "not a service unit");
    for special in [
        "systemd-reboot.service",
        "systemd-poweroff.service",
        "systemd-kexec.service",
    ] {
        r(
            &format!("unit = {{ name = \"{special}\" }}\n"),
            "one of systemd's shutdown units",
        );
    }
    let http = |port: &str, path: &str, statuses: &str| {
        format!(
            "{unit}http = {{ port = {port}, path = \"{path}\", expect = {{ statuses = {statuses} }} }}\n"
        )
    };
    // `http` needs `unit`.
    r(
        "http = { port = 8080, path = \"/\", expect = { statuses = [200] } }\n",
        "health.http needs health.unit",
    );
    r(&http("0", "/", "[200]"), "health.http.port must be 1-65535");
    r(
        &http("70000", "/", "[200]"),
        "health.http.port must be 1-65535",
    );
    r(&http("8080", "healthz", "[200]"), "health.http.path");
    r(
        &http("8080", "//evil.example/", "[200]"),
        "health.http.path",
    );
    r(&http("8080", "/a b", "[200]"), "health.http.path");
    r(&http("8080", "/a#b", "[200]"), "health.http.path");
    r(&http("8080", "/", "[]"), "1-16 statuses");
    r(&http("8080", "/", "[301]"), "301 is not a 2xx status");
    r(&http("8080", "/", "[404]"), "404 is not a 2xx status");
    r(&http("8080", "/", "[200, 200]"), "names 200 twice");
    r(
        &format!(
            "{unit}http = {{ port = 8080, path = \"/\", expect = {{ statuses = [200], body_contains = \"a\\nb\" }} }}\n"
        ),
        "body_contains",
    );
    r(
        &format!(
            "{unit}http = {{ port = 8080, path = \"/\", expect = {{ statuses = [200], follow = true }} }}\n"
        ),
        "follow",
    );
    r(
        &format!("{unit}http = {{ port = 8080, path = \"/\" }}\n"),
        "expect",
    );
}

// --- [backup] ---------------------------------------------------------------

#[test]
fn backup_paths_validated() {
    let m = with(
        "backup",
        "paths = [\"/etc/example\", \"/var/lib/example\", \"/usr/lib/example\", \"/home/alice/app\"]\n",
    );
    assert_eq!(m.backup.paths.len(), 4);
    assert!(!m.backup.stop_unit);
    for p in [
        "/",
        "/usr",
        "/home",
        "/home/alice",
        "/Users/alice",
        "/root",
        "/root/app",
        "/etc/sudoers",
        "/etc/sudoers.d",
        "/etc/sudoers.d/example",
        "/etc/shadow",
        "/etc/shadow-",
        "/etc/gshadow",
        "/etc/ssh",
        "/etc/ssh/sshd_config.d",
        "/srv/app/.ssh",
        "/home/alice/.ssh/authorized_keys",
        "/usr/local/libexec/update-desk",
        "/var/lib/update-desk",
        "/var/lib/update-desk/requests",
        // Above a protected path: a whole-entry restore would revert it.
        "/etc",
        "/var",
        "/var/lib",
        "/usr/local",
        "/usr/local/libexec",
        // Not normalised.
        "etc/example",
        "/etc/../etc/shadow",
        "/etc/example/",
    ] {
        refused_in("backup", &format!("paths = [\"{p}\"]\n"), "backup.paths");
    }
    refused_in(
        "backup",
        "paths = [\"/etc/example\", \"/etc/example\"]\n",
        "twice",
    );
    refused_in(
        "backup",
        "paths = [\"/etc/example\", \"/etc/example/conf.d\"]\n",
        "lies inside \"/etc/example\"",
    );
    let many: Vec<String> = (0..33).map(|i| format!("\"/srv/x{i}\"")).collect();
    refused_in(
        "backup",
        &format!("paths = [{}]\n", many.join(",")),
        "more than 32 paths",
    );
}

#[test]
fn backup_refusal_reasons() {
    let why = |p: &str| machine::backup_path_refusal(p).unwrap_or_default();
    assert!(why("/home/alice").contains("home directory root"));
    assert!(why("/etc").contains("contains the protected path"));
    assert!(why("/etc/shadow").contains("is protected"));
    assert!(why("/srv/.ssh").contains(".ssh"));
    assert!(why("/usr").contains("/usr as a whole"));
    assert_eq!(machine::backup_path_refusal("/srv/example"), None);
    assert_eq!(machine::backup_path_refusal("/etc/sshd-example"), None);
    assert_eq!(machine::backup_path_refusal("/etc/shadowsocks"), None);
    // PLAN Task 27 Part D2a: the wrapper's rule, so its additions too.
    assert!(why("/etc/update-desk/request-key").contains("is protected (/etc/update-desk)"));
    for p in ["/proc", "/sys/kernel", "/dev/shm", "/run/demo"] {
        assert!(why(p).contains("is protected"), "{p}");
    }
    assert_eq!(
        machine::PROTECTED_BACKUP_TREES,
        ud_root_proto::paths::REFUSED_TREES
    );
    // PLAN Task 27 review P174-C4: the probe's prefix, in any component.
    assert!(why("/opt/.ud-probe-run-1-a/child").contains(".ud-probe-"));
}

#[test]
fn stop_unit_needs_health_unit() {
    refused_in(
        "backup",
        "stop_unit = true\n",
        "backup.stop_unit needs health.unit",
    );
    machine(&v2(&[
        ("health", Some("unit = { name = \"example.service\" }\n")),
        ("backup", Some("stop_unit = true\n")),
    ]));
}

// --- enrolled roots ----------------------------------------------------------

#[test]
fn file_version_root_and_backup_paths_must_be_enrolled() {
    let m = machine(&v2(&[
        (
            "installed",
            Some(
                "template = \"file_version\"\nroot = \"/opt/example\"\npath = \"VERSION\"\nparser = { kind = \"first_line\" }\n",
            ),
        ),
        (
            "backup",
            Some("paths = [\"/etc/example\", \"/opt/example/data\"]\n"),
        ),
    ]));
    let roots = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    m.check_enrolled_roots(&roots(&["/opt/example", "/etc/example"]))
        .unwrap();
    m.check_enrolled_roots(&roots(&["/opt/example", "/etc"]))
        .unwrap();
    // The reader's root must be an enrolled root itself, not beneath one.
    let e = m
        .check_enrolled_roots(&roots(&["/opt", "/etc"]))
        .unwrap_err();
    assert!(
        e.0.contains("not one of the host's enrolled exploration roots"),
        "{e}"
    );
    let e = m
        .check_enrolled_roots(&roots(&["/opt/example"]))
        .unwrap_err();
    assert!(
        e.0.contains("\"/etc/example\" is not under an enrolled"),
        "{e}"
    );
    // A sibling with the same prefix is not beneath the root.
    let e = m
        .check_enrolled_roots(&roots(&["/opt/example", "/etc/ex"]))
        .unwrap_err();
    assert!(e.0.contains("not under an enrolled"), "{e}");
}

// --- item identity -------------------------------------------------------------

fn identity(body: &str, host: &str) -> ItemIdentity {
    with("update", body).identity(host)
}

#[test]
fn item_identity_is_host_and_update() {
    let a = identity(
        "kind = \"apt\"\npackages = [\"example-daemon\", \"libexample1\"]\n",
        "demo-remote",
    );
    let b = identity(
        "kind = \"apt\"\npackages = [\"libexample1\", \"example-daemon\"]\n",
        "demo-remote",
    );
    assert_eq!(a, b, "a package set has no order");
    assert_eq!(a.key(), b.key());
    assert!(machine::item_key_ok(&a.key()), "{}", a.key());
    assert_eq!(
        a.canonical(),
        r#"["item1","demo-remote","apt",["packages",["example-daemon","libexample1"]]]"#
    );
    // Another host is another item.
    let other = identity(
        "kind = \"apt\"\npackages = [\"example-daemon\", \"libexample1\"]\n",
        "demo-local",
    );
    assert_ne!(a.key(), other.key());
    // Fewer packages is another item.
    let fewer = identity(
        "kind = \"apt\"\npackages = [\"example-daemon\"]\n",
        "demo-remote",
    );
    assert_ne!(a.key(), fewer.key());

    // The other sections are not part of it.
    let base = machine(&v2(&[]));
    let other_sections = machine(&v2(&[
        (
            "installed",
            Some("template = \"registry_version\"\nprogram = \"node\"\n"),
        ),
        ("health", Some("unit = { name = \"example.service\" }\n")),
    ]));
    assert_eq!(
        base.identity("demo-local"),
        other_sections.identity("demo-local")
    );

    // npm: package and prefix.
    let npm = |p: &str, prefix: &str| {
        identity(
            &format!("kind = \"npm\"\npackage = \"{p}\"\nprefix = \"{prefix}\"\n"),
            "demo-local",
        )
        .key()
    };
    assert_eq!(
        npm("@example/cli", "/usr/local"),
        npm("@example/cli", "/usr/local")
    );
    assert_ne!(
        npm("@example/cli", "/usr/local"),
        npm("@example/cli", "/home/alice/.local")
    );
    assert_ne!(
        npm("@example/cli", "/usr/local"),
        npm("@example/other", "/usr/local")
    );

    // pip: a PyPI name as PEP 503 normalises it.
    let pip = |p: &str, venv: &str| {
        identity(
            &format!("kind = \"pip\"\npackage = \"{p}\"\nvenv = \"{venv}\"\n"),
            "demo-local",
        )
    };
    assert_eq!(pip("Example_Tool", "/opt/v"), pip("example-tool", "/opt/v"));
    assert_eq!(
        pip("example..tool", "/opt/v"),
        pip("Example-Tool", "/opt/v")
    );
    assert_ne!(pip("example-tool", "/opt/v"), pip("example-tool", "/opt/w"));

    // container: compose file and a service set.
    let c = |services: &str| {
        identity(
            &format!("kind = \"container\"\ncompose_file = \"/srv/x/compose.yaml\"\nservices = {services}\n"),
            "demo-remote",
        )
        .key()
    };
    assert_eq!(c("[\"web\", \"worker\"]"), c("[\"worker\", \"web\"]"));
    assert_ne!(c("[\"web\"]"), c("[\"web\", \"worker\"]"));

    // Kinds with the same field are not the same item.
    let su = identity(
        "kind = \"self_update\"\ninstall_root = \"/opt/x\"\n",
        "demo-local",
    );
    let sc = identity(
        "kind = \"script\"\ninstall_root = \"/opt/x\"\n",
        "demo-local",
    );
    assert_ne!(su.key(), sc.key());
    let brew = identity("kind = \"brew\"\nformula = \"example\"\n", "demo-local");
    assert_eq!(
        brew.canonical(),
        r#"["item1","demo-local","brew",["formula","example"]]"#
    );
}

// --- resources and locks --------------------------------------------------------

fn resources(update: &str, health: &str, backup: &str) -> Vec<String> {
    let m = machine(&v2(&[
        ("update", Some(update)),
        ("health", Some(health)),
        ("backup", Some(backup)),
    ]));
    m.locks("demo-remote", "update-desk")
        .unwrap()
        .resource_keys()
}

#[test]
fn resources_derived_for_each_kind() {
    let unit = "unit = { name = \"example.service\" }\n";
    assert_eq!(
        resources(
            "kind = \"apt\"\npackages = [\"example-daemon\"]\n",
            unit,
            "paths = [\"/etc/example\"]\n"
        ),
        vec![
            "demo-remote/dpkg",
            "demo-remote/backup_path:/etc/example",
            "demo-remote/unit:example.service",
        ]
    );
    assert_eq!(
        resources(
            "kind = \"npm\"\npackage = \"@example/cli\"\nprefix = \"/usr/local\"\n",
            "",
            ""
        ),
        vec!["demo-remote/npm_prefix:/usr/local"]
    );
    assert_eq!(
        resources(
            "kind = \"pip\"\npackage = \"example\"\nvenv = \"/opt/example/venv\"\n",
            "",
            ""
        ),
        vec!["demo-remote/venv:/opt/example/venv"]
    );
    assert_eq!(
        resources("kind = \"brew\"\nformula = \"example\"\n", "", ""),
        vec!["demo-remote/brew", "demo-remote/brew_keg:example"]
    );
    assert_eq!(
        resources(
            "kind = \"container\"\ncompose_file = \"/srv/example/compose.yaml\"\nservices = [\"worker\", \"web\"]\n",
            "",
            "paths = [\"/srv/example/data\", \"/srv/example/conf\"]\n",
        ),
        vec![
            "demo-remote/compose_file:/srv/example/compose.yaml",
            "demo-remote/compose_service:/srv/example/compose.yaml#web",
            "demo-remote/compose_service:/srv/example/compose.yaml#worker",
            "demo-remote/backup_path:/srv/example/conf",
            "demo-remote/backup_path:/srv/example/data",
        ]
    );
    for kind in ["self_update", "script"] {
        assert_eq!(
            resources(
                &format!("kind = \"{kind}\"\ninstall_root = \"/opt/example\"\n"),
                unit,
                ""
            ),
            vec![
                "demo-remote/install_root:/opt/example",
                "demo-remote/unit:example.service",
            ]
        );
    }
}

#[test]
fn locks_hold_host_and_account() {
    let m = machine(&v2(&[]));
    let l = m.locks("demo-remote", "alice").unwrap();
    assert_eq!(l.lock_key(), "demo-remote/machine");
    assert_eq!(l.resources, vec![Resource::NpmPrefix("/usr/local".into())]);
    // PLAN Task 33 Batch 2 (DESIGN 15.2.5): another account on the same
    // host takes the same lock, the machine's; the resources are the
    // card's either way.
    let l2 = m.locks("demo-remote", "update-desk").unwrap();
    assert_eq!(l.lock_key(), l2.lock_key());
    assert_eq!(l.resources, l2.resources);
    assert!(m.locks("demo-remote", "Not A User").is_err());
    assert!(m.locks("Demo Remote", "alice").is_err());
}

#[test]
fn service_kind() {
    let c = with(
        "update",
        "kind = \"container\"\ncompose_file = \"/srv/x/compose.yaml\"\nservices = [\"web\"]\n",
    );
    assert!(c.update.runs_service_by_kind());
    let n = machine(&v2(&[]));
    assert!(!n.update.runs_service_by_kind());
    assert!(matches!(n.update, Update::Npm { .. }));
}

#[test]
fn argument_patterns() {
    assert!(machine::service_unit_ok("example.service"));
    assert!(machine::service_unit_ok("getty@tty1.service"));
    assert!(!machine::service_unit_ok("getty@.service"));
    assert!(!machine::service_unit_ok("a@b@c.service"));
    assert!(!machine::service_unit_ok(".service"));
    assert!(machine::deb_name_ok("libc6"));
    assert!(machine::deb_name_ok("g++"));
    assert!(!machine::deb_name_ok("a"));
    assert!(!machine::deb_name_ok("libc6:amd64"));
    assert!(machine::http_path_ok("/healthz?x=1&y=%20"));
    assert!(!machine::http_path_ok("/a\\b"));
    assert!(machine::compose_service_ok("web_1.blue-2"));
    assert!(!machine::compose_service_ok("_web"));
    assert!(machine::path_within("/opt/x/y", "/opt/x"));
    assert!(machine::path_within("/opt/x", "/opt/x"));
    assert!(!machine::path_within("/opt/xy", "/opt/x"));
}

// --- review P126 ------------------------------------------------------------

/// P126-C5, P130-C1: current canonical regression fixtures for version-1
/// cards. They were checked against the current output, so they guard
/// future stability; byte identity with the code before version 2 is not
/// independently established here. The fixtures are written out
/// from `tests/fixtures/catalog-v1` by the serializer's rules: keys sorted within a
/// table, values before subtables, a blank line before each table header,
/// no header for a table holding only tables. The version-1 branch of
/// `Record::to_toml` is unchanged since before version 2 (3b4b56a); the
/// key order was first predicted wrongly as insertion order and corrected
/// to the sorted order this toml build uses.
#[test]
fn version_1_canonical_text_matches_fixtures() {
    let c = examples();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v1-canonical");
    for id in ["example-cli", "example-tool", "demo-node", "demo-remote-os"] {
        let want = std::fs::read_to_string(dir.join(format!("{id}.toml"))).unwrap();
        let got = c.record(id).unwrap().to_toml();
        assert_eq!(got, want, "{id}");
    }
}

/// P126-C4: oversized text and control characters are refused in version-2
/// patterns and pins; a regex escape written as text is not a control
/// character.
#[test]
fn version_2_patterns_and_pins_refuse_control_characters() {
    let gh = |tp: &str| {
        format!(
            "adapter = \"github_releases\"\nowner = \"example\"\nrepo = \"tool\"\ntag_pattern = {tp}\nscheme = \"semver\"\nchannel = \"stable\"\n"
        )
    };
    // Literal strings: `\t` and `\d` stay text.
    with("upstream", &gh("'^v(\\d+\\.\\d+)\\t?$'"));
    // Basic strings: the escape becomes the character itself.
    refused_in(
        "upstream",
        &gh("\"^v(\\\\S+)\\t$\""),
        "upstream.tag_pattern has a control character",
    );
    let fv = |pattern: &str| {
        format!(
            "template = \"file_version\"\nroot = \"/opt/x\"\npath = \"VERSION\"\nparser = {{ kind = \"version_regex\", pattern = {pattern} }}\n"
        )
    };
    with("installed", &fv("'v(\\S+)\\n?'"));
    refused_in(
        "installed",
        &fv("\"v(\\\\S+)\\n\""),
        "installed.parser.pattern has a control character",
    );
    let pin = |p: &str| {
        format!(
            "adapter = \"npm_registry\"\npackage = \"x\"\nscheme = \"semver\"\nchannel = \"latest\"\npin = {p}\n"
        )
    };
    with("upstream", &pin("\">=3, <4\""));
    refused_in("upstream", &pin("\">=3,\\t<4\""), "upstream.pin");
    refused_in("upstream", &pin("\">=3\\n\""), "upstream.pin");
    refused_in("upstream", &pin("\" >=3\""), "upstream.pin");
    let long = format!("\">={}\"", "1".repeat(130));
    refused_in(
        "upstream",
        &pin(&long),
        "upstream.pin must be 1-128 characters",
    );
}

#[test]
fn backup_paths_refuse_the_hosts_account_homes() {
    let m = with(
        "backup",
        "paths = [\"/srv/alice-home/app\", \"/data/users\"]\n",
    );
    let homes = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    m.check_account_homes(&homes(&["/srv/bob", "/var/lib/update-desk-home"]))
        .unwrap();
    // A path beneath a home is allowed; the home itself, or a path
    // containing it, is not.
    m.check_account_homes(&homes(&["/srv/alice-home"])).unwrap();
    let e = m
        .check_account_homes(&homes(&["/srv/alice-home/app"]))
        .unwrap_err();
    assert!(e.0.contains("is or contains the home directory"), "{e}");
    let e = m
        .check_account_homes(&homes(&["/data/users/carol"]))
        .unwrap_err();
    assert!(e.0.contains("\"/data/users\" is or contains"), "{e}");
}

#[test]
fn a_card_named_like_the_system_row_still_loads() {
    let c = load(&v2(&[]).replace("id = \"demo-x\"", "id = \"system-packages\"")).unwrap();
    assert!(c.record("system-packages").unwrap().machine.is_some());
}

#[test]
fn every_eligible_card_is_tracked_with_the_checks_the_wrapper_can_read() {
    let health = "unit = { name = \"example.service\" }\n\
                  process = { exe = \"/usr/bin/example\" }\n\
                  http = { port = 8080, path = \"/healthz\", expect = { statuses = [200] } }\n";
    let npm = v2(&[("health", Some(health))]);
    let apt = v2(&[
        (
            "installed",
            Some("template = \"dpkg_version\"\npackage = \"example-daemon\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"apt_candidate\"\npackage = \"example-daemon\"\nscheme = \"debian\"\nchannel = \"stable\"\n",
            ),
        ),
        ("update", Some("kind = \"apt\"\npackages = [\"example-daemon\"]\n")),
        ("health", Some(health)),
    ])
    .replace("id = \"demo-x\"", "id = \"demo-y\"");
    let bare = v2(&[]).replace("id = \"demo-x\"", "id = \"demo-z\"");
    let stack = v2(&[
        (
            "installed",
            Some("template = \"docker_image_digest\"\nimage = \"demo/web\"\n"),
        ),
        (
            "upstream",
            Some(
                "adapter = \"container_registry\"\nimage = \"demo/web\"\ntag = \"1\"\nscheme = \"docker_digest\"\nchannel = \"stable\"\n",
            ),
        ),
        (
            "update",
            Some(
                "kind = \"container\"\ncompose_file = \"/srv/stack/compose.yaml\"\nservices = [\"web\"]\n",
            ),
        ),
    ])
    .replace("id = \"demo-x\"", "id = \"demo-w\"");
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: HOSTS.into(),
            records: vec![npm, apt, bare, stack],
        },
        &ProbeRegistry::builtin(),
    )
    .unwrap();
    let tracked = ud_core::system::tracked(&cat, "demo-local", |_| {
        Some(ud_core::system::TrackedClass::Unknown)
    });
    let ids: Vec<&str> = tracked.iter().map(|t| t.record_id.as_str()).collect();
    assert_eq!(ids, ["demo-w", "demo-x", "demo-y"]);
    let stack = &tracked[0];
    assert_eq!(
        stack.compose,
        Some(ud_core::system::TrackedCompose {
            file: "/srv/stack/compose.yaml".into(),
            services: vec!["web".into()],
        })
    );
    assert!(stack.packages.is_empty() && stack.unit.is_none());
    let tracked = &tracked[1..];
    let (npm, apt) = (&tracked[0], &tracked[1]);
    assert!(npm.packages.is_empty());
    assert_eq!(npm.unit, None);
    assert_eq!(npm.process.as_deref(), Some("/usr/bin/example"));
    assert_eq!(npm.http.as_ref().map(|h| h.port), Some(8080));
    assert_eq!(apt.packages, ["example-daemon"]);
    assert_eq!(apt.unit.as_deref(), Some("example.service"));
    assert_ne!(
        ud_core::system::tracked_sha256(tracked),
        ud_core::system::tracked_sha256(&tracked[1..])
    );
    use ud_core::system::TrackedClass;
    for (class, unit, account) in [
        (TrackedClass::System, Some("example.service"), None),
        (
            TrackedClass::User("alice".into()),
            Some("example.service"),
            Some("alice"),
        ),
    ] {
        let classed = ud_core::system::tracked(&cat, "demo-local", |r| {
            Some(if r.id == "demo-x" {
                class.clone()
            } else {
                TrackedClass::Unknown
            })
        });
        let npm = classed.iter().find(|t| t.record_id == "demo-x").unwrap();
        assert_eq!(npm.unit.as_deref(), unit, "{class:?}");
        assert_eq!(npm.account.as_deref(), account, "{class:?}");
    }
    assert!(ud_core::system::tracked(&cat, "demo-local", |_| None).is_empty());
}
