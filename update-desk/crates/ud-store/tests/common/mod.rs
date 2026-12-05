#![allow(dead_code)]

use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use ud_core::catalog::{Catalog, CatalogSources};
use ud_core::evidence::{Axis, NewObservation, ObsState};
use ud_core::templates::ProbeRegistry;
use ud_store::{Actor, Store};

/// A temporary directory that is private (0700) whatever the umask, so
/// `Store::open` accepts it as a state directory.
pub fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

pub fn t(secs: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-22T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
        + Duration::seconds(secs)
}

pub fn examples() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/catalog-v1"))
        .unwrap()
}

/// Rewrites one record's canonical TOML.
pub fn edit_record(cat: &mut Catalog, id: &str, f: impl Fn(&str) -> String) {
    let mut src: CatalogSources = cat.to_sources();
    let i = cat.records().iter().position(|r| r.id == id).unwrap();
    let edited = f(&src.records[i]);
    assert_ne!(
        edited, src.records[i],
        "edit did not apply:\n{}",
        src.records[i]
    );
    src.records[i] = edited;
    *cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
}

/// A store with the example catalog saved and its draft scope saved.
pub fn open_with_catalog() -> (tempfile::TempDir, Store) {
    let dir = private_tempdir();
    let store = Store::open(dir.path()).unwrap();
    let cat = examples();
    store.save_catalog(&cat, Actor::Owner, 0).unwrap();
    let draft = store.scope().unwrap();
    assert!(draft.draft);
    store.save_scope(&draft.set, Actor::Owner, 0).unwrap();
    (dir, store)
}

pub fn installed(
    record: &str,
    state: ObsState,
    version: &str,
    finished: DateTime<Utc>,
) -> NewObservation {
    let mut o = NewObservation::new(record, Axis::Installed, state, finished);
    o.parsed_version = Some(version.into());
    o.adapter = "probe".into();
    o
}

// --- PLAN Task 27b: version-2 cards and their checker runs -----------------

/// A version-2 apt card for `package` on `host`, as the assistant writes
/// one, under record id `id`.
pub fn v2_card(id: &str, host: &str, package: &str) -> String {
    let sections: serde_json::Map<String, serde_json::Value> = serde_json::from_value(
        serde_json::json!({
            "installed": { "template": "dpkg_version", "package": package },
            "upstream": { "adapter": "apt_candidate", "package": package, "scheme": "debian", "channel": "stable" },
            "update": { "kind": "apt", "packages": [package] },
            "health": {},
            "backup": {},
        }),
    )
    .unwrap();
    ud_core::checker::assistant_card(id, package, host, &sections, None, &[], t(0)).unwrap()
}

/// Adds `demo-daemon` on `demo-local` and `demo-agent` on `demo-remote` as
/// version-2 cards, and saves the scope with them in it.
pub fn add_v2_cards(store: &Store) -> i64 {
    let (rev, cat) = store.current_catalog().unwrap().unwrap();
    let mut src = cat.to_sources();
    src.records
        .push(v2_card("demo-daemon", "demo-local", "demo-daemon"));
    src.records
        .push(v2_card("demo-agent", "demo-remote", "demo-agent"));
    let cat = Catalog::from_sources(&src, &ProbeRegistry::builtin()).unwrap();
    let rev = store.save_catalog(&cat, Actor::Owner, rev).unwrap();
    let scope_rev = store.scope().unwrap().rev;
    store
        .save_scope(
            &ud_store::ScopeSet::draft_from(&cat),
            Actor::Owner,
            scope_rev,
        )
        .unwrap();
    rev
}

/// A finished scheduled re-check of record `id`'s current card under the
/// host's enrolment revision `enrolment_rev`, whose evidence holds these
/// reads; returns the run id. A scheduled re-check records its reads as
/// observations whatever its verdict (PLAN Task 27b).
pub fn card_run(
    store: &Store,
    id: &str,
    enrolment_rev: Option<i64>,
    installed: Option<ud_core::checker::InstalledOutcome>,
    upstream: Option<ud_core::checker::UpstreamOutcome>,
    verdict: ud_core::checker::Verdict,
    at: DateTime<Utc>,
) -> i64 {
    let result = ud_core::checker::CheckResult {
        checker_version: ud_core::checker::CHECKER_VERSION.into(),
        verdict,
        steps: Vec::new(),
    };
    card_run_with(
        store,
        id,
        enrolment_rev,
        installed,
        upstream,
        &result,
        None,
        at,
    )
}

/// [`card_run`] with a whole stored result, and host facts.
#[allow(clippy::too_many_arguments)]
pub fn card_run_with(
    store: &Store,
    id: &str,
    enrolment_rev: Option<i64>,
    installed: Option<ud_core::checker::InstalledOutcome>,
    upstream: Option<ud_core::checker::UpstreamOutcome>,
    result: &ud_core::checker::CheckResult,
    host: Option<ud_core::checker::HostFacts>,
    at: DateTime<Utc>,
) -> i64 {
    use ud_core::checker::{Author, CheckInput, InstalledRead, UpstreamRead};
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record(id).unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(cat.host(&r.host).unwrap());
    let run = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id: id,
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev,
                settings_sha256: &settings,
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: Author::Owner,
            },
            at,
        )
        .unwrap()
        .unwrap();
    let mut input = CheckInput::new(&text, &r.host, None, Author::Owner, Vec::new());
    input.evidence.installed = installed.map(|outcome| InstalledRead {
        source: ud_core::evidence::ReadingSource::Desk,
        target: format!("{} dpkg_version", r.host),
        program: None,
        output: String::new(),
        outcome,
    });
    input.evidence.upstream = upstream.map(|outcome| UpstreamRead {
        source: ud_core::evidence::ReadingSource::Desk,
        adapter: "apt_candidate".into(),
        target: format!("{} apt_candidate", r.host),
        bodies: Vec::new(),
        outcome,
    });
    input.evidence.host = host;
    store
        .finish_card_check(
            run,
            &serde_json::to_string(&input).unwrap(),
            result,
            ud_store::OnPass::Nothing,
            &text,
            at,
        )
        .unwrap();
    run
}

/// A read installed version.
pub fn read(v: &str) -> Option<ud_core::checker::InstalledOutcome> {
    Some(ud_core::checker::InstalledOutcome::Version { version: v.into() })
}

/// A fetched upstream whose newest release in the channel and pin is `v`.
pub fn fetched(v: &str) -> Option<ud_core::checker::UpstreamOutcome> {
    Some(ud_core::checker::UpstreamOutcome::Fetched {
        version: Some(v.into()),
        eligible: Some(v.into()),
        releases: 1,
        unparsed: 0,
    })
}

/// A whole accepted result, as the checker gives a card of this kind: all
/// seven steps passed, each step 7 sub-check with them.
pub fn accepted_result(container: bool) -> ud_core::checker::CheckResult {
    use ud_core::checker::{STEPS, StepOutcome, StepResult, SubCheck, step7_checks};
    let steps = (1..=8u8)
        .map(|n| StepResult {
            step: n,
            name: STEPS[usize::from(n - 1)].into(),
            outcome: StepOutcome::Pass,
            checks: if n == 7 {
                step7_checks(container, true)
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
        verdict: ud_core::checker::Verdict::Accepted,
        steps,
    }
}

/// A scheduled re-check of record `id` that the checker accepted, under
/// enrolment revision `enrolment_rev`: `installed` read, `target` the
/// newest release in the channel and pin, host facts acquired.
pub fn accepted_run(
    store: &Store,
    id: &str,
    enrolment_rev: i64,
    installed: &str,
    target: &str,
    at: DateTime<Utc>,
) -> i64 {
    card_run_with(
        store,
        id,
        Some(enrolment_rev),
        read(installed),
        fetched(target),
        &accepted_result(false),
        Some(ud_core::checker::HostFacts {
            acquired: true,
            // PLAN Task 33 Batch 1: the owner's Re-check read the wrapper's
            // plan of the card's package (`v2_card`'s is the record id),
            // its candidate the target, from an established source.
            apt_plan: Some(ud_core::checker::AptPlanFact {
                effect_set: Vec::new(),
                origins: vec![fake_origin(id, target)],
            }),
            ..ud_core::checker::HostFacts::default()
        }),
        at,
    )
}

/// A synthetic established apt origin of `package` at `version` (PLAN Task
/// 33 Batch 1): a signed local source, as the test VM's harness serves.
pub fn fake_origin(package: &str, version: &str) -> ud_core::click::AptOrigin {
    let o: ud_core::click::AptOrigin = serde_json::from_value(serde_json::json!({
        "package": package,
        "version": version,
        "index": {
            "repo_uri": "copy:/srv/demo/repo/",
            "base_uri": "copy:/srv/demo/repo/dists/stable/",
            "meta_key": "main/binary-amd64/Packages",
            "origin": "demo", "label": "demo", "suite": "stable", "codename": "stable",
            "component": "main", "architecture": "amd64",
            "sourcesentry": "/etc/apt/sources.list.d/demo.sources:1",
        },
        "packages": { "sha256": "a".repeat(64), "size": 471 },
        "stanza_sha256": "b".repeat(64),
        "signer": {
            "policy": "source_keyring",
            "keyring": [{ "path": "/usr/share/keyrings/demo.pgp", "sha256": "c".repeat(64) }],
        },
        "verified": ["9A52AEE7BE6F96EEADFB71466C1326368F1F9D6C"],
        "release": { "date": 1_794_787_200, "sha256": "d".repeat(64) },
    }))
    .unwrap();
    assert!(o.valid() && o.established());
    o
}

// --- PLAN Task 28 Part A: clicked items to run --------------------------

/// The synthetic host key of `demo-remote` in the click fixture.
pub const CLICK_FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// The trusted wrapper release of the click fixture.
pub fn click_wrapper() -> ud_core::enrolment::WrapperInstall {
    ud_core::enrolment::WrapperInstall {
        version: "1.0.0".into(),
        sha256: "ab".repeat(32),
    }
}

/// An enrolled account whose login offers the key `login_key_id`: what
/// `ud_adapters::capability::login_key_id` derives for the fixture's
/// cards (review P204-C2), `local` on `demo-local` and the default SSH
/// identity on `demo-remote`.
pub fn click_account(
    name: &str,
    dedicated: bool,
    login_key_id: &str,
) -> ud_core::enrolment::EnrolledAccount {
    ud_core::enrolment::EnrolledAccount {
        name: name.into(),
        dedicated,
        login_key_id: login_key_id.into(),
        user_manager: true,
    }
}

/// The login key id of `demo-local`'s account.
pub const CLICK_LOCAL_KEY: &str = ud_core::enrolment::LOCAL_LOGIN_KEY;
/// The login key id of `demo-remote`'s logins (no identity file).
pub const CLICK_REMOTE_KEY: &str = ud_core::enrolment::DEFAULT_IDENTITY_KEY;

/// `demo-local`, enrolled, without a wrapper.
pub fn click_local_enrolment(secs: i64) -> ud_core::enrolment::HostEnrolment {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    HostEnrolment {
        host_id: "demo-local".into(),
        destination: Destination::Local,
        host_key: None,
        accounts: vec![click_account("update-desk", true, CLICK_LOCAL_KEY)],
        exploration_roots: vec!["/opt/example".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: None,
            wrapper_trusted: false,
            dpkg_repack: false,
            clock_offset_ms: 0,
            observed_at: t(secs),
            separation: None,
            separation_result: None,
        },
    }
}

/// `demo-remote`, enrolled with the trusted wrapper.
pub fn click_remote_enrolment(secs: i64) -> ud_core::enrolment::HostEnrolment {
    use ud_core::enrolment::{Destination, HostCapability, HostEnrolment};
    HostEnrolment {
        host_id: "demo-remote".into(),
        destination: Destination::Ssh {
            address: "demo-remote.example".into(),
            port: 22,
        },
        host_key: Some(CLICK_FP.into()),
        accounts: vec![
            click_account("alice", false, CLICK_REMOTE_KEY),
            click_account("update-desk", true, CLICK_REMOTE_KEY),
        ],
        exploration_roots: vec!["/etc/example".into(), "/opt/example".into()],
        account_homes: Some(vec!["/home/demo".into()]),
        capability: HostCapability {
            systemd: true,
            wrapper: Some(click_wrapper()),
            wrapper_trusted: true,
            dpkg_repack: true,
            clock_offset_ms: 250,
            observed_at: t(secs),
            separation: None,
            separation_result: None,
        },
    }
}

/// A store with the example catalog, two version-2 apt cards
/// (`demo-daemon` on `demo-local`, `demo-agent` on `demo-remote`), both
/// hosts enrolled (the remote one with the trusted wrapper), and one
/// scheduled re-check of each card, whose reads are the items'
/// observations.
pub struct ClickFixture {
    pub dir: tempfile::TempDir,
    pub store: Store,
    pub obs: [(i64, i64); 2],
    pub catalog_rev: i64,
}

pub fn click_fixture() -> ClickFixture {
    let (dir, store) = open_with_catalog();
    let catalog_rev = add_v2_cards(&store);
    store.trust_wrapper_release(&click_wrapper(), t(0)).unwrap();
    store
        .record_host_enrolment(&click_local_enrolment(0))
        .unwrap();
    store
        .record_host_enrolment(&click_remote_enrolment(0))
        .unwrap();
    let mut obs = [(0, 0); 2];
    for (n, (rec, from, to)) in [
        ("demo-daemon", "3.4.0", "3.5.0"),
        ("demo-agent", "1.2.0", "1.3.0"),
    ]
    .into_iter()
    .enumerate()
    {
        let run = card_run(
            &store,
            rec,
            Some(1),
            read(from),
            fetched(to),
            ud_core::checker::Verdict::Accepted,
            t(2),
        );
        let run = store.card_check(run).unwrap().unwrap();
        obs[n] = (run.installed_obs.unwrap(), run.upstream_obs.unwrap());
    }
    ClickFixture {
        dir,
        store,
        obs,
        catalog_rev,
    }
}

impl ClickFixture {
    /// Item `i1` (`demo-daemon` on `demo-local`) and item `i2`
    /// (`demo-agent` on `demo-remote`, with the wrapper), both as the
    /// dedicated account.
    pub fn items(&self) -> Vec<ud_core::click::ClickItem> {
        use ud_core::click::{self, ClickItem, ObservedVersion};
        use ud_core::enrolment::Destination;
        let cat = self.store.catalog_at(self.catalog_rev).unwrap();
        let card = |id: &str| click::card_sha256(cat.record(id).unwrap());
        let key = |id: &str| {
            let r = cat.record(id).unwrap();
            r.machine.as_ref().unwrap().identity(&r.host).key()
        };
        vec![
            ClickItem {
                item_id: "i1".into(),
                item_key: key("demo-daemon"),
                host_id: "demo-local".into(),
                enrolment_rev: 1,
                destination: Destination::Local,
                host_key: None,
                account: "update-desk".into(),
                login_key_id: CLICK_LOCAL_KEY.into(),
                record_id: "demo-daemon".into(),
                catalog_rev: self.catalog_rev,
                card_sha256: card("demo-daemon"),
                installed: ObservedVersion {
                    observation: self.obs[0].0,
                    version: "3.4.0".into(),
                },
                upstream: ObservedVersion {
                    observation: self.obs[0].1,
                    version: "3.5.0".into(),
                },
                target_version: "3.5.0".into(),
                wrapper: None,
                user_files_on_network: false,
                apt_origins: Vec::new(),
                npm_origin: None,
                command_approval: None,
                system: None,
            },
            ClickItem {
                item_id: "i2".into(),
                item_key: key("demo-agent"),
                host_id: "demo-remote".into(),
                enrolment_rev: 1,
                destination: Destination::Ssh {
                    address: "demo-remote.example".into(),
                    port: 22,
                },
                host_key: Some(CLICK_FP.into()),
                account: "update-desk".into(),
                login_key_id: CLICK_REMOTE_KEY.into(),
                record_id: "demo-agent".into(),
                catalog_rev: self.catalog_rev,
                card_sha256: card("demo-agent"),
                installed: ObservedVersion {
                    observation: self.obs[1].0,
                    version: "1.2.0".into(),
                },
                upstream: ObservedVersion {
                    observation: self.obs[1].1,
                    version: "1.3.0".into(),
                },
                target_version: "1.3.0".into(),
                wrapper: Some(click_wrapper()),
                user_files_on_network: false,
                apt_origins: Vec::new(),
                npm_origin: None,
                command_approval: None,
                system: None,
            },
        ]
    }

    /// Writes a click `batch_id` of both items, made at `created_at`.
    pub fn click(
        &self,
        batch_id: &str,
        created_at: DateTime<Utc>,
    ) -> ud_core::click::ClickSnapshot {
        let s = ud_core::click::ClickSnapshot {
            batch_id: batch_id.into(),
            click_id: format!("click-{batch_id}"),
            created_at,
            items: self.items(),
        };
        self.store.insert_click_snapshot(&s).unwrap();
        s
    }
}

/// As [`card_run_with`] for record `id`, with a read installed version and
/// a fetched upstream, accepted, and the installed read's acquisition
/// `source` and the upstream read's `upstream` (reviews P304, P305; `None`:
/// the stored reading names none): the run's id and what finishing it
/// answered.
#[allow(dead_code)]
pub fn card_run_sourced(
    store: &Store,
    id: &str,
    source: Option<ud_core::evidence::ReadingSource>,
    upstream: Option<ud_core::evidence::ReadingSource>,
    at: DateTime<Utc>,
) -> (i64, Result<(), ud_store::StoreError>) {
    use ud_core::checker::{Author, CheckInput, InstalledRead, UpstreamRead};
    let (_, cat) = store.current_catalog().unwrap().unwrap();
    let r = cat.record(id).unwrap();
    let text = r.to_toml();
    let key = r.machine.as_ref().unwrap().identity(&r.host).key();
    let sha = ud_core::checker::card_sha256(&text);
    let settings = ud_core::enrolment::settings_sha256(cat.host(&r.host).unwrap());
    let run = store
        .claim_card_check(
            &ud_store::Claim {
                host_id: &r.host,
                record_id: id,
                item_key: &key,
                card_sha256: &sha,
                card: &text,
                enrolment_rev: None,
                settings_sha256: &settings,
                origin: ud_store::CardCheckOrigin::Scheduled,
                authored_by: Author::Owner,
            },
            at,
        )
        .unwrap()
        .unwrap();
    let mut input = CheckInput::new(&text, &r.host, None, Author::Owner, Vec::new());
    input.evidence.installed = Some(InstalledRead {
        source: source.unwrap_or(ud_core::evidence::ReadingSource::Desk),
        target: format!("{} dpkg_version", r.host),
        program: None,
        output: String::new(),
        outcome: ud_core::checker::InstalledOutcome::Version {
            version: "1.2.0".into(),
        },
    });
    input.evidence.upstream = Some(UpstreamRead {
        source: upstream.unwrap_or(ud_core::evidence::ReadingSource::Desk),
        adapter: "apt_candidate".into(),
        target: format!("{} apt_candidate", r.host),
        bodies: Vec::new(),
        outcome: ud_core::checker::UpstreamOutcome::Fetched {
            version: Some("1.3.0".into()),
            eligible: Some("1.3.0".into()),
            releases: 1,
            unparsed: 0,
        },
    });
    // `None`: a stored input whose installed reading lacks its source, as
    // an input from outside the desk's acquisition would (review P304).
    let mut json = serde_json::to_value(&input).unwrap();
    if source.is_none() {
        json["evidence"]["installed"]
            .as_object_mut()
            .unwrap()
            .remove("source");
    }
    if upstream.is_none() {
        json["evidence"]["upstream"]
            .as_object_mut()
            .unwrap()
            .remove("source");
    }
    let done = store.finish_card_check(
        run,
        &json.to_string(),
        &accepted_result(false),
        ud_store::OnPass::Nothing,
        &text,
        at,
    );
    (run, done.map(drop))
}

/// The tables whose rows for a host a destination change clears.
pub const CLEARED_BY_A_MOVE: [&str; 6] = [
    "host_keys",
    "host_identity",
    "host_machines",
    "host_machine_current",
    "account_read_helpers",
    "discovery_hosts",
];

/// Keeps `host`'s rows of [`CLEARED_BY_A_MOVE`] aside in the database `db`,
/// through a connection of its own.
pub fn keep_cleared(db: &Path, host: &str) {
    let raw = rusqlite::Connection::open(db).unwrap();
    for t in CLEARED_BY_A_MOVE {
        raw.execute(&format!("DROP TABLE IF EXISTS kept_{t}"), [])
            .unwrap();
        raw.execute(
            &format!("CREATE TABLE kept_{t} AS SELECT * FROM {t} WHERE 0"),
            [],
        )
        .unwrap();
        raw.execute(
            &format!("INSERT INTO kept_{t} SELECT * FROM {t} WHERE host_id = ?1"),
            [host],
        )
        .unwrap();
    }
}

/// Puts back what [`keep_cleared`] kept of `host`'s rows, as they were.
pub fn restore_cleared(db: &Path, host: &str) {
    let raw = rusqlite::Connection::open(db).unwrap();
    for t in CLEARED_BY_A_MOVE {
        raw.execute(&format!("DELETE FROM {t} WHERE host_id = ?1"), [host])
            .unwrap();
        raw.execute(&format!("INSERT INTO {t} SELECT * FROM kept_{t}"), [])
            .unwrap();
    }
}
