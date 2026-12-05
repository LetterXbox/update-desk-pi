use ud_core::npm_bins::{candidate, installed, version_document_url};

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn bin_names_come_from_the_manifests_bin() {
    assert_eq!(
        installed(
            "demo-tool",
            r#"{"name":"demo-tool","bin":{"b":"x.js","a":"y.js"}}"#
        ),
        Ok(names(&["a", "b"]))
    );
    assert_eq!(
        installed("@demo/tool", r#"{"name":"@demo/tool","bin":"cli.js"}"#),
        Ok(names(&["tool"]))
    );
    assert_eq!(
        installed("demo-tool", r#"{"name":"demo-tool","version":"1.0.0"}"#),
        Ok(Vec::new())
    );
    assert_eq!(
        installed(
            "demo-tool",
            r#"{"name":"demo-tool","directories":{"lib":"lib"}}"#
        ),
        Ok(Vec::new())
    );
    assert_eq!(
        candidate(
            "demo-tool",
            "1.3.0",
            r#"{"name":"demo-tool","version":"1.3.0","bin":{"demo":"cli.js"},"directories":{}}"#
        ),
        Ok(names(&["demo"]))
    );
    assert_eq!(
        candidate(
            "demo-tool",
            "1.3.0",
            r#"{"name":"demo-tool","version":"1.3.0"}"#
        ),
        Ok(Vec::new())
    );
}

/// The coordinator's ruling on Batch 6 (review P348 finding 3): the
/// registry's own document for the exact version names the links. A string
/// `bin` is one link named after the package's unscoped name; a table is
/// its keys, a person-like `{name, trustedPublisher}` included.
#[test]
fn a_candidates_bin_comes_from_its_version_document() {
    assert_eq!(
        candidate(
            "demo-tool",
            "1.3.0",
            r#"{"name":"demo-tool","version":"1.3.0","bin":"cli.js"}"#
        ),
        Ok(names(&["demo-tool"]))
    );
    assert_eq!(
        candidate(
            "@demo/tool",
            "2.0.0-rc.1",
            r#"{"name":"@demo/tool","version":"2.0.0-rc.1","bin":"cli.js"}"#
        ),
        Ok(names(&["tool"]))
    );
    assert_eq!(
        candidate(
            "demo-tool",
            "1.3.0",
            r#"{"name":"demo-tool","version":"1.3.0","bin":{"name":"a.js","trustedPublisher":"b.js"}}"#
        ),
        Ok(names(&["name", "trustedPublisher"]))
    );
    for bad in [
        r#"{"name":"demo-tool","version":"1.2.9","bin":"cli.js"}"#,
        r#"{"name":"demo-tool","version":"1.3.0-rc.1"}"#,
        r#"{"name":"other-tool","version":"1.3.0"}"#,
        r#"{"name":"demo-tool"}"#,
        r#"{"name":"demo-tool","version":1.3}"#,
        r#"{"error":"not_found"}"#,
        "\"demo-tool\"",
        "",
    ] {
        assert!(candidate("demo-tool", "1.3.0", bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_version_document_is_asked_for_by_name_and_exact_version() {
    assert_eq!(
        version_document_url("https://registry.example/", "demo-tool", "1.3.0"),
        Ok("https://registry.example/demo-tool/1.3.0".into())
    );
    assert_eq!(
        version_document_url("http://127.0.0.1:4873/npm/", "@demo/tool", "2.0.0-rc.1"),
        Ok("http://127.0.0.1:4873/npm/@demo%2ftool/2.0.0-rc.1".into())
    );
    for (registry, package, version) in [
        ("https://registry.example", "demo-tool", "1.3.0"),
        ("ftp://registry.example/", "demo-tool", "1.3.0"),
        ("https://registry.example/ x/", "demo-tool", "1.3.0"),
        ("https://registry.example/", "../demo", "1.3.0"),
        ("https://registry.example/", "Demo", "1.3.0"),
        ("https://registry.example/", "demo-tool", "latest"),
        ("https://registry.example/", "demo-tool", "^1.3.0"),
        ("https://registry.example/", "demo-tool", "1.3.0+build.1"),
    ] {
        assert!(
            version_document_url(registry, package, version).is_err(),
            "{registry} {package} {version}"
        );
    }
}

#[test]
fn bin_names_that_cannot_be_named_are_refused() {
    for (what, text) in [
        ("a parent", r#"{"name":"demo-tool","bin":{"../x":"x.js"}}"#),
        ("a path", r#"{"name":"demo-tool","bin":{"a/b":"x.js"}}"#),
        ("hidden", r#"{"name":"demo-tool","bin":{".x":"x.js"}}"#),
        ("empty", r#"{"name":"demo-tool","bin":{"":"x.js"}}"#),
        ("a list", r#"{"name":"demo-tool","bin":["x.js"]}"#),
        (
            "a bin directory",
            r#"{"name":"demo-tool","directories":{"bin":"./bin"}}"#,
        ),
    ] {
        assert!(installed("demo-tool", text).is_err(), "{what}");
        let versioned = text.replacen('{', r#"{"version":"1.3.0","#, 1);
        assert!(
            candidate("demo-tool", "1.3.0", &versioned).is_err(),
            "{what}"
        );
    }
    assert!(installed("demo-tool", "[]").is_err());
    for bad in [
        "",
        "\n",
        "\"other-tool\"",
        r#"{"name":"other-tool","bin":{"x":"x.js"}}"#,
        r#"[{"name":"demo-tool"},{"name":"demo-tool"}]"#,
    ] {
        assert!(candidate("demo-tool", "1.3.0", bad).is_err(), "{bad:?}");
    }
}
