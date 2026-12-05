//! The desk's verification of an item (DESIGN 14.5 step 4; PLAN Task 28
//! Part B): what the version read and each typed health check must show.
//! These are pure judgements over what the desk read itself; nothing here
//! reads the host, and nothing Pi reports is an input. The state machine
//! ([`crate::run`]) reads the host and calls them.

pub use ud_adapters::compose_check::{
    ComposeImages, ContainerIdentity, compose_health, compose_readiness, compose_stability,
};
pub use ud_adapters::health::http_verdict;
use ud_core::machine::MachineUpstream;
use ud_core::version::{Channel, Scheme, compare, is_prerelease};
use ud_root_proto::SystemServiceReport;

/// What the installed version must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect<'a> {
    /// After the update or a fix: the target or newer under the card's
    /// scheme, within its channel and pin; for a digest (or another
    /// unordered scheme), exactly the target.
    Target(&'a str),
    /// After a restore: exactly the version the click saw installed (14.5
    /// step 6: "confirms the old version").
    Restored(&'a str),
}

/// Whether the installed version `now` (`None`: not installed) meets
/// `expect` under the card's `[upstream]` (DESIGN 14.5 step 4, Q4).
///
/// - Ordered schemes: `now` equal to or newer than the target.
/// - `docker_digest` and `opaque`: `now` equal to the target.
/// - The pin, when the card has one, must match `now`.
/// - The channel: `stable` refuses a prerelease; `any` accepts every
///   release; a tag channel (an npm dist-tag, say) cannot be read from an
///   installed version, so `now` must be the target itself, the one
///   release the desk knows is in that channel (**designer's call**).
///
/// A failure never repeats `now`, the value the reader read (owner
/// decision 53): it reaches Pi in a fix step's message. It names the
/// target only; not the version before the run, which the click read
/// (review P244-C2).
pub fn version_verdict(
    upstream: &MachineUpstream,
    expect: Expect<'_>,
    now: Option<&str>,
) -> Result<(), String> {
    let Some(now) = now else {
        return Err("the item is not installed".into());
    };
    let target = match expect {
        Expect::Restored(before) => {
            return if now == before {
                Ok(())
            } else {
                // Not `before` either: the click read it (review P244-C2).
                Err(
                    "the installed version after the restore is not the version before the run"
                        .into(),
                )
            };
        }
        Expect::Target(t) => t,
    };
    let scheme = upstream.scheme;
    if !scheme.is_ordered() || scheme == Scheme::DockerDigest {
        if now != target {
            return Err(format!(
                "the installed version is not the {} target, which is exactly {target}",
                scheme_name(scheme)
            ));
        }
    } else {
        match compare(scheme, now, target) {
            Ok(o) if o.is_ge() => {}
            Ok(_) => {
                return Err(format!(
                    "the installed version is older than the target {target}"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "the installed version cannot be compared with the target {target}"
                ));
            }
        }
    }
    if let Some(pin) = &upstream.pin {
        match pin.matches(now) {
            Ok(true) => {}
            Ok(false) => {
                return Err(format!(
                    "the installed version is outside the card's pin {}",
                    pin.as_str()
                ));
            }
            Err(_) => {
                return Err(format!(
                    "the installed version cannot be checked against the card's pin {}",
                    pin.as_str()
                ));
            }
        }
    }
    match &upstream.channel {
        Channel::Any => Ok(()),
        Channel::Stable if is_prerelease(scheme, now) => {
            Err("the installed version is a prerelease, outside the card's stable channel".into())
        }
        Channel::Stable => Ok(()),
        Channel::Tag(tag) if now != target => Err(format!(
            "the installed version is not the target {target}, the only release known in the \
             card's {tag:?} channel"
        )),
        Channel::Tag(_) => Ok(()),
    }
}

fn scheme_name(s: Scheme) -> &'static str {
    match s {
        Scheme::DockerDigest => "digest",
        _ => "unordered",
    }
}

/// The `unit` check (14.5 step 4): the unit is `active` and running, not
/// restarting. **Designer's call:** `active` with the sub-state `running`
/// only; `activating` (an automatic restart's `auto-restart`, a start not
/// yet done) and `active (exited)` do not pass.
pub fn unit_verdict(report: &SystemServiceReport) -> Result<(), String> {
    // PLAN Task 33 Batch 3: the one classifier step 8 and the daily health
    // run share.
    match ud_core::checker::service_read(&report.unit, &report.active_state, &report.sub_state) {
        ud_core::checker::CheckRead::Pass => Ok(()),
        ud_core::checker::CheckRead::Fail { reason }
        | ud_core::checker::CheckRead::Unavailable { reason } => Err(reason),
    }
}

/// Whether the unit still listens on TCP `port` (14.5 step 4: "The port
/// must still be listened on by the unit"): a listening TCP socket of the
/// unit's control group on that port, any address.
pub fn listens(report: &SystemServiceReport, port: u16) -> bool {
    report
        .listeners
        .iter()
        .any(|l| l.protocol == "tcp" && l.port == port)
}

/// The `http` check's binding for a container item (14.13 *`http`*): a TCP
/// binding that one of the card's `services` publishes on `port`, whose
/// host address is `dest` or the wildcard of its family
/// ([`ud_core::checker::binding_covers`], the checker's own rule), read
/// again from this sample. `dest` is `None` when the snapshot's
/// destination is a name: no binding can be shown to cover it.
pub fn compose_binding(
    report: &ud_root_proto::ComposeReport,
    services: &[String],
    port: u16,
    dest: Option<std::net::IpAddr>,
) -> Result<(), String> {
    let Some(dest) = dest else {
        return Err(
            "the host's destination is a name, so no published binding can be shown to cover it"
                .into(),
        );
    };
    let covered = report
        .services
        .iter()
        .filter(|s| services.contains(&s.name))
        .flat_map(|s| &s.containers)
        .flat_map(|c| &c.bindings)
        .any(|b| {
            ud_core::checker::binding_covers(
                &ud_core::checker::Binding {
                    host_ip: b.host_ip.clone(),
                    host_port: b.host_port,
                    protocol: b.protocol.clone(),
                },
                port,
                dest,
            )
        });
    if covered {
        Ok(())
    } else {
        Err(format!(
            "no service of the card publishes TCP port {port} on {dest} or the wildcard of its \
             family"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_adapters::health::HttpAnswer;
    use ud_core::machine::{HttpExpect, UpstreamSource};
    use ud_core::version::Constraint;

    fn upstream(scheme: Scheme, channel: Channel, pin: Option<&str>) -> MachineUpstream {
        MachineUpstream {
            source: UpstreamSource::AptCandidate {
                package: "demo".into(),
            },
            scheme,
            channel,
            pin: pin.map(|p| Constraint::parse(scheme, p).unwrap()),
            expect: None,
        }
    }

    #[test]
    fn version_is_the_target_or_newer_within_channel_and_pin() {
        let u = upstream(Scheme::Semver, Channel::Stable, Some("<3"));
        let t = Expect::Target("2.1.0");
        assert_eq!(version_verdict(&u, t, Some("2.1.0")), Ok(()));
        assert_eq!(version_verdict(&u, t, Some("2.4.0")), Ok(()));
        assert!(
            version_verdict(&u, t, Some("2.0.9"))
                .unwrap_err()
                .contains("older")
        );
        assert!(
            version_verdict(&u, t, Some("3.0.0"))
                .unwrap_err()
                .contains("pin <3")
        );
        assert!(
            version_verdict(&u, t, Some("2.5.0-rc.1"))
                .unwrap_err()
                .contains("prerelease")
        );
        assert!(
            version_verdict(&u, t, None)
                .unwrap_err()
                .contains("not installed")
        );
        assert!(
            version_verdict(&u, t, Some("x"))
                .unwrap_err()
                .contains("cannot be compared")
        );
        let any = upstream(Scheme::Semver, Channel::Any, None);
        assert_eq!(version_verdict(&any, t, Some("2.5.0-rc.1")), Ok(()));
        let tag = upstream(Scheme::Semver, Channel::Tag("next".into()), None);
        assert_eq!(version_verdict(&tag, t, Some("2.1.0")), Ok(()));
        assert!(
            version_verdict(&tag, t, Some("2.2.0"))
                .unwrap_err()
                .contains("\"next\"")
        );
    }

    #[test]
    fn a_digest_must_equal_the_target_and_a_restore_the_version_before() {
        let d = format!("sha256:{}", "a".repeat(64));
        let e = format!("sha256:{}", "b".repeat(64));
        let u = upstream(Scheme::DockerDigest, Channel::Stable, None);
        assert_eq!(version_verdict(&u, Expect::Target(&d), Some(&d)), Ok(()));
        assert!(version_verdict(&u, Expect::Target(&d), Some(&e)).is_err());
        let u = upstream(Scheme::Debian, Channel::Stable, Some("<1.4"));
        assert_eq!(
            version_verdict(&u, Expect::Restored("1.5"), Some("1.5")),
            Ok(()),
            "the version before the run, whatever the pin"
        );
        assert!(version_verdict(&u, Expect::Restored("1.2"), Some("1.3")).is_err());
    }

    fn report(active: &str, sub: &str, ports: &[(&str, u16)]) -> SystemServiceReport {
        SystemServiceReport {
            unit: "demo.service".into(),
            active_state: active.into(),
            sub_state: sub.into(),
            control_group: "/system.slice/demo.service".into(),
            listeners: ports
                .iter()
                .map(|(p, n)| ud_root_proto::ListeningSocket {
                    protocol: (*p).into(),
                    address: "0.0.0.0".into(),
                    port: *n,
                    pid: 7,
                    cgroup: "/system.slice/demo.service".into(),
                })
                .collect(),
            job: Some(String::new()),
            active_jobs: Some(Vec::new()),
        }
    }

    #[test]
    fn a_unit_is_active_and_running_and_listens_on_tcp() {
        assert_eq!(unit_verdict(&report("active", "running", &[])), Ok(()));
        for (a, s) in [
            ("activating", "auto-restart"),
            ("active", "exited"),
            ("failed", "failed"),
        ] {
            assert!(unit_verdict(&report(a, s, &[])).is_err(), "{a} {s}");
        }
        assert!(listens(&report("active", "running", &[("tcp", 80)]), 80));
        assert!(!listens(&report("active", "running", &[("udp", 80)]), 80));
        assert!(!listens(&report("active", "running", &[("tcp", 81)]), 80));
    }

    #[test]
    fn http_needs_a_listed_2xx_and_the_text_and_never_a_redirect() {
        let e = HttpExpect {
            statuses: vec![200, 204],
            body_contains: Some("ready".into()),
        };
        let a = |status, body: &str| HttpAnswer {
            status,
            body: body.as_bytes().to_vec(),
            truncated: false,
        };
        assert_eq!(http_verdict(&a(200, "all ready"), &e), Ok(()));
        assert!(
            http_verdict(&a(301, "ready"), &e)
                .unwrap_err()
                .contains("redirect")
        );
        assert!(
            http_verdict(&a(302, ""), &e)
                .unwrap_err()
                .contains("never followed")
        );
        assert!(http_verdict(&a(201, "ready"), &e).is_err());
        assert!(
            http_verdict(&a(200, "starting"), &e)
                .unwrap_err()
                .contains("ready")
        );
    }

    // The *compose* check (PLAN Task 28 Part B2c).

    use ud_root_proto::{
        BindingReport, ComposeReport, ContainerReport, CoveredImage, ServiceReport,
    };

    fn img(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    fn ctr(n: char, image: char) -> ContainerReport {
        ContainerReport {
            id: n.to_string().repeat(64),
            state: "running".into(),
            started_at: "2026-11-01T00:00:00Z".into(),
            restart_count: 0,
            health: Some("healthy".into()),
            healthcheck: true,
            image_id: img(image),
            bindings: vec![BindingReport {
                host_ip: "0.0.0.0".into(),
                host_port: 8080,
                protocol: "tcp".into(),
            }],
        }
    }

    fn compose(containers: Vec<ContainerReport>, replicas: Option<u32>) -> ComposeReport {
        ComposeReport {
            version: "2.33.1".into(),
            services: vec![ServiceReport {
                name: "web".into(),
                image: Some("demo/web:1".into()),
                build: false,
                deploy_replicas: replicas,
                scale: None,
                containers,
                image_id: Some(img('b')),
                repo_digests: vec![format!("docker.io/demo/web@{TARGET}")],
            }],
            env_files: Vec::new(),
        }
    }

    /// The click's target, a registry digest (distinct from image ids).
    const TARGET: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    fn target() -> ComposeImages<'static> {
        ComposeImages::Installed {
            repository: "demo/web",
            digest: TARGET,
        }
    }

    fn web() -> Vec<String> {
        vec!["web".into()]
    }

    #[test]
    fn compose_stability_counts_replicas_and_follows_each_container() {
        let first = compose(vec![ctr('1', 'b'), ctr('2', 'b')], Some(2));
        let base = compose_stability(&first, &web(), None).unwrap();
        assert_eq!(base.len(), 2);
        assert_eq!(
            compose_stability(&first, &web(), Some(&base)),
            Ok(base.clone())
        );
        // `scale`, else 1, when `deploy.replicas` is not set.
        let mut one = compose(vec![ctr('1', 'b')], None);
        assert!(compose_stability(&one, &web(), None).is_ok());
        one.services[0].scale = Some(2);
        assert!(
            compose_stability(&one, &web(), None)
                .unwrap_err()
                .contains("has 1 containers; its effective configuration expects 2")
        );
        let missing = compose(vec![], Some(1));
        assert!(compose_stability(&missing, &web(), None).is_err());
        assert!(
            compose_stability(&first, &["db".to_owned()], None)
                .unwrap_err()
                .contains("does not list the service db")
        );
        type Change = (fn(&mut ComposeReport), &'static str);
        let changes: [Change; 5] = [
            (
                |c| c.services[0].containers[1].state = "restarting".into(),
                "is restarting, not running",
            ),
            (|c| c.services[0].containers[1] = ctr('3', 'b'), "is gone"),
            (
                |c| c.services[0].containers[0].started_at = "2026-11-01T00:00:09Z".into(),
                "(started",
            ),
            (
                |c| c.services[0].containers[0].restart_count = 1,
                "restart count 0, then 1",
            ),
            (
                |c| {
                    c.services[0].containers.push(ctr('3', 'b'));
                    c.services[0].deploy_replicas = Some(3);
                },
                "appeared during the check",
            ),
        ];
        for (change, said) in changes {
            let mut later = first.clone();
            change(&mut later);
            let why = compose_stability(&later, &web(), Some(&base)).unwrap_err();
            assert!(why.contains(said), "{said}: {why}");
        }
    }

    #[test]
    fn compose_readiness_holds_each_container_to_its_image_and_health() {
        let now = compose(vec![ctr('1', 'b')], Some(1));
        assert!(compose_readiness(&now, &web(), target()).is_empty());
        // The card's repository, however the reference spells it.
        let full = ComposeImages::Installed {
            repository: "docker.io/demo/web",
            digest: TARGET,
        };
        assert!(compose_readiness(&now, &web(), full).is_empty());
        let old = compose(vec![ctr('1', 'a')], Some(1));
        let f = compose_readiness(&old, &web(), target());
        assert!(f[0].contains("which its reference names now"), "{f:?}");
        let mut none = now.clone();
        none.services[0].image_id = None;
        none.services[0].repo_digests.clear();
        let f = compose_readiness(&none, &web(), target());
        assert!(f[0].contains("no image under the service web's reference demo/web:1"));
        // Review P225-C1: the image the reference names must be the one
        // Docker records under the target digest of the card's repository.
        let other = ComposeImages::Installed {
            repository: "demo/web",
            digest: "sha256:3333333333333333333333333333333333333333333333333333333333333333",
        };
        let f = compose_readiness(&now, &web(), other);
        assert!(
            f[0].contains("is not the target docker.io/demo/web@sha256:3333"),
            "{f:?}"
        );
        let mut elsewhere = now.clone();
        elsewhere.services[0].repo_digests = vec![format!("ghcr.io/demo/web@{TARGET}")];
        let f = compose_readiness(&elsewhere, &web(), target());
        assert!(
            f[0].contains("Docker records it as ghcr.io/demo/web@"),
            "{f:?}"
        );
        let mut unrecorded = now.clone();
        unrecorded.services[0].repo_digests.clear();
        let f = compose_readiness(&unrecorded, &web(), target());
        assert!(f[0].contains("no repository digest"), "{f:?}");
        let mut renamed = now.clone();
        renamed.services[0].image = Some("demo/other:1".into());
        let f = compose_readiness(&renamed, &web(), target());
        assert!(f[0].contains("is not of the card's repository"), "{f:?}");
        let kept = [CoveredImage {
            service: "web".into(),
            reference: "demo/web:1".into(),
            image_id: img('a'),
        }];
        let mut restored = old.clone();
        restored.services[0].image_id = Some(img('a'));
        assert!(compose_readiness(&restored, &web(), ComposeImages::Kept(&kept)).is_empty());
        // The reference not put back on the kept image.
        let f = compose_readiness(&old, &web(), ComposeImages::Kept(&kept));
        assert!(f[0].contains("not sha256:aaaa"), "{f:?}");
        let mut on_new = restored.clone();
        on_new.services[0].containers[0].image_id = img('b');
        let f = compose_readiness(&on_new, &web(), ComposeImages::Kept(&kept));
        assert!(f[0].contains("which the backup kept"), "{f:?}");
        assert!(
            compose_readiness(&restored, &web(), ComposeImages::Kept(&[]))[0]
                .contains("kept no image")
        );
        // The effective health check, as each container reports it.
        for (health, ok) in [
            (Some("healthy"), true),
            (Some("starting"), false),
            (Some("unhealthy"), false),
            (None, false),
        ] {
            let mut c = now.clone();
            c.services[0].containers[0].health = health.map(str::to_owned);
            assert_eq!(
                compose_readiness(&c, &web(), target()).is_empty(),
                ok,
                "{health:?}"
            );
        }
        let mut off = now.clone();
        off.services[0].containers[0].healthcheck = false;
        off.services[0].containers[0].health = None;
        assert!(compose_readiness(&off, &web(), target()).is_empty());
    }

    #[test]
    fn compose_binding_covers_the_destination_or_its_familys_wildcard() {
        let dest4: std::net::IpAddr = "192.0.2.10".parse().unwrap();
        let dest6: std::net::IpAddr = "2001:db8::10".parse().unwrap();
        let with = |ip: &str, protocol: &str| {
            let mut c = compose(vec![ctr('1', 'b')], Some(1));
            c.services[0].containers[0].bindings = vec![BindingReport {
                host_ip: ip.into(),
                host_port: 8080,
                protocol: protocol.into(),
            }];
            c
        };
        assert!(compose_binding(&with("0.0.0.0", "tcp"), &web(), 8080, Some(dest4)).is_ok());
        assert!(compose_binding(&with("192.0.2.10", "tcp"), &web(), 8080, Some(dest4)).is_ok());
        assert!(compose_binding(&with("::", "tcp"), &web(), 8080, Some(dest6)).is_ok());
        for (ip, protocol, dest) in [
            ("127.0.0.1", "tcp", dest4),
            ("0.0.0.0", "udp", dest4),
            ("::", "tcp", dest4),
            ("0.0.0.0", "tcp", dest6),
        ] {
            assert!(
                compose_binding(&with(ip, protocol), &web(), 8080, Some(dest))
                    .unwrap_err()
                    .contains("publishes TCP port 8080"),
                "{ip} {protocol} {dest}"
            );
        }
        assert!(compose_binding(&with("0.0.0.0", "tcp"), &web(), 8081, Some(dest4)).is_err());
        // Another service's binding does not count.
        assert!(
            compose_binding(
                &with("0.0.0.0", "tcp"),
                &["db".to_owned()],
                8080,
                Some(dest4)
            )
            .is_err()
        );
        assert!(
            compose_binding(&with("0.0.0.0", "tcp"), &web(), 8080, None)
                .unwrap_err()
                .contains("destination is a name")
        );
    }
}
