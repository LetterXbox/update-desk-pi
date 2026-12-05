use ud_core::npm_origin::{registry_key, registry_of, unapproved};

#[test]
fn npm_registry_origin() {
    assert_eq!(registry_key("@demo/tool"), "@demo:registry");
    assert_eq!(registry_key("demo-tool"), "registry");
    assert_eq!(
        registry_of("https://registry.example\n").as_deref(),
        Some("https://registry.example/")
    );
    for raw in ["undefined", "", "file:///srv/npm", "https://", "ftp://x/"] {
        assert_eq!(registry_of(raw), None, "{raw:?}");
    }
    // Astra P346 should-fix 6: a parsed HTTP(S) URL with a host, and
    // nothing that carries credentials, a query or a fragment.
    use ud_core::npm_origin::{RegistryAnswer, registry_answer};
    assert_eq!(registry_answer("undefined\n"), RegistryAnswer::Unset);
    assert_eq!(registry_answer(""), RegistryAnswer::Unset);
    assert_eq!(
        registry_answer("HTTPS://Registry.Example:8443/npm"),
        RegistryAnswer::Registry("https://registry.example:8443/npm/".into())
    );
    for raw in [
        "https://user:secret@registry.example/",
        "https://token@registry.example/",
        "https://registry.example/?token=secret",
        "https://registry.example/#secret",
        "https://",
        "file:///srv/npm",
        "https://registry.example/ x",
        "javascript:alert(1)",
    ] {
        assert_eq!(registry_answer(raw), RegistryAnswer::Invalid, "{raw:?}");
    }
    assert!(
        unapproved("demo-tool", Some("https://registry.example/"))
            .contains("is not approved on the card")
    );
    assert!(unapproved("demo-tool", None).contains("names no registry"));
}
