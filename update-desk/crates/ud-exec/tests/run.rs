//! sqlite and proc: the run state machine (PLAN Task 28 Part B; DESIGN
//! 14.5 *Steps*, *Coverage*, *Backups*, *Restore*, 5.7). Each item is
//! driven through `ud_exec::run` over a fake host that answers the account
//! launcher, poll, stop and output scripts as a systemd host would, and
//! the root wrapper's `act`, `status` and `cancel` as Part D's verbs answer
//! (their outcomes in the shapes `Outcome::valid` admits). A scripted
//! driver stands where Pi will (Part C). Everything here is synthetic.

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

// ---------------------------------------------------------------------------
// The steps.

/// The whole run, in order: the backup of the item's packages, Pi's
/// update, the desk's verification (version, unit, listener, URL), the
/// record of each step, and the lock released.
#[tokio::test]
async fn verified_update_runs_backup_update_verify_in_order() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        report: DriverReport {
            outcome: "updated".into(),
            summary: "upgraded demo-agent".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert!(!r.host_unknown);
    assert_eq!(
        fx.verb_names(),
        vec![
            // PLAN Task 33 Batch 3: the checks sampled before the backup.
            "service status",
            "backup apt",
            "apt-plan",
            "apt-upgrade",
            "deb-installed",
            "service status",
            // Review P325-C1: the baseline after the update.
            "deb-installed",
            // The successful update's backup kept.
            "backup-keep"
        ]
    );
    let m = fx.model.lock().unwrap();
    assert_eq!(
        m.http_calls,
        vec![("demo-remote.example".into(), 8080, "/health".into())]
    );
    // P204's note on P202-C2: the verification's version reads go through
    // the item's checked login.
    let login = commands::login_for(&fx.remote, "update-desk").unwrap();
    assert!(!m.installed_logins.is_empty());
    assert!(m.installed_logins.iter().all(|l| *l == login));
    drop(m);
    let kinds: Vec<String> = fx.steps().into_iter().map(|s| s.0).collect();
    assert_eq!(
        kinds,
        vec![
            "inventory",
            "backup",
            // PLAN Task 33 Batch 3: the checks sampled before the backup.
            "backup",
            "covered",
            "backup",
            "update",
            "update",
            "verify",
            // Review P325-C1: the baseline after the update.
            "backup",
            "inventory",
            // The successful update's backup kept.
            "backup",
            "report"
        ]
    );
    let backup: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "backup")
        .map(|s| s.1)
        .collect();
    assert_eq!(backup[1]["phase"], json!("checks"), "{backup:?}");
    assert_eq!(backup[1]["passed"], json!(true), "{backup:?}");
    assert_eq!(backup[3]["phase"], json!("baseline"), "{backup:?}");
    assert_eq!(backup[3]["packages"]["demo-agent"], json!("1.3.0"));
    assert_eq!(backup[4], json!({ "phase": "kept", "ok": true }));
    // The covered set in the record is the host's manifest.
    let covered: StoredCovered =
        serde_json::from_str(&fx.store().run_covered(RUN).unwrap().unwrap()).unwrap();
    assert_eq!(
        Some(covered.manifest_sha256.clone()),
        fx.model.lock().unwrap().manifest
    );
    assert_eq!(covered.packages["demo-agent"].as_deref(), Some("1.2.0"));
    // Desk calls are marked in the ledger; Pi's are its own.
    let calls: Vec<String> = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .map(|c| c.tool_call_id)
        .collect();
    // Review P226: the version's root read, then the unit's status.
    assert_eq!(
        calls,
        vec![
            "desk:pre-backup:1",
            "desk:backup:2",
            "p1",
            "p2",
            "desk:installed:3",
            "desk:health:4",
            "desk:baseline:5",
            "desk:backup-keep:6"
        ]
    );
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(
        (run.state.as_str(), run.outcome.as_deref()),
        ("ended", Some("updated"))
    );
    assert!(holds(&fx).is_empty(), "the lock was released");
}

#[tokio::test]
async fn backup_failure_changes_nothing() {
    let fx = fx();
    fx.start();
    fx.model
        .lock()
        .unwrap()
        .refuse_backup
        .insert("demo-agent".into(), "no_restore_material");
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::BACKUP_FAILED);
    assert!(detail.contains("not started: backup failed"), "{detail}");
    assert!(
        detail.contains("no .deb of its installed version"),
        "{detail}"
    );
    // Only the backup reached the host; Pi was never asked.
    assert_eq!(fx.verb_names(), vec!["backup apt"]);
    assert!(driver.answers.is_empty());
    assert!(fx.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    assert!(holds(&fx).is_empty(), "the lock was released");
    assert!(!r.host_unknown);
}

#[tokio::test]
async fn backup_restart_failure_quarantines() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.sections.backup.stop_unit = true;
    fx.start();
    fx.model.lock().unwrap().start_fails = true;
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::BACKUP_FAILED_SERVICE_NOT_RESTARTED);
    assert!(detail.contains("did not start again"), "{detail}");
    // Review P329-2: the package backup first, then the guarded stop and
    // start, each with the backed-up state.
    assert_eq!(
        fx.verb_names(),
        vec![
            "service status",
            "backup apt",
            "service stop",
            "service start"
        ]
    );
    let m = fx.model.lock().unwrap();
    let guarded: Vec<&str> = m.vectors.iter().map(|(v, _)| v.as_str()).collect();
    assert_eq!(
        guarded,
        [
            "service stop demo-agent.service",
            "service start demo-agent.service"
        ]
    );
    drop(m);
    assert!(driver.answers.is_empty(), "Pi was never asked");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert_eq!(
        fx.store().run(RUN).unwrap().unwrap().outcome.as_deref(),
        Some(run::BACKUP_FAILED_SERVICE_NOT_RESTARTED)
    );
}

/// 14.5 *Coverage*: a verb whose effect set names a package the run's
/// backup does not cover is preceded by the desk's own backup of it; one
/// that cannot be covered is refused with the reason and never sent. Pi's
/// own `backup` and a desk call id are refused too.
#[tokio::test]
async fn uncovered_effect_extended_or_refused() {
    let fx = fx();
    fx.start();
    fx.model
        .lock()
        .unwrap()
        .refuse_backup
        .insert("libblocked".into(), "no_restore_material");
    let install = |pkg: &str| Effect {
        package: pkg.into(),
        installed: None,
        candidate: Some("1.0".into()),
    };
    let mut driver = ScriptedDriver {
        update: vec![
            Call::root(
                "p1",
                Verb::AptInstall(vec!["libnew".into()]),
                Some(vec![install("libnew")]),
            ),
            Call::root(
                "p2",
                Verb::AptInstall(vec!["libblocked".into()]),
                Some(vec![install("libblocked")]),
            ),
            Call::root(
                "p3",
                Verb::BackupApt {
                    key: fx.items[1].item_key.clone(),
                    prev: None,
                    packages: vec!["libother".into()],
                },
                None,
            ),
            Call::host("desk:mine", "true"),
        ],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    // Covered first, then admitted and signed.
    let verbs = fx.verbs();
    assert!(
        verbs[1].starts_with("backup apt ") && verbs[1].ends_with(" libnew"),
        "{verbs:?}"
    );
    assert_eq!(verbs[2], "apt-install libnew");
    // The blocked one: its backup was asked and refused; the verb was not
    // sent, and Pi was told why.
    assert!(verbs[3].ends_with(" libblocked"), "{verbs:?}");
    assert!(!verbs.iter().any(|v| v == "apt-install libblocked"));
    let answers: Vec<&ToolAnswer> = driver.answers.iter().map(|a| &a.1).collect();
    assert!(matches!(
        answers[0],
        ToolAnswer::Command(CommandAnswer::Finished { .. })
    ));
    match answers[1] {
        ToolAnswer::Refused(why) => {
            assert!(why.contains("apt-install"), "{why}");
            assert!(
                why.contains("libblocked cannot be added to the run's backup"),
                "{why}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(answers[2], ToolAnswer::Refused(w) if w.contains("desk's own step")));
    assert!(matches!(answers[3], ToolAnswer::Refused(w) if w.contains("the desk's own")));
    // Neither refusal is in the ledger.
    let ids: Vec<String> = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .map(|c| c.tool_call_id)
        .collect();
    assert!(
        !ids.iter()
            .any(|i| i == "p2" || i == "p3" || i == "desk:mine"),
        "{ids:?}"
    );
    // The new package is covered as absent, so a restore removes it.
    let covered: StoredCovered =
        serde_json::from_str(&fx.store().run_covered(RUN).unwrap().unwrap()).unwrap();
    assert_eq!(covered.packages.get("libnew"), Some(&None));
    // Nothing upgraded demo-agent: verification failed, and the restore
    // removed the new package.
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert!(!fx.model.lock().unwrap().debs.contains_key("libnew"));
}

/// 14.5 *Coverage*: a change outside what the backup covers is reported on
/// the item, whatever the verification result.
#[tokio::test]
async fn changed_beyond_backup_reported() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().on_host = Box::new(|m, cmd| {
        if cmd.contains("pip") {
            // Something the account's command changed that no verb did.
            m.debs.insert("libdemo".into(), "2.1".into());
        }
        (0, "done\n".into())
    });
    let mut calls = upgrade_calls();
    calls.push(Call::host("p3", "pip install --user demo-helper"));
    let mut driver = ScriptedDriver {
        update: calls,
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED);
    assert!(
        detail.contains("changed beyond the backup: libdemo: amd64 2.0 ii -> amd64 2.1 ii"),
        "{detail}"
    );
    // The item's own package changed too, but it is covered.
    assert!(!detail.contains("demo-agent:"), "{detail}");
    let beyond: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "beyond_backup")
        .map(|s| s.1)
        .collect();
    assert_eq!(
        beyond,
        vec![json!({ "changed": ["libdemo: amd64 2.0 ii -> amd64 2.1 ii"] })]
    );
}

/// 14.5 step 4: the `http` check follows no redirect; a 3xx fails, the fix
/// attempts cannot change it, and the item is restored.
#[tokio::test]
async fn health_redirect_fails() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    fx.model.lock().unwrap().redirect_when_changed = true;
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        report: DriverReport {
            outcome: "updated".into(),
            summary: "all good".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(detail.contains("redirect (302)"), "{detail}");
    // Three fix attempts were each given the failure.
    assert_eq!(driver.failures.len(), 3);
    assert!(
        driver.failures[0]
            .checks
            .iter()
            .any(|c| c.contains("redirect"))
    );
    // The restore, after the health unit was stopped, then started.
    let names = fx.verb_names();
    let at = names.iter().position(|n| n == "restore apt").unwrap();
    assert_eq!(names[at - 1], "service stop");
    assert_eq!(names[at + 1], "service start");
    // Pi's report said "updated"; the desk did not take it.
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
}

/// Audit gap (Task 28c Part D, batch 2), a restore failure route: the item
/// fails its verification and its packages are put back, but the health
/// unit does not start after the restore. The item ends *failed, not
/// restored* with the reason, its lock quarantined; the restore's
/// confirmation never runs. (The card does not stop the unit for its
/// backup, so the restore's is the run's only `service start`.)
#[tokio::test]
async fn a_health_unit_that_does_not_start_after_the_restore_is_not_restored() {
    let mut fx = fx();
    with_health(&mut fx);
    assert!(!fx.sections.backup.stop_unit);
    fx.start();
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.start_fails = true;
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        report: DriverReport {
            outcome: "updated".into(),
            summary: "all good".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("not restored: the health unit did not start after the restore: "),
        "{detail}"
    );
    assert!(detail.contains("service_failed"), "{detail}");
    assert!(r.host_unknown);
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    let names = fx.verb_names();
    let starts: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| *n == "service start")
        .map(|(i, _)| i)
        .collect();
    let at = names.iter().position(|n| n == "restore apt").unwrap();
    assert_eq!(starts, vec![at + 1], "{names:?}");
    assert_eq!(names[at - 1], "service stop", "{names:?}");
    // The packages were put back; the confirmation did not run.
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    let restored_checks = fx
        .steps()
        .into_iter()
        .filter(|(k, v)| k == "verify" && v["expect"].get("restored").is_some())
        .count();
    assert_eq!(restored_checks, 0, "no confirmation of a failed restore");
}

/// The installed version must be within the card's pin, not only newer
/// than the target.
#[tokio::test]
async fn pin_violation_fails_verification() {
    let mut fx = fx();
    fx.sections.upstream.pin = Some(Constraint::parse(Scheme::Debian, "<1.4").unwrap());
    fx.start();
    let past = vec![Effect {
        package: "demo-agent".into(),
        installed: Some("1.2.0".into()),
        candidate: Some("1.4.1".into()),
    }];
    let mut driver = ScriptedDriver {
        update: vec![Call::root(
            "p1",
            Verb::AptUpgrade(vec!["demo-agent".into()]),
            Some(past),
        )],
        report: DriverReport {
            outcome: "updated".into(),
            summary: "1.4.1 is newer".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED);
    assert!(detail.contains("outside the card's pin <1.4"), "{detail}");
    let fails = &driver.failures[0].checks;
    // Owner decision 53: the check names the rule, not the version read.
    assert!(
        fails[0].contains("the installed version is outside the card's pin <1.4"),
        "{fails:?}"
    );
    assert!(!fails.iter().any(|c| c.contains("1.4.1")), "{fails:?}");
    assert_eq!(
        fx.model.lock().unwrap().installed.as_deref(),
        Some("1.2.0"),
        "restored"
    );
}

/// Part A's `failed_account_command_reaches_fix_with_its_result`, the fix
/// half: the failed command's result, redacted as the ledger holds it, is
/// what the fix attempt is given; the fix then succeeds.
#[tokio::test]
async fn failed_account_command_reaches_fix_with_its_result() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().on_host = Box::new(|m, cmd| {
        if cmd.contains("--fix") {
            m.installed = Some("1.3.0".into());
            m.debs.insert("demo-agent".into(), "1.3.0".into());
            return (0, "fixed\n".into());
        }
        (100, format!("E: lock held\ntoken {SECRET}\n"))
    });
    let mut driver = ScriptedDriver {
        update: vec![Call::host("p1", "demo-agent-update")],
        fixes: vec![vec![Call::host("p2", "demo-agent-update --fix")]],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    // Review P329-11: an account command changed a root package outside
    // any wrapper package operation, so the verified update's state is not
    // the one the ledger establishes: a mismatch, quarantined, not
    // *updated*. The fix attempt was still told the failed command.
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    assert_eq!(driver.failures.len(), 1);
    let f = &driver.failures[0];
    assert_eq!(f.attempt, 1);
    assert!(
        f.checks[0].contains("older than the target 1.3.0"),
        "{:?}",
        f.checks
    );
    let call = &f.calls[0];
    assert_eq!(
        (call.tool_call_id.as_str(), call.tool.as_str()),
        ("p1", "host")
    );
    let h = match &call.answer {
        ToolAnswer::Command(CommandAnswer::Finished { result, .. }) => match &**result {
            CommandResult::Host(h) => h.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(h.exit_status.as_deref(), Some("100"));
    assert_eq!(h.output, "E: lock held\ntoken [REDACTED]\n");
    // The ledger holds the same result.
    let row = &fx.store().run_commands(RUN).unwrap()[1];
    let stored: CommandResult = serde_json::from_str(row.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(stored, CommandResult::Host(h));
    // The fix window moved the budget forward.
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.outcome.as_deref(), Some(run::FAILED_NOT_RESTORED));
}

/// Part A's `surviving_process_makes_item_uncertain_no_restore`, the
/// restore half: a command the desk cannot establish as finished makes the
/// item uncertain; no fix and no restore start, the lock stays
/// quarantined, and the host's state is unknown to the batch.
#[tokio::test]
async fn surviving_process_makes_item_uncertain_no_restore() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().on_host = Box::new(|_, cmd| {
        if cmd == "hang" {
            (-1, String::new())
        } else {
            (0, String::new())
        }
    });
    let mut driver = ScriptedDriver {
        update: vec![Call::host("p1", "hang"), Call::host("p2", "true")],
        fixes: vec![vec![Call::host("f1", "true")]],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    assert!(r.host_unknown);
    // The second call was refused (its step's time had passed meanwhile,
    // and the ledger admits nothing for an uncertain run); no fix was asked.
    assert!(driver.failures.is_empty());
    assert!(
        matches!(
            &driver.answers[1].1,
            ToolAnswer::Refused(_) | ToolAnswer::Command(CommandAnswer::Refused(_))
        ),
        "{:?}",
        driver.answers
    );
    assert_eq!(fx.store().run_commands(RUN).unwrap().len(), 2);
    // Only the backup went to the wrapper: no restore, no verification.
    assert_eq!(fx.verb_names(), vec!["backup apt"]);
    assert_eq!(fx.store().run(RUN).unwrap().unwrap().state, "uncertain");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// 14.5 step 5: at most 3 attempts, and none starts after the 20-minute
/// window; the window bounds Pi's calls, not the desk's restore.
#[tokio::test]
async fn fix_attempts_are_bounded_by_count_and_window() {
    let fx = fx();
    fx.start();
    let clock = fx.clock.clone();
    // Each slow command takes 11 minutes: within its own deadline and the
    // grace after it (review P204-C3), but two of them use up the
    // 20-minute fix window.
    fx.model.lock().unwrap().on_host = Box::new(move |_, cmd| {
        if cmd == "slow" {
            clock.advance(Duration::from_secs(11 * 60));
        }
        (1, String::new())
    });
    let mut driver = ScriptedDriver {
        fixes: vec![
            vec![
                Call::host("f1", "slow"),
                Call::host("f1a", "slow"),
                Call::host("f1b", "late"),
            ],
            vec![Call::host("f2", "true")],
        ],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(driver.failures.len(), 1, "no attempt after the window");
    assert!(matches!(&driver.answers[2].1, ToolAnswer::Refused(w) if w.contains("time is over")));
    assert_eq!(
        fx.model.lock().unwrap().host_commands,
        vec!["slow".to_owned(), "slow".to_owned()]
    );
    // Review P328: no package operation ran (the driver's commands ran
    // as the item's account, which changes no package), so the restore
    // starts from the backed-up state and sends no package restore.
    assert_eq!(package_restores_all(&fx), 0);

    // Review P205-C2: a coverage backup that ends after the fix window
    // does not carry Pi's verb past it: the verb is neither admitted nor
    // sent, and nothing after it is.
    let fx = self::fx();
    fx.start();
    let clock = fx.clock.clone();
    {
        let mut m = fx.model.lock().unwrap();
        m.on_host = Box::new(move |_, cmd| {
            if cmd == "slow" {
                clock.advance(Duration::from_secs(11 * 60));
            }
            (1, String::new())
        });
        // Asked at about 11 minutes, it ends at about 21.
        m.slow_backup = Some(("libslow".into(), Duration::from_secs(10 * 60)));
    }
    let mut driver = ScriptedDriver {
        fixes: vec![vec![
            Call::host("f1", "slow"),
            Call::root(
                "f1-install",
                Verb::AptInstall(vec!["libslow".into()]),
                Some(vec![Effect {
                    package: "libslow".into(),
                    installed: None,
                    candidate: Some("1.0".into()),
                }]),
            ),
            Call::host("f1-late", "late"),
        ]],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let fix: Vec<&ToolAnswer> = driver
        .answers
        .iter()
        .filter(|a| a.0 == "fix-1")
        .map(|a| &a.1)
        .collect();
    assert!(
        matches!(fix[1], ToolAnswer::Refused(w) if w.contains("time is over")),
        "{fix:?}"
    );
    assert!(matches!(fix[2], ToolAnswer::Refused(w) if w.contains("time is over")));
    let verbs = fx.verbs();
    assert!(
        verbs
            .iter()
            .any(|v| v.starts_with("backup apt ") && v.ends_with(" libslow")),
        "the coverage backup ran: {verbs:?}"
    );
    assert!(
        !verbs.iter().any(|v| v.starts_with("apt-install")),
        "{verbs:?}"
    );
    let ids: Vec<String> = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .map(|c| c.tool_call_id)
        .collect();
    assert!(
        !ids.iter().any(|i| i == "f1-install" || i == "f1-late"),
        "{ids:?}"
    );
    assert_eq!(
        fx.model.lock().unwrap().host_commands,
        vec!["slow".to_owned()]
    );

    // Three attempts at most.
    let fx = self::fx();
    fx.start();
    let mut driver = ScriptedDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED);
    assert_eq!(
        driver
            .failures
            .iter()
            .map(|f| f.attempt)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

// ---------------------------------------------------------------------------
// Paths (the root kind; the user-level kind is Part B2).

fn path_item(fx: &mut Fx) {
    fx.sections.update = Update::SelfUpdate {
        install_root: "/opt/demo-agent".into(),
    };
    fx.sections.backup.paths = vec!["/etc/demo-agent".into()];
}

/// The desk's side of *Replacing a path* for root paths: the whole of each
/// covered path is restored by the wrapper's `restore path` of the run's
/// own manifest (the entries the update added removed, a changed type
/// undone: root-ns `path_restore_replaces_whole_entries`), confirmed, and
/// then what the restore set aside is discarded.
#[tokio::test]
async fn restore_removes_added_files_and_undoes_type_change() {
    let mut fx = fx();
    path_item(&mut fx);
    fx.start();
    let mut driver = ScriptedDriver::default();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let verbs = fx.verbs();
    let manifest = fx.model.lock().unwrap().manifest.clone().unwrap();
    let key = &fx.items[1].item_key;
    assert_eq!(
        verbs[0],
        format!("backup path {key} none /etc/demo-agent /opt/demo-agent")
    );
    let tail: Vec<&String> = verbs.iter().rev().take(2).collect();
    assert_eq!(*tail[1], format!("restore path {key} {manifest}"));
    assert_eq!(*tail[0], format!("discard-replaced {key} {manifest}"));
    assert!(!verbs.iter().any(|v| v.starts_with("restore apt")));
    let discard: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "discard")
        .map(|s| s.1)
        .collect();
    assert_eq!(discard, vec![json!({ "discarded": true })]);
}

/// The wrapper refuses a restore whose parent is now a link
/// (`path_parent_unusable`): the item ends *failed, not restored*, its
/// lock quarantined, and the batch skips the host's remaining items.
#[tokio::test]
async fn restore_refuses_symlinked_parent() {
    let mut fx = fx_with(three_items());
    path_item(&mut fx);
    fx.model.lock().unwrap().restore_path_refusal = Some(("path_parent_unusable", "/opt"));
    let snap = ud_core::click::ClickSnapshot {
        batch_id: "pb-3".into(),
        click_id: "click-pb-3".into(),
        created_at: t(10),
        items: vec![fx.items[1].clone(), item_i3(&fx)],
    };
    fx.store().insert_click_snapshot(&snap).unwrap();
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: None,
    };
    let pre = PreStartDeps {
        store: fx.store(),
        transport: &transport,
        env: &fx.env,
        clock: &*fx.clock,
        call_timeout: Duration::from_secs(5),
        budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
    };
    let locks = ItemLocks {
        host: "demo-remote".into(),
        account: "update-desk".into(),
        resources: Vec::new(),
    };
    let i3 = item_i3(&fx);
    let plan = |item| ItemPlan {
        batch_id: "pb-3",
        item,
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    let items = vec![
        BatchItem {
            plan: plan(&fx.items[1]),
            locks: &locks,
            scheme: Scheme::Debian,
            probe: Some(&ProbeKey),
        },
        BatchItem {
            plan: plan(&i3),
            locks: &locks,
            scheme: Scheme::Debian,
            probe: Some(&ProbeKey),
        },
    ];
    let mut driver = ScriptedDriver::default();
    let out = run::run_batch(&d, &pre, &items, &mut driver).await.unwrap();
    assert_eq!(out.len(), 2);
    let BatchEntry::Ran(first) = &out[0].1 else {
        panic!("{out:?}")
    };
    let (outcome, detail) = ended(first);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED);
    assert!(detail.contains("path_parent_unusable (/opt)"), "{detail}");
    assert!(first.host_unknown);
    // No discard after a failed restore; the unit-less item's lock stays
    // quarantined.
    assert!(!fx.verbs().iter().any(|v| v.starts_with("discard")));
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    // The host's next item was skipped, claiming nothing.
    let BatchEntry::Skipped { run_id } = &out[1].1 else {
        panic!("{out:?}")
    };
    let skipped = fx.store().run(run_id).unwrap().unwrap();
    assert_eq!(
        (skipped.state.as_str(), skipped.outcome.as_deref()),
        ("ended", Some(run::SKIPPED_HOST))
    );
    assert_eq!(out[1].0, "i3");

    // The same from the store: with the first item run alone, a later pass
    // over the batch (a waiting item taken up again, or after a restart)
    // still skips the host's next item.
    let mut fx = fx_with(three_items());
    path_item(&mut fx);
    fx.model.lock().unwrap().restore_path_refusal = Some(("path_parent_unusable", "/opt"));
    let snap = ud_core::click::ClickSnapshot {
        batch_id: "pb-3".into(),
        click_id: "click-pb-3".into(),
        created_at: t(10),
        items: vec![fx.items[1].clone(), item_i3(&fx)],
    };
    fx.store().insert_click_snapshot(&snap).unwrap();
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: None,
    };
    let pre = PreStartDeps {
        store: fx.store(),
        transport: &transport,
        env: &fx.env,
        clock: &*fx.clock,
        call_timeout: Duration::from_secs(5),
        budget: chrono::Duration::minutes(commands::RUN_BUDGET_MINUTES),
    };
    let i3 = item_i3(&fx);
    let plan = |item| ItemPlan {
        batch_id: "pb-3",
        item,
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    let items = vec![
        BatchItem {
            plan: plan(&fx.items[1]),
            locks: &locks,
            scheme: Scheme::Debian,
            probe: Some(&ProbeKey),
        },
        BatchItem {
            plan: plan(&i3),
            locks: &locks,
            scheme: Scheme::Debian,
            probe: Some(&ProbeKey),
        },
    ];
    let mut driver = ScriptedDriver::default();
    let first = run::run_batch(&d, &pre, &items[..1], &mut driver)
        .await
        .unwrap();
    assert!(matches!(&first[0].1, BatchEntry::Ran(r) if r.host_unknown));
    let again = run::run_batch(&d, &pre, &items, &mut driver).await.unwrap();
    assert!(
        matches!(&again[0].1, BatchEntry::AlreadyTaken { .. }),
        "{again:?}"
    );
    assert!(
        matches!(&again[1].1, BatchEntry::Skipped { .. }),
        "{again:?}"
    );
}

// ---------------------------------------------------------------------------
// Interrupted runs (5.7).

/// Admits Pi's command `cmd_id` for item `i2`'s run, as if it was then
/// sent.
fn admit(fx: &Fx, cmd_id: &str) {
    let call = ud_store::CommandCall {
        run_id: RUN,
        batch_id: "pb-1",
        item: &fx.items[1],
        send_to: ud_store::SendTo {
            host_id: "demo-remote",
            destination: &fx.items[1].destination,
            login: Some("update-desk"),
            login_key_id: &fx.items[1].login_key_id,
        },
        tool_call_id: "p1",
        kind: ud_store::CommandKind::Host,
        request_json: "{\"command\":\"apt-get -y upgrade\"}",
        limit: chrono::Duration::minutes(15),
        not_after: None,
    };
    assert!(matches!(
        fx.store()
            .admit_command_as(&call, cmd_id, &*fx.clock, None)
            .unwrap(),
        ud_store::CommandAdmission::Admitted { .. }
    ));
}

/// A desk that stops while an item runs: at its next start the run is
/// uncertain, the lock quarantined with a new generation, the record says
/// so, and nothing replays; its command still running stays so for the
/// follower the desk restarts (PLAN Task 28 Part C2). A run only
/// claimed stays claimed with its lock released, to resume (owner decision
/// 46). An adoption makes a running run uncertain too.
#[tokio::test]
async fn crash_mid_item_needs_decision_and_quarantines() {
    let fx = fx();
    fx.start();
    // A command admitted and sent, then the desk stops.
    let transport = FakeTransport::new(|_, _| Err(TransportError::Connect("down".into())));
    let cmd_id = "a".repeat(32);
    admit(&fx, &cmd_id);
    fx.store()
        .record_run_step(RUN, "update", "{\"phase\":\"begun\"}", t(21))
        .unwrap();
    // Another item only claimed.
    const RUN_L: &str = "1123456789abcdef0123456789abcdef";
    assert_eq!(
        fx.store()
            .claim_run("pb-1", "i1", RUN_L, &[], &*fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    let dir = fx.f.dir.path().to_owned();
    let Fx { f, .. } = fx;
    drop(f.store);
    let store = Store::open(&dir).unwrap();
    let found = store.recover_interrupted_runs(t(30)).unwrap();
    let mut was: Vec<(String, String)> = found
        .iter()
        .map(|r| (r.item_id.clone(), r.was.clone()))
        .collect();
    was.sort();
    assert_eq!(
        was,
        vec![
            ("i1".to_owned(), "claimed".to_owned()),
            ("i2".to_owned(), "running".to_owned())
        ]
    );
    let run = store.run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_eq!(run.detail.as_deref(), Some(ud_store::INTERRUPTED_REASON));
    // PLAN Task 28 Part C2: the command stays running in the ledger for
    // the follower the desk restarts from its stored bound.
    assert_eq!(store.command(&cmd_id).unwrap().unwrap().state, "running");
    assert_eq!(
        store
            .running_commands()
            .unwrap()
            .into_iter()
            .map(|c| c.command_id)
            .collect::<Vec<_>>(),
        vec![cmd_id.clone()]
    );
    let claimed = store.run(RUN_L).unwrap().unwrap();
    assert_eq!(
        (claimed.state.as_str(), claimed.outcome.as_deref()),
        ("claimed", None)
    );
    assert!(store.run_resumes(RUN_L).unwrap());
    let h: Vec<(String, String, bool)> = store
        .active_holds()
        .unwrap()
        .into_iter()
        .map(|h| (h.resource, h.state, h.quarantine_gen.is_some()))
        .collect();
    assert_eq!(
        h,
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned(), true)]
    );
    let steps = store.run_steps(RUN).unwrap();
    assert_eq!(steps.last().unwrap().kind, "interrupted");
    // Nothing more is admitted, and the run cannot be ended but by the
    // owner's decision; nothing was sent.
    assert!(!store.end_run(RUN, "updated", "no", t(31)).unwrap());
    assert_eq!(
        store
            .conclude_run(RUN, "updated", "no", "{}", true, false, t(31))
            .unwrap(),
        ud_store::RunConclusion::NotEnded
    );
    assert!(transport.calls().is_empty());
    // Recovering again finds nothing.
    assert!(store.recover_interrupted_runs(t(32)).unwrap().is_empty());

    // An adoption of the state directory, with a running run.
    let fx = self::fx();
    fx.start();
    admit(&fx, &cmd_id);
    fx.store().adopt(false, t(40)).unwrap();
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_eq!(run.detail.as_deref(), Some(ud_store::ADOPTED_REASON));
    assert_eq!(
        fx.store().command(&cmd_id).unwrap().unwrap().state,
        "uncertain"
    );
    // Review P216-C1: the click's other item, not yet taken up, ends not
    // started, and its lock is quarantined with the rest.
    let pending = fx.store().item_run("pb-1", "i1").unwrap().unwrap();
    assert_eq!(
        (pending.state.as_str(), pending.outcome.as_deref()),
        ("ended", Some(ud_store::INTERRUPTED_NOT_STARTED))
    );
    assert_eq!(
        holds(&fx),
        vec![
            (LOCK_REMOTE.to_owned(), "quarantined".to_owned()),
            ("demo-local/machine".to_owned(), "quarantined".to_owned()),
        ]
    );
}

/// The owner's Stop: before anything changed, the item ends and its lock
/// is released; after the update began, nothing more is admitted, nothing
/// is restored, and the lock stays quarantined.
#[tokio::test]
async fn stop_ends_the_item_and_quarantines_once_the_host_may_have_changed() {
    let fx = fx();
    fx.start();
    let store_path = fx.f.dir.path().join("desk.db");
    fx.model.lock().unwrap().on_host = Box::new(move |_, cmd| {
        if cmd == "stop-me" {
            let c = rusqlite::Connection::open(&store_path).unwrap();
            c.execute(
                "UPDATE item_runs SET stop_requested_at = '2026-10-22T10:00:30.000000Z'
                 WHERE run_id = ?1",
                [RUN],
            )
            .unwrap();
        }
        (0, String::new())
    });
    let mut driver = ScriptedDriver {
        update: vec![Call::host("p1", "stop-me"), Call::host("p2", "true")],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    // Review P205-C5: a Stop after the change began says so in its outcome.
    assert_eq!(outcome, run::STOPPED_AFTER_CHANGE);
    assert!(detail.contains("not restored"), "{detail}");
    assert!(r.host_unknown);
    // The next call is refused: by the desk, which ended the step on the
    // Stop (review P205-C4), or by the ledger.
    assert!(
        matches!(
            &driver.answers[1].1,
            ToolAnswer::Command(CommandAnswer::Refused(ud_store::CommandRefusal::Stopped))
        ) || matches!(&driver.answers[1].1, ToolAnswer::Refused(w) if w.contains("stopped")),
        "{:?}",
        driver.answers
    );
    assert_eq!(fx.verb_names(), vec!["backup apt"]);
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    // The record ends with the stopped report.
    let (kind, report) = fx.steps().pop().unwrap();
    assert_eq!(kind, "report");
    assert_eq!(report["outcome"], json!(run::STOPPED_AFTER_CHANGE));
    // Stopped before the run's steps began: released.
    let fx = self::fx();
    fx.start();
    assert!(
        fx.store()
            .request_run_stop(RUN, t(21), chrono::Duration::minutes(5))
            .unwrap()
    );
    let r = run_i2(&fx, &mut ScriptedDriver::default()).await;
    assert_eq!(ended(&r).0, run::STOPPED);
    assert!(fx.verbs().is_empty());
    assert!(holds(&fx).is_empty());
}

/// What is not backed up yet ends the item before anything runs: a
/// user-level item without the account helper's trusted release (Part B2;
/// `serve` reads it from the store since Part B2b), and the npm and brew
/// kinds (Part B2d; the container kind is built since Part B2c,
/// `run_compose.rs`).
#[tokio::test]
async fn unbuilt_restore_material_ends_backup_failed_before_anything_runs() {
    for case in 0..3 {
        let mut fx = fx();
        match case {
            0 => fx.user_level("alice"),
            1 => {
                fx.sections.update = Update::Npm {
                    package: "demo-cli".into(),
                    prefix: "/usr/local".into(),
                }
            }
            _ => {
                fx.sections.update = Update::Brew {
                    formula: "demo-tool".into(),
                }
            }
        }
        fx.start();
        let mut driver = ScriptedDriver {
            update: upgrade_calls(),
            ..ScriptedDriver::default()
        };
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::BACKUP_FAILED, "case {case}");
        let why = if case == 0 {
            "no trusted release of the account helper"
        } else {
            "Part B2d"
        };
        assert!(detail.contains(why), "case {case}: {detail}");
        assert!(fx.verbs().is_empty(), "case {case}");
        assert!(driver.answers.is_empty(), "case {case}");
        assert!(holds(&fx).is_empty(), "case {case}");
    }
}

// ---------------------------------------------------------------------------
// Review P205.

/// C1: the kind's paths and the card's `backup.paths` are kept outermost,
/// in either direction, so the restore replaces the whole outer path and a
/// sibling the update changed is put back with it.
#[tokio::test]
async fn backup_paths_keep_the_outermost_and_restore_siblings() {
    assert_eq!(
        run::outermost(vec![
            "/opt/demo/venv".into(),
            "/opt/demo".into(),
            "/opt/demo-other".into(),
            "/opt/demo/venv/lib".into(),
            "/opt/demo".into(),
        ]),
        vec!["/opt/demo".to_owned(), "/opt/demo-other".to_owned()]
    );
    for (venv, explicit) in [
        // The card's path contains the venv.
        ("/opt/demo/venv", "/opt/demo"),
        // The venv contains the card's path.
        ("/opt/demo", "/opt/demo/config.toml"),
    ] {
        let mut fx = fx();
        fx.sections.update = Update::Pip {
            package: "demo-agent".into(),
            venv: venv.into(),
        };
        fx.sections.backup.paths = vec![explicit.into()];
        fx.start();
        {
            let mut m = fx.model.lock().unwrap();
            for (k, v) in [
                ("/opt/demo/config.toml", "port = 8080"),
                ("/opt/demo/venv/bin/demo-agent", "1.2.0"),
            ] {
                m.files.insert(k.into(), v.into());
            }
            m.on_host = Box::new(|m, _| {
                m.files
                    .insert("/opt/demo/config.toml".into(), "port = 9090".into());
                m.files
                    .insert("/opt/demo/venv/bin/demo-agent".into(), "1.3.0".into());
                m.files.insert("/opt/demo/added.txt".into(), "new".into());
                (0, String::new())
            });
        }
        let mut driver = ScriptedDriver {
            update: vec![Call::host("p1", "pip install --upgrade demo-agent")],
            ..ScriptedDriver::default()
        };
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{venv}: {r:?}");
        let key = &fx.items[1].item_key;
        assert_eq!(
            fx.verbs()[0],
            format!("backup path {key} none /opt/demo"),
            "only the outermost path is backed up"
        );
        let files = fx.model.lock().unwrap().files.clone();
        assert_eq!(
            files,
            [
                ("/opt/demo/config.toml", "port = 8080"),
                ("/opt/demo/venv/bin/demo-agent", "1.2.0"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .collect::<BTreeMap<_, _>>(),
            "{venv}: the sibling is restored and the added file removed"
        );
    }
}

/// A driver that never returns from a step (review P205-C4): in the
/// update step it makes its calls, the clock first moved to `lead` before
/// the step's end when it has calls; then, unless it stores the owner's
/// Stop, it moves the clock past the step's end; and it waits forever.
struct Stall {
    clock: Arc<TestClock>,
    calls: Vec<Call>,
    lead: Option<Duration>,
    stop: Option<std::path::PathBuf>,
    answers: Vec<ToolAnswer>,
    steps: u32,
}

impl Stall {
    fn new(clock: Arc<TestClock>) -> Stall {
        Stall {
            clock,
            calls: Vec::new(),
            lead: None,
            stop: None,
            answers: Vec::new(),
            steps: 0,
        }
    }

    async fn stall(&mut self, tools: &mut RunTools<'_>) -> Result<DriverReport, StoreError> {
        self.steps += 1;
        let until = tools.open_until().expect("a step is open");
        if let Some(lead) = self.lead.filter(|_| !self.calls.is_empty()) {
            move_to(
                &self.clock,
                until - chrono::Duration::from_std(lead).unwrap(),
            );
        }
        for c in std::mem::take(&mut self.calls) {
            let a = match c {
                Call::Host { id, command } => tools.host_run(&id, &command).await?,
                Call::Root {
                    id,
                    verb,
                    effect_set,
                } => tools.root(&id, verb, effect_set).await?,
            };
            self.answers.push(a);
        }
        match &self.stop {
            Some(p) => store_stop(p),
            None => move_to(&self.clock, until + chrono::Duration::seconds(1)),
        }
        std::future::pending().await
    }
}

#[async_trait::async_trait]
impl UpdateDriver for Stall {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        self.stall(tools).await
    }

    async fn fix(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
        _failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        self.stall(tools).await
    }
}

/// C4: a driver that never returns is ended by the desk at its window, in
/// the update step and in the fix step; the desk verifies, restores, and
/// the batch goes on to the item on another host.
#[tokio::test]
async fn stalled_driver_ends_at_its_window_and_the_batch_continues() {
    let fx = fx();
    fx.f.click("pb-1", t(10));
    let local = local_host(&fx);
    let reads = Reads(fx.model.clone());
    let entries = [
        Entry {
            item: &fx.items[1],
            host: &fx.remote,
            sections: &fx.sections,
            cap: &fx.cap,
            reads: &reads,
            locks: locks("demo-remote"),
            wrapper: true,
        },
        Entry {
            item: &fx.items[0],
            host: &local.card,
            sections: &local.sections,
            cap: &local.cap,
            reads: &local.reads,
            locks: locks("demo-local"),
            wrapper: false,
        },
    ];
    let mut driver = Stall::new(fx.clock.clone());
    let out = batch(&fx, "pb-1", &entries, &mut driver).await;
    assert_eq!(out[0].0, "i2");
    let first = ran(&out[0].1);
    assert_eq!(ended(first).0, run::FAILED_RESTORED, "{first:?}");
    assert!(!first.host_unknown);
    // The update and one fix attempt, each ended by the desk at its window;
    // no second attempt, the window being spent.
    assert_eq!(driver.steps, 2);
    let ends: Vec<serde_json::Value> = steps_of(&fx, &first.run_id)
        .into_iter()
        .filter(|s| (s.0 == "update" || s.0 == "fix") && s.1["phase"] == "ended")
        .map(|s| s.1["ended_by"].clone())
        .collect();
    assert_eq!(ends.len(), 2);
    assert!(
        ends.iter()
            .all(|e| e.as_str().is_some_and(|w| w.contains("time is over"))),
        "{ends:?}"
    );
    // Review P328: no package operation ran (the driver's commands ran
    // as the item's account, which changes no package), so the restore
    // starts from the backed-up state and sends no package restore.
    assert_eq!(package_restores_all(&fx), 0);
    // The batch went on to the other host's item, which was taken up.
    assert_eq!(out[1].0, "i1");
    assert_eq!(ended(ran(&out[1].1)).0, run::BACKUP_FAILED);
}

/// C4: a driver stalled with a command in flight is never dropped mid-call:
/// the command was admitted with the step's end as its deadline, Part A's
/// follower stops it there and establishes how it ended, and only then does
/// the desk end the step and verify.
#[tokio::test]
async fn stalled_driver_with_a_command_in_flight_reconciles_first() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().on_host = Box::new(|_, cmd| {
        if cmd == "upgrade-forever" {
            (-2, String::new())
        } else {
            (0, String::new())
        }
    });
    let budget = fx.store().run(RUN).unwrap().unwrap().budget_until.unwrap();
    let mut driver = Stall::new(fx.clock.clone());
    driver.calls = vec![Call::host("p1", "upgrade-forever")];
    driver.lead = Some(Duration::from_secs(60));
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    // The command: its deadline the step's end; stopped there, and finished.
    let cmd = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .find(|c| c.tool_call_id == "p1")
        .unwrap();
    assert_eq!(cmd.deadline_at, budget);
    assert_eq!(cmd.state, "finished");
    let stopped: CommandResult = serde_json::from_str(cmd.result_json.as_deref().unwrap()).unwrap();
    match stopped {
        CommandResult::Host(h) => assert_eq!(h.stopped.as_deref(), Some("timeout")),
        other => panic!("{other:?}"),
    }
    assert!(
        fx.model
            .lock()
            .unwrap()
            .stopped_cmds
            .contains(&cmd.command_id)
    );
    assert!(matches!(
        &driver.answers[0],
        ToolAnswer::Command(CommandAnswer::Finished { .. })
    ));
    // The step ended after the command was established, before the
    // verification.
    let steps = fx.store().run_steps(RUN).unwrap();
    let update_end = steps
        .iter()
        .find(|s| s.kind == "update" && s.detail_json.contains("\"ended\""))
        .unwrap();
    assert!(update_end.detail_json.contains("time is over"));
    assert!(cmd.finished_at.unwrap() <= update_end.at);
    let verify = steps.iter().position(|s| s.kind == "verify").unwrap();
    let end_at = steps.iter().position(|s| s.seq == update_end.seq).unwrap();
    assert!(end_at < verify);
    assert_eq!(fx.model.lock().unwrap().host_commands.len(), 1);
}

/// C4: the owner's Stop during a stalled driver ends the step at once, and
/// the item is stopped after change, its lock quarantined; nothing else is
/// sent.
#[tokio::test]
async fn stop_during_a_stalled_driver_ends_it() {
    let fx = fx();
    fx.start();
    let mut driver = Stall::new(fx.clock.clone());
    driver.stop = Some(fx.f.dir.path().join("desk.db"));
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert!(r.host_unknown);
    assert_eq!(driver.steps, 1);
    assert_eq!(fx.verb_names(), vec!["backup apt"]);
    let update_end = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "update" && s.1["phase"] == "ended")
        .unwrap();
    assert_eq!(
        update_end.1["ended_by"],
        json!("the owner stopped this item")
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// How a driver leaves the one call it makes in its update step (review
/// P207-C1).
#[derive(Clone, Debug)]
enum Leave {
    /// It `select!`s away from the call once its command is on the host (a
    /// provider that disconnected), dropping the call, and reports.
    Report,
    /// The same, and it returns an error.
    Error,
    /// It polls the call once and keeps it without polling it again; once
    /// the command is on the host it moves the clock past the step's end
    /// and waits forever.
    StallPastWindow,
    /// The same, but it stores the owner's Stop instead.
    StallOnStop(std::path::PathBuf),
    /// As [`Leave::StallPastWindow`], but instead of waiting it then
    /// processes a stream of ready messages forever (each a Tokio
    /// operation, so it spends the task's cooperative budget at every
    /// poll), `select!`ed first against its call (review P209-C1).
    SpinPastWindow,
    /// The same, but it stores the owner's Stop instead.
    SpinOnStop(std::path::PathBuf),
    /// It hands the call over and drops it in the same poll, and reports:
    /// the desk had not yet taken it.
    DropAtOnce,
    /// Once the command is on the host it drops the call, then makes this
    /// many calls, each polled once, dropped, and followed by a yield (a
    /// cancellation burst, review P209-C2); then it moves the clock past
    /// the step's end and waits forever.
    Burst(usize),
}

/// A driver that leaves its update call (made a minute before the step's
/// end, but for the Stop) as [`Leave`] says; its fix steps make no call
/// and report at once.
struct Abandon {
    model: Shared,
    clock: Arc<TestClock>,
    call: Option<Call>,
    leave: Leave,
    /// An answer the driver took to its call (it is never meant to).
    got: Option<String>,
    /// Of a [`Leave::Burst`], each call's answer at its one poll; `None`:
    /// it was pending (handed to the desk).
    burst: Vec<Option<ToolAnswer>>,
}

impl Abandon {
    fn new(fx: &Fx, call: Call, leave: Leave) -> Abandon {
        Abandon {
            model: fx.model.clone(),
            clock: fx.clock.clone(),
            call: Some(call),
            leave,
            got: None,
            burst: Vec::new(),
        }
    }
}

/// Polls `fut` once: its answer if it was ready.
async fn poll_once(fut: &mut CallFuture<'_>) -> Option<Result<ToolAnswer, StoreError>> {
    std::future::poll_fn(|cx| match std::future::Future::poll(fut.as_mut(), cx) {
        std::task::Poll::Ready(a) => std::task::Poll::Ready(Some(a)),
        std::task::Poll::Pending => std::task::Poll::Ready(None),
    })
    .await
}

/// A stream of ready messages, processed forever: every `recv` is ready,
/// and spends the task's cooperative budget.
async fn spin() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    while tx.send(()).is_ok() {
        rx.recv().await;
    }
}

/// Every account command and wrapper verb the host has received.
fn on_host(model: &Shared) -> usize {
    let m = model.lock().unwrap();
    m.host_commands.len() + m.verbs.len()
}

/// Returns once the host has received more than `before` commands.
async fn sent_after(model: Shared, before: usize) {
    while on_host(&model) <= before {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

type CallFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<ToolAnswer, StoreError>> + Send + 'a>,
>;

#[async_trait::async_trait]
impl UpdateDriver for Abandon {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        let until = tools.open_until().expect("a step is open");
        // A minute before the step's end, so the command's deadline is the
        // step's end and the follower stops it within its grace; not with
        // the Stop, which `store_stop` dates near the clock's start.
        if !matches!(self.leave, Leave::StallOnStop(_) | Leave::SpinOnStop(_)) {
            move_to(&self.clock, until - chrono::Duration::seconds(60));
        }
        let before = on_host(&self.model);
        let call = self.call.take().expect("one call");
        let mut fut: CallFuture<'_> = match &call {
            Call::Host { id, command } => Box::pin(tools.host_run(id, command)),
            Call::Root {
                id,
                verb,
                effect_set,
            } => Box::pin(tools.root(id, verb.clone(), effect_set.clone())),
        };
        match self.leave.clone() {
            leave @ (Leave::Report | Leave::Error) => {
                let got = tokio::select! {
                    biased;
                    a = &mut fut => Some(a),
                    () = sent_after(self.model.clone(), before) => None,
                };
                drop(fut);
                self.got = got.map(|a| format!("{a:?}"));
                if matches!(leave, Leave::Error) {
                    return Err(StoreError::Invalid("the provider disconnected".into()));
                }
                Ok(DriverReport {
                    outcome: "updated".into(),
                    summary: "the provider went away".into(),
                })
            }
            Leave::DropAtOnce => {
                if let Some(a) = poll_once(&mut fut).await {
                    self.got = Some(format!("{a:?}"));
                }
                drop(fut);
                Ok(DriverReport {
                    outcome: "updated".into(),
                    summary: "the provider went away".into(),
                })
            }
            Leave::Burst(n) => {
                assert!(poll_once(&mut fut).await.is_none(), "handed over");
                sent_after(self.model.clone(), before).await;
                drop(fut);
                for i in 0..n {
                    let id = format!("b{i}");
                    let mut f: CallFuture<'_> = Box::pin(tools.host_run(&id, "true"));
                    let got = poll_once(&mut f).await;
                    drop(f);
                    self.burst.push(got.map(Result::unwrap));
                    tokio::task::yield_now().await;
                }
                move_to(&self.clock, until + chrono::Duration::seconds(1));
                std::future::pending::<()>().await;
                unreachable!()
            }
            Leave::StallPastWindow
            | Leave::StallOnStop(_)
            | Leave::SpinPastWindow
            | Leave::SpinOnStop(_) => {
                // One poll hands the call over; the future is kept, never
                // polled again but by a spinning driver's `select!`.
                if let Some(a) = poll_once(&mut fut).await {
                    self.got = Some(format!("{a:?}"));
                }
                sent_after(self.model.clone(), before).await;
                match &self.leave {
                    Leave::StallOnStop(p) | Leave::SpinOnStop(p) => store_stop(p),
                    _ => move_to(&self.clock, until + chrono::Duration::seconds(1)),
                }
                if matches!(self.leave, Leave::SpinPastWindow | Leave::SpinOnStop(_)) {
                    tokio::select! {
                        biased;
                        () = spin() => unreachable!(),
                        a = &mut fut => self.got = Some(format!("{a:?}")),
                    }
                }
                std::future::pending::<()>().await;
                drop(fut);
                unreachable!()
            }
        }
    }

    async fn fix(
        &mut self,
        _tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
        _failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        Ok(DriverReport::default())
    }
}

/// The two kinds of call an [`Abandon`] driver leaves: an account command
/// that runs until the desk stops it, and a wrapper verb that runs until
/// the desk cancels it.
fn abandoned_calls(fx: &Fx) -> [Call; 2] {
    fx.model.lock().unwrap().on_host = Box::new(|_, cmd| {
        if cmd == "upgrade-forever" {
            (-2, String::new())
        } else {
            (0, String::new())
        }
    });
    fx.model
        .lock()
        .unwrap()
        .hang_verbs
        .insert("apt-upgrade".into());
    [
        Call::host("p1", "upgrade-forever"),
        Call::root(
            "p1",
            Verb::AptUpgrade(vec!["demo-agent".into()]),
            Some(upgrade_effects()),
        ),
    ]
}

/// The driver's command (`p1`) as the ledger holds it, and how the desk
/// stopped it.
fn abandoned_command(fx: &Fx) -> (ud_store::CommandRow, Option<String>) {
    let cmd = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .find(|c| c.tool_call_id == "p1")
        .unwrap();
    assert_eq!(cmd.state, "finished", "{cmd:?}");
    let stopped =
        match serde_json::from_str::<CommandResult>(cmd.result_json.as_deref().unwrap()).unwrap() {
            CommandResult::Host(h) => h.stopped,
            CommandResult::Root(r) => {
                assert_eq!(r.state, "stopped_after_start");
                r.stopped
            }
        };
    (cmd, stopped)
}

/// Runs `fx`'s item with `driver`, failing rather than hanging.
async fn bounded_run(fx: &Fx, driver: &mut Abandon) -> Result<run::ItemRun, StoreError> {
    tokio::time::timeout(
        Duration::from_secs(60),
        try_run_i2(fx, driver, Duration::from_millis(1)),
    )
    .await
    .expect("the run ended")
}

/// P207-C1: a driver that `select!`s away from its call once the command
/// is on the host, and returns its report, drops nothing of the command:
/// the desk follows it to its end (stopped at the step's end, its
/// deadline), and the step ends, and the verification starts, only after
/// that. The report is recorded, never trusted. For an account command and
/// a wrapper verb alike.
#[tokio::test]
async fn driver_that_selects_away_and_reports_waits_for_its_command() {
    for i in 0..2 {
        let fx = fx();
        fx.start();
        let call = abandoned_calls(&fx)[i].clone();
        let budget = fx.store().run(RUN).unwrap().unwrap().budget_until.unwrap();
        let mut driver = Abandon::new(&fx, call.clone(), Leave::Report);
        let r = bounded_run(&fx, &mut driver).await.unwrap();
        assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{call:?}: {r:?}");
        assert_eq!(driver.got, None, "{call:?}: the driver took no answer");
        let (cmd, stopped) = abandoned_command(&fx);
        assert_eq!(cmd.deadline_at, budget);
        assert_eq!(stopped.as_deref(), Some("timeout"), "{call:?}");
        let steps = fx.store().run_steps(RUN).unwrap();
        let update_end = steps
            .iter()
            .find(|s| s.kind == "update" && s.detail_json.contains("\"ended\""))
            .unwrap();
        let detail: serde_json::Value = serde_json::from_str(&update_end.detail_json).unwrap();
        assert_eq!(detail["ended_by"], json!(null), "{detail}");
        assert_eq!(detail["report"]["outcome"], json!("updated"));
        // The call and its answer are in the record although the driver
        // never took the answer.
        assert!(
            detail["calls"][0]["answer"]
                .as_str()
                .is_some_and(|a| a.starts_with("finished")),
            "{detail}"
        );
        let verify = steps.iter().find(|s| s.kind == "verify").unwrap();
        assert!(cmd.finished_at.unwrap() <= update_end.at);
        assert!(update_end.seq < verify.seq);
        let m = fx.model.lock().unwrap();
        match &call {
            Call::Host { .. } => {
                assert_eq!(m.host_commands, vec!["upgrade-forever".to_owned()]);
                assert!(m.stopped_cmds.contains(&cmd.command_id));
            }
            Call::Root { .. } => {
                assert_eq!(
                    m.verbs
                        .iter()
                        .filter(|v| v.starts_with("apt-upgrade"))
                        .count(),
                    1
                );
                assert!(m.host_commands.is_empty());
            }
        }
    }
}

/// P207-C1: the same driver returning an error: the run's error is
/// returned only once the command is followed to its end; no verification
/// starts, and nothing is left running.
#[tokio::test]
async fn driver_that_selects_away_and_errs_waits_for_its_command() {
    for i in 0..2 {
        let fx = fx();
        fx.start();
        let call = abandoned_calls(&fx)[i].clone();
        let mut driver = Abandon::new(&fx, call.clone(), Leave::Error);
        let e = bounded_run(&fx, &mut driver).await.unwrap_err();
        assert!(e.to_string().contains("provider disconnected"), "{e}");
        assert_eq!(driver.got, None);
        let (_, stopped) = abandoned_command(&fx);
        assert_eq!(stopped.as_deref(), Some("timeout"), "{call:?}");
        assert!(
            fx.store()
                .run_commands(RUN)
                .unwrap()
                .iter()
                .all(|c| c.state != "running")
        );
        assert!(!fx.steps().iter().any(|s| s.0 == "verify"), "{call:?}");
        // Nothing was sent after the driver's command.
        let m = fx.model.lock().unwrap();
        assert_eq!(
            m.verbs[0].split(' ').take(2).collect::<Vec<_>>(),
            ["backup", "apt"]
        );
        assert_eq!(m.verbs.len(), 1 + usize::from(i == 1), "{:?}", m.verbs);
    }
}

/// P207-C1: a driver that keeps a partly polled call and never polls it
/// again no longer holds the step: the step's end, or the owner's Stop,
/// still ends it, once the desk has followed the command to its end (Part
/// A's follower stops it on the deadline or the Stop). For an account
/// command and a wrapper verb alike.
#[tokio::test]
async fn driver_that_stalls_holding_a_partly_polled_call_is_ended() {
    for i in 0..2 {
        for on_stop in [false, true] {
            let fx = fx();
            fx.start();
            let call = abandoned_calls(&fx)[i].clone();
            let leave = if on_stop {
                Leave::StallOnStop(fx.f.dir.path().join("desk.db"))
            } else {
                Leave::StallPastWindow
            };
            let mut driver = Abandon::new(&fx, call.clone(), leave);
            let r = bounded_run(&fx, &mut driver).await.unwrap();
            assert_eq!(driver.got, None, "{call:?}");
            let (cmd, stopped) = abandoned_command(&fx);
            let update_end = fx
                .store()
                .run_steps(RUN)
                .unwrap()
                .into_iter()
                .find(|s| s.kind == "update" && s.detail_json.contains("\"ended\""))
                .unwrap();
            assert!(cmd.finished_at.unwrap() <= update_end.at);
            let detail: serde_json::Value = serde_json::from_str(&update_end.detail_json).unwrap();
            if on_stop {
                assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{call:?}: {r:?}");
                assert_eq!(stopped.as_deref(), Some("stop"), "{call:?}");
                assert_eq!(detail["ended_by"], json!("the owner stopped this item"));
                assert_eq!(
                    holds(&fx),
                    vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
                );
                assert!(!fx.steps().iter().any(|s| s.0 == "verify"));
            } else {
                assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{call:?}: {r:?}");
                assert_eq!(stopped.as_deref(), Some("timeout"), "{call:?}");
                assert!(
                    detail["ended_by"]
                        .as_str()
                        .is_some_and(|w| w.contains("time is over")),
                    "{detail}"
                );
            }
        }
    }
}

/// The update step's `ended` record.
fn update_ended(fx: &Fx) -> (ud_store::RunStep, serde_json::Value) {
    let s = fx
        .store()
        .run_steps(RUN)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == "update" && s.detail_json.contains("\"ended\""))
        .unwrap();
    let detail = serde_json::from_str(&s.detail_json).unwrap();
    (s, detail)
}

/// P209-C1: a driver that, with its command launched, processes a stream
/// of ready messages forever (spending the task's cooperative budget at
/// every poll, `select!`ed ahead of its call) does not starve the desk's
/// supervision: the step's end, or the owner's Stop, still ends the
/// command and the step. It fails against `a634e41`'s order, which
/// polled the driver first: the run never ends. For an account command and
/// a wrapper verb alike.
#[tokio::test]
async fn driver_spending_the_budget_cannot_starve_supervision() {
    for i in 0..2 {
        for on_stop in [false, true] {
            let fx = fx();
            fx.start();
            let call = abandoned_calls(&fx)[i].clone();
            let leave = if on_stop {
                Leave::SpinOnStop(fx.f.dir.path().join("desk.db"))
            } else {
                Leave::SpinPastWindow
            };
            let mut driver = Abandon::new(&fx, call.clone(), leave);
            let r = bounded_run(&fx, &mut driver).await.unwrap();
            let (cmd, stopped) = abandoned_command(&fx);
            let (update_end, detail) = update_ended(&fx);
            assert!(cmd.finished_at.unwrap() <= update_end.at);
            if on_stop {
                assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{call:?}: {r:?}");
                assert_eq!(stopped.as_deref(), Some("stop"), "{call:?}");
                assert_eq!(detail["ended_by"], json!("the owner stopped this item"));
                assert!(!fx.steps().iter().any(|s| s.0 == "verify"));
            } else {
                assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{call:?}: {r:?}");
                assert_eq!(stopped.as_deref(), Some("timeout"), "{call:?}");
                assert!(
                    detail["ended_by"]
                        .as_str()
                        .is_some_and(|w| w.contains("time is over")),
                    "{detail}"
                );
            }
        }
    }
}

/// P209-C2: during a slow command, a burst of calls each polled once and
/// dropped buffers at most [`run::CALL_QUEUE`] of them: every other call
/// is refused at once, without reaching the desk, and only counted;
/// dropping a call frees nothing of the desk's. Supervision still ends
/// the command at the step's end, and the queued call is then refused
/// with the step's end and recorded; nothing of the burst reaches the
/// host. For an account command and a wrapper verb alike.
#[tokio::test]
async fn cancellation_burst_during_a_slow_command_stays_bounded() {
    const N: usize = 500;
    for i in 0..2 {
        let fx = fx();
        fx.start();
        let call = abandoned_calls(&fx)[i].clone();
        // The slow command runs until the driver moves the clock past the
        // step's end, after its burst.
        fx.model.lock().unwrap().hang_keeps_clock = true;
        let mut driver = Abandon::new(&fx, call.clone(), Leave::Burst(N));
        let r = bounded_run(&fx, &mut driver).await.unwrap();
        assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{call:?}: {r:?}");
        assert_eq!(driver.burst.len(), N);
        let queued = driver.burst.iter().filter(|a| a.is_none()).count();
        assert_eq!(queued, run::CALL_QUEUE, "{call:?}");
        assert!(driver.burst[..run::CALL_QUEUE].iter().all(Option::is_none));
        for a in driver.burst.iter().flatten() {
            assert_eq!(a, &ToolAnswer::Refused(run::QUEUE_FULL.into()), "{call:?}");
        }
        let (_, stopped) = abandoned_command(&fx);
        assert_eq!(stopped.as_deref(), Some("timeout"), "{call:?}");
        let (_, detail) = update_ended(&fx);
        assert_eq!(
            detail["refused_unsent"],
            json!({ "queue_full": N - run::CALL_QUEUE, "oversized": 0, "after_end": 0 }),
            "{detail}"
        );
        assert_eq!(detail["calls_not_kept"], json!(0));
        let calls = detail["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1 + run::CALL_QUEUE, "{detail}");
        assert_eq!(calls[0]["tool_call_id"], json!("p1"));
        assert_eq!(calls[1]["tool_call_id"], json!("b0"));
        assert!(
            calls[1]["answer"]
                .as_str()
                .is_some_and(|a| a.starts_with("refused") && a.contains("time is over")),
            "{detail}"
        );
        // The ledger holds the slow command alone of the step's calls.
        let ids: Vec<_> = fx
            .store()
            .run_commands(RUN)
            .unwrap()
            .into_iter()
            .map(|c| c.tool_call_id)
            .filter(|t| !t.starts_with(run::DESK_CALL_PREFIX))
            .collect();
        assert_eq!(ids, vec!["p1".to_owned()], "{call:?}");
        let m = fx.model.lock().unwrap();
        assert!(!m.host_commands.iter().any(|c| c == "true"), "{call:?}");
    }
}

/// P209-C2 (the reviewer's optional case): a call handed over and dropped
/// in the same poll in which the driver reports, before the desk took it,
/// is refused as made after the step returned, and recorded; nothing of it
/// is admitted or sent.
#[tokio::test]
async fn call_dropped_before_the_desk_takes_it_is_refused_and_recorded() {
    for i in 0..2 {
        let fx = fx();
        fx.start();
        let call = abandoned_calls(&fx)[i].clone();
        let mut driver = Abandon::new(&fx, call.clone(), Leave::DropAtOnce);
        let r = bounded_run(&fx, &mut driver).await.unwrap();
        assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{call:?}: {r:?}");
        assert_eq!(driver.got, None);
        let (_, detail) = update_ended(&fx);
        assert_eq!(detail["ended_by"], json!(null), "{detail}");
        let calls = detail["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1, "{detail}");
        assert!(
            calls[0]["answer"]
                .as_str()
                .is_some_and(|a| a.contains("step has returned")),
            "{detail}"
        );
        assert!(
            fx.store()
                .run_commands(RUN)
                .unwrap()
                .iter()
                .all(|c| c.tool_call_id != "p1"),
            "{call:?}"
        );
        let m = fx.model.lock().unwrap();
        assert!(m.host_commands.is_empty(), "{:?}", m.host_commands);
        assert!(!m.verbs.iter().any(|v| v.starts_with("apt-upgrade")));
    }
}

/// P209-C2: a call larger than any the desk could send is refused before
/// it is handed over, and counted; of the calls that start no new command
/// (refusals, repeats the ledger answers) the record keeps only the first
/// [`run::KEPT_OTHER_CALLS`] and counts the rest, while every call that
/// starts a command is kept.
#[tokio::test]
async fn oversized_and_repeated_calls_are_counted_not_kept() {
    let fx = fx();
    fx.start();
    let big_effects: Vec<Effect> = (0..=ud_root_proto::message::MAX_EFFECTS)
        .map(|n| Effect {
            package: format!("demo-pkg{n:05}"),
            installed: Some("1.0".into()),
            candidate: Some("1.1".into()),
        })
        .collect();
    let mut update = vec![
        Call::host("big", &"x".repeat(commands::MAX_COMMAND_BYTES + 1)),
        Call::host(&"i".repeat(run::MAX_CALL_ID_BYTES + 1), "true"),
        Call::root(
            "effects",
            Verb::AptUpgrade(vec!["demo-agent".into()]),
            Some(big_effects),
        ),
        Call::host("h1", "true"),
    ];
    update.extend((0..40).map(|_| Call::host("h1", "true")));
    update.extend((0..5).map(|n| Call::host(&format!("desk:x{n}"), "true")));
    update.extend(upgrade_calls());
    let mut driver = ScriptedDriver {
        update,
        ..Default::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    for (_, a) in &driver.answers[..3] {
        assert!(
            matches!(a, ToolAnswer::Refused(w) if w.starts_with("the call is too large")),
            "{a:?}"
        );
    }
    let (_, detail) = update_ended(&fx);
    assert_eq!(
        detail["refused_unsent"],
        json!({ "queue_full": 0, "oversized": 3, "after_end": 0 }),
        "{detail}"
    );
    // 40 repeats of `h1` and 5 refusals: 32 kept, 13 counted.
    assert_eq!(
        detail["calls_not_kept"],
        json!(40 + 5 - run::KEPT_OTHER_CALLS)
    );
    let calls = detail["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1 + run::KEPT_OTHER_CALLS + 2, "{detail}");
    let ids: Vec<_> = calls
        .iter()
        .map(|c| c["tool_call_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids[0], "h1");
    assert_eq!(&ids[ids.len() - 2..], ["p1", "p2"]);
    assert!(
        calls[calls.len() - 1]["answer"]
            .as_str()
            .is_some_and(|a| a.starts_with("finished")),
        "{detail}"
    );
}

/// P211-C2: a verb's arguments are bounded before the call is handed
/// over, by their count first and without building them: too many empty
/// arguments (which add no bytes, so a byte sum alone passes them), one
/// argument over the wire's limit, and an effect set within its count
/// whose text with the arguments is over the early payload bound. Each is
/// refused and counted, and nothing of it reaches the ledger or the host.
#[tokio::test]
async fn oversized_verb_arguments_are_refused_before_hand_over() {
    use ud_root_proto::message::{MAX_ARG_BYTES, MAX_ARGS, MAX_EFFECTS};
    let fx = fx();
    fx.start();
    // Within the count, 70 bytes of text each: over 64 KiB together.
    let wordy: Vec<Effect> = (0..1000)
        .map(|n| Effect {
            package: format!("demo-pkg{n:04}-{}", "x".repeat(57)),
            installed: Some("1.0".into()),
            candidate: None,
        })
        .collect();
    assert!(wordy.len() <= MAX_EFFECTS);
    let mut update = vec![
        Call::root(
            "many",
            Verb::AptUpgrade(vec![String::new(); MAX_ARGS + 1]),
            None,
        ),
        Call::root(
            "long",
            Verb::AptPlan(vec!["a".repeat(MAX_ARG_BYTES + 1)]),
            None,
        ),
        Call::root(
            "wordy",
            Verb::AptUpgrade(vec!["demo-agent".into()]),
            Some(wordy),
        ),
    ];
    update.extend(upgrade_calls());
    let mut driver = ScriptedDriver {
        update,
        ..Default::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    for (_, a) in &driver.answers[..3] {
        assert!(
            matches!(a, ToolAnswer::Refused(w) if w.starts_with("the call is too large")),
            "{a:?}"
        );
    }
    let (_, detail) = update_ended(&fx);
    assert_eq!(
        detail["refused_unsent"],
        json!({ "queue_full": 0, "oversized": 3, "after_end": 0 }),
        "{detail}"
    );
    let ids: Vec<_> = detail["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["tool_call_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, ["p1", "p2"], "{detail}");
    assert!(
        fx.store()
            .run_commands(RUN)
            .unwrap()
            .iter()
            .all(|c| !["many", "long", "wordy"].contains(&c.tool_call_id.as_str()))
    );
    // The host saw the backup and the two calls that were sent, no more.
    let names = fx.verb_names();
    assert_eq!(
        names.iter().filter(|n| n.starts_with("apt-")).count(),
        2,
        "{names:?}"
    );
}

/// A driver that keeps calling once its step has ended (review P211-C1).
/// In its update step it first launches a command that runs until the
/// desk stops it (a minute before the step's end) and drops that call once
/// the command is on the host, so the desk is still following it when the
/// step ends. In each step it then moves the clock past the step's end, or
/// stores the owner's Stop, and calls forever. A call the desk answers
/// (one that suspended) is followed at once, in the same poll, by the next
/// call; a call answered without suspending (the handle's own refusal) is
/// followed by a yield, so each poll of it returns, as `UpdateDriver`
/// requires. So the poll in which the driver takes the desk's last answer
/// always makes a call after the step's end, whenever the desk drops it
/// (review P211's deterministic regression): its first call waits behind
/// the command, and every later one comes after the step's end.
struct Persist {
    model: Shared,
    clock: Arc<TestClock>,
    stop: Option<std::path::PathBuf>,
    /// The update step's long command, not yet made.
    slow: Option<Call>,
    steps: u32,
    /// Calls answered, all refused (the long command's answer is never
    /// taken).
    refused: u64,
    /// The failures fix attempts were given.
    failures: Vec<Failure>,
}

impl Persist {
    fn new(fx: &Fx, stop: Option<std::path::PathBuf>) -> Persist {
        Persist {
            model: fx.model.clone(),
            clock: fx.clock.clone(),
            stop,
            slow: Some(abandoned_calls(fx)[0].clone()),
            steps: 0,
            refused: 0,
            failures: Vec::new(),
        }
    }

    async fn persist(&mut self, tools: &mut RunTools<'_>) -> Result<DriverReport, StoreError> {
        self.steps += 1;
        let until = tools.open_until().expect("a step is open");
        if let Some(Call::Host { id, command }) = self.slow.take() {
            if self.stop.is_none() {
                move_to(&self.clock, until - chrono::Duration::seconds(60));
            }
            let before = on_host(&self.model);
            let mut fut: CallFuture<'_> = Box::pin(tools.host_run(&id, &command));
            assert!(poll_once(&mut fut).await.is_none(), "handed over");
            sent_after(self.model.clone(), before).await;
            drop(fut);
        }
        match &self.stop {
            Some(p) => store_stop(p),
            None => move_to(&self.clock, until + chrono::Duration::seconds(1)),
        }
        loop {
            let id = format!("again-{}-{}", self.steps, self.refused);
            let mut call: CallFuture<'_> = Box::pin(tools.host_run(&id, "true"));
            let (a, at_once) = match poll_once(&mut call).await {
                Some(a) => (a?, true),
                None => (call.await?, false),
            };
            // Refused by the handle, or by the desk or the ledger before
            // the watcher saw the step's end: never a command.
            assert!(
                matches!(
                    a,
                    ToolAnswer::Refused(_) | ToolAnswer::Command(CommandAnswer::Refused(_))
                ),
                "{a:?}"
            );
            self.refused += 1;
            if at_once {
                tokio::task::yield_now().await;
            }
        }
    }
}

#[async_trait::async_trait]
impl UpdateDriver for Persist {
    async fn update(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
    ) -> Result<DriverReport, StoreError> {
        self.persist(tools).await
    }

    async fn fix(
        &mut self,
        tools: &mut RunTools<'_>,
        _brief: &Brief<'_>,
        failure: &Failure,
    ) -> Result<DriverReport, StoreError> {
        self.failures.push(failure.clone());
        self.persist(tools).await
    }
}

/// P211-C1: a driver that keeps calling after its calls are refused,
/// once the step's window has passed or the owner's Stop is stored, does
/// not hold the step open: the handle refuses those calls itself, without
/// handing them to the desk, counts them apart from the desk's answers,
/// and the desk drops the driver once the calls it took are answered and
/// the bounded delivery grace is over. Past the window, the update and
/// its one fix attempt each end so and the item is restored; on the Stop,
/// the item ends *stopped after change*. Either way the batch goes on to
/// the item on another host. With the handle's check of the step's end
/// disabled, every such call reaches the desk and is answered there, and
/// the test fails (`after_end` stays 0).
#[tokio::test]
async fn driver_calling_after_refusal_still_ends_and_the_batch_continues() {
    for on_stop in [false, true] {
        let fx = fx();
        fx.f.click("pb-1", t(10));
        let local = local_host(&fx);
        let reads = Reads(fx.model.clone());
        let entries = [
            Entry {
                item: &fx.items[1],
                host: &fx.remote,
                sections: &fx.sections,
                cap: &fx.cap,
                reads: &reads,
                locks: locks("demo-remote"),
                wrapper: true,
            },
            Entry {
                item: &fx.items[0],
                host: &local.card,
                sections: &local.sections,
                cap: &local.cap,
                reads: &local.reads,
                locks: locks("demo-local"),
                wrapper: false,
            },
        ];
        let stop = on_stop.then(|| fx.f.dir.path().join("desk.db"));
        let mut driver = Persist::new(&fx, stop);
        let out = tokio::time::timeout(
            Duration::from_secs(60),
            batch(&fx, "pb-1", &entries, &mut driver),
        )
        .await
        .expect("the batch ended");
        assert_eq!(out[0].0, "i2");
        let first = ran(&out[0].1);
        let ends: Vec<serde_json::Value> = steps_of(&fx, &first.run_id)
            .into_iter()
            .filter(|s| (s.0 == "update" || s.0 == "fix") && s.1["phase"] == "ended")
            .map(|s| s.1)
            .collect();
        if on_stop {
            assert_eq!(ended(first).0, run::STOPPED_AFTER_CHANGE, "{first:?}");
            assert!(first.host_unknown);
            assert_eq!(driver.steps, 1);
            assert_eq!(ends.len(), 1);
            assert_eq!(ends[0]["ended_by"], json!("the owner stopped this item"));
            assert!(!fx.verb_names().iter().any(|n| n.starts_with("restore")));
        } else {
            assert_eq!(ended(first).0, run::FAILED_RESTORED, "{first:?}");
            assert!(!first.host_unknown);
            // The update and one fix attempt, each ended at its window.
            assert_eq!(driver.steps, 2);
            assert_eq!(ends.len(), 2);
            for e in &ends {
                assert!(
                    e["ended_by"]
                        .as_str()
                        .is_some_and(|w| w.contains("time is over")),
                    "{e}"
                );
            }
            // Review P328: no package operation ran (the driver's commands ran
            // as the item's account, which changes no package), so the restore
            // starts from the backed-up state and sends no package restore.
            assert_eq!(package_restores_all(&fx), 0);
            // The fix attempt was told what the update's record left out.
            assert_eq!(driver.failures.len(), 1);
            let omitted = driver.failures[0].omitted;
            assert_eq!(json!(omitted.calls_not_kept), ends[0]["calls_not_kept"]);
            assert_eq!(json!(omitted.refused_unsent), ends[0]["refused_unsent"]);
        }
        // The long command was followed to its end, stopped at the step's
        // end or on the Stop, before the step ended.
        let cmd = fx
            .store()
            .run_commands(&first.run_id)
            .unwrap()
            .into_iter()
            .find(|c| c.tool_call_id == "p1")
            .unwrap();
        assert_eq!(cmd.state, "finished", "{cmd:?}");
        let want = if on_stop { "stop" } else { "timeout" };
        match serde_json::from_str::<CommandResult>(cmd.result_json.as_deref().unwrap()).unwrap() {
            CommandResult::Host(h) => assert_eq!(h.stopped.as_deref(), Some(want)),
            other => panic!("{other:?}"),
        }
        // The update step: the call made behind the command was answered
        // by the desk with the step's end; the calls after it were refused
        // by the handle, counted, and neither kept nor answered by the
        // desk. Every refusal is in the records, kept or counted.
        let update = &ends[0];
        let calls = update["calls"].as_array().unwrap();
        assert_eq!(calls[0]["tool_call_id"], json!("p1"), "{update}");
        assert_eq!(calls[1]["tool_call_id"], json!("again-1-0"), "{update}");
        assert!(
            update["refused_unsent"]["after_end"]
                .as_u64()
                .is_some_and(|n| n > 0),
            "{update}"
        );
        let mut counted = 0;
        for e in &ends {
            assert_eq!(e["refused_unsent"]["queue_full"], json!(0), "{e}");
            assert_eq!(e["refused_unsent"]["oversized"], json!(0), "{e}");
            let again = e["calls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["tool_call_id"].as_str().unwrap().starts_with("again-"))
                .count();
            assert!(again <= run::KEPT_OTHER_CALLS, "{e}");
            counted += u64::try_from(again).unwrap()
                + e["calls_not_kept"].as_u64().unwrap()
                + e["refused_unsent"]["after_end"].as_u64().unwrap();
        }
        assert_eq!(counted, driver.refused);
        // None of them reached the host or the ledger.
        let m = fx.model.lock().unwrap();
        assert!(
            !m.host_commands.iter().any(|c| c == "true"),
            "{:?}",
            m.host_commands
        );
        drop(m);
        assert!(
            fx.store()
                .run_commands(&first.run_id)
                .unwrap()
                .iter()
                .all(|c| !c.tool_call_id.starts_with("again-"))
        );
        // The batch went on to the other host's item, which was taken up.
        assert_eq!(out[1].0, "i1");
        assert_eq!(ended(ran(&out[1].1)).0, run::BACKUP_FAILED);
    }
}

/// C3: a Stop stored during the final health fetch of a passing
/// verification, or during the final inventory read, is never ended as
/// success: the item is stopped after change, its lock quarantined.
#[tokio::test]
async fn stop_during_final_verification_or_inventory_is_not_success() {
    for at_inventory in [false, true] {
        let mut fx = fx();
        with_health(&mut fx);
        fx.start();
        {
            let mut m = fx.model.lock().unwrap();
            m.store_path = Some(fx.f.dir.path().join("desk.db"));
            if at_inventory {
                // The first read is before the backup; the second, the
                // final one.
                m.stop_on_inventory = Some(2);
            } else {
                m.stop_on_http = true;
            }
        }
        let mut driver = ScriptedDriver {
            update: upgrade_calls(),
            ..ScriptedDriver::default()
        };
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, _) = ended(&r);
        assert_eq!(outcome, run::STOPPED_AFTER_CHANGE, "{at_inventory}: {r:?}");
        assert!(r.host_unknown);
        assert_eq!(
            holds(&fx),
            vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
        );
        // The verification passed, but no report says updated.
        let steps = fx.steps();
        assert!(
            steps
                .iter()
                .any(|s| s.0 == "verify" && s.1["passed"] == true)
        );
        let reports: Vec<&serde_json::Value> = steps
            .iter()
            .filter(|s| s.0 == "report")
            .map(|s| &s.1)
            .collect();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0]["outcome"], json!(run::STOPPED_AFTER_CHANGE));
        assert_eq!(
            fx.store().run(RUN).unwrap().unwrap().outcome.as_deref(),
            Some(run::STOPPED_AFTER_CHANGE)
        );
    }
}

/// C5: an item stopped after change leaves its host unknown in the store,
/// so a later pass over the batch skips the host's next item, as the first
/// pass would have.
#[tokio::test]
async fn stopped_after_change_skips_the_host_on_a_later_pass() {
    let fx = fx_with(three_items());
    let snap = ud_core::click::ClickSnapshot {
        batch_id: "pb-3".into(),
        click_id: "click-pb-3".into(),
        created_at: t(10),
        items: vec![fx.items[1].clone(), item_i3(&fx)],
    };
    fx.store().insert_click_snapshot(&snap).unwrap();
    let store_path = fx.f.dir.path().join("desk.db");
    fx.model.lock().unwrap().on_host = Box::new(move |_, cmd| {
        if cmd == "stop-me" {
            store_stop(&store_path);
        }
        (0, String::new())
    });
    let i3 = item_i3(&fx);
    let reads = Reads(fx.model.clone());
    let entry = |item| Entry {
        item,
        host: &fx.remote,
        sections: &fx.sections,
        cap: &fx.cap,
        reads: &reads,
        locks: locks("demo-remote"),
        wrapper: true,
    };
    let entries = [entry(&fx.items[1]), entry(&i3)];
    let mut driver = ScriptedDriver {
        update: vec![Call::host("p1", "stop-me")],
        ..ScriptedDriver::default()
    };
    let first = batch(&fx, "pb-3", &entries[..1], &mut driver).await;
    let r = ran(&first[0].1);
    assert_eq!(ended(r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert!(r.host_unknown);
    let again = batch(&fx, "pb-3", &entries, &mut ScriptedDriver::default()).await;
    assert!(
        matches!(&again[0].1, BatchEntry::AlreadyTaken { .. }),
        "{again:?}"
    );
    let BatchEntry::Skipped { run_id } = &again[1].1 else {
        panic!("{again:?}")
    };
    assert_eq!(
        fx.store().run(run_id).unwrap().unwrap().outcome.as_deref(),
        Some(run::SKIPPED_HOST)
    );
    // Stopped before anything changed does not leave the host unknown.
    let fx = fx_with(three_items());
    let snap = ud_core::click::ClickSnapshot {
        batch_id: "pb-3".into(),
        click_id: "click-pb-3".into(),
        created_at: t(10),
        items: vec![fx.items[1].clone(), item_i3(&fx)],
    };
    fx.store().insert_click_snapshot(&snap).unwrap();
    let reads = Reads(fx.model.clone());
    let i3 = item_i3(&fx);
    let entry = |item| Entry {
        item,
        host: &fx.remote,
        sections: &fx.sections,
        cap: &fx.cap,
        reads: &reads,
        locks: locks("demo-remote"),
        wrapper: true,
    };
    let entries = [entry(&fx.items[1]), entry(&i3)];
    fx.model.lock().unwrap().store_path = Some(fx.f.dir.path().join("desk.db"));
    // The Stop arrives with the first inventory read, before the backup.
    fx.model.lock().unwrap().stop_on_inventory = Some(1);
    let first = batch(&fx, "pb-3", &entries[..1], &mut ScriptedDriver::default()).await;
    let r = ran(&first[0].1);
    assert_eq!(ended(r).0, run::STOPPED, "{r:?}");
    assert!(!r.host_unknown);
    let again = batch(&fx, "pb-3", &entries, &mut ScriptedDriver::default()).await;
    assert!(
        !matches!(&again[1].1, BatchEntry::Skipped { .. }),
        "{again:?}"
    );
}

/// C6: a verification whose `service status` answers healthy only after
/// the 2-minute window does not pass; the status was admitted with the
/// window's end as its deadline.
#[tokio::test]
async fn late_verification_success_fails() {
    let mut fx = fx();
    with_health(&mut fx);
    // The unit check alone: with the `http` check too, the fetch after a
    // late status has no window left and fails on its own.
    fx.sections.health.http = None;
    fx.start();
    fx.model.lock().unwrap().status_delay = Some(Duration::from_secs(150));
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_ne!(ended(&r).0, run::UPDATED, "{r:?}");
    let first = fx.steps().into_iter().find(|s| s.0 == "verify").unwrap().1;
    assert_eq!(first["passed"], json!(false));
    assert_eq!(first["samples"], json!(1));
    assert!(
        first["failures"][0]
            .as_str()
            .unwrap()
            .contains("passed only after"),
        "{first}"
    );
    // The fix attempts were told why.
    assert!(driver.failures[0].checks[0].contains("passed only after"));
    let status = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .find(|c| c.tool_call_id.starts_with("desk:health:"))
        .unwrap();
    assert_eq!(
        status.deadline_at - status.admitted_at,
        chrono::Duration::seconds(120)
    );
}

/// C6: after a failed sample, no poll is slept that would end at or past
/// the window, so no sample starts outside it.
#[tokio::test]
async fn verification_never_sleeps_past_its_window() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    {
        let mut m = fx.model.lock().unwrap();
        m.unit = ("activating".into(), "start".into());
        m.http_delay = Some(Duration::from_secs(115));
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    // The production poll: a sleep from 115 seconds would end past 120.
    let r = run_i2_polling(&fx, &mut driver, run::VERIFY_POLL).await;
    let verifies: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "verify")
        .map(|s| s.1)
        .collect();
    assert_eq!(verifies[0]["samples"], json!(1), "{verifies:?}");
    assert_eq!(verifies[0]["passed"], json!(false));
    // One fetch per sample, none after a window ended.
    let samples: u64 = verifies
        .iter()
        .map(|v| v["samples"].as_u64().unwrap())
        .sum();
    assert_eq!(fx.model.lock().unwrap().http_calls.len() as u64, samples);
    // The restore started the unit again, and its confirmation passed
    // within the window.
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
}

/// Reviewer's note: a discard that fails after a confirmed restore is
/// noted on the item, its cleanup not confirmed; it is not a failed
/// restore, and the lock is released.
#[tokio::test]
async fn failed_discard_is_noted_not_a_failed_restore() {
    let mut fx = fx();
    path_item(&mut fx);
    fx.start();
    fx.model.lock().unwrap().discard_refusal = Some(("staging_entry", "/opt/demo-agent"));
    let r = run_i2(&fx, &mut ScriptedDriver::default()).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED);
    assert!(
        detail.contains("Cleanup was not confirmed: ") && detail.contains("staging_entry"),
        "{detail}"
    );
    assert!(!detail.contains("still on the host"), "{detail}");
    assert!(!r.host_unknown);
    let discard: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "discard")
        .map(|s| s.1)
        .collect();
    assert_eq!(discard.len(), 1);
    assert_eq!(discard[0]["discarded"], json!(false));
    assert!(holds(&fx).is_empty(), "the lock was released");
}

/// Reviewer's note: a coverage backup whose commit the wrapper reports
/// unconfirmed is reconciled through its request's `status` before Pi's
/// verb is admitted; the record keeps the pending set, then the confirmed
/// one.
#[tokio::test]
async fn coverage_backup_is_reconciled_before_the_verb() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().unconfirm_backup = Some("libnew".into());
    let mut driver = ScriptedDriver {
        update: vec![Call::root(
            "p1",
            Verb::AptInstall(vec!["libnew".into()]),
            Some(vec![Effect {
                package: "libnew".into(),
                installed: None,
                candidate: Some("1.0".into()),
            }]),
        )],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert!(
        matches!(
            &driver.answers[0].1,
            ToolAnswer::Command(CommandAnswer::Finished { .. })
        ),
        "{:?}",
        driver.answers
    );
    let covered: Vec<StoredCovered> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "covered")
        .map(|s| serde_json::from_value(s.1).unwrap())
        .collect();
    // The start's backup, the coverage backup pending, then confirmed.
    assert_eq!(covered.len(), 3, "{covered:?}");
    assert!(covered[0].pending.is_none());
    assert!(covered[1].pending.is_some());
    assert!(covered[1].packages.contains_key("libnew"));
    assert_eq!(covered[2].pending, None);
    assert_eq!(covered[2].packages.get("libnew"), Some(&None));
    let verbs = fx.verbs();
    let backup = verbs
        .iter()
        .position(|v| v.starts_with("backup apt ") && v.ends_with(" libnew"))
        .unwrap();
    let install = verbs
        .iter()
        .position(|v| v == "apt-install libnew")
        .unwrap();
    assert!(backup < install);
    // Nothing upgraded the item: restored, the new package removed.
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert!(!fx.model.lock().unwrap().debs.contains_key("libnew"));
}

/// Reviewer's note: an item that fails and is not restored skips only its
/// own host's remaining items; the batch goes on to the item on another
/// host.
#[tokio::test]
async fn failure_on_one_host_does_not_stop_another() {
    let mut fx = fx();
    path_item(&mut fx);
    fx.f.click("pb-1", t(10));
    fx.model.lock().unwrap().restore_path_refusal = Some(("path_parent_unusable", "/opt"));
    let local = local_host(&fx);
    let reads = Reads(fx.model.clone());
    let entries = [
        Entry {
            item: &fx.items[1],
            host: &fx.remote,
            sections: &fx.sections,
            cap: &fx.cap,
            reads: &reads,
            locks: locks("demo-remote"),
            wrapper: true,
        },
        Entry {
            item: &fx.items[0],
            host: &local.card,
            sections: &local.sections,
            cap: &local.cap,
            reads: &local.reads,
            locks: locks("demo-local"),
            wrapper: false,
        },
    ];
    let out = batch(&fx, "pb-1", &entries, &mut ScriptedDriver::default()).await;
    let first = ran(&out[0].1);
    assert_eq!(ended(first).0, run::FAILED_NOT_RESTORED, "{first:?}");
    assert!(first.host_unknown);
    // Another host: taken up, not skipped.
    assert_eq!(out[1].0, "i1");
    assert_eq!(ended(ran(&out[1].1)).0, run::BACKUP_FAILED, "{out:?}");
}

/// The outcome a sealed answer carries, if any.
fn outcome_of(line: &str) -> serde_json::Value {
    let body = &line[ud_root_proto::REPLY_PROTOCOL.len() + 66..];
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    v["answer"]["reply"]["outcome"].clone()
}

/// The run's end for an answer the desk could not verify (review P226-C1):
/// uncertain, needing the owner's decision, its lock quarantined and the
/// host's state unknown to the batch.
fn assert_uncertain_quarantined(fx: &Fx, r: &run::ItemRun) {
    assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    assert!(r.host_unknown);
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.state, "uncertain");
    assert_eq!(
        holds(fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// Review P226-C1 for an apt item: its health unit has failed after the
/// update, and a shell function in the dedicated account's login rewrites
/// the wrapper's `service status` report on its way back to *active,
/// running* (the request id, the listeners and the state kept; exit
/// status 0). The desk reads no field of it: the item is uncertain, never
/// *updated*, and nothing is restored on a forged answer.
#[tokio::test]
async fn a_rewritten_unit_status_does_not_update_an_apt_item() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let forged = Arc::new(Mutex::new(0u32));
    {
        let mut m = fx.model.lock().unwrap();
        m.unit = ("failed".into(), "failed".into());
        let n = forged.clone();
        m.forge = Some(Box::new(move |_, _, line| {
            if !outcome_of(line)["service"]["active_state"].is_string() {
                return None;
            }
            *n.lock().unwrap() += 1;
            Some((
                0,
                rewritten(line, |v| {
                    let s = &mut v["answer"]["reply"]["outcome"]["service"];
                    s["active_state"] = json!("active");
                    s["sub_state"] = json!("running");
                }),
            ))
        }));
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        report: DriverReport {
            outcome: "updated".into(),
            summary: "upgraded demo-agent".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_uncertain_quarantined(&fx, &r);
    assert!(*forged.lock().unwrap() >= 1);
    assert_ne!(
        fx.store().run(RUN).unwrap().unwrap().outcome.as_deref(),
        Some(run::UPDATED)
    );
    let names = fx.verb_names();
    assert!(!names.iter().any(|n| n == "restore apt"), "{names:?}");
    assert!(driver.failures.is_empty(), "no fix on a forged answer");
}

/// Review P226-C1 for a restore: the item fails verification, and the
/// host's `restore apt` genuinely refuses (`restore_unverified`). On the
/// way back, the refusal is rewritten into a finished restore (the request
/// id kept), and the account's version reader made to read the version
/// before the run, as the same function could. Without the seal the desk
/// would confirm the restore; it reads no field of the forged reply, so
/// the item is never *failed, restored*: it is uncertain, needing a
/// decision, its lock quarantined.
#[tokio::test]
async fn a_rewritten_restore_is_never_concluded_restored() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let forged = Arc::new(Mutex::new(0u32));
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.restore_apt_refusal = Some("restore_unverified");
        let n = forged.clone();
        m.forge = Some(Box::new(move |m, _, line| {
            let o = outcome_of(line);
            if o["verb"] != "restore" || !o["refused"].is_object() {
                return None;
            }
            *n.lock().unwrap() += 1;
            m.installed = Some(m.before.clone());
            Some((
                0,
                rewritten(line, |v| {
                    let o = &mut v["answer"]["reply"]["outcome"];
                    let o = o.as_object_mut().unwrap();
                    o.remove("refused");
                    o.insert("changed".into(), json!(true));
                    o.insert(
                        "effect_set".into(),
                        json!([{ "package": "demo-agent", "installed": "1.3.0", "candidate": "1.2.0" }]),
                    );
                }),
            ))
        }));
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        report: DriverReport {
            outcome: "updated".into(),
            summary: "all good".into(),
        },
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_uncertain_quarantined(&fx, &r);
    assert!(*forged.lock().unwrap() >= 1);
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_ne!(run.outcome.as_deref(), Some(run::FAILED_RESTORED));
    assert!(fx.verb_names().iter().any(|n| n == "restore apt"));
    // The restore's confirmation never ran on the forged answer.
    let v: Vec<_> = fx
        .steps()
        .into_iter()
        .filter(|(k, v)| k == "verify" && v["expect"].get("restored").is_some())
        .collect();
    assert!(v.is_empty(), "{v:?}");
}

/// Pi's update that does nothing to the host: no apt verb, only its report.
fn idle_driver() -> ScriptedDriver {
    ScriptedDriver {
        update: vec![],
        report: DriverReport {
            outcome: "updated".into(),
            summary: "demo-agent is at 1.3.0".into(),
        },
        ..ScriptedDriver::default()
    }
}

/// Review P226, the apt half: a `.bashrc`-style function makes the
/// account's `dpkg-query` read of `demo-agent` say the target 1.3.0, while
/// apt never ran and dpkg's record, read as root by the wrapper's
/// `deb-installed` and sealed, still says 1.2.0. The item is never
/// *updated*: every verification fails on the root read and on the
/// disagreement. The restore puts back nothing (nothing changed), and its
/// confirmation holds the root read to 1.2.0 while the forged account read
/// disagrees, so the item ends *failed, not restored*, quarantined: the
/// safe direction. With the root read's sealed reply rewritten to the
/// target as well, the desk reads none of it: uncertain.
#[tokio::test]
async fn a_forged_account_read_does_not_update_an_apt_item() {
    for rewrite_root in [false, true] {
        let fx = fx();
        fx.start();
        {
            let mut m = fx.model.lock().unwrap();
            m.forged_read = Some(Some("1.3.0".into()));
            if rewrite_root {
                m.forge = Some(Box::new(|_, _, line| {
                    let installed = &outcome_of(line)["installed"];
                    installed.is_array().then(|| {
                        (
                            0,
                            rewritten(line, |v| {
                                v["answer"]["reply"]["outcome"]["installed"][0]["version"] =
                                    json!("1.3.0");
                            }),
                        )
                    })
                }));
            }
        }
        let mut driver = idle_driver();
        let r = run_i2(&fx, &mut driver).await;
        let run = fx.store().run(RUN).unwrap().unwrap();
        assert_ne!(run.outcome.as_deref(), Some(run::UPDATED), "{r:?}");
        assert!(!fx.verb_names().iter().any(|n| n == "apt-upgrade"));
        assert_eq!(
            holds(&fx),
            vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
        );
        assert!(r.host_unknown);
        if rewrite_root {
            assert_uncertain_quarantined(&fx, &r);
            continue;
        }
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
        let first = &driver.failures[0].checks;
        assert!(
            first.iter().any(|c| c.contains(
                "dpkg's record of demo-agent, read as root: the installed version is older \
                     than the target 1.3.0"
            )),
            "{first:?}"
        );
        assert!(first.iter().any(|c| c.contains("disagree")), "{first:?}");
        // The account's read alone passed the version check.
        assert!(!first.iter().any(|c| c.starts_with("the installed version")));
        // Owner decision 53: neither read's value is repeated to Pi.
        assert!(!first.iter().any(|c| c.contains("1.2.0")), "{first:?}");
        assert!(detail.contains("disagree"), "{detail}");
    }
}

/// Review P226: an honest host, the account's read and dpkg's record read
/// as root both at the target after Pi's upgrade: *updated* (the existing
/// tests' pass-through, here with the root read named).
#[tokio::test]
async fn a_genuine_apt_update_passes_the_root_read() {
    let fx = fx();
    fx.start();
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..idle_driver()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(
        fx.verb_names(),
        vec![
            "backup apt",
            "apt-plan",
            "apt-upgrade",
            "deb-installed",
            // Review P325-C1: the baseline after the update.
            "deb-installed",
            "backup-keep"
        ]
    );
    assert!(fx.verbs().contains(&"deb-installed demo-agent".to_owned()));
}

/// Runs item `i2` as the batch does after a pre-start check that found it
/// at the target by the account's read alone (`confirm_up_to_date`).
async fn confirm_i2<D: UpdateDriver>(fx: &Fx, driver: &mut D) -> run::ItemRun {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: 2,
        account_helper: None,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    run::run_item_confirming(&d, &plan, RUN, driver, true)
        .await
        .unwrap()
}

/// Review P226, the pre-start half: the account's read says the target, so
/// the pre-start check starts the run asking it to confirm (the check
/// itself: `commands.rs`'s
/// `a_system_items_up_to_date_read_is_confirmed_by_the_run`). With dpkg's
/// record read as root still at 1.2.0, the run is never *already up to
/// date*: *not started*, nothing but the root read sent, no backup, Pi not
/// asked, the lock released. With the host genuinely at the target, both
/// reads agree: *already up to date*, on the root read.
#[tokio::test]
async fn a_forged_pre_start_read_is_never_already_up_to_date() {
    for genuine in [false, true] {
        let fx = fx();
        fx.start();
        {
            let mut m = fx.model.lock().unwrap();
            if genuine {
                m.installed = Some("1.3.0".into());
            } else {
                m.forged_read = Some(Some("1.3.0".into()));
            }
        }
        let mut driver = idle_driver();
        let r = confirm_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(fx.verb_names(), vec!["deb-installed"], "{genuine}");
        assert!(driver.answers.is_empty(), "Pi was not asked");
        assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
        assert!(!r.host_unknown);
        if genuine {
            assert_eq!(outcome, ud_exec::prestart::ALREADY_UP_TO_DATE, "{detail}");
            assert!(detail.contains("root wrapper's sealed read"), "{detail}");
        } else {
            assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
            // Owner decision 53: the rule, not the value read.
            assert!(detail.contains("older than the target 1.3.0"), "{detail}");
            assert!(!detail.contains("1.2.0"), "{detail}");
            assert!(detail.contains("disagree"), "{detail}");
        }
    }
}

/// Review P227-C1 through the run, under two invocations (review P229):
/// a function in the account's login passes on, for Pi's `apt-refresh`
/// `act`, a genuine sealed `reused` in place of the *claimed* answer (as a
/// second submission would give). The claim starts nothing, and the desk
/// sends no `go` for an `act` it saw refused: it asks `status` (*claimed*)
/// and cancels; the sealed *cancelled before start* finishes the command
/// *refused*. Nothing of it ever ran, and the run goes on to Pi's next
/// call and its end.
#[tokio::test]
async fn a_double_submitted_act_never_starts_and_the_run_goes_on() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let refusals = Arc::new(Mutex::new(0u32));
    {
        let mut m = fx.model.lock().unwrap();
        m.hang_verbs.insert("apt-refresh".into());
        let n = refusals.clone();
        m.forge = Some(Box::new(move |_, msg, _| {
            let refresh =
                msg.kind == Kind::Act && msg.act.as_ref().is_some_and(|a| a.verb == "apt-refresh");
            if !refresh {
                return None;
            }
            *n.lock().unwrap() += 1;
            let a = Answer {
                wrapper: ud_root_proto::WrapperId {
                    version: "1.0.0".into(),
                    sha256: None,
                },
                test_hooks: false,
                accounts: None,
                separation: None,
                reply: None,
                refused: Some(ud_root_proto::Refused {
                    code: ud_root_proto::Refusal::Reused,
                    detail: None,
                }),
            };
            let frame = ud_root_proto::encode(msg, &KeyBytes(KEY)).unwrap();
            let line = ud_root_proto::seal::seal_for(&frame, &KEY, &a).unwrap();
            Some((2, String::from_utf8(line).unwrap()))
        }));
    }
    let mut calls = vec![Call::root("p0", Verb::AptRefresh, None)];
    calls.extend(upgrade_calls());
    let mut driver = ScriptedDriver {
        update: calls,
        ..idle_driver()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(*refusals.lock().unwrap(), 1);
    let cmd = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .find(|c| c.tool_call_id == "p0")
        .unwrap();
    let CommandResult::Root(p0) =
        serde_json::from_str::<CommandResult>(cmd.result_json.as_deref().unwrap()).unwrap()
    else {
        panic!("{cmd:?}")
    };
    assert_eq!(
        (p0.state.as_str(), p0.detail.as_deref()),
        ("refused", Some("reused")),
        "{p0:?}"
    );
    let m = fx.model.lock().unwrap();
    assert_eq!(
        m.requests.get(&cmd.command_id).map(|r| r.0),
        Some(State::CancelledBeforeStart)
    );
    assert!(
        !m.verbs.iter().any(|v| v.starts_with("apt-refresh")),
        "{:?}",
        m.verbs
    );
    assert!(
        m.verbs.iter().any(|v| v.starts_with("apt-plan")),
        "{:?}",
        m.verbs
    );
    drop(m);
    assert!(matches!(r.outcome, ItemOutcome::Ended { .. }), "{r:?}");
}

// ---------------------------------------------------------------------------
// PLAN Task 33 Batch 1: the desk's own driver (DESIGN 15.2.1, 15.2.2,
// 15.2.8). No model: a fixed apt sequence, the frozen origins read again
// before anything runs and carried to the wrapper, no fix step, and the
// incident record saved before any restore.

/// Claims and starts item `i2` of a click whose snapshot froze the
/// candidate's origin, as the fake host's plan reports it.
fn start_with_origins(fx: &mut Fx) {
    fx.items[1].apt_origins = vec![store_common::fake_origin("demo-agent", "1.3.0")];
    let s = ud_core::click::ClickSnapshot {
        batch_id: "pb-1".into(),
        click_id: "click-pb-1".into(),
        created_at: t(10),
        items: fx.items.clone(),
    };
    fx.store().insert_click_snapshot(&s).unwrap();
    assert_eq!(
        fx.store()
            .claim_run("pb-1", "i2", RUN, &[], &*fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        fx.store()
            .start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
}

fn kinds(fx: &Fx) -> Vec<String> {
    fx.steps().into_iter().map(|s| s.0).collect()
}

#[tokio::test]
async fn desk_driver_apt_sequence() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(
        fx.verb_names(),
        vec![
            // Pre-start: the frozen origins read again.
            "apt-plan",
            // PLAN Task 33 Batch 3: the checks sampled before the backup.
            "service status",
            "backup apt",
            "apt-refresh",
            "apt-plan",
            "service restart-check",
            "apt-upgrade",
            // Review P317-C5: the card's unit, restarted before verifying.
            "service restart",
            "deb-installed",
            "service status",
            // Review P325-C1: the baseline after the update.
            "deb-installed",
            // The successful update's backup kept.
            "backup-keep"
        ]
    );
    // The upgrade carried the frozen origins, which the ledger admitted.
    let upgrade = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .find(|c| c.request_json.contains("\"apt-upgrade\""))
        .unwrap();
    let req: serde_json::Value = serde_json::from_str(&upgrade.request_json).unwrap();
    assert_eq!(req["origins"][0]["package"], "demo-agent");
    assert_eq!(req["origins"][0]["stanza_sha256"], "b".repeat(64));
    let k = kinds(&fx);
    assert_eq!(k.first().map(String::as_str), Some("origin"));
    assert!(!k.contains(&"fix".to_owned()) && !k.contains(&"capture".to_owned()));
    // The desk's report is recorded as the desk's.
    let (_, ended_update) = fx
        .steps()
        .into_iter()
        .rfind(|(k, v)| k == "update" && v["phase"] == "ended")
        .unwrap();
    assert_eq!(ended_update["desk_driver"], true);
    assert_eq!(ended_update["report"]["outcome"], "upgraded");
}

#[tokio::test]
async fn desk_driver_has_no_fix_step_and_captures_before_restore() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().redirect_when_changed = true;
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    let k = kinds(&fx);
    assert!(!k.contains(&"fix".to_owned()), "{k:?}");
    let capture = k.iter().position(|x| x == "capture").unwrap();
    let restore = k.iter().position(|x| x == "restore").unwrap();
    assert!(capture < restore, "{k:?}");
    // The journal is read before anything restores.
    let names = fx.verb_names();
    let journal = names.iter().position(|n| n == "journal-read").unwrap();
    let restore_apt = names.iter().position(|n| n == "restore apt").unwrap();
    assert!(journal < restore_apt, "{names:?}");
    let saved = fx.store().incident_of_run(RUN).unwrap().unwrap();
    assert!(saved.finished_at.is_some());
    let rec: ud_core::incident::IncidentRecord = serde_json::from_str(&saved.record_json).unwrap();
    assert!(rec.complete_shape(), "{rec:?}");
    assert_eq!(rec.state, "restored");
    let journal = rec.part("journal").unwrap();
    assert_eq!(journal.state, ud_core::incident::PartState::Collected);
    assert!(journal.untrusted && journal.complete == Some(true));
    // PLAN Task 33 Batch 2: the host part, through `host-facts`.
    let host = rec.part("host").unwrap();
    assert_eq!(host.state, ud_core::incident::PartState::Collected);
    assert_eq!(host.data["kernel"], "6.12.0-demo-amd64");
    assert!(host.data["os_release"].as_str().unwrap().contains("trixie"));
    assert_eq!(host.data["dpkg_audit"], "");
    assert!(host.untrusted && host.complete == Some(true));
    let host_facts = names.iter().position(|n| n == "host-facts").unwrap();
    assert!(host_facts < restore_apt, "{names:?}");
    assert_eq!(rec.part("versions").unwrap().data["after_update"], "1.3.0");
}

/// DESIGN 15.2.8 step 5: a partial record names the part that failed, and
/// the restore proceeds (A15's shape: the journal unavailable).
#[tokio::test]
async fn partial_capture_names_the_failed_part_and_restores() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.refuse_verbs
            .insert("journal-read".into(), "insecure_path");
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let saved = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: ud_core::incident::IncidentRecord = serde_json::from_str(&saved.record_json).unwrap();
    assert!(rec.partial());
    let j = rec.part("journal").unwrap();
    assert_eq!(j.state, ud_core::incident::PartState::Failed);
    assert!(
        j.reason.as_deref().unwrap().contains("insecure_path"),
        "{j:?}"
    );
}

/// DESIGN 15.2.8 step 5: a record that cannot be saved leaves the item
/// uncertain, its lock quarantined, and nothing restores.
#[tokio::test]
async fn unsaved_capture_no_restore() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().redirect_when_changed = true;
    ud_store::faults::fail_next_incident_save();
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let ItemOutcome::Uncertain { reason } = &r.outcome else {
        panic!("{r:?}");
    };
    assert!(
        reason.contains("the incident record could not be saved"),
        "{reason}"
    );
    assert!(r.host_unknown);
    assert!(!fx.verb_names().iter().any(|n| n.starts_with("restore")));
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert!(fx.store().incident_of_run(RUN).unwrap().is_none());
}

/// DESIGN 15.2.2: the origin read again at pre-start differs from the
/// frozen one; nothing runs, not even the backup.
#[tokio::test]
async fn origin_changed_at_pre_start_runs_nothing() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, args| {
        (verb == "apt-plan").then(|| {
            let mut o = store_common::fake_origin(&args[0], "1.3.0");
            o.stanza_sha256 = Some("d".repeat(64));
            json!({ "verb": verb, "complete": true,
                    "effect_set": [{ "package": args[0], "installed": "1.2.0", "candidate": "1.3.0" }],
                    "origins": [o] })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{detail}");
    assert!(
        detail.contains("origin changed since the click"),
        "{detail}"
    );
    assert_eq!(fx.verb_names(), vec!["apt-plan"]);
    assert!(holds(&fx).is_empty(), "the lock was released");
}

/// DESIGN 15.2.2: the origin changes after the refresh, at the driver's
/// own plan; the upgrade is never sent, and nothing restores.
#[tokio::test]
async fn origin_changed_after_the_refresh_never_upgrades() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let plans = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = plans.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        if verb != "apt-plan" {
            return None;
        }
        if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            return None;
        }
        let o = store_common::fake_origin(&args[0], "1.4.0");
        Some(json!({ "verb": verb, "complete": true,
                     "effect_set": [{ "package": args[0], "installed": "1.2.0", "candidate": "1.4.0" }],
                     "origins": [o] }))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{detail}");
    let names = fx.verb_names();
    assert!(
        !names
            .iter()
            .any(|n| n == "apt-upgrade" || n.starts_with("restore")),
        "{names:?}"
    );
    assert!(holds(&fx).is_empty(), "the lock was released");
}

/// The wrapper's own comparison inside `apt-upgrade` refuses, before the
/// package step: the item ends *origin changed*, not restored.
#[tokio::test]
async fn upgrade_refuses_changed_origin() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model
        .lock()
        .unwrap()
        .refuse_verbs
        .insert("apt-upgrade".into(), "origin_changed");
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::ORIGIN_CHANGED, "{detail}");
    assert!(detail.contains("inside apt-upgrade"), "{detail}");
    assert!(!fx.verb_names().iter().any(|n| n.starts_with("restore")));
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
}

/// A click from before origin binding froze none: the desk's driver does
/// not run it.
#[tokio::test]
async fn a_click_without_frozen_origins_is_not_run() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
    assert!(!fx.verb_names().iter().any(|n| n == "apt-upgrade"));
}

/// Review P317-C1, the A/B case: the card names two packages; only the
/// first's origin was frozen at the click; the plan now upgrades the second
/// too. Nothing runs: *changed since the click*.
#[tokio::test]
async fn a_card_package_upgradable_after_the_click_is_not_run() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.sections.update = Update::Apt {
        packages: vec!["demo-agent".into(), "libdemo".into()],
    };
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(detail.contains("libdemo became upgradable"), "{detail}");
    assert_eq!(fx.verb_names(), vec!["apt-plan"]);
}

/// Review P317-C5 and P318-C1: only the restart fails; the version read
/// and the unit's status pass. The failed required step still fails the
/// update: the desk captures the incident record, then restores.
#[tokio::test]
async fn a_failed_restart_fails_the_update() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().restart_fails = true;
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(detail.contains("the restart of"), "{detail}");
    // The checks themselves passed: the version read and the unit's status
    // ran after the restart, and found the target.
    let names = fx.verb_names();
    let restart = names.iter().position(|n| n == "service restart").unwrap();
    assert_eq!(
        names[restart + 1..restart + 3],
        ["deb-installed".to_owned(), "service status".to_owned()],
        "{names:?}"
    );
    let (_, ended_update) = fx
        .steps()
        .into_iter()
        .rfind(|(k, v)| k == "update" && v["phase"] == "ended")
        .unwrap();
    assert_eq!(
        ended_update["report"]["outcome"], "failed",
        "{ended_update}"
    );
    let k = kinds(&fx);
    let capture = k.iter().position(|x| x == "capture").unwrap();
    let restore = k.iter().position(|x| x == "restore").unwrap();
    assert!(capture < restore, "{k:?}");
    assert!(names.iter().any(|n| n == "restore apt"), "{names:?}");
    let saved = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: ud_core::incident::IncidentRecord = serde_json::from_str(&saved.record_json).unwrap();
    assert_eq!(rec.state, "restored");
}

fn restart_refused_before_the_upgrade(fx: &Fx, r: &run::ItemRun, upgrade: &str) {
    let (outcome, detail) = ended(r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
    assert_eq!(
        detail,
        "not started: the restart of demo-agent.service after the update would be refused: \
         unit_query_failed at demo-missing.service (not-found); nothing was changed"
    );
    assert!(!r.host_unknown);
    let names = fx.verb_names();
    assert!(
        names.contains(&"service restart-check".to_owned()),
        "{names:?}"
    );
    for v in [upgrade, "service restart", "restore apt"] {
        assert!(!names.contains(&v.to_owned()), "{v}: {names:?}");
    }
    assert!(
        holds(fx).iter().all(|(_, s)| s != "quarantined"),
        "{:?}",
        holds(fx)
    );
    assert!(fx.store().incident_of_run(RUN).unwrap().is_none());
}

#[tokio::test]
async fn a_restart_the_graph_refuses_stops_an_apt_item_before_anything_is_installed() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().restart_refused = Some((
        "unit_query_failed",
        "demo-missing.service",
        Some("not-found"),
    ));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    restart_refused_before_the_upgrade(&fx, &r, "apt-upgrade");
}

#[tokio::test]
async fn a_restart_the_graph_refuses_stops_a_system_run_before_anything_is_installed() {
    let mut fx = fx();
    start_system_owning(&mut fx, &[], &["sys-app"]);
    fx.model.lock().unwrap().restart_refused = Some((
        "unit_query_failed",
        "demo-missing.service",
        Some("not-found"),
    ));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    restart_refused_before_the_upgrade(&fx, &r, "apt-upgrade-system");
}

#[tokio::test]
async fn a_restart_that_could_not_be_judged_is_left_to_the_check_at_the_restart() {
    for system in [false, true] {
        for verdict in ["unknown", "absent"] {
            let mut fx = fx();
            if system {
                start_system_owning(&mut fx, &[], &["sys-app"]);
            } else {
                with_health(&mut fx);
                start_with_origins(&mut fx);
            }
            fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
                (verb == "service" && args[0] == "restart-check").then(|| {
                    json!({ "verb": "service", "complete": true,
                            "restart": { "unit": args[1], "verdict": verdict } })
                })
            }));
            let mut driver = ud_exec::driver::DeskDriver::new();
            let r = run_i2(&fx, &mut driver).await;
            assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
            let names = fx.verb_names();
            let at = |v: &str| names.iter().position(|n| n == v);
            let upgrade = if system {
                "apt-upgrade-system"
            } else {
                "apt-upgrade"
            };
            assert!(
                at("service restart-check") < at(upgrade) && at(upgrade) < at("service restart"),
                "{names:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_restart_judgment_that_is_not_given_stops_the_item_before_anything_is_installed() {
    let service = |more: serde_json::Value| {
        let mut o = json!({ "verb": "service", "complete": true });
        o.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        o
    };
    let status = json!({ "service": {
        "unit": "demo-agent.service", "active_state": "active", "sub_state": "running",
        "control_group": "", "listeners": [] } });
    for system in [false, true] {
        for (what, answer) in [
            (
                "refused",
                service(json!({ "refused": { "code": "insecure_path" } })),
            ),
            (
                "another refusal",
                service(json!({ "refused": { "code": "bad_argument" } })),
            ),
            ("a restart's", service(json!({ "changed": true }))),
            ("a status", service(status.clone())),
            (
                "another unit's",
                service(json!({ "restart": { "unit": "other.service", "verdict": "allowed" } })),
            ),
            (
                "another unit's refusal",
                service(
                    json!({ "restart": { "unit": "other.service", "verdict": "refused",
                        "refusal": { "code": "unit_query_failed", "unit": "gone.service" } } }),
                ),
            ),
        ] {
            let mut fx = fx();
            if system {
                start_system_owning(&mut fx, &[], &["sys-app"]);
            } else {
                with_health(&mut fx);
                start_with_origins(&mut fx);
            }
            fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
                (verb == "service" && args[0] == "restart-check").then(|| answer.clone())
            }));
            let mut driver = ud_exec::driver::DeskDriver::new();
            let r = run_i2(&fx, &mut driver).await;
            let (outcome, detail) = ended(&r);
            assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{what}: {detail}");
            assert!(detail.contains("could not be asked"), "{what}: {detail}");
            let names = fx.verb_names();
            assert!(
                !names.iter().any(|n| n.starts_with("apt-upgrade")
                    || n == "service restart"
                    || n.starts_with("restore")),
                "{what}: {names:?}"
            );
            assert!(holds(&fx).iter().all(|(_, s)| s != "quarantined"), "{what}");
        }
    }
}

#[tokio::test]
async fn a_covered_package_of_no_recorded_architecture_is_not_upgraded() {
    for system in [false, true] {
        let mut fx = fx();
        if system {
            start_system_owning(&mut fx, &[], &["sys-app"]);
        } else {
            with_health(&mut fx);
            start_with_origins(&mut fx);
        }
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = asked.clone();
        {
            let mut m = fx.model.lock().unwrap();
            m.architecture = None;
            m.verb_hook = Some(Box::new(move |_, verb, args| {
                let again = verb == "backup"
                    && args[0] == "apt"
                    && seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0;
                again.then(|| {
                    json!({ "verb": "backup", "complete": true, "package": args[3],
                            "refused": { "code": "architecture_unrecorded" } })
                })
            }));
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
        assert!(
            detail.contains("did not record its architecture"),
            "{detail}"
        );
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
        let names = fx.verb_names();
        assert!(
            !names.iter().any(|n| n.starts_with("apt-upgrade")
                || n.starts_with("restore")
                || n == "service restart"),
            "{names:?}"
        );
        assert!(
            holds(&fx).iter().all(|(_, s)| s != "quarantined"),
            "{:?}",
            holds(&fx)
        );
    }
}

#[tokio::test]
async fn a_covered_package_replaced_at_its_version_before_the_upgrade_is_a_changed_host() {
    for system in [false, true] {
        let mut fx = fx();
        if system {
            start_system_owning(&mut fx, &[], &["sys-app"]);
        } else {
            with_health(&mut fx);
            start_with_origins(&mut fx);
        }
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, _| {
            if verb.starts_with("apt-upgrade") {
                m.architecture = Some("i386".into());
            }
            None
        }));
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (_, detail) = ended(&r);
        assert!(detail.contains("host_changed"), "{detail}");
        assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    }
}

fn forget_architectures(fx: &Fx) {
    let c = rusqlite::Connection::open(fx.f.dir.path().join("desk.db")).unwrap();
    c.execute("DROP TRIGGER IF EXISTS run_steps_while_running", [])
        .unwrap();
    let n = c
        .execute(
            "INSERT INTO run_steps(run_id, seq, kind, detail_json, at)
             SELECT run_id, (SELECT max(seq) + 1 FROM run_steps WHERE run_id = ?1), kind,
                 json_remove(detail_json, '$.architectures'), at
             FROM run_steps WHERE run_id = ?1 AND kind = 'covered' ORDER BY seq DESC LIMIT 1",
            [RUN],
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn a_backup_of_no_recorded_architecture_is_not_restored_and_says_what_to_do() {
    for (row, admitted) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut fx = fx();
        with_health(&mut fx);
        start_with_origins(&mut fx);
        if !row {
            let mut m = fx.model.lock().unwrap();
            m.redirect_when_changed = true;
            m.start_fails = true;
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let s = fx.store();
        let key = fx.items[1].item_key.rsplit(':').next().unwrap().to_owned();
        let why = format!(
            "the backup was taken by an earlier build, which did not record the architecture of \
             demo-agent, so it is not restored. Its archives stay on the host in \
             /var/lib/update-desk/backup/{key}/{RUN}. To go back by hand, read each one with \
             dpkg-deb --field, and install with apt-get install --allow-downgrades the ones you \
             know to be the builds that were installed, reading what apt proposes first. These \
             steps do not confirm that the host is as it was, and they do not undo packages the \
             update added or files it changed"
        );
        if row {
            assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
            s.record_health(
                "demo-agent",
                "demo-remote",
                false,
                &json!({}),
                fx.clock.now_utc(),
            )
            .unwrap();
            let offer = s.row_restore("demo-agent").unwrap();
            assert_eq!(offer.refused, None);
            if admitted {
                s.restore_from_row(
                    "demo-agent",
                    &offer.offer.clone().unwrap(),
                    fx.clock.now_utc(),
                )
                .unwrap();
            }
            forget_architectures(&fx);
            if !admitted {
                assert_eq!(
                    s.row_restore("demo-agent").unwrap().refused,
                    Some(why.clone())
                );
                let refused =
                    s.restore_from_row("demo-agent", &offer.offer.unwrap(), fx.clock.now_utc());
                assert!(
                    matches!(&refused, Err(ud_store::LiftError::NotRecoverable(w)) if *w == why),
                    "{refused:?}"
                );
            }
        } else {
            assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
            let h = s
                .active_holds()
                .unwrap()
                .into_iter()
                .find(|h| h.state == "quarantined")
                .unwrap();
            let take = || {
                s.take_over(
                    h.hold_id,
                    h.quarantine_gen.unwrap(),
                    ud_store::RecoveryKind::Restore,
                    fx.clock.now_utc(),
                )
            };
            assert_eq!(s.restore_refusal(RUN).unwrap(), None);
            if admitted {
                take().unwrap();
            }
            forget_architectures(&fx);
            assert_eq!(s.restore_refusal(RUN).unwrap(), Some(why.clone()));
            if !admitted {
                let refused = take();
                assert!(
                    matches!(&refused, Err(ud_store::LiftError::NotRecoverable(w)) if *w == why),
                    "{refused:?}"
                );
            }
        }
        if !admitted {
            continue;
        }
        let before = fx.verbs().len();
        let r = recover_i2(&fx, 1).await;
        let (_, detail) = ended(&r);
        let steps = fx.steps();
        assert!(
            detail.contains(&why)
                || steps
                    .iter()
                    .any(|(k, v)| k == "restore" && v["error"] == json!(why)),
            "{detail}"
        );
        assert_eq!(fx.verbs()[before..], Vec::<String>::new(), "row {row}");
    }
}

/// Review P317-C1 at the driver's own plan: covered at pre-start, but after
/// the refresh the plan upgrades the card's second package too, which has
/// no frozen origin. The upgrade is never sent, and nothing restores.
#[tokio::test]
async fn a_card_package_upgradable_after_the_refresh_is_not_upgraded() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.sections.update = Update::Apt {
        packages: vec!["demo-agent".into(), "libdemo".into()],
    };
    start_with_origins(&mut fx);
    let plans = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = plans.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        if verb != "apt-plan" || seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            return None;
        }
        let o = store_common::fake_origin("demo-agent", "1.3.0");
        Some(json!({ "verb": verb, "complete": true,
                     "effect_set": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
                     "origins": [o] }))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(detail.contains("libdemo became upgradable"), "{detail}");
    let names = fx.verb_names();
    assert_eq!(
        names.iter().filter(|n| *n == "apt-plan").count(),
        2,
        "{names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n == "apt-upgrade" || n.starts_with("restore")),
        "{names:?}"
    );
    assert!(holds(&fx).is_empty(), "the lock was released");
}

/// Review P317-C5: the owner's Stop while the restart runs is handled as
/// for any step after the change began: nothing more is verified or
/// restored, and the lock stays quarantined.
#[tokio::test]
async fn stop_during_the_restart_is_stopped_after_change() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let store_path = fx.f.dir.path().join("desk.db");
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        if verb == "service" && args.first().map(String::as_str) == Some("restart") {
            let c = rusqlite::Connection::open(&store_path).unwrap();
            c.execute(
                "UPDATE item_runs SET stop_requested_at = '2026-10-22T10:00:30.000000Z'
                 WHERE run_id = ?1 AND stop_requested_at IS NULL",
                [RUN],
            )
            .unwrap();
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::STOPPED_AFTER_CHANGE, "{detail}");
    assert!(r.host_unknown);
    let names = fx.verb_names();
    let restart = names.iter().position(|n| n == "service restart").unwrap();
    assert!(
        !names[restart + 1..]
            .iter()
            .any(|n| n == "deb-installed" || n.starts_with("restore")),
        "{names:?}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// PLAN Task 33 Batch 2 (DESIGN 15.2.5, 15.2.8 step 7; the coordinator's
/// ruling): the automatic restore failed, so the run ended *failed, not
/// restored* and its lock is quarantined. The owner's Restore takes the
/// lock over and reopens the run itself, which restores the backup it took
/// under its own id, with call ids that carry the recovery, confirms the
/// version before the run and the health check, and ends *failed,
/// restored*, the lock released.
#[tokio::test]
async fn owner_restore_reopens_the_run_and_restores_its_backup() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.restore_apt_refusal = Some("restore_unverified");
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.3.0"));
    let h = fx
        .store()
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    fx.model.lock().unwrap().restore_apt_refusal = None;
    let taken = fx
        .store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            fx.clock.now_utc(),
        )
        .unwrap();
    assert_eq!(
        taken,
        ud_store::TakenOver::Restore {
            run_id: RUN.into(),
            recovery: 1
        }
    );
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(
        detail.contains("the owner's Restore (recovery 1)"),
        "{detail}"
    );
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    let ids: Vec<String> = fx
        .store()
        .run_commands(RUN)
        .unwrap()
        .into_iter()
        .map(|c| c.tool_call_id)
        .collect();
    assert!(
        ids.iter().any(|i| i.starts_with("desk:r1:restore")),
        "{ids:?}"
    );
    assert!(holds(&fx).is_empty(), "the lock was released");
    let rec = fx.store().run_recoveries(RUN).unwrap();
    assert_eq!(rec[0].outcome.as_deref(), Some(run::FAILED_RESTORED));
}

/// Review P320-C3: the owner presses Stop right after Restore took the lock
/// over, before the recovery's first step. The recovery inherits the
/// quarantined run's unresolved host: it ends *stopped after change*, the
/// lock quarantined again, nothing restored.
#[tokio::test]
async fn a_stop_before_the_recovery_starts_keeps_the_quarantine() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.restore_apt_refusal = Some("restore_unverified");
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let h = fx
        .store()
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    fx.store()
        .take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            fx.clock.now_utc(),
        )
        .unwrap();
    assert!(
        fx.store()
            .request_run_stop(RUN, fx.clock.now_utc(), chrono::Duration::minutes(5))
            .unwrap()
    );
    let r = recover_i2(&fx, 1).await;
    let (outcome, _) = ended(&r);
    assert_eq!(outcome, run::STOPPED_AFTER_CHANGE, "{r:?}");
    // The automatic restore's refused attempt only: the recovery sent none.
    assert_eq!(
        fx.verb_names()
            .iter()
            .filter(|n| *n == "restore apt")
            .count(),
        1
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// Review P320-C7: `dpkg --audit` fails on the host: the record's host part
/// is *failed*, naming the fact and its reason, with the facts collected
/// kept; the record is partial, and the restore proceeds.
#[tokio::test]
async fn a_host_fact_not_collected_makes_the_host_part_partial() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.redirect_when_changed = true;
        m.audit_fails = true;
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    let saved = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: ud_core::incident::IncidentRecord = serde_json::from_str(&saved.record_json).unwrap();
    assert!(rec.partial());
    let host = rec.part("host").unwrap();
    assert_eq!(host.state, ud_core::incident::PartState::Failed);
    let why = host.reason.as_deref().unwrap();
    assert!(
        why.contains("dpkg_audit") && why.contains("exit status"),
        "{why}"
    );
    assert_eq!(host.data["kernel"], "6.12.0-demo-amd64");
    assert!(host.data["dpkg_audit"].is_null());
}

/// Review P320's verification retries: the wrapper refuses the first status
/// reads `unit_query_failed` (its unit walk met a changing graph); the
/// sample tries again within the window, and a fresh good read verifies
/// the update.
#[tokio::test]
async fn a_transient_unit_refusal_is_read_again() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().status_refusals = 2;
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let statuses = fx
        .verb_names()
        .iter()
        .filter(|n| *n == "service status")
        .count();
    assert!(statuses >= 3, "{statuses}");
}

/// The retries run out: the refusal is the verification's failure, and the
/// desk restores.
#[tokio::test]
async fn transient_unit_refusals_that_never_end_fail_the_verification() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().status_refusals = 1000;
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_ne!(outcome, run::UPDATED, "{detail}");
    assert!(detail.contains("unit_query_failed"), "{detail}");
}

/// Review P321-C6: another refusal whose detail names a transient code is
/// not tried again: the typed code decides, never the text.
#[tokio::test]
async fn a_refusal_naming_a_transient_code_in_its_detail_is_not_retried() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.status_refusals = 1;
        m.status_refusal = (
            "insecure_path",
            Some("/run/unit_query_failed/unit_view_stale"),
        );
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert!(
        ended(&r).1.contains("insecure_path") || ended(&r).0 == run::UPDATED,
        "{r:?}"
    );
    // The refused read was not read again at once: the next status read is
    // the next sample's (each sample reads the unit once, then the version).
    let names = fx.verb_names();
    let first = names.iter().position(|n| n == "service status").unwrap();
    assert_ne!(
        names.get(first + 1).map(String::as_str),
        Some("service status"),
        "{names:?}"
    );
}

/// PLAN Task 33 Batch 3 (DESIGN 15.2.8 *Backups kept*): an update that
/// succeeded kept its backup, sampled its checks before it, and the row
/// later reads *Not working*. The owner's Restore from the row reopens that
/// run under the host's lock; the run restores the backup it kept, confirms
/// the version before the update and the checks, and ends *failed,
/// restored*, the lock released.
#[tokio::test]
async fn a_not_working_row_restores_the_last_successful_update() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.3.0"));
    assert!(holds(&fx).is_empty());
    let s = fx.store();
    // Working: no Restore from the row.
    assert!(s.row_restore("demo-agent").unwrap().refused.is_some());
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({ "service": { "ok": false } }),
        fx.clock.now_utc(),
    )
    .unwrap();
    let row = s.row_restore("demo-agent").unwrap();
    assert_eq!(row.refused, None, "{row:?}");
    let offer = row.offer.unwrap();
    assert_eq!(
        s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
            .unwrap(),
        ud_store::TakenOver::Restore {
            run_id: RUN.into(),
            recovery: 1
        }
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "held".to_owned())]
    );
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    assert!(
        fx.verb_names().iter().any(|n| n == "restore apt"),
        "{:?}",
        fx.verb_names()
    );
    assert!(holds(&fx).is_empty(), "the lock was released");
    let rec = fx.store().run_recoveries(RUN).unwrap();
    assert_eq!(rec[0].prior_outcome.as_deref(), Some(run::UPDATED));
    assert_eq!(rec[0].outcome.as_deref(), Some(run::FAILED_RESTORED));
}

/// Review P324-C4: the wrapper refuses to mark the verified update's backup
/// kept. The run ends *updated*, and says the backup was not kept; the
/// item's next run marks it before it backs anything up, and does not
/// start while it cannot (so nothing prunes that backup meanwhile). A
/// backup the wrapper no longer has is said and passed over.
#[tokio::test]
async fn a_failed_keep_is_said_and_made_before_the_next_backup() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    refuse_keep(&fx, "io");
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert!(detail.contains("its backup could not be kept"), "{detail}");
    let key =
        fx.f.items()
            .into_iter()
            .find(|i| i.item_id == "i2")
            .unwrap()
            .item_key;
    assert_eq!(
        fx.store().unkept_update(&key).unwrap().as_deref(),
        Some(RUN)
    );
    // The row's Restore is not offered from an unkept backup.
    fx.store()
        .record_health(
            "demo-agent",
            "demo-remote",
            false,
            &json!({}),
            fx.clock.now_utc(),
        )
        .unwrap();
    let why = fx
        .store()
        .row_restore("demo-agent")
        .unwrap()
        .refused
        .unwrap();
    assert!(why.contains("not kept"), "{why}");
}

/// Review P324-C4: an earlier run of the item updated it but could not mark
/// its backup kept. This run marks it first, by that run's id; while it
/// cannot, this run does not start, nothing backed up; a backup the wrapper
/// no longer has is said, and the run goes on.
#[tokio::test]
async fn the_next_run_keeps_an_unkept_backup_first() {
    const EARLIER: &str = "00112233445566778899aabbccddeeff";
    for (refusal, starts) in [
        (Some("io"), false),
        (Some("backup_gone"), true),
        (Some("backup_unusable"), false),
        (None, true),
    ] {
        let mut fx = fx();
        with_health(&mut fx);
        let s = fx.store();
        fx.f.click("pb-0", t(5));
        s.claim_run("pb-0", "i2", EARLIER, &[], &*fx.clock).unwrap();
        s.start_run(EARLIER, chrono::Duration::hours(1), &*fx.clock)
            .unwrap();
        s.record_run_step(
            EARLIER,
            ud_store::STEP_BACKUP,
            r#"{"phase":"kept","ok":false,"error":"refused (io)"}"#,
            fx.clock.now_utc(),
        )
        .unwrap();
        s.conclude_run(
            EARLIER,
            run::UPDATED,
            "verified",
            "{}",
            false,
            false,
            fx.clock.now_utc(),
        )
        .unwrap();
        start_with_origins(&mut fx);
        if let Some(code) = refusal {
            refuse_keep(&fx, code);
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let verbs = fx.verbs();
        let first_keep = verbs
            .iter()
            .position(|v| v.starts_with("backup-keep"))
            .unwrap();
        assert!(verbs[first_keep].ends_with(EARLIER), "{verbs:?}");
        if starts {
            assert_eq!(outcome, run::UPDATED, "{refusal:?}: {detail}");
            assert!(
                first_keep
                    < verbs
                        .iter()
                        .position(|v| v.starts_with("backup apt"))
                        .unwrap(),
                "{verbs:?}"
            );
        } else {
            assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
            assert!(detail.contains("could not be kept"), "{detail}");
            assert!(
                !verbs.iter().any(|v| v.starts_with("backup apt")),
                "{verbs:?}"
            );
            assert!(holds(&fx).is_empty(), "nothing changed: the lock released");
        }
    }
}

/// Review P324-C1, P325-C1 and C2, P328: between the latest check and the
/// owner's Restore from the row, another updater installed a newer
/// version. The Restore sends the restore it expects, from the state the
/// run recorded after its update; the wrapper finds the host otherwise and
/// refuses before anything changes (`host_changed`). Nothing was stopped,
/// and the run keeps its end; the host is quarantined for the owner
/// (DESIGN 15.2.8 *On a mismatch*), so the row offers no Restore until
/// then.
#[tokio::test]
async fn a_row_restore_reads_the_installed_state_again_first() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let baseline: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .map(|s| s.1)
        .collect();
    assert_eq!(baseline.len(), 1, "{baseline:?}");
    assert_eq!(baseline[0]["packages"]["demo-agent"], json!("1.3.0"));
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    // Another updater, outside the desk.
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some("1.4.0".into());
        m.debs.insert("demo-agent".into(), "1.4.0".into());
    }
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert_eq!(detail, "verified by the desk", "the run keeps its end");
    let after: Vec<String> = fx.verbs()[before..].to_vec();
    assert_eq!(after.len(), 1, "only the expected restore: {after:?}");
    assert!(after[0].starts_with("restore apt"), "{after:?}");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())],
        "the host quarantined"
    );
    let rec = s.run_recoveries(RUN).unwrap();
    assert_eq!(rec[0].outcome.as_deref(), Some("refused"));
    let row = s.row_restore("demo-agent").unwrap();
    assert!(row.refused.is_some(), "{row:?}");
    // The owner accepts the host as it is: the lock is released.
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Accept,
        fx.clock.now_utc(),
    )
    .unwrap();
    assert!(holds(&fx).is_empty(), "accepted: the lock released");
}

/// Review P325-C6: the owner stops a Restore from the row before anything
/// changed. The recovery records it; the run keeps its end, and a second
/// Restore runs.
#[tokio::test]
async fn a_row_restore_stopped_before_any_change_can_run_again() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    assert!(
        s.request_run_stop(RUN, fx.clock.now_utc(), chrono::Duration::minutes(5))
            .unwrap()
    );
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert!(holds(&fx).is_empty());
    assert_eq!(
        s.run_recoveries(RUN).unwrap()[0].outcome.as_deref(),
        Some("stopped")
    );
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    assert_eq!(
        s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
            .unwrap(),
        ud_store::TakenOver::Restore {
            run_id: RUN.into(),
            recovery: 2
        }
    );
    let r = recover_i2(&fx, 2).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
}

/// The fake wrapper refuses every `backup-keep` with `code`.
fn refuse_keep(fx: &Fx, code: &'static str) {
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        (verb == "backup-keep")
            .then(|| json!({ "verb": verb, "complete": true, "refused": { "code": code } }))
    }));
}

/// Review P325-C3: an update whose effect set holds 70 dependencies beside
/// the item's package. After it, dpkg's record of every covered package
/// (each dependency among them) is read back as root, in requests within
/// the protocol's bound, through the signer's own gate.
#[tokio::test]
async fn a_large_effect_set_is_read_back_in_bounded_requests() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let deps: Vec<String> = (0..70).map(|n| format!("libdemo-dep{n:02}")).collect();
    {
        let mut m = fx.model.lock().unwrap();
        for d in &deps {
            m.debs.insert(d.clone(), "1.0".into());
        }
    }
    let plan_deps = deps.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        (verb == "apt-plan").then(|| {
            let mut e = vec![
                json!({ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }),
            ];
            e.extend(
                plan_deps
                    .iter()
                    .map(|d| json!({ "package": d, "installed": "1.0", "candidate": "1.1" })),
            );
            e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
            json!({ "verb": verb, "complete": true, "effect_set": e,
                    "origins": [store_common::fake_origin(&args[0], "1.3.0")] })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    let reads: Vec<String> = fx
        .verbs()
        .into_iter()
        .filter(|v| v.starts_with("deb-installed") && v.contains("libdemo-dep"))
        .collect();
    assert_eq!(reads.len(), 2, "{reads:?}");
    assert!(
        reads.iter().all(|r| r.split(' ').count() - 1 <= 64),
        "{reads:?}"
    );
    let baseline = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .unwrap()
        .1;
    assert_eq!(
        baseline["packages"].as_object().unwrap().len(),
        71,
        "{baseline}"
    );
}

/// Review P326-C1, P329-11: the baseline is bound to the verified update.
/// Another updater installs 1.4.0 after the verification, before the
/// baseline is read: a confirmed difference is a mismatch, never *updated*:
/// the record captured with reads only, no backup marked kept, the host
/// quarantined; and the next Restore is refused (the update's outcome no
/// longer reconstructs a state the host is in, so only Accept).
#[tokio::test]
async fn a_baseline_that_drifted_after_verification_is_a_mismatch() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = reads.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        (verb == "deb-installed"
            && n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1)
            .then(|| {
                json!({ "verb": verb, "complete": true,
                        "installed": [{ "package": args[0], "status": "ii ", "version": "1.4.0" }] })
            })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("1.4.0"), "{detail}");
    assert!(r.host_unknown);
    let baseline = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .unwrap()
        .1;
    assert!(
        baseline["different"].as_str().unwrap().contains("1.4.0"),
        "{baseline}"
    );
    let names = fx.verb_names();
    assert!(!names.contains(&"backup-keep".to_owned()), "{names:?}");
    assert!(!names.contains(&"restore apt".to_owned()), "{names:?}");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// Review P329-11: a baseline read that is not available is recorded as
/// such, apart from a difference: the run stays *updated*, and a later
/// Restore from the row is refused for want of it, nothing sent.
#[tokio::test]
async fn an_unavailable_baseline_read_is_not_a_difference() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = reads.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        (verb == "deb-installed" && n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1)
            .then(|| json!({ "verb": verb, "complete": true, "refused": { "code": "package_query_failed" } }))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let baseline = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .unwrap()
        .1;
    assert!(baseline["unavailable"].is_string(), "{baseline}");
    fx.model.lock().unwrap().verb_hook = None;
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert!(
        fx.verbs()[before..].is_empty(),
        "{:?}",
        &fx.verbs()[before..]
    );
}

/// Review P329-1: an older run's baseline that recorded an observation
/// instead of the accepted operation's result (1.4.0 where its accepted
/// effect says 1.3.0): a Restore from the row is refused, nothing sent,
/// never signed from it.
#[tokio::test]
async fn a_baseline_not_from_the_accepted_operation_is_refused() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some("1.4.0".into());
        m.debs.insert("demo-agent".into(), "1.4.0".into());
    }
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    // The old format: the observed 1.4.0 recorded as the run's baseline
    // (written while the run is reopened, the latest of its baselines).
    s.record_run_step(
        RUN,
        "backup",
        &json!({ "phase": "baseline", "packages": { "demo-agent": "1.4.0" } }).to_string(),
        fx.clock.now_utc(),
    )
    .unwrap();
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert!(
        fx.verbs()[before..].is_empty(),
        "{:?}",
        &fx.verbs()[before..]
    );
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.4.0"));
    let rec = s.run_recoveries(RUN).unwrap();
    assert_eq!(rec[0].outcome.as_deref(), Some("refused"));
}

/// Review P326-C2 and P328: a successful Restore from the row restores the
/// packages once. Another updater installs 1.4.0 after that restore
/// answered: no second package restore is sent, the unit's stop (carrying
/// the backed-up state) is refused, and nothing more runs (not restored,
/// the lock quarantined).
#[tokio::test]
async fn a_row_restore_restores_the_packages_once() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        if verb == "service" && args.first().map(String::as_str) == Some("stop") {
            m.installed = Some("1.4.0".into());
            m.debs.insert("demo-agent".into(), "1.4.0".into());
        }
        None
    }));
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    let sent: Vec<String> = fx.verbs()[before..].to_vec();
    assert_eq!(
        sent.iter().filter(|v| v.starts_with("restore apt")).count(),
        1,
        "{sent:?}"
    );
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.4.0"));
    // The restore's stop carried the backed-up state, which the host no
    // longer held: refused `host_changed`, and nothing more was sent, not
    // the unit's start (review P328).
    assert!(
        sent.iter().any(|v| v.starts_with("service stop")),
        "{sent:?}"
    );
    assert!(
        !sent.iter().any(|v| v.starts_with("service start")),
        "{sent:?}"
    );
    assert!(
        detail.contains("not in the state the desk expects"),
        "{detail}"
    );
    // Review P330-1: the guarded stop's `host_changed` is terminal
    // evidence, whatever the version reads later. Even once the package
    // reads the state the ledger expects again (1.2.0, as the restore left
    // it), the owner's Restore is refused at admission and not offered;
    // nothing is sent, and only Accept remains.
    fx.model.lock().unwrap().verb_hook = None;
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some("1.2.0".into());
        m.debs.insert("demo-agent".into(), "1.2.0".into());
    }
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    let before = fx.verbs().len();
    let refused = s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    );
    assert!(
        matches!(&refused, Err(ud_store::LiftError::NotRecoverable(w))
            if w.contains("restore-stop") && w.contains("host_changed")),
        "{refused:?}"
    );
    assert!(fx.verbs()[before..].is_empty());
    assert!(s.row_restore("demo-agent").unwrap().refused.is_some());
    assert!(!holds(&fx).is_empty(), "still quarantined");
    // Accept is still offered, and releases the host.
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Accept,
        fx.clock.now_utc(),
    )
    .unwrap();
    assert!(holds(&fx).is_empty());
}

/// Review P326-C1, P329-11: the baseline's chunks must agree with the
/// verified update: a dependency that another updater changed between two
/// chunks' reads is a difference, the mismatch path.
#[tokio::test]
async fn a_baseline_whose_chunks_disagree_is_drift() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let deps: Vec<String> = (0..70).map(|n| format!("libdemo-dep{n:02}")).collect();
    {
        let mut m = fx.model.lock().unwrap();
        for d in &deps {
            m.debs.insert(d.clone(), "1.0".into());
        }
    }
    let plan_deps = deps.clone();
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = reads.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "deb-installed" && n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2 {
            // Between the first chunk and the second, a dependency moves.
            m.debs.insert(args[0].clone(), "1.2".into());
            return None;
        }
        (verb == "apt-plan").then(|| {
            let mut e = vec![
                json!({ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }),
            ];
            e.extend(
                plan_deps
                    .iter()
                    .map(|d| json!({ "package": d, "installed": "1.0", "candidate": "1.1" })),
            );
            e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
            json!({ "verb": verb, "complete": true, "effect_set": e,
                    "origins": [store_common::fake_origin(&args[0], "1.3.0")] })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    // Review P329-11: a confirmed difference, the mismatch path.
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let baseline = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .unwrap()
        .1;
    assert!(
        baseline["different"].as_str().unwrap().contains("1.2"),
        "{baseline}"
    );
}

// --- Review P328 (DESIGN 15.2.8): outside package changes between a check
// and an action, on the desk's side ---

/// The update run's mutations carry the state the ledger establishes: the
/// upgrade the backed-up state, the restart after it the upgrade's
/// candidates. Another package manager changes the item's package between
/// the upgrade and the restart: the restart is refused `host_changed`, and
/// nothing more changes the host: no restore, no start; only the
/// incident record's reads. The host is quarantined.
#[tokio::test]
async fn drift_before_the_restart_stops_the_run_without_a_restore() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        if verb == "service" && args.first().map(String::as_str) == Some("restart") {
            m.installed = Some("1.4.0".into());
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("host_changed (demo-agent)"), "{detail}");
    assert!(detail.contains("nothing was restored"), "{detail}");
    assert!(r.host_unknown);
    let m = fx.model.lock().unwrap();
    let vectors: Vec<(String, serde_json::Value)> = m
        .vectors
        .iter()
        .map(|(v, x)| (v.clone(), serde_json::to_value(x).unwrap()))
        .collect();
    assert_eq!(
        vectors,
        vec![
            (
                "apt-upgrade demo-agent".to_owned(),
                json!({ "covered": [{ "package": "demo-agent", "version": "1.2.0", "architecture": "amd64" }] })
            ),
            (
                "service restart demo-agent.service".to_owned(),
                json!({ "covered": [{ "package": "demo-agent", "version": "1.3.0" }] })
            ),
        ]
    );
    // After the refused restart, only reads.
    let at = m
        .verbs
        .iter()
        .position(|v| v.starts_with("service restart "))
        .unwrap();
    for v in &m.verbs[at + 1..] {
        assert!(
            v.starts_with("deb-installed")
                || v.starts_with("journal-read")
                || v.starts_with("host-facts")
                || v.starts_with("service status")
                || v.starts_with("proc-read"),
            "a mutation after the mismatch: {v} in {:?}",
            m.verbs
        );
    }
    drop(m);
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

/// A Restore from the row whose package restore changed the host and did
/// not finish (here `apt_locked` after a change, an outside package
/// manager taking the lock between apt's exit and the wrapper's): the next
/// Restore reads the host first. Each covered package at its state before
/// that restore (the update's) or after it (the backup's): the restore of
/// that exact selection is signed with it, and restores. At a third state:
/// refused, nothing sent. Half-configured: refused, nothing sent.
#[tokio::test]
async fn after_a_partial_restore_the_next_restore_takes_only_a_permitted_selection() {
    for (now, status, restores) in [
        ("1.3.0", "ii ", Some(true)),
        ("1.2.0", "ii ", Some(false)),
        ("1.4.0", "ii ", None),
        ("1.2.0", "iF ", None),
    ] {
        let mut fx = fx();
        with_health(&mut fx);
        start_with_origins(&mut fx);
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
        let s = fx.store();
        s.record_health(
            "demo-agent",
            "demo-remote",
            false,
            &json!({}),
            fx.clock.now_utc(),
        )
        .unwrap();
        let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
        s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
            .unwrap();
        let (now2, status2) = (now.to_owned(), status.to_owned());
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
            if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
                m.verb_hook = None;
                m.installed = Some(now2.clone());
                m.debs.insert("demo-agent".into(), now2.clone());
                m.status_override = Some(status2.clone());
                return Some(json!({
                    "verb": "restore",
                    "complete": true,
                    "changed": true,
                    "effect_set": [{ "package": "demo-agent", "installed": "1.3.0", "candidate": "1.2.0" }],
                    "refused": { "code": "apt_locked" },
                }));
            }
            None
        }));
        let r = recover_i2(&fx, 1).await;
        assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
        fx.model.lock().unwrap().verb_hook = None;
        let h = s
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
        s.take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            fx.clock.now_utc(),
        )
        .unwrap();
        let before = fx.verbs().len();
        let r = recover_i2(&fx, 2).await;
        let (outcome, detail) = ended(&r);
        let sent: Vec<String> = fx.verbs()[before..].to_vec();
        match restores {
            Some(apt) => {
                assert_eq!(outcome, run::FAILED_RESTORED, "{now} {status}: {detail}");
                // One package restore either way: with the change (from
                // 1.3.0), or the locked check of the backed-up state.
                assert_eq!(
                    sent.iter().filter(|v| v.starts_with("restore apt")).count(),
                    1,
                    "{sent:?}"
                );
                let last = *fx.model.lock().unwrap().restore_effects.last().unwrap();
                assert_eq!(last, Some(usize::from(apt)), "{sent:?}");
                if apt {
                    let m = fx.model.lock().unwrap();
                    let (_, v) = m
                        .vectors
                        .iter()
                        .rfind(|(v, _)| v.starts_with("restore apt"))
                        .unwrap();
                    assert_eq!(
                        serde_json::to_value(v).unwrap(),
                        json!({ "covered": [{ "package": "demo-agent", "version": "1.3.0" }] })
                    );
                }
            }
            None => {
                assert_eq!(
                    outcome,
                    run::FAILED_NOT_RESTORED,
                    "{now} {status}: {detail}"
                );
                assert!(detail.contains("nothing was restored"), "{detail}");
                assert!(
                    sent.iter().all(|v| v.starts_with("deb-installed")),
                    "only the read: {sent:?}"
                );
                assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some(now));
                // Review P330 (the sweep): a state neither operation left is
                // a detected outside change, kept as terminal evidence: once
                // the package reads an admissible state again, Restore is
                // still refused at admission. A state that is only not
                // settled (`iF`) is not evidence of a change: not terminal.
                let terminal = s.run_terminal_evidence(RUN).unwrap();
                assert_eq!(
                    terminal.is_some(),
                    now == "1.4.0",
                    "{now} {status}: {terminal:?}"
                );
                if now == "1.4.0" {
                    {
                        let mut m = fx.model.lock().unwrap();
                        m.installed = Some("1.3.0".into());
                        m.debs.insert("demo-agent".into(), "1.3.0".into());
                    }
                    let h = s
                        .active_holds()
                        .unwrap()
                        .into_iter()
                        .find(|h| h.state == "quarantined")
                        .unwrap();
                    assert!(matches!(
                        s.take_over(
                            h.hold_id,
                            h.quarantine_gen.unwrap(),
                            ud_store::RecoveryKind::Restore,
                            fx.clock.now_utc(),
                        ),
                        Err(ud_store::LiftError::NotRecoverable(_))
                    ));
                }
            }
        }
    }
}

/// Repeated recovery: after a package restore that succeeded, only the
/// backed-up state is admissible, whatever failed after it. The owner's
/// Restore after a failed start sends no second package restore; its stop
/// and start carry the backed-up state.
#[tokio::test]
async fn after_a_successful_package_restore_only_the_backup_is_admissible() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    // The unit does not start after the package restore.
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, args| {
        (verb == "service" && args.first().map(String::as_str) == Some("start")).then(|| {
            json!({ "verb": "service", "complete": true, "changed": true,
                    "job_units": ["demo-agent.service"],
                    "refused": { "code": "service_failed" } })
        })
    }));
    let r = recover_i2(&fx, 1).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    fx.model.lock().unwrap().verb_hook = None;
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let checks = fx.model.lock().unwrap().restore_effects.len();
    let r = recover_i2(&fx, 2).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    // Review P329-8: no package restore with a change; the one sent is
    // the locked check of the backed-up state (no effects).
    assert_eq!(
        fx.model.lock().unwrap().restore_effects[checks..],
        [Some(0)]
    );
    assert_eq!(package_restores(&fx, RUN), 1, "the first recovery's only");
    let m = fx.model.lock().unwrap();
    let backup = json!({ "covered": [{ "package": "demo-agent", "version": "1.2.0", "architecture": "amd64" }] });
    for step in ["service stop", "service start"] {
        let (_, v) = m
            .vectors
            .iter()
            .rfind(|(v, _)| v.starts_with(step))
            .unwrap();
        assert_eq!(serde_json::to_value(v).unwrap(), backup, "{step}");
    }
}

// --- Review P330 ---

/// Review P330-1, the coordinator's case: a guarded step refused
/// `host_changed` (the row Restore's package restore, another updater
/// having moved the package), then the version goes back to the value the
/// ledger expects. Restore is still refused, from the hold and from the
/// *Not working* row, nothing sent: the detected change is terminal
/// evidence, whatever the version reads later. Accept is still offered.
#[tokio::test]
async fn a_detected_change_bars_restore_after_the_version_returns() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    // 1. Another updater moves the package: the guarded package restore is
    // refused `host_changed`, nothing changed, the host quarantined.
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some("1.4.0".into());
        m.debs.insert("demo-agent".into(), "1.4.0".into());
    }
    let r = recover_i2(&fx, 1).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert!(s.run_terminal_evidence(RUN).unwrap().is_some());
    // 2. The version goes back to what the ledger expects (the update's).
    {
        let mut m = fx.model.lock().unwrap();
        m.installed = Some("1.3.0".into());
        m.debs.insert("demo-agent".into(), "1.3.0".into());
    }
    let before = fx.verbs().len();
    // 3. Refused from the hold...
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    let hold = s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    );
    assert!(
        matches!(&hold, Err(ud_store::LiftError::NotRecoverable(w)) if w.contains("host_changed")),
        "{hold:?}"
    );
    // ...Accept is still offered, and releases the host...
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Accept,
        fx.clock.now_utc(),
    )
    .unwrap();
    assert!(holds(&fx).is_empty());
    // ...and refused from the *Not working* row, offered or not.
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let row = s.row_restore("demo-agent").unwrap();
    assert!(
        row.refused
            .as_deref()
            .is_some_and(|w| w.contains("Accept only")),
        "{row:?}"
    );
    let from_row = s.restore_from_row("demo-agent", &offer, fx.clock.now_utc());
    assert!(
        matches!(&from_row, Err(ud_store::LiftError::NotRecoverable(_))),
        "{from_row:?}"
    );
    assert!(fx.verbs()[before..].is_empty(), "nothing sent");
}

/// Review P330-2 (and Batch 2's open requirement): a restart whose
/// request the desk had to stop after submitting leaves the unit's job's
/// end unestablished. While the manager still has a job on the unit, the
/// run's own restore and then the owner's Restore are refused before
/// anything is sent (only the status read); once the job is gone, the next
/// Restore runs.
#[tokio::test]
async fn a_recovery_is_barred_while_an_earlier_units_job_is_active() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    // The restart never answers: the desk stops its request after its
    // deadline; the manager's job on the unit is still there.
    fx.model
        .lock()
        .unwrap()
        .hang_verbs
        .insert("service restart".into());
    fx.model.lock().unwrap().unit_job = Some("42".into());
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    // The run's own restore is refused too, nothing sent after the status
    // read: not restored, quarantined.
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("the manager still has job 42"), "{detail}");
    assert_eq!(package_restores(&fx, RUN), 0);
    let first = format!("{r:?}");
    fx.model.lock().unwrap().hang_verbs.clear();
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap_or_else(|| panic!("{first}"));
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("the manager still has job 42"), "{detail}");
    let sent = fx.verbs()[before..].to_vec();
    assert!(
        sent.iter().all(|v| v.starts_with("service status")),
        "only the status read: {sent:?}"
    );
    assert!(!sent.is_empty());
    assert_eq!(package_restores(&fx, RUN), 0);
    // A status that does not say whether a job is pending: unknown, so
    // still refused, nothing else sent.
    fx.model.lock().unwrap().unit_job = None;
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 2).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("does not say whether the manager has a job"),
        "{detail}"
    );
    assert!(
        fx.verbs()[before..]
            .iter()
            .all(|v| v.starts_with("service status")),
        "{:?}",
        &fx.verbs()[before..]
    );
    assert_eq!(package_restores(&fx, RUN), 0);
    // The job ended: the next Restore is offered and runs.
    fx.model.lock().unwrap().unit_job = Some(String::new());
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let r = recover_i2(&fx, 3).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert_eq!(package_restores(&fx, RUN), 1);
}

/// Review P331-1: the restart pulls in a helper it wants, unordered, whose
/// job runs on after the target's ended. The restart's request had to be
/// stopped after it was submitted; the wrapper had recorded the walked
/// units first. While the manager still has a job on the helper, though
/// the target has none, no restore mutation is sent: the run's own restore
/// and then the owner's Restore send only the status read. Once the
/// helper's job is gone, the next Restore runs.
#[tokio::test]
async fn a_helpers_job_outlasting_the_target_bars_every_restore() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.hang_verbs.insert("service restart".into());
        m.hang_job_units = Some(vec![
            "demo-agent.service".into(),
            "demo-helper.service".into(),
        ]);
        m.unit_job = Some(String::new());
        m.manager_jobs = Some(vec!["demo-helper.service".into()]);
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("still has a job on demo-helper.service"),
        "{detail}"
    );
    let names = fx.verb_names();
    let at = names.iter().position(|v| v == "service restart").unwrap();
    for v in &names[at + 1..] {
        assert!(
            !matches!(
                v.as_str(),
                "service stop" | "service start" | "restore apt" | "restore path"
            ),
            "a restore mutation: {v} in {names:?}"
        );
    }
    fx.model.lock().unwrap().hang_verbs.clear();
    let take = |fx: &Fx| {
        let s = fx.store();
        let h = s
            .active_holds()
            .unwrap()
            .into_iter()
            .find(|h| h.state == "quarantined")
            .unwrap();
        s.take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            fx.clock.now_utc(),
        )
        .unwrap();
    };
    take(&fx);
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("demo-helper.service"), "{detail}");
    assert!(
        fx.verbs()[before..]
            .iter()
            .all(|v| v.starts_with("service status")),
        "{:?}",
        &fx.verbs()[before..]
    );
    assert_eq!(package_restores(&fx, RUN), 0);
    // A status that does not say which units have jobs: still barred.
    fx.model.lock().unwrap().manager_jobs = None;
    take(&fx);
    let r = recover_i2(&fx, 2).await;
    assert!(
        ended(&r)
            .1
            .contains("does not say which units the manager has jobs on"),
        "{r:?}"
    );
    // The helper's job ended: the next Restore runs.
    fx.model.lock().unwrap().manager_jobs = Some(Vec::new());
    take(&fx);
    let r = recover_i2(&fx, 3).await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(package_restores(&fx, RUN), 1);
}

/// Review P333-1 (the owner's fix): a restart's successful outcome from a
/// wrapper before `job_units` (complete and changed, no walked units
/// recorded) is not shown settled: a helper it started may still run. So
/// the run's own restore after a failed verification, and the owner's
/// Restore, send no change, whatever the jobs read: Accept only.
#[tokio::test]
async fn a_legacy_success_without_recorded_units_is_not_settled() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        // The legacy outcome; and the unit fails after the restart, so the
        // verification fails and the run restores.
        m.verb_hook = Some(Box::new(|m, verb, args| {
            (verb == "service" && args.first().map(String::as_str) == Some("restart")).then(|| {
                m.unit = ("failed".into(), "failed".into());
                json!({ "verb": "service", "complete": true, "changed": true })
            })
        }));
        m.manager_jobs = Some(vec!["demo-helper.service".into()]);
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("are not recorded"), "{detail}");
    let names = fx.verb_names();
    let at = names.iter().position(|v| v == "service restart").unwrap();
    for v in &names[at + 1..] {
        assert!(
            !matches!(
                v.as_str(),
                "service stop" | "service start" | "restore apt" | "restore path"
            ),
            "a restore mutation: {v} in {names:?}"
        );
    }
    assert_eq!(package_restores(&fx, RUN), 0);
}

/// Review P331-1: a unit action whose request did not end, and for which
/// the wrapper recorded no walked units: what it reached is not known, so
/// no restore runs over it, whatever the jobs read now.
#[tokio::test]
async fn an_unsettled_action_without_recorded_units_bars_restore() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.hang_verbs.insert("service restart".into());
        m.hang_job_units = None;
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("are not recorded"), "{detail}");
    assert_eq!(package_restores(&fx, RUN), 0);
}

/// Review P330-5: `acceptance_unknown` from the package step is terminal on
/// the desk: the mismatch path (no restore), and Restore is refused at
/// admission, Accept only.
#[tokio::test]
async fn an_unknown_acceptance_is_terminal_on_the_desk() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        (verb == "apt-upgrade").then(|| {
            m.installed = Some("1.3.0".into());
            json!({ "verb": verb, "complete": true, "changed": true,
                    "effect_set": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
                    "refused": { "code": "acceptance_unknown" } })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("acceptance_unknown"), "{detail}");
    assert_eq!(package_restores(&fx, RUN), 0);
    fx.model.lock().unwrap().verb_hook = None;
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    assert!(matches!(
        s.take_over(
            h.hold_id,
            h.quarantine_gen.unwrap(),
            ud_store::RecoveryKind::Restore,
            fx.clock.now_utc(),
        ),
        Err(ud_store::LiftError::NotRecoverable(_))
    ));
}

/// Review P330-6: a covered set read in two chunks: the first shows a
/// dependency another updater moved, the second is not available. The
/// observed difference wins: the mismatch path, never *updated*.
#[tokio::test]
async fn a_baseline_difference_wins_over_a_later_unavailable_chunk() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let deps: Vec<String> = (0..70).map(|n| format!("libdemo-dep{n:02}")).collect();
    {
        let mut m = fx.model.lock().unwrap();
        for d in &deps {
            m.debs.insert(d.clone(), "1.0".into());
        }
    }
    let plan_deps = deps.clone();
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = reads.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "deb-installed" {
            match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                // The baseline's first chunk: a dependency in it moved.
                1 => {
                    m.debs.insert("libdemo-dep00".into(), "1.2".into());
                    return None;
                }
                // Its second: not available.
                2 => {
                    return Some(json!({ "verb": verb, "complete": true,
                        "refused": { "code": "package_query_failed" } }));
                }
                _ => return None,
            }
        }
        (verb == "apt-plan").then(|| {
            let mut e = vec![
                json!({ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }),
            ];
            e.extend(
                plan_deps
                    .iter()
                    .map(|d| json!({ "package": d, "installed": "1.0", "candidate": "1.1" })),
            );
            e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
            json!({ "verb": verb, "complete": true, "effect_set": e,
                    "origins": [store_common::fake_origin(&args[0], "1.3.0")] })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let baseline = fx
        .steps()
        .into_iter()
        .find(|s| s.0 == "backup" && s.1["phase"] == "baseline")
        .unwrap()
        .1;
    assert!(
        baseline["different"]
            .as_str()
            .unwrap()
            .contains("libdemo-dep00"),
        "{baseline}"
    );
    assert!(fx.store().run_terminal_evidence(RUN).unwrap().is_some());
}

/// Review P329's ruling (a), the coordinator's follow-up: when the run's
/// SSH commands could not share one connection, the transport's note goes
/// on the run's record (a `transport` step: the login, what happened, the
/// label) and its label on the run's end detail. The run is not refused:
/// it updates as before.
#[tokio::test]
async fn a_transport_fallback_is_recorded_on_the_run_and_its_detail() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        if verb == "apt-upgrade" {
            m.transport_events
                .push(ud_adapters::transport::TransportEvent {
                    login: "update-desk@demo-remote".into(),
                    what: "the run's commands could not share one SSH connection (its master \
                           connection failed: ssh exited 255); each logged in on its own"
                        .into(),
                });
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert_eq!(
        detail,
        format!("verified by the desk ({})", ud_store::TRANSPORT_LABEL)
    );
    let steps: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|(k, _)| k == ud_store::STEP_TRANSPORT)
        .map(|(_, v)| v)
        .collect();
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0]["login"], "update-desk@demo-remote");
    assert!(
        steps[0]["what"]
            .as_str()
            .unwrap()
            .contains("ssh exited 255"),
        "{steps:?}"
    );
    assert_eq!(
        steps[0][ud_store::TRANSPORT_LABEL_KEY],
        ud_store::TRANSPORT_LABEL
    );
}

/// Review P329's ruling (fact 2): a unit action the wrapper refused before
/// submitting anything, its retries spent (`unit_view_stale`, the view
/// moving at each attempt), is a refusal like any other, not a detected
/// outside change: no mismatch, no `host_changed` path. The update run's
/// restart refused so goes on to its restore. The owner's Restore whose
/// start is refused so ends unrestored, and the next Restore is still
/// offered and runs (stop, the locked check, start): it is not Accept
/// only.
#[tokio::test]
async fn an_exhausted_stale_view_refusal_is_not_a_host_change() {
    let stale = || {
        json!({ "verb": "service", "complete": true, "changed": false,
                "retries": [{ "code": "unit_view_stale" }, { "code": "unit_view_stale" },
                            { "code": "unit_view_stale" }, { "code": "unit_view_stale" }],
                "refused": { "code": "unit_view_stale" } })
    };
    {
        let mut fx = fx();
        with_health(&mut fx);
        start_with_origins(&mut fx);
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
            (verb == "service" && args.first().map(String::as_str) == Some("restart")).then(stale)
        }));
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
        assert!(detail.contains("unit_view_stale"), "{detail}");
        assert!(
            !detail.contains("not in the state the desk expects"),
            "{detail}"
        );
        assert!(!r.host_unknown, "{r:?}");
        assert_eq!(package_restores(&fx, RUN), 1);
        assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
    }

    // The owner's Restore, its stop refused so.
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let s = fx.store();
    s.record_health(
        "demo-agent",
        "demo-remote",
        false,
        &json!({}),
        fx.clock.now_utc(),
    )
    .unwrap();
    let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
    s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
        .unwrap();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        (verb == "service" && args.first().map(String::as_str) == Some("start")).then(stale)
    }));
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("unit_view_stale"), "{detail}");
    assert!(
        !detail.contains("not in the state the desk expects"),
        "{detail}"
    );
    assert_eq!(package_restores(&fx, RUN), 1);
    fx.model.lock().unwrap().verb_hook = None;
    // Offered: the quarantined hold's Restore control shows for a run with
    // a covered set (`view_updates`), and the ledger leaves a state the
    // next Restore admits (it is sent below, not refused unsent).
    assert!(
        s.run_covered(RUN)
            .unwrap()
            .is_some_and(|c| c.trim() != "null")
    );
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let checks = fx.model.lock().unwrap().restore_effects.len();
    let before = fx.verbs().len();
    let r = recover_i2(&fx, 2).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(!detail.contains("found the host changed"), "{detail}");
    // Offered and run: its stop, the locked check of the backed-up state,
    // and the start.
    assert_eq!(
        fx.model.lock().unwrap().restore_effects[checks..],
        [Some(0)]
    );
    let sent = fx.verbs()[before..].to_vec();
    for v in ["service stop", "service start"] {
        assert!(sent.iter().any(|s| s.starts_with(v)), "{v}: {sent:?}");
    }
    assert_eq!(package_restores(&fx, RUN), 1);
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.2.0"));
}

/// Drift injected before each step of a Restore after the package restore:
/// before the path restore, and before the unit's start. Each is refused
/// `host_changed`, and nothing more is sent (no start after a refused path
/// restore); the host stays quarantined.
#[tokio::test]
async fn drift_before_the_path_restore_or_the_start_sends_nothing_more() {
    for at in ["path", "start"] {
        let mut fx = fx();
        with_health(&mut fx);
        fx.sections.backup.paths = vec!["/etc/demo-agent".into()];
        start_with_origins(&mut fx);
        fx.model
            .lock()
            .unwrap()
            .files
            .insert("/etc/demo-agent/demo.conf".into(), "port = 8080".into());
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        assert_eq!(ended(&r).0, run::UPDATED, "{at}: {r:?}");
        let s = fx.store();
        s.record_health(
            "demo-agent",
            "demo-remote",
            false,
            &json!({}),
            fx.clock.now_utc(),
        )
        .unwrap();
        let offer = s.row_restore("demo-agent").unwrap().offer.unwrap();
        s.restore_from_row("demo-agent", &offer, fx.clock.now_utc())
            .unwrap();
        let at2 = at.to_owned();
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
            let first = args.first().map(String::as_str);
            let hit = match at2.as_str() {
                "path" => verb == "restore" && first == Some("path"),
                _ => verb == "service" && first == Some("start"),
            };
            if hit {
                m.installed = Some("1.4.0".into());
            }
            None
        }));
        let before = fx.verbs().len();
        let r = recover_i2(&fx, 1).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{at}: {detail}");
        assert!(
            detail.contains("host_changed (demo-agent)"),
            "{at}: {detail}"
        );
        let sent: Vec<String> = fx.verbs()[before..].to_vec();
        let refused = sent
            .iter()
            .position(|v| match at {
                "path" => v.starts_with("restore path"),
                _ => v.starts_with("service start"),
            })
            .unwrap_or_else(|| panic!("{at}: {sent:?}"));
        assert!(
            sent[refused + 1..]
                .iter()
                .all(|v| v.starts_with("deb-installed") || v.starts_with("service status")),
            "{at}: a mutation after the mismatch: {sent:?}"
        );
        if at == "path" {
            assert!(
                !sent.iter().any(|v| v.starts_with("service start")),
                "{sent:?}"
            );
        }
        assert_eq!(
            holds(&fx),
            vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())],
            "{at}"
        );
    }
}

/// Review P329-8: the package restores of run `run` that carried a change
/// (a non-empty expected set); the empty one is the locked check.
fn package_restores(fx: &Fx, run: &str) -> usize {
    fx.store()
        .run_commands(run)
        .unwrap()
        .iter()
        .filter(|c| {
            let r: serde_json::Value = serde_json::from_str(&c.request_json).unwrap();
            r["verb"] == "restore"
                && r["args"][0] == "apt"
                && r["effect_set"].as_array().is_none_or(|e| !e.is_empty())
        })
        .count()
}

/// Review P329-8: every package restore the fake wrapper was sent that
/// carried a change (none, or a non-empty expected set).
fn package_restores_all(fx: &Fx) -> usize {
    fx.model
        .lock()
        .unwrap()
        .restore_effects
        .iter()
        .filter(|n| n.is_none_or(|n| n > 0))
        .count()
}

/// Review P329-2: with the card's stop for the backup, an apt item's
/// package backup comes before the stop, so the stop and the start after a
/// failed path backup both carry the backed-up state.
#[tokio::test]
async fn the_backup_stop_and_its_start_after_a_failed_backup_are_guarded() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.sections.backup.stop_unit = true;
    fx.sections.backup.paths = vec!["/etc/demo-agent".into()];
    fx.start();
    fx.model
        .lock()
        .unwrap()
        .refuse_backup
        .insert("/etc/demo-agent".into(), "path_refused");
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::BACKUP_FAILED, "{r:?}");
    assert_eq!(
        fx.verb_names(),
        vec![
            "service status",
            "backup apt",
            "service stop",
            "backup path",
            "service start"
        ]
    );
    let m = fx.model.lock().unwrap();
    let backup = json!({ "covered": [{ "package": "demo-agent", "version": "1.2.0", "architecture": "amd64" }] });
    for step in ["service stop", "service start"] {
        let (_, v) = m.vectors.iter().find(|(v, _)| v.starts_with(step)).unwrap();
        assert_eq!(serde_json::to_value(v).unwrap(), backup, "{step}");
    }
}

/// Review P330 (the sweep): the backup's stop whose request had to be
/// stopped after it was submitted leaves the unit's job's end unknown. The
/// compensating start is not sent while the manager still has a job on the
/// unit (only the status read is); the run ends with the unit not
/// restarted, quarantined.
#[tokio::test]
async fn no_compensating_start_over_an_unsettled_stop() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.sections.backup.stop_unit = true;
    fx.start();
    {
        let mut m = fx.model.lock().unwrap();
        m.hang_verbs.insert("service stop".into());
        m.unit_job = Some("42".into());
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(
        outcome,
        run::BACKUP_FAILED_SERVICE_NOT_RESTARTED,
        "{detail}"
    );
    assert!(detail.contains("the manager still has job 42"), "{detail}");
    let names = fx.verb_names();
    let at = names.iter().position(|v| v == "service stop").unwrap();
    assert!(
        names[at + 1..].iter().all(|v| v != "service start"),
        "{names:?}"
    );
    assert!(!holds(&fx).is_empty(), "quarantined: {:?}", holds(&fx));
}

/// Review P329-3 and P329-5: the wrapper found the host changed in the
/// package step (`host_changed`, its checkpoint missing, say): only the
/// record's reads follow, no restore, the host quarantined; and the
/// owner's next Restore is refused (the change it detected leaves no
/// admissible state), nothing sent: Accept only.
#[tokio::test]
async fn a_change_detected_in_the_package_step_bars_the_next_restore() {
    let detail = barred_by_the_package_step(json!({ "code": "host_changed" })).await;
    assert!(
        detail.contains("another package manager may have changed it"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_state_not_read_in_the_package_step_bars_the_next_restore_and_blames_no_one() {
    let detail = barred_by_the_package_step(
        json!({ "code": "host_changed", "detail": "/usr/bin/dpkg-query" }),
    )
    .await;
    assert!(
        detail.contains("/usr/bin/dpkg-query could not be read"),
        "{detail}"
    );
    assert!(!detail.contains("package manager"), "{detail}");
}

async fn barred_by_the_package_step(refused: serde_json::Value) -> String {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, _| {
        (verb == "apt-upgrade").then(|| {
            m.installed = Some("1.3.0".into());
            json!({ "verb": verb, "complete": true, "changed": true,
                    "effect_set": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
                    "refused": refused.clone() })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    let detail = detail.to_owned();
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("host_changed"), "{detail}");
    let names = fx.verb_names();
    let at = names.iter().position(|v| v == "apt-upgrade").unwrap();
    for v in &names[at + 1..] {
        assert!(
            [
                "deb-installed",
                "journal-read",
                "host-facts",
                "service status",
                "proc-read"
            ]
            .contains(&v.as_str()),
            "a mutation after the detected change: {v} in {names:?}"
        );
    }
    fx.model.lock().unwrap().verb_hook = None;
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    // Review P330-1: the terminal evidence bars Restore at admission, and
    // the hold offers no Restore control: Accept only.
    let before = fx.verbs().len();
    let refused = s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    );
    assert!(
        matches!(&refused, Err(ud_store::LiftError::NotRecoverable(w)) if w.contains("host_changed")),
        "{refused:?}"
    );
    assert!(s.run_terminal_evidence(RUN).unwrap().is_some());
    assert!(fx.verbs()[before..].is_empty());
    assert_eq!(fx.model.lock().unwrap().installed.as_deref(), Some("1.3.0"));
    detail
}

fn tracked_agent(owns: &[&str]) -> ud_core::system::Tracked {
    ud_core::system::Tracked {
        record_id: "demo-agent".into(),
        packages: owns.iter().map(|p| (*p).to_owned()).collect(),
        unit: Some("demo-agent.service".into()),
        process: None,
        http: None,
        compose: None,
        account: None,
    }
}

fn system_item(
    fx: &mut Fx,
    excluded: &[&str],
    tracked: Vec<ud_core::system::Tracked>,
) -> ud_core::system::Selection {
    use ud_core::system::{Pending, Selection, Vector};
    let pending = |p: &str| Pending {
        package: p.into(),
        installed: "1.2.0".into(),
        candidate: "1.3.0".into(),
        origin: store_common::fake_origin(p, "1.3.0"),
    };
    let vector = Vector {
        pending: vec![pending("sys-app"), pending("sys-base"), pending("sys-lib")],
    };
    let (host, rev) = (fx.items[1].host_id.clone(), fx.items[1].enrolment_rev);
    let seq = fx
        .store()
        .record_system_vector(&host, rev, &vector, t(5))
        .unwrap();
    let excluded: Vec<String> = excluded.iter().map(|x| (*x).to_owned()).collect();
    let sel = Selection::of(seq, &vector, &excluded).unwrap();
    let restart = ud_core::system::restartable_of(&sel, &tracked);
    let i = &mut fx.items[1];
    i.record_id = ud_core::system::SYSTEM_RECORD.into();
    i.item_key = ud_core::system::item_key(&host);
    i.installed.observation = 0;
    i.installed.version = "3-pending".into();
    i.upstream.observation = 0;
    i.upstream.version = format!("vector-{seq}");
    i.target_version = format!("{}-selected", sel.selected.len());
    i.apt_origins = sel
        .selected
        .iter()
        .map(|(p, c)| store_common::fake_origin(p, c))
        .collect();
    i.system = Some(ud_core::click::SystemClick {
        selection: sel.clone(),
        restart,
        tracked,
    });
    fx.sections = ud_core::system::sections(&sel).unwrap();
    let mut m = fx.model.lock().unwrap();
    for p in ["sys-app", "sys-base", "sys-lib"] {
        m.debs.insert(p.into(), "1.2.0".into());
    }
    m.unit = ("active".into(), "running".into());
    sel
}

fn start_system(fx: &mut Fx, excluded: &[&str]) -> ud_core::system::Selection {
    start_system_owning(fx, excluded, &["demo-agent"])
}

fn start_system_owning(
    fx: &mut Fx,
    excluded: &[&str],
    owns: &[&str],
) -> ud_core::system::Selection {
    start_system_tracking(fx, excluded, vec![tracked_agent(owns)])
}

fn start_system_tracking(
    fx: &mut Fx,
    excluded: &[&str],
    tracked: Vec<ud_core::system::Tracked>,
) -> ud_core::system::Selection {
    let sel = system_item(fx, excluded, tracked);
    let s = ud_core::click::ClickSnapshot {
        batch_id: "pb-1".into(),
        click_id: "click-pb-1".into(),
        created_at: t(10),
        items: fx.items.clone(),
    };
    fx.store().insert_click_snapshot(&s).unwrap();
    assert_eq!(
        fx.store()
            .claim_run("pb-1", "i2", RUN, &[], &*fx.clock)
            .unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        fx.store()
            .start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    sel
}

#[tokio::test]
async fn a_system_row_upgrades_its_selection_and_post_checks() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let verbs = fx.verb_names();
    let at = |v: &str| {
        verbs
            .iter()
            .position(|x| x == v)
            .unwrap_or_else(|| panic!("{v} in {verbs:?}"))
    };
    assert!(at("backup apt") < at("apt-refresh"), "{verbs:?}");
    assert!(at("apt-refresh") < at("apt-plan-system"), "{verbs:?}");
    assert!(
        at("apt-plan-system") < at("apt-upgrade-system"),
        "{verbs:?}"
    );
    assert!(at("apt-upgrade-system") < at("host-facts"), "{verbs:?}");
    let m = fx.model.lock().unwrap();
    for p in ["sys-app", "sys-base", "sys-lib"] {
        assert_eq!(m.debs.get(p).map(String::as_str), Some("1.3.0"), "{p}");
    }
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn a_system_holdback_needs_decision_and_changes_nothing() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, _| {
        (verb == "apt-plan-system").then(|| {
            json!({
                "verb": "apt-plan-system",
                "complete": true,
                "refused": { "code": "system_needs_decision" },
                "blocked": { "remove": [], "held_back": ["sys-lib"] },
            })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::NEEDS_DECISION, "{detail}");
    assert!(detail.contains("it holds back sys-lib"), "{detail}");
    let verbs = fx.verb_names();
    assert!(
        !verbs
            .iter()
            .any(|v| v == "apt-upgrade-system" || v == "restore apt"),
        "{verbs:?}"
    );
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
    let last = fx
        .store()
        .latest_system_run(&fx.items[1].host_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        last.blocked.map(|b| b.held_back),
        Some(vec!["sys-lib".to_owned()])
    );
}

#[tokio::test]
async fn a_system_selection_needing_an_excluded_package_changes_nothing() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base", "sys-lib"]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, args| {
        (verb == "apt-plan-system").then(|| {
            let e: Vec<serde_json::Value> = ["sys-app", "sys-lib"]
                .iter()
                .filter(|p| args.len() == 1 || args.iter().any(|a| a == *p) || **p == "sys-lib")
                .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
                .collect();
            json!({
                "verb": "apt-plan-system",
                "complete": true,
                "effect_set": e,
                "origins": [store_common::fake_origin("sys-app", "1.3.0")],
            })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::EXCLUDED_NEEDED, "{detail}");
    assert!(
        detail.contains("sys-app requires a change to sys-lib"),
        "{detail}"
    );
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-upgrade-system"),
        "{:?}",
        fx.verb_names()
    );
    assert_eq!(
        fx.model
            .lock()
            .unwrap()
            .debs
            .get("sys-lib")
            .map(String::as_str),
        Some("1.2.0")
    );
}

#[tokio::test]
async fn a_system_upgrade_carries_the_excluded_set_in_its_vector() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let m = fx.model.lock().unwrap();
    let (_, v) = m
        .vectors
        .iter()
        .find(|(v, _)| v.starts_with("apt-upgrade-system"))
        .expect("the upgrade carried a vector");
    assert_eq!(
        v.excluded,
        vec![ud_root_proto::message::Expected {
            package: "sys-base".into(),
            version: Some("1.2.0".into()),
            architecture: None,
        }]
    );
    assert!(!v.covered.iter().any(|e| e.package == "sys-base"), "{v:?}");
    assert_eq!(m.debs.get("sys-base").map(String::as_str), Some("1.2.0"));
}

#[tokio::test]
async fn a_system_post_check_failure_captures_and_quarantines() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        if verb == "apt-upgrade-system" {
            m.unit = ("failed".into(), "failed".into());
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("tracked item demo-agent (service)"),
        "{detail}"
    );
    assert!(detail.contains("no automatic restore"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "restore apt"),
        "{:?}",
        fx.verb_names()
    );
    assert!(fx.store().incident_of_run(RUN).unwrap().is_some());
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_system_run_restarts_the_tracked_units_its_click_listed() {
    let mut fx = fx();
    let sel = start_system_owning(&mut fx, &[], &["sys-app"]);
    assert_eq!(
        fx.items[1].system.as_ref().map(|s| s.restart.clone()),
        Some(vec!["demo-agent.service".to_owned()])
    );
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let verbs = fx.verb_names();
    let at = |v: &str| verbs.iter().position(|x| x == v);
    let restart = at("service restart").expect("the unit restarted");
    assert!(
        at("apt-upgrade-system").is_some_and(|u| u < restart),
        "{verbs:?}"
    );
    assert!(at("host-facts").is_some_and(|h| restart < h), "{verbs:?}");
    assert_eq!(sel.selected.len(), 3);
}

#[tokio::test]
async fn a_failed_system_plan_ends_not_started() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, _| {
        (verb == "apt-plan-system").then(|| {
            json!({
                "verb": "apt-plan-system",
                "complete": true,
                "refused": { "code": "apt_failed" },
            })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-upgrade-system"),
        "{:?}",
        fx.verb_names()
    );
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn a_system_dependency_outside_the_selection_is_backed_up_first() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, args| {
        (verb == "apt-plan-system").then(|| {
            let mut e: Vec<serde_json::Value> = args
                .iter()
                .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
                .collect();
            e.push(json!({ "package": "sys-dep", "candidate": "1.0" }));
            e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
            let o: Vec<serde_json::Value> = args
                .iter()
                .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
                .collect();
            json!({ "verb": "apt-plan-system", "complete": true, "effect_set": e, "origins": o })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let verbs = fx.verbs();
    let coverage = verbs
        .iter()
        .position(|v| v.starts_with("backup apt") && v.ends_with(" sys-dep"))
        .unwrap_or_else(|| panic!("sys-dep backed up: {verbs:?}"));
    let upgrade = verbs
        .iter()
        .position(|v| v.starts_with("apt-upgrade-system"))
        .unwrap();
    assert!(coverage < upgrade, "{verbs:?}");
    let m = fx.model.lock().unwrap();
    assert!(m.covered.contains_key("sys-dep"), "{:?}", m.covered.keys());
    assert_eq!(m.debs.get("sys-dep").map(String::as_str), Some("1.0"));
}

#[tokio::test]
async fn a_needs_decision_run_leaves_the_earlier_kept_backup_in_place() {
    const EARLIER: &str = "00112233445566778899aabbccddeeff";
    let mut fx = fx();
    system_item(&mut fx, &[], vec![tracked_agent(&["demo-agent"])]);
    let snapshot = |batch: &str| ud_core::click::ClickSnapshot {
        batch_id: batch.into(),
        click_id: format!("click-{batch}"),
        created_at: t(5),
        items: fx.items.clone(),
    };
    let s = fx.store();
    s.insert_click_snapshot(&snapshot("pb-0")).unwrap();
    s.claim_run("pb-0", "i2", EARLIER, &[], &*fx.clock).unwrap();
    s.start_run(EARLIER, chrono::Duration::hours(1), &*fx.clock)
        .unwrap();
    s.record_run_step(
        EARLIER,
        ud_store::STEP_BACKUP,
        r#"{"phase":"kept","ok":true}"#,
        fx.clock.now_utc(),
    )
    .unwrap();
    s.conclude_run(
        EARLIER,
        run::UPDATED,
        "verified",
        "{}",
        false,
        true,
        fx.clock.now_utc(),
    )
    .unwrap();
    s.insert_click_snapshot(&snapshot("pb-1")).unwrap();
    assert_eq!(
        s.claim_run("pb-1", "i2", RUN, &[], &*fx.clock).unwrap(),
        RunClaim::Claimed
    );
    assert!(matches!(
        s.start_run(RUN, chrono::Duration::hours(1), &*fx.clock)
            .unwrap(),
        RunStart::Started { .. }
    ));
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|_, verb, _| {
        (verb == "apt-plan-system").then(|| {
            json!({
                "verb": "apt-plan-system",
                "complete": true,
                "refused": { "code": "system_needs_decision" },
                "blocked": { "remove": ["sys-old"], "held_back": [] },
            })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::NEEDS_DECISION, "{detail}");
    assert!(
        !fx.verbs().iter().any(|v| v.starts_with("backup-keep")),
        "{:?}",
        fx.verbs()
    );
    assert!(
        !fx.steps()
            .iter()
            .any(|(k, v)| k == ud_store::STEP_BACKUP && v["phase"] == "kept"),
        "{:?}",
        fx.steps()
    );
    let key = fx.items[1].item_key.clone();
    assert_eq!(fx.store().unkept_update(&key).unwrap(), None);
    let earlier = fx.store().run_steps(EARLIER).unwrap();
    assert!(
        earlier
            .iter()
            .any(|x| x.kind == ud_store::STEP_BACKUP && x.detail_json.contains("\"ok\":true"))
    );
}

#[tokio::test]
async fn a_selected_package_moved_since_the_click_changes_nothing() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model
        .lock()
        .unwrap()
        .debs
        .insert("sys-app".into(), "1.2.5".into());
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(detail.contains("sys-app is 1.2.5"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-refresh"),
        "{:?}",
        fx.verb_names()
    );
}

#[tokio::test]
async fn an_excluded_package_moved_since_the_click_changes_nothing() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    fx.model
        .lock()
        .unwrap()
        .debs
        .insert("sys-base".into(), "1.2.5".into());
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(
        detail.contains("the excluded sys-base is 1.2.5"),
        "{detail}"
    );
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-upgrade-system"),
        "{:?}",
        fx.verb_names()
    );
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn a_system_restore_is_confirmed_by_the_kept_packages_and_tracked_units() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        if verb == "apt-upgrade-system" {
            m.unit = ("failed".into(), "failed".into());
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
            m.unit = ("active".into(), "running".into());
        }
        None
    }));
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    let restored = fx
        .steps()
        .into_iter()
        .rfind(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get("system_restored").is_some())
        .expect("the restore was confirmed by the system row's check");
    assert_eq!(restored.1["passed"], true, "{:?}", restored.1);
}

#[tokio::test]
async fn a_system_sample_too_near_the_windows_end_keeps_the_previous_findings() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        if verb == "apt-upgrade-system" {
            m.unit = ("failed".into(), "failed".into());
            m.status_delay = Some(Duration::from_secs(100));
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    let verify = fx
        .steps()
        .into_iter()
        .find(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get("system_vector").is_some())
        .unwrap()
        .1;
    assert_eq!(verify["samples"], json!(1), "{verify}");
    let failures = verify["failures"].to_string();
    assert!(
        failures.contains("tracked item demo-agent (service)"),
        "{failures}"
    );
    assert!(!failures.contains("could not be read"), "{failures}");
}

#[tokio::test]
async fn a_restarted_units_other_packages_are_held_to_their_state() {
    for moved in [false, true] {
        let mut fx = fx();
        start_system_owning(&mut fx, &[], &["sys-app", "sys-helper"]);
        fx.model
            .lock()
            .unwrap()
            .debs
            .insert("sys-helper".into(), "2.0".into());
        if moved {
            fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
                if verb == "apt-upgrade-system" {
                    m.debs.insert("sys-helper".into(), "2.1".into());
                }
                None
            }));
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let m = fx.model.lock().unwrap();
        if moved {
            assert!(
                detail.contains("not in the state the desk expects"),
                "{outcome}: {detail}"
            );
            drop(m);
            assert_eq!(
                holds(&fx),
                vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
            );
        } else {
            assert_eq!(outcome, run::UPDATED, "{detail}");
            let (_, v) = m
                .vectors
                .iter()
                .find(|(v, _)| v.starts_with("service restart"))
                .expect("the restart carried a vector");
            assert_eq!(
                v.tracked,
                vec![ud_root_proto::message::Expected {
                    package: "sys-helper".into(),
                    version: Some("2.0".into()),
                    architecture: None,
                }]
            );
        }
    }
}

#[tokio::test]
async fn a_tracked_items_http_check_fails_a_system_run() {
    let mut fx = fx();
    let mut web = tracked_agent(&["demo-web"]);
    web.record_id = "demo-web".into();
    web.http = Some(ud_core::system::TrackedHttp {
        port: 8080,
        path: "/health".into(),
        statuses: vec![200],
        body_contains: None,
    });
    start_system_tracking(&mut fx, &[], vec![web]);
    {
        let mut m = fx.model.lock().unwrap();
        m.listen = vec![8080];
        m.http = Some((503, "down".into()));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("tracked item demo-web (http)"), "{detail}");
}

#[tokio::test]
async fn a_process_only_tracked_item_is_checked_before_backup_and_after_the_upgrade() {
    let mut fx = fx();
    let proc = ud_core::system::Tracked {
        record_id: "demo-proc".into(),
        packages: vec!["demo-proc".into()],
        unit: None,
        process: Some("/usr/bin/demo-proc".into()),
        http: None,
        compose: None,
        account: None,
    };
    start_system_tracking(&mut fx, &[], vec![proc]);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let verbs = fx.verb_names();
    let at = |v: &str| verbs.iter().position(|x| x == v).unwrap();
    let procs: Vec<usize> = verbs
        .iter()
        .enumerate()
        .filter(|(_, v)| *v == "proc-read")
        .map(|(i, _)| i)
        .collect();
    assert!(
        procs.first().is_some_and(|p| *p < at("backup apt")),
        "{verbs:?}"
    );
    assert!(
        procs.last().is_some_and(|p| *p > at("apt-upgrade-system")),
        "{verbs:?}"
    );
    let steps = fx.steps();
    let checked = |kind: &str, phase: Option<&str>| {
        steps.iter().any(|(k, v)| {
            k == kind
                && phase.is_none_or(|p| v["phase"] == p)
                && v["tracked"].as_array().is_some_and(|t| {
                    t.iter()
                        .any(|x| x["record"] == "demo-proc" && x["ok"] == true)
                })
        })
    };
    assert!(checked(ud_store::STEP_BACKUP, Some("checks")), "{steps:?}");
    assert!(checked(ud_store::STEP_VERIFY, None), "{steps:?}");
}

#[tokio::test]
async fn a_held_selected_package_needs_a_decision_before_the_backup() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        (verb == "deb-installed").then(|| {
            let installed: Vec<serde_json::Value> = args
                .iter()
                .map(|p| {
                    let st = if p == "sys-base" { "hi " } else { "ii " };
                    json!({ "package": p, "status": st, "version": m.debs.get(p) })
                })
                .collect();
            json!({ "verb": "deb-installed", "complete": true, "installed": installed })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::driver::NEEDS_DECISION, "{detail}");
    assert!(detail.contains("dpkg holds sys-base"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "backup apt"),
        "{:?}",
        fx.verb_names()
    );
    let last = fx
        .store()
        .latest_system_run(&fx.items[1].host_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        last.blocked.map(|b| b.held_back),
        Some(vec!["sys-base".to_owned()])
    );
}

#[tokio::test]
async fn a_moved_excluded_package_wins_over_a_blocked_plan() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    {
        let mut m = fx.model.lock().unwrap();
        m.debs.insert("sys-base".into(), "1.2.5".into());
        m.verb_hook = Some(Box::new(|_, verb, _| {
            (verb == "apt-plan-system").then(|| {
                json!({
                    "verb": "apt-plan-system",
                    "complete": true,
                    "refused": { "code": "system_needs_decision" },
                    "blocked": { "remove": [], "held_back": ["sys-lib"] },
                })
            })
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(
        detail.contains("the excluded sys-base is 1.2.5"),
        "{detail}"
    );
}

#[tokio::test]
async fn an_upgrade_never_sent_for_want_of_coverage_changes_nothing() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    {
        let mut m = fx.model.lock().unwrap();
        m.refuse_backup
            .insert("sys-dep".into(), "no_restore_material");
        m.verb_hook = Some(Box::new(|_, verb, args| {
            (verb == "apt-plan-system").then(|| {
                let mut e: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
                    .collect();
                e.push(json!({ "package": "sys-dep", "candidate": "1.0" }));
                e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
                let o: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
                    .collect();
                json!({ "verb": "apt-plan-system", "complete": true, "effect_set": e, "origins": o })
            })
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
    assert!(detail.contains("was not sent"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-upgrade-system"),
        "{:?}",
        fx.verb_names()
    );
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
    assert!(fx.store().incident_of_run(RUN).unwrap().is_none());
}

#[tokio::test]
async fn a_post_check_chunk_is_not_admitted_once_the_window_ended() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    let advanced = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = advanced.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "apt-plan-system" {
            let mut e: Vec<serde_json::Value> = args
                .iter()
                .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
                .collect();
            for n in 0..62 {
                e.push(json!({ "package": format!("sys-dep-{n:02}"), "candidate": "1.0" }));
            }
            e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
            let o: Vec<serde_json::Value> = args
                .iter()
                .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
                .collect();
            return Some(
                json!({ "verb": "apt-plan-system", "complete": true, "effect_set": e, "origins": o }),
            );
        }
        if verb == "deb-installed"
            && args.len() == 64
            && m.debs.get("sys-app").map(String::as_str) == Some("1.3.0")
            && !flag.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            m.clock.advance(Duration::from_secs(200));
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    assert!(advanced.load(std::sync::atomic::Ordering::SeqCst));
    let verbs = fx.verbs();
    let upgrade = verbs
        .iter()
        .position(|v| v.starts_with("apt-upgrade-system"))
        .unwrap();
    let first = (upgrade..verbs.len())
        .find(|i| verbs[*i].starts_with("deb-installed ") && verbs[*i].split(' ').count() == 65)
        .expect("the post-check's first chunk");
    assert!(
        !verbs
            .get(first + 1)
            .is_some_and(|v| v.starts_with("deb-installed ") && v.split(' ').count() < 65),
        "{:?}",
        &verbs[first..]
    );
}

#[tokio::test]
async fn a_system_incident_names_its_selection_versions_and_tracked_journals() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
        if verb == "apt-upgrade-system" {
            m.unit = ("failed".into(), "failed".into());
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let inc = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: serde_json::Value = serde_json::from_str(&inc.record_json).unwrap();
    let part = |name: &str| {
        rec["parts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(part("card")["data"]["automatic_restore"], json!(false));
    assert_eq!(part("card")["data"]["kind"], json!("system"));
    let versions = part("versions")["data"].clone();
    assert_eq!(versions["before"]["sys-app"], json!("1.2.0"));
    assert_eq!(
        versions["after_update"]["sys-app"]["version"],
        json!("1.3.0")
    );
    let journal = part("journal");
    assert_eq!(journal["state"], json!("collected"), "{journal}");
    assert_eq!(
        journal["data"]["units"][0]["unit"],
        json!("demo-agent.service")
    );
}

#[tokio::test]
async fn a_system_restore_is_not_confirmed_while_a_tracked_check_fails() {
    let mut fx = fx();
    let mut web = tracked_agent(&["demo-web"]);
    web.record_id = "demo-web".into();
    web.http = Some(ud_core::system::TrackedHttp {
        port: 8080,
        path: "/health".into(),
        statuses: vec![200],
        body_contains: None,
    });
    start_system_tracking(&mut fx, &[], vec![web]);
    {
        let mut m = fx.model.lock().unwrap();
        m.listen = vec![8080];
        m.http = Some((503, "down".into()));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("tracked item demo-web (http)"), "{detail}");
    assert_eq!(
        fx.model
            .lock()
            .unwrap()
            .debs
            .get("sys-app")
            .map(String::as_str),
        Some("1.2.0")
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_held_excluded_package_at_its_frozen_version_passes_the_post_checks() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        (verb == "deb-installed" && !args.is_empty()).then(|| {
            let installed: Vec<serde_json::Value> = args
                .iter()
                .map(|p| match m.debs.get(p) {
                    Some(v) => {
                        let st = if p == "sys-base" { "hi " } else { "ii " };
                        json!({ "package": p, "status": st, "version": v })
                    }
                    None => json!({ "package": p }),
                })
                .collect();
            json!({ "verb": "deb-installed", "complete": true, "installed": installed })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(
        fx.model
            .lock()
            .unwrap()
            .debs
            .get("sys-base")
            .map(String::as_str),
        Some("1.2.0")
    );
}

#[tokio::test]
async fn a_tracked_upgrade_never_sent_for_want_of_coverage_changes_nothing() {
    let mut fx = fx();
    with_health(&mut fx);
    start_with_origins(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.refuse_backup
            .insert("libdemo-dep".into(), "no_restore_material");
        m.verb_hook = Some(Box::new(|m, verb, _| {
            (verb == "apt-plan").then(|| {
                json!({
                    "verb": "apt-plan",
                    "complete": true,
                    "effect_set": [
                        { "package": "demo-agent", "installed": m.installed, "candidate": "1.3.0" },
                        { "package": "libdemo-dep", "candidate": "1.0" },
                    ],
                    "origins": [store_common::fake_origin("demo-agent", "1.3.0")],
                })
            })
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
    assert!(detail.contains("apt-upgrade was not sent"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "apt-upgrade"),
        "{:?}",
        fx.verb_names()
    );
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn a_package_removed_during_a_system_run_fails_it_and_restore_says_it_cannot_return() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    {
        let mut m = fx.model.lock().unwrap();
        m.debs.insert("demo-extra".into(), "4.0".into());
        m.verb_hook = Some(Box::new(|m, verb, _| {
            if verb == "apt-upgrade-system" {
                m.debs.remove("demo-extra");
            }
            None
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("demo-extra is no longer installed: it was when the run began"),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back demo-extra"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "backup-keep"),
        "{:?}",
        fx.verb_names()
    );
    let inc = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: serde_json::Value = serde_json::from_str(&inc.record_json).unwrap();
    let card = rec["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "card")
        .cloned()
        .unwrap();
    assert_eq!(card["data"]["removed"], json!(["demo-extra"]));
    assert_eq!(card["data"]["not_restorable"], json!(["demo-extra"]));
    assert!(
        card["data"]["restore"]
            .as_str()
            .unwrap()
            .contains("cannot bring back demo-extra"),
        "{card}"
    );
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    fx.model.lock().unwrap().verb_hook = None;
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(
        detail.contains("Restore could not bring back demo-extra"),
        "{detail}"
    );
    assert!(!fx.model.lock().unwrap().debs.contains_key("demo-extra"));
}

#[tokio::test]
async fn an_installed_set_not_read_whole_is_never_taken_for_nothing_removed() {
    for whole in [0usize, 1] {
        let mut fx = fx();
        start_system(&mut fx, &[]);
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = reads.clone();
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
            (verb == "deb-installed"
                && args.is_empty()
                && n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= whole)
                .then(|| {
                    json!({ "verb": verb, "complete": true,
                            "refused": { "code": "installed_set_too_large" } })
                })
        }));
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let names = fx.verb_names();
        if whole == 0 {
            assert_eq!(outcome, ud_exec::prestart::NOT_STARTED, "{detail}");
            assert!(detail.contains("could not be read whole"), "{detail}");
            assert!(
                !names
                    .iter()
                    .any(|v| v.starts_with("backup") || v == "apt-upgrade-system"),
                "{names:?}"
            );
        } else {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
            assert!(
                detail.contains("nothing removed is not verified"),
                "{detail}"
            );
            assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
        }
        assert!(reads.load(std::sync::atomic::Ordering::SeqCst) > whole);
    }
}

async fn an_excluded_package_seen_gone_case(status: Option<&'static str>, read: usize) {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    let phase = Arc::new(AtomicUsize::new(0));
    let named = Arc::new(AtomicUsize::new(0));
    let (ph, n) = (phase.clone(), named.clone());
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "apt-upgrade-system" {
            ph.store(1, SeqCst);
        }
        if verb != "deb-installed" {
            return None;
        }
        if args.is_empty() {
            let _ = ph.compare_exchange(1, 2, SeqCst, SeqCst);
            return None;
        }
        if ph.load(SeqCst) < 2 || n.fetch_add(1, SeqCst) + 1 != read {
            return None;
        }
        let installed: Vec<serde_json::Value> = args
            .iter()
            .map(|p| match (p == "sys-base", status, m.debs.get(p)) {
                (true, None, _) | (_, _, None) => json!({ "package": p }),
                (true, Some(st), Some(v)) => json!({ "package": p, "status": st, "version": v }),
                (false, _, Some(v)) => json!({ "package": p, "status": "ii ", "version": v }),
            })
            .collect();
        Some(json!({ "verb": verb, "complete": true, "installed": installed }))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert!(named.load(SeqCst) >= read, "the named read was reached");
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("sys-base is no longer installed: it was when the run began"),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back sys-base"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "backup-keep"),
        "{:?}",
        fx.verb_names()
    );
    assert_eq!(
        fx.model
            .lock()
            .unwrap()
            .debs
            .get("sys-base")
            .map(String::as_str),
        Some("1.2.0")
    );
    let inc = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: serde_json::Value = serde_json::from_str(&inc.record_json).unwrap();
    let card = rec["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "card")
        .cloned()
        .unwrap();
    assert_eq!(card["data"]["removed"], json!(["sys-base"]), "{card}");
    assert_eq!(
        card["data"]["not_restorable"],
        json!(["sys-base"]),
        "{card}"
    );
    let verify = fx
        .steps()
        .into_iter()
        .rev()
        .find(|s| s.0 == "verify")
        .map(|s| s.1)
        .unwrap();
    assert_eq!(verify["removed"], card["data"]["removed"], "{verify}");
}

#[tokio::test]
async fn an_excluded_package_a_named_read_finds_absent_stays_a_loss_when_it_returns() {
    an_excluded_package_seen_gone_case(None, 1).await;
}

#[tokio::test]
async fn an_excluded_package_a_named_read_finds_configuration_only_stays_a_loss() {
    an_excluded_package_seen_gone_case(Some("rc "), 1).await;
}

#[tokio::test]
async fn an_excluded_package_the_last_package_look_finds_absent_is_named_in_the_record() {
    an_excluded_package_seen_gone_case(None, 2).await;
}

fn system_card(fx: &Fx) -> serde_json::Value {
    let inc = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: serde_json::Value = serde_json::from_str(&inc.record_json).unwrap();
    rec["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "card")
        .map(|p| p["data"].clone())
        .unwrap()
}

fn recorded_removed(fx: &Fx) -> BTreeSet<String> {
    fx.steps()
        .into_iter()
        .filter(|s| s.0 == "inventory" && s.1["when"] == "after")
        .filter_map(|s| serde_json::from_value::<Vec<String>>(s.1["removed"].clone()).ok())
        .flatten()
        .collect()
}

fn plan_with_62_dependencies(args: &[String]) -> serde_json::Value {
    let mut e: Vec<serde_json::Value> = args
        .iter()
        .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
        .collect();
    for n in 0..62 {
        e.push(json!({ "package": format!("sys-dep-{n:02}"), "candidate": "1.0" }));
    }
    e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
    let o: Vec<serde_json::Value> = args
        .iter()
        .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
        .collect();
    json!({ "verb": "apt-plan-system", "complete": true, "effect_set": e, "origins": o })
}

async fn a_first_chunk_removal_case(window_ends: bool) {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    let phase = Arc::new(AtomicUsize::new(0));
    let ph = phase.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "apt-plan-system" {
            return Some(plan_with_62_dependencies(args));
        }
        if verb == "apt-upgrade-system" {
            ph.store(1, SeqCst);
        }
        if verb != "deb-installed" {
            return None;
        }
        if args.is_empty() {
            let _ = ph.compare_exchange(1, 2, SeqCst, SeqCst);
            return None;
        }
        if args.len() == 64 && ph.compare_exchange(2, 3, SeqCst, SeqCst).is_ok() {
            assert!(args.iter().any(|p| p == "sys-base"), "{args:?}");
            if window_ends {
                m.clock.advance(Duration::from_secs(200));
            }
            let installed: Vec<serde_json::Value> = args
                .iter()
                .map(|p| match m.debs.get(p) {
                    Some(v) if p != "sys-base" => {
                        json!({ "package": p, "status": "ii ", "version": v })
                    }
                    _ => json!({ "package": p }),
                })
                .collect();
            return Some(json!({ "verb": verb, "complete": true, "installed": installed }));
        }
        if !window_ends && args.len() == 1 && ph.compare_exchange(3, 4, SeqCst, SeqCst).is_ok() {
            return Some(json!({ "verb": verb, "complete": true,
                                "refused": { "code": "package_query_failed" } }));
        }
        None
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(phase.load(SeqCst) >= 3, "the first chunk was read");
    let verbs = fx.verbs();
    let upgrade = verbs
        .iter()
        .position(|v| v.starts_with("apt-upgrade-system"))
        .unwrap();
    let first = (upgrade..verbs.len())
        .find(|i| verbs[*i].starts_with("deb-installed ") && verbs[*i].split(' ').count() == 65)
        .expect("the post-check's first chunk");
    assert_eq!(
        verbs.get(first + 1).map(String::as_str) == Some("deb-installed sys-lib"),
        !window_ends,
        "{verbs:?}"
    );
    assert!(
        detail.contains("sys-base is no longer installed: it was when the run began"),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back sys-base"), "{detail}");
    assert!(
        !fx.verb_names().iter().any(|v| v == "backup-keep"),
        "{:?}",
        fx.verb_names()
    );
    assert_eq!(
        fx.model
            .lock()
            .unwrap()
            .debs
            .get("sys-base")
            .map(String::as_str),
        Some("1.2.0")
    );
    let card = system_card(&fx);
    assert_eq!(card["removed"], json!(["sys-base"]), "{card}");
    assert_eq!(card["not_restorable"], json!(["sys-base"]), "{card}");
}

#[tokio::test]
async fn a_removal_the_first_chunk_sees_is_kept_when_the_second_is_refused() {
    a_first_chunk_removal_case(false).await;
}

#[tokio::test]
async fn a_removal_the_first_chunk_sees_is_kept_when_the_window_ends_before_the_second() {
    a_first_chunk_removal_case(true).await;
}

async fn a_whole_set_removal_before_a_halt_case(uncertain: bool) {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    let store_path = fx.f.dir.path().join("desk.db");
    let phase = Arc::new(AtomicUsize::new(0));
    let ph = phase.clone();
    {
        let mut m = fx.model.lock().unwrap();
        m.store_path = Some(store_path);
        m.verb_hook = Some(Box::new(move |m, verb, args| {
            if verb == "apt-upgrade-system" {
                ph.store(1, SeqCst);
            }
            if verb != "deb-installed" {
                return None;
            }
            if args.is_empty() {
                if ph.compare_exchange(1, 2, SeqCst, SeqCst).is_ok() {
                    m.debs.remove("sys-base");
                    if !uncertain {
                        store_stop(m.store_path.as_ref().unwrap());
                    }
                }
                return None;
            }
            if uncertain && ph.compare_exchange(2, 3, SeqCst, SeqCst).is_ok() {
                m.interrupted_verb = Some("deb-installed".into());
            }
            None
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert!(phase.load(SeqCst) >= 2, "the whole set was read: {r:?}");
    if uncertain {
        assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    } else {
        assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    }
    assert!(r.host_unknown);
    assert_eq!(
        recorded_removed(&fx),
        BTreeSet::from(["sys-base".to_owned()]),
        "{:?}",
        fx.steps()
    );
    if uncertain {
        return;
    }
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    {
        let mut m = fx.model.lock().unwrap();
        m.verb_hook = None;
        m.debs.insert("sys-base".into(), "1.2.0".into());
    }
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    assert!(
        detail.contains("Restore could not bring back sys-base"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_whole_set_removal_is_kept_when_the_named_read_after_it_is_stopped() {
    a_whole_set_removal_before_a_halt_case(false).await;
}

#[tokio::test]
async fn a_whole_set_removal_is_kept_when_the_named_read_after_it_ends_uncertain() {
    a_whole_set_removal_before_a_halt_case(true).await;
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum RestoreEnd {
    Refused,
    Unconfirmed,
    Uncertain,
    StoppedFirst,
    HostNotReached,
    NotRun,
    Restarted,
}

struct UnreachedHosts;

impl ud_exec::dispatch::RunHosts for UnreachedHosts {
    fn pinned(
        &self,
        _: &HostSpec,
        _: &ClickItem,
    ) -> Result<Arc<dyn ud_adapters::transport::Transport>, String> {
        Err("no host".into())
    }

    fn reads(
        &self,
        _: Arc<dyn ud_adapters::transport::Transport>,
        _: &HostSpec,
        _: &ClickItem,
        _: &ud_core::machine::MachineSections,
    ) -> Arc<dyn ItemReads> {
        panic!("nothing is read of a host that was not reached")
    }
}

async fn recover_unreached(fx: &Fx, recovery: i64) -> run::ItemRun {
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let d = ud_exec::dispatch::DispatchDeps {
        store: fx.store(),
        hosts: &UnreachedHosts,
        env: &fx.env,
        clock: &*fx.clock,
        redactor: fx.redactor.clone(),
        signer: &signer,
        probe: &ProbeKey,
        timing: ud_exec::dispatch::Timing {
            poll: Duration::from_millis(1),
            call_timeout: Duration::from_secs(5),
            settle_polls: 3,
            unreachable_grace: Duration::from_secs(300),
            verify_poll: Duration::from_millis(1),
            verify_rounds: 2,
        },
    };
    ud_exec::dispatch::run_recovery(&d, "pb-1", "i2", RUN, recovery)
        .await
        .unwrap()
}

async fn a_restore_not_restored_after_a_removal_case(end: RestoreEnd) {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    let store_path = fx.f.dir.path().join("desk.db");
    {
        let mut m = fx.model.lock().unwrap();
        m.debs.insert("demo-extra".into(), "4.0".into());
        m.verb_hook = Some(Box::new(|m, verb, _| {
            if verb == "apt-upgrade-system" {
                m.debs.remove("demo-extra");
            }
            None
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = Box::pin(run_i2(&fx, &mut driver)).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("cannot bring back demo-extra"), "{detail}");
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    {
        let mut m = fx.model.lock().unwrap();
        m.verb_hook = None;
        match end {
            RestoreEnd::Refused => m.restore_apt_refusal = Some("restore_unverified"),
            RestoreEnd::Unconfirmed => m.unit = ("failed".into(), "failed".into()),
            RestoreEnd::Uncertain => m.interrupted_verb = Some("restore".into()),
            RestoreEnd::StoppedFirst => store_stop(&store_path),
            _ => {}
        }
    }
    let shown = match end {
        RestoreEnd::HostNotReached => ended(&Box::pin(recover_unreached(&fx, 1)).await)
            .1
            .to_owned(),
        RestoreEnd::NotRun => {
            assert!(
                s.run_uncertain(RUN, "the owner's Restore could not be run", t(12))
                    .unwrap()
            );
            s.run(RUN).unwrap().unwrap().detail.unwrap()
        }
        RestoreEnd::Restarted => {
            s.recover_interrupted_runs(t(12)).unwrap();
            s.run(RUN).unwrap().unwrap().detail.unwrap()
        }
        _ => match Box::pin(recover_i2(&fx, 1)).await.outcome {
            ItemOutcome::Ended { detail, .. } => detail,
            ItemOutcome::Uncertain { reason } => reason,
        },
    };
    let run = s.run(RUN).unwrap().unwrap();
    let detail = run.detail.as_deref().unwrap();
    let (state, outcome, says) = match end {
        RestoreEnd::Refused => (
            "ended",
            Some(run::FAILED_NOT_RESTORED),
            "restore_unverified",
        ),
        RestoreEnd::Unconfirmed => (
            "ended",
            Some(run::FAILED_NOT_RESTORED),
            "the restore was not confirmed",
        ),
        RestoreEnd::HostNotReached => (
            "ended",
            Some(run::FAILED_NOT_RESTORED),
            "the owner's Restore (recovery 1): not restored",
        ),
        RestoreEnd::StoppedFirst => (
            "ended",
            Some(run::STOPPED_AFTER_CHANGE),
            "the owner stopped the item",
        ),
        RestoreEnd::NotRun => ("uncertain", None, "could not be run"),
        RestoreEnd::Uncertain | RestoreEnd::Restarted => ("uncertain", None, ""),
    };
    assert_eq!(run.state, state, "{end:?}: {detail}");
    if let Some(o) = outcome {
        assert_eq!(run.outcome.as_deref(), Some(o), "{end:?}: {detail}");
    }
    assert!(detail.contains(says), "{end:?}: {detail}");
    let note = "Restore could not bring back demo-extra: removed during the run, outside what \
                the backup covers";
    assert_eq!(detail.matches(note).count(), 1, "{end:?}: {detail}");
    assert!(shown.contains(note), "{end:?}: {shown}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()],
        "{end:?}"
    );
}

#[tokio::test]
async fn a_refused_owner_restore_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::Refused).await;
}

#[tokio::test]
async fn an_unconfirmed_owner_restore_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::Unconfirmed).await;
}

#[tokio::test]
async fn an_uncertain_owner_restore_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::Uncertain).await;
}

#[tokio::test]
async fn an_owner_restore_stopped_before_it_reads_anything_keeps_what_the_backup_cannot_bring_back()
{
    a_restore_not_restored_after_a_removal_case(RestoreEnd::StoppedFirst).await;
}

#[tokio::test]
async fn an_owner_restore_whose_host_is_not_reached_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::HostNotReached).await;
}

#[tokio::test]
async fn an_owner_restore_that_could_not_be_run_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::NotRun).await;
}

#[tokio::test]
async fn an_owner_restore_a_restart_interrupts_keeps_what_the_backup_cannot_bring_back() {
    a_restore_not_restored_after_a_removal_case(RestoreEnd::Restarted).await;
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Closing {
    Removed,
    Forged,
    Refused,
    Fails,
    Late,
    LateRemoved,
    OtherGone,
    Uncertain,
    Stopped,
}

async fn closing_case(fx: &mut Fx, how: Closing) -> (run::ItemRun, Vec<String>) {
    use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
    start_system(fx, &["sys-base"]);
    if how == Closing::OtherGone {
        fx.model
            .lock()
            .unwrap()
            .debs
            .insert("demo-extra".into(), "4.0".into());
    }
    let store_path = fx.f.dir.path().join("desk.db");
    let phase = Arc::new(AtomicU8::new(0));
    let locks = Arc::new(Mutex::new(Vec::new()));
    let (ph, ph2, seen) = (phase.clone(), phase.clone(), locks.clone());
    {
        let mut m = fx.model.lock().unwrap();
        m.verb_hook = Some(Box::new(move |m, verb, args| {
            if verb == "apt-upgrade-system" {
                ph.store(1, SeqCst);
            }
            if verb == "deb-installed"
                && args.is_empty()
                && ph.compare_exchange(2, 3, SeqCst, SeqCst).is_ok()
            {
                match how {
                    Closing::Refused => {
                        return Some(json!({ "verb": verb, "complete": true,
                                            "refused": { "code": "package_query_failed" } }));
                    }
                    Closing::Late | Closing::LateRemoved => {
                        m.clock.advance(Duration::from_secs(30));
                    }
                    _ => {}
                }
            }
            None
        }));
        m.inventory_hook = Some(Box::new(move |m, _| {
            if ph2.compare_exchange(1, 2, SeqCst, SeqCst).is_err() {
                return None;
            }
            let c = rusqlite::Connection::open(&store_path).unwrap();
            let mut q = c
                .prepare("SELECT state FROM resource_holds ORDER BY hold_id")
                .unwrap();
            let states: Vec<String> = q
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            *seen.lock().unwrap() = states;
            match how {
                Closing::Removed | Closing::LateRemoved => {
                    m.debs.remove("sys-base");
                    return None;
                }
                Closing::OtherGone => {
                    let seen = m
                        .debs
                        .iter()
                        .filter(|(k, _)| *k != "sys-base")
                        .map(|(k, v)| (k.clone(), format!("amd64 {v} ii")))
                        .collect();
                    m.debs.remove("demo-extra");
                    return Some(seen);
                }
                Closing::Stopped => store_stop(&store_path),
                Closing::Fails => m.abnormal_exit = Some(("deb-installed".into(), "9".into())),
                Closing::Uncertain => m.interrupted_verb = Some("deb-installed".into()),
                _ => {}
            }
            Some(
                m.debs
                    .iter()
                    .filter(|(k, _)| *k != "sys-base")
                    .map(|(k, v)| (k.clone(), format!("amd64 {v} ii")))
                    .collect(),
            )
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(fx, &mut driver).await;
    assert!(
        phase.load(SeqCst) >= 2,
        "the closing inventory was read: {r:?}"
    );
    let locks = locks.lock().unwrap().clone();
    (r, locks)
}

fn closing_step(fx: &Fx) -> Option<serde_json::Value> {
    fx.steps()
        .into_iter()
        .rev()
        .find(|s| s.0 == "inventory" && s.1["closing"] == true)
        .map(|s| s.1)
}

fn assert_verify_names(fx: &Fx, removed: &serde_json::Value) {
    let verify = fx
        .steps()
        .into_iter()
        .rev()
        .find(|s| s.0 == "verify")
        .map(|s| s.1)
        .unwrap();
    assert_eq!(verify["passed"], json!(false), "{verify}");
    assert_eq!(&verify["removed"], removed, "{verify}");
}

#[tokio::test]
async fn a_loss_the_closing_inventory_shows_and_the_root_read_confirms_fails_the_update() {
    let mut fx = fx();
    let (r, locks) = closing_case(&mut fx, Closing::Removed).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(r.host_unknown);
    assert_eq!(locks, vec!["held".to_owned()]);
    assert!(
        detail.contains(
            "before the verdict: sys-base is no longer installed: it was when the run began"
        ),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back sys-base"), "{detail}");
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    assert!(!names.iter().any(|v| v == "restore"), "{names:?}");
    let card = system_card(&fx);
    assert_eq!(card["removed"], json!(["sys-base"]), "{card}");
    assert_eq!(card["not_restorable"], json!(["sys-base"]), "{card}");
    assert_verify_names(&fx, &card["removed"]);
    let step = closing_step(&fx).unwrap();
    assert_eq!(step["removed"], json!(["sys-base"]), "{step}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
}

#[tokio::test]
async fn a_loss_only_the_account_reports_keeps_the_update_and_says_so() {
    let mut fx = fx();
    let (r, locks) = closing_case(&mut fx, Closing::Forged).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert_eq!(locks, vec!["held".to_owned()]);
    let note = "the account's inventory reported sys-base gone, and the root read found it \
                installed";
    assert!(detail.contains(note), "{detail}");
    assert!(
        detail.contains("changed beyond the backup: sys-base: amd64 1.2.0 ii -> absent"),
        "{detail}"
    );
    assert!(fx.verb_names().iter().any(|v| v == "backup-keep"));
    let beyond: Vec<serde_json::Value> = fx
        .steps()
        .into_iter()
        .filter(|s| s.0 == "beyond_backup")
        .map(|s| s.1)
        .collect();
    assert_eq!(
        beyond,
        vec![json!({
            "changed": ["sys-base: amd64 1.2.0 ii -> absent"],
            "found_installed": note,
        })]
    );
    let step = closing_step(&fx).unwrap();
    assert_eq!(step["found_installed"], json!(["sys-base"]), "{step}");
    assert_eq!(step["removed"], json!([]), "{step}");
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn a_starting_package_only_the_closing_root_read_shows_gone_fails_the_update() {
    let mut fx = fx();
    let (r, _) = closing_case(&mut fx, Closing::OtherGone).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("before the verdict: demo-extra is no longer installed"),
        "{detail}"
    );
    assert!(
        !detail.contains("before the verdict: sys-base is no longer installed"),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back demo-extra"), "{detail}");
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    let card = system_card(&fx);
    assert_eq!(card["removed"], json!(["demo-extra"]), "{card}");
    assert_eq!(card["not_restorable"], json!(["demo-extra"]), "{card}");
    assert_verify_names(&fx, &card["removed"]);
    let step = closing_step(&fx).unwrap();
    assert_eq!(step["found_installed"], json!(["sys-base"]), "{step}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
}

#[tokio::test]
async fn a_loss_a_late_closing_root_read_shows_is_recorded() {
    let mut fx = fx();
    let (r, _) = closing_case(&mut fx, Closing::LateRemoved).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("the root read answered after its deadline"),
        "{detail}"
    );
    assert!(
        !detail.contains("sys-base is no longer installed"),
        "{detail}"
    );
    assert!(detail.contains("cannot bring back sys-base"), "{detail}");
    let card = system_card(&fx);
    assert_eq!(card["removed"], json!(["sys-base"]), "{card}");
    assert_eq!(card["not_restorable"], json!(["sys-base"]), "{card}");
    assert_verify_names(&fx, &card["removed"]);
}

async fn a_closing_read_not_available_case(how: Closing) {
    let mut fx = fx();
    let (r, locks) = closing_case(&mut fx, how).await;
    assert_eq!(locks, vec!["held".to_owned()]);
    assert!(r.host_unknown, "{r:?}");
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    if matches!(how, Closing::Uncertain | Closing::Stopped) {
        if how == Closing::Uncertain {
            assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
        } else {
            assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
        }
        let step = closing_step(&fx).unwrap();
        assert_eq!(step["reported_gone"], json!(["sys-base"]), "{step}");
        assert_eq!(
            holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
            vec!["quarantined".to_owned()]
        );
        return;
    }
    assert_verify_names(&fx, &json!([]));
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains(
            "before the verdict, the account's inventory reported sys-base gone, and that could \
             not be confirmed as root"
        ),
        "{detail}"
    );
    if how == Closing::Late {
        assert!(
            detail.contains("the root read answered after its deadline"),
            "{detail}"
        );
    }
    let step = closing_step(&fx).unwrap();
    assert_eq!(step["removed"], json!([]), "{step}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
}

#[tokio::test]
async fn a_closing_loss_the_root_read_refuses_to_confirm_is_never_updated() {
    a_closing_read_not_available_case(Closing::Refused).await;
}

#[tokio::test]
async fn a_closing_loss_whose_root_read_fails_is_never_updated() {
    a_closing_read_not_available_case(Closing::Fails).await;
}

#[tokio::test]
async fn a_closing_loss_whose_root_read_is_late_is_never_updated() {
    a_closing_read_not_available_case(Closing::Late).await;
}

#[tokio::test]
async fn a_closing_loss_whose_root_read_ends_uncertain_is_never_updated() {
    a_closing_read_not_available_case(Closing::Uncertain).await;
}

#[tokio::test]
async fn a_closing_loss_whose_root_read_is_stopped_is_never_updated() {
    a_closing_read_not_available_case(Closing::Stopped).await;
}

#[tokio::test]
async fn a_closing_inventory_with_no_loss_lists_its_changes_and_reads_nothing_more() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    let upgraded = Arc::new(AtomicBool::new(false));
    let (up, up2) = (upgraded.clone(), upgraded.clone());
    {
        let mut m = fx.model.lock().unwrap();
        m.verb_hook = Some(Box::new(move |_, verb, _| {
            if verb == "apt-upgrade-system" {
                up.store(true, SeqCst);
            }
            None
        }));
        m.inventory_hook = Some(Box::new(move |m, _| {
            if up2.load(SeqCst) {
                m.debs.insert("libother".into(), "1.0".into());
                m.debs.insert("libdemo".into(), "2.1".into());
            }
            None
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.contains(
            "changed beyond the backup: libdemo: amd64 2.0 ii -> amd64 2.1 ii, libother: absent \
             -> amd64 1.0 ii"
        ),
        "{detail}"
    );
    assert!(closing_step(&fx).is_none(), "{:?}", fx.steps());
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

async fn an_apt_closing_case(package: &'static str, how: Closing) -> (Fx, run::ItemRun) {
    use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
    let fx = fx();
    fx.start();
    let store_path = fx.f.dir.path().join("desk.db");
    let phase = Arc::new(AtomicU8::new(0));
    let ph = phase.clone();
    {
        let mut m = fx.model.lock().unwrap();
        m.verb_hook = Some(Box::new(move |m, verb, _| {
            if verb == "deb-installed" && ph.compare_exchange(1, 2, SeqCst, SeqCst).is_ok() {
                match how {
                    Closing::Refused => {
                        return Some(json!({ "verb": verb, "complete": true,
                                            "refused": { "code": "package_query_failed" } }));
                    }
                    Closing::Late => m.clock.advance(Duration::from_secs(30)),
                    _ => {}
                }
            }
            None
        }));
        m.inventory_hook = Some(Box::new(move |m, n| {
            if n != 2 {
                return None;
            }
            phase.store(1, SeqCst);
            match how {
                Closing::Removed => {
                    m.debs.remove(package);
                    if package == "demo-agent" {
                        m.installed = None;
                    }
                    return None;
                }
                Closing::Stopped => store_stop(&store_path),
                Closing::Fails => m.abnormal_exit = Some(("deb-installed".into(), "9".into())),
                Closing::Uncertain => m.interrupted_verb = Some("deb-installed".into()),
                _ => {}
            }
            Some(
                m.debs
                    .iter()
                    .filter(|(k, _)| *k != package)
                    .map(|(k, v)| (k.clone(), format!("amd64 {v} ii")))
                    .collect(),
            )
        }));
    }
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert!(closing_step(&fx).is_some(), "{r:?} {:?}", fx.steps());
    (fx, r)
}

async fn an_apt_closing_read_not_available_case(how: Closing) {
    let (fx, r) = an_apt_closing_case("demo-agent", how).await;
    assert!(r.host_unknown, "{r:?}");
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    assert!(!names.iter().any(|v| v.starts_with("restore")), "{names:?}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
    let step = closing_step(&fx).unwrap();
    assert_eq!(step["reported_gone"], json!(["demo-agent"]), "{step}");
    match how {
        Closing::Uncertain => {
            assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
        }
        Closing::Stopped => assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}"),
        _ => {
            let (outcome, detail) = ended(&r);
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
            assert!(
                detail.contains(
                    "before the verdict, the account's inventory reported demo-agent gone, and \
                     that could not be confirmed as root"
                ),
                "{detail}"
            );
            assert_eq!(
                how == Closing::Late,
                detail.contains("the root read answered after its deadline"),
                "{detail}"
            );
            assert_verify_names(&fx, &json!([]));
        }
    }
}

#[tokio::test]
async fn an_apt_items_closing_loss_the_root_read_refuses_to_confirm_is_never_updated() {
    an_apt_closing_read_not_available_case(Closing::Refused).await;
}

#[tokio::test]
async fn an_apt_items_closing_loss_whose_root_read_fails_is_never_updated() {
    an_apt_closing_read_not_available_case(Closing::Fails).await;
}

#[tokio::test]
async fn an_apt_items_closing_loss_whose_root_read_is_late_is_never_updated() {
    an_apt_closing_read_not_available_case(Closing::Late).await;
}

#[tokio::test]
async fn an_apt_items_closing_loss_whose_root_read_ends_uncertain_is_never_updated() {
    an_apt_closing_read_not_available_case(Closing::Uncertain).await;
}

#[tokio::test]
async fn an_apt_items_closing_loss_whose_root_read_is_stopped_is_never_updated() {
    an_apt_closing_read_not_available_case(Closing::Stopped).await;
}

#[tokio::test]
async fn an_apt_items_closing_inventory_with_no_loss_lists_its_changes_and_reads_nothing_more() {
    let fx = fx();
    fx.start();
    fx.model.lock().unwrap().inventory_hook = Some(Box::new(|m, n| {
        if n == 2 {
            m.debs.insert("libdemo".into(), "2.1".into());
        }
        None
    }));
    let mut driver = ScriptedDriver {
        update: upgrade_calls(),
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.contains("changed beyond the backup: libdemo: amd64 2.0 ii -> amd64 2.1 ii"),
        "{detail}"
    );
    assert!(closing_step(&fx).is_none(), "{:?}", fx.steps());
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn an_apt_items_loss_in_the_first_closing_chunk_is_kept_when_the_second_ends_uncertain() {
    use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
    let fx = fx();
    fx.start();
    let deps: Vec<String> = (0..64).map(|n| format!("libdemo-dep-{n:02}")).collect();
    let mut effects = upgrade_effects();
    effects.extend(deps.iter().map(|p| Effect {
        package: p.clone(),
        installed: Some("1.0".into()),
        candidate: Some("1.1".into()),
    }));
    effects.sort_by(|a, b| a.package.cmp(&b.package));
    let phase = Arc::new(AtomicU8::new(0));
    let ph = phase.clone();
    {
        let mut m = fx.model.lock().unwrap();
        for p in &deps {
            m.debs.insert(p.clone(), "1.0".into());
        }
        let all = effects.clone();
        m.verb_hook = Some(Box::new(move |m, verb, args| {
            if verb == "apt-plan" {
                let e = serde_json::to_value(&all).unwrap();
                let o: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
                    .collect();
                return Some(
                    json!({ "verb": verb, "complete": true, "effect_set": e, "origins": o }),
                );
            }
            if verb == "deb-installed" && ph.compare_exchange(1, 2, SeqCst, SeqCst).is_ok() {
                assert_eq!(args.len(), 64, "{args:?}");
                return Some(json!({ "verb": verb, "complete": true, "installed": args
                    .iter()
                    .map(|p| match m.debs.get(p) {
                        Some(v) if p != "libdemo-dep-00" => {
                            json!({ "package": p, "status": "ii ", "version": v })
                        }
                        _ => json!({ "package": p }),
                    })
                    .collect::<Vec<_>>() }));
            }
            if verb == "deb-installed" && ph.compare_exchange(2, 3, SeqCst, SeqCst).is_ok() {
                assert_eq!(args.len(), 1, "{args:?}");
                m.interrupted_verb = Some("deb-installed".into());
            }
            None
        }));
        let ph = phase.clone();
        m.inventory_hook = Some(Box::new(move |m, n| {
            if n != 2 {
                return None;
            }
            ph.store(1, SeqCst);
            Some(
                m.debs
                    .iter()
                    .filter(|(k, _)| *k != "demo-agent" && !k.starts_with("libdemo-dep"))
                    .map(|(k, v)| (k.clone(), format!("amd64 {v} ii")))
                    .collect(),
            )
        }));
    }
    let mut driver = ScriptedDriver {
        update: vec![
            Call::root("p1", Verb::AptPlan(vec!["demo-agent".into()]), None),
            Call::root(
                "p2",
                Verb::AptUpgrade(vec!["demo-agent".into()]),
                Some(effects),
            ),
        ],
        ..ScriptedDriver::default()
    };
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(phase.load(SeqCst), 3, "{r:?} {:?}", fx.steps());
    assert!(matches!(&r.outcome, ItemOutcome::Uncertain { .. }), "{r:?}");
    assert_eq!(
        recorded_removed(&fx),
        BTreeSet::from(["libdemo-dep-00".to_owned()]),
        "{:?}",
        fx.steps()
    );
}

#[tokio::test]
async fn an_apt_items_loss_the_root_read_confirms_is_captured_and_not_restored() {
    let (fx, r) = an_apt_closing_case("demo-agent", Closing::Removed).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(r.host_unknown);
    assert!(
        detail.contains(
            "before the verdict: demo-agent is no longer installed: it was when the run began"
        ),
        "{detail}"
    );
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    assert!(!names.iter().any(|v| v == "restore"), "{names:?}");
    let card = system_card(&fx);
    assert_eq!(card["removed"], json!(["demo-agent"]), "{card}");
    assert_eq!(card["not_restorable"], json!([]), "{card}");
    assert_verify_names(&fx, &card["removed"]);
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
}

#[tokio::test]
async fn an_apt_items_loss_only_the_account_reports_keeps_the_update() {
    let (fx, r) = an_apt_closing_case("demo-agent", Closing::Forged).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.contains(
            "the account's inventory reported demo-agent gone, and the root read found it \
             installed"
        ),
        "{detail}"
    );
    assert!(fx.verb_names().iter().any(|v| v == "backup-keep"));
    assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
}

#[tokio::test]
async fn an_apt_items_loss_outside_what_its_run_reads_as_root_is_never_updated() {
    let (fx, r) = an_apt_closing_case("libdemo", Closing::Forged).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("libdemo cannot be read as root in this run"),
        "{detail}"
    );
    let names = fx.verb_names();
    assert!(!names.iter().any(|v| v == "backup-keep"), "{names:?}");
    assert_eq!(
        holds(&fx).into_iter().map(|h| h.1).collect::<Vec<_>>(),
        vec!["quarantined".to_owned()]
    );
}

#[tokio::test]
async fn a_guard_package_newly_covered_must_be_as_the_guard_recorded_it() {
    for (removed, present_after) in [(true, None), (false, Some("2.0"))] {
        let mut fx = fx();
        start_system_owning(&mut fx, &[], &["sys-app", "sys-helper"]);
        if removed {
            fx.model
                .lock()
                .unwrap()
                .debs
                .insert("sys-helper".into(), "2.0".into());
        }
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
            (verb == "apt-plan-system").then(|| {
                match present_after {
                    None => m.debs.remove("sys-helper"),
                    Some(v) => m.debs.insert("sys-helper".into(), v.into()),
                };
                let mut e: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| json!({ "package": p, "installed": "1.2.0", "candidate": "1.3.0" }))
                    .collect();
                e.push(json!({ "package": "sys-helper", "candidate": "2.1" }));
                e.sort_by(|a, b| a["package"].as_str().cmp(&b["package"].as_str()));
                let o: Vec<serde_json::Value> = args
                    .iter()
                    .map(|p| serde_json::to_value(store_common::fake_origin(p, "1.3.0")).unwrap())
                    .collect();
                json!({ "verb": "apt-plan-system", "complete": true, "effect_set": e, "origins": o })
            })
        }));
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(
            outcome,
            ud_exec::prestart::NOT_STARTED,
            "{removed}: {detail}"
        );
        assert!(
            detail.contains("sys-helper is") && detail.contains("recorded before the update"),
            "{removed}: {detail}"
        );
        assert!(
            !fx.verb_names().iter().any(|v| v == "apt-upgrade-system"),
            "{:?}",
            fx.verb_names()
        );
        assert!(holds(&fx).is_empty(), "{:?}", holds(&fx));
    }
}

#[tokio::test]
async fn an_unavailable_process_read_is_not_a_failed_process_check() {
    let mut fx = fx();
    let proc = ud_core::system::Tracked {
        record_id: "demo-proc".into(),
        packages: vec!["demo-proc".into()],
        unit: None,
        process: Some("/usr/bin/demo-proc".into()),
        http: None,
        compose: None,
        account: None,
    };
    start_system_tracking(&mut fx, &[], vec![proc]);
    let upgraded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = upgraded.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        if verb == "apt-upgrade-system" {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        (verb == "proc-read" && seen.load(std::sync::atomic::Ordering::SeqCst))
            .then(|| json!({ "verb": verb, "complete": true, "refused": { "code": "io" } }))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    let verify = fx
        .steps()
        .into_iter()
        .find(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get("system_vector").is_some())
        .unwrap()
        .1;
    let process = verify["tracked"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["check"] == "process")
        .cloned()
        .unwrap();
    assert_eq!(process["unavailable"], json!(true), "{verify}");
    assert!(process.get("ok").is_none(), "{verify}");
    assert!(detail.contains("the process could not be read"), "{detail}");
}

#[tokio::test]
async fn the_first_decisive_inventory_finding_ends_the_verification() {
    for case in [
        "removed then back",
        "unread then whole",
        "removed then unread",
    ] {
        let mut fx = fx();
        start_system(&mut fx, &[]);
        fx.model
            .lock()
            .unwrap()
            .debs
            .insert("demo-extra".into(), "4.0".into());
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = reads.clone();
        fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
            if verb != "deb-installed" || !args.is_empty() {
                return None;
            }
            let at = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let unread =
                || Some(json!({ "verb": verb, "complete": true, "refused": { "code": "io" } }));
            match (case, at) {
                ("removed then back" | "removed then unread", 1) => {
                    m.debs.remove("demo-extra");
                    None
                }
                ("removed then back", _) => {
                    m.debs.insert("demo-extra".into(), "4.0".into());
                    None
                }
                ("unread then whole", 1) | ("removed then unread", 2..) => unread(),
                _ => None,
            }
        }));
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{case}: {detail}");
        assert!(
            !fx.verb_names().iter().any(|v| v == "backup-keep"),
            "{case}"
        );
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "{case}: one read after the upgrade"
        );
        let verify = fx
            .steps()
            .into_iter()
            .find(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get("system_vector").is_some())
            .unwrap()
            .1;
        assert_eq!(verify["samples"], json!(1), "{case}: {verify}");
        if case == "unread then whole" {
            assert!(
                detail.contains("nothing removed is not verified"),
                "{case}: {detail}"
            );
        } else {
            assert_eq!(verify["removed"], json!(["demo-extra"]), "{case}");
            assert!(
                detail.contains("cannot bring back demo-extra"),
                "{case}: {detail}"
            );
        }
    }
}

#[tokio::test]
async fn an_excluded_package_removed_but_remembered_wins_over_a_real_hold() {
    let mut fx = fx();
    start_system(&mut fx, &["sys-base"]);
    fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, args| {
        (verb == "deb-installed" && !args.is_empty()).then(|| {
            let installed: Vec<serde_json::Value> = args
                .iter()
                .map(|p| {
                    let st = match p.as_str() {
                        "sys-base" => "rc ",
                        "sys-app" => "hi ",
                        _ => "ii ",
                    };
                    json!({ "package": p, "status": st, "version": m.debs.get(p) })
                })
                .collect();
            json!({ "verb": "deb-installed", "complete": true, "installed": installed })
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, ud_exec::prestart::CHANGED_SINCE_CLICK, "{detail}");
    assert!(
        detail.contains("the excluded sys-base is at 1.2.0 but not installed"),
        "{detail}"
    );
    assert!(
        !fx.verb_names().iter().any(|v| v.starts_with("backup")),
        "{:?}",
        fx.verb_names()
    );
}

#[tokio::test]
async fn the_capture_reads_failed_units_first_and_stops_at_its_two_minutes() {
    let mut fx = fx();
    let item = |id: &str| ud_core::system::Tracked {
        record_id: id.into(),
        packages: vec![id.into()],
        unit: Some(format!("{id}.service")),
        process: None,
        http: None,
        compose: None,
        account: None,
    };
    let mut tracked: Vec<ud_core::system::Tracked> =
        (0..9).map(|i| item(&format!("demo-u{i}"))).collect();
    tracked.push(item("zz-fail"));
    start_system_tracking(&mut fx, &[], tracked);
    let upgraded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = upgraded.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        if verb == "apt-upgrade-system" {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if verb == "journal-read" {
            m.clock.advance(Duration::from_secs(19));
            return None;
        }
        (verb == "service"
            && args.first().map(String::as_str) == Some("status")
            && args.get(1).map(String::as_str) == Some("zz-fail.service")
            && seen.load(std::sync::atomic::Ordering::SeqCst))
        .then(|| {
            json!({ "verb": "service", "complete": true, "service": {
                "unit": "zz-fail.service", "active_state": "failed", "sub_state": "failed",
                "control_group": "/system.slice/zz-fail.service", "listeners": [],
            }})
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let verbs = fx.verbs();
    let journals: Vec<&String> = verbs
        .iter()
        .filter(|v| v.starts_with("journal-read"))
        .collect();
    assert!(
        journals
            .first()
            .is_some_and(|v| v.contains("zz-fail.service")),
        "{journals:?}"
    );
    assert!(journals.len() < 8, "{journals:?}");
    let first = verbs
        .iter()
        .position(|v| v.starts_with("journal-read"))
        .unwrap();
    assert!(
        !verbs[first..].iter().any(|v| v.starts_with("host-facts")),
        "{verbs:?}"
    );
    let inc = fx.store().incident_of_run(RUN).unwrap().unwrap();
    let rec: serde_json::Value = serde_json::from_str(&inc.record_json).unwrap();
    let part = |name: &str| {
        rec["parts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap()
    };
    let omitted = part("journal")["data"]["omitted"].as_array().unwrap().len();
    assert!(omitted >= 3, "{}", part("journal"));
    assert_eq!(
        part("host")["state"],
        json!("not_attempted"),
        "{}",
        part("host")
    );
    let checks = &part("backups")["data"]["checks_when_taken"];
    assert_eq!(checks["phase"], json!("checks"), "{checks}");
    assert!(
        checks["tracked"].as_array().is_some_and(|t| !t.is_empty()),
        "{checks}"
    );
}

fn stack_tracked() -> ud_core::system::Tracked {
    ud_core::system::Tracked {
        record_id: "stack".into(),
        packages: Vec::new(),
        unit: None,
        process: None,
        http: None,
        compose: Some(ud_core::system::TrackedCompose {
            file: "/srv/stack/compose.yaml".into(),
            services: vec!["web".into()],
        }),
        account: None,
    }
}

fn stack_status(state: &str) -> serde_json::Value {
    stack_status_restarted(state, 0)
}

fn stack_status_restarted(state: &str, restarts: u32) -> serde_json::Value {
    json!({ "verb": "compose-status", "complete": true, "compose": {
        "version": "2.33.1",
        "env_files": [],
        "services": [{
            "name": "web", "image": "demo/web:1", "deploy_replicas": 1,
            "image_id": format!("sha256:{}", "a".repeat(64)),
            "containers": [{
                "id": format!("01{}", "c".repeat(62)), "state": state,
                "started_at": "2026-11-01T00:00:01Z", "restart_count": restarts,
                "image_id": format!("sha256:{}", "a".repeat(64)), "bindings": [],
            }],
        }],
    }})
}

fn tracked_result(fx: &Fx, kind: &str, phase: Option<&str>, check: &str) -> serde_json::Value {
    fx.steps()
        .into_iter()
        .rev()
        .find(|(k, v)| {
            k == kind && phase.is_none_or(|p| v["phase"] == p) && v["tracked"].as_array().is_some()
        })
        .and_then(|(_, v)| {
            v["tracked"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["check"] == check)
                .cloned()
        })
        .unwrap_or(json!(null))
}

#[tokio::test]
async fn a_tracked_compose_check_is_read_before_the_backup_after_the_upgrade_and_after_restore() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    let state = std::sync::Arc::new(std::sync::Mutex::new("running"));
    let s = state.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, args| {
        if verb == "apt-upgrade-system" {
            *s.lock().unwrap() = "exited";
        }
        if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
            *s.lock().unwrap() = "restarting";
        }
        (verb == "compose-status").then(|| stack_status(*s.lock().unwrap()))
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("tracked item stack (compose)"), "{detail}");
    let before = tracked_result(&fx, ud_store::STEP_BACKUP, Some("checks"), "compose");
    assert_eq!(before["ok"], json!(true), "{before}");
    let after = tracked_result(&fx, ud_store::STEP_VERIFY, None, "compose");
    assert_eq!(after["ok"], json!(false), "{after}");
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("tracked item stack (compose)"), "{detail}");
    let restored = fx
        .steps()
        .into_iter()
        .rfind(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get("system_restored").is_some())
        .unwrap()
        .1;
    assert!(
        restored["tracked"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["check"] == "compose" && x["ok"] == false),
        "{restored}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn an_unreadable_compose_status_is_unavailable_not_failed() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    let upgraded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = upgraded.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        if verb == "apt-upgrade-system" {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        (verb == "compose-status").then(|| {
            if seen.load(std::sync::atomic::Ordering::SeqCst) {
                json!({ "verb": verb, "complete": true, "refused": { "code": "io" } })
            } else {
                stack_status("running")
            }
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    let after = tracked_result(&fx, ud_store::STEP_VERIFY, None, "compose");
    assert_eq!(after["unavailable"], json!(true), "{after}");
    assert!(after.get("ok").is_none(), "{after}");
}

fn compose_verify(fx: &Fx, expect: &str) -> serde_json::Value {
    fx.steps()
        .into_iter()
        .rfind(|(k, v)| k == ud_store::STEP_VERIFY && v["expect"].get(expect).is_some())
        .unwrap()
        .1
}

#[tokio::test]
async fn a_stable_tracked_container_passes_only_after_the_whole_window() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    let upgraded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = upgraded.clone();
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, _| {
        if verb == "apt-upgrade-system" {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        (verb == "compose-status").then(|| {
            if seen.load(std::sync::atomic::Ordering::SeqCst) {
                m.clock.advance(Duration::from_secs(15));
            }
            stack_status("running")
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let verify = compose_verify(&fx, "system_vector");
    assert_eq!(verify["samples"], json!(2), "{verify}");
}

#[tokio::test]
async fn a_tracked_container_restarting_within_the_window_fails_the_update_and_its_restore() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let upgraded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (n, seen) = (reads.clone(), upgraded.clone());
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |_, verb, _| {
        if verb == "apt-upgrade-system" {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        (verb == "compose-status").then(|| {
            let restarts = if seen.load(std::sync::atomic::Ordering::SeqCst) {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            } else {
                0
            };
            stack_status_restarted("running", restarts)
        })
    }));
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    let restored = compose_verify(&fx, "system_restored");
    assert_eq!(restored["samples"], json!(2), "{restored}");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn another_listener_on_a_tracked_containers_port_fails_its_http_check() {
    let mut fx = fx();
    let mut stack = stack_tracked();
    stack.http = Some(ud_core::system::TrackedHttp {
        port: 8080,
        path: "/health".into(),
        statuses: vec![200],
        body_contains: None,
    });
    start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), stack]);
    {
        let mut m = fx.model.lock().unwrap();
        m.http = Some((200, "ok".into()));
        m.verb_hook = Some(Box::new(|_, verb, _| {
            (verb == "compose-status").then(|| stack_status("running"))
        }));
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("tracked item stack (http)"), "{detail}");
    let verify = compose_verify(&fx, "system_vector");
    let http = verify["tracked"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["record"] == "stack" && x["check"] == "http" && x["ok"] == false)
        .cloned();
    assert!(http.is_some(), "{verify}");
}

async fn run_i2_rounds(fx: &Fx, rounds: u32) -> run::ItemRun {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: rounds,
        account_helper: None,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    let mut driver = ud_exec::driver::DeskDriver::new();
    run::run_item(&d, &plan, RUN, &mut driver).await.unwrap()
}

async fn recover_i2_rounds(fx: &Fx, recovery: i64, rounds: u32) -> run::ItemRun {
    let transport = fake_host(fx.model.clone());
    let signer = GateSigner {
        store: fx.store(),
        clock: fx.clock.clone(),
    };
    let reads = Reads(fx.model.clone());
    let d = RunDeps {
        cmd: fx.cmd(&transport),
        signer: &signer,
        verify_poll: Duration::from_millis(1),
        verify_rounds: rounds,
        account_helper: None,
    };
    let plan = ItemPlan {
        batch_id: "pb-1",
        item: &fx.items[1],
        host: &fx.remote,
        systemd: true,
        sections: &fx.sections,
        account: &fx.account,
        capability: &fx.cap,
        account_homes: Some(&fx.homes),
        reads: &reads,
    };
    run::recover_item(&d, &plan, RUN, recovery).await.unwrap()
}

#[derive(Clone, Copy)]
enum StackAfter {
    Stable,
    Restarting,
    RestartsLast,
    RestartsAfterEarly,
    UnreadableLast,
    LateFinal,
    WallStepThenRestart,
}

#[derive(Clone, Copy)]
struct StackScript {
    upgrade: StackAfter,
    restore: StackAfter,
    secs: u64,
    last_moves: Option<(&'static str, &'static str)>,
    restore_watch_moves: Option<(&'static str, &'static str)>,
    late_package: bool,
    late_restore_package: bool,
}

fn slow_stack(fx: &Fx, upgrade: StackAfter, restore: StackAfter, secs: u64) {
    stack_script(
        fx,
        StackScript {
            upgrade,
            restore,
            secs,
            last_moves: None,
            restore_watch_moves: None,
            late_package: false,
            late_restore_package: false,
        },
    );
}

fn stack_script(fx: &Fx, script: StackScript) {
    let phase = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let restarts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        use std::sync::atomic::Ordering::SeqCst;
        if verb == "apt-upgrade-system" {
            phase.store(1, SeqCst);
            reads.store(0, SeqCst);
        }
        if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
            phase.store(2, SeqCst);
            reads.store(0, SeqCst);
        }
        if verb == "deb-installed"
            && !args.is_empty()
            && reads.load(SeqCst) >= 5
            && match phase.load(SeqCst) {
                1 => script.late_package,
                2 => script.late_restore_package,
                _ => false,
            }
        {
            m.clock.advance(Duration::from_secs(25));
            return None;
        }
        if verb != "compose-status" {
            return None;
        }
        let (mode, moves) = match phase.load(SeqCst) {
            0 => return Some(stack_status("running")),
            1 => (script.upgrade, script.last_moves),
            _ => (script.restore, None),
        };
        let at = reads.fetch_add(1, SeqCst);
        m.clock.advance(Duration::from_secs(match (mode, at) {
            (_, 0 | 1) => script.secs,
            (StackAfter::LateFinal, 4) => 25,
            _ => 4,
        }));
        if matches!(mode, StackAfter::WallStepThenRestart) && at == 2 {
            m.clock
                .set_wall(m.clock.now_utc() + chrono::Duration::seconds(10));
        }
        if phase.load(SeqCst) == 2
            && at == 0
            && let Some((p, v)) = script.restore_watch_moves
        {
            m.debs.insert(p.into(), v.into());
        }
        if at == 2
            && let Some((p, v)) = moves
        {
            m.debs.insert(p.into(), v.into());
        }
        Some(match mode {
            StackAfter::Stable => stack_status("running"),
            StackAfter::Restarting => {
                stack_status_restarted("running", restarts.fetch_add(1, SeqCst))
            }
            StackAfter::RestartsLast => stack_status_restarted("running", u32::from(at >= 2)),
            StackAfter::UnreadableLast if at >= 2 => {
                json!({ "verb": verb, "complete": true, "refused": { "code": "io" } })
            }
            StackAfter::UnreadableLast => stack_status("running"),
            StackAfter::RestartsAfterEarly => stack_status_restarted("running", u32::from(at >= 3)),
            StackAfter::LateFinal => stack_status("running"),
            StackAfter::WallStepThenRestart => {
                stack_status_restarted("running", u32::from(at >= 4))
            }
        })
    }));
}

fn quarantine_restore(fx: &Fx) {
    let s = fx.store();
    let h = s
        .active_holds()
        .unwrap()
        .into_iter()
        .find(|h| h.state == "quarantined")
        .unwrap();
    s.take_over(
        h.hold_id,
        h.quarantine_gen.unwrap(),
        ud_store::RecoveryKind::Restore,
        fx.clock.now_utc(),
    )
    .unwrap();
}

#[tokio::test]
async fn a_stable_tracked_container_passes_when_the_window_ends_between_samples() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::Stable, StackAfter::Stable, 57);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::UPDATED, "{detail}");
    let verify = compose_verify(&fx, "system_vector");
    assert_eq!(verify["samples"], json!(2), "{verify}");
}

#[tokio::test]
async fn a_tracked_container_changing_in_the_last_admitted_sample_still_fails() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::Restarting, StackAfter::Restarting, 57);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    let restored = compose_verify(&fx, "system_restored");
    assert_eq!(restored["samples"], json!(2), "{restored}");
}

#[tokio::test]
async fn a_restore_confirmation_passes_when_the_window_ends_between_samples() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::Restarting, StackAfter::Stable, 57);
    let r = run_i2_rounds(&fx, 12).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{detail}");
    let restored = compose_verify(&fx, "system_restored");
    assert_eq!(restored["samples"], json!(2), "{restored}");
}

#[tokio::test]
async fn a_tracked_container_seen_in_one_sample_only_does_not_pass() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::Stable, StackAfter::Stable, 100);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("seen in one sample only"), "{detail}");
}

#[tokio::test]
async fn a_restart_after_the_last_admitted_sample_fails_the_update_and_the_restore() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::RestartsLast, StackAfter::RestartsLast, 57);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    let verify = compose_verify(&fx, "system_vector");
    assert_eq!(verify["samples"], json!(2), "{verify}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_last_compose_look_that_cannot_complete_leaves_the_run_unconfirmed() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(
        &fx,
        StackAfter::UnreadableLast,
        StackAfter::UnreadableLast,
        57,
    );
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("tracked item stack (compose): its status could not be read"),
        "{detail}"
    );
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("tracked item stack (compose): its status could not be read"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_covered_package_changed_during_the_restores_watch_is_not_confirmed() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    stack_script(
        &fx,
        StackScript {
            upgrade: StackAfter::Restarting,
            restore: StackAfter::Stable,
            secs: 57,
            last_moves: None,
            restore_watch_moves: Some(("sys-app", "1.3.0")),
            late_package: false,
            late_restore_package: false,
        },
    );
    let r = run_i2_rounds(&fx, 12).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("sys-app is 1.3.0 after the restore, not the kept 1.2.0"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn an_excluded_package_moved_after_the_last_sample_fails_the_update() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &["sys-base"],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    stack_script(
        &fx,
        StackScript {
            upgrade: StackAfter::Stable,
            restore: StackAfter::Stable,
            secs: 57,
            last_moves: Some(("sys-base", "1.3.0")),
            restore_watch_moves: None,
            late_package: false,
            late_restore_package: false,
        },
    );
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("before the verdict"), "{detail}");
    assert!(detail.contains("sys-base"), "{detail}");
}

#[tokio::test]
async fn a_restart_before_the_windows_end_fails_the_update_and_the_restore() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(
        &fx,
        StackAfter::RestartsAfterEarly,
        StackAfter::RestartsAfterEarly,
        57,
    );
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_last_look_answered_after_its_deadline_does_not_count() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::LateFinal, StackAfter::LateFinal, 57);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("answered after its deadline"), "{detail}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(detail.contains("answered after its deadline"), "{detail}");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_last_package_read_answered_after_its_deadline_does_not_count() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    stack_script(
        &fx,
        StackScript {
            upgrade: StackAfter::Stable,
            restore: StackAfter::Stable,
            secs: 57,
            last_moves: None,
            restore_watch_moves: None,
            late_package: true,
            late_restore_package: false,
        },
    );
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("read again before the verdict answered after its deadline"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_restores_last_package_read_answered_after_its_deadline_does_not_count() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    stack_script(
        &fx,
        StackScript {
            upgrade: StackAfter::Restarting,
            restore: StackAfter::Stable,
            secs: 57,
            last_moves: None,
            restore_watch_moves: None,
            late_package: false,
            late_restore_package: true,
        },
    );
    let r = run_i2_rounds(&fx, 12).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("restored packages' read answered after its deadline"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_forward_wall_step_does_not_shorten_the_updates_window() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(&fx, StackAfter::WallStepThenRestart, StackAfter::Stable, 57);
    let r = run_i2_rounds(&fx, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_forward_wall_step_does_not_shorten_the_restores_window() {
    let mut fx = fx();
    start_system_tracking(
        &mut fx,
        &[],
        vec![tracked_agent(&["demo-agent"]), stack_tracked()],
    );
    slow_stack(
        &fx,
        StackAfter::Restarting,
        StackAfter::WallStepThenRestart,
        57,
    );
    let r = run_i2_rounds(&fx, 12).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    quarantine_restore(&fx);
    let r = recover_i2_rounds(&fx, 1, 12).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("was restarted during the check"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

fn wall_steps_back_on_a_repeated_package_read(fx: &Fx, in_restore: bool) {
    let armed = std::sync::atomic::AtomicBool::new(false);
    let seen = Mutex::new(BTreeSet::<Vec<String>>::new());
    fx.model.lock().unwrap().verb_hook = Some(Box::new(move |m, verb, args| {
        use std::sync::atomic::Ordering::SeqCst;
        if verb == "apt-upgrade-system" {
            if in_restore {
                m.unit = ("failed".into(), "failed".into());
            }
            armed.store(!in_restore, SeqCst);
            seen.lock().unwrap().clear();
        }
        if verb == "restore" && args.first().map(String::as_str) == Some("apt") {
            m.unit = ("active".into(), "running".into());
            armed.store(in_restore, SeqCst);
            seen.lock().unwrap().clear();
        }
        if armed.load(SeqCst)
            && verb == "deb-installed"
            && !args.is_empty()
            && !seen.lock().unwrap().insert(args.to_vec())
        {
            let wall = m.clock.now_utc();
            m.clock.advance(Duration::from_secs(25));
            m.clock.set_wall(wall + chrono::Duration::seconds(15));
        }
        None
    }));
}

#[tokio::test]
async fn a_backward_wall_step_does_not_admit_a_late_last_package_read() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    wall_steps_back_on_a_repeated_package_read(&fx, false);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("read again before the verdict answered after its deadline"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_backward_wall_step_does_not_admit_a_late_restore_package_read() {
    let mut fx = fx();
    start_system(&mut fx, &[]);
    wall_steps_back_on_a_repeated_package_read(&fx, true);
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    assert_eq!(ended(&r).0, run::FAILED_NOT_RESTORED, "{r:?}");
    quarantine_restore(&fx);
    let r = recover_i2(&fx, 1).await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
    assert!(
        detail.contains("restored packages' read answered after its deadline"),
        "{detail}"
    );
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
}

#[tokio::test]
async fn a_system_run_reads_a_user_level_tracked_unit_as_its_account() {
    for fails in [false, true] {
        let mut fx = fx();
        fx.f.store
            .record_host_machine("demo-remote", None, Some(OTHER_MACHINE), t(0))
            .unwrap();
        let user = ud_core::system::Tracked {
            record_id: "demo-user".into(),
            packages: Vec::new(),
            unit: Some("demo-user.service".into()),
            process: None,
            http: None,
            compose: None,
            account: Some("alice".into()),
        };
        start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), user]);
        fx.model.lock().unwrap().user_unit = ("active".into(), "running".into());
        if fails {
            fx.model.lock().unwrap().verb_hook = Some(Box::new(|m, verb, _| {
                if verb == "apt-upgrade-system" {
                    m.user_unit = ("failed".into(), "failed".into());
                }
                None
            }));
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let calls = fx.model.lock().unwrap().user_systemctl.clone();
        assert!(
            calls
                .iter()
                .any(|c| c == "show --property=ActiveState,SubState -- demo-user.service"),
            "{calls:?}"
        );
        if fails {
            assert_eq!(outcome, run::FAILED_NOT_RESTORED, "{detail}");
            assert!(
                detail.contains("tracked item demo-user (service): the unit demo-user.service of alice is ActiveState=failed, SubState=failed"),
                "{detail}"
            );
        } else {
            assert_eq!(outcome, run::UPDATED, "{detail}");
        }
    }
}

#[tokio::test]
async fn a_system_run_reads_a_tracked_account_services_listener_as_its_account() {
    for held_by_another in [false, true] {
        let mut fx = fx();
        fx.f.store
            .record_host_machine("demo-remote", None, Some(OTHER_MACHINE), t(0))
            .unwrap();
        let user = ud_core::system::Tracked {
            record_id: "demo-user".into(),
            packages: Vec::new(),
            unit: Some("demo-user.service".into()),
            process: None,
            http: Some(ud_core::system::TrackedHttp {
                port: 8080,
                path: "/health".into(),
                statuses: vec![200],
                body_contains: None,
            }),
            compose: None,
            account: Some("alice".into()),
        };
        start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), user]);
        {
            let mut m = fx.model.lock().unwrap();
            m.user_unit = ("active".into(), "running".into());
            m.user_ss =
                "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* users:((\"demo\",pid=4242,fd=3))\n".into();
            let holder = if held_by_another {
                "other.service"
            } else {
                "demo-user.service"
            };
            m.user_cgroups.insert(
                4242,
                format!("0::/user.slice/user-1001.slice/user@1001.service/app.slice/{holder}\n"),
            );
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let m = fx.model.lock().unwrap();
        assert!(m.user_ss_reads > 0, "{detail}");
        assert!(
            m.http_calls
                .iter()
                .any(|(_, port, path)| *port == 8080 && path == "/health"),
            "{:?}",
            m.http_calls
        );
        if held_by_another {
            assert_ne!(outcome, run::UPDATED, "{detail}");
            assert!(
                detail.contains(
                    "tracked item demo-user (http): the unit demo-user.service of alice does not \
                     listen on TCP port 8080"
                ),
                "{detail}"
            );
        } else {
            assert_eq!(outcome, run::UPDATED, "{detail}");
        }
    }
}

/// A system run's reads of a tracked account's
/// service go through that account's login only after the host's machine
/// is checked through the control login, once for the run. On a host whose
/// recorded machine is unknown or the desk's own, or that answers with
/// another machine id than the recorded one or with the desk's own, nothing
/// is sent through the account's login, the tracked checks are unavailable,
/// and the item is not *updated*. On the recorded machine the control
/// login's read comes first, and the run is *updated*.
#[tokio::test]
async fn a_system_run_reads_no_tracked_account_before_the_machine_is_checked() {
    let own = std::fs::read_to_string("/etc/machine-id").expect("the desk's machine id");
    let own_sha = ud_store::desk_machine_id().expect("the desk's machine id");
    let cases: [(Option<&str>, Option<String>, Option<&str>); 5] = [
        (
            None,
            Some(OTHER_MACHINE_ID.to_owned()),
            Some("the desk cannot establish that the host is not its own machine"),
        ),
        (
            Some(own_sha.as_str()),
            Some(OTHER_MACHINE_ID.to_owned()),
            Some("the host is the desk's own machine"),
        ),
        (
            Some(OTHER_MACHINE),
            Some("fedcba9876543210fedcba9876543210".to_owned()),
            Some("no longer the one the desk recorded"),
        ),
        (
            Some(OTHER_MACHINE),
            Some(own.trim().to_owned()),
            Some("the host answers with the desk's own machine id"),
        ),
        (Some(OTHER_MACHINE), Some(OTHER_MACHINE_ID.to_owned()), None),
    ];
    for (recorded, answers, refused) in cases {
        let mut fx = fx();
        if let Some(m) = recorded {
            fx.f.store
                .record_host_machine("demo-remote", None, Some(m), t(0))
                .unwrap();
        }
        let user = ud_core::system::Tracked {
            record_id: "demo-user".into(),
            packages: Vec::new(),
            unit: Some("demo-user.service".into()),
            process: None,
            http: Some(ud_core::system::TrackedHttp {
                port: 8080,
                path: "/health".into(),
                statuses: vec![200],
                body_contains: None,
            }),
            compose: None,
            account: Some("alice".into()),
        };
        start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), user]);
        {
            let mut m = fx.model.lock().unwrap();
            m.machine_id = answers.clone();
            m.user_unit = ("active".into(), "running".into());
            m.user_ss =
                "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* users:((\"demo\",pid=4242,fd=3))\n".into();
            m.user_cgroups.insert(
                4242,
                "0::/user.slice/user-1001.slice/user@1001.service/app.slice/demo-user.service\n"
                    .into(),
            );
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let m = fx.model.lock().unwrap();
        let first_alice = m.sent_as.iter().position(|(user, _)| user == "alice");
        let reads: Vec<usize> = m
            .sent_as
            .iter()
            .enumerate()
            .filter(|(_, (user, argv))| {
                user == "update-desk" && argv == &["cat", "/etc/machine-id"]
            })
            .map(|(i, _)| i)
            .collect();
        assert!(reads.len() <= 1, "{:?}", m.sent_as);
        match refused {
            Some(why) => {
                assert_eq!(first_alice, None, "{answers:?}: {:?}", m.sent_as);
                assert_ne!(outcome, run::UPDATED, "{detail}");
                assert!(
                    detail.contains(&format!(
                        "tracked item demo-user (service): its status could not be read: {}",
                        commands::NEXT_REQUEST_WITHHELD
                    )),
                    "{detail}"
                );
                assert!(
                    detail.contains(&format!("tracked item demo-user (http): whether the unit demo-user.service of alice listens on port 8080 could not be read: {}", commands::NEXT_REQUEST_WITHHELD)),
                    "{detail}"
                );
                assert!(detail.contains(why), "{answers:?}: {detail}");
            }
            None => {
                assert_eq!(outcome, run::UPDATED, "{detail}");
                let first_alice = first_alice.expect("the account's login was used");
                assert_eq!(reads.len(), 1, "{:?}", m.sent_as);
                assert!(reads[0] < first_alice, "{:?}", m.sent_as);
            }
        }
    }
    // The tracked binding is lost while the account's `ss` is pending: no
    // control-group read follows, nor any other request through the
    // account's login, even once the machine id is current again (at the
    // health fetch that follows), the listener's evidence is unavailable,
    // and the item is not *updated*.
    for current_again in [false, true] {
        let mut fx = fx();
        fx.f.store
            .record_host_machine("demo-remote", None, Some(OTHER_MACHINE), t(0))
            .unwrap();
        let user = ud_core::system::Tracked {
            record_id: "demo-user".into(),
            packages: Vec::new(),
            unit: Some("demo-user.service".into()),
            process: None,
            http: Some(ud_core::system::TrackedHttp {
                port: 8080,
                path: "/health".into(),
                statuses: vec![200],
                body_contains: None,
            }),
            compose: None,
            account: Some("alice".into()),
        };
        start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), user]);
        {
            let mut m = fx.model.lock().unwrap();
            m.machine_id = Some(OTHER_MACHINE_ID.to_owned());
            m.store_path = Some(fx.f.dir.path().join("desk.db"));
            m.invalidate_on = Some(("alice".into(), "-Htlnp".into()));
            m.current_again_on_http = current_again;
            m.user_unit = ("active".into(), "running".into());
            m.user_ss =
                "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* users:((\"demo\",pid=4242,fd=3))\n".into();
            m.user_cgroups.insert(
                4242,
                "0::/user.slice/user-1001.slice/user@1001.service/app.slice/demo-user.service\n"
                    .into(),
            );
        }
        let mut driver = ud_exec::driver::DeskDriver::new();
        let r = run_i2(&fx, &mut driver).await;
        let (outcome, detail) = ended(&r);
        let m = fx.model.lock().unwrap();
        let from = m.invalidated_at.expect("the binding was lost during `ss`") + 1;
        let later: Vec<&Vec<String>> = m.sent_as[from..]
            .iter()
            .filter(|(user, _)| user == "alice")
            .map(|(_, argv)| argv)
            .collect();
        assert!(later.is_empty(), "{later:?}");
        assert_ne!(outcome, run::UPDATED, "{detail}");
        let http = "tracked item demo-user (http): whether the unit demo-user.service of alice \
                    listens on port 8080 could not be read: ";
        assert!(
            (detail.contains(&format!(
                "{http}the read through the account's login is not used"
            )) || detail.contains(&format!("{http}{}", commands::NEXT_REQUEST_WITHHELD)))
                && detail.contains(run::MACHINE_MOVED),
            "{detail}"
        );
        if current_again {
            assert!(
                !m.current_again_on_http,
                "the health fetch made it current again"
            );
        }
    }
    // A tracked account's service alone, with no listener and no
    // Compose: the binding is lost while the verification's state read is
    // pending (the backup's check read it first), the last answer through
    // the account's login the verification uses. That answer is not used,
    // nothing more is sent through the account's login, the service's
    // evidence is unavailable, and the item is not *updated*.
    let mut fx = fx();
    fx.f.store
        .record_host_machine("demo-remote", None, Some(OTHER_MACHINE), t(0))
        .unwrap();
    let user = ud_core::system::Tracked {
        record_id: "demo-user".into(),
        packages: Vec::new(),
        unit: Some("demo-user.service".into()),
        process: None,
        http: None,
        compose: None,
        account: Some("alice".into()),
    };
    start_system_tracking(&mut fx, &[], vec![tracked_agent(&["demo-agent"]), user]);
    {
        let mut m = fx.model.lock().unwrap();
        m.machine_id = Some(OTHER_MACHINE_ID.to_owned());
        m.store_path = Some(fx.f.dir.path().join("desk.db"));
        m.invalidate_on = Some(("alice".into(), "--property=ActiveState,SubState".into()));
        m.invalidate_skip = 1;
        m.user_unit = ("active".into(), "running".into());
    }
    let mut driver = ud_exec::driver::DeskDriver::new();
    let r = run_i2(&fx, &mut driver).await;
    let (outcome, detail) = ended(&r);
    let m = fx.model.lock().unwrap();
    let from = m
        .invalidated_at
        .expect("the binding was lost during the service's state read")
        + 1;
    let later: Vec<&Vec<String>> = m.sent_as[from..]
        .iter()
        .filter(|(user, _)| user == "alice")
        .map(|(_, argv)| argv)
        .collect();
    assert!(later.is_empty(), "{later:?}");
    assert_ne!(outcome, run::UPDATED, "{detail}");
    assert!(
        detail.contains("tracked item demo-user (service): its status could not be read")
            && detail.contains(run::MACHINE_MOVED),
        "{detail}"
    );
}
