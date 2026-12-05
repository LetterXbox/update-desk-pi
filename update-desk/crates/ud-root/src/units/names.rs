//! systemd unit names as the unit check reads them (DESIGN 14.4 *Units an
//! apt change brings in*): the grammar, the names whose drop-in and
//! dependency directories apply to a unit, specifiers in dependency names,
//! and the patterns those specifiers make.
//!
//! The grammar is systemd's own (`unit_name_is_valid`): a prefix of
//! `[A-Za-z0-9:_.\\-]`, an optional `@` and instance (the same characters
//! and `@`; empty for a template), a `.` and one of the unit types, at most
//! 255 bytes in all.

use std::collections::BTreeSet;

/// The unit types (`unit_type_to_string`).
pub(crate) const TYPES: [&str; 11] = [
    "service",
    "socket",
    "target",
    "device",
    "mount",
    "automount",
    "swap",
    "timer",
    "path",
    "slice",
    "scope",
];

/// systemd's `UNIT_NAME_MAX` less its NUL.
const NAME_MAX: usize = 255;

fn valid_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b":-_.\\".contains(&c)
}

/// A unit name, split.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Name {
    pub prefix: String,
    /// `None`: a plain unit; `Some("")`: a template; else an instance.
    pub instance: Option<String>,
    pub ty: String,
}

impl Name {
    /// `s` if it is a valid unit name, template or instance.
    pub fn parse(s: &str) -> Option<Name> {
        if s.is_empty() || s.len() > NAME_MAX {
            return None;
        }
        let (stem, ty) = s.rsplit_once('.')?;
        if !TYPES.contains(&ty) || stem.is_empty() {
            return None;
        }
        let (prefix, instance) = match stem.split_once('@') {
            Some((p, i)) => (p, Some(i)),
            None => (stem, None),
        };
        if prefix.is_empty() || !prefix.bytes().all(valid_char) {
            return None;
        }
        if let Some(i) = instance
            && !i.bytes().all(|c| valid_char(c) || c == b'@')
        {
            return None;
        }
        Some(Name {
            prefix: prefix.to_owned(),
            instance: instance.map(str::to_owned),
            ty: ty.to_owned(),
        })
    }

    pub fn is_template(&self) -> bool {
        self.instance.as_deref() == Some("")
    }

    pub fn is_instance(&self) -> bool {
        self.instance.as_deref().is_some_and(|i| !i.is_empty())
    }

    /// A dash-prefix name of slices (`user-.slice`, whose drop-ins apply to
    /// every `user-*.slice`): no slice's own name, since systemd refuses a
    /// slice name ending in a dash (the root slice `-.slice` apart).
    pub fn is_slice_prefix(&self) -> bool {
        self.ty == "slice"
            && self.instance.is_none()
            && self.prefix.len() > 1
            && self.prefix.ends_with('-')
    }

    pub fn names_many(&self) -> bool {
        self.is_template() || (self.prefix.len() > 1 && self.prefix.ends_with('-'))
    }

    pub fn template(&self) -> Option<Name> {
        self.is_instance().then(|| Name {
            instance: Some(String::new()),
            ..self.clone()
        })
    }

    pub fn with_instance(&self, instance: &str) -> Name {
        Name {
            instance: Some(instance.to_owned()),
            ..self.clone()
        }
    }

    /// The trigger types' implicit unit (`foo.socket` activates
    /// `foo.service`, `foo.automount` `foo.mount`).
    pub fn implicit_trigger(&self) -> Option<&'static str> {
        match self.ty.as_str() {
            "socket" | "timer" | "path" => Some("service"),
            "automount" => Some("mount"),
            _ => None,
        }
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.instance {
            Some(i) => write!(f, "{}@{}.{}", self.prefix, i, self.ty),
            None => write!(f, "{}.{}", self.prefix, self.ty),
        }
    }
}

/// The part of a name whose drop-ins apply: a unit, template or
/// dash-prefix name, or a whole type (`service.d/`).
pub(crate) fn is_type_name(s: &str) -> bool {
    TYPES.contains(&s)
}

/// Every name whose `.d/`, `.wants/`, `.requires/` and `.upholds/`
/// directories apply to `n`, in systemd's order (`unit_file_find_dirs`
/// and `unit_file_find_dropin_paths`): the name; for an instance, its
/// template, recursively; the dash-prefix parents, built from the prefix
/// truncated after each dash (`foo-bar-baz.service` gives
/// `foo-bar-.service` and `foo-.service`; an instance keeps its instance,
/// `foo-bar@x.service` gives `foo-@x.service`), recursively; and last the
/// type, for the top-level `service.d/`. The same expansion serves the
/// dependency directories, since systemd builds both lists with one
/// function.
pub(crate) fn dropin_names(n: &Name) -> Vec<String> {
    let mut out = Vec::new();
    find_dirs(n, &mut out, 0);
    out.push(n.ty.clone());
    let mut seen = BTreeSet::new();
    out.retain(|s| seen.insert(s.clone()));
    out
}

fn find_dirs(n: &Name, out: &mut Vec<String>, depth: usize) {
    // A unit name has at most 255 bytes, so the recursion is bounded; the
    // guard only keeps a bug from looping.
    if depth > 2 * NAME_MAX {
        return;
    }
    out.push(n.to_string());
    if let Some(t) = n.template() {
        find_dirs(&t, out, depth + 1);
    }
    let mut prefix = n.prefix.clone();
    let mut chopped = false;
    loop {
        let Some(dash) = prefix.rfind('-') else {
            return;
        };
        if dash == 0 {
            return;
        }
        if dash + 1 < prefix.len() || chopped {
            prefix.truncate(dash + 1);
            break;
        }
        // A trailing dash: chop it off and look again, once.
        prefix.truncate(dash);
        chopped = true;
    }
    if prefix.is_empty() || !prefix.bytes().all(valid_char) {
        return;
    }
    let built = Name {
        prefix,
        instance: if n.is_instance() {
            n.instance.clone()
        } else {
            None
        },
        ty: n.ty.clone(),
    };
    find_dirs(&built, out, depth + 1);
}

/// A placeholder instance that no name on disk can hold (`\0` is not a
/// unit-name character), for the names that apply to any instance.
const ANY_INSTANCE: &str = "\u{0}";

/// For a template `t`, the names whose directories apply to **every**
/// instance (`instance_free`) and the instance-bearing name shapes, as
/// `(prefix, type)` pairs: an instance `t@i` also reads `<prefix>@i.<type>`
/// for each, whose directories exist only for particular instances.
pub(crate) fn template_names(t: &Name) -> (Vec<String>, Vec<(String, String)>) {
    let any = t.with_instance(ANY_INSTANCE);
    let mut free = Vec::new();
    let mut bearing = Vec::new();
    for s in dropin_names(&any) {
        if s.contains(ANY_INSTANCE) {
            if let Some(n) = Name::parse(&s.replace(ANY_INSTANCE, "x")) {
                bearing.push((n.prefix, n.ty));
            }
        } else {
            free.push(s);
        }
    }
    (free, bearing)
}

/// systemd's unescaping of a name part (`unit_name_unescape` and
/// `unit_name_path_unescape` as the `%I`, `%P` and `%J` specifiers apply
/// them): `\xNN` is that byte, `-` is `/`. `None` for a malformed escape or
/// a result that is not UTF-8.
fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                if b.get(i + 1) != Some(&b'x') {
                    return None;
                }
                let hex = std::str::from_utf8(b.get(i + 2..i + 4)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 4;
            }
            b'-' => {
                out.push(b'/');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// How a dependency name in a file is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The file applies to this one unit: specifiers are resolved for it.
    Unit(Name),
    /// The file applies to units not all known (a template's instances, a
    /// dash prefix's units, a whole type): each name specifier becomes a
    /// wildcard.
    Any,
}

/// A dependency name, resolved.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Dep {
    /// One unit.
    Exact(String),
    /// Every instance of this template (`foo@%i.service` read for any
    /// instance).
    Instances(String),
    /// Some unit of this type, matching the pattern (`*` for each
    /// wildcard): the whole type is then affected.
    OfType { pattern: String, ty: String },
}

/// Why a dependency name cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DepError {
    /// A specifier other than the name specifiers, or a malformed one.
    Specifier,
    /// Not a valid unit name (or pattern) once resolved, or a template.
    Invalid,
}

/// The name specifiers `%n %N %p %P %i %I %j %J`, and `%%`, resolved for
/// `scope` in `word`; `None` for a wildcard.
fn spec(c: char, scope: &Scope) -> Result<Option<String>, DepError> {
    if c == '%' {
        return Ok(Some("%".into()));
    }
    if !"nNpPiIjJ".contains(c) {
        return Err(DepError::Specifier);
    }
    let Scope::Unit(n) = scope else {
        return Ok(None);
    };
    let inst = n.instance.clone().unwrap_or_default();
    let j = n
        .prefix
        .rsplit_once('-')
        .map_or(n.prefix.as_str(), |(_, r)| r)
        .to_owned();
    let un = |s: &str| unescape(s).ok_or(DepError::Invalid);
    Ok(Some(match c {
        'n' => n.to_string(),
        'N' => n
            .to_string()
            .rsplit_once('.')
            .map(|x| x.0.to_owned())
            .unwrap_or_default(),
        'p' => n.prefix.clone(),
        'P' => un(&n.prefix)?,
        'i' => inst,
        'I' => un(&inst)?,
        'j' => j,
        'J' => un(&j)?,
        _ => return Err(DepError::Specifier),
    }))
}

/// One word of a dependency list read in `scope`.
pub(crate) fn resolve(word: &str, scope: &Scope) -> Result<Dep, DepError> {
    let mut out = String::new();
    let mut wild = false;
    let mut it = word.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match spec(it.next().ok_or(DepError::Specifier)?, scope)? {
            Some(s) => out.push_str(&s),
            None => {
                out.push('*');
                wild = true;
            }
        }
    }
    if !wild {
        // A template where a unit belongs (`Also=foo@.service`, or a
        // dependency systemd itself would refuse) stands for every
        // instance: stricter than refusing nothing, and never laxer.
        return match Name::parse(&out) {
            Some(n) if n.is_template() => Ok(Dep::Instances(out)),
            Some(_) => Ok(Dep::Exact(out)),
            None => Err(DepError::Invalid),
        };
    }
    pattern(&out)
}

/// A pattern with `*` wildcards: its type must be fixed, after the last
/// wildcard, and its fixed parts unit-name characters.
fn pattern(p: &str) -> Result<Dep, DepError> {
    let last = p.rfind('*').ok_or(DepError::Invalid)?;
    let (_, ty) = p[last..].rsplit_once('.').ok_or(DepError::Invalid)?;
    if !TYPES.contains(&ty) {
        return Err(DepError::Invalid);
    }
    if !p.bytes().all(|c| valid_char(c) || c == b'@' || c == b'*') {
        return Err(DepError::Invalid);
    }
    // `X@*.T`, the wildcard exactly the instance of a fixed template.
    if let Some(stem) = p.strip_suffix(&format!("@*.{ty}"))
        && !stem.is_empty()
        && !stem.contains(['*', '@'])
        && let Some(t) = Name::parse(&format!("{stem}@.{ty}"))
    {
        return Ok(Dep::Instances(t.to_string()));
    }
    Ok(Dep::OfType {
        pattern: p.to_owned(),
        ty: ty.to_owned(),
    })
}

/// Whether the glob `pat` (`*` matches any run, the empty one included)
/// matches `s`.
pub(crate) fn glob(pat: &str, s: &str) -> bool {
    let (p, s) = (pat.as_bytes(), s.as_bytes());
    let (mut pi, mut si) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while si < s.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if pi < p.len() && p[pi] == s[si] {
            pi += 1;
            si += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Name {
        Name::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn grammar_is_systemds() {
        for ok in [
            "demo.service",
            "-.mount",
            "-.slice",
            "getty@.service",
            "getty@tty1.service",
            "a@b@c.service",
            "dev-disk-by\\x2duuid-1.device",
            "a:b.socket",
            "foo-.service",
        ] {
            assert!(Name::parse(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "demo",
            ".service",
            "@x.service",
            "demo.conf",
            "a b.service",
            "a/b.service",
            "a%i.service",
            "é.service",
            "demo.Service",
        ] {
            assert!(Name::parse(bad).is_none(), "{bad:?}");
        }
        assert!(Name::parse(&format!("{}.service", "a".repeat(247))).is_some());
        assert!(Name::parse(&format!("{}.service", "a".repeat(248))).is_none());
        assert!(n("getty@.service").is_template() && !n("getty@.service").is_instance());
        assert_eq!(
            n("getty@tty1.service").template(),
            Some(n("getty@.service"))
        );
    }

    /// The systemd.unit(5) example and its instance and template forms.
    #[test]
    fn dash_prefix_parents_template_and_type() {
        assert_eq!(
            dropin_names(&n("foo-bar-baz.service")),
            [
                "foo-bar-baz.service",
                "foo-bar-.service",
                "foo-.service",
                "service"
            ]
        );
        assert_eq!(
            dropin_names(&n("foo-bar@x.service")),
            [
                "foo-bar@x.service",
                "foo-bar@.service",
                "foo-.service",
                "foo-@x.service",
                "foo-@.service",
                "service"
            ]
        );
        assert_eq!(
            dropin_names(&n("foo-bar@.service")),
            ["foo-bar@.service", "foo-.service", "service"]
        );
        // A trailing dash is chopped once; a leading one ends the walk.
        assert_eq!(
            dropin_names(&n("foo-.service")),
            ["foo-.service", "service"]
        );
        assert_eq!(
            dropin_names(&n("a-b-.mount")),
            ["a-b-.mount", "a-.mount", "mount"]
        );
        assert_eq!(dropin_names(&n("-.mount")), ["-.mount", "mount"]);
        assert_eq!(dropin_names(&n("demo.socket")), ["demo.socket", "socket"]);
    }

    #[test]
    fn template_names_split_instance_free_and_bearing() {
        let (free, bearing) = template_names(&n("foo-bar@.service"));
        assert_eq!(
            free,
            [
                "foo-bar@.service",
                "foo-.service",
                "foo-@.service",
                "service"
            ]
        );
        assert_eq!(
            bearing,
            [
                ("foo-bar".to_owned(), "service".to_owned()),
                ("foo-".to_owned(), "service".to_owned())
            ]
        );
    }

    #[test]
    fn specifiers_resolve_for_a_unit_or_become_wildcards() {
        let u = Scope::Unit(n("systemd-fsck@dev-sda1.service"));
        assert_eq!(
            resolve("%i.device", &u),
            Ok(Dep::Exact("dev-sda1.device".into()))
        );
        assert_eq!(
            resolve("other@%i.service", &u),
            Ok(Dep::Exact("other@dev-sda1.service".into()))
        );
        assert_eq!(
            resolve("%j.target", &u),
            Ok(Dep::Exact("fsck.target".into()))
        );
        assert_eq!(
            resolve("%p.target", &u),
            Ok(Dep::Exact("systemd-fsck.target".into()))
        );
        // `%I` unescapes to `/dev/sda1`, not a unit name.
        assert_eq!(resolve("%I.device", &u), Err(DepError::Invalid));
        assert_eq!(
            resolve("user-runtime-dir@%i.service", &Scope::Any),
            Ok(Dep::Instances("user-runtime-dir@.service".into()))
        );
        assert_eq!(
            resolve("dev-%i.device", &Scope::Any),
            Ok(Dep::OfType {
                pattern: "dev-*.device".into(),
                ty: "device".into()
            })
        );
        assert_eq!(
            resolve("%i.service", &Scope::Any),
            Ok(Dep::OfType {
                pattern: "*.service".into(),
                ty: "service".into()
            })
        );
        for (bad, want) in [
            ("%H.service", DepError::Specifier),
            ("%t.service", DepError::Specifier),
            ("foo%", DepError::Specifier),
            ("%i", DepError::Invalid),
            ("%i.%i", DepError::Invalid),
            ("a b.service", DepError::Invalid),
        ] {
            assert_eq!(resolve(bad, &Scope::Any), Err(want), "{bad}");
        }
        // A template name stands for every instance.
        assert_eq!(
            resolve("a@.service", &u),
            Ok(Dep::Instances("a@.service".into()))
        );
        assert_eq!(resolve("100%%.service", &u), Err(DepError::Invalid));
    }

    #[test]
    fn globs() {
        assert!(glob("*.service", "systemd-reboot.service"));
        assert!(glob("systemd-*.service", "systemd-reboot.service"));
        assert!(glob("*reboot*", "reboot.target"));
        assert!(glob("a*b*c", "abc") && glob("a*b*c", "axxbyyc"));
        assert!(!glob("dev-*.device", "reboot.target"));
        assert!(!glob(
            "user-runtime-dir@*.service",
            "systemd-reboot.service"
        ));
    }

    #[test]
    fn a_slice_name_ending_in_a_dash_is_a_prefix_not_a_slice() {
        let prefix = |s: &str| Name::parse(s).unwrap().is_slice_prefix();
        assert!(prefix("user-.slice"));
        assert!(prefix("app-demo-.slice"));
        for other in [
            "-.slice",
            "user.slice",
            "user-1000.slice",
            "user-.service",
            "user-@.service",
        ] {
            assert!(!prefix(other), "{other}");
        }
    }
}
