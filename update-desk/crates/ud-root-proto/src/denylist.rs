//! The exploration denylist's matcher (DESIGN 7.8), moved here from
//! `ud_core::denylist` (which re-exports it) so the root wrapper's own
//! `file-read dist-info` derivation is held to the same patterns by the same
//! code as the desk's reads (review P246-C4). No dependency beyond `std`.

use std::path::{Component, Path};

/// An owner pattern that is empty or has an empty, `.` or `..` component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DenylistError;

impl std::fmt::Display for DenylistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a denylist pattern is not valid")
    }
}

impl std::error::Error for DenylistError {}

/// Paths exploration never lists or reads (DESIGN 7.8): credential and
/// key stores, histories, browser profiles, password managers, `.env`
/// files and agent-harness credentials, plus the owner's own patterns.
/// Held lower-cased: names match whatever their case.
#[derive(Debug, Clone)]
pub struct Denylist(Vec<Vec<String>>);

/// Each pattern is one or more path components (`*` matches within a
/// component); it matches the same components anywhere in a path.
pub const BUILTIN_DENYLIST: &[&str] = &[
    ".ssh",
    "etc/ssh",
    "known_hosts",
    "authorized_keys",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.kdbx",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker",
    ".netrc",
    ".pgpass",
    ".my.cnf",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".yarnrc*",
    ".env",
    ".env.*",
    "*.env",
    ".*_history",
    "*_history",
    ".lesshst",
    ".viminfo",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    "Library/Application Support/Google",
    "Library/Application Support/Firefox",
    "Library/Safari",
    "Library/Keychains",
    "Library/Cookies",
    ".local/share/keyrings",
    ".password-store",
    ".config/Bitwarden",
    "1Password",
    ".config/1Password",
    ".codex",
    ".pi",
    ".claude",
    ".dsh",
    ".config/gh",
    ".config/hub",
    ".config/tigervnc",
    ".vault-token",
    "*credential*",
    "*secret*",
    "*token*",
    "shadow",
    "gshadow",
    "sudoers",
    "sudoers.d",
];

/// `*` matches any run of characters within a name.
pub fn glob(pattern: &str, name: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == name;
    }
    glob_ends(pattern.as_bytes(), name.as_bytes())[name.len()]
}

/// For each `e` in `0..=s.len()`, whether `pat` matches `s[..e]`, `*`
/// matching any run of bytes: one pass, `O(s.len() * pat.len())`, whatever
/// the pattern (review P64-C2). Byte matching is character matching where
/// both ends are character boundaries.
pub fn glob_ends(pat: &[u8], s: &[u8]) -> Vec<bool> {
    let m = pat.len();
    // `on[i]`: `pat[..i]` matches what has been read.
    let close = |on: &mut [bool]| {
        for i in 0..m {
            if on[i] && pat[i] == b'*' {
                on[i + 1] = true;
            }
        }
    };
    let mut on = vec![false; m + 1];
    on[0] = true;
    close(&mut on);
    let mut next = vec![false; m + 1];
    let mut out = Vec::with_capacity(s.len() + 1);
    out.push(on[m]);
    for &b in s {
        next.fill(false);
        for i in 0..m {
            if on[i] {
                if pat[i] == b'*' {
                    next[i] = true;
                } else if pat[i] == b {
                    next[i + 1] = true;
                }
            }
        }
        close(&mut next);
        std::mem::swap(&mut on, &mut next);
        out.push(on[m]);
    }
    out
}

impl Denylist {
    /// The built-in patterns and the owner's `extra` ones.
    pub fn new(extra: &[String]) -> Result<Denylist, DenylistError> {
        let mut v: Vec<Vec<String>> = BUILTIN_DENYLIST
            .iter()
            .map(|p| p.to_lowercase().split('/').map(str::to_owned).collect())
            .collect();
        for p in extra {
            let parts: Vec<String> = p
                .to_lowercase()
                .trim_matches('/')
                .split('/')
                .map(str::to_owned)
                .collect();
            if p.is_empty() || parts.iter().any(|c| c.is_empty() || c == "." || c == "..") {
                return Err(DenylistError);
            }
            v.push(parts);
        }
        Ok(Denylist(v))
    }

    /// The built-in patterns alone.
    pub fn builtin() -> Denylist {
        Denylist::new(&[]).expect("the built-in patterns parse")
    }

    /// The owner's patterns alone, without the built-in ones.
    pub fn owner_only(&self) -> Denylist {
        Denylist(self.0[BUILTIN_DENYLIST.len()..].to_vec())
    }

    /// The patterns, each a list of lower-cased components.
    pub fn patterns(&self) -> &[Vec<String>] {
        &self.0
    }

    /// Whether any pattern matches any run of `path`'s components.
    pub fn denies(&self, path: &Path) -> bool {
        let comps: Vec<String> = path
            .components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        self.0.iter().any(|pat| {
            comps.windows(pat.len()).any(|w| {
                w.iter()
                    .zip(pat)
                    .all(|(name, p)| glob(p, &name.to_lowercase()))
            })
        })
    }
}

impl Denylist {
    /// Whether `path` may not be opened when the components `exempt`
    /// marks (given every component and an index) face the owner's
    /// patterns only (review P246-C6): the owner's patterns on the whole
    /// path, or a built-in one on the path with each marked component made
    /// `_`. With nothing marked, [`Denylist::denies`]. The one rule the
    /// desk's assistant-card reads (`ud_adapters::readers::ReadPolicy`)
    /// and the wrapper's held `dist-info` read apply.
    pub fn denies_except(&self, path: &str, exempt: impl Fn(&[&str], usize) -> bool) -> bool {
        let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
        let marked: Vec<usize> = (0..comps.len()).filter(|&i| exempt(&comps, i)).collect();
        if marked.is_empty() {
            return self.denies(Path::new(path));
        }
        let held: Vec<&str> = comps
            .iter()
            .enumerate()
            .map(|(i, c)| if marked.contains(&i) { "_" } else { c })
            .collect();
        self.owner_only().denies(Path::new(path))
            || Denylist::builtin().denies(Path::new(&format!("/{}", held.join("/"))))
    }

    /// [`Denylist::denies_except`] with the one exempt component of a
    /// `pip_metadata` read: a `<name>-<version>.dist-info` of `package`
    /// directly beneath `site-packages` ([`crate::rootread::dist_info_matches`]).
    pub fn denies_for_dist_info(&self, path: &str, package: &str) -> bool {
        self.denies_except(path, |c, i| {
            i > 0
                && c[i - 1] == "site-packages"
                && crate::rootread::dist_info_matches(c[i], package)
        })
    }
}

/// An owner pattern as [`Denylist::new`] holds it: lower-cased, without a
/// leading or trailing `/`; `None` when it is not valid there.
pub fn canonical_pattern(p: &str) -> Option<String> {
    let c = p.to_lowercase().trim_matches('/').to_owned();
    (!p.is_empty() && !c.split('/').any(|x| x.is_empty() || x == "." || x == "..")).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dist_info_component_faces_the_owners_patterns_only() {
        let d = Denylist::new(&["demo-1.3.0.dist-info".to_owned()]).unwrap();
        let site = "/home/demo/venv/lib/python3.12/site-packages";
        // A built-in pattern (`*token*`) on the exempt component passes.
        assert!(!d.denies_for_dist_info(
            &format!("{site}/tokenize_rt-5.0.dist-info/METADATA"),
            "tokenize-rt"
        ));
        // The owner's pattern on it does not.
        assert!(d.denies_for_dist_info(&format!("{site}/demo-1.3.0.dist-info/METADATA"), "demo"));
        // A built-in pattern elsewhere still refuses.
        assert!(d.denies_for_dist_info("/home/demo/.pi/venv/lib", "demo"));
        assert!(!d.denies_for_dist_info(&format!("{site}/demo-1.2.0.dist-info/METADATA"), "demo"));
    }

    #[test]
    fn canonical_patterns() {
        assert_eq!(canonical_pattern("/Foo/Bar/").as_deref(), Some("foo/bar"));
        assert_eq!(canonical_pattern(""), None);
        assert_eq!(canonical_pattern("a//b"), None);
        assert_eq!(canonical_pattern("a/../b"), None);
    }
}
