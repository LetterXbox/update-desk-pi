use ud_core::hosts::{HostError, HostName, HostSpec, Transport, validate_user};

#[test]
fn host_rejects_leading_dash() {
    assert!(HostName::parse("-oProxyCommand=x").is_err());
    assert!(HostName::parse("-demo.example").is_err());
}

#[test]
fn host_rejects_at_percent_whitespace_quotes() {
    for bad in [
        "user@demo.example",
        "2001:db8::1%eth0",
        "demo .example",
        "demo\t.example",
        "demo\n.example",
        "'demo.example'",
        "\"demo.example\"",
        "demo.example:22",
        "demo.example\u{7f}",
        "",
        "demo..example",
        "demo-.example",
        "1.2.3.4.5",
        "démo.example",
    ] {
        assert!(HostName::parse(bad).is_err(), "{bad:?} should be rejected");
    }
}

#[test]
fn host_accepts_dns_ipv4_ipv6() {
    assert_eq!(
        HostName::parse("Demo-Remote.example").unwrap().argv_form(),
        "demo-remote.example"
    );
    assert_eq!(
        HostName::parse("192.0.2.10").unwrap().argv_form(),
        "192.0.2.10"
    );
    assert!(HostName::parse("192.0.2.256").is_err());
}

#[test]
fn host_accepts_ipv6_literal() {
    let h = HostName::parse("2001:db8::10").unwrap();
    assert_eq!(h.argv_form(), "2001:db8::10");
    assert_eq!(h.display_form(), "[2001:db8::10]");
    let h = HostName::parse("[2001:db8::10]").unwrap();
    assert_eq!(h.argv_form(), "2001:db8::10");
}

#[test]
fn user_regex() {
    for ok in ["deploy", "_svc", "a", "web.ops-1", &"a".repeat(32)] {
        assert!(validate_user(ok).is_ok(), "{ok:?}");
    }
    for bad in [
        "",
        "Deploy",
        "1user",
        "-user",
        "us er",
        "us@er",
        &"a".repeat(33),
        "user$",
    ] {
        assert!(validate_user(bad).is_err(), "{bad:?}");
    }
}

fn ssh(port: u32) -> Result<HostSpec, HostError> {
    HostSpec::ssh(
        "demo-remote",
        "Demo remote",
        "deploy",
        "demo-remote.example",
        Some(port),
        None,
    )
}

#[test]
fn port_range() {
    assert!(ssh(0).is_err());
    assert!(ssh(1).is_ok());
    assert!(ssh(65535).is_ok());
    assert!(ssh(65536).is_err());
}

#[test]
fn ssh_default_port_and_destination_display() {
    let h = HostSpec::ssh("demo-v6", "Demo v6", "deploy", "2001:db8::10", None, None).unwrap();
    match &h.transport {
        Transport::Ssh { port, .. } => assert_eq!(*port, 22),
        Transport::Local => panic!("expected ssh"),
    }
    assert_eq!(h.destination_display(), "deploy@[2001:db8::10]:22");
}

#[test]
fn host_id_and_identity_validated() {
    assert!(HostSpec::local("Demo", "x").is_err());
    assert!(HostSpec::local("-demo", "x").is_err());
    assert!(HostSpec::local("demo-local", "Demo local").is_ok());
    assert!(
        HostSpec::ssh(
            "demo-remote",
            "x",
            "deploy",
            "demo.example",
            None,
            Some("relative/key")
        )
        .is_err()
    );
    assert!(
        HostSpec::ssh(
            "demo-remote",
            "x",
            "deploy",
            "demo.example",
            None,
            Some("/srv/update-desk/ssh/demo\nkey")
        )
        .is_err()
    );
    assert!(
        HostSpec::ssh(
            "demo-remote",
            "x",
            "deploy",
            "demo.example",
            None,
            Some("/srv/update-desk/ssh/demo-remote_ed25519")
        )
        .is_ok()
    );
}
