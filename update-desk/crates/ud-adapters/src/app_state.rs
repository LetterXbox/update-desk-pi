//! Self-updating and vendor-release apps (DESIGN 3.7.4, PLAN Task 21c):
//! the installed version is read from the app's own files under the read
//! contract (DESIGN 3.7.0). The app never runs. The evidence is
//! `metadata_only`.

use serde_json::Value;
use ud_core::templates::Template;
use ud_read::{Extract, Failure, Field, JsonKind, Kind, Op, OpResult, Outcome};

use crate::readers::{ReadError, Reader, Reading, unknown};

/// A runtime state file is read only up to this size.
pub const STATE_CAP: u64 = 64 * 1024;
/// A release manifest is read only up to this size.
pub const MANIFEST_CAP: u64 = 1536 * 1024;
/// The launcher's first line is looked for within these bytes.
pub const LAUNCHER_READ: u64 = 64;
/// What a launcher's first line must be.
pub const LAUNCHER_LINE: &str = "#!/bin/sh";

/// A version token: `^[0-9A-Za-z][0-9A-Za-z.+_-]{0,63}$`, without `..`.
pub fn version_token_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(c))
        && !v.contains("..")
}

/// A field that is present and not `null`.
fn given<'f>(fields: &'f [Field], pointer: &str) -> Option<&'f Value> {
    fields
        .iter()
        .find(|f| f.pointer == pointer)
        .filter(|f| f.present && !f.value.is_null())
        .map(|f| &f.value)
}

fn read_json(path: String, cap: u64, pointers: &[&str]) -> Op {
    Op::Read {
        path,
        cap,
        extract: Extract::JsonPointers {
            pointers: pointers.iter().map(|p| (*p).to_owned()).collect(),
        },
    }
}

/// The JSON fields read, or why not.
fn fields(r: &OpResult) -> Result<(JsonKind, &[Field]), Failure> {
    match r {
        OpResult::Ok(Outcome::Fields { document, fields }) => Ok((*document, fields)),
        OpResult::Err(f) => Err(*f),
        OpResult::Ok(_) => Err(Failure::Io),
    }
}

/// `runtime_state_version` (DESIGN 3.7.4): the active version from the
/// runtime state file, an `update` only if committed to that version, and
/// that version's program present as a regular file reached without a
/// link.
pub async fn runtime_state_version(r: &Reader<'_>, t: &Template) -> Result<Reading, ReadError> {
    let Template::RuntimeStateVersion {
        state_root,
        state_file,
        versions_root,
        bin,
    } = t
    else {
        return Ok(unknown("parse_failed", "not a runtime state reader"));
    };
    let res = match r
        .ask(
            state_root,
            vec![read_json(
                state_file.clone(),
                STATE_CAP,
                &[
                    "/activeVersion",
                    "/update",
                    "/update/status",
                    "/update/targetVersion",
                ],
            )],
        )
        .await
    {
        Err(ReadError::Root(_, Failure::NotFound)) => return Ok(Reading::NotInstalled),
        Err(ReadError::Root(_, f)) => return Ok(unknown("partial", format!("{state_root}: {f}"))),
        r => r?,
    };
    let (doc, f) = match fields(&res[0]) {
        Ok(x) => x,
        Err(Failure::NotFound) => return Ok(Reading::NotInstalled),
        Err(e @ (Failure::Unparsable | Failure::TooLarge)) => {
            return Ok(unknown("parse_failed", format!("{state_file}: {e}")));
        }
        Err(e) => return Ok(unknown("partial", format!("{state_file}: {e}"))),
    };
    if doc != JsonKind::Object {
        return Ok(unknown("parse_failed", "the state is not a JSON object"));
    }
    let Some(active) = given(f, "/activeVersion")
        .and_then(Value::as_str)
        .filter(|v| version_token_ok(v))
    else {
        return Ok(unknown("parse_failed", "activeVersion is not a version"));
    };
    if let Some(u) = given(f, "/update") {
        if !u.is_object() {
            return Ok(unknown("parse_failed", "update is not an object"));
        }
        if given(f, "/update/status").and_then(Value::as_str) != Some("committed") {
            return Ok(unknown("uncertain", "an update is not committed"));
        }
        if given(f, "/update/targetVersion").and_then(Value::as_str) != Some(active) {
            return Ok(unknown(
                "parse_failed",
                "the committed update targets another version",
            ));
        }
    }
    match listed_dir(r, versions_root, "", active).await {
        Ok(Ok(())) => {}
        Ok(Err(why)) => return Ok(unknown("uncertain", why)),
        Err(ReadError::Root(_, f)) => {
            return Ok(unknown("partial", format!("{versions_root}: {f}")));
        }
        Err(e) => return Err(e),
    }
    let program = format!("{active}/{bin}");
    let res = match r
        .ask(
            versions_root,
            vec![Op::Stat {
                path: program.clone(),
            }],
        )
        .await
    {
        Err(ReadError::Root(_, f)) => {
            return Ok(unknown("partial", format!("{versions_root}: {f}")));
        }
        r => r?,
    };
    match &res[0] {
        OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::File => {
            Ok(Reading::Version(active.to_owned()))
        }
        OpResult::Ok(Outcome::Entry(e)) => Ok(unknown(
            "uncertain",
            format!("{program} is a {:?}, not a regular file", e.kind),
        )),
        OpResult::Err(e) => Ok(unknown("uncertain", format!("{program}: {e}"))),
        OpResult::Ok(_) => Ok(unknown("partial", "unexpected answer")),
    }
}

/// Whether `name` is among the names exploration's bounded listing of
/// `dir` beneath `root` returns, as a directory (review P248-C4): the
/// directory is listed whole, it holds at most [`crate::explore::LIST_MAX`]
/// entries, hidden ones included, so that listing returns every name, and
/// `name` is one of them. `Err` is the reason it is not.
async fn listed_dir(
    r: &Reader<'_>,
    root: &str,
    dir: &str,
    name: &str,
) -> Result<Result<(), String>, ReadError> {
    let cap = u32::try_from(crate::explore::LIST_MAX + 1).unwrap_or(u32::MAX);
    let res = r
        .ask(
            root,
            vec![Op::Enumerate {
                path: dir.to_owned(),
                depth: 0,
                per_dir_cap: cap,
                total_cap: cap,
            }],
        )
        .await?;
    let l = match &res[0] {
        OpResult::Ok(Outcome::Listing(l)) => l,
        OpResult::Err(e) => return Ok(Err(format!("{dir}: {e}"))),
        OpResult::Ok(_) => return Ok(Err("unexpected answer".into())),
    };
    if !l.complete() || l.entries.len() > crate::explore::LIST_MAX {
        return Ok(Err(format!(
            "{dir} holds more entries than exploration lists"
        )));
    }
    let want = if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    };
    if l.entries
        .iter()
        .any(|e| e.path == want && e.kind == Kind::Dir)
    {
        Ok(Ok(()))
    } else {
        Ok(Err(format!("{name} is not a directory listed there")))
    }
}

/// The version of a release directory named `<X.Y.Z>-<12 hex>`.
fn release_version(name: &str) -> Option<&str> {
    let (version, id) = name.rsplit_once('-')?;
    let parts: Vec<&str> = version.split('.').collect();
    let ok = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|c| c.is_ascii_digit()))
        && id.len() == 12
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    ok.then_some(version)
}

/// `release_link_version` (DESIGN 3.7.4): `current` must link to exactly
/// `releases/<X.Y.Z>-<12 hex>`; that release's manifest must state format
/// 1, the expected platform and the same version; its launcher must begin
/// with `#!/bin/sh`.
pub async fn release_link_version(r: &Reader<'_>, t: &Template) -> Result<Reading, ReadError> {
    let Template::ReleaseLinkVersion {
        prefix,
        platform,
        manifest,
        launcher,
    } = t
    else {
        return Ok(unknown("parse_failed", "not a release link reader"));
    };
    let res = match r
        .ask(
            prefix,
            vec![Op::Readlink {
                path: "current".into(),
            }],
        )
        .await
    {
        Err(ReadError::Root(_, Failure::NotFound)) => return Ok(Reading::NotInstalled),
        Err(ReadError::Root(_, f)) => return Ok(unknown("partial", format!("{prefix}: {f}"))),
        r => r?,
    };
    let link = match &res[0] {
        OpResult::Ok(Outcome::Link { target }) => target.clone(),
        OpResult::Err(Failure::NotFound) => return Ok(Reading::NotInstalled),
        OpResult::Err(Failure::NotASymlink) => {
            return Ok(unknown("parse_failed", "current is not a link"));
        }
        OpResult::Err(e) => return Ok(unknown("partial", format!("current: {e}"))),
        OpResult::Ok(_) => return Ok(unknown("partial", "unexpected answer")),
    };
    let Some((name, version)) = link
        .strip_prefix("releases/")
        .filter(|n| !n.contains('/'))
        .and_then(|n| Some((n, release_version(n)?)))
    else {
        return Ok(unknown(
            "parse_failed",
            "current does not link to releases/<version>-<id>",
        ));
    };
    if let Err(why) = listed_dir(r, prefix, "releases", name).await? {
        return Ok(unknown("uncertain", why));
    }
    let res = r
        .ask(
            prefix,
            vec![
                read_json(
                    format!("releases/{name}/{manifest}"),
                    MANIFEST_CAP,
                    &["/format", "/platform", "/version"],
                ),
                Op::FirstLine {
                    path: format!("releases/{name}/{launcher}"),
                    read: LAUNCHER_READ,
                    line: LAUNCHER_LINE.into(),
                },
            ],
        )
        .await?;
    let (doc, f) = match fields(&res[0]) {
        Ok(x) => x,
        Err(e) => return Ok(unknown("parse_failed", format!("the manifest: {e}"))),
    };
    if doc != JsonKind::Object
        || given(f, "/format").and_then(Value::as_u64) != Some(1)
        || given(f, "/platform").and_then(Value::as_str) != Some(platform.as_str())
        || given(f, "/version").and_then(Value::as_str) != Some(version)
    {
        return Ok(unknown(
            "parse_failed",
            "the manifest's format, platform or version does not match",
        ));
    }
    match &res[1] {
        OpResult::Ok(Outcome::FirstLine { matches: true }) => {
            Ok(Reading::Version(version.to_owned()))
        }
        OpResult::Ok(_) => Ok(unknown(
            "parse_failed",
            "the launcher does not begin with #!/bin/sh",
        )),
        OpResult::Err(e) => Ok(unknown("parse_failed", format!("the launcher: {e}"))),
    }
}
