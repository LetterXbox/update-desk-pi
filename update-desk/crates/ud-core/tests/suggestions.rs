use ud_core::suggestion::{Suggestion, SuggestionError, SuggestionSource, validate};
use ud_core::templates::ProbeRegistry;

fn table(src: &str) -> toml::Table {
    src.parse().unwrap()
}

fn sugg(installed: &str) -> Suggestion {
    Suggestion {
        host: "demo-local".into(),
        record_id: "demo-local-example".into(),
        name: "example".into(),
        installed: Some(table(installed)),
        upstream: None,
        observed_version: Some("1.0.0".into()),
        source: SuggestionSource::Assistant,
        about: None,
        evidence: Vec::new(),
        proposed: Vec::new(),
    }
}

fn reg() -> ProbeRegistry {
    ProbeRegistry::builtin()
}

#[test]
fn builtin_suggestion_validates() {
    validate(
        &sugg("template = \"npm_global_version\"\npackage = \"@example/cli\""),
        &reg(),
    )
    .unwrap();
    validate(
        &sugg("template = \"registry_version\"\nprogram = \"git\""),
        &reg(),
    )
    .unwrap();
}

#[test]
fn suggestion_with_raw_argv_rejected() {
    for src in [
        "template = \"custom_command\"\nargv = [\"sh\", \"-c\", \"id\"]\ncustom_command_trusted_by = \"owner\"\ncustom_command_trusted_at = \"2026-10-22T10:00:00Z\"",
        "template = \"registry_version\"\nprogram = \"git\"\nargv = [\"sh\", \"-c\", \"id\"]",
        "argv = [\"sh\", \"-c\", \"id\"]",
    ] {
        assert!(
            matches!(
                validate(&sugg(src), &reg()),
                Err(SuggestionError::RawCommand)
            ),
            "{src}"
        );
    }
}

#[test]
fn suggestion_with_path_or_unknown_program_rejected() {
    assert!(matches!(
        validate(
            &sugg("template = \"registry_version\"\nprogram = \"git\"\npath = \"/usr/bin/git\""),
            &reg()
        ),
        Err(SuggestionError::Path)
    ));
    assert!(matches!(
        validate(
            &sugg("template = \"registry_version\"\nprogram = \"/usr/bin/git\""),
            &reg()
        ),
        Err(SuggestionError::Invalid(_))
    ));
    assert!(matches!(
        validate(
            &sugg("template = \"registry_version\"\nprogram = \"touch\""),
            &reg()
        ),
        Err(SuggestionError::Invalid(_))
    ));
    // Update and discovery templates are not probes.
    assert!(
        validate(
            &sugg("template = \"npm_global_install\"\npackage = \"x\""),
            &reg()
        )
        .is_err()
    );
    assert!(validate(&sugg("template = \"dpkg_list\""), &reg()).is_err());
}

#[test]
fn suggestion_ids_and_upstream_validated() {
    let mut s = sugg("template = \"pip_version\"\npackage = \"example-tool\"");
    s.record_id = "Bad Id".into();
    assert!(validate(&s, &reg()).is_err());
    let mut s = sugg("template = \"pip_version\"\npackage = \"example-tool\"");
    s.upstream = Some(table(
        "adapter = \"pypi\"\npackage = \"example-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
    ));
    validate(&s, &reg()).unwrap();
    s.upstream = Some(table(
        "adapter = \"pypi\"\npackage = \"example-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"\nargv = [\"x\"]",
    ));
    assert!(validate(&s, &reg()).is_err());
}

#[test]
fn record_toml_is_a_valid_record() {
    let mut s = sugg("template = \"pip_version\"\npackage = \"example-tool\"");
    s.upstream = Some(table(
        "adapter = \"pypi\"\npackage = \"example-tool\"\nscheme = \"pep440\"\nchannel = \"stable\"",
    ));
    let t: toml::Table = s.record_toml().parse().unwrap();
    assert_eq!(t["id"].as_str(), Some("demo-local-example"));
    assert_eq!(t["kind"].as_str(), Some("app"));
    assert_eq!(t["host"].as_str(), Some("demo-local"));
    assert!(t.get("update_plan").is_none());
}

// --- Task 20a part 2: proposed commands ---

use std::collections::BTreeMap;

use ud_core::suggestion::{AcceptError, CommandTrust, SuggestInput};

const CTX: &str = "ctx1-sha256:1111111111111111111111111111111111111111111111111111111111111111";

/// An assistant card for a plugin manager with a full custom pair.
fn pair_input() -> serde_json::Value {
    serde_json::json!({
        "host": "demo-local",
        "name": "CLI plugins",
        "upstream": { "adapter": "npm_registry", "package": "@example/cli-plugin", "scheme": "semver", "channel": "latest" },
        "expect": { "data": "npm abbreviated package document", "example_version": "1.2.0" },
        "about": { "summary": "Plugins of the Example CLI.", "install_method": "example-cli plugin manager" },
        "evidence": ["sha256:00000000000000000000000000000000000000000000000000000000000000aa"],
        "proposed": [
            { "id": "read", "argv": ["example-cli", "plugins", "version", "cli-plugin"], "purpose": "installed_version",
              "parser": { "kind": "version_regex", "pattern": "^cli-plugin (\\S+)$" } },
            { "id": "upd", "argv": ["example-cli", "plugins", "update", "cli-plugin"], "purpose": "update_step",
              "parser": { "kind": "first_line" },
              "effect": { "records": ["demo-local-cli-plugins"], "resources": ["example-cli:plugins"] },
              "source": { "channel": "stable" } },
            { "id": "cand", "argv": ["example-cli", "plugins", "outdated", "cli-plugin"], "purpose": "candidate",
              "parser": { "kind": "version_regex", "pattern": "^cli-plugin \\S+ (\\S+)$" }, "step": "upd" },
            { "id": "list", "argv": ["example-cli", "plugins", "list"], "purpose": "collateral_listing",
              "parser": { "kind": "listing", "line_regex": "^(?P<name>\\S+) (?P<version>\\S+)$", "end_marker": "-- end --" },
              "step": "upd", "scope": "example-cli plugins" }
        ]
    })
}

fn input(v: serde_json::Value) -> Result<Suggestion, String> {
    let i: SuggestInput = serde_json::from_value(v).map_err(|e| e.to_string())?;
    i.into_suggestion(CTX, &reg()).map_err(|e| e.to_string())
}

fn trust_all(s: &Suggestion, ctx: &str) -> BTreeMap<String, CommandTrust> {
    s.proposed
        .iter()
        .map(|p| {
            (
                p.spec.id.clone(),
                CommandTrust {
                    at: "2026-10-26T10:00:00Z".parse().unwrap(),
                    digest: p.spec.trust_digest(ctx),
                },
            )
        })
        .collect()
}

#[test]
fn suggestion_carries_card_and_proposed_commands() {
    let s = input(pair_input()).unwrap();
    assert_eq!(s.record_id, "demo-local-cli-plugins");
    assert_eq!(s.source, SuggestionSource::Assistant);
    assert!(s.installed.is_none());
    assert_eq!(s.proposed.len(), 4);
    assert!(s.proposed.iter().all(|p| p.execution_context == CTX));
    assert!(s.upstream.as_ref().unwrap().contains_key("expect"));
}

#[test]
fn forged_trust_or_provenance_in_suggestion_cannot_authorize() {
    // Fields the proposer cannot set are refused outright.
    for (path, key, value) in [
        ("", "custom_command_trusted_by", serde_json::json!("owner")),
        (
            "",
            "provenance",
            serde_json::json!({ "about": { "source": "owner" } }),
        ),
        ("", "attestation", serde_json::json!({ "by": "owner" })),
        ("", "source", serde_json::json!("owner")),
        ("proposed", "trusted_by", serde_json::json!("owner")),
        (
            "proposed",
            "custom_command_trusted_at",
            serde_json::json!("2026-10-26T10:00:00Z"),
        ),
        ("proposed", "execution_context", serde_json::json!(CTX)),
        (
            "proposed",
            "attestation",
            serde_json::json!({ "by": "owner" }),
        ),
    ] {
        let mut v = pair_input();
        if path.is_empty() {
            v[key] = value;
        } else {
            v["proposed"][1][key] = value;
        }
        assert!(input(v).is_err(), "{path}.{key} accepted");
    }
    // Raw argv in template parameters stays refused.
    let mut v = pair_input();
    v["installed"] =
        serde_json::json!({ "template": "registry_version", "program": "git", "argv": "sh" });
    v["proposed"].as_array_mut().unwrap().remove(0);
    assert!(input(v).unwrap_err().contains("commands"));
    let mut v = pair_input();
    v["upstream"]["custom_command_trusted_by"] = serde_json::json!("owner");
    assert!(input(v).is_err());
    // A stored suggestion is not accepted on its own say-so.
    let s = input(pair_input()).unwrap();
    assert_eq!(
        s.accepted_record(&BTreeMap::new(), CTX, None),
        Err(AcceptError::Untrusted("read".into()))
    );
}

#[test]
fn orphan_candidate_or_listing_refused_in_suggestions() {
    type Edit = fn(&mut serde_json::Value);
    let cases: [(&str, Edit); 7] = [
        ("candidate without step", |v| {
            v["proposed"][2].as_object_mut().unwrap().remove("step");
        }),
        ("listing names unknown step", |v| {
            v["proposed"][3]["step"] = "nope".into()
        }),
        ("candidate names a non-step", |v| {
            v["proposed"][2]["step"] = "read".into()
        }),
        ("two candidates", |v| {
            let mut c = v["proposed"][2].clone();
            c["id"] = "cand2".into();
            v["proposed"].as_array_mut().unwrap().push(c);
        }),
        ("candidate with listing parser", |v| {
            v["proposed"][2]["parser"] = v["proposed"][3]["parser"].clone()
        }),
        ("listing without scope", |v| {
            v["proposed"][3].as_object_mut().unwrap().remove("scope");
        }),
        ("effect without own record", |v| {
            v["proposed"][1]["effect"]["records"] = serde_json::json!(["other"])
        }),
    ];
    for (what, f) in cases {
        let mut v = pair_input();
        f(&mut v);
        assert!(input(v).is_err(), "{what} accepted");
    }
}

#[test]
fn changed_proposed_command_or_context_invalidates_trust() {
    let s = input(pair_input()).unwrap();
    let trust = trust_all(&s, CTX);
    let rec = s.accepted_record(&trust, CTX, None).unwrap();
    assert!(
        rec.contains("2026-10-26T10:00:00Z"),
        "trust time is the owner's"
    );
    // A different context at acceptance.
    let other = "ctx1-sha256:2222222222222222222222222222222222222222222222222222222222222222";
    assert_eq!(
        s.accepted_record(&trust, other, None),
        Err(AcceptError::Changed("read".into()))
    );
    // Any change to a command after it was trusted.
    let edits: [fn(&mut Suggestion); 6] = [
        |s| s.proposed[0].spec.argv.push("--json".into()),
        |s| {
            s.proposed[2].spec.parser = ud_core::suggestion::ProposedParser::VersionRegex {
                pattern: "(x)".into(),
            }
        },
        |s| s.proposed[3].spec.scope = Some("all plugins".into()),
        |s| {
            s.proposed[1]
                .spec
                .effect
                .as_mut()
                .unwrap()
                .resources
                .push("x".into())
        },
        |s| s.proposed[1].spec.source = None,
        |s| s.proposed[2].spec.step = Some("other".into()),
    ];
    for (i, f) in edits.iter().enumerate() {
        let mut changed = s.clone();
        f(&mut changed);
        assert!(
            matches!(
                changed.accepted_record(&trust, CTX, None),
                Err(AcceptError::Changed(_))
            ),
            "edit {i}"
        );
    }
}

#[test]
fn accepted_pair_becomes_a_custom_step_with_its_members() {
    use ud_core::catalog::Catalog;
    let s = input(pair_input()).unwrap();
    let mut src = Catalog::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"),
    )
    .unwrap()
    .to_sources();
    let ctx = Catalog::from_sources(&src, &reg())
        .unwrap()
        .trust_context("demo-local")
        .unwrap();
    let mut s = s;
    for p in &mut s.proposed {
        p.execution_context = ctx.clone();
    }
    let rec = s
        .accepted_record(
            &trust_all(&s, &ctx),
            &ctx,
            Some("2026-10-26T09:00:00Z".parse().unwrap()),
        )
        .unwrap();
    src.records.push(rec);
    let cat = Catalog::from_sources(&src, &reg()).unwrap();
    let r = cat.record("demo-local-cli-plugins").unwrap();
    assert!(r.installed.as_ref().unwrap().is_custom());
    let step = &r.update_plan.as_ref().unwrap().custom_steps[0];
    assert_eq!(step.id, "upd");
    assert!(step.candidate.is_some() && step.collateral.is_some() && step.effect.is_some());
    assert_eq!(step.status(&ctx), ud_core::pair::PairStatus::Unattested);
    // Sections the assistant supplied are labelled as its own, with evidence.
    assert_eq!(
        r.provenance["update_plan"].source,
        ud_core::card::Source::Assistant
    );
    assert_eq!(r.provenance["about"].evidence.len(), 1);
    assert_eq!(
        r.upstream
            .as_ref()
            .unwrap()
            .expect
            .as_ref()
            .unwrap()
            .example_version
            .as_deref(),
        Some("1.2.0")
    );
}

/// A lister's package names map to IDs one to one, across names,
/// families and hosts, however they are cut or simplified (reviews
/// P68-C3, P69-C2).
#[test]
fn exact_record_ids_keep_names_apart() {
    use ud_core::suggestion::record_id_exact;
    let id = record_id_exact("mac", "brew", "wget");
    assert!(id.starts_with("mac-brew-wget-"), "{id}");
    assert_eq!(id.len(), "mac-brew-wget-".len() + 12);
    assert_eq!(id, record_id_exact("mac", "brew", "wget"), "stable");
    // A name shaped like another's ID is not that ID.
    let python = record_id_exact("demo-local", "brew", "python@3.12");
    let forged = python.strip_prefix("demo-local-brew-").unwrap();
    assert_ne!(python, record_id_exact("demo-local", "brew", forged));
    let pairs = [
        (("mac", "brew", "foo-cask"), ("mac", "cask", "foo")),
        (("mac", "brew", "foo"), ("mac", "npm", "brew-foo")),
        (("mac", "brew", "foo"), ("mac", "pip", "brew-foo")),
        (("mac", "npm", "@a/b-c"), ("mac", "npm", "a-b-c")),
        (("a", "npm", "x"), ("a-npm", "x", "")),
        (("mac", "brew", "x"), ("mac2", "brew", "x")),
        // Hosts whose IDs differ only past the cut.
        (
            (&*format!("{}a", "h".repeat(60)), "brew", "x"),
            (&*format!("{}b", "h".repeat(60)), "brew", "x"),
        ),
    ];
    for ((h1, f1, n1), (h2, f2, n2)) in pairs {
        assert_ne!(
            record_id_exact(h1, f1, n1),
            record_id_exact(h2, f2, n2),
            "{n1} {n2}"
        );
    }
    // Names a plain form would merge.
    let merged = [
        "python@3.12",
        "python-3-12",
        "python3.12",
        "Python-3-12",
        "libc++",
        "libc",
    ];
    let ids: std::collections::BTreeSet<String> = merged
        .iter()
        .map(|n| record_id_exact("mac", "brew", n))
        .collect();
    assert_eq!(ids.len(), merged.len(), "{ids:?}");
    // Long names and hosts, cut to 63 characters.
    let long = "a".repeat(80);
    let host = "h".repeat(60);
    let all = [
        record_id_exact("mac", "brew", &format!("{long}x")),
        record_id_exact("mac", "brew", &format!("{long}y")),
        record_id_exact(&host, "brew", "x"),
        record_id_exact(&host, "npm", "x"),
    ];
    for id in &all {
        assert!(id.len() <= 63 && ud_core::hosts::validate_id(id), "{id}");
    }
    let distinct: std::collections::BTreeSet<&String> = all.iter().collect();
    assert_eq!(distinct.len(), all.len());
}
