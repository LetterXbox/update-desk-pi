//! npm registry: abbreviated package metadata. Dist-tags become release
//! tags, so a record following `latest` sees exactly the tagged version.
//!
//! Popular packages publish abbreviated documents of several MiB (about
//! 9 MiB for `typescript` in October 2026), so npm has its own body cap,
//! and the stored evidence is the parser's projection of the document
//! rather than the document itself (DESIGN 3.2).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};
use ud_core::version::Release;

use super::Endpoints;

/// Body cap for npm documents.
pub(super) const MAX_BYTES: usize = 32 * 1024 * 1024;

pub(super) const ACCEPT: &str =
    "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// `@scope/name` is one path segment with the slash encoded.
pub(super) fn url(ep: &Endpoints, package: &str) -> String {
    format!(
        "{}/{}",
        ep.npm.trim_end_matches('/'),
        package.replace('/', "%2F")
    )
}

/// The fields the parser reads. Version metadata is skipped, not kept.
#[derive(Deserialize)]
struct Document {
    name: Option<Value>,
    modified: Option<Value>,
    #[serde(rename = "dist-tags")]
    dist_tags: Option<Value>,
    versions: BTreeMap<String, IgnoredAny>,
}

/// The releases, and the evidence to store: a JSON document with `name`,
/// `modified`, `dist-tags` and the version keys (each mapped to `{}`),
/// keys sorted. Parsing the projection again gives the same releases and
/// the same projection.
pub(super) fn parse(body: &[u8]) -> Option<(Vec<Release>, Vec<u8>)> {
    let super::ObjectOnly(doc): super::ObjectOnly<Document> = serde_json::from_slice(body).ok()?;
    let mut tags: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    if let Some(dt) = doc.dist_tags.as_ref().and_then(Value::as_object) {
        for (tag, ver) in dt {
            if let Some(ver) = ver.as_str() {
                tags.entry(ver).or_default().push(tag.clone());
            }
        }
    }
    let releases = doc
        .versions
        .keys()
        .map(|ver| Release {
            version: ver.clone(),
            tags: tags.get(ver.as_str()).cloned().unwrap_or_default(),
            prerelease: false,
            yanked: false,
        })
        .collect();
    let mut projection = Map::new();
    for (key, value) in [
        ("name", doc.name),
        ("modified", doc.modified),
        ("dist-tags", doc.dist_tags),
    ] {
        if let Some(v) = value {
            projection.insert(key.into(), v);
        }
    }
    projection.insert(
        "versions".into(),
        Value::Object(
            doc.versions
                .into_keys()
                .map(|v| (v, Value::Object(Map::new())))
                .collect(),
        ),
    );
    let evidence = serde_json::to_vec(&Value::Object(projection)).ok()?;
    Some((releases, evidence))
}
