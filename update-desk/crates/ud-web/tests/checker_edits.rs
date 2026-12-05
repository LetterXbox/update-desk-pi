//! The owner's version-2 cards and the card checker (DESIGN 14.2; PLAN
//! Task 25): with `--pi-updates`, a card the owner adds or edits by hand is
//! saved only when the checker passes it, `authored_by: owner`, with no
//! attempt limit; without the switch the record editor is as before.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use common::*;
use serde_json::json;
use ud_adapters::transport::{FixedEnv, LocalTransport};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const POLICY: &str = "demo-daemon:\n  Installed: 2.4.1-1\n  Candidate: 2.4.2-1\n  Version table:\n     2.4.2-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n *** 2.4.1-1 500\n        100 /var/lib/dpkg/status\n";

/// A fake apt host whose installed version is not offered by any
/// repository; `dpkg-repack` is absent, so restore material decides.
fn apt_host(bin: &Path, cached: bool) {
    script(
        bin,
        "dpkg-query",
        "case \"$1\" in\n\
         --showformat=*) printf 'ii \\t2.4.1-1\\n' ;;\n\
         -W) printf 'demo-daemon\\tinstall ok installed\\t2.4.1-1\\tamd64\\n' ;;\n\
         -L) printf '/.\\n/usr/sbin/demo-daemon\\n' ;;\n\
         esac\n",
    );
    let policy = if cached {
        POLICY.replace(
            " *** 2.4.1-1 500\n",
            " *** 2.4.1-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n",
        )
    } else {
        POLICY.to_owned()
    };
    script(bin, "apt-cache", &format!("printf '%s' '{policy}'\n"));
    // Whether or not the build host has dpkg-repack, a missing file means
    // no rebuild.
    script(
        bin,
        "dpkg",
        "printf 'missing     /usr/sbin/demo-daemon\\n'\n",
    );
    // The transport account's user manager is reached through `sh`.
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
    // No service units: list commands answer nothing.
    script(bin, "systemctl", "exit 0\n");
    script(
        bin,
        "id",
        "case \"$1\" in -un) echo update-desk ;; -u) echo 990 ;; esac\n",
    );
    script(
        bin,
        "getent",
        "printf 'update-desk:x:990:990::/var/lib/update-desk:/bin/sh\\n'\n",
    );
}

fn host_card(app: &App, id: &str) -> ud_core::hosts::HostSpec {
    app.store
        .current_catalog()
        .unwrap()
        .unwrap()
        .1
        .host(id)
        .unwrap()
        .clone()
}

fn enrol(app: &App) {
    let host = host_card(app, "demo-local");
    // Review P194-C1: the desk trusts this release, so the record may.
    app.store
        .trust_wrapper_release(
            &WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            },
            t0(),
        )
        .unwrap();
    app.store
        .record_host_enrolment_for(
            &HostEnrolment {
                host_id: "demo-local".into(),
                destination: Destination::Local,
                host_key: None,
                accounts: vec![EnrolledAccount {
                    name: "update-desk".into(),
                    dedicated: true,
                    login_key_id: "key-1".into(),
                    user_manager: true,
                }],
                exploration_roots: vec!["/srv/demo".into()],
                account_homes: Some(vec!["/home/demo".into()]),
                capability: HostCapability {
                    systemd: true,
                    wrapper: Some(WrapperInstall {
                        version: "1".into(),
                        sha256: "a".repeat(64),
                    }),
                    wrapper_trusted: true,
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
}

fn card(app: &App, name: &str) -> serde_json::Value {
    json!({
        "expected_rev": catalog_rev(app),
        "record": {
            "id": "demo-daemon",
            "name": name,
            "kind": "app",
            "host": "demo-local",
            "card_version": 2,
            "installed": { "template": "dpkg_version", "package": "demo-daemon" },
            "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": ["demo-daemon"] },
            "health": {},
            "backup": {},
        },
    })
}

async fn app_with(pi_updates: bool, cached: bool) -> (App, tempfile::TempDir) {
    let bin = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    apt_host(bin.path(), cached);
    let app = start(Options {
        pi_updates,
        transport: Some(Arc::new(LocalTransport)),
        env: Some(FixedEnv {
            path: bin.path().display().to_string(),
            lang: "C.UTF-8".into(),
            home: None,
        }),
        ..Options::default()
    })
    .await;
    enrol(&app);
    (app, bin)
}

#[tokio::test]
async fn owner_card_goes_through_the_checker_with_the_switch() {
    let (app, _bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let before = catalog_rev(&app);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["checker"], "accepted", "{v}");
    let rev = v["catalog_rev"].as_i64().unwrap();
    assert_eq!(rev, before + 1);
    assert_eq!(
        app.store.catalog_actor(rev).unwrap().as_deref(),
        Some("checker")
    );
    let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    assert_eq!(
        (run.authored_by.as_str(), run.origin.as_str()),
        ("owner", "owner")
    );
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-daemon").unwrap();
    assert_eq!(r.card_version(), 2);
    assert_eq!(r.provenance["update"].source, ud_core::card::Source::Owner);
    // The row shows the latest answer.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Can be updated reliably: yes"), "{html}");
    // Owner edits have no attempt limit.
    for n in 0..4 {
        let (s, v) = api(
            &app,
            &c,
            &csrf,
            "/api/records",
            card(&app, &format!("Demo daemon {n}")),
        )
        .await;
        assert_eq!(s, 200, "{v}");
    }
}

#[tokio::test]
async fn owner_card_the_checker_refuses_is_not_saved() {
    // Not cached nor offered, and no dpkg-repack: monitor only, saved.
    let (app, bin) = app_with(true, false).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["checker"], "monitor_only", "{v}");
    assert_eq!(v["checker_class"], "restore_material", "{v}");
    // An unreadable upstream fails step 3: nothing is saved.
    script(bin.path(), "apt-cache", "exit 100\n");
    let before = catalog_rev(&app);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon 2")).await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["checker_step"], 3, "{v}");
    assert_eq!(v["checker_class"], "upstream_unreadable", "{v}");
    assert_eq!(catalog_rev(&app), before);
    let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    assert_eq!(run.state, "failed");
    // The row still shows the answer about the card it has (review
    // P132-C6), not the rejected edit's.
    // With the switch, its wording is the verdict's (PLAN Task 26).
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(
            "Can be updated reliably: no; failed check: restore material can be prepared \
             (step 7)"
        ),
        "{html}"
    );
    assert!(!html.contains("Checker refused it"), "{html}");
    assert!(!html.contains("upstream unreadable"), "{html}");
}

#[tokio::test]
async fn record_editor_unchanged_without_the_switch() {
    let (app, _bin) = app_with(false, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let before = catalog_rev(&app);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(s, 422, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("cannot be edited here"),
        "{v}"
    );
    assert_eq!(catalog_rev(&app), before);
    assert!(
        app.store
            .latest_card_check("demo-daemon")
            .unwrap()
            .is_none()
    );
}

/// Scheduled checks re-check version-2 cards under the checker's policy;
/// the latest answer is the record's. Since review P320-C6 an apt card's
/// scheduled re-check refreshes apt's lists first, under the host's
/// maintenance, so with no wrapper to answer it the answer is *refresh
/// failed*, never the cached candidate.
#[tokio::test]
async fn scheduled_check_repeats_restore_material() {
    use ud_sched::CheckStarter;
    let (app, bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!((s, v["checker"].clone()), (200, json!("accepted")), "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let rev = app.store.scope().unwrap().rev;
    app.store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            rev,
        )
        .unwrap();
    let catalog_before = catalog_rev(&app);
    // The repository stops offering the installed version.
    apt_host(bin.path(), false);
    let starter = ud_web::ScheduledChecks(app.state.clone());
    starter
        .start(ud_core::evidence::CheckOrigin::Scheduled)
        .await
        .unwrap();
    let mut latest = None;
    for _ in 0..500 {
        let l = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        if l.origin == "scheduled" {
            latest = Some(l);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let latest = latest.expect("a scheduled re-check");
    // Review P320-C6: the scheduled re-check of an apt card refreshes apt's
    // lists under the host's maintenance first; no wrapper answers this
    // fixture's, so step 3 reports it and the cached candidate is not
    // offered (the restore material's own judgment is the owner's checks').
    assert_eq!(latest.state, "failed");
    assert_eq!(latest.class.as_deref(), Some("refresh_failed"));
    // It saves nothing and counts no attempt.
    assert_eq!(catalog_rev(&app), catalog_before);
    assert_eq!(latest.catalog_rev, None);
}

/// An item whose three runs in a session failed is listed *Not tracked*
/// with its reason and last draft.
#[tokio::test]
async fn not_tracked_items_listed_with_their_draft() {
    let (app, _bin) = app_with(true, true).await;
    let session = app
        .store
        .start_discovery(
            "demo-local",
            None,
            "launch-1",
            ud_store::Budget::default(),
            t0(),
        )
        .unwrap();
    let draft = "card_version = 2\nid = \"demo-local-demo-x\"\n";
    for _ in 0..3 {
        let id = app
            .store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-local",
                    record_id: "demo-local-demo-x",
                    item_key: "unidentified:demo-local",
                    card_sha256: &ud_core::checker::card_sha256(draft),
                    card: draft,
                    enrolment_rev: None,
                    settings_sha256: &"0".repeat(64),
                    origin: ud_store::CardCheckOrigin::Assistant { session },
                    authored_by: ud_core::checker::Author::Assistant,
                },
                t0(),
            )
            .unwrap()
            .unwrap();
        app.store
            .finish_card_check(
                id,
                "{}",
                &ud_core::checker::CheckResult {
                    checker_version: ud_core::checker::CHECKER_VERSION.into(),
                    verdict: ud_core::checker::Verdict::Failed {
                        step: 1,
                        class: "format".into(),
                        reason: "a version-2 card needs [backup]".into(),
                    },
                    steps: vec![],
                },
                ud_store::OnPass::Nothing,
                draft,
                t0(),
            )
            .unwrap();
    }
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("Not tracked: a version-2 card needs [backup]"),
        "{html}"
    );
    assert!(html.contains("demo-local-demo-x"));
}

/// Review P133-C5: an answer holds for the host settings it was checked
/// under; after the host's enrolment changes, the row no longer says yes.
#[tokio::test]
async fn answer_dropped_when_host_settings_change() {
    let (app, _bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!((s, v["checker"].clone()), (200, json!("accepted")), "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Can be updated reliably: yes"), "{html}");
    // A new wrapper on the host: a new enrolment revision.
    let mut e = app
        .store
        .host_enrolment("demo-local")
        .unwrap()
        .unwrap()
        .enrolment;
    e.capability.wrapper.as_mut().unwrap().version = "2".into();
    e.capability.observed_at = t0() + chrono::Duration::seconds(60);
    app.store
        .record_host_enrolment_for(&e, &host_card(&app, "demo-local"))
        .unwrap();
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains("Can be updated reliably: yes"), "{html}");
    assert!(
        html.contains("Not checked for the current host settings"),
        "{html}"
    );
}

/// Review P134-C4: an answer holds for the host card's settings it ran
/// under. Editing the host through the real route, its destination and
/// then its login, drops the answer, and the checker refuses the host
/// until it is enrolled again.
#[tokio::test]
async fn host_edits_drop_answers_and_refuse_checks() {
    use ud_core::checker::Author;
    let (app, _bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    // demo-remote enrolled under its card, with an accepted card.
    let remote = host_card(&app, "demo-remote");
    let e = HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(format!("SHA256:{}", "A".repeat(43))),
        accounts: vec![EnrolledAccount {
            name: "deploy".into(),
            dedicated: true,
            login_key_id: "key-1".into(),
            user_manager: true,
        }],
        exploration_roots: vec!["/srv/demo".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            }),
            wrapper_trusted: true,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t0(),
            separation: None,
            separation_result: None,
        },
    };
    // Review P194-C1: the desk trusts this release, so the record may.
    app.store
        .trust_wrapper_release(
            &WrapperInstall {
                version: "1".into(),
                sha256: "a".repeat(64),
            },
            t0(),
        )
        .unwrap();
    let rev = app.store.record_host_enrolment_for(&e, &remote).unwrap();
    let card_text = "card_version = 2\nid = \"demo-remote-daemon\"\nname = \"Remote daemon\"\nkind = \"app\"\nhost = \"demo-remote\"\n\
[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-daemon\"\n\
[upstream]\nadapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"debian\"\nchannel = \"stable\"\n\
[update]\nkind = \"apt\"\npackages = [\"demo-daemon\"]\n[health]\n[backup]\n";
    let key = ud_core::checker::attempt_key("demo-remote", card_text);
    let sha = ud_core::checker::card_sha256(card_text);
    // An accepted run of the card under enrolment `rev` and the host card
    // `spec`; the first adds the record.
    let accept = |rev: i64, spec: &ud_core::hosts::HostSpec, add: bool, n: i64| {
        let settings = ud_core::enrolment::settings_sha256(spec);
        let at = t0() + chrono::Duration::minutes(n);
        let id = app
            .store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: "demo-remote",
                    record_id: "demo-remote-daemon",
                    item_key: &key,
                    card_sha256: &sha,
                    card: card_text,
                    enrolment_rev: Some(rev),
                    settings_sha256: &settings,
                    // The first adds the record; a later one is the
                    // scheduled re-check.
                    origin: if add {
                        ud_store::CardCheckOrigin::Owner
                    } else {
                        ud_store::CardCheckOrigin::Scheduled
                    },
                    authored_by: Author::Owner,
                },
                at,
            )
            .unwrap()
            .unwrap();
        app.store
            .finish_card_check(
                id,
                "{}",
                &accepted_result(),
                if add {
                    ud_store::OnPass::Add { record: card_text }
                } else {
                    ud_store::OnPass::Nothing
                },
                card_text,
                at,
            )
            .unwrap();
    };
    accept(rev, &remote, true, 0);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Can be updated reliably: yes"), "{html}");
    let edit = |user: &str, host: &str| {
        json!({
            "expected_rev": catalog_rev(&app),
            "id": "demo-remote",
            "name": "Demo remote",
            "transport": "ssh",
            "user": user,
            "host": host,
            "port": 22,
            "identity": "/srv/update-desk/ssh/demo-remote_ed25519",
        })
    };
    // Another destination.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        edit("deploy", "demo-remote2.example"),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains("Can be updated reliably: yes"), "{html}");
    assert!(
        html.contains("Not checked for the current host settings"),
        "{html}"
    );
    // Enrolled again under the new destination and checked again: the
    // answer is back, so the login edit below invalidates it on its own.
    let moved = host_card(&app, "demo-remote");
    let mut e2 = e.clone();
    e2.destination = Destination::Ssh {
        address: "demo-remote2.example".into(),
        port: 22,
    };
    let rev2 = app.store.record_host_enrolment_for(&e2, &moved).unwrap();
    assert!(rev2 > rev);
    accept(rev2, &moved, false, 1);
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(html.contains("Can be updated reliably: yes"), "{html}");
    // Another login.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/hosts",
        edit("deploy2", "demo-remote2.example"),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(!html.contains("Can be updated reliably: yes"), "{html}");
    assert!(
        html.contains("Not checked for the current host settings"),
        "{html}"
    );
    // The checker refuses the host until it is enrolled again.
    let body = json!({
        "expected_rev": catalog_rev(&app),
        "record": {
            "id": "demo-remote-daemon",
            "name": "Remote daemon (edited)",
            "kind": "app",
            "host": "demo-remote",
            "card_version": 2,
            "installed": { "template": "dpkg_version", "package": "demo-daemon" },
            "upstream": { "adapter": "apt_candidate", "package": "demo-daemon", "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": ["demo-daemon"] },
            "health": {},
            "backup": {},
        },
    });
    let (s, v) = api(&app, &c, &csrf, "/api/records", body).await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["error"], ud_store::HOST_SETTINGS_CHANGED, "{v}");
}

// --- PLAN Task 26: the *Can be updated reliably* verdict (DESIGN 14.3) ---

/// A complete accepted result for a non-container card, as the checker
/// writes it: a result without its whole structure is never read as Yes
/// (review P139-C1).
fn accepted_result() -> ud_core::checker::CheckResult {
    use ud_core::checker::{STEPS, StepOutcome, StepResult, SubCheck, Verdict, step7_checks};
    let steps = (1..=8u8)
        .map(|n| StepResult {
            step: n,
            name: STEPS[usize::from(n - 1)].into(),
            outcome: StepOutcome::Pass,
            checks: if n == 7 {
                step7_checks(false, true)
                    .into_iter()
                    .map(|name| SubCheck {
                        name: name.into(),
                        ok: true,
                        class: None,
                        reason: None,
                    })
                    .collect()
            } else {
                Vec::new()
            },
        })
        .collect();
    ud_core::checker::CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict: Verdict::Accepted,
        steps,
    }
}

/// The verdict line, what it means, and the list of checks behind it.
#[tokio::test]
async fn row_shows_reliability_verdict_with_its_checks() {
    let (app, _bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!((s, v["checker"].clone()), (200, json!("accepted")), "{v}");
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(
            "<div class=\"cap\">Can be updated reliably: yes (owner check, 2026-10-22 10:00 UTC). \
             Restore material: can be prepared.</div>"
        ),
        "{html}"
    );
    assert!(
        html.contains("Yes means the checker passed all 8 steps"),
        "{html}"
    );
    assert!(html.contains("Checks behind this answer"), "{html}");
    for n in 1..=8 {
        assert!(html.contains(&format!("Step {n}: ")), "step {n}: {html}");
    }
    assert!(
        html.contains("Step 7: update method fits the host: passed"),
        "{html}"
    );
    assert!(
        html.contains("restore material can be prepared: passed"),
        "{html}"
    );
    assert!(!html.contains("No Update control"), "{html}");
}

/// A No names its failed check, and the row says why it has no Update
/// control (DESIGN 14.3 *Selectable rows*).
#[tokio::test]
async fn no_row_names_failed_check_and_why_it_has_no_update_control() {
    // Not cached nor offered, and no dpkg-repack: monitor only, saved.
    let (app, _bin) = app_with(true, false).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(
        (s, v["checker"].clone()),
        (200, json!("monitor_only")),
        "{v}"
    );
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains(
            "<div class=\"cap\">Can be updated reliably: no; failed check: restore material \
             can be prepared (step 7): previous package version not downloadable"
        ),
        "{html}"
    );
    assert!(
        html.contains("No Update control: the desk has no way to undo this update"),
        "{html}"
    );
    assert!(
        html.contains("restore material can be prepared: not passed"),
        "{html}"
    );
    assert!(
        html.contains("Step 7: update method fits the host: not passed"),
        "{html}"
    );
    // The whole row's wording is the verdict's (review P139-C2).
    assert!(!html.contains("Can be updated reliably: yes"), "{html}");
    assert!(!html.contains("Monitor only:"), "{html}");
}

/// Review P139-C2: with the switch, an accepted run whose stored result
/// cannot be read, or does not have the checker's whole structure, never
/// reads as Yes, on the real Monitoring page.
#[tokio::test]
async fn unreadable_or_inconsistent_stored_result_is_no() {
    type Damage = fn(&mut serde_json::Value) -> Option<String>;
    let cases: [(&str, Damage); 5] = [
        ("unreadable", |_| Some("{\"not\": \"a result\"}".to_owned())),
        ("empty step 7 checks", |v| {
            v["steps"][6]["checks"] = json!([]);
            None
        }),
        ("missing restore sub-check", |v| {
            v["steps"][6]["checks"].as_array_mut().unwrap().pop();
            None
        }),
        ("duplicate step", |v| {
            let s = v["steps"].as_array_mut().unwrap();
            s[4] = s[3].clone();
            None
        }),
        // Review P140-C1: a passing sub-check that carries failure data.
        ("passing restore sub-check with a class and reason", |v| {
            let restore = v["steps"][6]["checks"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap();
            assert_eq!(restore["name"], "restore material can be prepared");
            assert_eq!(restore["ok"], true);
            restore["class"] = json!("restore_material");
            restore["reason"] = json!("monitor only: x");
            None
        }),
    ];
    for (what, damage) in cases {
        let (app, _bin) = app_with(true, true).await;
        let c = owner_client(&app).await;
        let (_, html) = page(&app, &c, "/monitoring").await;
        let csrf = csrf_of(&html);
        let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
        assert_eq!((s, v["checker"].clone()), (200, json!("accepted")), "{v}");
        let (_, html) = page(&app, &c, "/monitoring").await;
        assert!(html.contains("Can be updated reliably: yes"), "{what}");
        // The stored result, damaged on disk: finished runs are immutable
        // through the store, so the trigger goes first.
        let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        let mut stored: serde_json::Value =
            serde_json::from_str(run.result_json.as_deref().unwrap()).unwrap();
        let text = damage(&mut stored).unwrap_or_else(|| stored.to_string());
        let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
        raw.execute_batch("DROP TRIGGER card_checks_finished_once")
            .unwrap();
        raw.execute(
            "UPDATE card_checks SET result_json = ?1 WHERE id = ?2",
            rusqlite::params![text, run.id],
        )
        .unwrap();
        let (_, html) = page(&app, &c, "/monitoring").await;
        assert!(
            !html.contains("Can be updated reliably: yes"),
            "{what}: {html}"
        );
        assert!(
            html.contains("Can be updated reliably: no; the stored checker result cannot be read"),
            "{what}: {html}"
        );
        assert!(html.contains("No Update control"), "{what}");
        assert!(!html.contains("Checks behind this answer"), "{what}");
        assert!(
            !html.contains("Restore material: can be prepared"),
            "{what}"
        );
    }
}

/// Without the switch, the row is exactly as before PLAN Task 26.
#[tokio::test]
async fn row_text_unchanged_without_the_switch() {
    let (app, bin) = app_with(true, false).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let (s, _) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(s, 200);
    let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let when = run
        .finished_at
        .unwrap()
        .format("%Y-%m-%d %H:%M UTC")
        .to_string();
    let reason = run.reason.clone().unwrap();
    let restore = ud_core::checker::restore_answer(&run.result().unwrap())
        .cloned()
        .unwrap();
    assert!(!restore.ok);
    let dir = app.stop().await;
    let app = restart(
        dir,
        Options {
            pi_updates: false,
            transport: Some(Arc::new(LocalTransport)),
            env: Some(FixedEnv {
                path: bin.path().display().to_string(),
                lang: "C.UTF-8".into(),
                home: None,
            }),
            ..Options::default()
        },
    )
    .await;
    // The password set before the restart is still on.
    let c = client();
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    let (_, html) = page(&app, &c, "/monitoring").await;
    // As askama escapes text.
    let text = format!(
        "Monitor only: {reason} (owner check, {when}). Restore material: {}",
        restore.reason.unwrap()
    )
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
    .replace('\'', "&#x27;");
    let line = format!("<div class=\"cap\">{text}</div></td>");
    assert!(html.contains(&line), "{line}\n{html}");
    for added in [
        "Can be updated reliably: no",
        "No Update control",
        "Checks behind this answer",
        "class=\"verdict",
        "data-enroll-expected",
        "Expected host key fingerprint",
    ] {
        assert!(!html.contains(added), "{added}: {html}");
    }
}

/// Review P326-C4: the owner's card check reads the host under its lock's
/// epoch. Busy host: refused at once. An operation that takes the lock
/// while the card is checked: the check's evidence is abandoned and
/// nothing is saved, whether the checker accepted the card or failed it.
#[tokio::test]
async fn an_owner_check_overlapped_by_an_operation_saves_nothing() {
    let (app, bin) = app_with(true, true).await;
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let csrf = csrf_of(&html);
    let key = "demo-local/machine";
    // Busy: maintenance holds the host.
    assert!(
        app.store
            .begin_maintenance(key, chrono::Utc::now())
            .unwrap()
    );
    let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon")).await;
    assert_eq!(s, 422, "{v}");
    assert!(v["error"].as_str().unwrap().contains("busy"), "{v}");
    app.store.end_maintenance(key).unwrap();
    for failing in [false, true] {
        if failing {
            // An unreadable upstream fails step 3.
            script(bin.path(), "apt-cache", "exit 100\n");
        }
        let before = catalog_rev(&app);
        let store = app.store.clone();
        app.store.set_catalog_write_hook(Box::new(move || {
            assert!(store.begin_maintenance(key, chrono::Utc::now()).unwrap());
        }));
        let (s, v) = api(&app, &c, &csrf, "/api/records", card(&app, "Demo daemon x")).await;
        assert_eq!(s, 422, "{failing}: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("Another operation took the host"),
            "{failing}: {v}"
        );
        assert_eq!(catalog_rev(&app), before, "nothing saved");
        app.store.end_maintenance(key).unwrap();
    }
}
