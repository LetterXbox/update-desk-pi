//! An account npm item's bin links (DESIGN 14.5 *Restore material, by
//! kind*): the names the installed and the candidate manifests declare,
//! each one plain path component in the prefix's `bin`.

use serde_json::Value;

/// The most of a manifest the desk reads.
pub const MANIFEST_LIMIT: usize = 1024 * 1024;

/// The bin link names `manifest` declares for `package`, sorted: the keys
/// of an object `bin`, or the package's name after its scope for a string
/// `bin`. Refused: a name outside
/// [`ud_root_proto::kinds::npm_bin_name_ok`], a `bin` of another type, or a
/// `directories.bin` without a `bin`, whose names npm takes from the
/// package's files.
pub fn bin_names(package: &str, manifest: &Value) -> Result<Vec<String>, String> {
    let refused = |why: &str| Err(format!("the bin links of {package} cannot be named: {why}"));
    let mut names: Vec<String> = match manifest.get("bin") {
        None | Some(Value::Null) => {
            if manifest
                .get("directories")
                .and_then(|d| d.get("bin"))
                .is_some()
            {
                return refused("its manifest names a bin directory");
            }
            Vec::new()
        }
        Some(Value::String(_)) => {
            vec![package.rsplit('/').next().unwrap_or(package).to_owned()]
        }
        Some(Value::Object(o)) => o.keys().cloned().collect(),
        Some(_) => return refused("its manifest's bin is neither a name nor a table"),
    };
    if names
        .iter()
        .any(|n| !ud_root_proto::kinds::npm_bin_name_ok(n))
    {
        return refused("a name is not one plain path component");
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// The bin link names of the installed package, from its `package.json`.
pub fn installed(package: &str, text: &str) -> Result<Vec<String>, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v @ Value::Object(_)) => bin_names(package, &v),
        _ => Err(format!(
            "the installed package.json of {package} is not a JSON object"
        )),
    }
}

/// The registry's document for exactly `version` of `package` under the
/// frozen `registry` (one trailing `/`): `<registry><name>/<version>`, a
/// scoped name's `/` escaped as `%2f`, as npm's own registry client asks
/// for it. Refused: a name or version outside npm's grammar, or a registry
/// that is not an `http` or `https` address ending in `/`.
pub fn version_document_url(
    registry: &str,
    package: &str,
    version: &str,
) -> Result<String, String> {
    if !(registry.starts_with("https://") || registry.starts_with("http://"))
        || !registry.ends_with('/')
        || registry
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(format!(
            "the registry {registry} is not an address the desk reads"
        ));
    }
    if !ud_root_proto::grammar::npm_package_ok(package) {
        return Err(format!("{package} is not an npm package name"));
    }
    if !ud_root_proto::grammar::npm_version_ok(version) || version.contains('+') {
        return Err(format!(
            "{version} is not an exact npm version the desk reads"
        ));
    }
    Ok(format!(
        "{registry}{}/{version}",
        package.replace('/', "%2f")
    ))
}

/// The candidate's bin link names from the registry's document for exactly
/// `version`: a JSON object whose `name` is `package` and whose `version`
/// is `version`, its `bin` read as [`bin_names`] reads it. Anything else is
/// refused: nothing, another package or version, or another shape.
pub fn candidate(package: &str, version: &str, text: &str) -> Result<Vec<String>, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v @ Value::Object(_))
            if v.get("name").and_then(Value::as_str) == Some(package)
                && v.get("version").and_then(Value::as_str) == Some(version) =>
        {
            bin_names(package, &v)
        }
        _ => Err(format!(
            "the registry's document of {package}@{version} is not that version's manifest"
        )),
    }
}
