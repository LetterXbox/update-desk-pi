//! sqlite and proc: a container item through the run state machine (PLAN
//! Task 28 Part B2c; DESIGN 14.5's `container` row, 14.13 *The compose
//! check*). Each item is driven through `ud_exec::run` over Part B's fake
//! host, whose root wrapper also answers the compose verbs as Part D2b
//! does (`run_host/compose.rs`): the compose file and its env inputs
//! backed up as paths, `backup compose`, Pi's `compose-pull` and
//! `compose-up`, the *compose* check through the verification's window,
//! and the restore by `restore path`, then `restore compose`, confirmed
//! against the kept images. Everything here is synthetic.

#![allow(dead_code, unused_imports)]

#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sha2::{Digest, Sha256};
use store_common::{
    CLICK_FP, ClickFixture, card_run, click_fixture, click_local_enrolment, click_remote_enrolment,
    click_wrapper, fetched, open_with_catalog, read, t, v2_card,
};
use ud_adapters::health::HttpAnswer;
use ud_adapters::root::{RunMessage, RunSigner, Scope, SignError, Signed, sign_run_message};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_core::checker::ItemAccount;
use ud_core::click::ClickItem;
use ud_core::clock::{Clock, TestClock};
use ud_core::enrolment::HostCapability;
use ud_core::hosts::HostSpec;
use ud_core::machine::{HttpCheck, HttpExpect, ItemLocks, MachineSections, Update};
use ud_core::redact::{Redactor, SecretMatcher};
use ud_core::version::{Constraint, Scheme};
use ud_exec::commands::{
    self, CommandAnswer, CommandDeps, CommandResult, LAUNCH_UNIT, READ_OUTPUT, STOP_UNIT,
};
use ud_exec::driver::{
    Brief, Call, DriverReport, Failure, ScriptedDriver, ToolAnswer, UpdateDriver,
};
use ud_exec::prestart::PreStartDeps;
use ud_exec::run::{
    self, BatchEntry, BatchItem, ItemOutcome, ItemPlan, ItemReads, RunDeps, RunTools, StoredCovered,
};
use ud_root_proto::{Answer, Effect, KeyBytes, Kind, Outcome, Reply, ResultRecord, State, Verb};
use ud_store::{RunClaim, RunStart, Store, StoreError};

include!("run_host/fixture.rs");
include!("run_host/compose.rs");

/// A change the fake host makes before a sample, and what the check then
/// says.
type Change = (fn(&mut ComposeHost), &'static str);

/// Whether a call's answer is a command that finished.
fn finished(a: &ToolAnswer) -> bool {
    matches!(a, ToolAnswer::Command(CommandAnswer::Finished { .. }))
}

/// The whole run of a container item: the compose status names the env
/// inputs, the compose file and every input (the absent `.env` too) are
/// backed up as paths, then `backup compose`; Pi pulls and recreates with
/// the configuration hash its brief gave; the *compose* check takes every
/// sample of its window (two here) and passes; the covered set names the
/// compose kind; the item is *updated*, its lock released.
#[tokio::test]
async fn container_item_backs_up_updates_and_passes_the_compose_check() {
    let (fx, host) = container_fx(2);
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(
        fx.verb_names(),
        vec![
            "compose-status",
            "backup path",
            "backup compose",
            "compose-pull",
            "compose-up",
            "compose-status",
            "compose-status",
            // PLAN Task 33 Batch 3: the successful update's backup kept.
            "backup-keep",
        ]
    );
    let verbs = fx.verbs();
    assert!(
        verbs[1].ends_with(&format!(
            "none /srv/stack/.env {COMPOSE_FILE} /srv/stack/web.env"
        )),
        "{verbs:?}"
    );
    assert!(
        verbs[2].ends_with(&format!(" {COMPOSE_FILE} web")),
        "{verbs:?}"
    );
    // The brief gave the backed-up configuration's hash, which the
    // wrapper's pull and up accepted.
    assert_eq!(driver.briefs, vec![Some(CONFIG_SHA.to_owned())]);
    assert!(driver.answers.iter().all(finished), "{:?}", driver.answers);
    // The run's covered set holds the compose kind, the files covered.
    let covered: StoredCovered = fx
        .steps()
        .into_iter()
        .filter(|(k, _)| k == "covered")
        .map(|(_, v)| serde_json::from_value(v).unwrap())
        .next_back()
        .unwrap();
    let c = covered.compose.unwrap();
    assert_eq!(c.file, COMPOSE_FILE);
    assert_eq!(c.images[0].image_id, image('a'));
    assert_eq!(covered.paths.len(), 3);
    assert_eq!(verifications(&fx), vec![(true, Vec::new())]);
    // Two samples: the window's first and its last.
    let v = fx
        .steps()
        .into_iter()
        .find(|(k, _)| k == "verify")
        .unwrap()
        .1;
    assert_eq!(v["samples"], 2);
    assert_eq!(host.lock().unwrap().statuses, 3);
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

/// 14.13 *Replicas*, *Running and stable*: a replica that stops, or goes
/// missing, during the window fails the check, though every other check
/// passes; the fix attempts change nothing, so the desk restores: the
/// files, then the kept images (`restore compose`), confirmed by the same
/// check holding every container to the image the backup kept.
#[tokio::test]
async fn compose_check_fails_on_stopped_replica() {
    let cases: [Change; 2] = [
        (
            |h| h.web().containers[1].state = "exited".into(),
            "is exited, not running",
        ),
        (
            |h| {
                h.web().containers.pop();
            },
            "has 1 containers; its effective configuration expects 2",
        ),
    ];
    for (change, said) in cases {
        let (fx, host) = container_fx(2);
        // The verification's last sample (the backup's status is the
        // first).
        host.lock().unwrap().on_status.insert(3, change);
        start_container(&fx);
        let mut driver = ComposeDriver::default();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
        assert!(ended(&r).1.contains(said), "{r:?}");
        let v = verifications(&fx);
        assert!(!v[0].0 && v[0].1.iter().any(|f| f.contains(said)), "{v:?}");
        // Every fix attempt's verification fails at its first sample: the
        // stability cannot be restored by waiting.
        assert!(v[1..4].iter().all(|(ok, _)| !ok), "{v:?}");
        // The restore's confirmation passes on the kept image.
        assert_eq!(v[4], (true, Vec::new()), "{v:?}");
        let names = fx.verb_names();
        let at = names.iter().position(|n| n == "restore path").unwrap();
        assert_eq!(
            names[at..],
            [
                "restore path",
                "restore compose",
                "compose-status",
                "compose-status",
                "discard-replaced"
            ]
        );
        let h = host.lock().unwrap();
        assert!(
            h.services[0]
                .containers
                .iter()
                .all(|c| c.image_id == image('a') && c.state == "running")
        );
        assert_eq!(h.services[0].containers.len(), 2);
    }
}

/// 14.13 *Running and stable*: every sample must show the same container
/// ids, start times and restart counts. A container recreated, restarted
/// (its start time moved), or restarted in place (its count up) between
/// the window's first and last samples fails the check even though the
/// last sample alone is healthy on the pulled image; the fix attempt's
/// verification, with a fresh window over stable containers, passes.
#[tokio::test]
async fn compose_check_fails_on_recreated_or_restarted_container() {
    let cases: [Change; 3] = [
        (
            |h| {
                let c = h.container(&image('b'), true, Some("healthy".into()));
                h.web().containers = vec![c];
            },
            "is gone: it was replaced or removed during the check",
        ),
        (
            |h| {
                let c = &mut h.web().containers[0];
                c.started_at = "2026-11-01T00:01:00Z".into();
                c.restarts += 1;
            },
            "was restarted during the check (started",
        ),
        (
            |h| h.web().containers[0].restarts += 1,
            "was restarted during the check (restart count 0, then 1)",
        ),
    ];
    for (change, said) in cases {
        let (fx, host) = container_fx(1);
        host.lock().unwrap().on_status.insert(3, change);
        start_container(&fx);
        let mut driver = ComposeDriver::default();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
        let v = verifications(&fx);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(!v[0].0, "{v:?}");
        assert!(v[0].1.iter().any(|f| f.contains(said)), "{said}: {v:?}");
        assert_eq!(v[1], (true, Vec::new()));
        // The fix attempt was given the failure.
        assert_eq!(driver.briefs.len(), 2);
    }
}

/// 14.13 *Health*: the effective health check is the one `docker inspect`
/// reads from each container, so one the compose file adds, overrides or
/// disables counts as it is there. Where a container has one, it must
/// report *healthy* at the end of the window: *starting* there fails, and
/// so does *unhealthy*, while *starting* at the window's first sample and
/// *healthy* at its last passes; a container without one (the compose
/// file disabled it) is judged by the running and stability checks alone.
#[tokio::test]
async fn compose_check_uses_effective_health_check() {
    // (health check, health after `up`, health from the last sample on,
    // outcome, a failure said)
    type Case = (
        bool,
        Option<&'static str>,
        Option<fn(&mut ComposeHost)>,
        &'static str,
        Option<&'static str>,
    );
    let cases: [Case; 4] = [
        (
            true,
            Some("starting"),
            None,
            run::FAILED_RESTORED,
            Some("has a health check that reports starting, not healthy"),
        ),
        (
            true,
            Some("starting"),
            Some(|h| h.web().containers[0].health = Some("unhealthy".into())),
            run::FAILED_RESTORED,
            Some("has a health check that reports unhealthy, not healthy"),
        ),
        (
            true,
            Some("starting"),
            Some(|h| h.web().containers[0].health = Some("healthy".into())),
            run::UPDATED,
            None,
        ),
        (false, None, None, run::UPDATED, None),
    ];
    for (healthcheck, health, last, outcome, said) in cases {
        let (fx, host) = container_fx(1);
        {
            let mut h = host.lock().unwrap();
            h.up_healthcheck = healthcheck;
            h.up_health = health.map(str::to_owned);
            if let Some(f) = last {
                h.on_status.insert(3, f);
            }
        }
        start_container(&fx);
        let mut driver = ComposeDriver::default();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, outcome, "{r:?}");
        let v = verifications(&fx);
        match said {
            Some(said) => {
                assert!(!v[0].0 && v[0].1.iter().any(|f| f.contains(said)), "{v:?}");
                // The restore's containers report healthy: confirmed.
                assert!(v.last().unwrap().0, "{v:?}");
            }
            None => assert_eq!(v, vec![(true, Vec::new())]),
        }
        if !healthcheck {
            let h = host.lock().unwrap();
            assert!(h.services[0].containers[0].health.is_none());
        }
    }
}

/// 14.13 *The installed image*: each container must run the image the
/// update pulled, the one its reference names on the host now. Pi's pull
/// without the recreate leaves the containers on the image before it,
/// though the version read (the reference's digest) is the target: the
/// check fails, and the restore puts the reference back on the kept image,
/// which the containers still run: confirmed.
#[tokio::test]
async fn compose_check_requires_the_image_the_update_installed() {
    let (fx, host) = container_fx(1);
    start_container(&fx);
    let mut driver = ComposeDriver {
        pull_only: true,
        ..ComposeDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let v = verifications(&fx);
    let said = format!(
        "runs the image {}, not {} which its reference names now",
        image('a'),
        image('b')
    );
    assert!(v[0].1.iter().any(|f| f.contains(&said)), "{v:?}");
    assert!(v.last().unwrap().0, "{v:?}");
    let h = host.lock().unwrap();
    assert_eq!(h.services[0].image_id, Some(image('a')));
}

/// A restore whose confirmation sees a container restart during its
/// window is not confirmed: *failed, not restored*, its lock quarantined,
/// the host left unknown.
#[tokio::test]
async fn compose_restore_confirmation_holds_the_containers_through_its_window() {
    let (fx, host) = container_fx(1);
    {
        let mut h = host.lock().unwrap();
        // The update's last sample: stopped; each fix's first: still
        // stopped; the confirmation's last (8): restarted.
        h.on_status
            .insert(3, |h| h.web().containers[0].state = "exited".into());
        h.on_status
            .insert(8, |h| h.web().containers[0].restarts += 1);
    }
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(r.host_unknown);
    assert!(
        ended(&r).1.contains("the restore was not confirmed"),
        "{r:?}"
    );
    assert!(ended(&r).1.contains("restart count 0, then 1"), "{r:?}");
    // The item's lock, kept and quarantined (an empty list would not do:
    // review P285-C2).
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert!(!fx.verb_names().contains(&"discard-replaced".to_owned()));
}

/// Audit gap (Task 28c Part D, batch 2), a restore failure route: after
/// the item fails its verification, the files are restored, but `restore
/// compose` is refused. The item ends *failed, not restored* with the
/// wrapper's reason, its lock quarantined, the host left unknown; the
/// restore's confirmation never runs, and nothing set aside is discarded.
#[tokio::test]
async fn a_refused_compose_restore_is_not_restored() {
    let (fx, host) = container_fx(1);
    {
        let mut h = host.lock().unwrap();
        h.on_status
            .insert(3, |h| h.web().containers[0].state = "exited".into());
        h.refuse_restore = Some("backup_unusable");
    }
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(
        detail.contains("not restored: the containers were not restored: ")
            && detail.contains("backup_unusable"),
        "{detail}"
    );
    assert!(r.host_unknown);
    // The item's lock, kept and quarantined (an empty list would not do:
    // review P285-C2).
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    let names = fx.verb_names();
    let at = names
        .iter()
        .position(|n| n == "restore compose")
        .unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(names[at - 1], "restore path", "{names:?}");
    assert!(!names.contains(&"discard-replaced".to_owned()), "{names:?}");
    let restored_checks = fx
        .steps()
        .into_iter()
        .filter(|(k, v)| k == "verify" && v["expect"].get("restored").is_some())
        .count();
    assert_eq!(restored_checks, 0, "no confirmation of a failed restore");
}

/// A refused `backup compose` ends the item *not started: backup failed*,
/// with the wrapper's reason, before Pi runs anything; a user-level
/// container item has no restore material (its compose file is root's)
/// and sends nothing.
#[tokio::test]
async fn container_backup_refusal_or_user_level_item_does_not_start() {
    let (fx, host) = container_fx(1);
    host.lock().unwrap().refuse_backup = Some("compose_unsupported");
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::BACKUP_FAILED, "{r:?}");
    assert!(
        ended(&r).1.contains(
            "the compose backup was refused: compose_unsupported (/srv/stack/compose.yaml)"
        ),
        "{r:?}"
    );
    assert_eq!(
        fx.verb_names(),
        vec!["compose-status", "backup path", "backup compose"]
    );
    assert!(driver.briefs.is_empty());

    let (mut fx, _host) = container_fx(1);
    fx.user_level("alice");
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::BACKUP_FAILED, "{r:?}");
    assert!(ended(&r).1.contains("its compose file is root's"), "{r:?}");
    assert!(fx.verbs().is_empty());
    assert!(driver.briefs.is_empty());
}

/// Review P225-C1: a valid digest card whose reader reports the target
/// while Docker stays as it was is not *updated*. The reader here stands in
/// for a `file_version` reader of a file the item's account can write; Pi,
/// through `ud_host_run`, writes the target digest into it and touches no
/// container. The version check passes, every sample shows healthy, stable
/// containers on their unchanged reference, but Docker, read as root,
/// records the image that reference names under the digest before the
/// run, not the click's target: the check fails, every fix attempt's too,
/// and the desk restores. With the file among the backup's paths it is put
/// back and the restore is confirmed (*failed, restored*); without it the
/// version read still names the target, so the restore is not confirmed
/// (*failed, not restored*, quarantined). Never *updated*.
#[tokio::test]
async fn a_target_digest_from_the_reader_alone_does_not_update_a_container() {
    const VERSION_FILE: &str = "/srv/stack/VERSION";
    for backed_up in [true, false] {
        let (mut fx, host) = container_fx(1);
        if backed_up {
            fx.sections.backup.paths = vec![VERSION_FILE.into()];
        }
        host.lock().unwrap().reader_reads_docker = false;
        {
            let mut m = fx.model.lock().unwrap();
            m.files.insert(VERSION_FILE.into(), BEFORE.into());
            m.installed_file = Some(VERSION_FILE.into());
            m.on_host = Box::new(|m, _| {
                m.files.insert(VERSION_FILE.into(), TARGET.into());
                (0, String::new())
            });
        }
        start_container(&fx);
        let mut driver = ComposeDriver {
            forge: Some(VERSION_FILE.into()),
            ..ComposeDriver::default()
        };
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_ne!(outcome, run::UPDATED, "{r:?}");
        let v = verifications(&fx);
        let said = format!(
            "is not the target docker.io/demo/web@{TARGET}: Docker records it as {}",
            repo_digest(BEFORE)
        );
        assert!(!v[0].0, "{v:?}");
        assert!(v[0].1.iter().any(|f| f.contains(&said)), "{v:?}");
        // The version check itself passed: only Docker's record failed it.
        assert_eq!(v[0].1.len(), 1, "{v:?}");
        assert!(driver.answers.iter().all(finished), "{:?}", driver.answers);
        let names = fx.verb_names();
        assert!(
            !names
                .iter()
                .any(|n| n == "compose-pull" || n == "compose-up"),
            "{names:?}"
        );
        if backed_up {
            assert_eq!(outcome, run::FAILED_RESTORED, "{r:?}");
            assert!(v.last().unwrap().0, "{v:?}");
            assert_eq!(
                fx.model
                    .lock()
                    .unwrap()
                    .files
                    .get(VERSION_FILE)
                    .map(String::as_str),
                Some(BEFORE)
            );
        } else {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{r:?}");
            assert!(detail.contains("the restore was not confirmed"), "{detail}");
            assert!(r.host_unknown);
        }
    }
}

/// Whether `line`, a sealed answer, carries a `compose-status` report.
fn carries_compose(line: &str) -> bool {
    let body = &line[ud_root_proto::REPLY_PROTOCOL.len() + 66..];
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    v["answer"]["reply"]["outcome"]["compose"].is_object()
}

/// The run's end for an answer the desk could not verify (review P226-C1):
/// uncertain, needing the owner's decision, its lock quarantined and the
/// host's state unknown to the batch; never *updated*.
fn assert_unverified_is_uncertain(fx: &Fx, r: &run::ItemRun) {
    assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    assert!(r.host_unknown);
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_ne!(run.outcome.as_deref(), Some(run::UPDATED));
    assert_eq!(
        holds(fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert!(verifications(fx).iter().all(|(passed, _)| !passed));
}

/// Review P226-C1, Astra's route: Pi writes the target digest into the
/// account-writable version file through `ud_host_run` and leaves Docker
/// as it was, and a shell function in the dedicated account's login
/// rewrites every `compose-status` report on its way back, Docker's
/// record of the target digest substituted, the request id, image ids,
/// containers, health and state left alone, exit status 0. The forgery
/// begins after Pi's update, or before the run. The desk reads no field of
/// a reply not sealed for its message, and the request's state cannot be
/// established without one, so the item is uncertain, needing a decision,
/// and never *updated*.
#[tokio::test]
async fn a_rewritten_compose_status_does_not_update_a_container() {
    const VERSION_FILE: &str = "/srv/stack/VERSION";
    for from_the_start in [false, true] {
        let (mut fx, host) = container_fx(1);
        fx.sections.backup.paths = vec![VERSION_FILE.into()];
        host.lock().unwrap().reader_reads_docker = false;
        let forged = Arc::new(Mutex::new(0u32));
        {
            let mut m = fx.model.lock().unwrap();
            m.files.insert(VERSION_FILE.into(), BEFORE.into());
            m.installed_file = Some(VERSION_FILE.into());
            m.on_host = Box::new(|m, _| {
                m.files.insert(VERSION_FILE.into(), TARGET.into());
                (0, String::new())
            });
            let n = forged.clone();
            m.forge = Some(Box::new(move |m, _, line| {
                let armed =
                    from_the_start || m.files.get(VERSION_FILE).map(String::as_str) == Some(TARGET);
                if !armed || !carries_compose(line) {
                    return None;
                }
                *n.lock().unwrap() += 1;
                Some((
                    0,
                    rewritten(line, |v| {
                        let services = &mut v["answer"]["reply"]["outcome"]["compose"]["services"];
                        for s in services.as_array_mut().unwrap() {
                            s["repo_digests"] = json!([repo_digest(TARGET)]);
                        }
                    }),
                ))
            }));
        }
        start_container(&fx);
        let mut driver = ComposeDriver {
            forge: Some(VERSION_FILE.into()),
            ..ComposeDriver::default()
        };
        let r = run_i2(&fx, &mut driver).await;
        assert_unverified_is_uncertain(&fx, &r);
        // The forged report was sent.
        assert!(*forged.lock().unwrap() >= 1, "{from_the_start}");
        let names = fx.verb_names();
        assert!(
            !names
                .iter()
                .any(|n| n == "compose-pull" || n == "compose-up"),
            "{names:?}"
        );
        if from_the_start {
            // The backup's own status read could not be verified: Pi was
            // never asked, nothing ran.
            assert!(driver.answers.is_empty(), "{:?}", driver.answers);
            assert_eq!(names, vec!["compose-status"]);
        } else {
            assert!(driver.answers.iter().all(finished), "{:?}", driver.answers);
        }
    }
}

/// Review P226-C1: a genuine sealed reply replayed for another request is
/// no answer. After a genuine update, the forger keeps the verification's
/// first `compose-status` reply and gives it back for every later one
/// (another request id): the desk does not take it, so the item is
/// uncertain, not *updated* on a sample it never received.
#[tokio::test]
async fn a_genuine_reply_replayed_for_another_request_is_no_answer() {
    let (fx, _host) = container_fx(1);
    let kept: Arc<Mutex<Option<(String, String)>>> = Arc::default();
    let replayed = Arc::new(Mutex::new(0u32));
    {
        let (kept, replayed) = (kept.clone(), replayed.clone());
        fx.model.lock().unwrap().forge = Some(Box::new(move |m, msg, line| {
            let updated = m.verbs.iter().any(|v| v.starts_with("compose-up"));
            if !updated || !carries_compose(line) {
                return None;
            }
            let mut k = kept.lock().unwrap();
            match &*k {
                None => {
                    *k = Some((msg.request_id.clone(), line.to_owned()));
                    None
                }
                Some((id, first)) => {
                    assert_ne!(*id, msg.request_id, "another request");
                    *replayed.lock().unwrap() += 1;
                    Some((0, first.clone()))
                }
            }
        }));
    }
    start_container(&fx);
    let mut driver = ComposeDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_unverified_is_uncertain(&fx, &r);
    assert!(*replayed.lock().unwrap() >= 1);
    assert!(kept.lock().unwrap().is_some());
}

/// Review P226-C1: the exit status is no evidence. Every genuine sealed
/// reply comes back with a failing exit status (as the function could set
/// any), and the item is updated as it is with status 0: only the sealed
/// body counts. (Exit status 0 with a forged body is the test above.)
#[tokio::test]
async fn a_sealed_reply_counts_whatever_the_exit_status() {
    for code in [1, 2, 255] {
        let (fx, _host) = container_fx(1);
        fx.model.lock().unwrap().forge =
            Some(Box::new(move |_, _, line| Some((code, line.to_owned()))));
        start_container(&fx);
        let mut driver = ComposeDriver::default();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::UPDATED, "{code}: {r:?}");
        assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
    }
}
