//! A card's approved `command` check, run by the checker at step 8 (DESIGN
//! 15.2.3, 15.2.7): only under the owner's live approval of exactly its
//! argv, as the item's enrolled account, over a transport pinned to the
//! host key of the approval's enrolment, after the host's machine id is
//! read again, bounded to [`COMMAND_SECS`] on the host and on the desk.

use std::sync::Arc;
use std::time::Duration;

use ud_adapters::checker::CommandChecks;
use ud_adapters::transport::{FixedEnv, Transport, TransportError};
use ud_core::approval::Binding;
use ud_core::checker::{COMMAND_SECS, CheckRead, CommandFact, command_read};
use ud_core::hosts::HostSpec;
use ud_store::Store;

/// Gives the transport pinned to one host key of a host card.
pub(crate) type Pin<'a> =
    dyn Fn(&HostSpec, &str) -> Result<Arc<dyn Transport>, String> + Send + Sync + 'a;

pub(crate) struct DeskCommands<'a> {
    pub store: &'a Store,
    pub env: &'a FixedEnv,
    pub pin: &'a Pin<'a>,
    /// The desk's own machine id ([`ud_store::desk_machine_id`]).
    pub desk_machine: Option<String>,
}

/// What `timeout` exits with when the command ran out of time, or was
/// killed after it.
const TIMED_OUT: [i32; 2] = [124, 137];

#[async_trait::async_trait]
impl CommandChecks for DeskCommands<'_> {
    async fn run(
        &self,
        host: &HostSpec,
        login: &HostSpec,
        seen: &Binding,
        argv: &[String],
    ) -> Option<CommandFact> {
        let approval = match self.store.live_command_approval(seen, argv) {
            Ok(Ok(a)) => a,
            Ok(Err(_)) | Err(_) => return None,
        };
        let read = self.read(host, login, seen, argv).await;
        Some(CommandFact {
            argv: argv.to_vec(),
            approval_id: approval.approval_id,
            read,
        })
    }
}

impl DeskCommands<'_> {
    async fn read(
        &self,
        host: &HostSpec,
        login: &HostSpec,
        seen: &Binding,
        argv: &[String],
    ) -> CheckRead {
        let unavailable = |reason: String| CheckRead::Unavailable { reason };
        let fp = match self
            .store
            .host_enrolment_rev(&seen.host_id, seen.enrolment_rev)
        {
            Ok(Some(e)) => match e.enrolment.host_key {
                Some(fp) => fp,
                None => {
                    return unavailable(
                        "approval lapsed: the approval's enrolment names no host key".into(),
                    );
                }
            },
            _ => {
                return unavailable(
                    "approval lapsed: the approval's enrolment could not be read".into(),
                );
            }
        };
        match self.store.host_key(&seen.host_id) {
            Ok(Some(k)) if k.fingerprint == fp => {}
            _ => {
                return unavailable(
                    "approval lapsed: the host's trusted key is not the one its approval's \
                     enrolment names"
                        .into(),
                );
            }
        }
        let transport = match (self.pin)(host, &fp) {
            Ok(t) => t,
            Err(why) => return unavailable(format!("approval lapsed: {why}")),
        };
        let probe = Duration::from_secs(COMMAND_SECS);
        let id = vec!["cat".to_owned(), "/etc/machine-id".to_owned()];
        let fresh = match transport.run(host, &id, self.env, 128, probe).await {
            Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
            _ => None,
        };
        let recorded = self.store.current_machine_id(&seen.host_id).ok().flatten();
        if let Some(why) = ud_core::identity::fresh_machine_refusal(
            self.desk_machine.as_deref(),
            recorded.as_deref(),
            fresh.as_deref(),
        ) {
            return unavailable(format!("the command check was not run: {why}"));
        }
        let bounded: Vec<String> = ["timeout", "-k", "2", &COMMAND_SECS.to_string()]
            .into_iter()
            .map(str::to_owned)
            .chain(argv.iter().cloned())
            .collect();
        let wait = Duration::from_secs(COMMAND_SECS + 5);
        match transport.run(login, &bounded, self.env, 4096, wait).await {
            Ok(o) => command_read(Ok(o.code.filter(|c| !TIMED_OUT.contains(c)))),
            Err(TransportError::Timeout) => command_read(Ok(None)),
            Err(e) => command_read(Err(&e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use ud_adapters::transport::{CmdOutput, FakeTransport};
    use ud_core::approval::Inputs;
    use ud_core::enrolment::{Destination, EnrolledAccount, HostCapability, HostEnrolment};

    const FP: &str = "SHA256:approvedapprovedapprovedapprovedapprovedabc";
    const OTHER_FP: &str = "SHA256:replacedreplacedreplacedreplacedreplacedabc";
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const CARD: &str = r#"id = "demo-tool"
name = "demo-tool"
kind = "app"
host = "demo-remote"
card_version = 2

[installed]
template = "file_version"
root = "/srv/demo/npm"
path = "lib/node_modules/demo-tool/package.json"
parser = { kind = "json_pointer", pointer = "/version" }

[upstream]
adapter = "npm_registry"
package = "demo-tool"
scheme = "semver"
channel = "latest"

[update]
kind = "npm"
package = "demo-tool"
prefix = "/srv/demo/npm"

[health]
command = { argv = ["/srv/demo/check", "--quick"] }

[backup]
"#;

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-11-24T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    fn argv() -> Vec<String> {
        vec!["/srv/demo/check".into(), "--quick".into()]
    }

    struct Fx {
        _dir: tempfile::TempDir,
        store: Store,
        seen: Binding,
    }

    /// An accepted checker answer for the card under `enrolment_rev`, its
    /// install root `alice`'s, as the row offers its command check from.
    fn observed(store: &Store, cat: &ud_core::catalog::Catalog, enrolment_rev: i64) {
        use ud_core::checker::{
            AccountFact, Author, CheckInput, CheckResult, HostFacts, PathFact, PathKind, Verdict,
        };
        let r = cat.record("demo-tool").unwrap();
        let text = r.to_toml();
        let key = r.machine.as_ref().unwrap().identity(&r.host).key();
        let sha = ud_core::checker::card_sha256(&text);
        let settings = ud_core::enrolment::settings_sha256(cat.host(&r.host).unwrap());
        let run = store
            .claim_card_check(
                &ud_store::Claim {
                    host_id: &r.host,
                    record_id: "demo-tool",
                    item_key: &key,
                    card_sha256: &sha,
                    card: &text,
                    enrolment_rev: Some(enrolment_rev),
                    settings_sha256: &settings,
                    origin: ud_store::CardCheckOrigin::Scheduled,
                    authored_by: Author::Owner,
                },
                at(),
            )
            .unwrap()
            .unwrap();
        let mut input = CheckInput::new(&text, &r.host, None, Author::Owner, Vec::new());
        input.evidence.host = Some(HostFacts {
            acquired: true,
            paths: Some(vec![PathFact {
                path: "/srv/demo/npm".into(),
                kind: PathKind::Dir,
                uid: Some(1001),
                mode: Some(0o755),
                target: None,
            }]),
            accounts: Some(vec![
                AccountFact {
                    name: "update-desk".into(),
                    uid: 990,
                },
                AccountFact {
                    name: "alice".into(),
                    uid: 1001,
                },
            ]),
            item_identity: Some(Ok(())),
            ..HostFacts::default()
        });
        let result = CheckResult {
            checker_version: ud_core::checker::CHECKER_VERSION.into(),
            verdict: Verdict::Accepted,
            steps: Vec::new(),
        };
        store
            .finish_card_check(
                run,
                &serde_json::to_string(&input).unwrap(),
                &result,
                ud_store::OnPass::Nothing,
                &text,
                at(),
            )
            .unwrap();
    }

    fn fixture(approve: bool) -> Fx {
        let dir = tempfile::Builder::new()
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .unwrap();
        let store = Store::open(&dir.path().join("state")).unwrap();
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/catalog-v1");
        let mut src = ud_core::catalog::Catalog::load(&fixtures)
            .unwrap()
            .to_sources();
        src.records.push(CARD.into());
        let reg = ud_core::templates::ProbeRegistry::builtin();
        let cat = ud_core::catalog::Catalog::from_sources(&src, &reg).unwrap();
        store.save_catalog(&cat, ud_store::Actor::Owner, 0).unwrap();
        let account = |name: &str, dedicated| EnrolledAccount {
            name: name.into(),
            dedicated,
            login_key_id: "a".repeat(64),
            user_manager: true,
        };
        store
            .record_host_enrolment(&HostEnrolment {
                host_id: "demo-remote".into(),
                destination: Destination::Ssh {
                    address: "demo-remote.example".into(),
                    port: 22,
                },
                host_key: Some(FP.into()),
                accounts: vec![account("alice", false), account("update-desk", true)],
                exploration_roots: vec!["/srv/demo".into()],
                account_homes: None,
                capability: HostCapability {
                    systemd: true,
                    wrapper: None,
                    wrapper_trusted: false,
                    dpkg_repack: false,
                    clock_offset_ms: 0,
                    observed_at: at(),
                    separation: None,
                    separation_result: None,
                },
            })
            .unwrap();
        set_key(&store, FP);
        let sha = ud_core::identity::machine_id_sha256(ID).unwrap();
        store
            .record_probed_machine("demo-remote", Some(FP), Some(&sha), at())
            .unwrap();
        let record = cat.record("demo-tool").unwrap();
        let seen = Binding {
            record_id: "demo-tool".into(),
            card_sha256: ud_core::click::card_sha256(record),
            host_id: "demo-remote".into(),
            enrolment_rev: store.host_enrolment("demo-remote").unwrap().unwrap().rev,
            account: "alice".into(),
        };
        if approve {
            observed(&store, &cat, seen.enrolment_rev);
            store
                .approve_on_card(&seen, &Inputs::Command { argv: argv() }, at())
                .unwrap();
        }
        Fx {
            _dir: dir,
            store,
            seen,
        }
    }

    fn set_key(store: &Store, fp: &str) {
        store
            .set_host_key(
                "demo-remote",
                &ud_store::HostKey {
                    fingerprint: fp.into(),
                    key_type: "ssh-ed25519".into(),
                    enrolled_at: at(),
                },
            )
            .unwrap();
    }

    /// What the fake host answers: its machine id, and the command's exit.
    struct Answers {
        machine_id: String,
        exit: Option<i32>,
    }

    async fn run(fx: &Fx, answers: Answers) -> (Option<CommandFact>, Vec<Vec<String>>, usize) {
        let answers = Arc::new(Mutex::new(answers));
        let a = answers.clone();
        let transport = Arc::new(FakeTransport::new(move |_, argv| {
            let a = a.lock().unwrap();
            if argv == ["cat", "/etc/machine-id"] {
                return Ok(CmdOutput {
                    code: Some(0),
                    stdout: format!("{}\n", a.machine_id),
                    stderr: String::new(),
                    program_path: None,
                });
            }
            match a.exit {
                Some(code) => Ok(CmdOutput {
                    code: Some(code),
                    stdout: "the command's own output\n".into(),
                    stderr: String::new(),
                    program_path: None,
                }),
                None => Err(TransportError::Timeout),
            }
        }));
        let pins = AtomicUsize::new(0);
        let t = transport.clone();
        let pin = |_: &HostSpec, fp: &str| -> Result<Arc<dyn Transport>, String> {
            assert_eq!(
                fp, FP,
                "pinned to a key the approval's enrolment does not name"
            );
            pins.fetch_add(1, Ordering::SeqCst);
            Ok(t.clone())
        };
        let env = FixedEnv {
            path: FixedEnv::STANDARD_PATH.into(),
            lang: "C.UTF-8".into(),
            home: None,
        };
        let commands = DeskCommands {
            store: &fx.store,
            env: &env,
            pin: &pin,
            desk_machine: ud_core::identity::machine_id_sha256(&"f".repeat(32)),
        };
        let host = HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            "update-desk",
            "demo-remote.example",
            None,
            None,
        )
        .unwrap();
        let login = HostSpec::ssh(
            "demo-remote",
            "Demo remote",
            "alice",
            "demo-remote.example",
            None,
            None,
        )
        .unwrap();
        let fact = commands.run(&host, &login, &fx.seen, &argv()).await;
        let calls = transport.calls().into_iter().map(|(_, a)| a).collect();
        (fact, calls, pins.load(Ordering::SeqCst))
    }

    fn same_machine(exit: Option<i32>) -> Answers {
        Answers {
            machine_id: ID.into(),
            exit,
        }
    }

    fn bounded() -> Vec<String> {
        ["timeout", "-k", "2", "10", "/srv/demo/check", "--quick"]
            .map(str::to_owned)
            .to_vec()
    }

    /// DESIGN 15.2.3: an
    /// approved command check runs once as the account, bounded on the
    /// host, over a transport pinned to the key the approval's enrolment
    /// names, after the machine id is read again; its output is never the
    /// reason. Without a live approval nothing is sent. A trusted key that
    /// changed alone, or another machine id, sends nothing to the account.
    #[tokio::test]
    async fn an_approved_command_check_runs_only_pinned_to_its_enrolments_key() {
        let fx = fixture(false);
        let (fact, calls, pins) = run(&fx, same_machine(Some(0))).await;
        assert!(fact.is_none());
        assert!(calls.is_empty() && pins == 0, "{calls:?}");

        let fx = fixture(true);
        let (fact, calls, pins) = run(&fx, same_machine(Some(0))).await;
        let fact = fact.unwrap();
        assert_eq!(fact.argv, argv());
        assert_eq!(fact.read, CheckRead::Pass);
        assert_eq!(pins, 1);
        assert_eq!(
            calls,
            [
                vec!["cat".to_owned(), "/etc/machine-id".to_owned()],
                bounded()
            ]
        );

        for (exit, reason) in [
            (Some(3), "the command check exited with status 3"),
            (Some(124), "did not exit within 10 seconds"),
            (None, "did not exit within 10 seconds"),
        ] {
            let (fact, _, _) = run(&fx, same_machine(exit)).await;
            match fact.unwrap().read {
                CheckRead::Fail { reason: r } => {
                    assert!(r.contains(reason) && !r.contains("own output"), "{r}");
                }
                other => panic!("{other:?}"),
            }
        }

        let fx = fixture(true);
        set_key(&fx.store, OTHER_FP);
        let (fact, calls, pins) = run(&fx, same_machine(Some(0))).await;
        match fact.unwrap().read {
            CheckRead::Unavailable { reason } => assert!(reason.contains("approval lapsed")),
            other => panic!("{other:?}"),
        }
        assert!(calls.is_empty() && pins == 0, "{calls:?}");

        let fx = fixture(true);
        let (fact, calls, _) = run(
            &fx,
            Answers {
                machine_id: "fedcba9876543210fedcba9876543210".into(),
                exit: Some(0),
            },
        )
        .await;
        assert!(matches!(fact.unwrap().read, CheckRead::Unavailable { .. }));
        assert_eq!(
            calls,
            [vec!["cat".to_owned(), "/etc/machine-id".to_owned()]]
        );

        let fx = fixture(true);
        fx.store
            .withdraw_approval("demo-tool", ud_core::approval::Kind::Command, at())
            .unwrap();
        let (fact, calls, _) = run(&fx, same_machine(Some(0))).await;
        assert!(fact.is_none() && calls.is_empty());
    }
}
