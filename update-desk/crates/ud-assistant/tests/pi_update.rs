//! Pi performs an item (PLAN Task 28 Part C; DESIGN 14.4 item 3, 14.5,
//! 14.9): the run state machine of Part B, over its fake host, with
//! `PiDriver` as the driver. Pi is `fake_pi` in the update launch mode,
//! playing a script of the model's tool calls over the launch's tool
//! socket (`FAKE_PI_SCRIPT`), as the M8 test rule asks: these run where
//! the real Pi does not, and `real_pi.rs`'s ignored update tests prove the
//! extension's path to the same socket. Everything here is synthetic.

#![allow(dead_code, unused_imports)]

#[path = "../../ud-store/tests/common/mod.rs"]
mod store_common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use store_common::{
    CLICK_FP, ClickFixture, card_run, click_fixture, click_local_enrolment, click_remote_enrolment,
    click_wrapper, fetched, open_with_catalog, read, t, v2_card,
};
use ud_adapters::health::HttpAnswer;
use ud_adapters::root::{RunMessage, RunSigner, Scope, SignError, Signed, sign_run_message};
use ud_adapters::transport::{CmdOutput, FakeTransport, FixedEnv, TransportError};
use ud_assistant::launch::LaunchPaths;
use ud_assistant::rpc::RpcOptions;
use ud_assistant::startup::StartupOptions;
use ud_assistant::update_driver::{PiDriver, PiUpdateConfig};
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
use ud_store::{ConfigRevision, RunClaim, RunStart, Store, StoreError, StoredCredential};

include!("../../ud-exec/tests/run_host/fixture.rs");

// ---------------------------------------------------------------------------
// Pi: `fake_pi` as `<tmp>/bin/pi`, its settings in `bin/fake_pi.env`,
// since the launch clears its environment.

struct Pi {
    dir: tempfile::TempDir,
}

impl Pi {
    /// A fake Pi playing `script` (`{"<item>": [<run>, …]}`).
    fn new(script: Value) -> Pi {
        Pi::with_env(script, &[])
    }

    /// [`Pi::new`], with more `FAKE_PI_*` settings.
    fn with_env(script: Value, extra: &[(&str, &str)]) -> Pi {
        let dir = store_common::private_tempdir();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake_pi"), bin.join("pi")).unwrap();
        let script_path = dir.path().join("script.json");
        std::fs::write(&script_path, script.to_string()).unwrap();
        std::fs::write(
            bin.join("fake_pi.env"),
            format!(
                "FAKE_PI_LOG={}\nFAKE_PI_SCRIPT={}\n{}",
                dir.path().join("fake.log").display(),
                script_path.display(),
                extra
                    .iter()
                    .map(|(k, v)| format!("{k}={v}\n"))
                    .collect::<String>()
            ),
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("state")).unwrap();
        Pi { dir }
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn driver(&self) -> PiDriver {
        self.driver_with(Arc::new(Redactor::new(Arc::new(
            ud_core::clock::SystemClock,
        ))))
    }

    /// [`Pi::driver`] with `redactor` (the desk's saved keys) at its tool
    /// socket.
    fn driver_with(&self, redactor: Arc<Redactor>) -> PiDriver {
        let mut b = [0u8; 12];
        getrandom::fill(&mut b).unwrap();
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        PiDriver::new(PiUpdateConfig {
            rev: rev(),
            catalog: ud_assistant::providers::catalog().clone(),
            paths: LaunchPaths {
                state_dir: self.state(),
                pi: self.dir.path().join("bin/pi"),
                node_dir: Some("/opt/node-test/bin".into()),
                extension: "/opt/update-desk/assistant/pi-extension/index.ts".into(),
            },
            key: ud_secrets::normalize_key_input(&format!("ud-test-update-{hex}")).unwrap(),
            redactor,
            rpc: RpcOptions {
                term_after: Duration::from_millis(400),
                kill_after: Duration::from_millis(400),
                ..RpcOptions::default()
            },
            startup: StartupOptions::default(),
        })
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("fake.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Each call the fake made: its id, the HTTP status, and the answer.
    fn calls(&self) -> Vec<(String, u16, Value)> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("call "))
            .map(|l| {
                let (id, rest) = l.split_once(' ').unwrap();
                let status: u16 = rest.split(' ').nth(1).unwrap().parse().unwrap();
                let body = rest
                    .find('{')
                    .map(|i| serde_json::from_str(&rest[i..]).unwrap())
                    .unwrap_or(Value::Null);
                (id.to_owned(), status, body)
            })
            .collect()
    }

    fn answer(&self, id: &str) -> (u16, Value) {
        let (_, s, b) = self
            .calls()
            .into_iter()
            .find(|c| c.0 == id)
            .unwrap_or_else(|| panic!("no call {id}: {:?}", self.log()));
        (s, b)
    }

    /// The prompts Pi was sent, in order.
    fn prompts(&self) -> Vec<String> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("in "))
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|r| r["type"] == "prompt")
            .map(|r| r["message"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The runs the fake played: `<item> <n>`.
    fn runs(&self) -> Vec<String> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("run "))
            .map(str::to_owned)
            .collect()
    }

    /// The `start` records: one per launch.
    fn starts(&self) -> Vec<Value> {
        self.log()
            .iter()
            .filter_map(|l| l.strip_prefix("start "))
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// No launch directory or socket is left.
    fn assert_torn_down(&self) {
        for d in ["pi-launch", "run"] {
            let left: Vec<_> = std::fs::read_dir(self.state().join(d))
                .map(|r| r.map(|e| e.unwrap().path()).collect())
                .unwrap_or_default();
            assert!(left.is_empty(), "{d}: {left:?}");
        }
    }
}

fn rev() -> ConfigRevision {
    use ud_secrets::ops::SlotRef;
    use ud_secrets::{SecretBackend, SlotId, StoreId};
    ConfigRevision {
        rev: 1,
        provider_id: "openai-compatible".into(),
        base_url: Some("http://127.0.0.1:9/v1".into()),
        origin: "http://127.0.0.1:9".into(),
        model: "test-model".into(),
        credential: Some(StoredCredential {
            credential_id: "cred-test".into(),
            version: 1,
            slot: SlotRef {
                slot: SlotId::new().unwrap(),
                backend: SecretBackend::Memory,
                store: StoreId::parse("store-test").unwrap(),
            },
            hint: None,
            saved_at: chrono::Utc::now(),
            bound_provider: "openai-compatible".into(),
            bound_origin: "http://127.0.0.1:9".into(),
        }),
        created_at: chrono::Utc::now(),
    }
}

// The model's calls, as the script gives them.

fn host_run(id: &str, item: &str, command: &str) -> Value {
    json!({ "tool": "ud_host_run", "id": id, "args": { "item": item, "command": command } })
}

fn root(id: &str, item: &str, verb: &str, args: &[&str]) -> Value {
    json!({ "tool": "ud_root", "id": id, "args": { "item": item, "verb": verb, "args": args } })
}

fn upgrade(id: &str, item: &str) -> Value {
    json!({ "tool": "ud_root", "id": id, "args": {
        "item": item, "verb": "apt-upgrade", "args": ["demo-agent"],
        "effects": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }],
    } })
}

fn report(id: &str, item: &str, outcome: &str, summary: &str) -> Value {
    json!({ "tool": "ud_item_report", "id": id,
            "args": { "item": item, "outcome": outcome, "summary": summary } })
}

/// Pi's usual update: plan, upgrade, report.
fn pi_upgrades(item: &str, n: &str) -> Value {
    json!([
        root(&format!("{n}-plan"), item, "apt-plan", &["demo-agent"]),
        upgrade(&format!("{n}-up"), item),
        report(&format!("{n}-rep"), item, "updated", "upgraded demo-agent"),
    ])
}

/// The record's final `report` row.
fn final_report(fx: &Fx, run_id: &str) -> Value {
    steps_of(fx, run_id)
        .into_iter()
        .rev()
        .find(|(k, _)| k == "report")
        .map(|(_, v)| v)
        .unwrap()
}

/// What Pi claimed in each driver step, in order (`update`, then each
/// `fix`), from the steps' `ended` records.
fn claims(fx: &Fx, run_id: &str) -> Vec<(String, String)> {
    steps_of(fx, run_id)
        .into_iter()
        .filter(|(k, v)| (k == "update" || k == "fix") && v["phase"] == "ended")
        .map(|(k, v)| (k, v["report"]["outcome"].as_str().unwrap().to_owned()))
        .collect()
}

fn ledger_calls(fx: &Fx, run_id: &str) -> Vec<String> {
    fx.store()
        .run_commands(run_id)
        .unwrap()
        .into_iter()
        .map(|c| c.tool_call_id)
        .collect()
}

/// A batch `pb-3` of `i2` and `i3` (`demo-agent` and `demo-tool`, both on
/// `demo-remote`, with `demo-agent`'s card sections, as Part B's
/// three-item test runs them), run through `run_batch` with `driver`.
async fn two_on_one_host(fx: &Fx, driver: &mut PiDriver) -> Vec<(String, BatchEntry)> {
    let snap = ud_core::click::ClickSnapshot {
        batch_id: "pb-3".into(),
        click_id: "click-pb-3".into(),
        created_at: t(10),
        items: vec![fx.items[1].clone(), item_i3(fx)],
    };
    fx.store().insert_click_snapshot(&snap).unwrap();
    let reads = Reads(fx.model.clone());
    let i3 = item_i3(fx);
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
    batch(fx, "pb-3", &entries, driver).await
}

// ---------------------------------------------------------------------------
// The PLAN's `pi` tests.

/// Pi updates the item and reports it; the desk verifies it and only then
/// is it *updated*. A Pi that claims success without changing anything
/// is not believed: the desk's verification fails, and the item is
/// restored whatever Pi reported.
#[tokio::test]
async fn update_success_verified_by_desk_not_by_report() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let pi = Pi::new(json!({ "i2": [pi_upgrades("i2", "u")] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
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
            "deb-installed",
            // The successful update's backup kept.
            "backup-keep"
        ]
    );
    // Pi's calls reached the ledger under its own tool-call ids, between
    // the desk's backup and its checks (review P226: the version's root
    // read, then the unit's status).
    assert_eq!(
        ledger_calls(&fx, RUN),
        vec![
            "desk:pre-backup:1",
            "desk:backup:2",
            "u-plan",
            "u-up",
            "desk:installed:3",
            "desk:health:4",
            "desk:baseline:5",
            "desk:backup-keep:6"
        ]
    );
    let (status, body) = pi.answer("u-up");
    assert_eq!((status, body["status"].as_str()), (200, Some("finished")));
    assert_eq!(body["state"], "ended");
    assert!(
        body["output"]
            .as_str()
            .unwrap()
            .starts_with("<untrusted_source origin=\"root wrapper\">")
    );
    assert_eq!(pi.answer("u-rep").1["status"], "recorded");
    // One prompt: the update procedure, with the item and its card.
    let prompts = pi.prompts();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].starts_with("Item: i2\nHost: demo-remote\n"));
    assert!(prompts[0].contains("Target: 1.3.0 or newer"));
    assert!(prompts[0].contains("The desk has backed it up."));
    assert!(prompts[0].contains("[update]"), "the card: {}", prompts[0]);
    assert_eq!(claims(&fx, RUN), vec![("update".into(), "updated".into())]);
    assert_eq!(driver.launches(), 1);
    // The launch is the update mode's: its own tools, and torn down.
    let start = &pi.starts()[0];
    assert_eq!(start["env"]["UD_TOOL_MODE"], "update");
    assert!(pi.log().contains(&"handshake HTTP/1.1 200 OK".to_owned()));
    pi.assert_torn_down();

    // Pi claims success but changes nothing.
    let fx = crate::fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        [host_run("v", "i2", "demo-agent --version"), report("r", "i2", "updated", "all done")],
        [report("f1", "i2", "fixed", "looked again")],
        [report("f2", "i2", "fixed", "looked again")],
        [report("f3", "i2", "fixed", "looked again")],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{r:?}");
    assert!(detail.contains("verification failed"), "{detail}");
    // The record keeps Pi's claims beside the desk's outcome.
    assert_eq!(
        claims(&fx, RUN),
        vec![
            ("update".into(), "updated".into()),
            ("fix".into(), "fixed".into()),
            ("fix".into(), "fixed".into()),
            ("fix".into(), "fixed".into()),
        ]
    );
    let rep = final_report(&fx, RUN);
    assert_eq!(rep["outcome"], run::FAILED_RESTORED);
    assert_eq!(rep["steps"]["update"]["outcome"], "updated");
    let run = fx.store().run(RUN).unwrap().unwrap();
    assert_eq!(run.outcome.as_deref(), Some(run::FAILED_RESTORED));
    pi.assert_torn_down();
}

/// The health check fails after the update; Pi's first fix attempt gets
/// the failure and the step before's calls, restarts the unit through the
/// wrapper, and the desk's verification then passes.
#[tokio::test]
async fn failed_health_then_fix_succeeds() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model.lock().unwrap().unit = ("inactive".into(), "dead".into());
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        pi_upgrades("i2", "u"),
        [
            host_run("f-log", "i2", "journalctl -u demo-agent -n 20"),
            root("f-start", "i2", "service", &["start", "demo-agent.service"]),
            report("f-rep", "i2", "fixed", "started the unit"),
        ],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(
        claims(&fx, RUN),
        vec![
            ("update".into(), "updated".into()),
            ("fix".into(), "fixed".into())
        ]
    );
    // The fix prompt: the failure, the attempt, and the update's calls.
    let prompts = pi.prompts();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let fix = &prompts[1];
    assert!(fix.starts_with("Item: i2\n"), "{fix}");
    assert!(fix.contains("Fix attempt 1 of 3"), "{fix}");
    assert!(fix.contains("unit"), "the failed check: {fix}");
    assert!(fix.contains("root `apt-upgrade demo-agent`"), "{fix}");
    // The same conversation has the item and its card already: the fix
    // prompt does not repeat them (review P215-C5).
    assert!(
        !fix.contains("The card:") && !fix.contains("new conversation"),
        "{fix}"
    );
    assert_eq!(pi.answer("f-start").1["status"], "finished");
    assert_eq!(pi.runs(), vec!["i2 0", "i2 1"]);
    // One conversation for the item's steps.
    assert_eq!(driver.launches(), 1);
    pi.assert_torn_down();
}

/// Three fix attempts that do not help: the desk restores the item, and
/// its report keeps every step and Pi's claims.
#[tokio::test]
async fn three_failed_fixes_restore_and_report() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model.lock().unwrap().unit = ("inactive".into(), "dead".into());
    fx.start();
    let fix = |n: &str| {
        json!([
            host_run(&format!("{n}-log"), "i2", "journalctl -u demo-agent -n 20"),
            report(
                &format!("{n}-rep"),
                "i2",
                "failed",
                "the unit does not start"
            ),
        ])
    };
    let pi = Pi::new(json!({ "i2": [pi_upgrades("i2", "u"), fix("f1"), fix("f2"), fix("f3")] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (outcome, detail) = ended(&r);
    assert_eq!(outcome, run::FAILED_RESTORED, "{r:?}");
    assert!(detail.contains("restored and confirmed"), "{detail}");
    assert!(!r.host_unknown);
    let prompts = pi.prompts();
    assert_eq!(prompts.len(), 4, "{prompts:?}");
    for (n, p) in prompts[1..].iter().enumerate() {
        assert!(p.contains(&format!("Fix attempt {} of 3", n + 1)), "{p}");
    }
    // The second attempt is told of the first's calls.
    assert!(
        prompts[2].contains("journalctl -u demo-agent -n 20"),
        "{}",
        prompts[2]
    );
    assert_eq!(pi.runs(), vec!["i2 0", "i2 1", "i2 2", "i2 3"]);
    assert!(fx.verb_names().contains(&"restore apt".to_owned()));
    let rep = final_report(&fx, RUN);
    assert_eq!(rep["outcome"], run::FAILED_RESTORED);
    assert_eq!(rep["steps"]["update"]["outcome"], "updated");
    assert_eq!(rep["steps"]["fixes"].as_array().unwrap().len(), 3);
    assert_eq!(rep["steps"]["fixes"][2]["outcome"], "failed");
    assert!(holds(&fx).is_empty(), "the lock was released");
    pi.assert_torn_down();
}

/// A restore that fails ends the item *failed, not restored*, its lock
/// quarantined, and the host's next item is skipped without Pi being
/// launched for it. (Review P328: Pi upgrades first, so the restore has a
/// package change to undo; with none, nothing is restored and nothing can
/// fail.)
#[tokio::test]
async fn restore_failure_quarantines_and_skips_host() {
    let mut fx = fx_with(three_items());
    with_health(&mut fx);
    {
        let mut m = fx.model.lock().unwrap();
        m.restore_apt_refusal = Some("restore_unverified");
        m.redirect_when_changed = true;
    }
    let pi = Pi::new(json!({
        "i2": [[
            root("u-plan", "i2", "apt-plan", &["demo-agent"]),
            upgrade("u-up", "i2"),
            report("r", "i2", "failed", "no"),
        ]],
        "i3": [pi_upgrades("i3", "x")],
    }));
    let mut driver = pi.driver();
    let out = two_on_one_host(&fx, &mut driver).await;
    driver.finish().await;
    assert_eq!(out.len(), 2, "{out:?}");
    let first = ran(&out[0].1);
    assert_eq!(ended(first).0, run::FAILED_NOT_RESTORED, "{first:?}");
    // The packages' route: the wrapper's refusal, named.
    assert!(
        ended(first)
            .1
            .contains("not restored: the packages were not restored: refused: restore_unverified"),
        "{first:?}"
    );
    assert!(first.host_unknown);
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert_eq!(out[1].0, "i3");
    assert!(matches!(&out[1].1, BatchEntry::Skipped { .. }), "{out:?}");
    // Pi was launched for i2 only, and never asked about i3.
    assert_eq!(driver.launches(), 1);
    assert!(
        pi.runs().iter().all(|r| r.starts_with("i2 ")),
        "{:?}",
        pi.runs()
    );
    assert!(!pi.prompts().iter().any(|p| p.starts_with("Item: i3")));
    pi.assert_torn_down();
}

/// One item fails and is restored; the batch goes on to the host's next
/// item, which Pi updates in a launch of its own.
#[tokio::test]
async fn one_failed_item_others_continue() {
    let fx = fx_with(three_items());
    let pi = Pi::new(json!({
        "i2": [[host_run("v", "i2", "demo-agent --version"), report("r", "i2", "failed", "no")]],
        "i3": [pi_upgrades("i3", "x")],
    }));
    let mut driver = pi.driver();
    let out = two_on_one_host(&fx, &mut driver).await;
    driver.finish().await;
    assert_eq!(out.len(), 2, "{out:?}");
    let first = ran(&out[0].1);
    assert_eq!(ended(first).0, run::FAILED_RESTORED, "{first:?}");
    assert!(!first.host_unknown);
    let second = ran(&out[1].1);
    assert_eq!(out[1].0, "i3");
    assert_eq!(ended(second).0, run::UPDATED, "{second:?}");
    // A fresh launch for each item: no item sees another's conversation.
    assert_eq!(driver.launches(), 2);
    assert_eq!(pi.starts().len(), 2);
    let prompts = pi.prompts();
    assert!(prompts.iter().any(|p| p.starts_with("Item: i3\n")));
    assert_eq!(
        ledger_calls(&fx, &second.run_id)
            .into_iter()
            .filter(|c| !c.starts_with("desk:"))
            .collect::<Vec<_>>(),
        vec!["x-plan", "x-up"]
    );
    assert!(holds(&fx).is_empty(), "both locks released");
    pi.assert_torn_down();
}

/// `sudo` (and the like) in `ud_host_run` is answered *use `ud_root`*;
/// nothing reaches the host; the call is in the step's record; Pi then
/// updates through `ud_root`.
#[tokio::test]
async fn sudo_in_host_run_answered_use_ud_root() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [[
        host_run("s1", "i2", "sudo apt-get install -y demo-agent"),
        host_run("s2", "i2", "env DEBIAN_FRONTEND=noninteractive sudo -n apt-get upgrade"),
        host_run("s3", "i2", "sh -c 'doas apt-get upgrade'"),
        root("p", "i2", "apt-plan", &["demo-agent"]),
        upgrade("up", "i2"),
        report("rep", "i2", "updated", "through ud_root"),
    ]] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    for id in ["s1", "s2", "s3"] {
        let (status, body) = pi.answer(id);
        assert_eq!((status, body["status"].as_str()), (200, Some("refused")));
        assert!(
            body["reason"].as_str().unwrap().contains("use `ud_root`"),
            "{body}"
        );
    }
    assert!(
        fx.model.lock().unwrap().host_commands.is_empty(),
        "nothing reached the host as the account"
    );
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    // The refusals are in the update step's record; the ledger has only
    // what ran.
    let update = steps_of(&fx, RUN)
        .into_iter()
        .find(|(k, v)| k == "update" && v["phase"] == "ended")
        .unwrap()
        .1;
    let recorded: Vec<&str> = update["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["tool_call_id"].as_str().unwrap())
        .collect();
    assert_eq!(recorded, vec!["s1", "s2", "s3", "p", "up"]);
    assert!(
        update["calls"][0]["answer"]
            .as_str()
            .unwrap()
            .starts_with("refused: `ud_host_run` runs as the item's account")
    );
    assert_eq!(
        ledger_calls(&fx, RUN),
        vec![
            "desk:backup:1",
            "p",
            "up",
            "desk:installed:2",
            "desk:baseline:3",
            "desk:backup-keep:4"
        ]
    );
    pi.assert_torn_down();
}

/// A reboot or a removal needs a new approval, which is not available yet:
/// both are answered *not available*, nothing is sent, Pi is not prompted
/// for fixes once it needed one, and the item goes on to the restore
/// (the desk's verification still decides).
#[tokio::test]
async fn reboot_or_removal_not_available_item_goes_on_to_restore() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        [
            host_run("rb", "i2", "systemctl reboot"),
            host_run("rm", "i2", "apt-get remove -y demo-old"),
            root("rr", "i2", "reboot", &[]),
            root("ar", "i2", "apt-remove", &["demo-old"]),
            report("rep", "i2", "needs_approval", "the update needs a reboot"),
        ],
        [report("never", "i2", "fixed", "a fix prompt was not expected")],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    for id in ["rb", "rm", "rr", "ar"] {
        let (status, body) = pi.answer(id);
        assert_eq!((status, body["status"].as_str()), (200, Some("refused")));
        assert!(
            body["reason"].as_str().unwrap().contains("not available"),
            "{id}: {body}"
        );
    }
    assert!(fx.model.lock().unwrap().host_commands.is_empty());
    assert!(
        !fx.verbs()
            .iter()
            .any(|v| v.starts_with("reboot") || v.starts_with("apt-remove"))
    );
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    // One prompt: the fix attempts did not ask Pi again.
    assert_eq!(pi.runs(), vec!["i2 0"]);
    let c = claims(&fx, RUN);
    assert_eq!(c.len(), 4, "{c:?}");
    assert!(
        c[1..]
            .iter()
            .all(|(k, o)| k == "fix" && o == "needs_approval")
    );
    pi.assert_torn_down();
}

/// Review P215-C4: Pi follows the procedure exactly. It finds that the
/// item needs a reboot, does not try one, and reports `needs_approval`.
/// That report alone stops the fix prompts. It allows nothing: the desk's
/// verification fails, and the item is restored.
#[tokio::test]
async fn needs_approval_report_alone_stops_the_fix_prompts() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model.lock().unwrap().unit = ("inactive".into(), "dead".into());
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        [
            root("p", "i2", "apt-plan", &["demo-agent"]),
            upgrade("up", "i2"),
            host_run("v", "i2", "demo-agent --version"),
            report("rep", "i2", "needs_approval", "the new version needs a reboot"),
        ],
        [report("never", "i2", "fixed", "a fix prompt was not expected")],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    // Only harmless calls, each answered as usual; no approval was asked.
    for id in ["p", "up", "v"] {
        assert_eq!(pi.answer(id).1["status"], "finished", "{id}");
    }
    assert!(
        !fx.verbs()
            .iter()
            .any(|v| v.starts_with("reboot") || v.starts_with("apt-remove"))
    );
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert!(fx.verb_names().contains(&"restore apt".to_owned()));
    // One prompt: the fix attempts did not ask Pi again.
    assert_eq!(pi.runs(), vec!["i2 0"]);
    assert_eq!(pi.prompts().len(), 1);
    assert_eq!(
        claims(&fx, RUN),
        vec![
            ("update".into(), "needs_approval".into()),
            ("fix".into(), "needs_approval".into()),
            ("fix".into(), "needs_approval".into()),
            ("fix".into(), "needs_approval".into()),
        ]
    );
    pi.assert_torn_down();
}

/// Review P215-C4: the wrapper refuses Pi's ordinary `apt-upgrade` with a
/// typed removal refusal. Pi reports the item `failed`, not
/// `needs_approval`; the refusal alone stops the fix prompts. Nothing
/// changed, so the desk's verification fails and the item goes on to the
/// restore.
#[tokio::test]
async fn wrapper_removal_refusal_stops_the_fix_prompts() {
    let fx = fx();
    fx.model
        .lock()
        .unwrap()
        .refuse_verbs
        .insert("apt-upgrade".into(), "apt_removal");
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        [
            root("p", "i2", "apt-plan", &["demo-agent"]),
            upgrade("up", "i2"),
            report("rep", "i2", "failed", "the upgrade was refused"),
        ],
        [report("never", "i2", "fixed", "a fix prompt was not expected")],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (status, up) = pi.answer("up");
    assert_eq!((status, up["status"].as_str()), (200, Some("finished")));
    assert_eq!(up["outcome"]["refused"]["code"], "apt_removal", "{up}");
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(pi.runs(), vec!["i2 0"]);
    let c = claims(&fx, RUN);
    assert_eq!(c[0], ("update".into(), "failed".into()));
    assert_eq!(c.len(), 4, "{c:?}");
    assert!(
        c[1..]
            .iter()
            .all(|(k, o)| k == "fix" && o == "needs_approval")
    );
    let fixes = steps_of(&fx, RUN)
        .into_iter()
        .filter(|(k, v)| k == "fix" && v["phase"] == "ended")
        .map(|(_, v)| v["report"]["summary"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(fixes.iter().all(|f| f.contains("apt_removal")), "{fixes:?}");
    pi.assert_torn_down();
}

/// Review P285-C1, the consumer's half: the wrapper refuses Pi's `service
/// restart` of the health unit with `unit_reboot_action`, the code it
/// gives a unit whose action can reboot or stop the host (the producer's
/// half: `root_ns.rs`'s
/// `service_refuses_every_reboot_or_shutdown_action_for_the_owners_approval`,
/// against the same `ud_root_proto::reply::APPROVAL_REFUSALS`). The refusal
/// alone stops the fix prompts: every fix records `needs_approval`, Pi is
/// launched once, and the item goes on to the restore.
#[tokio::test]
async fn wrapper_reboot_action_refusal_of_a_service_stops_the_fix_prompts() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model
        .lock()
        .unwrap()
        .refuse_verbs
        .insert("service".into(), "unit_reboot_action");
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        [
            root("p", "i2", "apt-plan", &["demo-agent"]),
            upgrade("up", "i2"),
            root("svc", "i2", "service", &["restart", "demo-agent.service"]),
            report("rep", "i2", "failed", "the restart was refused"),
        ],
        [report("never", "i2", "fixed", "a fix prompt was not expected")],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (status, svc) = pi.answer("svc");
    assert_eq!((status, svc["status"].as_str()), (200, Some("finished")));
    assert_eq!(
        svc["outcome"]["refused"]["code"], "unit_reboot_action",
        "{svc}"
    );
    assert_eq!(pi.runs(), vec!["i2 0"], "no fix prompt");
    let c = claims(&fx, RUN);
    assert_eq!(c[0], ("update".into(), "failed".into()));
    assert_eq!(c.len(), 4, "{c:?}");
    assert!(
        c[1..]
            .iter()
            .all(|(k, o)| k == "fix" && o == "needs_approval"),
        "{c:?}"
    );
    let fixes = steps_of(&fx, RUN)
        .into_iter()
        .filter(|(k, v)| k == "fix" && v["phase"] == "ended")
        .map(|(_, v)| v["report"]["summary"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(
        fixes.iter().all(|f| f.contains("unit_reboot_action")),
        "{fixes:?}"
    );
    assert!(
        fx.verbs()
            .iter()
            .any(|v| v == "service restart demo-agent.service"),
        "{:?}",
        fx.verbs()
    );
    assert!(ended(&r).0.starts_with("failed"), "{r:?}");
    pi.assert_torn_down();
}

/// The item `i2` with a health unit, its fake wrapper refusing `verb` in
/// its unit with `code`, Pi asking for that verb (`call`) after its plan
/// and then reporting `failed`, three fix conversations scripted after it:
/// the run, Pi's launches and the item's claims.
async fn refused_then_fixed(
    verb: &str,
    code: &'static str,
    call: Value,
) -> (run::ItemRun, Vec<String>, Vec<(String, String)>) {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model
        .lock()
        .unwrap()
        .refuse_verbs
        .insert(verb.into(), code);
    fx.start();
    let fix = |n: &str| [report(n, "i2", "failed", "the fix did not help")];
    let pi = Pi::new(json!({ "i2": [
        [
            root("p", "i2", "apt-plan", &["demo-agent"]),
            call,
            report("rep", "i2", "failed", "the request was refused"),
        ],
        fix("f1"),
        fix("f2"),
        fix("f3"),
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (status, a) = pi.answer("call");
    assert_eq!(
        (status, a["status"].as_str()),
        (200, Some("finished")),
        "{a}"
    );
    assert_eq!(a["outcome"]["refused"]["code"], code, "{a}");
    let runs = pi.runs();
    pi.assert_torn_down();
    (r, runs, claims(&fx, RUN))
}

/// Review P286-C1, the consumer's half: each refusal the wrapper gives for
/// a reboot or shutdown route on the apt verbs (an action or a reboot
/// target outside the affected set, at any depth, or in the live check's
/// dependencies) and on `service` (another queued job's timeout action)
/// stops the fix prompts: Pi is launched once, every fix `needs_approval`.
/// The producers' halves are `root_ns.rs`'s
/// `dependency_on_unsafe_unit_outside_the_set_refused`, the live case of
/// `quoted_escaped_unit_names_read_like_bare_ones` and
/// `service_pending_ordering_only_timeout_refuses_before_mutation`, against
/// the same `ud_root_proto::reply::APPROVAL_REFUSALS`.
#[tokio::test]
async fn reboot_refusals_of_apt_verbs_and_queued_jobs_stop_the_fix_prompts() {
    let service = |id: &str| root(id, "i2", "service", &["restart", "demo-agent.service"]);
    let upgraded = upgrade("call", "i2");
    for (verb, code, call) in [
        ("apt-upgrade", "unit_reboot_action", upgraded.clone()),
        ("apt-upgrade", "unit_reboot_dependency", upgraded),
        ("service", "unit_queued_job_unsafe", service("call")),
    ] {
        let (r, runs, c) = refused_then_fixed(verb, code, call).await;
        assert_eq!(runs, vec!["i2 0"], "{code}: no fix prompt");
        assert_eq!(c.len(), 4, "{code}: {c:?}");
        assert!(
            c[1..]
                .iter()
                .all(|(k, o)| k == "fix" && o == "needs_approval"),
            "{code}: {c:?}"
        );
        assert!(ended(&r).0.starts_with("failed"), "{code}: {r:?}");
    }
}

/// Review P286-C1: a refusal that is not about a reboot or a shutdown, the
/// `service` verb's hook job mode (`unit_unsafe_dependency`), is left to
/// Pi's fixes: each of the three fix attempts prompts Pi again.
#[tokio::test]
async fn a_hook_mode_refusal_still_gets_the_ordinary_fix_attempts() {
    let call = root("call", "i2", "service", &["restart", "demo-agent.service"]);
    let (r, runs, c) = refused_then_fixed("service", "unit_unsafe_dependency", call).await;
    assert_eq!(runs, vec!["i2 0", "i2 1", "i2 2", "i2 3"]);
    assert_eq!(
        c,
        vec![
            ("update".into(), "failed".into()),
            ("fix".into(), "failed".into()),
            ("fix".into(), "failed".into()),
            ("fix".into(), "failed".into()),
        ]
    );
    assert!(ended(&r).0.starts_with("failed"), "{r:?}");
}

/// Review P215-C5: Pi stops by itself after the update step, so the first
/// fix attempt launches it again, in a new conversation. Its prompt then
/// carries the item's account, versions and card besides the fix; Pi
/// fixes the item through the wrapper and the desk verifies it.
#[tokio::test]
async fn fix_after_pi_restarted_gets_the_item_and_its_card() {
    let mut fx = fx();
    with_health(&mut fx);
    fx.model.lock().unwrap().unit = ("inactive".into(), "dead".into());
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        {
            "calls": [
                root("u-plan", "i2", "apt-plan", &["demo-agent"]),
                upgrade("u-up", "i2"),
                report("u-rep", "i2", "updated", "upgraded demo-agent"),
            ],
            "exit": true,
        },
        [
            root("f-start", "i2", "service", &["start", "demo-agent.service"]),
            report("f-rep", "i2", "fixed", "started the unit"),
        ],
    ] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert_eq!(driver.launches(), 2, "Pi was launched again for the fix");
    assert_eq!(pi.starts().len(), 2);
    assert!(pi.log().contains(&"exit i2 0".to_owned()));
    assert_eq!(pi.runs(), vec!["i2 0", "i2 1"]);
    let prompts = pi.prompts();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let fix = &prompts[1];
    assert!(fix.starts_with("Item: i2\nHost: demo-remote\n"), "{fix}");
    assert!(fix.contains("Fix attempt 1 of 3"), "{fix}");
    assert!(fix.contains("root `apt-upgrade demo-agent`"), "{fix}");
    // What the new conversation lacks: the item's context and its card,
    // as the update prompt gave them.
    assert!(fix.contains("new conversation"), "{fix}");
    let update = &prompts[0];
    for line in ["Account: ", "Installed: ", "Target: "] {
        let want = update
            .lines()
            .find(|l| l.starts_with(line))
            .unwrap_or_else(|| panic!("{line} in {update}"));
        assert!(fix.lines().any(|l| l == want), "{want} in {fix}");
    }
    let card = update.split_once("The card:\n").unwrap().1;
    assert!(card.contains("[update]"), "{card}");
    assert!(fix.ends_with(card), "{fix}");
    assert_eq!(pi.answer("f-start").1["status"], "finished");
    pi.assert_torn_down();
}

// ---------------------------------------------------------------------------
// Part A's paths, driven through the socket (the M8 test rule).

/// The ledger row is committed, with Pi's tool-call id, before the account
/// command is sent to the host.
#[tokio::test]
async fn socket_ledger_record_written_before_command_runs() {
    let fx = fx();
    fx.start();
    let path = fx.f.dir.path().join("desk.db");
    type Seen = Vec<Option<(String, String)>>;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let s = seen.clone();
    fx.model.lock().unwrap().on_host = Box::new(move |_, _| {
        let c = rusqlite::Connection::open(&path).unwrap();
        s.lock().unwrap().push(
            c.query_row(
                "SELECT tool_call_id, state FROM run_commands WHERE kind = 'host'
                 ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok(),
        );
        (0, "demo-agent 1.2.0\n".into())
    });
    let pi = Pi::new(json!({ "i2": [[
        host_run("h1", "i2", "demo-agent --version"),
        report("rep", "i2", "failed", "read only"),
    ]] }));
    let mut driver = pi.driver();
    try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(
        seen.lock().unwrap()[0],
        Some(("h1".into(), "running".into())),
        "the row was committed before the launcher was sent"
    );
    let (_, body) = pi.answer("h1");
    assert_eq!(body["status"], "finished");
    assert!(
        body["output"]
            .as_str()
            .unwrap()
            .contains("demo-agent 1.2.0")
    );
    pi.assert_torn_down();
}

/// A repeated tool-call id is answered from the ledger and never run
/// again; the same id with another command is refused.
#[tokio::test]
async fn socket_repeated_tool_call_id_not_rerun() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [[
        host_run("dup", "i2", "demo-agent --version"),
        host_run("dup", "i2", "demo-agent --version"),
        host_run("dup", "i2", "demo-agent --help"),
        report("rep", "i2", "failed", "read only"),
    ]] }));
    let mut driver = pi.driver();
    try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(
        fx.model.lock().unwrap().host_commands,
        vec!["demo-agent --version".to_owned()],
        "run once"
    );
    let answers: Vec<Value> = pi
        .calls()
        .into_iter()
        .filter(|c| c.0 == "dup")
        .map(|c| c.2)
        .collect();
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0]["status"], "finished");
    assert_eq!(answers[1]["status"], "finished");
    assert_eq!(answers[0]["command_id"], answers[1]["command_id"]);
    assert_eq!(answers[2]["status"], "refused", "{}", answers[2]);
    pi.assert_torn_down();
}

/// A call for another item, or a call to a verb outside the wrapper's, is
/// refused before the ledger; nothing is sent.
#[tokio::test]
async fn socket_call_for_another_item_or_verb_refused() {
    let fx = fx();
    fx.start();
    let key = fx.items[1].item_key.clone();
    let pi = Pi::new(json!({ "i2": [[
        host_run("other", "i1", "demo-agent --version"),
        root("bad", "i2", "apt-get", &["install", "demo-agent"]),
        root("own", "i2", "backup", &["apt", &key, "none", "demo-agent"]),
        root("rb", "i2", "reboot", &[]),
        report("rep", "i2", "failed", "nothing"),
    ]] }));
    let mut driver = pi.driver();
    try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    let (_, other) = pi.answer("other");
    assert_eq!(other["status"], "refused");
    assert!(other["reason"].as_str().unwrap().contains("item `i2` only"));
    assert_eq!(pi.answer("bad").1["status"], "invalid");
    let (_, own) = pi.answer("own");
    assert_eq!(own["status"], "refused");
    assert!(
        own["reason"]
            .as_str()
            .unwrap()
            .contains("the desk's own step")
    );
    assert_eq!(pi.answer("rb").1["status"], "refused");
    assert!(fx.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(
        ledger_calls(&fx, RUN)
            .into_iter()
            .filter(|c| !c.starts_with("desk:"))
            .count(),
        0
    );
    // PLAN Task 28 Part C2: the driver's own refusals (the call for
    // another item, the verb the wrapper does not have, the approval verb)
    // are in the update step's record beside the desk's, each refused,
    // none admitted.
    let update = steps_of(&fx, RUN)
        .into_iter()
        .find(|(k, v)| k == "update" && v["phase"] == "ended")
        .map(|(_, v)| v)
        .unwrap();
    let kept: Vec<(String, String, String)> = update["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["tool_call_id"].as_str().unwrap().to_owned(),
                c["tool"].as_str().unwrap().to_owned(),
                c["request"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    for (id, tool, request) in [
        ("other", "host", "demo-agent --version"),
        ("bad", "root", "apt-get install demo-agent"),
        ("own", "root", "backup"),
        ("rb", "root", "reboot"),
    ] {
        let c = kept
            .iter()
            .find(|c| c.0 == id)
            .unwrap_or_else(|| panic!("{id} not kept: {kept:?}"));
        assert_eq!(c.1, tool, "{id}");
        assert!(c.2.starts_with(request), "{id}: {c:?}");
    }
    for c in update["calls"].as_array().unwrap() {
        assert!(
            c["answer"].as_str().unwrap().starts_with("refused: "),
            "{c}"
        );
    }
    pi.assert_torn_down();
}

/// Review P215-C1: a tool-call id holding one of the desk's saved keys
/// is refused at the socket, whatever its arguments, so the key reaches
/// neither the ledger nor the step's record, nor the store at all.
#[tokio::test]
async fn socket_saved_key_in_a_tool_call_id_reaches_no_record() {
    let fx = fx();
    fx.start();
    let ids = [
        format!("call-{SECRET}"),
        SECRET.to_owned(),
        format!("rep-{SECRET}"),
    ];
    let pi = Pi::new(json!({ "i2": [[
        host_run(&ids[0], "i2", "demo-agent --version"),
        root(&ids[1], "i2", "apt-plan", &["demo-agent"]),
        report(&ids[2], "i2", "updated", "harmless"),
        report("rep", "i2", "failed", "read only"),
    ]] }));
    let mut driver = pi.driver_with(fx.redactor.clone());
    try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    for id in &ids {
        let (status, body) = pi.answer(id);
        assert_eq!(status, 422, "{id}: {body}");
        assert!(!body.to_string().contains(SECRET));
    }
    assert!(fx.model.lock().unwrap().host_commands.is_empty());
    assert!(!fx.verbs().iter().any(|v| v.starts_with("apt-plan")));
    assert!(!ledger_calls(&fx, RUN).iter().any(|c| c.contains(SECRET)));
    let update = steps_of(&fx, RUN)
        .into_iter()
        .find(|(k, v)| k == "update" && v["phase"] == "ended")
        .unwrap()
        .1;
    assert_eq!(update["report"]["outcome"], "failed", "{update}");
    assert!(
        !steps_of(&fx, RUN)
            .iter()
            .any(|(_, v)| v.to_string().contains(SECRET))
    );
    // Nowhere in the store's files either.
    for e in std::fs::read_dir(fx.f.dir.path()).unwrap() {
        let path = e.unwrap().path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("desk.db"))
        {
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()),
                "{}",
                path.display()
            );
        }
    }
    pi.assert_torn_down();
}

/// A user-level item has no root, so the desk refuses `ud_root` for it
/// (`Desk::root_inner`) and its update prompt says so (`update_driver`'s
/// unit test). Its user-level backup is kept on the desk only with the
/// account helper's trusted release (Part B2; `serve` reads it from the
/// store since Part B2b) and for the click's own account: without them such an item ends
/// *not started: backup failed* before any step, and Pi is never launched
/// for it.
#[tokio::test]
async fn user_level_item_does_not_reach_pi_before_part_b2() {
    let mut fx = fx();
    fx.user_level("alice");
    fx.start();
    let pi = Pi::new(json!({ "i2": [[
        root("p", "i2", "apt-plan", &["demo-agent"]),
        report("rep", "i2", "failed", "no root"),
    ]] }));
    let mut driver = pi.driver();
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::BACKUP_FAILED, "{r:?}");
    assert_eq!(driver.launches(), 0);
    assert!(pi.log().is_empty(), "{:?}", pi.log());
    assert!(!fx.verbs().iter().any(|v| v.starts_with("apt-plan")));
    pi.assert_torn_down();
}

/// Pi that never settles is ended at the step's window: the gate closes,
/// Pi's run is aborted, and the item goes on (here: verified, as Pi had
/// upgraded before it stalled); a later prompt waits for the abort.
#[tokio::test]
async fn held_pi_run_is_aborted_when_the_desk_ends_the_step() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        { "calls": [root("p", "i2", "apt-plan", &["demo-agent"]), upgrade("up", "i2")], "hold": true },
    ] }));
    let mut driver = pi.driver();
    // The desk's clock passes the update's window (the run's budget) once
    // Pi has upgraded and holds its run.
    let clock = fx.clock.clone();
    let model = fx.model.clone();
    let db = fx.f.dir.path().join("desk.db");
    let mover = tokio::spawn(async move {
        loop {
            if model
                .lock()
                .unwrap()
                .verbs
                .iter()
                .any(|v| v.starts_with("apt-upgrade"))
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let c = rusqlite::Connection::open(&db).unwrap();
                let until: String = c
                    .query_row(
                        "SELECT budget_until FROM item_runs WHERE run_id = ?1",
                        [RUN],
                        |r| r.get(0),
                    )
                    .unwrap();
                let until = chrono::DateTime::parse_from_rfc3339(&until)
                    .unwrap()
                    .with_timezone(&chrono::Utc);
                move_to(&clock, until + chrono::Duration::seconds(1));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        try_run_i2(&fx, &mut driver, Duration::from_millis(1)),
    )
    .await
    .expect("the desk ends the step")
    .unwrap();
    mover.await.unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    let update = steps_of(&fx, RUN)
        .into_iter()
        .find(|(k, v)| k == "update" && v["phase"] == "ended")
        .unwrap()
        .1;
    assert_eq!(update["report"]["outcome"], "", "Pi never reported");
    // Pi was asked to abort its run.
    let aborted = pi
        .log()
        .iter()
        .filter_map(|l| l.strip_prefix("in "))
        .any(|l| l.contains("\"type\":\"abort\""));
    assert!(aborted, "{:?}", pi.log());
    pi.assert_torn_down();
}

// ---------------------------------------------------------------------------
// The same through the real Pi and the shipped extension, with gate 0b's
// loopback provider scripting the model's tool calls (`--script`). Ignored
// by default, as `real_pi.rs`'s are, and run the same way.

/// The loopback provider, answering request N with `turns[N - 1]`; its
/// directory, port and process.
async fn scripted_provider(turns: Value) -> (tempfile::TempDir, u16, tokio::process::Child) {
    let dir = store_common::private_tempdir();
    let harness = std::env::var_os("PI_GATE").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pi-gate"),
        PathBuf::from,
    );
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let script = dir.path().join("script.json");
    std::fs::write(&script, turns.to_string()).unwrap();
    let log = dir.path().join("provider");
    std::fs::create_dir(&log).unwrap();
    let node = std::env::var("NODE").unwrap_or_else(|_| "/usr/bin/node".into());
    let child = tokio::process::Command::new(node)
        .arg(harness.join("loopback_provider.mjs"))
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--name", "primary", "--behavior", "ok"])
        .arg("--log")
        .arg(&log)
        .arg("--script")
        .arg(&script)
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if log.join("ready-primary").exists() {
            return (dir, port, child);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("loopback provider not ready");
}

/// `PiDriver` launching the real Pi (`PI_CLI`) with the shipped extension
/// against the loopback provider on `port`.
fn real_driver(state: &std::path::Path, port: u16) -> PiDriver {
    let origin = format!("http://127.0.0.1:{port}");
    let mut r = rev();
    r.base_url = Some(format!("{origin}/v1"));
    r.origin = origin.clone();
    if let Some(c) = r.credential.as_mut() {
        c.bound_origin = origin;
    }
    let node = PathBuf::from(std::env::var("NODE").unwrap_or_else(|_| "/usr/bin/node".into()));
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).unwrap();
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    PiDriver::new(PiUpdateConfig {
        rev: r,
        catalog: ud_assistant::providers::catalog().clone(),
        paths: LaunchPaths {
            state_dir: state.to_path_buf(),
            pi: std::env::var("PI_CLI")
                .expect("set PI_CLI to Pi's dist/bundle/cli.js")
                .into(),
            node_dir: node.parent().map(std::path::Path::to_path_buf),
            extension: std::fs::canonicalize(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assistant/pi-extension/index.ts"),
            )
            .unwrap(),
        },
        key: ud_secrets::normalize_key_input(&format!("ud-test-{hex}")).unwrap(),
        redactor: Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock))),
        rpc: RpcOptions::default(),
        startup: StartupOptions::default(),
    })
}

/// `sudo_in_host_run_answered_use_ud_root` and
/// `update_success_verified_by_desk_not_by_report`'s first half through the
/// real Pi: the model's `sudo` is refused with *use `ud_root`* (the answer
/// reaches the provider as the tool's result), its `ud_root` calls update
/// the item, and the desk verifies it.
#[tokio::test]
#[ignore = "needs Node, Pi 1.7.0 (PI_CLI) and a loopback-only network namespace"]
async fn real_pi_sudo_refused_then_item_updated_through_the_extension() {
    let (dir, port, _provider) = scripted_provider(json!([
        { "tool": "ud_host_run", "args": { "item": "i2", "command": "sudo apt-get install -y demo-agent" } },
        { "tool": "ud_root", "args": { "item": "i2", "verb": "apt-plan", "args": ["demo-agent"] } },
        { "tool": "ud_root", "args": { "item": "i2", "verb": "apt-upgrade", "args": ["demo-agent"],
          "effects": [{ "package": "demo-agent", "installed": "1.2.0", "candidate": "1.3.0" }] } },
        { "tool": "ud_item_report", "args": { "item": "i2", "outcome": "updated", "summary": "upgraded" } },
        { "text": "done" },
    ]))
    .await;
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let mut fx = fx();
    with_health(&mut fx);
    fx.start();
    let mut driver = real_driver(&state, port);
    let r = try_run_i2(&fx, &mut driver, Duration::from_millis(1))
        .await
        .unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::UPDATED, "{r:?}");
    assert!(fx.model.lock().unwrap().host_commands.is_empty());
    assert_eq!(
        ledger_calls(&fx, RUN),
        vec![
            "desk:pre-backup:1",
            "desk:backup:2",
            "call_s2",
            "call_s3",
            "desk:installed:3",
            "desk:health:4",
            "desk:baseline:5",
            "desk:backup-keep:6"
        ]
    );
    assert_eq!(claims(&fx, RUN), vec![("update".into(), "updated".into())]);
    let requests =
        std::fs::read_to_string(dir.path().join("provider/full.jsonl")).unwrap_or_default();
    assert!(
        requests.contains("use `ud_root`"),
        "the refusal reached the model"
    );
    for d in ["pi-launch", "run"] {
        let left: Vec<_> = std::fs::read_dir(state.join(d))
            .map(|r| r.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{d}: {left:?}");
    }
}

/// The owner's Stop during Pi's step ends it: the gate closes, Pi's run is
/// aborted, and the item ends *stopped after change* (Pi had upgraded),
/// its lock quarantined; no fix and no restore.
#[tokio::test]
async fn owner_stop_during_pis_step_aborts_pi_and_ends_the_item() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        { "calls": [root("p", "i2", "apt-plan", &["demo-agent"]), upgrade("up", "i2")], "hold": true },
        [report("never", "i2", "fixed", "a fix prompt was not expected")],
    ] }));
    let mut driver = pi.driver();
    let model = fx.model.clone();
    let db = fx.f.dir.path().join("desk.db");
    let stopper = tokio::spawn(async move {
        loop {
            if model
                .lock()
                .unwrap()
                .verbs
                .iter()
                .any(|v| v.starts_with("apt-upgrade"))
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
                store_stop(&db);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        try_run_i2(&fx, &mut driver, Duration::from_millis(1)),
    )
    .await
    .expect("the Stop ends the step")
    .unwrap();
    stopper.await.unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    assert_eq!(
        holds(&fx),
        vec![(LOCK_REMOTE.to_owned(), "quarantined".to_owned())]
    );
    assert!(!fx.verb_names().iter().any(|v| v.starts_with("restore")));
    assert_eq!(pi.runs(), vec!["i2 0"]);
    let aborted = pi
        .log()
        .iter()
        .filter_map(|l| l.strip_prefix("in "))
        .any(|l| l.contains("\"type\":\"abort\""));
    assert!(aborted, "{:?}", pi.log());
    pi.assert_torn_down();
}

/// A step the desk ended leaves Pi's run going: the next step (here the
/// first fix attempt) waits for that run to be aborted before it prompts
/// Pi again, in the same conversation.
#[tokio::test]
async fn the_next_step_waits_for_the_ended_steps_run_to_be_aborted() {
    let fx = fx();
    fx.start();
    let pi = Pi::new(json!({ "i2": [
        { "calls": [host_run("v", "i2", "demo-agent --version")], "hold": true },
        [report("f1", "i2", "fixed", "looked")],
        [report("f2", "i2", "fixed", "looked")],
        [report("f3", "i2", "fixed", "looked")],
    ] }));
    let mut driver = pi.driver();
    let clock = fx.clock.clone();
    let model = fx.model.clone();
    let db = fx.f.dir.path().join("desk.db");
    let mover = tokio::spawn(async move {
        loop {
            if !model.lock().unwrap().host_commands.is_empty() {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let c = rusqlite::Connection::open(&db).unwrap();
                let until: String = c
                    .query_row(
                        "SELECT budget_until FROM item_runs WHERE run_id = ?1",
                        [RUN],
                        |r| r.get(0),
                    )
                    .unwrap();
                let until = chrono::DateTime::parse_from_rfc3339(&until)
                    .unwrap()
                    .with_timezone(&chrono::Utc);
                move_to(&clock, until + chrono::Duration::seconds(1));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        try_run_i2(&fx, &mut driver, Duration::from_millis(1)),
    )
    .await
    .expect("the desk ends the step")
    .unwrap();
    mover.await.unwrap();
    driver.finish().await;
    assert_eq!(ended(&r).0, run::FAILED_RESTORED, "{r:?}");
    assert_eq!(pi.prompts().len(), 4, "{:?}", pi.log());
    assert_eq!(driver.launches(), 1, "one conversation");
    // On Pi's stdin: the update's prompt, its abort, then the fix's prompt.
    let kinds: Vec<String> = pi
        .log()
        .iter()
        .filter_map(|l| l.strip_prefix("in "))
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .filter(|k| k == "prompt" || k == "abort")
        .collect();
    assert_eq!(&kinds[..3], ["prompt", "abort", "prompt"], "{kinds:?}");
    pi.assert_torn_down();
}

/// Review P215-C2: the owner's Stop ends the update step while its prompt
/// is still being written (Pi does not read its stdin, whose pipe is
/// smaller than the prompt). The step's guard already holds the run, so
/// the session aborts it once the prompt is through, and the queued
/// prompt's run is not left going until the driver is finished.
#[tokio::test]
async fn a_step_ended_while_its_prompt_is_written_aborts_its_run() {
    let mut fx = fx();
    with_health(&mut fx);
    // The card's health path makes the update prompt larger than the
    // pipe; the fake host's health check does not read it.
    if let Some(h) = fx.sections.health.http.as_mut() {
        h.path = format!("/health/{}", "p".repeat(12 * 1024));
    }
    fx.start();
    let pi = Pi::with_env(
        json!({ "i2": [
            { "calls": [], "hold": true },
            [report("never", "i2", "fixed", "a fix prompt was not expected")],
        ] }),
        &[
            ("FAKE_PI_FLAGS", "small_stdin"),
            ("FAKE_PI_STALL_PROMPT_MS", "5000"),
        ],
    );
    let mut driver = pi.driver();
    let db = fx.f.dir.path().join("desk.db");
    let log = pi.dir.path().join("fake.log");
    let read_log = move || std::fs::read_to_string(&log).unwrap_or_default();
    let stopper = tokio::spawn({
        let read_log = read_log.clone();
        async move {
            // Pi has answered `get_state` and stopped reading stdin; the
            // update step's prompt is queued and its write waits.
            while !read_log().lines().any(|l| l == "stalling") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert!(
                !read_log().lines().any(|l| l.starts_with("run ")),
                "the prompt is still unread"
            );
            store_stop(&db);
        }
    });
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        try_run_i2(&fx, &mut driver, Duration::from_millis(1)),
    )
    .await
    .expect("the Stop ends the step")
    .unwrap();
    stopper.await.unwrap();
    assert_eq!(ended(&r).0, run::STOPPED_AFTER_CHANGE, "{r:?}");
    // Before `finish` (which stops any run itself): the prompt, once
    // written, started its run, and the guard's abort followed it.
    let kinds = || -> Vec<String> {
        read_log()
            .lines()
            .filter_map(|l| l.strip_prefix("in "))
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| v["type"].as_str().map(str::to_owned))
            .filter(|k| k == "prompt" || k == "abort")
            .collect()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while kinds().len() < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(kinds(), ["prompt", "abort"], "{:?}", pi.log());
    assert_eq!(pi.runs(), vec!["i2 0"]);
    driver.finish().await;
    pi.assert_torn_down();
}
