//! proc/sqlite: unpinned steps under owner decision 13 (DESIGN 4.2
//! safeguards 3-6; PLAN Task 11, part 3). A synthetic plugin manager plays
//! the owner-attested custom pair.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use common::*;
use ud_adapters::fetch::{FetchError, FixtureFetch, HttpFetch, HttpResponse};
use ud_adapters::transport::LocalTransport;
use ud_core::plan::{
    Candidate, CollateralParser, CollateralSpec, EffectMember, GuaranteeName, ObsRef, PlanItem,
    Revalidation, UnpinnedKindName, UnpinnedPlan,
};
use ud_core::snapshot::{Executor, Gates, build_snapshot};
use ud_exec::{ExecContext, run_batch};
use ud_store::{Store, new_batch_id, new_plan_id};

/// `pm` manages plugins under `<dir>/plugins/<name>` (content: version).
struct Pm {
    dir: PathBuf,
}

impl Pm {
    fn new(dir: &Path) -> Pm {
        let p = dir.join("plugins");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("demo-plugin"), "1.0.0\n").unwrap();
        std::fs::write(p.join("other-plugin"), "3.0.0\n").unwrap();
        std::fs::write(dir.join("candidate"), "1.1.0\n").unwrap();
        std::fs::write(dir.join("update.sh"), "echo 1.1.0 > \"$P/demo-plugin\"\n").unwrap();
        let d = dir.display();
        let script = format!(
            r#"#!/bin/sh
D={d}
P=$D/plugins
case "$1" in
  update) echo run >> $D/update-log; . $D/update.sh ;;
  outdated) [ -f $D/candidate_fail ] && exit 1; cat $D/candidate ;;
  list)
    [ -f $D/list_fail ] && exit 1
    for f in $P/*; do echo "$(basename "$f") $(cat "$f")"; done
    [ -f $D/no_marker ] || echo "-- end --" ;;
  version) cat $P/demo-plugin ;;
esac
"#
        );
        let pm = dir.join("pm");
        std::fs::write(&pm, script).unwrap();
        std::fs::set_permissions(&pm, std::fs::Permissions::from_mode(0o755)).unwrap();
        Pm {
            dir: dir.to_owned(),
        }
    }
    fn exe(&self) -> String {
        self.dir.join("pm").to_string_lossy().into_owned()
    }
    fn argv(&self, cmd: &str) -> Vec<String> {
        vec![self.exe(), cmd.into()]
    }
    fn set_update(&self, body: &str) {
        std::fs::write(self.dir.join("update.sh"), body).unwrap();
    }
    fn updates(&self) -> usize {
        std::fs::read_to_string(self.dir.join("update-log"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

fn custom_item(pm: &Pm) -> PlanItem {
    // A Tool is only used for its probe shape; the probes are `pm version`.
    let tool = Tool::new(&pm.dir, "unused", "0", "");
    let mut i = item(
        "demo-plugin",
        &tool,
        "1.0.0",
        "1.1.0",
        vec![pm.argv("update")],
    );
    i.guarantee = Some(GuaranteeName::Unpinned);
    i.steps[0].template = "custom_update@1".into();
    i.steps[0].resource = Some("demo-local/demo-plugins".into());
    i.probes.installed = Some(probe(pm.argv("version")));
    i.probes.verify = Some(probe(pm.argv("version")));
    i.unpinned = Some(UnpinnedPlan {
        kind: UnpinnedKindName::CustomPair,
        candidate: Candidate::Probe {
            probe: probe(pm.argv("outdated")),
        },
        revalidation: Revalidation {
            adapter: [
                ("adapter".to_owned(), "npm_registry".to_owned()),
                ("package".to_owned(), "demo-plugin".to_owned()),
            ]
            .into(),
            scheme: "semver".into(),
            channel: "latest".into(),
            constraint: Some(">=1, <2".into()),
            upstream_probe_rev: Some(1),
        },
        collateral: CollateralSpec {
            template: "custom_listing@1".into(),
            argv: pm.argv("list"),
            env: env(),
            parser: CollateralParser::Listing {
                line_regex: r"^(?P<name>\S+) (?P<version>\S+)$".into(),
                end_marker: Some("-- end --".into()),
            },
            scope: "demo plugins".into(),
        },
        effect_members: vec![EffectMember {
            record_id: "demo-plugin".into(),
            installed_version: Some("1.0.0".into()),
            installed_obs: Some(ObsRef {
                seq: 1,
                observed_at: t0(),
                observed_path: None,
            }),
            listing_name: Some("demo-plugin".into()),
        }],
        resources: vec!["demo-local/demo-plugins".into()],
        source: None,
        pair_attestation: Some("pair1-sha256:00".into()),
    });
    i
}

fn approve_unpinned(store: &Store, i: PlanItem) -> String {
    let mut i = i;
    let at = chrono::Utc::now();
    for o in [&mut i.installed_obs, &mut i.upstream_obs]
        .into_iter()
        .flatten()
    {
        o.observed_at = at;
    }
    for m in &mut i.unpinned.as_mut().unwrap().effect_members {
        m.installed_obs.as_mut().unwrap().observed_at = at;
    }
    let plan = ud_core::plan::RenderedPlan {
        plan_id: new_plan_id().unwrap(),
        catalog_rev: 1,
        scope_rev: 1,
        rendered_at: at,
        app_build: "0.1.0".into(),
        items: vec![i],
    };
    store.save_plan(&plan).unwrap();
    let gates = Gates {
        unpinned_acknowledged: ["demo-plugin".to_owned()].into(),
        ..Gates::default()
    };
    let snap = build_snapshot(
        &plan,
        &["demo-plugin".to_owned()],
        &gates,
        &new_batch_id(at).unwrap(),
        at,
        chrono::Duration::hours(24),
        Executor::Desk,
    )
    .unwrap();
    store.approve(&plan.plan_id, &snap).unwrap()
}

/// The npm registry's answer for `demo-plugin`: `latest` → `latest`.
fn registry(latest: &str) -> FixtureFetch {
    let doc = serde_json::json!({
        "name": "demo-plugin",
        "dist-tags": { "latest": latest },
        "versions": { "1.0.0": {}, "1.1.0": {}, latest: {} }
    });
    FixtureFetch::new().with("https://registry.test/demo-plugin", 200, &doc.to_string())
}

struct Run {
    _d: tempfile::TempDir,
    store: Store,
    pm: Pm,
    batch: String,
}

fn setup(change: impl FnOnce(&Pm, &mut PlanItem)) -> Run {
    let d = private_tempdir();
    let store = reopen(&d.path().join("state"));
    let pm = Pm::new(d.path());
    let mut i = custom_item(&pm);
    change(&pm, &mut i);
    let batch = approve_unpinned(&store, i);
    Run {
        _d: d,
        store,
        pm,
        batch,
    }
}

async fn go(r: &Run, fetch: &dyn HttpFetch) -> (String, String, Option<String>) {
    go_with(r, fetch, &LocalTransport).await
}

async fn go_with(
    r: &Run,
    fetch: &dyn HttpFetch,
    transport: &dyn ud_adapters::transport::Transport,
) -> (String, String, Option<String>) {
    let clock = ud_core::clock::SystemClock;
    let endpoints = ud_adapters::upstream::Endpoints {
        npm: "https://registry.test".into(),
        ..Default::default()
    };
    let c = ExecContext {
        store: &r.store,
        transport,
        fetch,
        endpoints: &endpoints,
        clock: &clock,
        redact: &identity,
        step_timeout: std::time::Duration::from_secs(30),
        probe_timeout: std::time::Duration::from_secs(10),
        lease: std::time::Duration::from_secs(30),
        poll: std::time::Duration::from_millis(10),
    };
    let out = run_batch(&c, &r.batch).await.unwrap();
    let it = &r.store.batch_items(&r.batch).unwrap()[0];
    (out.state, it.state.clone(), it.detail.clone())
}

fn detail(d: &Option<String>) -> &str {
    d.as_deref().unwrap_or("")
}

/// DESIGN 15.2.9: an approved batch holding an owner-trusted custom pair,
/// stored before the pair stopped being approvable, sends nothing: no
/// probe, revalidation, listing or step, and its item ends *not started*
/// with the reason.
#[tokio::test]
async fn a_stored_custom_step_is_refused_before_anything_is_sent() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use ud_adapters::admission::Admit;
    use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
    #[derive(Default)]
    struct Counted(AtomicUsize);
    #[async_trait::async_trait]
    impl Transport for Counted {
        async fn run(
            &self,
            h: &ud_core::hosts::HostSpec,
            a: &[String],
            e: &FixedEnv,
            l: usize,
            t: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            LocalTransport.run(h, a, e, l, t).await
        }
    }
    struct CountedFetch(AtomicUsize, FixtureFetch);
    #[async_trait::async_trait]
    impl HttpFetch for CountedFetch {
        async fn get(&self, u: &str, a: &str, m: usize) -> Result<HttpResponse, FetchError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.get(u, a, m).await
        }
        async fn get_admitted(
            &self,
            u: &str,
            a: &str,
            m: usize,
            admit: &Admit<'_>,
        ) -> Result<HttpResponse, FetchError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.get_admitted(u, a, m, admit).await
        }
    }
    let r = setup(|_, _| {});
    let transport = Counted::default();
    let fetch = CountedFetch(AtomicUsize::new(0), registry("1.1.0"));
    let (batch, item, d) = go_with(&r, &fetch, &transport).await;
    assert_eq!(item, "not_started", "{d:?}");
    assert_ne!(batch, "completed");
    assert!(
        detail(&d).contains(ud_core::readiness::CUSTOM_STEP_REFUSAL),
        "{d:?}"
    );
    assert_eq!(
        transport.0.load(Ordering::SeqCst),
        0,
        "nothing sent to the host"
    );
    assert_eq!(fetch.0.load(Ordering::SeqCst), 0, "nothing fetched");
    assert_eq!(r.pm.updates(), 0);
    assert!(r.store.active_holds().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn unpinned_pair_runs_with_its_safeguards_and_verifies() {
    let r = setup(|_, _| {});
    let (batch, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(
        (batch.as_str(), item.as_str()),
        ("completed", "verified_installed"),
        "{d:?}"
    );
    assert_eq!(r.pm.updates(), 1);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn upstream_changed_before_dispatch_stops_item() {
    let r = setup(|_, _| {});
    let (_, item, d) = go(&r, &registry("1.2.0")).await;
    assert_eq!(item, "needs_decision");
    assert!(
        detail(&d).starts_with("Upstream changed since approval"),
        "{d:?}"
    );
    assert_eq!(r.pm.updates(), 0);
    assert_eq!(r.store.dispatch_count(&r.batch, "i1.s1").unwrap(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn upstream_fetch_failure_before_dispatch_stops_item() {
    let r = setup(|_, _| {});
    let (_, item, d) = go(&r, &FixtureFetch::new()).await;
    assert_eq!(item, "needs_decision");
    assert!(
        detail(&d).starts_with("Can't confirm what would be installed"),
        "{d:?}"
    );
    assert_eq!(r.pm.updates(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn candidate_changed_while_eligible_unchanged_stops_item() {
    // The record is pinned <2 and latest eligible is still 1.1.0, but the
    // updater would install 2.0.0.
    let r = setup(|pm, _| std::fs::write(pm.dir.join("candidate"), "2.0.0\n").unwrap());
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "needs_decision");
    assert!(detail(&d).contains("the step would install 2.0.0"), "{d:?}");
    assert_eq!(r.pm.updates(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn candidate_probe_failure_stops_item() {
    let r = setup(|pm, _| std::fs::write(pm.dir.join("candidate_fail"), "").unwrap());
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "needs_decision");
    assert!(detail(&d).contains("the candidate check failed"), "{d:?}");
    assert_eq!(r.pm.updates(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn catalog_edit_after_approval_does_not_change_revalidation() {
    use ud_core::catalog::{Catalog, CatalogSources};
    let r = setup(|_, _| {});
    // A catalog that would point the record at another package.
    let cat = Catalog::from_sources(
        &CatalogSources {
            hosts: "[[host]]\nid = \"demo-local\"\nname = \"D\"\ntransport = \"local\"\n".into(),
            records: vec!["id = \"demo-plugin\"\nname = \"P\"\nkind = \"app\"\nhost = \"demo-local\"\n[upstream]\nadapter = \"npm_registry\"\npackage = \"elsewhere\"\nscheme = \"semver\"\nchannel = \"latest\"\n".into()],
        },
        &ud_core::templates::ProbeRegistry::builtin(),
    )
    .unwrap();
    r.store
        .save_catalog(&cat, ud_store::Actor::Owner, 0)
        .unwrap();
    // Only the frozen package is served; the run succeeds from the snapshot.
    let (batch, _, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(batch, "completed", "{d:?}");
}

/// A fetch that runs `hook` once the upstream query is made.
struct Hooked<'a> {
    inner: FixtureFetch,
    hook: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
}

#[async_trait::async_trait]
impl HttpFetch for Hooked<'_> {
    async fn get(&self, url: &str, accept: &str, max: usize) -> Result<HttpResponse, FetchError> {
        if let Some(h) = self.hook.lock().unwrap().take() {
            h();
        }
        self.inner.get(url, accept, max).await
    }
    async fn get_admitted(
        &self,
        url: &str,
        accept: &str,
        max: usize,
        admit: &ud_adapters::admission::Admit<'_>,
    ) -> Result<HttpResponse, FetchError> {
        if let Some(h) = self.hook.lock().unwrap().take() {
            h();
        }
        self.inner.get_admitted(url, accept, max, admit).await
    }
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn slow_revalidation_then_stop_or_expiry_dispatches_nothing() {
    let r = setup(|_, _| {});
    let (store, batch) = (&r.store, r.batch.clone());
    let f = Hooked {
        inner: registry("1.1.0"),
        hook: Mutex::new(Some(Box::new(move || {
            store.request_stop(&batch, chrono::Utc::now()).unwrap();
        }))),
    };
    let (state, item, d) = go(&r, &f).await;
    assert_eq!(
        (state.as_str(), item.as_str()),
        ("stopped", "not_started"),
        "{d:?}"
    );
    assert_eq!(r.pm.updates(), 0);
    assert_eq!(r.store.dispatch_count(&r.batch, "i1.s1").unwrap(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn collateral_listing_truncated_before_dispatch_stops_item() {
    let r = setup(|pm, _| std::fs::write(pm.dir.join("no_marker"), "").unwrap());
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "needs_decision");
    assert!(detail(&d).contains("no end marker"), "{d:?}");
    assert_eq!(r.pm.updates(), 0);
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn collateral_listing_failure_after_step_is_verify_unavailable() {
    let r = setup(|pm, _| {
        pm.set_update("echo 1.1.0 > \"$P/demo-plugin\"; touch \"$D/list_fail\"\n");
    });
    let (batch, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_unavailable", "{d:?}");
    assert_ne!(batch, "completed");
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn collateral_change_outside_effect_set_is_mismatch() {
    // The trusted command also updates another plugin.
    let r = setup(|pm, _| {
        pm.set_update("echo 1.1.0 > \"$P/demo-plugin\"; echo 3.1.0 > \"$P/other-plugin\"\n");
    });
    let (batch, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch");
    assert!(
        detail(&d).starts_with("Changed something outside the approved set: other-plugin"),
        "{d:?}"
    );
    assert_eq!(batch, "failed");
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn collateral_addition_and_removal_detected() {
    let r = setup(|pm, _| {
        pm.set_update(
            "echo 1.1.0 > \"$P/demo-plugin\"; echo 0.1.0 > \"$P/new-plugin\"; rm \"$P/other-plugin\"\n",
        );
    });
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch");
    let d = detail(&d);
    assert!(
        d.contains("new-plugin") && d.contains("other-plugin"),
        "{d}"
    );
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn collateral_change_beyond_first_page_detected() {
    // A long listing: the change is far down, after hundreds of entries.
    let r = setup(|pm, _| {
        for n in 0..400 {
            std::fs::write(pm.dir.join("plugins").join(format!("p{n:03}")), "1.0.0\n").unwrap();
        }
        pm.set_update("echo 1.1.0 > \"$P/demo-plugin\"; echo 1.0.1 > \"$P/p399\"\n");
    });
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch");
    assert!(detail(&d).contains("p399"), "{d:?}");
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn effect_set_member_verified_against_frozen_target() {
    // The step leaves the member below the approved target.
    let r = setup(|pm, _| pm.set_update("echo 1.0.5 > \"$P/demo-plugin\"\n"));
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch");
    assert!(
        detail(&d).contains("demo-plugin is at 1.0.5 after the step, not its approved 1.1.0"),
        "{d:?}"
    );
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn mismatched_pair_channel_caught_by_strict_verification() {
    // The candidate check follows stable (1.1.0); the updater follows beta.
    let r = setup(|pm, _| pm.set_update("echo 1.2.0-beta.1 > \"$P/demo-plugin\"\n"));
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch", "{d:?}");
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn installed_newer_than_target_is_mismatch_for_unpinned_too() {
    let r = setup(|pm, _| pm.set_update("echo 1.1.1 > \"$P/demo-plugin\"\n"));
    let (_, item, _) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch");
}

/// Makes `pm list` print the approved plugin, the end marker, then the
/// other plugin (review P18-C2).
fn rows_after_marker(pm: &Pm) {
    let path = pm.dir.join("pm");
    let text = std::fs::read_to_string(&path).unwrap();
    let new = text.replace(
        "for f in $P/*; do echo \"$(basename \"$f\") $(cat \"$f\")\"; done\n    [ -f $D/no_marker ] || echo \"-- end --\"",
        "echo \"demo-plugin $(cat $P/demo-plugin)\"\n    echo '-- end --'\n    echo \"other-plugin $(cat $P/other-plugin)\"",
    );
    assert_ne!(new, text);
    std::fs::write(path, new).unwrap();
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn listing_rows_after_the_end_marker_stop_before_dispatch() {
    let r = setup(|pm, _| rows_after_marker(pm));
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "needs_decision");
    assert!(
        detail(&d).contains("continues after its end marker"),
        "{d:?}"
    );
    assert_eq!(r.pm.updates(), 0);
}

#[test]
fn listing_end_marker_must_end_it() {
    use ud_core::plan::CollateralParser;
    let p = CollateralParser::Listing {
        line_regex: r"^(?P<name>\S+) (?P<version>\S+)$".into(),
        end_marker: Some("-- end --".into()),
    };
    let parse = |s: &str| ud_exec::parse_listing(&p, s);
    assert!(parse("a 1\n-- end --\n\n").is_ok());
    assert!(parse("a 1\n-- end --\nb 2\n").is_err());
    assert!(parse("a 1\n-- end --\n-- end --\n").is_err());
    assert!(parse("a 1\n-- end --\nerror: page 2 failed\n").is_err());
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn failed_step_still_checks_collateral() {
    let r = setup(|pm, _| {
        pm.set_update(
            "echo 1.1.0 > \"$P/demo-plugin\"; echo 9.0.0 > \"$P/other-plugin\"; exit 1\n",
        );
    });
    let (batch, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_mismatch", "{d:?}");
    let d = detail(&d);
    assert!(
        d.starts_with(
            "the step failed (exit 1); Changed something outside the approved set: other-plugin"
        ),
        "{d}"
    );
    assert_eq!(batch, "failed");
    assert!(r.store.active_holds().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn failed_step_with_clean_collateral_is_step_failed() {
    let r = setup(|pm, _| pm.set_update("exit 3\n"));
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "step_failed", "{d:?}");
    assert!(
        detail(&d).starts_with("exit 3; nothing outside the approved set changed"),
        "{d:?}"
    );
    assert!(r.store.active_holds().unwrap().is_empty());
}

/// Review P18-C3: the resources stay held while the collateral check after
/// a failed step runs.
#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn failed_step_keeps_holds_through_the_collateral_check() {
    use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
    struct Watch<'a> {
        store: Store,
        updated: std::sync::atomic::AtomicBool,
        held_during_list: &'a Mutex<Vec<usize>>,
    }
    #[async_trait::async_trait]
    impl Transport for Watch<'_> {
        async fn run(
            &self,
            host: &ud_core::hosts::HostSpec,
            argv: &[String],
            env: &FixedEnv,
            limit: usize,
            timeout: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            use std::sync::atomic::Ordering;
            if argv.get(1).map(String::as_str) == Some("list")
                && self.updated.load(Ordering::SeqCst)
            {
                let held = self.store.active_holds().unwrap().len();
                self.held_during_list.lock().unwrap().push(held);
            }
            if argv.get(1).map(String::as_str) == Some("update") {
                self.updated.store(true, Ordering::SeqCst);
            }
            LocalTransport.run(host, argv, env, limit, timeout).await
        }
    }
    let r = setup(|pm, _| pm.set_update("exit 3\n"));
    let seen = Mutex::new(Vec::new());
    let t = Watch {
        store: r.store.connection().unwrap(),
        updated: false.into(),
        held_during_list: &seen,
    };
    let (_, item, d) = go_with(&r, &registry("1.1.0"), &t).await;
    assert_eq!(item, "step_failed", "{d:?}");
    assert_eq!(*seen.lock().unwrap(), vec![1], "held while listing");
    assert!(r.store.active_holds().unwrap().is_empty());
}

/// Review P19-C1: a restart while the collateral check after a failed
/// step is pending reports the check as not done.
#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn interrupted_collateral_check_after_failure_is_reported() {
    use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
    struct Suspend<'a> {
        store: &'a Store,
        batch: &'a str,
        entered: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl Transport for Suspend<'_> {
        async fn run(
            &self,
            h: &ud_core::hosts::HostSpec,
            a: &[String],
            e: &FixedEnv,
            l: usize,
            t: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            if a.get(1).map(String::as_str) == Some("list")
                && self
                    .store
                    .batch_item(self.batch, "i1")
                    .unwrap()
                    .unwrap()
                    .state
                    == "checking_collateral"
            {
                self.entered.notify_one();
                return std::future::pending().await;
            }
            LocalTransport.run(h, a, e, l, t).await
        }
    }
    let r = setup(|pm, _| pm.set_update("echo 9.0.0 > \"$P/other-plugin\"; exit 1\n"));
    let clock = ud_core::clock::SystemClock;
    let fetch = registry("1.1.0");
    let transport = Suspend {
        store: &r.store,
        batch: &r.batch,
        entered: tokio::sync::Notify::new(),
    };
    let c = ctx(&r.store, &transport, &fetch, &clock);
    {
        let run = run_batch(&c, &r.batch);
        tokio::pin!(run);
        tokio::select! {
            result = &mut run => panic!("ended before the interruption: {result:?}"),
            _ = transport.entered.notified() => {}
        }
        assert_eq!(
            r.store.active_holds().unwrap().len(),
            1,
            "held during the check"
        );
    }
    let c = ctx(&r.store, &LocalTransport, &fetch, &clock);
    let recovered = ud_exec::recover(&c).await.unwrap();
    assert_eq!(
        recovered,
        [(r.batch.clone(), "i1".into(), "verify_unavailable".into())]
    );
    let row = r.store.batch_item(&r.batch, "i1").unwrap().unwrap();
    assert_eq!(row.state, "verify_unavailable");
    assert!(
        row.detail
            .unwrap()
            .contains("changes outside the approved set"),
        "the gap is named"
    );
    assert!(r.store.active_holds().unwrap().is_empty());
    assert_eq!(
        r.store.batch_state(&r.batch).unwrap().as_deref(),
        Some("failed")
    );
}

#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn failed_step_with_failed_listing_is_verify_unavailable() {
    let r = setup(|pm, _| pm.set_update("touch \"$D/list_fail\"; exit 7\n"));
    let (_, item, d) = go(&r, &registry("1.1.0")).await;
    assert_eq!(item, "verify_unavailable", "{d:?}");
    assert!(detail(&d).contains("exit 7"));
    assert!(r.store.active_holds().unwrap().is_empty());
}

/// A lease that lapses during the pre-dispatch checks dispatches nothing.
#[tokio::test]
async fn lease_lapse_before_dispatch_starts_nothing() {
    use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
    struct Lapse<'a> {
        clock: &'a ud_core::clock::TestClock,
        at: &'a str,
    }
    #[async_trait::async_trait]
    impl Transport for Lapse<'_> {
        async fn run(
            &self,
            h: &ud_core::hosts::HostSpec,
            a: &[String],
            e: &FixedEnv,
            l: usize,
            t: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            let result = LocalTransport.run(h, a, e, l, t).await;
            if a.get(1).map(String::as_str) == Some(self.at) {
                self.clock.advance(std::time::Duration::from_secs(60));
            }
            result
        }
    }
    for at in ["version", "outdated", "list"] {
        let r = setup(|_, _| {});
        let clock = clock_at(chrono::Utc::now());
        let t = Lapse { clock: &clock, at };
        let f = registry("1.1.0");
        let c = ctx(&r.store, &t, &f, &*clock);
        let out = run_batch(&c, &r.batch).await.unwrap();
        assert_eq!(out.items[0].1, "not_started", "{at}: {out:?}");
        assert_eq!(r.pm.updates(), 0);
        assert!(r.store.active_holds().unwrap().is_empty());
    }
}

/// Review P20-C1: a restart during the collateral check after a step that
/// exited 0 says the step ran and verification did not finish.
#[tokio::test]
#[ignore = "custom steps never run (DESIGN 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn interrupted_check_after_success_is_not_before_dispatch() {
    use ud_adapters::transport::{CmdOutput, FixedEnv, Transport, TransportError};
    struct Suspend<'a> {
        store: &'a Store,
        batch: &'a str,
        entered: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl Transport for Suspend<'_> {
        async fn run(
            &self,
            h: &ud_core::hosts::HostSpec,
            a: &[String],
            e: &FixedEnv,
            l: usize,
            t: std::time::Duration,
        ) -> Result<CmdOutput, TransportError> {
            if a.get(1).map(String::as_str) == Some("list")
                && self
                    .store
                    .batch_item(self.batch, "i1")
                    .unwrap()
                    .unwrap()
                    .state
                    == "step_done"
            {
                self.entered.notify_one();
                return std::future::pending().await;
            }
            LocalTransport.run(h, a, e, l, t).await
        }
    }
    let r = setup(|pm, _| {
        pm.set_update("echo 1.1.0 > \"$P/demo-plugin\"; echo 9.0.0 > \"$P/other-plugin\"\n")
    });
    let clock = ud_core::clock::SystemClock;
    let fetch = registry("1.1.0");
    let transport = Suspend {
        store: &r.store,
        batch: &r.batch,
        entered: tokio::sync::Notify::new(),
    };
    let c = ctx(&r.store, &transport, &fetch, &clock);
    {
        let run = run_batch(&c, &r.batch);
        tokio::pin!(run);
        tokio::select! {
            result = &mut run => panic!("ended before the interruption: {result:?}"),
            _ = transport.entered.notified() => {}
        }
    }
    let c = ctx(&r.store, &LocalTransport, &fetch, &clock);
    ud_exec::recover(&c).await.unwrap();
    let row = r.store.batch_item(&r.batch, "i1").unwrap().unwrap();
    assert_eq!(row.state, "needs_decision");
    let d = row.detail.unwrap();
    assert!(
        d.starts_with("interrupted after a step exited 0") && d.contains("did not finish"),
        "{d}"
    );
    assert_eq!(r.pm.updates(), 1, "nothing retried");
}
