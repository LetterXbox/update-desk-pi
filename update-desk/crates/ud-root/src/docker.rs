//! Compose steps, kept images, and restore (Task 27 D2b). Configuration
//! output stays in the root-only manifest; it is never written to the log.
use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ud_root_proto::kinds::*;
use ud_root_proto::{
    BindingReport, ComposeReport, ContainerReport, CoveredCompose, CoveredImage, Outcome, Refusal,
    Refused, ServiceReport,
};

use crate::Fail;
use crate::backup::{Blobs, Manifest};
use crate::checks::{self, Want};

pub(crate) const DOCKER: &str = "/usr/bin/docker";
pub(crate) const PLUGIN: &str = "/usr/libexec/docker/cli-plugins/docker-compose";
pub(crate) const CONFIG_DIR: &str = "/etc/update-desk/docker";
pub(crate) const CONFIG: &str = "/etc/update-desk/docker/config.json";
// Part E writes this exact config, preventing per-user plugin selection.
pub(crate) const CONFIG_BYTES: &[u8] =
    br#"{"cliPluginsExtraDirs":["/usr/libexec/docker/cli-plugins"]}"#;
pub(crate) const PROGRAMS: [(&str, Want); 3] = [
    (DOCKER, Want::Executable),
    (PLUGIN, Want::Executable),
    (CONFIG, Want::PackageFile),
];
const CAP: usize = 4 << 20;
const LIMIT: Duration = Duration::from_secs(120);

fn bad() -> Fail {
    Fail::new(Refusal::DockerOutputUnparsed)
}
fn unsupported(file: &str) -> Fail {
    Fail::at(Refusal::ComposeUnsupported, file)
}
fn s(v: &Value) -> Result<&str, Fail> {
    v.as_str().ok_or_else(bad)
}
fn text(v: &Value, k: &str) -> Result<String, Fail> {
    Ok(s(&v[k])?.to_owned())
}
fn number(v: &Value) -> Result<u32, Fail> {
    v.as_u64().and_then(|n| n.try_into().ok()).ok_or_else(bad)
}
fn optional_number(v: &Value) -> Result<Option<u32>, Fail> {
    if v.is_null() {
        Ok(None)
    } else {
        number(v).map(Some)
    }
}
fn ready() -> Result<(), Fail> {
    for (p, w) in PROGRAMS {
        checks::trusted(p, w, Refusal::InsecurePath)?;
    }
    let b = checks::open_regular(CONFIG)
        .and_then(|f| checks::read_capped(f, 4096))
        .ok()
        .flatten()
        .ok_or_else(|| Fail::at(Refusal::InsecurePath, CONFIG))?;
    if b != CONFIG_BYTES {
        return Err(Fail::at(Refusal::InsecurePath, CONFIG));
    }
    Ok(())
}
fn run(args: &[String], capture: bool) -> Result<Vec<u8>, Fail> {
    ready()?;
    if args.first().is_some_and(|s| s == "compose")
        && let Some(i) = args.iter().position(|s| s == "-f")
    {
        crate::compose_inputs::check(&args[i + 1])?;
    }
    let mut a = vec!["--config".into(), CONFIG_DIR.into()];
    a.extend_from_slice(args);
    crate::program::run(
        DOCKER,
        &a,
        capture.then_some(CAP),
        if capture {
            LIMIT
        } else {
            Duration::from_secs(600)
        },
    )
    .map_err(|r| {
        Fail::new(if r == crate::program::Ran::TooLarge {
            Refusal::DockerOutputUnparsed
        } else {
            Refusal::DockerFailed
        })
    })
}
fn json(args: &[String]) -> Result<Value, Fail> {
    serde_json::from_slice(&run(args, true)?).map_err(|_| bad())
}
fn args(file: &str, tail: &[&str], services: &[String]) -> Vec<String> {
    let parent = file
        .rsplit_once('/')
        .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
    let dotenv = crate::compose_inputs::dotenv(file);
    let env = if std::fs::symlink_metadata(&dotenv).is_ok() {
        dotenv
    } else {
        "/dev/null".into()
    };
    let mut a = vec![
        "compose".into(),
        "--project-directory".into(),
        parent.into(),
        "--env-file".into(),
        env,
        "-f".into(),
        file.into(),
    ];
    a.extend(tail.iter().map(|s| (*s).to_owned()));
    a.extend_from_slice(services);
    a
}
fn trusted_file(file: &str) -> Result<(), Fail> {
    checks::trusted(file, Want::PackageFile, Refusal::InsecurePath)
}

/// Both resolved configuration and the env-file paths. Compose v2's
/// --no-env-resolution preserves env_file entries; default config gives
/// the effective values. Their secret-bearing bytes never leave the host.
fn config(file: &str, services: &[String]) -> Result<(Value, crate::compose_inputs::Inputs), Fail> {
    let checked_env = crate::compose_inputs::check(file)?;
    let paths = json(&args(
        file,
        &["config", "--format", "json", "--no-env-resolution"],
        &[],
    ))?;
    let mut env = BTreeSet::new();
    let parent = file.rsplit_once('/').ok_or_else(bad)?.0;
    let dotenv = format!("{parent}/.env");
    // Cover absence too: an update can create a new implicit .env.
    env.insert(dotenv);
    // Config evaluates the whole project: cover every named env file,
    // including services not selected for mutation.
    let all = paths["services"].as_object().ok_or_else(bad)?;
    for service in all.values() {
        if let Some(files) = service.get("env_file") {
            for e in files.as_array().ok_or_else(bad)? {
                let p = if e.is_string() { s(e)? } else { s(&e["path"])? };
                let p = if p.starts_with('/') {
                    p.to_owned()
                } else {
                    format!("{parent}/{p}")
                };
                if !ud_root_proto::grammar::backup_path_ok(&p)
                    || ud_root_proto::paths::path_refusal(&p).is_some()
                {
                    return Err(unsupported(file));
                }
                env.insert(p);
            }
        }
    }
    if env.len() > ud_root_proto::reply::MAX_ENV_FILES {
        return Err(unsupported(file));
    }
    for p in &env {
        // Missing optional env files still need absent coverage.
        match std::fs::symlink_metadata(p) {
            Ok(_) => trusted_file(p)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(Fail::at(Refusal::Io, p)),
        }
    }
    if env.iter().ne(checked_env.env_files.iter()) {
        return Err(Fail::at(Refusal::ComposeInputUnsupported, file));
    }
    let effective = json(&args(file, &["config", "--format", "json"], &[]))?;
    let cfg = effective["services"].as_object().ok_or_else(bad)?;
    if services.iter().any(|svc| !cfg.contains_key(svc)) {
        return Err(unsupported(file));
    }
    let project = s(&effective["name"])?;
    if project.is_empty() || project.len() > 128 {
        return Err(bad());
    }
    if crate::compose_inputs::check(file)? != checked_env {
        return Err(Fail::new(Refusal::ComposeConfigChanged));
    }
    Ok((effective, checked_env))
}

fn inspect_container(v: &Value) -> Result<ContainerReport, Fail> {
    let test = &v["Config"]["Healthcheck"]["Test"];
    let healthcheck = if test.is_null() {
        false
    } else {
        let t = test.as_array().ok_or_else(bad)?;
        !t.is_empty() && s(&t[0])? != "NONE"
    };
    let mut bindings = Vec::new();
    if !v["NetworkSettings"]["Ports"].is_null() {
        for (port, entries) in v["NetworkSettings"]["Ports"].as_object().ok_or_else(bad)? {
            let (n, protocol) = port.split_once('/').ok_or_else(bad)?;
            if n.parse::<u16>().ok().is_none_or(|n| n == 0) {
                return Err(bad());
            }
            if entries.is_null() {
                continue;
            }
            for b in entries.as_array().ok_or_else(bad)? {
                bindings.push(BindingReport {
                    host_ip: text(b, "HostIp")?,
                    host_port: s(&b["HostPort"])?.parse().map_err(|_| bad())?,
                    protocol: protocol.into(),
                });
            }
        }
    }
    let c = ContainerReport {
        id: text(v, "Id")?,
        state: text(&v["State"], "Status")?,
        started_at: text(&v["State"], "StartedAt")?,
        restart_count: number(&v["RestartCount"])?,
        healthcheck,
        health: if healthcheck && !v["State"]["Health"].is_null() {
            Some(text(&v["State"]["Health"], "Status")?)
        } else {
            None
        },
        image_id: text(v, "Image")?,
        bindings,
    };
    if !c.valid() {
        return Err(bad());
    }
    Ok(c)
}
fn read_status(file: &str, services: &[String], cfg: &Value) -> Result<ComposeReport, Fail> {
    let version = run(
        &["compose".into(), "version".into(), "--short".into()],
        true,
    )?;
    let version = std::str::from_utf8(&version)
        .map_err(|_| bad())?
        .trim()
        .trim_start_matches('v')
        .to_owned();
    let bytes = run(
        &args(
            file,
            &["ps", "--all", "--no-trunc", "--format", "json"],
            services,
        ),
        true,
    )?;
    // Compose v2 emits either a JSON array or JSON objects, one per line.
    let rows: Vec<Value> = if bytes.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'[') {
        serde_json::from_slice(&bytes).map_err(|_| bad())?
    } else {
        serde_json::Deserializer::from_slice(&bytes)
            .into_iter::<Value>()
            .collect::<Result<_, _>>()
            .map_err(|_| bad())?
    };
    if rows.len() > ud_root_proto::reply::MAX_CONTAINERS {
        return Err(bad());
    }
    let mut reports = Vec::new();
    for name in services {
        let c = &cfg["services"][name];
        let image = c.get("image").map(s).transpose()?.map(str::to_owned);
        reports.push(ServiceReport {
            name: name.clone(),
            image,
            build: c.get("build").is_some(),
            deploy_replicas: optional_number(&c["deploy"]["replicas"])?,
            scale: optional_number(&c["scale"])?,
            containers: Vec::new(),
            image_id: None,
            repo_digests: Vec::new(),
        });
    }
    let mut ids = BTreeSet::new();
    for row in rows {
        let id = s(&row["ID"])?;
        let service = s(&row["Service"])?;
        if !container_id_ok(id) || !ids.insert(id.to_owned()) {
            return Err(bad());
        }
        let target = reports
            .iter_mut()
            .find(|r| r.name == service)
            .ok_or_else(bad)?;
        let data = json(&["inspect".into(), "--type=container".into(), id.into()])?;
        let data = data.as_array().filter(|a| a.len() == 1).ok_or_else(bad)?;
        let v = &data[0];
        if s(&v["Config"]["Labels"]["com.docker.compose.service"])? != service
            || v["Config"]["Labels"]["com.docker.compose.project"] != cfg["name"]
            || s(&v["Id"])? != id
        {
            return Err(bad());
        }
        target.containers.push(inspect_container(v)?);
    }
    reports.sort_by(|a, b| a.name.cmp(&b.name));
    for r in &mut reports {
        r.containers.sort_by(|a, b| a.id.cmp(&b.id));
    }
    let report = ComposeReport {
        version,
        services: reports,
        env_files: Vec::new(),
    };
    if !report.valid() {
        return Err(bad());
    }
    Ok(report)
}
fn refuse(o: &mut Outcome, f: Fail) {
    o.refused = Some(Refused {
        code: f.code,
        detail: f.detail,
    });
    o.complete = true;
}
/// The image `reference` names on the host now, from one `docker image
/// inspect` (as [`image_id`] reads it): its id, and the repository digests
/// Docker records for it (`RepoDigests`, review P225-C1), sorted, each
/// once. `None` when Docker names none (the inspect fails: no such image),
/// so a host whose reference is not local still reports its containers.
/// Output Docker gave but that does not parse, a malformed digest or more
/// than [`ud_root_proto::reply::MAX_REPO_DIGESTS`] of them, is refused.
fn local_image(reference: &str) -> Result<Option<(String, Vec<String>)>, Fail> {
    let v = match json(&["image".into(), "inspect".into(), reference.into()]) {
        Ok(v) => v,
        Err(f) if f.code == Refusal::DockerFailed => return Ok(None),
        Err(f) => return Err(f),
    };
    let a = v.as_array().filter(|a| a.len() == 1).ok_or_else(bad)?;
    let id = text(&a[0], "Id")?;
    if !image_id_ok(&id) {
        return Err(bad());
    }
    let mut digests = BTreeSet::new();
    match &a[0]["RepoDigests"] {
        Value::Null => {}
        Value::Array(xs) => {
            for x in xs {
                let d = s(x)?;
                if !ud_root_proto::reply::repo_digest_ok(d) {
                    return Err(bad());
                }
                digests.insert(d.to_owned());
            }
        }
        _ => return Err(bad()),
    }
    if digests.len() > ud_root_proto::reply::MAX_REPO_DIGESTS {
        return Err(bad());
    }
    Ok(Some((id, digests.into_iter().collect())))
}
/// `compose-status`: the containers as [`read_status`] reads them, with
/// (PLAN Task 28 Part B2c) the env inputs the checked configuration names,
/// which the desk covers as paths before `backup compose`, and the image
/// each service's reference names now, by its id and repository digests,
/// which the desk holds to the click's target digest and an update's
/// containers must run. Both only read.
fn read_for_status(file: &str, services: &[String]) -> Result<ComposeReport, Fail> {
    let (cfg, inputs) = config(file, services)?;
    let mut report = read_status(file, services, &cfg)?;
    report.env_files = inputs.env_files;
    for svc in &mut report.services {
        if let Some(reference) = &svc.image
            && let Some((id, digests)) = local_image(reference)?
        {
            svc.image_id = Some(id);
            svc.repo_digests = digests;
        }
    }
    if !report.valid() {
        return Err(bad());
    }
    Ok(report)
}
pub(crate) fn status(file: &str, services: &[String]) -> Outcome {
    let mut o = crate::step::outcome("compose-status");
    match read_for_status(file, services) {
        Ok(r) => {
            o.compose = Some(r);
            if serde_json::to_vec(&o).map_or(true, |b| b.len() > ud_root_proto::MAX_OUTCOME_BYTES) {
                o.compose = None;
                refuse(&mut o, Fail::new(Refusal::ComposeReportTooLarge));
            }
        }
        Err(f) => refuse(&mut o, f),
    }
    o
}
fn intent(id: &str, o: &mut Outcome) -> Result<(), Fail> {
    o.changed = true;
    o.complete = false;
    if let Err(f) = crate::state::write_outcome(id, o) {
        o.changed = false;
        return Err(f);
    }
    Ok(())
}
pub(crate) fn change(
    id: &str,
    verb: &str,
    file: &str,
    expected: &str,
    services: &[String],
) -> Outcome {
    let mut o = crate::step::outcome(verb);
    let result = (|| {
        let (cfg, inputs) = config(file, services)?;
        if compose_config_hash(&cfg, inputs.dotenv.as_deref()) != expected {
            return Err(Fail::new(Refusal::ComposeConfigChanged));
        }
        intent(id, &mut o)?;
        let options: &[&str] = if verb == "compose-pull" {
            &["pull"]
        } else {
            &["up", "-d", "--no-deps", "--remove-orphans=false"]
        };
        run(&args(file, options, services), false)?;
        Ok(())
    })();
    match result {
        Ok(()) => o.complete = true,
        Err(f) => refuse(&mut o, f),
    }
    o
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeptCompose {
    pub report: CoveredCompose,
    pub config: Value,
    /// Exact dotenv interpolation bytes, protected with the effective model.
    pub dotenv: Option<String>,
    /// Sum of unique kept image sizes, conservatively including shared layers.
    pub image_bytes: u64,
}
impl KeptCompose {
    pub(crate) fn valid(&self) -> bool {
        // CoveredCompose rechecks canonical image assignments on every open.
        self.report.valid()
            && self.image_bytes <= crate::backup::ITEM_LIMIT
            && self.report.config_sha256
                == compose_config_hash(&self.config, self.dotenv.as_deref())
            && self
                .dotenv
                .as_deref()
                .is_none_or(|raw| crate::compose_inputs::validate_dotenv(raw).is_ok())
            && self.config["services"].is_object()
            && self
                .report
                .images
                .iter()
                .all(|i| self.config["services"][&i.service]["image"] == i.reference)
    }
}
fn image_id(reference: &str) -> Result<String, Fail> {
    let v = json(&["image".into(), "inspect".into(), reference.into()])?;
    let a = v.as_array().filter(|a| a.len() == 1).ok_or_else(bad)?;
    let id = text(&a[0], "Id")?;
    if !image_id_ok(&id) {
        return Err(bad());
    }
    Ok(id)
}
fn paths_match(m: &Manifest, report: &CoveredCompose) -> bool {
    report.paths().iter().all(|p| {
        m.paths
            .iter()
            .any(|k| ud_root_proto::paths::within(p, &k.path) && crate::paths::matches(k))
    })
}
/// Files are covered first through D2a. This step never silently adds
/// paths the signer has not checked against the host's account homes.
pub(crate) fn keep(m: &mut Manifest, file: &str, services: &[String]) -> Result<(), Fail> {
    if m.compose.is_some() {
        return Err(unsupported(file));
    }
    let (config, inputs) = config(file, services)?;
    let status = read_status(file, services, &config)?;
    let mut report = CoveredCompose {
        file: file.into(),
        config_sha256: compose_config_hash(&config, inputs.dotenv.as_deref()),
        env_files: inputs.env_files,
        images: Vec::new(),
    };
    for svc in status.services {
        let reference = svc.image.ok_or_else(|| unsupported(file))?;
        let count = svc.deploy_replicas.or(svc.scale).unwrap_or(1);
        if svc.build
            || count == 0
            || svc.containers.len() != count as usize
            || matches!((svc.deploy_replicas, svc.scale), (Some(a), Some(b)) if a != b)
        {
            return Err(unsupported(file));
        }
        let image = svc.containers[0].image_id.clone();
        if svc.containers.iter().any(|c| c.image_id != image) {
            return Err(unsupported(file));
        }
        // A digest reference cannot be re-tagged on restore; verify it now.
        if is_digest_reference(&reference) && image_id(&reference)? != image {
            return Err(unsupported(file));
        }
        backup_image_tag(&m.item_key, &svc.name, &m.run_id).ok_or_else(|| unsupported(file))?;
        report.images.push(CoveredImage {
            service: svc.name,
            reference,
            image_id: image,
        });
    }
    if !image_assignments_ok(&report.images) {
        return Err(Fail::new(Refusal::ComposeImageConflict));
    }
    if !report.valid() || !paths_match(m, &report) {
        return Err(Fail::new(Refusal::BackupUnusable));
    }
    let mut seen = BTreeSet::new();
    let mut image_bytes = 0u64;
    for i in &report.images {
        if seen.insert(&i.image_id) {
            let value = json(&["image".into(), "inspect".into(), i.image_id.clone()])?;
            let values = value.as_array().filter(|a| a.len() == 1).ok_or_else(bad)?;
            if values[0]["Id"] != i.image_id {
                return Err(bad());
            }
            let size = values[0]["Size"].as_u64().ok_or_else(bad)?;
            image_bytes = image_bytes
                .checked_add(size)
                .ok_or_else(|| Fail::new(Refusal::BackupLimit))?;
        }
    }
    if m.stored_bytes()
        .checked_add(image_bytes)
        .is_none_or(|s| s > crate::backup::ITEM_LIMIT)
    {
        return Err(Fail::new(Refusal::BackupLimit));
    }
    for i in &report.images {
        let tag = backup_image_tag(&m.item_key, &i.service, &m.run_id)
            .ok_or_else(|| unsupported(file))?;
        run(
            &[
                "image".into(),
                "tag".into(),
                i.image_id.clone(),
                tag.clone(),
            ],
            false,
        )?;
        if image_id(&tag)? != i.image_id {
            return Err(Fail::new(Refusal::BackupUnusable));
        }
    }
    m.compose = Some(KeptCompose {
        report,
        config,
        dotenv: inputs.dotenv,
        image_bytes,
    });
    Ok(())
}
/// D2a restores the files first. Comparing them and the effective config
/// here makes that ordering enforceable, including on a resumed restore.
pub(crate) fn restore(id: &str, run_id: &str, item_id: &str, key: &str, digest: &str) -> Outcome {
    let mut o = crate::step::outcome("restore");
    o.services = Some(Vec::new());
    let result = (|| {
        let r = crate::backup::open_for_restore(run_id, item_id, key, digest, Blobs::Files)?;
        let kept = r
            .manifest
            .compose
            .as_ref()
            .ok_or_else(|| Fail::new(Refusal::BackupUnusable))?;
        if !paths_match(&r.manifest, &kept.report) {
            return Err(Fail::new(Refusal::BackupUnusable));
        }
        let services: Vec<String> = kept
            .report
            .images
            .iter()
            .map(|i| i.service.clone())
            .collect();
        let (cfg, inputs) = config(&kept.report.file, &services)?;
        if cfg != kept.config
            || inputs.env_files != kept.report.env_files
            || compose_config_hash(&cfg, inputs.dotenv.as_deref()) != kept.report.config_sha256
        {
            return Err(Fail::new(Refusal::BackupUnusable));
        }
        // Check every kept tag before restoring any reference.
        for i in &kept.report.images {
            let tag = backup_image_tag(key, &i.service, run_id).ok_or_else(bad)?;
            if image_id(&tag)? != i.image_id {
                return Err(Fail::new(Refusal::BackupUnusable));
            }
            if is_digest_reference(&i.reference) && image_id(&i.reference)? != i.image_id {
                return Err(Fail::new(Refusal::BackupUnusable));
            }
        }
        o.services = Some(services.clone());
        if let Err(f) = intent(id, &mut o) {
            o.services = Some(Vec::new());
            return Err(f);
        }
        for i in &kept.report.images {
            if !is_digest_reference(&i.reference) {
                run(
                    &[
                        "image".into(),
                        "tag".into(),
                        i.image_id.clone(),
                        i.reference.clone(),
                    ],
                    false,
                )?;
            }
        }
        run(
            &args(
                &kept.report.file,
                &[
                    "up",
                    "-d",
                    "--no-deps",
                    "--remove-orphans=false",
                    "--pull",
                    "never",
                ],
                &services,
            ),
            false,
        )?;
        let after = read_status(&kept.report.file, &services, &cfg)?;
        for svc in after.services {
            let wanted = kept
                .report
                .images
                .iter()
                .find(|i| i.service == svc.name)
                .ok_or_else(bad)?;
            let count = svc.scale.or(svc.deploy_replicas).unwrap_or(1);
            if count == 0
                || svc.containers.len() != count as usize
                || svc
                    .containers
                    .iter()
                    .any(|c| c.image_id != wanted.image_id || c.state != "running")
            {
                return Err(Fail::new(Refusal::BackupUnusable));
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => o.complete = true,
        Err(f) => refuse(&mut o, f),
    }
    o
}

/// Drop only this manifest's reserved tags when its run is pruned. A
/// missing or changed tag leaves the manifest for operator inspection.
pub(crate) fn prune_images(m: &Manifest) -> Result<(), Fail> {
    let Some(c) = &m.compose else {
        return Ok(());
    };
    for i in &c.report.images {
        let tag = backup_image_tag(&m.item_key, &i.service, &m.run_id).ok_or_else(bad)?;
        if image_id(&tag)? != i.image_id {
            return Err(Fail::new(Refusal::BackupUnusable));
        }
    }
    for i in &c.report.images {
        let tag = backup_image_tag(&m.item_key, &i.service, &m.run_id).ok_or_else(bad)?;
        run(&["image".into(), "rm".into(), tag], false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_29_inspect_of_a_container_with_a_health_check_and_three_bindings() {
        let id = "de828546c803a02f1374614ed89f491507d5360679ec1a13efc07ffb72a0e283";
        let image = "sha256:7379672d53c28113469275f2eb48adffa19954f39f8ef20c1e2992278f658e6c";
        let v = serde_json::json!({
            "Id": id,
            "State": { "Status": "running", "Running": true, "StartedAt": "2026-11-30T12:06:32.601769741Z",
                "Health": { "Status": "healthy", "FailingStreak": 0, "Log": [] } },
            "RestartCount": 0,
            "Image": image,
            "Config": { "Healthcheck": { "Test": ["CMD", "true"], "Interval": 2_000_000_000u64 } },
            "NetworkSettings": { "Ports": { "80/tcp": [
                { "HostIp": "0.0.0.0", "HostPort": "8081" },
                { "HostIp": "::", "HostPort": "8081" },
                { "HostIp": "127.0.0.1", "HostPort": "8082" }
            ], "443/tcp": null } }
        });
        let c = inspect_container(&v).unwrap();
        assert!(c.healthcheck);
        assert_eq!(c.health.as_deref(), Some("healthy"));
        assert_eq!(
            c.bindings
                .iter()
                .map(|b| (b.host_ip.as_str(), b.host_port, b.protocol.as_str()))
                .collect::<Vec<_>>(),
            [
                ("0.0.0.0", 8081, "tcp"),
                ("::", 8081, "tcp"),
                ("127.0.0.1", 8082, "tcp")
            ]
        );
    }
}
