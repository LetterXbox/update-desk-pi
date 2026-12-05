//! PLAN Task 27b: the owner's click on Update and its snapshot (DESIGN
//! 14.1). With `--pi-updates`, a version-2 card's Inventory row shows what
//! the click would fix and an Update form; the click compares the page
//! with the current state and writes the snapshot once per click id.
//! Without the switch nothing changes.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use common::*;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::json;
use ud_adapters::transport::{FixedEnv, LocalTransport};
use ud_core::clock::Clock;
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake apt host (as in `checker_edits.rs`): each `demo-*` package
/// (`demo-daemon` by default) is installed at 2.4.1-1 with 2.4.2-1 the
/// candidate. For the packages in `cached`, a repository still offers the
/// installed version, so restore material can be prepared; for the
/// others, the card is monitor only. PLAN Task 27b part 2 adds a second
/// package for several rows.
///
/// Review P200-C3: while a file `gate` is in `bin`, each `apt-cache` read
/// writes `started` there and waits for `release` (see [`Gate`]), so a
/// test can hold a real check in its upstream read. The gate is part of
/// the script from the start: rewriting a script under a running server
/// could race a fork (`ETXTBSY`).
fn apt_host_with(bin: &Path, cached: &[&str]) {
    script(
        bin,
        "dpkg-query",
        r#"for a; do last=$a; done
case "$1" in
--showformat=*) printf 'ii \t2.4.1-1\n' ;;
-W) shift 3; for p; do printf '%s\tinstall ok installed\t2.4.1-1\tamd64\n' "$p"; done ;;
-L) printf '/.\n/usr/sbin/%s\n' "$last" ;;
esac
"#,
    );
    script(
        bin,
        "apt-cache",
        &format!(
            r#"if [ -e '{dir}/gate' ]; then
  : > '{dir}/started'
  while [ ! -e '{dir}/release' ]; do /bin/sleep 0.02 2>/dev/null || :; done
fi
shift 2
for p; do
  printf '%s:\n  Installed: 2.4.1-1\n  Candidate: 2.4.2-1\n  Version table:\n     2.4.2-1 500\n        500 https://deb.example/debian stable/main amd64 Packages\n *** 2.4.1-1 500\n' "$p"
  case " {} " in *" $p "*) printf '        500 https://deb.example/debian stable/main amd64 Packages\n' ;; esac
  printf '        100 /var/lib/dpkg/status\n'
done
"#,
            cached.join(" "),
            dir = bin.display(),
        ),
    );
    script(
        bin,
        "dpkg",
        r#"for a; do last=$a; done
case "$last" in demo-*) ;; *) last=demo-daemon ;; esac
printf 'missing     /usr/sbin/%s\n' "$last"
"#,
    );
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).ok();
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

fn enrolment(roots: &[&str]) -> HostEnrolment {
    HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts: vec![EnrolledAccount {
            name: "update-desk".into(),
            dedicated: true,
            login_key_id: "key-1".into(),
            user_manager: true,
        }],
        exploration_roots: roots.iter().map(|r| (*r).to_owned()).collect(),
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
    }
}

fn enrol(app: &App, roots: &[&str]) {
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let host = cat.host("demo-local").unwrap().clone();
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
        .record_host_enrolment_for(&enrolment(roots), &host)
        .unwrap();
}

/// A version-2 card for apt package `id`, with the record id `id`.
fn card_for(app: &App, id: &str, name: &str) -> serde_json::Value {
    json!({
        "expected_rev": catalog_rev(app),
        "record": {
            "id": id,
            "name": name,
            "kind": "app",
            "host": "demo-local",
            "card_version": 2,
            "installed": { "template": "dpkg_version", "package": id },
            "upstream": { "adapter": "apt_candidate", "package": id, "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": [id] },
            "health": {},
            "backup": {},
        },
    })
}

fn options(pi_updates: bool, bin: &Path) -> Options {
    Options {
        pi_updates,
        transport: Some(Arc::new(LocalTransport)),
        env: Some(FixedEnv {
            path: bin.display().to_string(),
            lang: "C.UTF-8".into(),
            home: None,
        }),
        ..Options::default()
    }
}

/// An app with the switch, the host enrolled, the version-2 card saved by
/// the checker and the scope saved with it; an owner client and its CSRF
/// token.
async fn ready(cached: bool) -> (App, tempfile::TempDir, reqwest::Client, String) {
    ready_as(cached, true).await
}

/// [`ready`], with the owner password on or, as by default, off.
async fn ready_as(
    cached: bool,
    password: bool,
) -> (App, tempfile::TempDir, reqwest::Client, String) {
    ready_with(&[("demo-daemon", "Demo daemon", cached)], password).await
}

/// [`ready`] with several cards (PLAN Task 27b part 2): each `(id, name,
/// cached)` is an apt package on the host and its version-2 card, saved by
/// the checker (accepted when `cached`, monitor only otherwise), all before
/// the scope is saved.
async fn ready_with(
    cards: &[(&str, &str, bool)],
    password: bool,
) -> (App, tempfile::TempDir, reqwest::Client, String) {
    ready_with_timeout(cards, password, None).await
}

/// [`ready_with`], each probe command given `probe_timeout` instead of
/// the default 5 seconds.
async fn ready_with_timeout(
    cards: &[(&str, &str, bool)],
    password: bool,
    probe_timeout: Option<std::time::Duration>,
) -> (App, tempfile::TempDir, reqwest::Client, String) {
    let bin = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let cached: Vec<&str> = cards
        .iter()
        .filter(|(_, _, c)| *c)
        .map(|(id, _, _)| *id)
        .collect();
    apt_host_with(bin.path(), &cached);
    let app = start(Options {
        probe_timeout,
        ..options(true, bin.path())
    })
    .await;
    enrol(&app, &["/srv/demo"]);
    // Cards are saved with a password: without one the desk is for viewing
    // (owner decision 52).
    let c = owner_client(&app).await;
    let (_, html) = page(&app, &c, "/monitoring").await;
    let mut csrf = csrf_of(&html);
    for (id, name, cached) in cards {
        let (s, v) = api(&app, &c, &csrf, "/api/records", card_for(&app, id, name)).await;
        let want = if *cached { "accepted" } else { "monitor_only" };
        assert_eq!((s, v["checker"].clone()), (200, json!(want)), "{id}: {v}");
    }
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let rev = app.store.scope().unwrap().rev;
    app.store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            rev,
        )
        .unwrap();
    origins_read(&app, &cached);
    let c = if password {
        c
    } else {
        // `update-desk auth reset`: back to no password.
        app.store.reset_password().unwrap();
        let c = open_client(&app).await;
        csrf = csrf_of(&page(&app, &c, "/").await.1);
        c
    };
    (app, bin, c, csrf)
}

/// The origin of `package`'s candidate 2.4.2-1 from a synthetic
/// established source.
fn demo_origin(package: &str) -> serde_json::Value {
    json!({
        "package": package,
        "version": "2.4.2-1",
        "index": {
            "repo_uri": "copy:/srv/demo/repo/",
            "base_uri": "copy:/srv/demo/repo/dists/stable/",
            "meta_key": "main/binary-amd64/Packages",
            "suite": "stable",
            "sourcesentry": "/etc/apt/sources.list.d/demo.sources:1",
        },
        "packages": { "sha256": "a".repeat(64), "size": 471 },
        "stanza_sha256": "b".repeat(64),
        "signer": {
            "policy": "source_keyring",
            "keyring": [{ "path": "/usr/share/keyrings/demo.pgp", "sha256": "c".repeat(64) }],
        },
        "verified": ["9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C"],
        "release": { "date": 1, "sha256": "d".repeat(64) },
    })
}

/// PLAN Task 33 Batch 1: the owner's Re-check through the host's wrapper,
/// as this fixture's host has none: for each record of `ids`, its latest
/// check stored again as a re-check whose host facts hold the wrapper's
/// plan, the candidate 2.4.2-1 from a synthetic established source. The
/// row then offers Update as before the origin gate.
fn origins_read(app: &App, ids: &[&str]) {
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    for id in ids {
        let last = app.store.latest_card_check(id).unwrap().unwrap();
        let mut input: ud_core::checker::CheckInput =
            serde_json::from_str(last.input_json.as_deref().unwrap()).unwrap();
        let stored: ud_core::checker::CheckResult =
            serde_json::from_str(last.result_json.as_deref().unwrap()).unwrap();
        let origin: ud_core::click::AptOrigin = serde_json::from_value(demo_origin(id)).unwrap();
        // Review P320-C6: the refresh before the plan, as the wrapper would
        // run it under the host's maintenance.
        input.evidence.host.as_mut().unwrap().apt_refresh = Some(Ok(()));
        input.evidence.host.as_mut().unwrap().apt_plan = Some(ud_core::checker::AptPlanFact {
            effect_set: Vec::new(),
            origins: vec![origin],
        });
        // Judged again on what the refresh and the plan would read; a
        // stored answer that already passed keeps its own result.
        let result = if stored.verdict.passed() {
            stored
        } else {
            ud_core::checker::evaluate(&input, &ud_core::templates::ProbeRegistry::builtin())
        };
        let r = cat.record(id).unwrap();
        let text = r.to_toml();
        let at = app.clock.now_utc();
        let run = app
            .store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: &r.host,
                    record_id: id,
                    item_key: &last.item_key,
                    card_sha256: last.card_sha256.as_deref().unwrap(),
                    card: &text,
                    enrolment_rev: last.enrolment_rev,
                    settings_sha256: last.settings_sha256.as_deref().unwrap(),
                    origin: ud_store::CardCheckOrigin::Scheduled,
                    authored_by: ud_core::checker::Author::Owner,
                },
                at,
            )
            .unwrap()
            .unwrap();
        app.store
            .finish_card_check(
                run,
                &serde_json::to_string(&input).unwrap(),
                &result,
                ud_store::OnPass::Nothing,
                &text,
                at,
            )
            .unwrap();
    }
}

/// PLAN Task 33 item 6: the latest check of `id` stored again as a
/// scheduled re-check whose installed read was refused before it was sent,
/// with `class`, as the checker records it.
fn refused_read(app: &App, id: &str, class: &str) {
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let last = app.store.latest_card_check(id).unwrap().unwrap();
    let mut input: ud_core::checker::CheckInput =
        serde_json::from_str(last.input_json.as_deref().unwrap()).unwrap();
    let read = input.evidence.installed.as_mut().unwrap();
    read.output.clear();
    read.program = None;
    read.outcome = ud_core::checker::InstalledOutcome::Failed {
        class: class.into(),
    };
    let result = ud_core::checker::evaluate(&input, &ud_core::templates::ProbeRegistry::builtin());
    let r = cat.record(id).unwrap();
    let text = r.to_toml();
    let at = app.clock.now_utc();
    let run = app
        .store
        .claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id: id,
                item_key: &last.item_key,
                card_sha256: last.card_sha256.as_deref().unwrap(),
                card: &text,
                enrolment_rev: last.enrolment_rev,
                settings_sha256: last.settings_sha256.as_deref().unwrap(),
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: ud_core::checker::Author::Owner,
            },
            at,
        )
        .unwrap()
        .unwrap();
    app.store
        .finish_card_check(
            run,
            &serde_json::to_string(&input).unwrap(),
            &result,
            ud_store::OnPass::Nothing,
            &text,
            at,
        )
        .unwrap();
}

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The Update form on the page, as a browser would submit it.
fn update_form(html: &str) -> Option<String> {
    let start = html.find(r#"<form method="post" action="/updates""#)?;
    let form = &html[start..start + html[start..].find("</form>")?];
    let mut fields = Vec::new();
    let mut rest = form;
    while let Some(i) = rest.find(r#"<input type="hidden" name=""#) {
        rest = &rest[i + r#"<input type="hidden" name=""#.len()..];
        let name = &rest[..rest.find('"').unwrap()];
        let v = &rest[rest.find(r#"value=""#).unwrap() + r#"value=""#.len()..];
        let value = &v[..v.find('"').unwrap()];
        fields.push(format!("{name}={value}"));
    }
    Some(fields.join("&"))
}

async fn post_form(
    app: &App,
    c: &reqwest::Client,
    headers: HeaderMap,
    body: &str,
) -> (u16, String, String) {
    let r = c
        .post(format!("{}/updates", app.base))
        .headers(headers)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body.to_owned())
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let location = r
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    (status, location, r.text().await.unwrap())
}

/// Moves the clock on by `hours`, visiting a page every 6 hours so the
/// owner's session stays in use (sessions end after 12 idle hours).
async fn age(app: &App, c: &reqwest::Client, hours: u64) {
    let mut left = hours;
    while left > 0 {
        let step = left.min(6);
        app.clock
            .advance(std::time::Duration::from_secs(step * 3600));
        let (s, _) = page(app, c, "/").await;
        assert_eq!(s, 200);
        left -= step;
    }
}

fn no_click_written(app: &App) {
    assert!(app.store.click_batches().unwrap().is_empty());
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    let n: i64 = raw
        .query_row(
            "SELECT (SELECT count(*) FROM click_batches) + (SELECT count(*) FROM click_items)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "nothing written");
}

/// The row shows DESIGN 14.1 item 2's facts and an Update form; the click
/// writes one snapshot, and the same click again returns the same batch.
#[tokio::test]
async fn same_click_id_returns_same_batch() {
    let (app, _bin, c, _) = ready(true).await;
    let (_, html) = page(&app, &c, "/").await;
    for fact in [
        "On demo-local as update-desk; root actions through the host&#39;s wrapper.",
        "Update method: apt package demo-daemon.",
        "A restore would put back the previous package files.",
        "Installed version read less than a minute ago; upstream version read less than a \
         minute ago.",
        "Update to 2.4.2-1",
        "→ 2.4.2-1",
        "dpkg_version · apt_candidate · channel stable",
        "Update available",
    ] {
        assert!(html.contains(fact), "{fact}: {html}");
    }
    let form = update_form(&html).expect("an Update form");
    assert!(form.contains("record=demo-daemon"), "{form}");
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
    assert!(location.starts_with("/batches/u-"), "{location}");
    let batch_id = location.trim_start_matches("/batches/").to_owned();
    // The same click again: the same batch, nothing new written.
    let (s, again, _) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!((s, again.as_str()), (303, location.as_str()));
    let batches = app.store.click_batches().unwrap();
    assert_eq!(batches.len(), 1);
    // What the click fixed: the card, the observations on screen, the
    // enrolment, and the key computed from the card.
    let snap = app.store.click_snapshot(&batch_id).unwrap().unwrap();
    assert_eq!(snap.items.len(), 1);
    let item = &snap.items[0];
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-daemon").unwrap();
    assert_eq!(
        item.item_key,
        r.machine.as_ref().unwrap().identity("demo-local").key()
    );
    assert_eq!(
        (
            item.installed.version.as_str(),
            item.target_version.as_str()
        ),
        ("2.4.1-1", "2.4.2-1")
    );
    assert_eq!(
        (item.account.as_str(), item.login_key_id.as_str()),
        ("update-desk", "key-1")
    );
    let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    assert_eq!(
        (
            Some(item.installed.observation),
            Some(item.upstream.observation)
        ),
        (run.installed_obs, run.upstream_obs)
    );
    // The batch page: every item pending.
    let (s, html) = page(&app, &c, &location).await;
    assert_eq!(s, 200);
    assert!(html.contains("pending"), "{html}");
    assert!(html.contains("2.4.2-1"), "{html}");
    let (_, html) = page(&app, &c, "/batches").await;
    assert!(html.contains("Update clicks"), "{html}");
    assert!(html.contains(&batch_id), "{html}");
    // A page rendered again carries a new click id: a second click there
    // is a second batch (each is checked again before it runs).
    let (_, html) = page(&app, &c, "/").await;
    let form2 = update_form(&html).unwrap();
    assert_ne!(form, form2);
    let (s, other, _) = post_form(&app, &c, same_origin(&app), &form2).await;
    assert_eq!(s, 303);
    assert_ne!(other, location);
    assert_eq!(app.store.click_batches().unwrap().len(), 2);
}

/// What the page showed is compared with the current state: a newer
/// check, a card edit, a new enrolment revision or evidence that aged out
/// each refuse the whole click, and nothing is written.
#[tokio::test]
async fn stale_page_click_refused_nothing_written() {
    type Change = for<'a> fn(
        &'a App,
        &'a reqwest::Client,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>;
    let changes: [(&str, &str, Change); 4] = [
        (
            "a newer check",
            "A newer check recorded other observations.",
            |app, _| {
                Box::pin(async move {
                    use ud_sched::CheckStarter;
                    let before = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
                    ud_web::ScheduledChecks(app.state.clone())
                        .start(ud_core::evidence::CheckOrigin::Scheduled)
                        .await
                        .unwrap();
                    for _ in 0..500 {
                        let l = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
                        if l.id != before.id {
                            return;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    panic!("no re-check");
                })
            },
        ),
        ("a card edit", "Its card changed.", |app, _| {
            Box::pin(async move {
                let mut cat = app.store.current_catalog().unwrap().unwrap().1;
                let mut src = cat.to_sources();
                let i = cat
                    .records()
                    .iter()
                    .position(|r| r.id == "demo-daemon")
                    .unwrap();
                src.records[i] = src.records[i].replace("Demo daemon", "Demo daemon 2");
                cat = ud_core::catalog::Catalog::from_sources(
                    &src,
                    &ud_core::templates::ProbeRegistry::builtin(),
                )
                .unwrap();
                app.store
                    .save_catalog(&cat, ud_store::Actor::Owner, catalog_rev(app))
                    .unwrap();
            })
        }),
        (
            "a new enrolment revision",
            "The host&#39;s enrolment changed.",
            |app, _| {
                Box::pin(async move {
                    enrol(app, &["/srv/demo", "/srv/other"]);
                })
            },
        ),
        ("evidence aged out", "older than 24 hours", |app, c| {
            Box::pin(age(app, c, 25))
        }),
    ];
    for (what, why, change) in changes {
        let (app, _bin, c, _) = ready(true).await;
        let (_, html) = page(&app, &c, "/").await;
        let form = update_form(&html).expect("an Update form");
        change(&app, &c).await;
        let (s, _, body) = post_form(&app, &c, same_origin(&app), &form).await;
        assert_eq!(s, 409, "{what}: {body}");
        assert!(body.contains("This page is out of date"), "{what}: {body}");
        assert!(body.contains(why), "{what}: {body}");
        no_click_written(&app);
    }
}

/// The click needs the session's CSRF token and a matching `Origin`; it
/// needs no password confirmation (DESIGN 13, item 31).
#[tokio::test]
async fn click_without_csrf_or_origin_refused() {
    let (app, _bin, c, _) = ready(true).await;
    let (_, html) = page(&app, &c, "/").await;
    let form = update_form(&html).unwrap();
    let without_csrf: String = form
        .split('&')
        .filter(|f| !f.starts_with("csrf="))
        .collect::<Vec<_>>()
        .join("&");
    let mut other_csrf = form.clone();
    let token = csrf_of(&html);
    other_csrf = other_csrf.replace(
        &format!("csrf={token}"),
        &format!("csrf={}", "0".repeat(64)),
    );
    let mut no_origin = HeaderMap::new();
    no_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    let mut cross = same_origin(&app);
    cross.insert("origin", HeaderValue::from_static("http://other.example"));
    let mut cross_site = same_origin(&app);
    cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    for (what, headers, body) in [
        ("no token", same_origin(&app), without_csrf.as_str()),
        ("another token", same_origin(&app), other_csrf.as_str()),
        ("no Origin", no_origin, form.as_str()),
        ("another Origin", cross, form.as_str()),
        ("cross-site", cross_site, form.as_str()),
    ] {
        let (s, _, body) = post_form(&app, &c, headers, body).await;
        assert_eq!(s, 403, "{what}: {body}");
    }
    // Another browser without the owner's session.
    let stranger = client();
    let (s, _, _) = post_form(&app, &stranger, same_origin(&app), &form).await;
    assert_eq!(s, 403);
    no_click_written(&app);
    // The click itself needs nothing more: the password was entered long
    // ago, and the session alone is enough.
    app.clock.advance(std::time::Duration::from_secs(20 * 60));
    let (s, _, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
}

/// Without the switch nothing changes: no Update form, no route, no click
/// batches, and the checker runs' own check rows are not the last check.
#[tokio::test]
async fn update_control_absent_without_switch() {
    let (app, bin, c, _) = ready(true).await;
    let (_, html) = page(&app, &c, "/").await;
    let form = update_form(&html).unwrap();
    let dir = app.stop().await;
    let app = restart(dir, options(false, bin.path())).await;
    let c = client();
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    for marker in [
        "update-facts",
        "Update to",
        "Update available",
        "data-recheck",
    ] {
        assert!(!html.contains(marker), "{marker}: {html}");
    }
    // The version-2 row reads as it did before the switch existed.
    assert!(html.contains("No checker yet"), "{html}");
    // The checker run's own check row is not a check of the inventory.
    assert!(html.contains("No check has run yet"), "{html}");
    let token = csrf_of(&html);
    let form = form
        .split('&')
        .map(|f| {
            if f.starts_with("csrf=") {
                format!("csrf={token}")
            } else {
                f.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    let (s, _, _) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 404);
    no_click_written(&app);
    let (_, html) = page(&app, &c, "/batches").await;
    assert!(!html.contains("Update clicks"), "{html}");
}

/// A row the desk cannot undo shows why, with no Update control.
#[tokio::test]
async fn monitor_only_row_shows_reason_and_no_control() {
    let (app, _bin, c, _) = ready(false).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    assert!(
        html.contains(
            "Can be updated reliably: no; failed check: restore material can be prepared"
        ),
        "{html}"
    );
    assert!(
        html.contains("No Update control: the desk has no way to undo this update"),
        "{html}"
    );
    // The facts are still shown.
    assert!(
        html.contains("A restore would put back the previous package files."),
        "{html}"
    );
    assert!(!html.contains("Update to"), "{html}");
    // Re-check is for evidence, not for a row that cannot be updated.
    assert!(!html.contains("data-recheck"), "{html}");
}

/// Evidence older than the approval window offers Re-check instead of
/// Update (DESIGN 14.1 item 2, as 4.3 gate 1).
#[tokio::test]
async fn stale_evidence_offers_recheck() {
    let (app, _bin, c, _) = ready(true).await;
    age(&app, &c, 25).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    assert!(
        html.contains("The evidence is older than 24 hours."),
        "{html}"
    );
    assert!(html.contains("data-recheck"), "{html}");
    assert!(html.contains("Can&#39;t verify"), "{html}");
}

/// With the switch, **Run check now** (and so a row's Re-check) re-checks
/// the version-2 cards as the scheduled check does, and the row then
/// offers Update again on fresh evidence.
#[tokio::test]
async fn run_check_now_rechecks_cards_with_the_switch() {
    let (app, _bin, c, csrf) = ready(true).await;
    age(&app, &c, 25).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    let before = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let (s, v) = api(&app, &c, &csrf, "/api/checks/run", json!({})).await;
    assert_eq!(s, 202, "{v}");
    let mut after = None;
    for _ in 0..500 {
        let l = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        if l.id != before.id {
            after = Some(l);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let after = after.expect("a re-check");
    assert_eq!(after.origin, "scheduled");
    assert!(after.installed_obs.is_some() && after.upstream_obs.is_some());
    // Review P320-C6: the scheduled re-check refreshes apt's lists under
    // the host's maintenance first; this fixture's host has no wrapper to
    // answer, so the refresh fails and the row says so rather than offer
    // the cached candidate. Once the refresh and the plan read (the test
    // stores what they would read), the row offers Update again.
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    assert!(html.contains("refresh failed"), "{html}");
    origins_read(&app, &["demo-daemon"]);
    let after = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let (_, html) = page(&app, &c, "/").await;
    let form = update_form(&html).expect("Update again on fresh evidence");
    assert!(
        form.contains(&format!("installed_obs={}", after.installed_obs.unwrap())),
        "{form}"
    );
}

/// Audit A-H1 (owner decision 52): without a password a client that is
/// not a browser, as Pi's `curl` from a host would be, gets a session by
/// `GET`, reads the CSRF token and the Update form, and sends the desk's
/// own `Origin` with no Fetch Metadata. The click is still refused, class
/// `password_required`, and nothing is written. With a password, set with
/// the startup output's setup code, the same click goes through.
#[tokio::test]
async fn click_without_a_password_refused_for_a_non_browser_client() {
    let (app, _bin, _, _) = ready_as(true, false).await;
    // No cookie store of a browser, no `Sec-Fetch-*`: a plain HTTP client
    // carrying the cookie by hand.
    let plain = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = plain.get(format!("{}/", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let cookie = r
        .headers()
        .get("set-cookie")
        .expect("a session by GET")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let html = r.text().await.unwrap();
    let form = update_form(&html).expect("the form is on the page");
    let mut forged = HeaderMap::new();
    forged.insert("origin", HeaderValue::from_str(&app.origin).unwrap());
    forged.insert("cookie", HeaderValue::from_str(&cookie).unwrap());
    let r = plain
        .post(format!("{}/updates", app.base))
        .headers(forged.clone())
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(
        r.headers()
            .get(ud_web::REFUSAL_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some("password_required")
    );
    assert!(r.text().await.unwrap().contains("setup code"));
    no_click_written(&app);
    // Nor can it set the first password without the setup code.
    let r = plain
        .post(format!("{}/api/auth/password", app.base))
        .headers(forged)
        .header("x-ud-csrf", csrf_of(&html))
        .header(CONTENT_TYPE, "application/json")
        .body(json!({ "password": PASSWORD, "confirm": PASSWORD }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(!app.store.owner_exists().unwrap());
    // The owner, with the setup code, turns the password on; then the
    // click needs its CSRF token and `Origin`, and nothing more.
    let c = open_client(&app).await;
    let r = set_password(&app, &c, PASSWORD, PASSWORD).await;
    assert_eq!(r.status(), 200);
    let (_, html) = page(&app, &c, "/").await;
    let form = update_form(&html).expect("an Update form");
    let mut no_origin = HeaderMap::new();
    no_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    let (s, _, _) = post_form(&app, &c, no_origin, &form).await;
    assert_eq!(s, 403);
    no_click_written(&app);
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
    assert!(location.starts_with("/batches/u-"), "{location}");
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
}

/// Review P195-C1: a click id that made a batch is bound to what it
/// requested. The same form again goes to its batch; the id with other
/// observations is refused (409), and nothing is written.
#[tokio::test]
async fn click_id_with_another_request_refused() {
    let (app, _bin, c, _) = ready(true).await;
    let (_, html) = page(&app, &c, "/").await;
    let form = update_form(&html).expect("an Update form");
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
    let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let obs = run.installed_obs.unwrap();
    let other = form.replace(
        &format!("installed_obs={obs}"),
        &format!("installed_obs={}", obs + 1),
    );
    assert_ne!(other, form);
    let (s, _, body) = post_form(&app, &c, same_origin(&app), &other).await;
    assert_eq!(s, 409, "{body}");
    assert!(
        body.contains("This click id was already used for a different request."),
        "{body}"
    );
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
    let (s, again, _) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!((s, again.as_str()), (303, location.as_str()));
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
}

/// Review P195-C3: when an accepted card's scheduled re-check cannot read
/// the upstream, the checker's own Failed verdict makes the row offer
/// Re-check, not *no Update control*.
#[tokio::test]
async fn failed_upstream_read_offers_recheck() {
    let (app, bin, c, csrf) = ready(true).await;
    script(bin.path(), "apt-cache", "exit 100\n");
    let before = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let (s, v) = api(&app, &c, &csrf, "/api/checks/run", json!({})).await;
    assert_eq!(s, 202, "{v}");
    let mut after = None;
    for _ in 0..500 {
        let l = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        if l.id != before.id && l.state != "running" {
            after = Some(l);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let after = after.expect("a re-check");
    assert_eq!(after.state, "failed", "{:?}", after.result_json);
    let (_, html) = page(&app, &c, "/").await;
    assert!(update_form(&html).is_none(), "{html}");
    assert!(
        html.contains("Can be updated reliably: no; failed check: upstream is real (step 3)"),
        "{html}"
    );
    assert!(
        html.contains("Re-check reads the evidence again."),
        "{html}"
    );
    assert!(html.contains("data-recheck"), "{html}");
    assert!(html.contains("Can&#39;t verify"), "{html}");
    // Review P197-C2: Monitoring explains the same No by its evidence,
    // not by the update method.
    let (_, html) = page(&app, &c, "/monitoring").await;
    assert!(
        html.contains("Can be updated reliably: no; failed check: upstream is real (step 3)"),
        "{html}"
    );
    assert!(
        html.contains("this check could not establish usable evidence"),
        "{html}"
    );
    assert!(
        html.contains("Re-check on the Inventory reads the evidence again."),
        "{html}"
    );
    assert!(
        !html.contains("has no way to perform this update"),
        "{html}"
    );
    assert!(!html.contains("the reason is the update method"), "{html}");
}

// --- PLAN Task 27b part 2: a selection of rows, and a row's Re-check -------

/// Two accepted cards on the host: `demo-daemon` and `demo-agent`.
async fn ready_two() -> (App, tempfile::TempDir, reqwest::Client, String) {
    ready_with(
        &[
            ("demo-daemon", "Demo daemon", true),
            ("demo-agent", "Demo agent", true),
        ],
        true,
    )
    .await
}

/// Each row's checkbox in the selection form: its value, in page order.
fn selection_boxes(html: &str) -> Vec<String> {
    let marker = r#"<input type="checkbox" name="item" value=""#;
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find(marker) {
        rest = &rest[i + marker.len()..];
        let tag = &rest[..rest.find('>').unwrap()];
        assert!(tag.contains(r#"form="update-selection""#), "{tag}");
        out.push(rest[..rest.find('"').unwrap()].to_owned());
    }
    out
}

/// The record id a checkbox value names: its last field.
fn boxed_record(value: &str) -> &str {
    value.splitn(5, '.').nth(4).unwrap()
}

/// The selection form's own fields, then the rows in `ticked` (by record
/// id) in page order, as a browser submits the form.
fn selection_form(html: &str, ticked: &[&str]) -> String {
    let start = html
        .find(r#"<form id="update-selection" method="post" action="/updates""#)
        .expect("a selection form");
    let form = &html[start..start + html[start..].find("</form>").unwrap()];
    let mut fields = Vec::new();
    let mut rest = form;
    while let Some(i) = rest.find(r#"<input type="hidden" name=""#) {
        rest = &rest[i + r#"<input type="hidden" name=""#.len()..];
        let name = &rest[..rest.find('"').unwrap()];
        let v = &rest[rest.find(r#"value=""#).unwrap() + r#"value=""#.len()..];
        fields.push(format!("{name}={}", &v[..v.find('"').unwrap()]));
    }
    for b in selection_boxes(html) {
        if ticked.contains(&boxed_record(&b)) {
            fields.push(format!("item={b}"));
        }
    }
    fields.join("&")
}

/// DESIGN 14.1 item 1: several ticked rows are one click, under the
/// selection form's click id, and make one batch with every item, in the
/// page's order. No further prompt is asked.
#[tokio::test]
async fn selected_rows_make_one_batch_with_all_items() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let boxes = selection_boxes(&html);
    let order: Vec<&str> = boxes.iter().map(|b| boxed_record(b)).collect();
    assert_eq!(order.len(), 2, "{html}");
    assert!(order.contains(&"demo-daemon") && order.contains(&"demo-agent"));
    assert!(html.contains(r#"data-max="100""#), "{html}");
    assert!(html.contains("Update selected"), "{html}");
    // Each row keeps its own Update form too.
    assert_eq!(
        html.matches(r#"<form method="post" action="/updates""#)
            .count(),
        2
    );
    let form = selection_form(&html, &["demo-daemon", "demo-agent"]);
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
    assert!(location.starts_with("/batches/u-"), "{location}");
    let batches = app.store.click_batches().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].2, 2);
    let snap = app
        .store
        .click_snapshot(location.trim_start_matches("/batches/"))
        .unwrap()
        .unwrap();
    let items: Vec<&str> = snap.items.iter().map(|i| i.record_id.as_str()).collect();
    assert_eq!(items, order);
    for (i, id) in snap.items.iter().zip(&order) {
        let run = app.store.latest_card_check(id).unwrap().unwrap();
        assert_eq!(
            (Some(i.installed.observation), Some(i.upstream.observation)),
            (run.installed_obs, run.upstream_obs),
            "{id}"
        );
        assert_eq!(i.target_version, "2.4.2-1");
    }
    let (_, html) = page(&app, &c, &location).await;
    assert!(
        html.contains("Demo daemon") && html.contains("Demo agent"),
        "{html}"
    );
}

/// The same selection submitted again returns its batch, and writes
/// nothing.
#[tokio::test]
async fn same_selection_retried_returns_the_batch() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let form = selection_form(&html, &["demo-daemon", "demo-agent"]);
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 303, "{body}");
    let (s, again, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!((s, again.as_str()), (303, location.as_str()), "{body}");
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
}

/// Review P195-C1 for a selection: the selection's click id with other
/// ticked rows is refused (409), and nothing is written.
#[tokio::test]
async fn reused_click_id_with_another_selection_refused() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let both = selection_form(&html, &["demo-daemon", "demo-agent"]);
    let one = selection_form(&html, &["demo-daemon"]);
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &one).await;
    assert_eq!(s, 303, "{body}");
    let (s, _, body) = post_form(&app, &c, same_origin(&app), &both).await;
    assert_eq!(s, 409, "{body}");
    assert!(
        body.contains("This click id was already used for a different request."),
        "{body}"
    );
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
    // The first selection again still returns its batch.
    let (s, again, _) = post_form(&app, &c, same_origin(&app), &one).await;
    assert_eq!((s, again.as_str()), (303, location.as_str()));
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
}

/// One stale item among the ticked rows refuses the whole click with
/// *This page is out of date*, naming it, and nothing is written.
#[tokio::test]
async fn one_stale_item_refuses_the_whole_selection() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let form = selection_form(&html, &["demo-daemon", "demo-agent"]);
    // demo-agent's card is edited after the page was rendered.
    let cat = app.store.current_catalog().unwrap().unwrap().1;
    let mut src = cat.to_sources();
    let i = cat
        .records()
        .iter()
        .position(|r| r.id == "demo-agent")
        .unwrap();
    src.records[i] = src.records[i].replace("Demo agent", "Demo agent 2");
    let cat = ud_core::catalog::Catalog::from_sources(
        &src,
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    app.store
        .save_catalog(&cat, ud_store::Actor::Owner, catalog_rev(&app))
        .unwrap();
    let (s, _, body) = post_form(&app, &c, same_origin(&app), &form).await;
    assert_eq!(s, 409, "{body}");
    assert!(body.contains("This page is out of date"), "{body}");
    assert!(body.contains("demo-agent: Its card changed."), "{body}");
    no_click_written(&app);
}

/// A row without an Update control has no box to tick, and a forged form
/// naming it, alone or with a row that offers Update, is refused with
/// nothing written: the store decides each item again.
#[tokio::test]
async fn row_without_update_cannot_be_selected_even_forged() {
    let (app, _bin, c, _) = ready_with(
        &[
            ("demo-daemon", "Demo daemon", true),
            ("demo-agent", "Demo agent", false),
        ],
        true,
    )
    .await;
    let (_, html) = page(&app, &c, "/").await;
    let boxes = selection_boxes(&html);
    assert_eq!(
        boxes.iter().map(|b| boxed_record(b)).collect::<Vec<_>>(),
        ["demo-daemon"]
    );
    assert!(
        html.contains(
            r#"<input type="checkbox" aria-label="Demo agent has no Update control" disabled>"#
        ),
        "{html}"
    );
    // What a forged box for demo-agent would carry: its current card,
    // enrolment and observations.
    let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
    let r = cat.record("demo-agent").unwrap();
    let run = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    let enrolment_rev = app.store.host_enrolment("demo-local").unwrap().unwrap().rev;
    let (inst, up) = (run.installed_obs.unwrap(), run.upstream_obs.unwrap());
    let sha = ud_core::click::card_sha256(r);
    let forged = format!("item={enrolment_rev}.{inst}.{up}.{sha}.demo-agent");
    let only_daemon = selection_form(&html, &["demo-daemon"]);
    let mixed = format!("{only_daemon}&{forged}");
    let alone = format!("{}&{forged}", selection_form(&html, &[]));
    let row = format!(
        "csrf={}&click_id={}&record=demo-agent&catalog_rev={rev}&card_sha256={sha}&\
         enrolment_rev={enrolment_rev}&installed_obs={inst}&upstream_obs={up}",
        csrf_of(&html),
        "f".repeat(32)
    );
    for (what, body) in [("mixed", &mixed), ("alone", &alone), ("row form", &row)] {
        let (s, _, text) = post_form(&app, &c, same_origin(&app), body).await;
        assert_eq!(s, 409, "{what}: {text}");
        assert!(text.contains("This page is out of date"), "{what}: {text}");
        assert!(text.contains("demo-agent:"), "{what}: {text}");
        no_click_written(&app);
    }
    // The row that offers Update alone is accepted.
    let (s, _, text) = post_form(&app, &c, same_origin(&app), &only_daemon).await;
    assert_eq!(s, 303, "{text}");
}

/// One click selects at most `MAX_SELECTED` rows: more is refused (422)
/// before the store, and a full selection at a conservative synthetic
/// bound still passes the guard's form limit to reach the store: the
/// largest numbers and 128-character ids, about twice the 63 characters
/// a catalog record id may have (review P200-C1). A selection with
/// nothing ticked is refused too.
#[tokio::test]
async fn selection_is_bounded() {
    let (app, _bin, c, _) = ready(true).await;
    let (_, html) = page(&app, &c, "/").await;
    let head = selection_form(&html, &[]);
    let longest = |n: usize| -> String {
        (0..n)
            .map(|k| {
                let id = format!("{k:03}{}", "x".repeat(125));
                assert_eq!(id.len(), 128);
                // Longer than any catalog record id.
                assert!(!ud_core::hosts::validate_id(&id));
                format!("&item={m}.{m}.{m}.{}.{id}", "a".repeat(64), m = i64::MAX)
            })
            .collect()
    };
    let max = ud_core::click::MAX_SELECTED;
    let full = format!("{head}{}", longest(max));
    assert!(full.len() < 64 * 1024, "{}", full.len());
    let (s, _, text) = post_form(&app, &c, same_origin(&app), &full).await;
    assert_eq!(s, 409, "{text}");
    assert!(text.contains("The record no longer exists."), "{text}");
    let over = format!("{head}{}", longest(max + 1));
    let (s, _, text) = post_form(&app, &c, same_origin(&app), &over).await;
    assert_eq!(s, 422, "{text}");
    assert!(
        text.contains(&format!("One click can update at most {max} items.")),
        "{text}"
    );
    let (s, _, text) = post_form(&app, &c, same_origin(&app), &head).await;
    assert_eq!(s, 422, "{text}");
    assert!(text.contains("No row is ticked."), "{text}");
    no_click_written(&app);
}

/// Waits until no check is running, as the page's `waitForCheck` does.
async fn wait_idle(app: &App, c: &reqwest::Client) {
    for _ in 0..500 {
        let (_, body) = page(app, c, "/api/status").await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        if v["running"] == json!(false) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the check did not end");
}

/// A row's Re-check re-checks that card alone (stored as `scheduled`),
/// under the same one-check-at-a-time flag as Run check now; the other
/// card keeps its answer.
#[tokio::test]
async fn single_card_recheck_rechecks_only_that_card() {
    let (app, _bin, c, csrf) = ready_two().await;
    age(&app, &c, 25).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(selection_boxes(&html).is_empty(), "{html}");
    for id in ["demo-daemon", "demo-agent"] {
        assert!(
            html.contains(&format!(r#"data-recheck="{id}""#)),
            "{id}: {html}"
        );
    }
    let daemon = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let agent = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-agent/recheck",
        json!({}),
    )
    .await;
    assert_eq!(s, 202, "{v}");
    wait_idle(&app, &c).await;
    let after = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    assert_ne!(after.id, agent.id);
    // Review P320-C6: no wrapper answers this fixture's refresh.
    assert_eq!(
        (
            after.origin.as_str(),
            after.state.as_str(),
            after.class.as_deref()
        ),
        ("scheduled", "failed", Some("refresh_failed"))
    );
    assert!(after.installed_obs.is_some() && after.upstream_obs.is_some());
    assert_eq!(
        app.store.latest_card_check("demo-daemon").unwrap().unwrap(),
        daemon
    );
    // The inventory's own check did not run.
    assert!(app.store.last_check().unwrap().is_none());
    // PLAN Task 33 Batch 1: the Re-check runs the wrapper's plan, which this
    // fixture's host has no wrapper to answer; the test stores what it
    // would read.
    origins_read(&app, &["demo-agent"]);
    let (_, html) = page(&app, &c, "/").await;
    let boxes = selection_boxes(&html);
    assert_eq!(
        boxes.iter().map(|b| boxed_record(b)).collect::<Vec<_>>(),
        ["demo-agent"]
    );
    assert!(html.contains(r#"data-recheck="demo-daemon""#), "{html}");
    assert!(!html.contains(r#"data-recheck="demo-agent""#), "{html}");
    // Only a version-2 card in the saved scope can be re-checked.
    for (path, want) in [
        ("/api/records/example-cli/recheck", 404),
        ("/api/records/no-such-record/recheck", 404),
    ] {
        let (s, v) = api(&app, &c, &csrf, path, json!({})).await;
        assert_eq!(s, want, "{path}: {v}");
    }
    // One check at a time: the flag Run check now and Pi's re-checks share.
    let gate = app.state.tool_deps().check_gate;
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-daemon/recheck",
        json!({}),
    )
    .await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], json!("check_running"), "{v}");
    gate.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        app.store.latest_card_check("demo-daemon").unwrap().unwrap(),
        daemon
    );
}

/// A row's Re-check needs the session's CSRF token and a matching
/// `Origin`, as Run check now does; refused, nothing runs. Without the
/// switch the route does not exist.
#[tokio::test]
async fn recheck_without_csrf_refused() {
    let (app, bin, c, csrf) = ready(true).await;
    let before = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let url = format!("{}/api/records/demo-daemon/recheck", app.base);
    let send = |c: &reqwest::Client, headers: HeaderMap, token: Option<&str>| {
        let mut r = c
            .post(&url)
            .headers(headers)
            .header(CONTENT_TYPE, "application/json")
            .body("{}");
        if let Some(t) = token {
            r = r.header("x-ud-csrf", t.to_owned());
        }
        r.send()
    };
    let mut cross = same_origin(&app);
    cross.insert("origin", HeaderValue::from_static("http://other.example"));
    let mut no_origin = HeaderMap::new();
    no_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    let other = "0".repeat(64);
    for (what, headers, token) in [
        ("no token", same_origin(&app), None),
        ("another token", same_origin(&app), Some(other.as_str())),
        ("another Origin", cross, Some(csrf.as_str())),
        ("no Origin", no_origin, Some(csrf.as_str())),
    ] {
        let r = send(&c, headers, token).await.unwrap();
        assert_eq!(r.status().as_u16(), 403, "{what}");
    }
    let r = send(&client(), same_origin(&app), Some(&csrf))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403, "no session");
    wait_idle(&app, &c).await;
    assert_eq!(
        app.store.latest_card_check("demo-daemon").unwrap().unwrap(),
        before
    );
    // Without the switch: no route.
    let dir = app.stop().await;
    let app = restart(dir, options(false, bin.path())).await;
    let c = client();
    assert_eq!(login(&app, &c, PASSWORD).await.status(), 303);
    let (_, html) = page(&app, &c, "/").await;
    assert!(!html.contains("update-selection"), "{html}");
    let (s, _) = api(
        &app,
        &c,
        &csrf_of(&html),
        "/api/records/demo-daemon/recheck",
        json!({}),
    )
    .await;
    assert_eq!(s, 404);
}

// --- Review P200-C3: more web cases for part 2 ------------------------------

/// The selection as a browser submits it: the form's controls in document
/// order. The ticked rows' boxes sit in the table, outside the form and
/// joined to it by `form="update-selection"`, so they come first; the
/// form's own fields, in the basket bar after the table, come last.
fn browser_selection_form(html: &str, ticked: &[&str]) -> String {
    let start = html
        .find(r#"<form id="update-selection""#)
        .expect("a selection form");
    assert_eq!(
        selection_boxes(&html[..start]),
        selection_boxes(html),
        "every box precedes the form"
    );
    let synthetic = selection_form(html, ticked);
    let (items, own): (Vec<&str>, Vec<&str>) =
        synthetic.split('&').partition(|f| f.starts_with("item="));
    items.into_iter().chain(own).collect::<Vec<_>>().join("&")
}

/// Browser field order (the boxes first, then the form's fields) makes the
/// click, with the items in page order; the same rows with the form's
/// fields first are the same request and return the same batch, so the
/// fields' order does not matter, only the items'.
#[tokio::test]
async fn browser_field_order_makes_the_same_click() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let order: Vec<String> = selection_boxes(&html)
        .iter()
        .map(|b| boxed_record(b).to_owned())
        .collect();
    assert_eq!(order.len(), 2, "{html}");
    let browser = browser_selection_form(&html, &["demo-daemon", "demo-agent"]);
    assert!(browser.starts_with("item="), "{browser}");
    assert!(browser.contains("&item="), "{browser}");
    let (s, location, body) = post_form(&app, &c, same_origin(&app), &browser).await;
    assert_eq!(s, 303, "{body}");
    let snap = app
        .store
        .click_snapshot(location.trim_start_matches("/batches/"))
        .unwrap()
        .unwrap();
    let items: Vec<&str> = snap.items.iter().map(|i| i.record_id.as_str()).collect();
    assert_eq!(items, order);
    let synthetic = selection_form(&html, &["demo-daemon", "demo-agent"]);
    assert_ne!(synthetic, browser);
    let (s, again, body) = post_form(&app, &c, same_origin(&app), &synthetic).await;
    assert_eq!((s, again.as_str()), (303, location.as_str()), "{body}");
    assert_eq!(app.store.click_batches().unwrap().len(), 1);
}

/// Duplicate, malformed and mixed selection fields are refused (422)
/// with nothing written; the same form without the defect is a click.
#[tokio::test]
async fn duplicate_malformed_and_mixed_selection_fields_refused() {
    let (app, _bin, c, _) = ready_two().await;
    let (_, html) = page(&app, &c, "/").await;
    let head = selection_form(&html, &[]);
    let field = |name: &str| -> String {
        head.split('&')
            .find(|f| f.split_once('=').is_some_and(|(k, _)| k == name))
            .unwrap_or_else(|| panic!("{name} in {head}"))
            .to_owned()
    };
    let without = |name: &str| -> String {
        head.split('&')
            .filter(|f| f.split_once('=').is_none_or(|(k, _)| k != name))
            .collect::<Vec<_>>()
            .join("&")
    };
    let boxes = selection_boxes(&html);
    let daemon = boxes
        .iter()
        .find(|b| boxed_record(b) == "demo-daemon")
        .unwrap()
        .clone();
    let parts: Vec<&str> = daemon.splitn(5, '.').collect();
    let (e, i, u, sha, id) = (parts[0], parts[1], parts[2], parts[3], parts[4]);
    let row = update_form(&html).expect("a row's Update form");
    let incomplete = "The Update form is incomplete.";
    let not_current = "The Update form does not name a current item.";
    let cases: Vec<(&str, String, &str)> = vec![
        // Duplicates.
        (
            "the same row twice",
            format!("{head}&item={daemon}&item={daemon}"),
            not_current,
        ),
        (
            "two click ids",
            format!("{head}&{}&item={daemon}", field("click_id")),
            incomplete,
        ),
        (
            "two catalog revisions",
            format!("{head}&{}&item={daemon}", field("catalog_rev")),
            incomplete,
        ),
        (
            "two selection markers",
            format!("{head}&selection=1&item={daemon}"),
            incomplete,
        ),
        // Malformed.
        (
            "no click id",
            format!("{}&item={daemon}", without("click_id")),
            incomplete,
        ),
        (
            "no catalog revision",
            format!("{}&item={daemon}", without("catalog_rev")),
            incomplete,
        ),
        (
            "a catalog revision that is not a number",
            format!("{}&catalog_rev=x&item={daemon}", without("catalog_rev")),
            incomplete,
        ),
        (
            "a click id with a character no id holds",
            format!("{}&click_id=a%2Fb&item={daemon}", without("click_id")),
            not_current,
        ),
        ("an empty item", format!("{head}&item="), incomplete),
        (
            "an item of four fields",
            format!("{head}&item={e}.{i}.{u}.{sha}"),
            incomplete,
        ),
        (
            "an enrolment revision that is not a number",
            format!("{head}&item=x.{i}.{u}.{sha}.{id}"),
            incomplete,
        ),
        (
            "an observation that is not a number",
            format!("{head}&item={e}.{i}.x.{sha}.{id}"),
            incomplete,
        ),
        (
            "an empty card SHA-256",
            format!("{head}&item={e}.{i}.{u}..{id}"),
            incomplete,
        ),
        (
            "an empty record id",
            format!("{head}&item={e}.{i}.{u}.{sha}."),
            incomplete,
        ),
        // Mixed with a row's Update form.
        (
            "a row form's record",
            format!("{head}&item={daemon}&record=demo-daemon"),
            incomplete,
        ),
        (
            "a row form's card SHA-256",
            format!("{head}&item={daemon}&card_sha256={sha}"),
            incomplete,
        ),
        (
            "a row form with the selection marker",
            format!("{row}&selection=1&item={daemon}"),
            incomplete,
        ),
    ];
    for (what, body, want) in &cases {
        let (s, _, text) = post_form(&app, &c, same_origin(&app), body).await;
        assert_eq!(s, 422, "{what}: {text}");
        assert!(text.contains(want), "{what}: {text}");
        no_click_written(&app);
    }
    let (s, _, text) = post_form(
        &app,
        &c,
        same_origin(&app),
        &format!("{head}&item={daemon}"),
    )
    .await;
    assert_eq!(s, 303, "{text}");
}

/// Review P200-C2: a stale Re-check for a record another tab took out of
/// the saved scope is refused (409) with `reason` `not_in_scope` and the
/// owner's text, and starts nothing; the page tells it from a running
/// check by that reason and shows it on the row.
#[tokio::test]
async fn recheck_outside_scope_refused_with_its_reason() {
    let (app, _bin, c, csrf) = ready_two().await;
    age(&app, &c, 25).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains(r#"data-recheck="demo-agent""#), "{html}");
    assert!(html.contains("data-recheck-msg"), "{html}");
    let before = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    // Another tab takes demo-agent out of the saved scope.
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let mut set = ud_store::ScopeSet::draft_from(&cat);
    set.set("demo-agent", false);
    let rev = app.store.scope().unwrap().rev;
    app.store
        .save_scope(&set, ud_store::Actor::Owner, rev)
        .unwrap();
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-agent/recheck",
        json!({}),
    )
    .await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], json!("not_in_scope"), "{v}");
    assert_eq!(
        v["error"],
        json!("The record is not in the saved scope, so it is not checked"),
        "{v}"
    );
    let (_, status) = page(&app, &c, "/api/status").await;
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["running"], json!(false), "{status}");
    assert_eq!(
        app.store.latest_card_check("demo-agent").unwrap().unwrap(),
        before
    );
    // The page waits only on `check_running` and shows any other refusal
    // on the row.
    let (s, js) = page(&app, &c, "/static/app.js").await;
    assert_eq!(s, 200);
    assert!(
        js.contains(r#"r.status === 409 && v.reason === "check_running""#),
        "{js}"
    );
    assert!(js.contains("[data-recheck-msg]"), "{js}");
    // The card still in scope can be re-checked.
    let (s, v) = api(
        &app,
        &c,
        &csrf,
        "/api/records/demo-daemon/recheck",
        json!({}),
    )
    .await;
    assert_eq!(s, 202, "{v}");
    wait_idle(&app, &c).await;
}

/// How long [`Gate::held`] waits for a read to reach the gate: its part of
/// the gate's synchronization budget.
const GATE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The probe timeout of an app whose commands a [`Gate`] holds (review
/// P203-C1): well past what a test spends between holding a read and
/// releasing it (`GATE_WAIT`, then a few requests), so a held command
/// cannot time out under load before it is released.
const HELD_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The fake host's `apt-cache` gate ([`apt_host_with`]): holds every
/// upstream read until released, so a real check is running while a test
/// clicks. The app must give its commands [`HELD_PROBE_TIMEOUT`].
struct Gate<'a>(&'a Path);

impl Gate<'_> {
    /// From now on each `apt-cache` read waits for [`Gate::release`].
    /// The waiting script sleeps with `/bin/sleep 0.02` between looks for
    /// the release (outside the fixture's `PATH`): a missing `/bin/sleep`,
    /// or one without fractional durations, would make it busy-poll, so
    /// that prerequisite is checked here with a clear message (review
    /// P203's note).
    fn close(&self) {
        let sleep = std::process::Command::new("/bin/sleep")
            .arg("0.02")
            .status();
        assert!(
            sleep.as_ref().is_ok_and(|s| s.success()),
            "the gate needs /bin/sleep accepting a fractional duration (as GNU coreutils, \
             BusyBox and the BSDs' do); it gave {sleep:?}"
        );
        for f in ["started", "release"] {
            let _ = std::fs::remove_file(self.0.join(f));
        }
        std::fs::write(self.0.join("gate"), "").unwrap();
    }

    /// Waits until a read is held at the gate.
    async fn held(&self) {
        let step = std::time::Duration::from_millis(20);
        for _ in 0..GATE_WAIT.as_millis() / step.as_millis() {
            if self.0.join("started").exists() {
                return;
            }
            tokio::time::sleep(step).await;
        }
        panic!("no read reached the gate");
    }

    fn release(&self) {
        std::fs::write(self.0.join("release"), "").unwrap();
    }
}

async fn running(app: &App, c: &reqwest::Client) -> bool {
    let (_, body) = page(app, c, "/api/status").await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    v["running"] == json!(true)
}

/// Review P200-C3: overlap with a real blocked check, not a set flag. A
/// Run check now held in its upstream read refuses a row's Re-check (409,
/// `check_running`) and another Run check now; a row's Re-check held in
/// its read refuses Run check now and another row's Re-check. Each held
/// check then finishes and stores its runs. The scheduled re-check shares
/// `recheck_records` and the same flag.
#[tokio::test]
async fn recheck_overlaps_a_real_running_check() {
    // The held commands outlast the gate's synchronization (review
    // P203-C1).
    const { assert!(HELD_PROBE_TIMEOUT.as_secs() >= 6 * GATE_WAIT.as_secs()) };
    let (app, bin, c, csrf) = ready_with_timeout(
        &[
            ("demo-daemon", "Demo daemon", true),
            ("demo-agent", "Demo agent", true),
        ],
        true,
        Some(HELD_PROBE_TIMEOUT),
    )
    .await;
    let gate = Gate(bin.path());
    let daemon = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let agent = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    let recheck = |id: &'static str| {
        let (app, c, csrf) = (&app, &c, &csrf);
        async move {
            api(
                app,
                c,
                csrf,
                &format!("/api/records/{id}/recheck"),
                json!({}),
            )
            .await
        }
    };

    // Run check now, held in its upstream read.
    gate.close();
    let (s, v) = api(&app, &c, &csrf, "/api/checks/run", json!({})).await;
    assert_eq!(s, 202, "{v}");
    gate.held().await;
    assert!(running(&app, &c).await);
    let (s, v) = recheck("demo-daemon").await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], json!("check_running"), "{v}");
    assert_eq!(v["error"], json!("A check is already running"), "{v}");
    let (s, v) = api(&app, &c, &csrf, "/api/checks/run", json!({})).await;
    assert_eq!(s, 409, "{v}");
    gate.release();
    wait_idle(&app, &c).await;
    let daemon = {
        let now = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        assert_ne!(now.id, daemon.id);
        now
    };
    let agent = {
        let now = app.store.latest_card_check("demo-agent").unwrap().unwrap();
        assert_ne!(now.id, agent.id);
        assert_eq!(now.origin, "scheduled");
        now
    };
    let last = app.store.last_check().unwrap().expect("the check ran");

    // A row's Re-check, held in its upstream read.
    gate.close();
    let (s, v) = recheck("demo-agent").await;
    assert_eq!(s, 202, "{v}");
    gate.held().await;
    assert!(running(&app, &c).await);
    let (s, v) = api(&app, &c, &csrf, "/api/checks/run", json!({})).await;
    assert_eq!(s, 409, "{v}");
    let (s, v) = recheck("demo-daemon").await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], json!("check_running"), "{v}");
    gate.release();
    wait_idle(&app, &c).await;
    let now = app.store.latest_card_check("demo-agent").unwrap().unwrap();
    assert_ne!(now.id, agent.id);
    // Review P320-C6: no wrapper answers this fixture's refresh.
    assert_eq!(
        (
            now.origin.as_str(),
            now.state.as_str(),
            now.class.as_deref()
        ),
        ("scheduled", "failed", Some("refresh_failed"))
    );
    assert_eq!(
        app.store.latest_card_check("demo-daemon").unwrap().unwrap(),
        daemon
    );
    assert_eq!(
        app.store.last_check().unwrap().unwrap().check_id,
        last.check_id
    );
}

/// PLAN Task 33 item 6: a row whose installed read was refused before it
/// was sent shows the fixed reason and no Update control: a program reader
/// in system context (DESIGN 15.3) offers nothing, an account's helper not
/// staged offers Re-check. `POST /updates` refuses a click forged for the
/// row with the same reason, inside the click's own evaluation, and writes
/// nothing.
#[tokio::test]
async fn a_refused_installed_read_is_shown_and_its_click_refused() {
    use ud_core::checker::class;
    for (refused, retry) in [
        (class::PROGRAM_SYSTEM_CONTEXT, false),
        (class::ACCOUNT_READER_UNSTAGED, true),
    ] {
        let (app, _bin, c, _) = ready(true).await;
        let (_, html) = page(&app, &c, "/").await;
        assert!(update_form(&html).is_some(), "{refused}: {html}");
        let accepted = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        refused_read(&app, "demo-daemon", refused);
        let reason = ud_core::checker::refused_read_reason(refused).unwrap();
        let (_, html) = page(&app, &c, "/").await;
        assert!(update_form(&html).is_none(), "{refused}: {html}");
        let shown = if retry {
            format!("Not available yet: {reason}. Re-check once it is resolved.")
        } else {
            format!("Not available: {reason}.")
        };
        assert!(html.contains(&escaped(&shown)), "{refused}: {html}");
        assert_eq!(html.contains("data-recheck"), retry, "{refused}: {html}");
        let (rev, cat) = app.store.current_catalog().unwrap().unwrap();
        let sha = ud_core::click::card_sha256(cat.record("demo-daemon").unwrap());
        let enrolment_rev = app.store.host_enrolment("demo-local").unwrap().unwrap().rev;
        let run = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
        let (inst, up) = (
            run.installed_obs.or(accepted.installed_obs).unwrap(),
            run.upstream_obs.or(accepted.upstream_obs).unwrap(),
        );
        let forged = format!(
            "csrf={}&click_id={}&record=demo-daemon&catalog_rev={rev}&card_sha256={sha}&\
             enrolment_rev={enrolment_rev}&installed_obs={inst}&upstream_obs={up}",
            csrf_of(&html),
            "e".repeat(32)
        );
        let (s, _, text) = post_form(&app, &c, same_origin(&app), &forged).await;
        assert_eq!(s, 409, "{refused}: {text}");
        assert!(
            text.contains(&escaped(&format!("demo-daemon: {shown}"))),
            "{refused}: {text}"
        );
        no_click_written(&app);
    }
}

/// The plaintext of `key`, through its audited environment injection.
fn plain_of(key: &ud_secrets::ApiKey) -> String {
    let mut c = std::process::Command::new("true");
    key.inject_env(&mut c, &ud_secrets::EnvVarName::new("K").unwrap());
    c.get_envs()
        .find_map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        .unwrap()
}

/// Review P416 (P421 item 4b): Save scope says it saved once the page has
/// reloaded, in view, and only then: a later reload shows nothing.
#[tokio::test]
async fn save_scope_says_it_saved() {
    let node = match std::env::var("UD_PLAYWRIGHT_NODE") {
        Ok(n) => n,
        Err(_) => {
            skip::or_fail(
                skip::BROWSER,
                "the browser test",
                "UD_PLAYWRIGHT_NODE does not name a Node runtime with Playwright",
            );
            return;
        }
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let (app, _bin, _c, _) = ready_as(true, true).await;
    let rev = app.store.scope().unwrap().rev;
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/scope_saved.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.origin)
        .arg(chromium)
        .arg(PASSWORD)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(app.store.scope().unwrap().rev, rev + 1, "the scope saved");
    assert_eq!(
        r["afterSave"],
        json!({ "text": "Saved.", "role": "status", "shown": true }),
        "{r}"
    );
    assert_eq!(r["afterReload"]["text"], "", "{r}");
}

/// Review P420: while Run check now or a row's Re-check waits for the
/// check to end, an answer from `/api/status` that fails (a 503, a cut-off
/// body, a failed connection, or none within its deadline) is tried again,
/// and from the third the page says it may be out of date, in view; once
/// an answer says the check ended, the page reloads. A 401 stops the wait
/// at once, and answers that keep failing stop it after a few tries: the
/// page says it stopped refreshing, in view, asks nothing more and does
/// not reload. The row shown offers Re-check: its evidence is stale.
/// Review P421 finding 5: a start whose answer is lost or never arrives
/// is not sent again; the page waits through `/api/status` and reloads.
/// Review P422 finding 5: so does one a gateway answers with its own 504
/// page; a refusal the desk itself answers is said, and not waited on.
/// Review P423 B: only the desk's `reason` makes a refusal; a gateway's
/// 504 with a JSON `error` is waited on too.
#[tokio::test]
async fn waiting_for_a_check_says_when_the_page_may_be_out_of_date() {
    let node = match std::env::var("UD_PLAYWRIGHT_NODE") {
        Ok(n) => n,
        Err(_) => {
            skip::or_fail(
                skip::BROWSER,
                "the browser test",
                "UD_PLAYWRIGHT_NODE does not name a Node runtime with Playwright",
            );
            return;
        }
    };
    let chromium = std::env::var("UD_CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    let (app, _bin, c, _) = ready_as(true, true).await;
    age(&app, &c, 25).await;
    let (_, html) = page(&app, &c, "/").await;
    assert!(html.contains("data-recheck"), "{html}");
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser/check_wait.mjs");
    let out = tokio::process::Command::new(node)
        .arg(script)
        .arg(&app.origin)
        .arg(chromium)
        .arg(PASSWORD)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let cases = r.as_array().unwrap();
    assert_eq!(cases.len(), 17, "{r}");
    let mut failed = Vec::new();
    let mut check = |ok: bool, what: &str, at: &serde_json::Value| {
        if !ok {
            failed.push(format!("{what}: {at}"));
        }
    };
    let shown = |n: &serde_json::Value, text: &str| {
        n["shown"] == true
            && n["role"] == "alert"
            && n["text"].as_str().is_some_and(|t| t.contains(text))
    };
    for k in cases {
        check(k["button"] == 1, "the button is on the page", k);
        let gives_up = k["fault"] == "gone" || k["fault"] == "down";
        let refused = k["fault"] == "refused";
        let start_lost = ["lost", "stall-start", "gateway", "gateway-json", "refused"]
            .iter()
            .any(|f| k["fault"] == *f);
        if start_lost {
            check(k["posts"] == 1, "the start is not sent again", k);
        }
        if k["fault"] != "gone" && !start_lost {
            check(
                shown(&k["stale"], "may be out of date"),
                "says the page may be out of date",
                k,
            );
        }
        if refused {
            check(
                k["reloaded"] == false,
                "the desk's own refusal is not waited on",
                k,
            );
            check(
                k["dialogs"].as_array().is_some_and(|d| {
                    d.iter().any(|d| {
                        d["type"] == "alert" && d["message"] == "Checks are not configured"
                    })
                }),
                "the desk's own refusal is said",
                k,
            );
        } else if gives_up {
            check(
                shown(&k["ended"], "stopped refreshing"),
                "says the page stopped refreshing",
                k,
            );
            check(
                k["askedLater"] == k["askedAtEnd"],
                "asks nothing more after giving up",
                k,
            );
            check(k["reloaded"] == false, "no reload after giving up", k);
        } else {
            check(k["reloaded"] == true, "reloads once the check ended", k);
            check(k["afterReload"].is_null(), "no notice after the reload", k);
        }
        if k["fault"] == "gone" {
            check(k["askedAtEnd"] == 1, "a 401 stops the wait at once", k);
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Review P409 Major 3: after a full check published a failed health run
/// for an apt service, a row's Re-check reads the service again under the
/// host's lock and publishes what it reads, whether the re-check passed or
/// its apt refresh failed. Once the service works, *Not working since* is
/// gone, and with it Restore from the row, which the same latest result
/// gates.
#[tokio::test]
async fn a_rows_recheck_publishes_the_services_health() {
    for refresh_ok in [true, false] {
        recheck_publishes_health(refresh_ok, false).await;
    }
}

/// Review P411-4: a full check's health result names that check, and the
/// check is not finished before its health run is. A row's Re-check is no
/// check of the inventory: its result names none. The fake wrapper moves
/// the clock on at each health read.
#[tokio::test]
async fn a_full_checks_health_result_names_it_and_ends_before_it_finishes() {
    recheck_publishes_health(true, true).await;
}

async fn recheck_publishes_health(refresh_ok: bool, full: bool) {
    use ud_adapters::transport::{CmdOutput, FakeTransport, TransportError};
    let bin = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    apt_host_with(bin.path(), &["demo-daemon"]);
    let dir = bin.path().to_owned();
    let run = move |argv: &[String], input: &[u8]| -> Result<CmdOutput, TransportError> {
        use std::io::Write;
        let program = [dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")]
            .iter()
            .map(|d| d.join(&argv[0]))
            .find(|p| p.is_file())
            .ok_or(TransportError::NotFound)?;
        let mut child = std::process::Command::new(&program)
            .args(&argv[1..])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .env("LANG", "C.UTF-8")
            .current_dir("/")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).ok();
        let out = child.wait_with_output().unwrap();
        Ok(CmdOutput {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            program_path: Some(program.display().to_string()),
        })
    };
    let key: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let template = json!({
        "wrapper": {"version": "0.1.0"},
        "reply": {
            "request_id": "@RID@",
            "state": "ended",
            "result": {"service_result": "success", "exit_code": "exited", "exit_status": "0"},
            "outcome": {
                "verb": "service",
                "complete": true,
                "service": {
                    "unit": "demo-daemon.service",
                    "active_state": "active",
                    "sub_state": "running",
                    "control_group": "/system.slice/demo-daemon.service",
                    "listeners": [],
                },
            },
        },
    })
    .to_string();
    let verbs: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let clock: Arc<std::sync::Mutex<Option<Arc<ud_core::clock::TestClock>>>> = Arc::default();
    let wrapper = {
        let (key, asked, verbs, clock) = (key.clone(), asked.clone(), verbs.clone(), clock.clone());
        let acts = std::sync::Mutex::new(std::collections::HashMap::<String, Vec<String>>::new());
        move |frame: &[u8]| -> Result<CmdOutput, TransportError> {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let hex = key
                .lock()
                .unwrap()
                .clone()
                .ok_or(TransportError::NotFound)?;
            let k = ud_root_proto::message::parse_hex32(hex.as_bytes()).unwrap();
            let m = ud_root_proto::decode(frame, &k).map_err(|_| TransportError::NotFound)?;
            if let Some(act) = &m.act {
                let mut call = vec![act.verb.clone()];
                call.extend(act.args.iter().cloned());
                verbs.lock().unwrap().push(call.join(" "));
                acts.lock().unwrap().insert(m.request_id.clone(), call);
                if act.verb == "service"
                    && let Some(c) = clock.lock().unwrap().as_ref()
                {
                    c.advance(std::time::Duration::from_secs(1));
                }
            }
            let call = acts
                .lock()
                .unwrap()
                .get(&m.request_id)
                .cloned()
                .unwrap_or_default();
            let ended = |outcome: serde_json::Value| {
                json!({
                    "wrapper": {"version": "0.1.0"},
                    "reply": {
                        "request_id": m.request_id,
                        "state": "ended",
                        "result": {"service_result": "success", "exit_code": "exited", "exit_status": "0"},
                        "outcome": outcome,
                    },
                })
                .to_string()
            };
            let text = if m.kind == ud_root_proto::Kind::Act {
                format!(
                    r#"{{"wrapper":{{"version":"0.1.0"}},"reply":{{"request_id":"{}","state":"claimed","nonce":"{}"}}}}"#,
                    m.request_id,
                    "c".repeat(32)
                )
            } else if refresh_ok && call.first().map(String::as_str) == Some("apt-refresh") {
                ended(json!({ "verb": "apt-refresh", "complete": true }))
            } else if refresh_ok && call.first().map(String::as_str) == Some("apt-keep") {
                let kept: Vec<_> = call[1..]
                    .iter()
                    .filter_map(|a| a.split_once('='))
                    .map(|(p, v)| json!({ "package": p, "version": v, "result": "saved", "sha256": "ab".repeat(32) }))
                    .collect();
                ended(json!({ "verb": "apt-keep", "complete": true, "kept": kept }))
            } else if refresh_ok && call.first().map(String::as_str) == Some("deb-inventory") {
                let saved: Vec<_> = call[1..]
                    .iter()
                    .map(|p| json!({ "package": p, "version": "2.4.1-1", "sha256": "ab".repeat(32) }))
                    .collect();
                ended(json!({ "verb": "deb-inventory", "complete": true, "saved_debs": saved }))
            } else if refresh_ok && call.first().map(String::as_str) == Some("apt-plan") {
                let packages = &call[1..];
                ended(json!({
                    "verb": "apt-plan",
                    "complete": true,
                    "effect_set": packages.iter().map(|p| json!({
                        "package": p, "installed": "2.4.1-1", "candidate": "2.4.2-1",
                    })).collect::<Vec<_>>(),
                    "origins": packages.iter().map(|p| demo_origin(p)).collect::<Vec<_>>(),
                }))
            } else {
                template.replace("@RID@", &m.request_id)
            };
            let a: ud_root_proto::Answer = serde_json::from_str(&text).unwrap();
            let mut line = ud_root_proto::seal::seal_for(frame, &k, &a).unwrap();
            line.push(b'\n');
            Ok(CmdOutput {
                code: Some(0),
                stdout: String::from_utf8(line).unwrap(),
                stderr: String::new(),
                program_path: None,
            })
        }
    };
    let sudo = ud_adapters::root::sudo_argv();
    let plain = run.clone();
    let transport = FakeTransport::new(move |_, argv| plain(argv, b"")).with_input_handler(
        move |_, argv, input| {
            if argv == sudo.as_slice() {
                wrapper(input)
            } else {
                run(argv, input)
            }
        },
    );
    let mem = Arc::new(ud_secrets::memory::MemoryStore::new());
    let app = start(Options {
        secret_store: Some(mem.clone() as Arc<dyn ud_secrets::SecretStore>),
        transport: Some(Arc::new(transport)),
        ..options(true, bin.path())
    })
    .await;
    *clock.lock().unwrap() = Some(app.clock.clone());
    enrol(&app, &["/srv/demo"]);
    let c = owner_client(&app).await;
    let csrf = csrf_of(&page(&app, &c, "/monitoring").await.1);
    let mut card = card_for(&app, "demo-daemon", "Demo daemon");
    card["record"]["health"] = json!({ "unit": { "name": "demo-daemon.service" } });
    let (s, v) = api(&app, &c, &csrf, "/api/records", card).await;
    assert_eq!(s, 200, "{v}");
    let (_, cat) = app.store.current_catalog().unwrap().unwrap();
    let rev = app.store.scope().unwrap().rev;
    app.store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            ud_store::Actor::Owner,
            rev,
        )
        .unwrap();
    assert!(
        app.state
            .ensure_request_key_shown(
                "demo-local",
                &app.store.destination_token("demo-local").unwrap().unwrap()
            )
            .unwrap()
    );
    let slot = app.store.host_request_key("demo-local").unwrap().unwrap();
    *key.lock().unwrap() = Some(plain_of(
        &ud_secrets::SecretStore::get(&*mem, &slot.slot).unwrap(),
    ));
    app.store
        .record_health(
            "demo-daemon",
            "demo-local",
            false,
            &json!({ "unit": "demo-daemon.service", "service": { "ok": false, "reason": "inactive" } }),
            app.clock.now_utc(),
        )
        .unwrap();
    assert!(
        app.store
            .not_working_since("demo-daemon")
            .unwrap()
            .is_some()
    );
    let route = if full {
        "/api/checks/run"
    } else {
        "/api/records/demo-daemon/recheck"
    };
    let (s, v) = api(&app, &c, &csrf, route, json!({})).await;
    assert_eq!(s, 202, "{v}");
    for _ in 0..3000 {
        let (_, body) = page(&app, &c, "/api/status").await;
        if serde_json::from_str::<serde_json::Value>(&body).unwrap()["running"] == json!(false) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let raw = rusqlite::Connection::open(app.dir.path().join("state/desk.db")).unwrap();
    let (health_seq, health_at): (i64, String) = raw
        .query_row(
            "SELECT seq, at FROM health_results WHERE record_id = 'demo-daemon'
             ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let named: Result<Option<i64>, _> = raw.query_row(
        "SELECT (SELECT check_id FROM health_result_checks WHERE seq = ?1)",
        [health_seq],
        |r| r.get(0),
    );
    if full {
        let last = app.store.last_check().unwrap().expect("the full check");
        let finished = last
            .finished_at
            .expect("the check finished")
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let mut wrong = Vec::new();
        if named.as_ref().ok() != Some(&Some(last.check_id)) {
            wrong.push(format!(
                "the health result names check {named:?}, not {}",
                last.check_id
            ));
        }
        if finished < health_at {
            wrong.push(format!(
                "the check finished at {finished}, before its health result at {health_at}"
            ));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("; "));
        assert_eq!(app.store.not_working_since("demo-daemon").unwrap(), None);
        return;
    }
    assert_eq!(named.ok(), Some(None), "a row's Re-check names no check");
    let check = app.store.latest_card_check("demo-daemon").unwrap().unwrap();
    let why = format!(
        "{refresh_ok}: wrapper asked {} times ({:?}); the re-check: {} {:?}",
        asked.load(std::sync::atomic::Ordering::SeqCst),
        verbs.lock().unwrap(),
        check.state,
        check.class
    );
    if refresh_ok {
        assert_ne!(check.state, "failed", "{why}");
        assert!(
            verbs
                .lock()
                .unwrap()
                .iter()
                .any(|v| v.starts_with("apt-plan ")),
            "{why}"
        );
    } else {
        assert_eq!(
            (check.state.as_str(), check.class.as_deref()),
            ("failed", Some("refresh_failed")),
            "{why}"
        );
    }
    assert_eq!(
        app.store.not_working_since("demo-daemon").unwrap(),
        None,
        "{why}"
    );
}
