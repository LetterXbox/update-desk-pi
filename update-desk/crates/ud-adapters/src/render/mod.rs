//! Rendering the Review plan (DESIGN 4.1, PLAN Task 9).
//!
//! For each selected record, render resolves where and how the update
//! would run: the destination with its enrolled and observed identity, each
//! step's argv with an absolute `argv[0]` found through the host's fixed
//! `PATH`, the exact environment, the artifact (downloaded and checked for
//! templates that enforce bytes), and the full probe specs. A row that
//! cannot be approved is still rendered, with the reason, and nothing is
//! downloaded for it. Every render gets a new `plan_id` and supersedes the
//! previous plan.

mod npm;
mod unpinned;

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ud_core::catalog::{Catalog, Record};
use ud_core::clock::Clock;
use ud_core::evidence::Axis;
use ud_core::hosts::{HostSpec, Transport as HostTransportKind};
use ud_core::plan::{
    APP_BUILD, Destination, ObsRef, PlanItem, PlanStep, ProbeSpec, ProbeSpecs, RenderedPlan,
    StepEnv,
};
use ud_core::readiness::{Readiness, readiness};
use ud_core::status::{Decision, Freshness, derive};
use ud_core::templates::{ProbeRegistry, Rendered, Template, render};
use ud_store::{Store, StoreError};

use crate::fetch::HttpFetch;
use crate::transport::FixedEnv;
use crate::upstream::Endpoints;

pub use npm::TARBALL_MAX_BYTES;
pub use unpinned::revalidation_of;

pub struct RenderContext<'a> {
    pub store: &'a Store,
    pub fetch: &'a dyn HttpFetch,
    pub endpoints: &'a Endpoints,
    pub clock: &'a dyn Clock,
    /// The fixed environment steps and probes run with.
    pub env: &'a FixedEnv,
    /// Runs the Node version probe for an engine requirement (owner
    /// decision 16) on the row's host.
    pub transport: &'a dyn crate::transport::Transport,
}

/// How render finds and checks the Node an npm executable runs on.
pub(crate) struct NodeOf<'a> {
    pub host: &'a HostSpec,
    pub npm_exe: &'a str,
    pub reg: &'a ProbeRegistry,
}

/// Output kept from the Node version probe.
const NODE_PROBE_LIMIT: usize = 64 * 1024;
const NODE_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether every `PATH` entry is absolute. `env` searches relative and
/// empty entries too, which resolution here skips, so an engine check
/// needs a PATH without them (review P22-C2).
pub fn absolute_path_only(path: &str) -> bool {
    path.split(':').all(|d| d.starts_with('/'))
}

/// The interpreter a script's `#!` line names, for the forms read here
/// (review P21-C3):
/// - `#!/abs/path/node`, with no argument;
/// - `#!/abs/path/env node` or `#!/abs/path/env -S node`, where `node` is
///   a plain program name found through `path`.
///
/// Anything else (other `env` options or operands, assignments, more
/// arguments, tabs, a carriage return, a line longer than 255 bytes) is
/// refused rather than guessed at.
pub fn script_interpreter(file: &str, path: &str) -> Result<String, String> {
    use std::io::Read;
    let mut head = [0u8; 256];
    let mut n = 0;
    let mut f = std::fs::File::open(file).map_err(|e| format!("could not read {file} ({e})"))?;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) => return Err(format!("could not read {file} ({e})")),
        }
    }
    let unsupported = || format!("{file} has a #! line Update Desk does not read");
    let line = match head[..n].iter().position(|b| *b == b'\n') {
        Some(i) => &head[..i],
        None if n < head.len() => &head[..n],
        None => return Err(unsupported()),
    };
    let line = std::str::from_utf8(line)
        .ok()
        .and_then(|l| l.strip_prefix("#!"))
        .ok_or_else(|| format!("{file} does not name the Node it runs on"))?;
    if line.contains(['\r', '\t']) {
        return Err(unsupported());
    }
    let line = line.trim_matches(' ');
    let (interp, arg) = line.split_once(' ').unwrap_or((line, ""));
    let arg = arg.trim_matches(' ');
    if !interp.starts_with('/') {
        return Err(unsupported());
    }
    // A literal program name: no expansion, quoting, escapes or
    // whitespace that `env -S` would interpret (review P22-C3).
    let plain = |p: &str| {
        !p.is_empty()
            && !p.starts_with('-')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    };
    let program = if Path::new(interp).file_name().and_then(|n| n.to_str()) == Some("env") {
        match arg
            .split(' ')
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .as_slice()
        {
            [p] if plain(p) && !arg.contains("  ") => (*p).to_owned(),
            ["-S", p] if plain(p) => (*p).to_owned(),
            _ => return Err(unsupported()),
        }
    } else if arg.is_empty() {
        interp.to_owned()
    } else {
        return Err(unsupported());
    };
    resolve_program(&program, path)
        .ok_or_else(|| format!("the Node named by {file} ({program}) was not found"))
}

impl NodeOf<'_> {
    /// The engine check for `requirement`: the Node npm runs on satisfies
    /// it, else the reason (worded to follow `package@version`).
    pub(crate) async fn check(
        &self,
        ctx: &RenderContext<'_>,
        requirement: &str,
    ) -> Result<ud_core::plan::EngineCheck, String> {
        if !absolute_path_only(&ctx.env.path) {
            return Err(format!(
                "requires Node {requirement}, but the fixed PATH has a relative or empty entry"
            ));
        }
        let node = script_interpreter(self.npm_exe, &ctx.env.path)
            .map_err(|e| format!("requires Node {requirement}, but {e}"))?;
        if Path::new(&node).file_name().and_then(|n| n.to_str()) != Some("node") {
            return Err(format!(
                "requires Node {requirement}, but npm runs on {node}, which is not the registry's node"
            ));
        }
        let t = Template::RegistryVersion {
            program: "node".into(),
            path: Some(node.clone().into()),
        };
        let no_probe = || format!("requires Node {requirement}, but node has no version probe");
        let probe = probe_spec(&t, self.reg, ctx.env).ok_or_else(no_probe)?;
        let ProbeSpec::Argv {
            argv,
            parser,
            stream,
            ..
        } = &probe
        else {
            return Err(no_probe());
        };
        let out = ctx
            .transport
            .run(
                self.host,
                argv,
                ctx.env,
                NODE_PROBE_LIMIT,
                NODE_PROBE_TIMEOUT,
            )
            .await
            .map_err(|e| format!("requires Node {requirement}; {node} --version failed ({e})"))?;
        let text = match stream {
            ud_core::templates::Stream::Stdout => &out.stdout,
            ud_core::templates::Stream::Stderr => &out.stderr,
        };
        let version = (out.code == Some(0))
            .then(|| parser.parse(text))
            .flatten()
            .ok_or_else(|| {
                format!("requires Node {requirement}; {node} --version gave no version")
            })?;
        match ud_core::engine::node_satisfies(requirement, &version) {
            Ok(true) => Ok(ud_core::plan::EngineCheck {
                requirement: requirement.to_owned(),
                node_path: node,
                node_version: version,
                probe,
            }),
            Ok(false) => Err(format!(
                "requires Node {requirement}; npm runs on Node {version} at {node}"
            )),
            Err(e) => Err(format!("can't confirm its Node engine: {e}")),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("no records selected")]
    EmptyBasket,
    #[error("the catalog changed (expected revision {expected}, current {current}); review again")]
    Stale { expected: i64, current: i64 },
    #[error("unknown record {0:?}")]
    UnknownRecord(String),
    #[error("the catalog, scope or evidence changed while rendering; review again")]
    InputsChanged,
}

/// `(record, axis, published observation seq, probe_rev)` read by a render.
pub(crate) type Reads = Vec<(String, Axis, Option<i64>, Option<i64>)>;

fn scheme_name(s: ud_core::version::Scheme) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn step_env(env: &FixedEnv) -> StepEnv {
    StepEnv {
        path: env.path.clone(),
        lang: env.lang.clone(),
        home: env.home.clone(),
    }
}

/// `program` found through `path` (a fixed `PATH`): an absolute path to a
/// regular file this process's effective user may execute, or `None`.
/// Relative `PATH` entries are skipped; a program containing `/` must
/// itself be absolute. Local hosts run steps as this same user.
pub fn resolve_program(program: &str, path: &str) -> Option<String> {
    let executable = |p: &Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            && nix::unistd::faccessat(
                nix::fcntl::AT_FDCWD,
                p,
                nix::unistd::AccessFlags::X_OK,
                nix::fcntl::AtFlags::AT_EACCESS,
            )
            .is_ok()
    };
    if program.contains('/') {
        let p = Path::new(program);
        return (p.is_absolute() && executable(p)).then(|| program.to_owned());
    }
    path.split(':')
        .filter(|d| d.starts_with('/'))
        .map(|d| Path::new(d).join(program))
        .find(|p| executable(p))
        .map(|p| p.to_string_lossy().into_owned())
}

fn destination(store: &Store, h: &HostSpec) -> Result<(Destination, Option<String>), StoreError> {
    let identity = store.host_identity(&h.id)?;
    let mut d = Destination {
        host_id: h.id.clone(),
        transport: "local".into(),
        ssh_destination: None,
        ssh_user: None,
        ssh_host: None,
        ssh_port: None,
        host_key_fingerprint: None,
        identity_path: None,
        identity_fingerprint: None,
        effective_user: identity.as_ref().map(|i| i.user_name.clone()),
        effective_uid: identity.as_ref().map(|i| i.uid),
    };
    let mut not_ready = identity.is_none().then(|| {
        "the host's effective user was not observed yet; check its identity in Monitoring"
            .to_owned()
    });
    if let HostTransportKind::Ssh {
        identity,
        user,
        host,
        port,
    } = &h.transport
    {
        d.transport = "ssh".into();
        d.ssh_destination = Some(h.destination_display());
        d.ssh_user = Some(user.clone());
        d.ssh_host = Some(host.argv_form());
        d.ssh_port = Some(*port);
        d.host_key_fingerprint = store.host_key(&h.id)?.map(|k| k.fingerprint);
        if d.host_key_fingerprint.is_none() {
            not_ready = Some("the host key is not enrolled".into());
        }
        if let Some(i) = identity {
            d.identity_path = Some(i.to_string_lossy().into_owned());
            d.identity_fingerprint = std::fs::read_to_string(format!("{}.pub", i.display()))
                .ok()
                .and_then(|pubkey| {
                    let b64 = pubkey.split_whitespace().nth(1)?.to_owned();
                    crate::enroll::fingerprint(&b64)
                });
        }
    }
    Ok((d, not_ready))
}

fn probe_spec(t: &Template, reg: &ProbeRegistry, env: &FixedEnv) -> Option<ProbeSpec> {
    Some(match render(t, reg).ok()? {
        Rendered::Argv {
            argv,
            parser,
            stream,
        } => ProbeSpec::Argv {
            template: t.rev(),
            argv,
            parser,
            stream,
            env: step_env(env),
        },
        Rendered::HttpGet { url, pointer } => ProbeSpec::HttpGet {
            template: t.rev(),
            url,
            pointer,
        },
        // File-based readers give `metadata_only` evidence (DESIGN 3.7), so
        // they are never a plan's verification probe.
        Rendered::FileRead { .. } | Rendered::AptEvidence { .. } => return None,
    })
}

async fn render_item(
    ctx: &RenderContext<'_>,
    cat: &Catalog,
    r: &Record,
    reg: &ProbeRegistry,
    reads: &mut Reads,
) -> Result<PlanItem, RenderError> {
    let store = ctx.store;
    let host = cat
        .host(&r.host)
        .ok_or_else(|| RenderError::UnknownRecord(r.id.clone()))?;
    let (dest, dest_reason) = destination(store, host)?;
    let in_scope = store.scope()?.in_scope(&r.id);
    let (inst, up) = if in_scope {
        (
            store.published(&r.id, Axis::Installed)?,
            store.published(&r.id, Axis::Upstream)?,
        )
    } else {
        (None, None)
    };
    reads.push((
        r.id.clone(),
        Axis::Installed,
        inst.as_ref().map(|o| o.seq),
        store.probe_rev(&r.id, Axis::Installed)?,
    ));
    reads.push((
        r.id.clone(),
        Axis::Upstream,
        up.as_ref().map(|o| o.seq),
        store.probe_rev(&r.id, Axis::Upstream)?,
    ));
    let row = derive(
        r,
        inst.as_ref(),
        up.as_ref(),
        &Decision {
            now: ctx.clock.now_utc(),
            in_scope,
            fresh: Freshness::product_default(),
        },
    );
    let plan = r.update_plan.as_ref();
    let guarantee = plan.and_then(|p| p.guarantee());
    let (mut not_ready, unpinned_kind) = match readiness(&row, r, cat) {
        Readiness::Ready => (None, None),
        Readiness::Unpinned(k) => (None, Some(k)),
        Readiness::NotReady(reason) => (Some(reason), None),
    };
    if not_ready.is_none() {
        not_ready = dest_reason;
    }
    let obs_ref = |o: &Option<ud_core::evidence::Observation>| {
        o.as_ref().map(|o| ObsRef {
            seq: o.seq,
            observed_at: o.obs.finished_at,
            observed_path: o.obs.observed_path.clone(),
        })
    };
    let mut item = PlanItem {
        record_id: r.id.clone(),
        name: r.name.clone(),
        not_ready,
        destination: dest,
        installed_version: row.installed.version.clone(),
        installed_obs: obs_ref(&inst),
        upstream_obs: obs_ref(&up),
        target_version: row.eligible_update.clone(),
        scheme: r.upstream.as_ref().map(|u| scheme_name(u.scheme)),
        channel: r.upstream.as_ref().map(|u| u.channel.to_string()),
        guarantee: guarantee.map(Into::into),
        steps: Vec::new(),
        artifact: None,
        restart: plan.map(|p| p.restart.clone()).unwrap_or_default(),
        coordination_group: r.coordination_group.clone(),
        coordination_members: cat.coordination_members(r),
        parent: r.parent.clone(),
        probes: {
            let installed = r
                .installed
                .as_ref()
                .and_then(|t| probe_spec(t, reg, ctx.env));
            ProbeSpecs {
                verify: installed.clone(),
                installed,
            }
        },
        probe_rev: store.probe_rev(&r.id, Axis::Installed)?,
        unpinned: None,
        engine: None,
        inherited: Vec::new(),
    };
    if item.not_ready.is_some() {
        return Ok(item);
    }
    if let Some(kind) = unpinned_kind {
        if let Err(reason) = unpinned::render(ctx, cat, r, kind, &mut item, reads)? {
            item.not_ready = Some(format!("Not selectable: {reason}"));
            item.steps.clear();
            item.unpinned = None;
        }
        return Ok(item);
    }
    // Only approval-ready rows reach here: built-in steps with enforced
    // artifacts on hosts that can receive them. Everything that can be
    // checked without the network is checked before anything is fetched
    // (review P15-C4); a plan has one artifact per item (P15-C2).
    let target = item
        .target_version
        .clone()
        .expect("approval-ready rows have an eligible update");
    let steps = plan.map(|p| p.steps.as_slice()).unwrap_or_default();
    let refuse =
        |item: &mut PlanItem, m: String| item.not_ready = Some(format!("Not selectable: {m}"));
    let [step @ Template::NpmGlobalInstall { package }] = steps else {
        match steps {
            [_, _, ..] => refuse(
                &mut item,
                "more than one update step is not supported yet".into(),
            ),
            [other] => refuse(
                &mut item,
                format!("rendering {} is not available yet", other.name()),
            ),
            [] => refuse(&mut item, "no update step".into()),
        }
        return Ok(item);
    };
    let Some(npm_exe) = resolve_program("npm", &ctx.env.path) else {
        refuse(&mut item, "npm was not found on the host's PATH".into());
        return Ok(item);
    };
    let node = NodeOf {
        host,
        npm_exe: &npm_exe,
        reg,
    };
    match npm::resolve(ctx, &node, package, &target).await? {
        Ok((artifact, path, engine)) => {
            item.engine = engine;
            item.steps.push(PlanStep {
                template: step.rev(),
                resource: step.resource_key(&r.host),
                argv: vec![npm_exe, "install".into(), "--global".into(), path],
                env: step_env(ctx.env),
            });
            item.artifact = Some(artifact);
        }
        Err(reason) => refuse(&mut item, reason),
    }
    Ok(item)
}

/// Renders the plan for `basket` (record IDs) against catalog revision
/// `catalog_rev`, stores it as the current plan and returns it.
pub async fn render_plan(
    ctx: &RenderContext<'_>,
    basket: &[String],
    catalog_rev: i64,
) -> Result<RenderedPlan, RenderError> {
    if basket.is_empty() {
        return Err(RenderError::EmptyBasket);
    }
    let (current, cat) = ctx.store.current_catalog()?.ok_or(RenderError::Stale {
        expected: catalog_rev,
        current: 0,
    })?;
    if current != catalog_rev {
        return Err(RenderError::Stale {
            expected: catalog_rev,
            current,
        });
    }
    // A record whose remedy has open obligations updates by the remedy's
    // steps (DESIGN 5.3 point 9), and every item for it inherits them.
    // Each record's obligations are read once; they decide both, and the
    // save checks they are unchanged (review P85-C1).
    let mut obligations = BTreeMap::new();
    for id in basket {
        obligations.insert(id.clone(), ctx.store.open_remedy_obligations(id)?);
    }
    let open: BTreeSet<(String, String)> = obligations
        .iter()
        .flat_map(|(record, o)| o.iter().map(|(remedy, _)| (record.clone(), remedy.clone())))
        .collect();
    let cat = cat.with_open_remedies(&open);
    let reg = ProbeRegistry::builtin();
    let scope_rev = ctx.store.scope()?.rev;
    let mut reads = Reads::new();
    let mut items = Vec::new();
    for id in basket {
        let r = cat
            .record(id)
            .ok_or_else(|| RenderError::UnknownRecord(id.clone()))?;
        let mut item = render_item(ctx, &cat, r, &reg, &mut reads).await?;
        item.inherited = obligations
            .get(id)
            .into_iter()
            .flatten()
            .map(|(_, o)| o.clone())
            .collect();
        items.push(item);
    }
    // Downloads take time: evidence that aged past the approval window
    // meanwhile no longer supports a ready row (review P15-C1).
    let now = ctx.clock.now_utc();
    let window = Freshness::product_default().approval;
    for item in items.iter_mut().filter(|i| i.not_ready.is_none()) {
        let mut obs = vec![&item.installed_obs, &item.upstream_obs];
        if let Some(u) = &item.unpinned {
            obs.extend(u.effect_members.iter().map(|m| &m.installed_obs));
        }
        let aged = obs.iter().any(|o| {
            o.as_ref()
                .is_none_or(|o| o.observed_at > now || now - o.observed_at > window)
        });
        if aged {
            item.not_ready = Some(
                "Not selectable: the evidence aged past the approval window while rendering; re-check this item"
                    .into(),
            );
        }
    }
    let plan = RenderedPlan {
        plan_id: ud_store::new_plan_id()?,
        catalog_rev,
        scope_rev,
        rendered_at: now,
        app_build: APP_BUILD.to_owned(),
        items,
    };
    // Saved only if nothing the render read changed meanwhile.
    let inputs = ud_store::PlanInputs {
        catalog_rev,
        scope_rev,
        reads,
        obligations: obligations
            .into_iter()
            .map(|(record, o)| (record, o.into_iter().map(|(_, o)| o.id).collect()))
            .collect(),
    };
    ctx.store
        .save_plan_checked(&plan, &inputs)
        .map_err(|e| match e {
            ud_store::SavePlanError::InputsChanged => RenderError::InputsChanged,
            ud_store::SavePlanError::Store(s) => RenderError::Store(s),
        })?;
    Ok(plan)
}
