//! unit: what a version-2 card's row shows before the click, and whether it
//! offers Update (DESIGN 14.1 items 2 and 3; PLAN Task 27b), and how a
//! checker run's reads become observations.

use chrono::{DateTime, Duration, Utc};
use ud_core::catalog::{Catalog, Record};
use ud_core::checker::{
    AptPlanFact, Author, CHECKER_VERSION, CheckInput, CheckResult, Evidence, HostFacts,
    InstalledOutcome, InstalledRead, STEPS, StepOutcome, StepResult, SubCheck, UpstreamOutcome,
    UpstreamRead, Verdict, class, step7_checks,
};
use ud_core::enrolment::{
    Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
};
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState, Observation};
use ud_core::identity::DeskMachine;
use ud_core::status::Freshness;
use ud_core::templates::ProbeRegistry;
use ud_core::update_row::{
    Control, LOCAL_ACCOUNT, MACHINE_UNKNOWN, NOT_AVAILABLE_YET, NOT_INSTALLED, ORIGIN_NOT_READ,
    ROOT_NPM, RowInputs, RunFacts, UP_TO_DATE, age_text, evaluate, method_text, observations_of,
    restore_text,
};

fn t(secs: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-22T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
        + Duration::seconds(secs)
}

fn record(update: &str, extra: &str) -> Record {
    let text = format!(
        "id = \"demo-daemon\"\nname = \"Demo daemon\"\nkind = \"app\"\nhost = \"demo-local\"\n\
         card_version = 2\n\n[installed]\ntemplate = \"dpkg_version\"\npackage = \"demo-daemon\"\n\n\
         [upstream]\nadapter = \"apt_candidate\"\npackage = \"demo-daemon\"\nscheme = \"debian\"\n\
         channel = \"stable\"\n\n[update]\n{update}\n\n{extra}"
    );
    Catalog::parse_record(&text, &ProbeRegistry::builtin()).unwrap()
}

fn apt() -> Record {
    record(
        "kind = \"apt\"\npackages = [\"demo-daemon\"]",
        "[health]\n\n[backup]\n",
    )
}

fn enrolment() -> HostEnrolment {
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
        exploration_roots: vec!["/srv/demo".into()],
        account_homes: Some(Vec::new()),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(WrapperInstall {
                version: "0.1.0".into(),
                sha256: "ab".repeat(32),
            }),
            wrapper_trusted: true,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t(0),
            separation: None,
            separation_result: None,
        },
    }
}

fn accepted() -> CheckResult {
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
    CheckResult {
        checker_version: CHECKER_VERSION.into(),
        verdict: Verdict::Accepted,
        steps,
    }
}

/// A synthetic established origin (PLAN Task 33 Batch 1): a signed local
/// source.
fn origin(package: &str, version: &str) -> ud_core::click::AptOrigin {
    serde_json::from_value(serde_json::json!({
        "package": package,
        "version": version,
        "index": {
            "repo_uri": "copy:/srv/demo/repo/",
            "base_uri": "copy:/srv/demo/repo/dists/stable/",
            "meta_key": "main/binary-amd64/Packages",
            "suite": "stable", "component": "main",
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
    }))
    .unwrap()
}

fn input(r: &Record) -> CheckInput {
    let mut i = CheckInput::new(&r.to_toml(), "demo-local", None, Author::Owner, Vec::new());
    i.evidence.host = Some(HostFacts {
        acquired: true,
        // The owner's Re-check read the wrapper's plan (PLAN Task 33 Batch
        // 1): the target from an established source.
        apt_plan: Some(AptPlanFact {
            effect_set: Vec::new(),
            origins: vec![origin("demo-daemon", "2.4.2-1")],
        }),
        ..HostFacts::default()
    });
    i
}

fn obs(seq: i64, axis: Axis, state: ObsState, v: Option<&str>, at: DateTime<Utc>) -> Observation {
    let mut o = NewObservation::new("demo-daemon", axis, state, at);
    o.parsed_version = v.map(Into::into);
    Observation {
        seq,
        check_id: 1,
        origin: CheckOrigin::CardCheck,
        catalog_rev: 1,
        probe_rev: 0,
        scope_rev: 1,
        started_seq: 1,
        started_at: at,
        obs: o,
    }
}

struct Case {
    record: Record,
    in_scope: bool,
    enrolment: Option<HostEnrolment>,
    run: bool,
    result: CheckResult,
    state: &'static str,
    input: CheckInput,
    installed: Option<Observation>,
    upstream: Option<Observation>,
    now: DateTime<Utc>,
    desk_machine: DeskMachine,
    approvals: Vec<ud_core::approval::Approval>,
}

impl Case {
    fn new() -> Case {
        let record = apt();
        Case {
            input: input(&record),
            record,
            in_scope: true,
            enrolment: Some(enrolment()),
            run: true,
            result: accepted(),
            state: "accepted",
            installed: Some(obs(
                11,
                Axis::Installed,
                ObsState::Verified,
                Some("2.4.1-1"),
                t(0),
            )),
            upstream: Some(obs(
                12,
                Axis::Upstream,
                ObsState::Fetched,
                Some("2.4.2-1"),
                t(0),
            )),
            now: t(600),
            desk_machine: DeskMachine::Different,
            approvals: Vec::new(),
        }
    }

    fn row(&self) -> ud_core::update_row::UpdateRow {
        evaluate(&self.inputs())
    }

    fn inputs(&self) -> RowInputs<'_> {
        RowInputs {
            record: &self.record,
            in_scope: self.in_scope,
            enrolment: self.enrolment.as_ref().map(|e| (3, e)),
            desk_machine: self.desk_machine,
            run: self.run.then_some(RunFacts {
                state: self.state,
                result: Some(&self.result),
                input: Some(&self.input),
                installed: self.installed.as_ref(),
                upstream: self.upstream.as_ref(),
            }),
            approvals: &self.approvals,
            now: self.now,
            fresh: Freshness::product_default(),
        }
    }
}

#[track_caller]
fn recheck(c: &Case, needle: &str) {
    match c.row().control {
        Control::Recheck(why) => assert!(why.contains(needle), "{needle}: {why}"),
        other => panic!("{needle}: {other:?}"),
    }
}

#[track_caller]
fn nothing(c: &Case, needle: &str) {
    match c.row().control {
        Control::Nothing(why) => assert!(why.contains(needle), "{needle}: {why}"),
        other => panic!("{needle}: {other:?}"),
    }
}

/// The facts of DESIGN 14.1 item 2 and what the click would fix.
#[test]
fn updatable_row_shows_its_facts_and_basis() {
    let c = Case::new();
    let row = c.row();
    assert_eq!(row.host, "demo-local");
    assert_eq!(row.account.as_deref(), Some("update-desk"));
    assert_eq!(row.root_actions, Some(true));
    assert_eq!(row.method, "apt package demo-daemon");
    assert_eq!(row.restore, "the previous package files");
    assert_eq!(
        row.installed.as_ref().unwrap().version.as_deref(),
        Some("2.4.1-1")
    );
    assert_eq!(
        row.upstream.as_ref().unwrap().version.as_deref(),
        Some("2.4.2-1")
    );
    assert!(!row.up_to_date);
    let Control::Update(b) = row.control else {
        panic!("{:?}", row.control)
    };
    assert_eq!(
        b.item_key,
        c.record
            .machine
            .as_ref()
            .unwrap()
            .identity("demo-local")
            .key()
    );
    assert_eq!(b.enrolment_rev, 3);
    assert_eq!(
        (b.account.as_str(), b.login_key_id.as_str()),
        ("update-desk", "key-1")
    );
    assert_eq!((b.installed.observation, b.upstream.observation), (11, 12));
    assert_eq!(b.target_version, "2.4.2-1");
    assert_eq!(b.card_sha256, ud_core::click::card_sha256(&c.record));
    let item = b.item("demo-daemon", "demo-local", "demo-daemon", 9);
    assert_eq!(item.catalog_rev, 9);
    // PLAN Task 33 Batch 1: the click freezes the plan's origins.
    assert_eq!(item.apt_origins, vec![origin("demo-daemon", "2.4.2-1")]);
    item.validate().unwrap();
}

/// PLAN Task 33 Batch 1 (DESIGN 15.2.2, 15.5): an apt row offers Update
/// only from an established origin of the target its check's plan read;
/// any other method is *Not available*.
#[test]
fn apt_rows_need_an_established_origin_and_other_methods_wait() {
    let host = |c: &mut Case| c.input.evidence.host.as_mut().unwrap().apt_plan.take();
    let mut c = Case::new();
    host(&mut c);
    recheck(&c, ORIGIN_NOT_READ);
    let mut c = Case::new();
    let plan = c
        .input
        .evidence
        .host
        .as_mut()
        .unwrap()
        .apt_plan
        .as_mut()
        .unwrap();
    plan.origins[0].version = "2.4.3-1".into();
    recheck(&c, "not the target 2.4.2-1");
    let mut c = Case::new();
    let plan = c
        .input
        .evidence
        .host
        .as_mut()
        .unwrap()
        .apt_plan
        .as_mut()
        .unwrap();
    plan.origins[0].add_reason("source_option");
    nothing(&c, "Origin unresolved for demo-daemon (source_option)");
    let mut c = Case::new();
    let plan = c
        .input
        .evidence
        .host
        .as_mut()
        .unwrap()
        .apt_plan
        .as_mut()
        .unwrap();
    plan.origins.clear();
    recheck(&c, "no candidate for demo-daemon");
    // Another method: no control, whatever its evidence.
    let mut c = Case::new();
    c.record = record(
        "kind = \"script\"\ninstall_root = \"/srv/demo/app\"",
        "[health]\n\n[backup]\n",
    );
    c.input = input(&c.record);
    match c.row().control {
        Control::Nothing(why) => assert_eq!(why, NOT_AVAILABLE_YET),
        Control::Recheck(why) => panic!("{why}"),
        Control::Update(_) => panic!("npm offered Update"),
    }
}

/// No Update control, and why: not monitored, no enrolment record, a No
/// verdict, not installed, nothing newer.
#[test]
fn rows_without_a_control_say_why() {
    let mut c = Case::new();
    c.in_scope = false;
    nothing(&c, "Not monitored");
    let mut c = Case::new();
    c.enrolment = None;
    nothing(&c, "no enrolment record");
    // A No verdict names its check and why there is no control.
    let mut c = Case::new();
    c.state = "monitor_only";
    nothing(&c, "the stored checker result cannot be read");
    let mut c = Case::new();
    c.result.steps[7].outcome = StepOutcome::NotRun;
    let s7 = &mut c.result.steps[6];
    let restore = s7.checks.last_mut().unwrap();
    restore.ok = false;
    restore.class = Some("restore_material".into());
    restore.reason = Some("monitor only: previous package version not downloadable".into());
    s7.outcome = StepOutcome::MonitorOnly {
        class: "restore_material".into(),
        reason: "monitor only: previous package version not downloadable".into(),
    };
    c.result.verdict = Verdict::MonitorOnly {
        class: "restore_material".into(),
        reason: "monitor only: previous package version not downloadable".into(),
    };
    c.state = "monitor_only";
    nothing(
        &c,
        "No Update control: the desk has no way to undo this update",
    );
    // Not installed.
    let mut c = Case::new();
    let mut o = obs(11, Axis::Installed, ObsState::Unknown, None, t(0));
    o.obs.error_class = Some(NOT_INSTALLED.into());
    c.installed = Some(o);
    nothing(&c, "Not installed");
    // Already at or past the target.
    for v in ["2.4.2-1", "2.4.3-1"] {
        let mut c = Case::new();
        c.installed = Some(obs(11, Axis::Installed, ObsState::Verified, Some(v), t(0)));
        nothing(&c, UP_TO_DATE);
        assert!(c.row().up_to_date);
    }
    // Nothing in the channel and pin.
    let mut c = Case::new();
    c.upstream = Some(obs(12, Axis::Upstream, ObsState::Fetched, None, t(0)));
    nothing(&c, "No release in the card's channel and pin");
    // Review P194-C1: a root item needs the desk's trusted release, not
    // merely an observed wrapper, whatever the run said.
    let mut c = Case::new();
    c.enrolment.as_mut().unwrap().capability.wrapper_trusted = false;
    nothing(
        &c,
        "the installed wrapper is not the desk's current release",
    );
    let mut c = Case::new();
    let cap = &mut c.enrolment.as_mut().unwrap().capability;
    (cap.wrapper, cap.wrapper_trusted) = (None, false);
    nothing(&c, "the host has no wrapper");
}

/// Missing, stale or not comparable evidence offers Re-check (14.1 item 2).
#[test]
fn missing_stale_or_incomparable_evidence_offers_recheck() {
    let mut c = Case::new();
    c.run = false;
    recheck(&c, "Not checked for the current card and host settings");
    let mut c = Case::new();
    c.upstream = None;
    recheck(&c, "no installed or upstream reading");
    // Older than the approval window (24 hours), or from the future.
    let mut c = Case::new();
    c.now = t(24 * 3600 + 1);
    recheck(&c, "older than 24 hours");
    let mut c = Case::new();
    c.now = t(24 * 3600);
    assert!(matches!(c.row().control, Control::Update(_)));
    let mut c = Case::new();
    c.now = t(-60);
    recheck(&c, "in the future");
    // Reads that failed.
    let mut c = Case::new();
    c.installed = Some(obs(11, Axis::Installed, ObsState::Unknown, None, t(0)));
    recheck(&c, "installed version could not be read");
    let mut c = Case::new();
    c.upstream = Some(obs(12, Axis::Upstream, ObsState::FetchFailed, None, t(0)));
    recheck(&c, "upstream version could not be read");
    // Not comparable under the card's scheme.
    let mut c = Case::new();
    c.installed = Some(obs(
        11,
        Axis::Installed,
        ObsState::Verified,
        Some("not a version!"),
        t(0),
    ));
    recheck(&c, "not comparable");
    // The account cannot be established from the run's facts.
    let mut c = Case::new();
    c.input.evidence.host = None;
    recheck(&c, "did not establish the item's account");
    assert_eq!(c.row().account, None);
}

/// A stored result that failed at `step` with `class`: every earlier step
/// passed and every later one did not run, as the checker writes it.
fn failed_at(step: u8, class: &str, reason: &str) -> CheckResult {
    let mut r = accepted();
    for s in &mut r.steps {
        s.outcome = match s.step.cmp(&step) {
            std::cmp::Ordering::Less => StepOutcome::Pass,
            std::cmp::Ordering::Equal => StepOutcome::Fail {
                class: class.into(),
                reason: reason.into(),
            },
            std::cmp::Ordering::Greater => StepOutcome::NotRun,
        };
        if s.step >= step {
            s.checks.clear();
        }
    }
    r.verdict = Verdict::Failed {
        step,
        class: class.into(),
        reason: reason.into(),
    };
    r
}

/// Review P197-C1: a *No* whose failed check is version evidence the run
/// could not use offers Re-check; a verified absence of a release, or a
/// card the scheme does not fit, keeps no control. The real checker
/// cannot produce `not_comparable` (steps 3 and 5 validate both versions
/// with the parser step 6 compares them with), so a stored result stands
/// in for it here.
#[test]
fn unusable_version_evidence_offers_recheck() {
    let no = |class: &str, step: u8| {
        let mut c = Case::new();
        c.result = failed_at(step, class, "a synthetic reason");
        c.state = "failed";
        c
    };
    for (class, step) in [
        ("installed_unparsed", 5),
        ("not_comparable", 6),
        ("upstream_unreadable", 3),
        ("installed_unreadable", 5),
        ("evidence_not_acquired", 7),
    ] {
        let c = no(class, step);
        recheck(&c, "Re-check reads the evidence again.");
        recheck(&c, "Can be updated reliably: no");
    }
    // `upstream_no_version`: the run's evidence decides.
    let read = |version: Option<&str>, unparsed: u64| UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "apt_candidate".into(),
        target: "demo-daemon".into(),
        bodies: Vec::new(),
        outcome: UpstreamOutcome::Fetched {
            version: version.map(Into::into),
            eligible: version.map(Into::into),
            releases: 2,
            unparsed,
        },
    };
    let mut c = no("upstream_no_version", 3);
    c.input.evidence.upstream = Some(read(None, 1));
    recheck(&c, "Re-check reads the evidence again.");
    let mut c = no("upstream_no_version", 3);
    c.input.evidence.upstream = Some(read(Some("not a version!"), 0));
    recheck(&c, "Re-check reads the evidence again.");
    let mut c = no("upstream_no_version", 3);
    c.input.evidence.upstream = None;
    recheck(&c, "Re-check reads the evidence again.");
    let mut c = no("upstream_no_version", 3);
    c.input.evidence.upstream = Some(read(None, 0));
    nothing(
        &c,
        "No release in the card's channel: nothing to update to.",
    );
    assert!(!c.row().up_to_date);
    // Review P199-C1: a stored read whose fields contradict each other is
    // not a verified absence. The selector only narrows `version` by the
    // pin, so an eligible version without one cannot come from it.
    let mut c = no("upstream_no_version", 3);
    let mut r = read(None, 0);
    r.outcome = UpstreamOutcome::Fetched {
        version: None,
        eligible: Some("2.4.2-1".into()),
        releases: 2,
        unparsed: 0,
    };
    c.input.evidence.upstream = Some(r);
    recheck(&c, "Re-check reads the evidence again.");
    // A card the scheme does not fit, and a malformed result, keep none.
    nothing(
        &no("scheme_unfit", 6),
        "the desk has no way to perform this update",
    );
    let mut c = no("installed_unparsed", 5);
    c.result.steps[6].outcome = StepOutcome::Pass;
    nothing(&c, "the stored checker result cannot be read");
}

/// The method and restore lines, by kind.
#[test]
fn method_and_restore_lines_by_kind() {
    let r = record(
        "kind = \"apt\"\npackages = [\"demo-daemon\", \"demo-daemon-data\"]",
        "[health.unit]\nname = \"demo.service\"\n\n[backup]\npaths = [\"/etc/demo\", \"/srv/demo/conf\"]\n",
    );
    let m = r.machine.as_ref().unwrap();
    assert_eq!(
        method_text(m),
        "apt packages demo-daemon, demo-daemon-data, health unit demo.service"
    );
    assert_eq!(
        restore_text(m),
        "the previous package files and 2 more paths"
    );
    let r = record(
        "kind = \"script\"\ninstall_root = \"/srv/demo/app\"",
        "[health]\n\n[backup]\npaths = [\"/etc/demo\"]\n",
    );
    let m = r.machine.as_ref().unwrap();
    assert_eq!(method_text(m), "update script in /srv/demo/app");
    assert_eq!(restore_text(m), "the install root and 1 more path");
}

#[test]
fn ages_are_coarse() {
    assert_eq!(age_text(Duration::seconds(30)), "less than a minute");
    assert_eq!(age_text(Duration::minutes(1)), "1 minute");
    assert_eq!(age_text(Duration::minutes(59)), "59 minutes");
    assert_eq!(age_text(Duration::hours(1)), "1 hour");
    assert_eq!(age_text(Duration::hours(47)), "47 hours");
    assert_eq!(age_text(Duration::days(3)), "3 days");
    assert_eq!(age_text(Duration::seconds(-1)), "in the future");
}

/// A run's reads as observations: the installed version, and the newest
/// release the channel and pin allow as the upstream version; a read that
/// did not happen is none.
#[test]
fn run_reads_become_observations() {
    let r = apt();
    let m = r.machine.as_ref().unwrap();
    let ev = Evidence {
        installed: Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Desk,
            target: "demo-local dpkg".into(),
            program: None,
            output: String::new(),
            outcome: InstalledOutcome::Version {
                version: "2.4.1-1".into(),
            },
        }),
        upstream: Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "apt_candidate".into(),
            target: "demo-local apt".into(),
            bodies: Vec::new(),
            outcome: UpstreamOutcome::Fetched {
                version: Some("2.5.0-1".into()),
                eligible: Some("2.4.2-1".into()),
                releases: 3,
                unparsed: 0,
            },
        }),
        ..Evidence::default()
    };
    let o = observations_of("demo-daemon", m, &ev, t(5));
    assert_eq!(o.len(), 2);
    assert_eq!(
        (
            o[0].axis,
            o[0].state,
            o[0].parsed_version.as_deref(),
            o[0].adapter.as_str()
        ),
        (
            Axis::Installed,
            ObsState::Verified,
            Some("2.4.1-1"),
            "dpkg_version"
        )
    );
    assert_eq!(
        (
            o[1].axis,
            o[1].state,
            o[1].parsed_version.as_deref(),
            o[1].adapter.as_str()
        ),
        (
            Axis::Upstream,
            ObsState::Fetched,
            Some("2.4.2-1"),
            "apt_candidate"
        )
    );
    assert!(
        o.iter()
            .all(|x| x.state.valid_for(x.axis) && x.finished_at == t(5))
    );
    let failed = Evidence {
        installed: Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Desk,
            target: String::new(),
            program: None,
            output: String::new(),
            outcome: InstalledOutcome::NotInstalled,
        }),
        upstream: Some(UpstreamRead {
            source: ud_core::evidence::ReadingSource::Desk,
            adapter: "apt_candidate".into(),
            target: String::new(),
            bodies: Vec::new(),
            outcome: UpstreamOutcome::Failed {
                class: "timeout".into(),
            },
        }),
        ..Evidence::default()
    };
    let o = observations_of("demo-daemon", m, &failed, t(5));
    assert_eq!(
        (o[0].state, o[0].error_class.as_deref()),
        (ObsState::Unknown, Some(NOT_INSTALLED))
    );
    assert_eq!(
        (o[1].state, o[1].error_class.as_deref()),
        (ObsState::FetchFailed, Some("timeout"))
    );
    assert!(o.iter().all(|x| x.state.valid_for(x.axis)));
    assert!(observations_of("demo-daemon", m, &Evidence::default(), t(5)).is_empty());
}

/// PLAN Task 33 Batch 3: a card whose checks failed at step 8, or whose
/// check reads found nothing, offers Re-check (the item's health, not the
/// method); a command check awaiting approval, or one that would run as
/// root, gives no control and says the card is why.
#[test]
fn step_8_rows_say_their_check_is_why() {
    let why = "the unit demo-daemon.service is failed (failed), not active and running";
    let mut c = Case::new();
    c.result = failed_at(8, ud_core::checker::class::CHECK_FAILS, why);
    c.result.steps[7].checks = vec![SubCheck {
        name: "service".into(),
        ok: false,
        class: Some(ud_core::checker::class::CHECK_FAILS.into()),
        reason: Some(why.into()),
    }];
    c.state = "failed";
    recheck(&c, "Re-check once the item works again");
    recheck(&c, why);
    let monitor = |class: &str, reason: &str| {
        let mut c = Case::new();
        c.result.steps[7].outcome = StepOutcome::MonitorOnly {
            class: class.into(),
            reason: reason.into(),
        };
        c.result.steps[7].checks = vec![SubCheck {
            name: "process".into(),
            ok: false,
            class: Some(class.into()),
            reason: Some(reason.into()),
        }];
        c.result.verdict = Verdict::MonitorOnly {
            class: class.into(),
            reason: reason.into(),
        };
        c.state = "monitor_only";
        c
    };
    recheck(
        &monitor(
            ud_core::checker::class::CHECK_UNAVAILABLE,
            "the process check was not read",
        ),
        "Re-check once the item works again",
    );
    let c = monitor(
        ud_core::checker::class::NEEDS_APPROVAL,
        "Needs your approval: the command check runs only after you approve it on the card, and it has not run",
    );
    nothing(&c, "Needs your approval");
    nothing(&c, "The reason is the card, not the update method");
    // DESIGN 15.2.4 (Astra P346): a refused identity outranks the approval.
    let mut refused = monitor(
        ud_core::checker::class::NEEDS_APPROVAL,
        "Needs your approval: the command check runs only after you approve it on the card, and it has not run",
    );
    refused
        .input
        .evidence
        .host
        .get_or_insert_with(Default::default)
        .item_identity = Some(Err(
        "the account alice is refused: it shares uid 1001 with bob".into(),
    ));
    nothing(
        &refused,
        "Not available: the account alice is refused: it shares uid 1001 with bob.",
    );
    let c = monitor(
        ud_core::checker::class::COMMAND_AS_ROOT,
        "a command check runs as the item's enrolled account, never root",
    );
    nothing(&c, "would run as root");
    match c.row().control {
        Control::Nothing(why) => assert!(!why.contains("no way to perform"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn account_npm_rows_need_an_established_origin_and_a_remote_per_user_account() {
    use ud_core::checker::{AccountFact, PathFact, PathKind};
    use ud_core::npm_origin::NpmOrigin;
    const PREFIX: &str = "/srv/demo/npm";
    use ud_core::approval::{Approval, Binding, Inputs, digest};
    let origin = NpmOrigin {
        package: "demo-tool".into(),
        registry: "https://registry.example/".into(),
        approval: None,
    };
    let approve = |c: &mut Case, registry: &str, card: Option<&str>| {
        let binding = Binding {
            record_id: c.record.id.clone(),
            card_sha256: card
                .map(str::to_owned)
                .unwrap_or_else(|| ud_core::click::card_sha256(&c.record)),
            host_id: c.record.host.clone(),
            enrolment_rev: 3,
            account: "alice".into(),
        };
        let inputs = Inputs::Origin {
            package: "demo-tool".into(),
            prefix: PREFIX.into(),
            registry: registry.into(),
        };
        c.approvals.push(Approval {
            approval_id: 7,
            digest: digest(&binding, &inputs),
            binding,
            inputs,
        });
    };
    let case = |owner: u32, local: bool, o: Option<Result<NpmOrigin, String>>| {
        let mut c = Case::new();
        c.record = record(
            &format!("kind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{PREFIX}\""),
            "[health]\n\n[backup]\n",
        );
        c.input = input(&c.record);
        let e = c.enrolment.as_mut().unwrap();
        e.accounts.push(EnrolledAccount {
            name: "alice".into(),
            dedicated: false,
            login_key_id: "key-2".into(),
            user_manager: true,
        });
        if !local {
            e.destination = Destination::Ssh {
                address: "demo-local.example".into(),
                port: 22,
            };
            e.host_key = Some(format!("SHA256:{}", "A".repeat(43)));
        }
        let h = c.input.evidence.host.get_or_insert_with(Default::default);
        h.paths = Some(vec![PathFact {
            path: PREFIX.into(),
            kind: PathKind::Dir,
            uid: Some(owner),
            mode: Some(0o755),
            target: None,
        }]);
        h.accounts = Some(vec![
            AccountFact {
                name: "update-desk".into(),
                uid: 990,
            },
            AccountFact {
                name: "alice".into(),
                uid: 1001,
            },
        ]);
        h.npm_origin = o;
        h.item_identity = Some(Ok(()));
        c
    };
    let approved = |owner: u32, local: bool, o: Option<Result<NpmOrigin, String>>| {
        let mut c = case(owner, local, o);
        approve(&mut c, "https://registry.example/", None);
        c
    };
    match approved(1001, false, Some(Ok(origin.clone())))
        .row()
        .control
    {
        Control::Update(b) => {
            assert_eq!(b.account, "alice");
            let frozen = b.npm_origin.clone().unwrap();
            assert_eq!(frozen.registry, origin.registry);
            assert_eq!(frozen.approval.map(|a| a.approval_id), Some(7));
            assert!(b.apt_origins.is_empty());
        }
        other => panic!("{other:?}"),
    }
    nothing(
        &case(1001, false, Some(Ok(origin.clone()))),
        "Needs your approval: the origin of demo-tool is unresolved (the registry https://registry.example/ for demo-tool is not approved on the card)",
    );
    // DESIGN 15.2.3: a card with a command check offers Update only while
    // the approval of exactly its argv is live; once it lapses, the row
    // needs it again, and offers it.
    let with_command = |argv: Option<&str>| {
        let mut c = case(1001, false, Some(Ok(origin.clone())));
        c.record = record(
            &format!("kind = \"npm\"\npackage = \"demo-tool\"\nprefix = \"{PREFIX}\""),
            "[health]\ncommand = { argv = [\"/srv/demo/check\"] }\n\n[backup]\n",
        );
        c.input.card = c.record.to_toml();
        approve(&mut c, "https://registry.example/", None);
        if let Some(argv) = argv {
            let binding = Binding {
                record_id: c.record.id.clone(),
                card_sha256: ud_core::click::card_sha256(&c.record),
                host_id: c.record.host.clone(),
                enrolment_rev: 3,
                account: "alice".into(),
            };
            let inputs = Inputs::Command {
                argv: vec![argv.into()],
            };
            c.approvals.push(Approval {
                approval_id: 8,
                digest: digest(&binding, &inputs),
                binding,
                inputs,
            });
        }
        c
    };
    assert!(
        matches!(
            with_command(Some("/srv/demo/check")).row().control,
            Control::Update(_)
        ),
        "{:?}",
        with_command(Some("/srv/demo/check")).row().control
    );
    let mut parked = with_command(Some("/srv/demo/check"));
    parked.result.steps[7].outcome = StepOutcome::MonitorOnly {
        class: ud_core::checker::class::NEEDS_APPROVAL.into(),
        reason: "Needs your approval: the command check has not run".into(),
    };
    parked.result.verdict = Verdict::MonitorOnly {
        class: ud_core::checker::class::NEEDS_APPROVAL.into(),
        reason: "Needs your approval: the command check has not run".into(),
    };
    parked.result.steps[7].checks = vec![SubCheck {
        name: "command".into(),
        ok: false,
        class: Some(ud_core::checker::class::NEEDS_APPROVAL.into()),
        reason: Some("Needs your approval: the command check has not run".into()),
    }];
    parked.state = "monitor_only";
    recheck(&parked, ud_core::update_row::COMMAND_APPROVED);
    assert!(
        ud_core::update_row::approval_offers(&parked.inputs())
            .iter()
            .all(|o| !matches!(o.inputs, Inputs::Command { .. }))
    );
    let mut unread = with_command(Some("/srv/demo/check"));
    unread.result = parked.result.clone();
    unread.state = "monitor_only";
    unread.input.evidence.host.as_mut().unwrap().item_identity = None;
    recheck(&unread, ud_core::update_row::COMMAND_ACCOUNT_UNREAD);
    match unread.row().control {
        Control::Recheck(why) => {
            assert!(why.starts_with("Re-check required"), "{why}");
            assert!(!why.contains("You approved"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    let mut other_account = with_command(None);
    other_account.result = parked.result.clone();
    other_account.state = "monitor_only";
    other_account
        .enrolment
        .as_mut()
        .unwrap()
        .accounts
        .push(EnrolledAccount {
            name: "bob".into(),
            dedicated: false,
            login_key_id: "key-3".into(),
            user_manager: true,
        });
    other_account
        .input
        .evidence
        .host
        .as_mut()
        .unwrap()
        .accounts
        .as_mut()
        .unwrap()
        .push(AccountFact {
            name: "bob".into(),
            uid: 1002,
        });
    let binding = Binding {
        record_id: other_account.record.id.clone(),
        card_sha256: ud_core::click::card_sha256(&other_account.record),
        host_id: other_account.record.host.clone(),
        enrolment_rev: 3,
        account: "bob".into(),
    };
    let inputs = Inputs::Command {
        argv: vec!["/srv/demo/check".into()],
    };
    other_account.approvals.push(Approval {
        approval_id: 9,
        digest: digest(&binding, &inputs),
        binding,
        inputs,
    });
    nothing(&other_account, "Needs your approval");
    match other_account.row().control {
        Control::Nothing(why) => assert!(!why.contains("You approved"), "{why}"),
        other => panic!("{other:?}"),
    }
    let offers = ud_core::update_row::approval_offers(&other_account.inputs());
    assert!(
        offers.iter().any(|o| o.binding.account == "alice"
            && o.inputs
                == Inputs::Command {
                    argv: vec!["/srv/demo/check".into()]
                }),
        "{offers:?}"
    );
    let mut unapproved = with_command(None);
    unapproved.result = parked.result.clone();
    unapproved.state = "monitor_only";
    nothing(&unapproved, "Needs your approval");
    for c in [with_command(None), with_command(Some("/srv/demo/other"))] {
        nothing(&c, ud_core::update_row::COMMAND_LAPSED);
        let offers = ud_core::update_row::approval_offers(&c.inputs());
        assert!(
            offers.iter().any(|o| o.inputs
                == Inputs::Command {
                    argv: vec!["/srv/demo/check".into()]
                }),
            "{offers:?}"
        );
    }
    let mut stale = case(1001, false, Some(Ok(origin.clone())));
    approve(
        &mut stale,
        "https://registry.example/",
        Some(&"e".repeat(64)),
    );
    nothing(
        &stale,
        "Needs your approval: the origin of demo-tool is unresolved",
    );
    let mut moved = case(1001, false, Some(Ok(origin.clone())));
    approve(&mut moved, "https://other.example/", None);
    nothing(
        &moved,
        "Not available: the account's npm configuration now names the registry https://registry.example/ for demo-tool, not the approved https://other.example/",
    );
    nothing(
        &case(
            1001,
            false,
            Some(Err(
                "the registry https://registry.example/ for demo-tool is not approved on the card"
                    .into(),
            )),
        ),
        "Needs your approval: the origin of demo-tool is unresolved (the registry https://registry.example/ for demo-tool is not approved on the card)",
    );
    recheck(&case(1001, false, None), "origins were not read");
    nothing(
        &approved(1001, true, Some(Ok(origin.clone()))),
        LOCAL_ACCOUNT,
    );
    for (machine, why) in [
        (DeskMachine::Same, LOCAL_ACCOUNT),
        (DeskMachine::Unknown, MACHINE_UNKNOWN),
    ] {
        let mut c = approved(1001, false, Some(Ok(origin.clone())));
        c.desk_machine = machine;
        nothing(&c, why);
    }
    nothing(
        &approved(990, false, Some(Ok(origin.clone()))),
        "may not run account updates",
    );
    nothing(&approved(0, false, Some(Ok(origin.clone()))), ROOT_NPM);
    // DESIGN 15.2.4: an account the identity rule refuses (here its uid is
    // shared) offers no Update, even with an approved origin, and the row
    // names the refusal, not the approval.
    let mut shared = approved(1001, false, Some(Ok(origin.clone())));
    shared.input.evidence.host.as_mut().unwrap().item_identity = Some(Err(
        "the account alice is refused: it shares uid 1001 with alice-alias".into(),
    ));
    nothing(
        &shared,
        "Not available: the account alice is refused: it shares uid 1001 with alice-alias.",
    );
    let mut unjudged = approved(1001, false, Some(Ok(origin)));
    unjudged.input.evidence.host.as_mut().unwrap().item_identity = None;
    recheck(&unjudged, "identity was not judged");
}

/// PLAN Task 33 Batch 6 (DESIGN 15.3's reader boundary, 15.2.4 *Finding
/// the account*): an installed read refused before it was sent leaves the
/// row with no control and its fixed reason, not Re-check, which would read
/// nothing new; the click's evaluation is the same. A refusal that staging
/// the account's helper can lift offers Re-check with its reason.
#[test]
fn a_refused_installed_read_gives_its_reason_and_no_control() {
    for (refused, reason) in [
        (
            class::PROGRAM_SYSTEM_CONTEXT,
            ud_core::templates::SYSTEM_CONTEXT_REFUSAL,
        ),
        (
            class::ACCOUNT_READER_UNSTAGED,
            ud_core::checker::refused_read_reason(class::ACCOUNT_READER_UNSTAGED).unwrap(),
        ),
    ] {
        let mut c = Case::new();
        c.result = failed_at(5, class::INSTALLED_UNREADABLE, reason);
        c.state = "failed";
        c.input.evidence.installed = Some(InstalledRead {
            source: ud_core::evidence::ReadingSource::Transport {
                wrapperless_policy_rev: None,
            },
            target: "demo-local".into(),
            program: None,
            output: String::new(),
            outcome: InstalledOutcome::Failed {
                class: refused.into(),
            },
        });
        if refused == class::ACCOUNT_READER_UNSTAGED {
            recheck(&c, &format!("Not available yet: {reason}."));
        } else {
            nothing(&c, &format!("Not available: {reason}."));
        }
        assert!(!c.row().up_to_date);
    }
}
