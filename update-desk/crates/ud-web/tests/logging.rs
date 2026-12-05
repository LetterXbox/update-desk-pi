//! web: secrets never reach the log. In its own test binary: tracing caches
//! callsite interest process-wide, so tests running without a subscriber
//! in the same binary would disable these callsites first.

mod common;

use std::sync::{Arc, Mutex};

use common::*;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn password_never_logged() {
    let cap = Capture::default();
    let c2 = cap.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || c2.clone())
        .finish();
    let _g = tracing::subscriber::set_default(subscriber);
    let app = start(Options::default()).await;
    // Turned on in Settings, then entered at sign-in: a wrong one (logged
    // as a failure), then the right one.
    let code = setup_code(&app);
    let c = open_client(&app).await;
    let r = set_password_with_code(&app, &c, &code, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
    page(&app, &c, "/").await;
    assert_eq!(login(&app, &client(), "wrong password").await.status(), 401);
    assert_eq!(login(&app, &client(), PASSWORD).await.status(), 303);
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("/api/auth/password"),
        "requests are logged: {logs}"
    );
    assert!(logs.contains("owner password turned on"), "{logs}");
    assert!(!logs.contains(PASSWORD), "password in logs");
    assert!(!logs.contains("wrong password"), "password in logs");
    assert!(!logs.contains(&code), "setup code in logs");
}

/// PLAN Task 27 Part E: the request key a host's install bundle shows is
/// never logged, not while it is made, shown or downloaded.
#[tokio::test(flavor = "current_thread")]
async fn install_bundle_key_never_logged() {
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};
    let cap = Capture::default();
    let c2 = cap.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || c2.clone())
        .finish();
    let _g = tracing::subscriber::set_default(subscriber);
    let app = start(Options {
        pi_updates: true,
        root_wrapper: Some(b"\x7fELF synthetic".to_vec()),
        account_helper: Some(b"\x7fELF synthetic helper".to_vec()),
        ..Options::default()
    })
    .await;
    let host = app
        .store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host("demo-local")
        .unwrap()
        .clone();
    app.store
        .record_host_enrolment_for(
            &HostEnrolment {
                host_id: "demo-local".into(),
                destination: Destination::Local,
                host_key: None,
                accounts: vec![EnrolledAccount {
                    name: "update-desk".into(),
                    dedicated: true,
                    login_key_id: "local".into(),
                    user_manager: true,
                }],
                exploration_roots: Vec::new(),
                account_homes: Some(Vec::new()),
                capability: HostCapability {
                    systemd: true,
                    wrapper: None,
                    wrapper_trusted: false,
                    dpkg_repack: false,
                    clock_offset_ms: 0,
                    observed_at: t0(),
                    separation: None,
                    separation_result: None,
                },
            },
            &host,
        )
        .unwrap();
    let c = owner_client(&app).await;
    let (s, _) = create_install_bundle(&app, &c, "demo-local", same_origin(&app), None).await;
    assert_eq!(s, 303);
    let (s, html) = page(&app, &c, "/hosts/demo-local/install").await;
    assert_eq!(s, 200);
    let i = html.find("request-key</code>").expect("the key's row");
    let rest = &html[i..];
    let start = rest.find("<code>").unwrap() + "<code>".len();
    let key = &rest[start..start + 64];
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit()), "{key}");
    let (s, _) = page(&app, &c, &script_link(&html)).await;
    assert_eq!(s, 200);
    let logs = String::from_utf8(cap.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("/hosts/{id}/install"),
        "requests are logged: {logs}"
    );
    assert!(!logs.contains(key), "key in logs");
}
