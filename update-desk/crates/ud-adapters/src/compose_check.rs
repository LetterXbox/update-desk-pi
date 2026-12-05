//! The *compose* check's judgements of one `compose-status` report
//! (DESIGN 14.13; PLAN Task 28 Part B2c): the run's verification and
//! step 8 of the checker share them. Nothing here reads the host.

use ud_core::checker::CheckRead;

/// One container as the *compose* check follows it across its window: its
/// service, id, start time and restart count. A sample that shows another
/// set, or any of these changed, shows a container replaced, restarted,
/// stopped or missing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContainerIdentity {
    pub service: String,
    pub id: String,
    pub started_at: String,
    pub restart_count: u32,
}

/// Which image every container of a service must run (14.13 *The
/// installed image*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeImages<'a> {
    /// After the update or a fix: the image the service's reference names
    /// on the host now (`compose-status`'s `image_id`), which must be the
    /// target (review P225-C1): Docker, read as root, records
    /// `<repository>@<digest>` among its repository digests, `repository`
    /// the card's `container_registry` image and `digest` the click's
    /// frozen target. The card's version reader is not evidence of this:
    /// it may read a file the item's account can write.
    Installed {
        repository: &'a str,
        digest: &'a str,
    },
    /// After a restore: the image the run's backup kept for each service
    /// (14.5's `container` row: "check each container runs the kept image
    /// id").
    Kept(&'a [ud_root_proto::CoveredImage]),
    /// On the checker's one read (step 8): the image the service's
    /// reference names now.
    Named,
}

/// A container's id as a reason names it: its first 12 hex digits, as
/// Docker shows it.
fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

/// The stability half of the *compose* check on one sample (14.13
/// *Replicas*, *Running and stable*): every one of the card's `services`
/// in the report, each with exactly the containers its effective
/// configuration expects (`deploy.replicas`, else `scale`, else 1), every
/// one *running*; and, given the window's first sample (`baseline`), the
/// same containers with the same start times and restart counts. The
/// sample's identities (the baseline, for the first); else why not. A
/// failure here cannot be undone later in the window: the check has
/// failed.
pub fn compose_stability(
    report: &ud_root_proto::ComposeReport,
    services: &[String],
    baseline: Option<&[ContainerIdentity]>,
) -> Result<Vec<ContainerIdentity>, String> {
    let mut seen = Vec::new();
    for name in services {
        let Some(svc) = report.services.iter().find(|s| &s.name == name) else {
            return Err(format!(
                "the compose status does not list the service {name}"
            ));
        };
        let want = svc.deploy_replicas.or(svc.scale).unwrap_or(1);
        let have = svc.containers.len();
        if u32::try_from(have).ok() != Some(want) {
            return Err(format!(
                "the service {name} has {have} containers; its effective configuration expects \
                 {want}"
            ));
        }
        for c in &svc.containers {
            if c.state != "running" {
                return Err(format!(
                    "the container {} of the service {name} is {}, not running",
                    short(&c.id),
                    c.state
                ));
            }
            seen.push(ContainerIdentity {
                service: name.clone(),
                id: c.id.clone(),
                started_at: c.started_at.clone(),
                restart_count: c.restart_count,
            });
        }
    }
    seen.sort();
    let Some(first) = baseline else {
        return Ok(seen);
    };
    for was in first {
        match seen
            .iter()
            .find(|n| n.service == was.service && n.id == was.id)
        {
            None => {
                return Err(format!(
                    "the container {} of the service {} is gone: it was replaced or removed \
                     during the check",
                    short(&was.id),
                    was.service
                ));
            }
            Some(now) if now.started_at != was.started_at => {
                return Err(format!(
                    "the container {} of the service {} was restarted during the check (started \
                     {}, then {})",
                    short(&was.id),
                    was.service,
                    was.started_at,
                    now.started_at
                ));
            }
            Some(now) if now.restart_count != was.restart_count => {
                return Err(format!(
                    "the container {} of the service {} was restarted during the check (restart \
                     count {}, then {})",
                    short(&was.id),
                    was.service,
                    was.restart_count,
                    now.restart_count
                ));
            }
            Some(_) => {}
        }
    }
    if let Some(new) = seen
        .iter()
        .find(|n| !first.iter().any(|w| w.service == n.service && w.id == n.id))
    {
        return Err(format!(
            "the container {} of the service {} appeared during the check",
            short(&new.id),
            new.service
        ));
    }
    Ok(seen)
}

/// The health half of a tracked container item's *compose* check on one
/// sample of a system run (14.13 *Health*): each container of `services`
/// with an effective health check reports *healthy*. The first that does
/// not, said; the run's image is not this item's update, so no image is
/// held. Judged on the window's last sample.
pub fn compose_health(
    report: &ud_root_proto::ComposeReport,
    services: &[String],
) -> Option<String> {
    report
        .services
        .iter()
        .filter(|s| services.contains(&s.name))
        .flat_map(|s| s.containers.iter().map(move |c| (s, c)))
        .find(|(_, c)| c.healthcheck && c.health.as_deref() != Some("healthy"))
        .map(|(s, c)| {
            format!(
                "the container {} of the service {} has a health check that reports {}, not \
                 healthy",
                short(&c.id),
                s.name,
                c.health.as_deref().unwrap_or("nothing yet")
            )
        })
}

/// The readiness half of the *compose* check on one sample (14.13 *The
/// installed image*, *Health*): each service's reference names, now, the
/// image `images` says (after an update, the one Docker records under the
/// target digest, review P225-C1; after a restore, the kept one), every
/// container of the card's `services` runs it, and where its effective
/// health check
/// exists (read from the container, so one the compose file adds,
/// overrides or disables counts as it is there) it reports *healthy*;
/// *starting*, *unhealthy* or no health yet fail. Judged on the window's
/// last sample. Each failure, said.
pub fn compose_readiness(
    report: &ud_root_proto::ComposeReport,
    services: &[String],
    images: ComposeImages<'_>,
) -> Vec<String> {
    let mut failures = Vec::new();
    for name in services {
        let Some(svc) = report.services.iter().find(|s| &s.name == name) else {
            failures.push(format!(
                "the compose status does not list the service {name}"
            ));
            continue;
        };
        let reference = svc.image.as_deref().unwrap_or("none");
        let Some(now) = svc.image_id.as_deref() else {
            failures.push(format!(
                "the host has no image under the service {name}'s reference {reference}"
            ));
            continue;
        };
        let want = match images {
            ComposeImages::Installed { repository, digest } => {
                let repo = ud_core::checker::image_repository(repository);
                if svc.image.as_deref().map(ud_core::checker::image_repository)
                    != Some(repo.clone())
                {
                    failures.push(format!(
                        "the service {name}'s reference {reference} is not of the card's \
                         repository {repo}"
                    ));
                    continue;
                }
                let target = svc.repo_digests.iter().any(|rd| {
                    rd.rsplit_once('@').is_some_and(|(r, d)| {
                        d == digest && ud_core::checker::image_repository(r) == repo
                    })
                });
                if !target {
                    failures.push(format!(
                        "the image {now} that the service {name}'s reference names now is not \
                         the target {repo}@{digest}: Docker records it as {}",
                        if svc.repo_digests.is_empty() {
                            "no repository digest".to_owned()
                        } else {
                            svc.repo_digests.join(", ")
                        }
                    ));
                    continue;
                }
                now
            }
            ComposeImages::Named => now,
            ComposeImages::Kept(kept) => match kept.iter().find(|k| &k.service == name) {
                Some(k) if k.image_id == now => k.image_id.as_str(),
                Some(k) => {
                    failures.push(format!(
                        "the service {name}'s reference {reference} names the image {now}, not \
                         {} which the backup kept",
                        k.image_id
                    ));
                    continue;
                }
                None => {
                    failures.push(format!(
                        "the run's backup kept no image for the service {name}"
                    ));
                    continue;
                }
            },
        };
        for c in &svc.containers {
            if c.image_id != want {
                failures.push(format!(
                    "the container {} of the service {name} runs the image {}, not {want}{}",
                    short(&c.id),
                    c.image_id,
                    match images {
                        ComposeImages::Installed { .. } | ComposeImages::Named => {
                            " which its reference names now"
                        }
                        ComposeImages::Kept(_) => " which the backup kept",
                    }
                ));
            }
            if c.healthcheck && c.health.as_deref() != Some("healthy") {
                failures.push(format!(
                    "the container {} of the service {name} has a health check that reports {}, \
                     not healthy",
                    short(&c.id),
                    c.health.as_deref().unwrap_or("nothing yet")
                ));
            }
        }
    }
    failures
}

/// Step 8's *compose* check (DESIGN 15.2.7), on the one `compose-status`
/// report the checker reads: the stability and readiness halves of one
/// sample, every container running the image its service's reference
/// names now. The version read holds that image to the reader.
pub fn compose_read(report: &ud_root_proto::ComposeReport, services: &[String]) -> CheckRead {
    if let Err(reason) = compose_stability(report, services, None) {
        return CheckRead::Fail { reason };
    }
    let failures = compose_readiness(report, services, ComposeImages::Named);
    if failures.is_empty() {
        CheckRead::Pass
    } else {
        CheckRead::Fail {
            reason: failures.join("; "),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_root_proto::{ComposeReport, ContainerReport, ServiceReport};

    fn report(state: &str, image_id: &str, health: Option<&str>) -> ComposeReport {
        ComposeReport {
            version: "2.35.1".into(),
            services: vec![ServiceReport {
                name: "web".into(),
                image: Some("ghcr.io/example/app:1.2".into()),
                build: false,
                deploy_replicas: None,
                scale: None,
                containers: vec![ContainerReport {
                    id: "0123456789abcdef".into(),
                    state: state.into(),
                    started_at: "2026-11-24T10:00:00Z".into(),
                    restart_count: 0,
                    health: health.map(str::to_owned),
                    healthcheck: health.is_some(),
                    image_id: image_id.into(),
                    bindings: Vec::new(),
                }],
                image_id: Some("sha256:named".into()),
                repo_digests: Vec::new(),
            }],
            env_files: Vec::new(),
        }
    }

    /// DESIGN 15.2.7, 14.13: step 8's *compose* check on one report: each
    /// service's containers running, healthy where they have a health
    /// check, on the image its reference names now; anything else fails
    /// with what it found.
    #[test]
    fn the_compose_check_judges_one_report() {
        let web = ["web".to_owned()];
        assert_eq!(
            compose_read(&report("running", "sha256:named", None), &web),
            CheckRead::Pass
        );
        assert_eq!(
            compose_read(&report("running", "sha256:named", Some("healthy")), &web),
            CheckRead::Pass
        );
        for (r, said) in [
            (report("exited", "sha256:named", None), "not running"),
            (report("running", "sha256:other", None), "runs the image"),
            (
                report("running", "sha256:named", Some("unhealthy")),
                "not healthy",
            ),
        ] {
            match compose_read(&r, &web) {
                CheckRead::Fail { reason } => assert!(reason.contains(said), "{reason}"),
                other => panic!("{other:?}"),
            }
        }
        match compose_read(&report("running", "sha256:named", None), &["db".to_owned()]) {
            CheckRead::Fail { reason } => assert!(reason.contains("does not list"), "{reason}"),
            other => panic!("{other:?}"),
        }
    }
}
