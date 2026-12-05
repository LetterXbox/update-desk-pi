//! PyPI JSON API. A release whose files are all yanked, or that has no
//! files, is never a candidate.

use serde_json::Value;
use ud_core::version::Release;

use super::Endpoints;

pub(super) fn url(ep: &Endpoints, package: &str) -> String {
    format!("{}/pypi/{package}/json", ep.pypi.trim_end_matches('/'))
}

pub(super) fn parse(body: &[u8]) -> Option<Vec<Release>> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let releases = v.get("releases")?.as_object()?;
    Some(
        releases
            .iter()
            .map(|(ver, files)| {
                let files = files.as_array().map(Vec::as_slice).unwrap_or(&[]);
                let all_yanked = files
                    .iter()
                    .all(|f| f.get("yanked").and_then(Value::as_bool) == Some(true));
                Release {
                    version: ver.clone(),
                    tags: Vec::new(),
                    prerelease: false,
                    yanked: files.is_empty() || all_yanked,
                }
            })
            .collect(),
    )
}
