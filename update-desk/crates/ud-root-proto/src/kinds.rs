//! What the npm and container kinds touch (PLAN Task 27 Part D2b; DESIGN
//! 14.5 *Restore material, by kind*), shared by the wrapper and the desk's
//! signer so the two name the same paths and tags:
//!
//! - **npm:** the package's installed directory in the root global prefix,
//!   [`npm_package_dir`], and its bin links, [`npm_bin_link`];
//! - **container:** each service's kept image, tagged
//!   [`backup_image_tag`] (`update-desk-backup/<item>/<service>:<run>`), and
//!   the grammars of what `docker` reports: image and container ids, image
//!   references.

use crate::grammar::{backup_path_ok, item_key_ok, sha256_ok};

/// The root global npm prefix (DESIGN 14.4's `npm-global` row: "root-owned
/// global prefix"; **designer's call**: Debian's, `/usr/local`, fixed like
/// the executables and recorded per host when the wrapper is generated,
/// Part E). The wrapper passes it to npm explicitly, so no `npmrc` can move
/// it, and the desk signs `npm-global` for an item's own package only when
/// the card's `update.prefix` is this one.
pub const NPM_PREFIX: &str = "/usr/local";

/// The repository the kept images are tagged under (DESIGN 14.5).
pub const BACKUP_REPOSITORY: &str = "update-desk-backup";

/// Where npm installs `package` globally: `<prefix>/lib/node_modules/<package>`
/// (a scoped package one level deeper, `@scope/name`). `None` when that path
/// is not one a `backup path` can name ([`backup_path_ok`]: an npm name
/// holding `~`, say), so the package cannot be covered.
pub fn npm_package_dir(package: &str) -> Option<String> {
    if !crate::grammar::npm_package_ok(package) {
        return None;
    }
    let p = format!("{NPM_PREFIX}/lib/node_modules/{package}");
    backup_path_ok(&p).then_some(p)
}

/// An npm bin link's name (**designer's call**): 1 to 128 bytes, a letter
/// or digit first, then letters, digits, `.`, `_` and `-`: one plain path
/// component that a `backup path` can name, never hidden, never a probe's.
pub fn npm_bin_name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
}

/// The bin link `name` in the root global prefix, `<prefix>/bin/<name>`;
/// `None` for a name outside [`npm_bin_name_ok`].
pub fn npm_bin_link(name: &str) -> Option<String> {
    npm_bin_name_ok(name).then(|| format!("{NPM_PREFIX}/bin/{name}"))
}

/// The paths an `npm-global` of `package` with the bin links `bins` touches
/// (DESIGN 14.13, decision 40: "its directory and bin links"), sorted, each
/// once; `None` if one cannot be named.
pub fn npm_paths(package: &str, bins: &[String]) -> Option<Vec<String>> {
    let mut v = vec![npm_package_dir(package)?];
    for b in bins {
        v.push(npm_bin_link(b)?);
    }
    v.sort();
    v.dedup();
    Some(v)
}

/// A Docker repository path component (the distribution reference grammar:
/// `[a-z0-9]+` joined by `.`, `_`, `__` or one or more `-`), at most 64
/// bytes here.
pub fn docker_component_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    if b.is_empty() || b.len() > 64 || !alnum(b[0]) || !alnum(b[b.len() - 1]) {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if alnum(b[i]) {
            i += 1;
            continue;
        }
        // A separator run: `.`, `_`, `__`, or `-`+, then an alphanumeric.
        let start = i;
        while i < b.len() && !alnum(b[i]) {
            i += 1;
        }
        let sep = &b[start..i];
        let ok = matches!(sep, b"." | b"_" | b"__") || sep.iter().all(|&c| c == b'-');
        if !ok {
            return false;
        }
    }
    true
}

/// A Docker tag: `[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}`.
pub fn docker_tag_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

/// The tag a container item's service's kept image gets in the run's
/// backup (DESIGN 14.5): `update-desk-backup/<item>/<service>:<run>`, where
/// `<item>` is the hex of the item's stable key (as the run's backup
/// directory, *As built (Part D1)*). `None` (**designer's call**: refused,
/// never mangled) when the service is not a Docker path component (Compose
/// allows upper case, Docker repositories do not) or the run id is not a
/// Docker tag (a leading `-`).
pub fn backup_image_tag(item_key: &str, service: &str, run_id: &str) -> Option<String> {
    if !item_key_ok(item_key) || !docker_component_ok(service) || !docker_tag_ok(run_id) {
        return None;
    }
    let hex = item_key.strip_prefix(crate::grammar::ITEM_KEY_PREFIX)?;
    Some(format!("{BACKUP_REPOSITORY}/{hex}/{service}:{run_id}"))
}

/// An image id as Docker reports it: `sha256:<64 lower-case hex digits>`.
pub fn image_id_ok(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(sha256_ok)
}

/// A container id: 64 lower-case hex digits.
pub fn container_id_ok(s: &str) -> bool {
    sha256_ok(s)
}

/// Canonical Docker reference identity (P177-C3/C4). The supported subset
/// uses DNS/IPv4 registry names, optional numeric ports, lowercase repository
/// components, Docker tags and sha256 digests. IPv6 and other digest
/// algorithms fail closed. Registry endpoint aliases are conservatively
/// treated as Docker Hub too; a digest takes precedence over a tag.
/// This function permits reserved names so the wrapper's fake can model
/// its own tags. Untrusted references must also pass `image_reference_ok`.
pub fn canonical_image_reference(input: &str) -> Option<String> {
    if input.is_empty()
        || input.len() > 255
        || !input.is_ascii()
        || input
            .bytes()
            .any(|c| !(c.is_ascii_alphanumeric() || b"._/:@-".contains(&c)))
    {
        return None;
    }
    let (name, digest) = match input.split_once('@') {
        Some((n, d)) if image_id_ok(d) => (n, Some(d)),
        Some(_) => return None,
        None => (input, None),
    };
    let slash = name.rfind('/');
    let colon = name.rfind(':').filter(|i| slash.is_none_or(|s| *i > s));
    let (name, tag) = match colon {
        Some(i) => {
            let tag = &name[i + 1..];
            if !docker_tag_ok(tag) {
                return None;
            }
            (&name[..i], Some(tag))
        }
        None => (name, None),
    };
    if crate::grammar::sha256_ok(name)
        || (name == "sha256" && tag.is_some_and(crate::grammar::sha256_ok))
    {
        return None;
    }
    let (host, path) = match name.split_once('/') {
        Some((h, p))
            if h == "localhost"
                || h.contains(['.', ':'])
                || h.bytes().any(|c| c.is_ascii_uppercase()) =>
        {
            (h, p)
        }
        _ => ("docker.io", name),
    };
    let host = host.to_ascii_lowercase();
    let (domain, port) = match host.split_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) => {
            let n = p.parse::<u16>().ok()?;
            if n == 0 {
                return None;
            }
            (h, Some(n))
        }
        Some(_) => return None,
        None => (host.as_str(), None),
    };
    if domain.split('.').any(|l| {
        l.is_empty()
            || !l.as_bytes()[0].is_ascii_alphanumeric()
            || !l.as_bytes()[l.len() - 1].is_ascii_alphanumeric()
            || !l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    }) {
        return None;
    }
    let hub = matches!(
        domain,
        "docker.io" | "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com"
    );
    // These HTTP(S) endpoint spellings must not evade the reserved namespace.
    let host = if hub && port.is_none_or(|p| matches!(p, 443 | 80)) {
        "docker.io".to_owned()
    } else {
        host
    };
    if !path.split('/').all(docker_component_ok) {
        return None;
    }
    let path = if host == "docker.io" && !path.contains('/') {
        format!("library/{path}")
    } else {
        path.into()
    };
    Some(match digest {
        Some(d) => format!("{host}/{path}@{d}"),
        None => format!("{host}/{path}:{}", tag.unwrap_or("latest")),
    })
}

/// An option-free image reference outside the wrapper's reserved namespace,
/// checked after normalization rather than by its spelling (P177-C4).
pub fn image_reference_ok(s: &str) -> bool {
    canonical_image_reference(s)
        .is_some_and(|c| !c.starts_with(&format!("docker.io/{BACKUP_REPOSITORY}/")))
}

/// P178: domain-separated binding of the effective model and exact dotenv
/// bytes. Absence differs from an empty file. Dotenv values stay host-side.
pub fn compose_config_hash(config: &serde_json::Value, dotenv: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(&("ud-compose-inputs-v2", config, dotenv))
        .expect("JSON values serialize");
    crate::message::hex_encode(&Sha256::digest(bytes))
}

/// Two services sharing a reference must be restorable to one image.
pub fn image_assignments_ok(images: &[crate::CoveredImage]) -> bool {
    let mut references = std::collections::BTreeMap::new();
    for image in images {
        let Some(reference) = canonical_image_reference(&image.reference) else {
            return false;
        };
        if references
            .insert(reference, &image.image_id)
            .is_some_and(|old| old != &image.image_id)
        {
            return false;
        }
    }
    true
}

/// Whether the reference names its image by digest (`…@sha256:<hex>`):
/// then it already names the kept image, and a restore does not tag it
/// (DESIGN 14.5).
pub fn is_digest_reference(s: &str) -> bool {
    s.rsplit_once('@').is_some_and(|(_, d)| image_id_ok(d))
}

/// A Docker Compose version as `docker compose version --short` prints it:
/// 1 to 64 of `[0-9A-Za-z.+-]`, a digit first (a leading `v` is dropped by
/// the wrapper).
pub fn compose_version_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_digit()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> String {
        format!("item1-sha256:{}", "0c".repeat(32))
    }

    #[test]
    fn compose_binding_includes_exact_dotenv_bytes_and_absence() {
        let cfg = serde_json::json!({"name":"demo","services":{}});
        let inputs = [
            None,
            Some(""),
            Some("APP=one"),
            Some("APP=one\n"),
            Some("APP=one # comment\n"),
            Some("APP=two"),
        ];
        let hashes: std::collections::BTreeSet<_> = inputs
            .into_iter()
            .map(|env| compose_config_hash(&cfg, env))
            .collect();
        assert_eq!(hashes.len(), inputs.len());
        assert_ne!(
            compose_config_hash(&cfg, None),
            compose_config_hash(&serde_json::json!({"name":"other","services":{}}), None)
        );
    }

    #[test]
    fn npm_paths_and_names() {
        assert_eq!(
            npm_package_dir("@demo/cli").as_deref(),
            Some("/usr/local/lib/node_modules/@demo/cli")
        );
        assert_eq!(
            npm_package_dir("demo-cli").as_deref(),
            Some("/usr/local/lib/node_modules/demo-cli")
        );
        // Legal for npm, not nameable by a backup.
        assert_eq!(npm_package_dir("demo~cli"), None);
        assert_eq!(npm_package_dir("../x"), None);
        assert_eq!(npm_bin_link("demo").as_deref(), Some("/usr/local/bin/demo"));
        for bad in ["", ".hidden", "-x", "a/b", "a b", ".ud-probe-x", "a~b"] {
            assert!(npm_bin_link(bad).is_none(), "{bad:?}");
        }
        assert_eq!(
            npm_paths("demo-cli", &["demo".into(), "demo".into(), "dc".into()]),
            Some(vec![
                "/usr/local/bin/dc".to_owned(),
                "/usr/local/bin/demo".to_owned(),
                "/usr/local/lib/node_modules/demo-cli".to_owned(),
            ])
        );
        assert_eq!(npm_paths("demo-cli", &["../x".into()]), None);
    }

    #[test]
    fn docker_names() {
        for ok in ["web", "db1", "a.b", "a_b", "a__b", "a---b", "0"] {
            assert!(docker_component_ok(ok), "{ok:?}");
        }
        for bad in ["", "Web", "a..b", "a___b", "-a", "a-", "a_", "a.-b", "a b"] {
            assert!(!docker_component_ok(bad), "{bad:?}");
        }
        for ok in ["run-1", "_x", "R.1", &"a".repeat(128)] {
            assert!(docker_tag_ok(ok), "{ok:?}");
        }
        for bad in ["", "-run", ".run", "a/b", &"a".repeat(129)] {
            assert!(!docker_tag_ok(bad), "{bad:?}");
        }
        assert_eq!(
            backup_image_tag(&key(), "web", "run-1").as_deref(),
            Some(format!("update-desk-backup/{}/web:run-1", "0c".repeat(32)).as_str())
        );
        assert_eq!(backup_image_tag(&key(), "Web", "run-1"), None);
        assert_eq!(backup_image_tag(&key(), "web", "-run"), None);
        assert_eq!(backup_image_tag("item-1", "web", "run-1"), None);
    }

    #[test]
    fn docker_ids_and_references() {
        let id = format!("sha256:{}", "ab".repeat(32));
        assert!(image_id_ok(&id));
        assert!(!image_id_ok(&"ab".repeat(32)));
        assert!(container_id_ok(&"ab".repeat(32)));
        assert!(!container_id_ok(&id));
        for ok in [
            "nginx",
            "nginx:1.27",
            "registry.example.org:5000/team/web:2.0",
            &format!("demo/web@{id}"),
        ] {
            assert!(image_reference_ok(ok), "{ok:?}");
        }
        for bad in [
            "",
            "-nginx",
            "Nginx",
            "nginx latest",
            "update-desk-backup/x/web:run-1",
            &"a".repeat(256),
        ] {
            assert!(!image_reference_ok(bad), "{bad:?}");
        }
        assert!(is_digest_reference(&format!("demo/web@{id}")));
        assert!(is_digest_reference(&format!("demo/web:1@{id}")));
        assert!(!is_digest_reference("demo/web:1"));
        assert!(compose_version_ok("2.33.1"));
        assert!(compose_version_ok("2.33.1+ds1-6"));
        assert!(!compose_version_ok("v2.33.1"));
        assert!(!compose_version_ok(""));
    }
    #[test]
    fn canonical_references_and_reserved_aliases() {
        for input in [
            "busybox",
            "busybox:latest",
            "library/busybox",
            "docker.io/busybox",
            "index.docker.io/library/busybox:latest",
            "DOCKER.IO/library/busybox",
        ] {
            assert_eq!(
                canonical_image_reference(input).as_deref(),
                Some("docker.io/library/busybox:latest"),
                "{input}"
            );
        }
        assert_eq!(
            canonical_image_reference("EXAMPLE.ORG:5000/demo/web").as_deref(),
            Some("example.org:5000/demo/web:latest")
        );
        let digest = format!("sha256:{}", "a".repeat(64));
        assert_eq!(
            canonical_image_reference(&format!("demo/app:old@{digest}")),
            canonical_image_reference(&format!("docker.io/demo/app@{digest}"))
        );
        for host in [
            "",
            "docker.io/",
            "index.docker.io/",
            "DOCKER.IO/",
            "registry-1.docker.io/",
            "registry.hub.docker.com/",
            "docker.io:443/",
            "index.docker.io:80/",
            "docker.io:0443/",
        ] {
            for suffix in [":run-1".to_owned(), format!("@{digest}")] {
                assert!(
                    !image_reference_ok(&format!("{host}update-desk-backup/item/web{suffix}")),
                    "{host}"
                );
            }
        }
        for input in [
            "a@@sha256:x",
            "https://example.org/x",
            "a:tag:bad",
            "a//b",
            "a/Upper",
            "host:bad/x",
            "demo..app",
            "-x",
            "a@sha256:abc",
        ] {
            assert!(canonical_image_reference(input).is_none(), "{input}");
        }
    }
}
