//! unit: provider catalog, endpoint validation and models.json (DESIGN
//! 6.2, 6.3; PLAN Task 14).

use ud_assistant::providers::{
    DestinationError, MODELS_JSON_KEY, NOT_VALIDATED, UrlError, catalog, destination,
    key_input_refusal, models_json, parse_catalog, valid_model, validate_base_url,
};

const REDIRECT: &str =
    "Not supported with this Pi version: it may send your key to another address";

#[test]
fn catalog_entry_enabled_only_when_gate_covers_provider_id_and_api() {
    let c = catalog();
    assert_eq!(c.pi_version, "1.7.0");
    let enabled: Vec<&str> = c
        .providers
        .iter()
        .filter(|p| p.enabled())
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(
        enabled,
        ["openai-compatible", "openai-compatible-responses", "openai"]
    );
    for id in ["anthropic-compatible", "anthropic", "minimax"] {
        assert_eq!(
            c.get(id).unwrap().disabled.as_deref(),
            Some(REDIRECT),
            "{id}"
        );
    }
    for id in ["groq", "xai", "google", "deepseek"] {
        assert_eq!(
            c.get(id).unwrap().disabled.as_deref(),
            Some(NOT_VALIDATED),
            "{id}"
        );
    }
    // A gate run covers one provider ID with one API mode, nothing else.
    let src = r#"
pi_version = "9.9.9"
gate_failed = []
[[gate]]
provider = "openai"
api = "openai-completions"
[[gate]]
provider = "compatible"
api = "openai-responses"
[[provider]]
id = "a"
name = "A"
pi_provider = "openai"
key_env = "OPENAI_API_KEY"
base_url = "fixed"
default_base_url = "https://api.example"
api = "openai-responses"
[[provider]]
id = "b"
name = "B"
pi_provider = "groq"
key_env = "GROQ_API_KEY"
base_url = "fixed"
default_base_url = "https://api.example"
api = "openai-completions"
[[provider]]
id = "c"
name = "C"
pi_provider = "ud-compatible"
key_env = "UD_API_KEY"
base_url = "required"
api = "openai-responses"
compatible = true
"#;
    let c = parse_catalog(src).unwrap();
    assert!(!c.get("a").unwrap().enabled(), "same provider, other API");
    assert!(!c.get("b").unwrap().enabled(), "same API, other provider");
    assert!(c.get("c").unwrap().enabled());
}

#[test]
fn builtin_openai_key_must_start_with_sk() {
    let c = catalog();
    let openai = c.get("openai").unwrap();
    assert!(key_input_refusal(openai, "sk-test-0123456789abcdefWXYZ").is_none());
    assert!(key_input_refusal(openai, "  sk-test-0123456789\n").is_none());
    let r = key_input_refusal(openai, "test-0123456789abcdefWXYZ").unwrap();
    assert!(r.contains("sk-"), "{r}");
    assert!(
        !r.contains("0123456789"),
        "the refusal never repeats the key"
    );
    let compat = c.get("openai-compatible").unwrap();
    assert!(key_input_refusal(compat, "anything-1234").is_none());
}

#[test]
fn base_url_canonicalization_cases() {
    let ok = |input: &str, canonical: &str, origin: &str| {
        let b = validate_base_url(input).unwrap_or_else(|e| panic!("{input}: {e}"));
        assert_eq!(
            (b.canonical.as_str(), b.origin.as_str()),
            (canonical, origin),
            "{input}"
        );
    };
    ok(
        "https://API.Example.COM/v1/",
        "https://api.example.com/v1",
        "https://api.example.com",
    );
    ok(
        "https://api.example.com:443/v1",
        "https://api.example.com/v1",
        "https://api.example.com",
    );
    ok(
        "https://api.example.com:8443",
        "https://api.example.com:8443",
        "https://api.example.com:8443",
    );
    ok(
        "https://bücher.example/v1",
        "https://xn--bcher-kva.example/v1",
        "https://xn--bcher-kva.example",
    );
    ok(
        "https://api.example.com/a/./b/../v1",
        "https://api.example.com/a/v1",
        "https://api.example.com",
    );
    ok(
        "  https://api.example.com/v1  ",
        "https://api.example.com/v1",
        "https://api.example.com",
    );
    ok(
        "https://api.example.com",
        "https://api.example.com",
        "https://api.example.com",
    );
    let bad = |input: &str, want: UrlError| {
        assert_eq!(validate_base_url(input), Err(want), "{input}");
    };
    bad("https://api.example.com/a%2Fb", UrlError::Character);
    bad("https://api.example.com/a%2fb", UrlError::Character);
    bad("https://api.example.com/a%5Cb", UrlError::Character);
    bad("https://api.example.com/a%00b", UrlError::Character);
    bad("https://api.example.com/a%7fb", UrlError::Character);
    bad("https://api.example.com\\v1", UrlError::Character);
    bad("https://api.example.com/v 1", UrlError::Character);
    bad("https://api.example.com/a//b", UrlError::EmptySegment);
    bad("https://api.example.com/v1//", UrlError::EmptySegment);
    bad("https://api.example.com///", UrlError::EmptySegment);
    bad("https://user:pw@api.example.com/v1", UrlError::Extra);
    bad("https://user@api.example.com/v1", UrlError::Extra);
    bad("https://api.example.com/v1?x=1", UrlError::Extra);
    bad("https://api.example.com/v1?", UrlError::Extra);
    bad("https://api.example.com/v1#frag", UrlError::Extra);
    bad("ftp://api.example.com/v1", UrlError::Scheme);
    bad("api.example.com/v1", UrlError::Unparseable);
    bad(
        &format!("https://api.example.com/{}", "a".repeat(2100)),
        UrlError::TooLong,
    );
    // Percent escapes of ordinary characters are fine.
    ok(
        "https://api.example.com/a%20b",
        "https://api.example.com/a%20b",
        "https://api.example.com",
    );
}

#[test]
fn http_only_for_loopback_literals() {
    for (input, origin) in [
        ("http://127.0.0.1:8080/v1", "http://127.0.0.1:8080"),
        ("http://127.1.2.3/v1", "http://127.1.2.3"),
        ("http://[::1]:11434/v1", "http://[::1]:11434"),
    ] {
        let b = validate_base_url(input).unwrap();
        assert!(b.plain_http, "{input}");
        assert_eq!(b.origin, origin);
    }
    for input in [
        "http://localhost:8080/v1",
        "http://192.0.2.10/v1",
        "http://198.51.100.1/v1",
        "http://api.example.com/v1",
        "http://[::2]/v1",
        "http://0.0.0.0/v1",
    ] {
        assert_eq!(validate_base_url(input), Err(UrlError::Scheme), "{input}");
    }
    assert!(
        !validate_base_url("https://localhost/v1")
            .unwrap()
            .plain_http
    );
}

#[test]
fn destinations_follow_the_base_url_policy() {
    let c = catalog();
    let compat = c.get("openai-compatible").unwrap();
    assert_eq!(destination(compat, None), Err(DestinationError::Required));
    assert_eq!(
        destination(compat, Some("  ")),
        Err(DestinationError::Required)
    );
    let d = destination(compat, Some("https://llm.example/v1/")).unwrap();
    assert_eq!(d.base_url.as_deref(), Some("https://llm.example/v1"));
    assert_eq!(d.origin, "https://llm.example");
    let openai = c.get("openai").unwrap();
    let d = destination(openai, None).unwrap();
    assert_eq!(
        (d.base_url, d.origin.as_str()),
        (None, "https://api.openai.com")
    );
    let d = destination(openai, Some("https://proxy.example/v1")).unwrap();
    assert_eq!(d.origin, "https://proxy.example");
    let groq = c.get("groq").unwrap();
    assert_eq!(
        destination(groq, Some("https://elsewhere.example")),
        Err(DestinationError::Fixed)
    );
    assert_eq!(
        destination(groq, None).unwrap().origin,
        "https://api.groq.com"
    );
}

#[test]
fn model_ids() {
    for m in [
        "gpt-4.1-mini",
        "org/model:latest",
        "a@b+c_d.e",
        &"m".repeat(128),
    ] {
        assert!(valid_model(m), "{m}");
    }
    for m in [
        "",
        "-flag",
        "has space",
        "!cmd",
        "$(x)",
        "a;b",
        "a\"b",
        &"m".repeat(129),
    ] {
        assert!(!valid_model(m), "{m}");
    }
}

/// Owner text lands only in `baseUrl` and the model ID, never in `apiKey`
/// or any other field, and there are no `headers`, `oauth` or `compat`.
#[test]
fn models_json_never_contains_owner_strings_in_command_fields() {
    let c = catalog();
    let owner_url = "https://owner-text.example/!cmd/v1";
    let owner_model = "owner-model@x";
    for id in ["openai-compatible", "openai-compatible-responses", "openai"] {
        let p = c.get(id).unwrap();
        let b = validate_base_url(owner_url).unwrap();
        let json = models_json(p, Some(&b.canonical), owner_model);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let entry = &v["providers"][&p.pi_provider];
        let fields: Vec<&str> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        for f in ["headers", "oauth", "compat", "authHeader"] {
            assert!(!fields.contains(&f), "{id}: {f}");
        }
        assert_eq!(entry["baseUrl"], b.canonical);
        if p.compatible {
            assert_eq!(entry["apiKey"], MODELS_JSON_KEY);
            assert_eq!(entry["api"], p.api);
            assert_eq!(entry["models"][0]["id"], owner_model);
            assert_eq!(fields.len(), 4, "{fields:?}");
        } else {
            assert_eq!(fields, ["baseUrl"]);
        }
        // Owner text appears nowhere but those two places.
        let mut scrubbed = v.clone();
        scrubbed["providers"][&p.pi_provider]["baseUrl"] = serde_json::Value::Null;
        if p.compatible {
            scrubbed["providers"][&p.pi_provider]["models"][0]["id"] = serde_json::Value::Null;
        }
        let rest = scrubbed.to_string();
        assert!(!rest.contains("owner"), "{id}: {rest}");
    }
    // A built-in provider at its own address needs no entry.
    let openai = c.get("openai").unwrap();
    assert_eq!(
        models_json(openai, None, "gpt-4.1-mini"),
        r#"{"providers":{}}"#
    );
}
