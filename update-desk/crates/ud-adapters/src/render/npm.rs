//! `npm_global_install` artifacts (DESIGN 4.2): the exact version's
//! tarball, downloaded at render time, checked against the registry's
//! SHA-512 `integrity` and stored under `artifacts/<sha512>.tgz`. The step
//! installs that local file. Dependencies are still resolved by npm at
//! install time (`enforced_top_level`).

use base64::Engine;
use serde::Deserialize;
use ud_core::plan::Artifact;

use super::{NodeOf, RenderContext, RenderError};
use crate::fetch::DEFAULT_MAX_BYTES;
use ud_core::plan::EngineCheck;

/// Body cap for one tarball.
pub const TARBALL_MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct VersionDoc {
    name: String,
    version: String,
    dist: Dist,
    /// Any shape: legacy packages list engines as strings.
    #[serde(default)]
    engines: Option<serde_json::Value>,
}

/// The version's `engines.node`, if it declares one. An object with a
/// non-string `node`, or anything but an object or a list, is unreadable.
/// A legacy list (`["node >= 0.8"]`) gives its `node` entry.
fn node_requirement(engines: &Option<serde_json::Value>) -> Result<Option<String>, String> {
    use serde_json::Value;
    match engines {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => match m.get("node") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err("its engines.node is not text".into()),
        },
        Some(Value::Array(a)) => {
            let mut found = None;
            for e in a {
                let Value::String(s) = e else {
                    return Err("its engines list is unreadable".into());
                };
                if let Some(r) = s.trim().strip_prefix("node") {
                    if found.is_some() {
                        return Err("its engines list names node twice".into());
                    }
                    found = Some(r.trim().to_owned());
                }
            }
            Ok(found)
        }
        Some(_) => Err("its engines field is unreadable".into()),
    }
}

#[derive(Deserialize)]
struct Dist {
    tarball: String,
    integrity: Option<String>,
}

fn origin(u: &url::Url) -> (String, Option<String>, Option<u16>) {
    (
        u.scheme().to_owned(),
        u.host_str().map(str::to_owned),
        u.port_or_known_default(),
    )
}

/// The SHA-512 digests an SRI `integrity` value lists.
fn sha512_digests(integrity: &str) -> Vec<Vec<u8>> {
    integrity
        .split_whitespace()
        .filter_map(|e| e.strip_prefix("sha512-"))
        .filter_map(|b| {
            // An SRI option suffix (`?…`) is not part of the digest.
            let b = b.split('?').next()?;
            base64::engine::general_purpose::STANDARD.decode(b).ok()
        })
        .filter(|d| d.len() == 64)
        .collect()
}

/// Resolves `package@version`. The outer error is a storage failure; the
/// inner one is why the row cannot be approved.
pub(super) async fn resolve(
    ctx: &RenderContext<'_>,
    node: &NodeOf<'_>,
    package: &str,
    version: &str,
) -> Result<Result<(Artifact, String, Option<EngineCheck>), String>, RenderError> {
    if version.is_empty()
        || version.len() > 256
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
    {
        return Ok(Err(format!("version {version:?} cannot name a tarball")));
    }
    let base = ctx.endpoints.npm.trim_end_matches('/');
    let metadata_url = format!("{base}/{}/{version}", package.replace('/', "%2F"));
    let Ok(base_url) = url::Url::parse(base) else {
        return Ok(Err("the npm registry address is invalid".into()));
    };
    let doc = match ctx
        .fetch
        .get(&metadata_url, "application/json", DEFAULT_MAX_BYTES)
        .await
    {
        Ok(r) if r.status == 200 => r.body,
        Ok(r) => {
            return Ok(Err(format!(
                "the registry answered {} for {package}@{version}",
                r.status
            )));
        }
        Err(e) => {
            return Ok(Err(format!(
                "could not read {package}@{version} from the registry ({e})"
            )));
        }
    };
    let Ok(doc) = serde_json::from_slice::<VersionDoc>(&doc) else {
        return Ok(Err(
            "the registry's version document could not be read".into()
        ));
    };
    if doc.name != package || doc.version != version {
        return Ok(Err(
            "the registry's version document names another package or version".into(),
        ));
    }
    // Owner decision 16: checked before anything is downloaded.
    let engine = match node_requirement(&doc.engines) {
        Ok(None) => None,
        Ok(Some(req)) => match node.check(ctx, &req).await {
            Ok(e) => Some(e),
            Err(why) => return Ok(Err(format!("{package}@{version} {why}"))),
        },
        Err(why) => {
            return Ok(Err(format!(
                "can't confirm the Node engine of {package}@{version}: {why}"
            )));
        }
    };
    let Some(integrity) = doc.dist.integrity else {
        return Ok(Err(
            "the registry gives no SHA-512 integrity for this version".into(),
        ));
    };
    let digests = sha512_digests(&integrity);
    if digests.is_empty() {
        return Ok(Err(
            "the registry gives no SHA-512 integrity for this version".into(),
        ));
    }
    // The tarball must come from the registry itself; a metadata document
    // cannot send the download elsewhere.
    let tarball_ok = url::Url::parse(&doc.dist.tarball).is_ok_and(|u| {
        origin(&u) == origin(&base_url) && u.username().is_empty() && u.password().is_none()
    });
    if !tarball_ok {
        return Ok(Err("the tarball address is not on the npm registry".into()));
    }
    let bytes = match ctx
        .fetch
        .get(
            &doc.dist.tarball,
            "application/octet-stream",
            TARBALL_MAX_BYTES,
        )
        .await
    {
        Ok(r) if r.status == 200 => r.body,
        Ok(r) => {
            return Ok(Err(format!(
                "the registry answered {} for the tarball",
                r.status
            )));
        }
        Err(e) => return Ok(Err(format!("could not download the tarball ({e})"))),
    };
    let actual = {
        use sha2::{Digest, Sha512};
        Sha512::digest(&bytes).to_vec()
    };
    if !digests.contains(&actual) {
        return Ok(Err(
            "the downloaded tarball does not match the registry's integrity".into(),
        ));
    }
    let (sha512, path) = ctx.store.put_artifact(&bytes, "tgz")?;
    let path = path.to_string_lossy().into_owned();
    Ok(Ok((
        Artifact {
            sha512,
            path: path.clone(),
            size: bytes.len() as u64,
            metadata_url,
            tarball_url: doc.dist.tarball,
            integrity,
        },
        path,
        engine,
    )))
}
