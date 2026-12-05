//! GitHub releases. Drafts are skipped; a leading `v` is stripped from tags
//! such as `v3.5.0`; the prerelease flag is kept. The stored evidence is the
//! projection of every page as one array, not the pages themselves: the
//! release list of a large project is several MiB per check.

use serde::Deserialize;
use serde_json::{Map, Value};
use ud_core::version::Release;

use super::Endpoints;

pub(super) const ACCEPT: &str = "application/vnd.github+json";

pub(super) fn url(ep: &Endpoints, repo: &str) -> String {
    format!(
        "{}/repos/{repo}/releases?per_page=100",
        ep.github.trim_end_matches('/')
    )
}

/// The fields kept from one release. Assets are skipped; the release text
/// goes to the notes, not to the evidence. An entry that is not a JSON
/// object (including an array, which a derived deserializer would accept
/// positionally) fails the whole page.
#[derive(Deserialize)]
struct Entry {
    tag_name: Option<Value>,
    draft: Option<Value>,
    prerelease: Option<Value>,
    published_at: Option<Value>,
    html_url: Option<Value>,
    body: Option<Value>,
}

/// One page: its releases, the projected entries to store as evidence (the
/// fields above that are present, the text excepted), and each published
/// release's whole text as its notes (PLAN Task 20; DESIGN 3.2).
pub(super) fn parse(body: &[u8]) -> Option<(Vec<Release>, Vec<Value>, Vec<super::FetchedNote>)> {
    let entries: Vec<super::ObjectOnly<Entry>> = serde_json::from_slice(body).ok()?;
    let mut releases = Vec::new();
    let mut notes = Vec::new();
    let mut projected = Vec::with_capacity(entries.len());
    for super::ObjectOnly(e) in entries {
        if e.draft.as_ref().and_then(Value::as_bool) != Some(true)
            && let Some(tag) = e.tag_name.as_ref().and_then(Value::as_str)
        {
            let version = match tag.strip_prefix('v') {
                Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest,
                _ => tag,
            };
            releases.push(Release {
                version: version.to_owned(),
                tags: Vec::new(),
                prerelease: e.prerelease.as_ref().and_then(Value::as_bool) == Some(true),
                yanked: false,
            });
            // Whole: it is redacted before it is cut (review P61-C1).
            if let Some(text) = e.body.as_ref().and_then(Value::as_str)
                && !text.trim().is_empty()
            {
                notes.push(super::FetchedNote {
                    version: version.to_owned(),
                    url: e
                        .html_url
                        .as_ref()
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    body: text.to_owned(),
                });
            }
        }
        let mut m = Map::new();
        for (key, value) in [
            ("tag_name", e.tag_name),
            ("draft", e.draft),
            ("prerelease", e.prerelease),
            ("published_at", e.published_at),
            ("html_url", e.html_url),
        ] {
            if let Some(v) = value {
                m.insert(key.into(), v);
            }
        }
        projected.push(Value::Object(m));
    }
    Some((releases, projected, notes))
}
