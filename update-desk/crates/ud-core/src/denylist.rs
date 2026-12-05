//! The exploration denylist (DESIGN 7.8): the paths discovery never lists
//! or reads, and, since owner decision 53, the paths no assistant card's
//! installed reader may read (DESIGN 14.2 step 2). One matcher for both,
//! so a path exploration refuses is a path the checker refuses. The
//! matcher itself is `ud_root_proto::denylist`, so the root wrapper holds
//! its own `dist-info` derivation to it too (review P246-C4).

use std::path::Path;

pub use ud_root_proto::denylist::{BUILTIN_DENYLIST, Denylist, DenylistError, glob, glob_ends};

/// The metadata files exploration reads without the owner's consent,
/// returning their known fields only (DESIGN 7.8). Since owner decision 53
/// they are also the only files an assistant card's `file_version` reader
/// may read (DESIGN 14.2 step 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataFile {
    PackageJson,
    Pyproject,
    DistInfoMetadata,
    CargoToml,
    Version,
    Changelog,
    FrontMatter,
    PluginJson,
    Compose,
}

/// Which metadata file `path` names, by its file name (and, for
/// `METADATA`, its `*.dist-info` parent); `None` for any other file.
pub fn metadata_file(path: &Path) -> Option<MetadataFile> {
    let name = path.file_name()?.to_str()?;
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("");
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    Some(match name {
        "package.json" => MetadataFile::PackageJson,
        "pyproject.toml" => MetadataFile::Pyproject,
        "METADATA" if parent.ends_with(".dist-info") => MetadataFile::DistInfoMetadata,
        "Cargo.toml" => MetadataFile::CargoToml,
        "plugin.json" => MetadataFile::PluginJson,
        "SKILL.md" => MetadataFile::FrontMatter,
        "compose.yaml" | "compose.yml" | "docker-compose.yaml" | "docker-compose.yml" => {
            MetadataFile::Compose
        }
        _ if stem == "VERSION" => MetadataFile::Version,
        _ if ["CHANGELOG", "CHANGES", "HISTORY", "NEWS"].contains(&stem) => MetadataFile::Changelog,
        _ => return None,
    })
}

/// The SHA-256 of the effective denylist, the built-in patterns and the
/// owner's `owner` patterns for a host, as [`Denylist::new`] normalises
/// them (review P244-C5). A checker answer holds only while the host's
/// effective denylist has this hash, so tightening it makes the answers
/// before it unusable until a re-check. Patterns that do not parse hash as
/// such, never as the built-in list alone.
pub fn effective_sha256(owner: &[String]) -> String {
    use sha2::{Digest, Sha256};
    // The owner's patterns as a set (review P246's note): normalised,
    // sorted and without duplicates, so a rearrangement retires nothing. A
    // change to the built-in patterns needs a checker-version bump, since
    // both sides of a comparison rebuild them from this executable.
    let text = match Denylist::new(owner) {
        Ok(d) => {
            let (builtin, own) = d.patterns().split_at(BUILTIN_DENYLIST.len());
            let mut own = own.to_vec();
            own.sort();
            own.dedup();
            serde_json::to_string(&(builtin, own)).unwrap_or_default()
        }
        Err(_) => format!(
            "invalid:{}",
            serde_json::to_string(owner).unwrap_or_default()
        ),
    };
    Sha256::digest(format!("denylist2:{text}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
