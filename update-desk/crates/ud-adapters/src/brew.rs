//! Homebrew without running `brew` (DESIGN 3.7.1, PLAN Task 21d).
//!
//! Everything here reads what Homebrew recorded at install time, under the
//! read contract (DESIGN 3.7.0): the Cellar's racks, kegs and receipts,
//! and the Caskroom's metadata. A read is in the desk's own process on a
//! local Linux host, otherwise through the staged read helper. Nothing
//! here runs a program but the helper and its hash check. The evidence is
//! `metadata_only`.
//!
//! Hidden entries are skipped here, not by the protocol. A listing that
//! is partial at or beneath a path invalidates what it says about that
//! path: an entry that changed type before it was entered is not trusted
//! as a directory.

use serde_json::Value;
use ud_core::templates::brew_name_ok;
use ud_read::{
    Entry, Extract, Failure, Field, JsonKind, Kind, Listing, Op, OpResult, Outcome, Partial,
    Problem,
};

use crate::helper::HelperError;
use crate::readers::unknown;
pub use crate::readers::{ReadError, Reader, Reading};

/// More racks than this, and the formula inventory is partial.
pub const RACKS_MAX: u32 = 2000;
/// More kegs in one rack than this, and that rack is partial.
pub const KEGS_MAX: u32 = 20;
/// More casks than this, and the cask index is partial.
pub const CASKS_MAX: u32 = 2000;
/// More entries directly in the applications directory than this, and
/// the listing of apps is partial.
pub const APPS_MAX: u32 = 200;
/// A receipt is read only up to this size.
pub const RECEIPT_CAP: u64 = 256 * 1024;
/// Entries one `.metadata` listing may hold, in all.
const METADATA_MAX: u32 = 1000;

const RECEIPT: &str = "INSTALL_RECEIPT.json";

/// The fields a formula receipt is checked by.
pub const FORMULA_POINTERS: [&str; 8] = [
    "/source",
    "/source/spec",
    "/source/versions",
    "/source/versions/stable",
    "/installed_as_dependency",
    "/installed_on_request",
    "/poured_from_bottle",
    "/built_as_bottle",
];

/// The fields a cask receipt is checked by.
pub const CASK_POINTERS: [&str; 3] = ["/source", "/source/version", "/uninstall_artifacts"];

// --- Names ---------------------------------------------------------------------

/// A keg directory: `^[0-9A-Za-z][0-9A-Za-z.+~_-]{0,79}$`, without `..`.
pub fn keg_ok(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 80
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+~_-".contains(c))
        && !v.contains("..")
}

/// A keg's version: its name without an `_<revision>` suffix; `None` when
/// that leaves nothing.
pub fn keg_version(keg: &str) -> Option<&str> {
    let v = match keg.rsplit_once('_') {
        Some((v, rev)) if !rev.is_empty() && rev.bytes().all(|c| c.is_ascii_digit()) => v,
        _ => keg,
    };
    (!v.is_empty()).then_some(v)
}

/// A cask metadata timestamp: `^[0-9]{14}\.[0-9]{3}$`.
pub fn timestamp_ok(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 18
        && b[14] == b'.'
        && b[..14].iter().all(u8::is_ascii_digit)
        && b[15..].iter().all(u8::is_ascii_digit)
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

// --- Receipts ------------------------------------------------------------------

/// A field that is present and not `null`; absent and `null` are legacy.
fn given<'f>(fields: &'f [Field], pointer: &str) -> Option<&'f Value> {
    fields
        .iter()
        .find(|f| f.pointer == pointer)
        .filter(|f| f.present && !f.value.is_null())
        .map(|f| &f.value)
}

/// The formula receipt check (DESIGN 3.7.1): legacy fields accepted, a
/// wrong-typed or contradictory one invalidates the receipt.
pub fn formula_receipt_ok(document: JsonKind, fields: &[Field], keg_version: &str) -> bool {
    if document != JsonKind::Object {
        return false;
    }
    let typed = |p: &str, ok: fn(&Value) -> bool| given(fields, p).is_none_or(ok);
    let spec = given(fields, "/source/spec");
    let stable = given(fields, "/source/versions/stable");
    typed("/source", Value::is_object)
        && typed("/source/spec", Value::is_string)
        && typed("/source/versions", Value::is_object)
        && typed("/source/versions/stable", |v| {
            v.as_str().is_some_and(|s| !s.is_empty())
        })
        && [
            "/installed_as_dependency",
            "/installed_on_request",
            "/poured_from_bottle",
            "/built_as_bottle",
        ]
        .iter()
        .all(|p| typed(p, Value::is_boolean))
        && match (spec.and_then(Value::as_str), stable.and_then(Value::as_str)) {
            (None | Some("stable"), Some(s)) => s == keg_version,
            _ => true,
        }
}

/// What a cask's receipt says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaskReceipt {
    /// No receipt: the version stands, app ownership is unverified.
    Absent,
    /// Wrong-typed, stale or malformed: no claim at all.
    Invalid(String),
    Valid {
        /// The `.app` bundles its app list names.
        apps: Vec<String>,
        /// `uninstall_artifacts` was present as an array.
        explicit: bool,
        /// Every artifact kind names what it installs.
        kinds_named: bool,
    },
}

/// The app list (DESIGN 3.7.1): installed bundle names, and whether every
/// artifact kind names what it installs; `None` when malformed.
fn app_list(v: &Value) -> Option<(Vec<String>, bool)> {
    let mut apps = Vec::new();
    let mut named = true;
    for item in v.as_array()? {
        for (kind, val) in item.as_object()? {
            match kind.as_str() {
                "app" => apps.extend(app_entries(val)?),
                "binary" | "manpage" | "font" | "zap" => {}
                "uninstall" => named &= uninstall_named(val),
                _ => named = false,
            }
        }
    }
    Some((apps, named))
}

/// An `app` value: non-empty source paths, each optionally followed by
/// `{"target": "…"}`.
fn app_entries(v: &Value) -> Option<Vec<String>> {
    let a = v.as_array()?;
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        let src = a[i].as_str().filter(|s| !s.is_empty())?;
        i += 1;
        let mut target = None;
        if let Some(o) = a.get(i).and_then(Value::as_object) {
            if o.len() != 1 {
                return None;
            }
            target = Some(o.get("target")?.as_str()?);
            i += 1;
        }
        let name = match target {
            Some(t) => t.strip_prefix("/Applications/").unwrap_or(t),
            None => base(src),
        };
        if name.contains('/') || !name.ends_with(".app") || name.len() <= ".app".len() {
            return None;
        }
        out.push(name.to_owned());
    }
    Some(out)
}

/// An `uninstall` entry that only stops things: `quit`, `signal`,
/// `launchctl` or `login_item`.
fn uninstall_named(v: &Value) -> bool {
    let stops = |o: &serde_json::Map<String, Value>| {
        o.keys()
            .all(|k| matches!(k.as_str(), "quit" | "signal" | "launchctl" | "login_item"))
    };
    match v {
        Value::Array(a) => a.iter().all(|x| x.as_object().is_some_and(stops)),
        Value::Object(o) => stops(o),
        _ => false,
    }
}

/// The cask receipt check (DESIGN 3.7.1) for the selected version
/// directory.
pub fn cask_receipt(document: JsonKind, fields: &[Field], version_dir: &str) -> CaskReceipt {
    if document != JsonKind::Object {
        return CaskReceipt::Invalid("the receipt is not a JSON object".into());
    }
    if given(fields, "/source").is_some_and(|v| !v.is_object()) {
        return CaskReceipt::Invalid("source is not an object".into());
    }
    if let Some(v) = given(fields, "/source/version")
        && v.as_str() != Some(version_dir)
    {
        return CaskReceipt::Invalid("the receipt is for another version".into());
    }
    match given(fields, "/uninstall_artifacts") {
        None => CaskReceipt::Valid {
            apps: Vec::new(),
            explicit: false,
            kinds_named: false,
        },
        Some(v) => match app_list(v) {
            Some((apps, kinds_named)) => CaskReceipt::Valid {
                apps,
                explicit: true,
                kinds_named,
            },
            None => CaskReceipt::Invalid("malformed app list".into()),
        },
    }
}

// --- Reading -------------------------------------------------------------------

fn list(path: &str, depth: u32, per_dir_cap: u32) -> Op {
    Op::Enumerate {
        path: path.to_owned(),
        depth,
        per_dir_cap,
        total_cap: ud_read::limits::ENTRIES,
    }
}

/// A cask's `.metadata` or `Casks` directory, with what lies beneath it
/// held to [`METADATA_MAX`] entries in all (review P97-C4); more make it
/// incomplete, so the cask is uncertain.
fn list_metadata(path: &str, depth: u32) -> Op {
    Op::Enumerate {
        path: path.to_owned(),
        depth,
        per_dir_cap: METADATA_MAX,
        total_cap: METADATA_MAX,
    }
}

fn read_receipt(path: String, pointers: &[&str]) -> Op {
    Op::Read {
        path,
        cap: RECEIPT_CAP,
        extract: Extract::JsonPointers {
            pointers: pointers.iter().map(|p| (*p).to_owned()).collect(),
        },
    }
}

fn listing(r: &OpResult) -> Result<&Listing, Failure> {
    match r {
        OpResult::Ok(Outcome::Listing(l)) => Ok(l),
        OpResult::Err(f) => Err(*f),
        OpResult::Ok(_) => Err(Failure::Io),
    }
}

fn fields(r: &OpResult) -> Result<(JsonKind, &[Field]), Failure> {
    match r {
        OpResult::Ok(Outcome::Fields { document, fields }) => Ok((*document, fields)),
        OpResult::Err(f) => Err(*f),
        OpResult::Ok(_) => Err(Failure::Io),
    }
}

/// The listing says something incomplete at or beneath `path`.
fn spoiled(l: &Listing, path: &str) -> bool {
    l.partial.iter().any(|p| {
        p.path == path
            || p.path
                .strip_prefix(path)
                .is_some_and(|r| r.starts_with('/'))
    })
}

/// The visible entries directly in `dir` of a listing.
fn children<'l>(l: &'l Listing, dir: &'l str) -> impl Iterator<Item = &'l Entry> + 'l {
    l.entries
        .iter()
        .filter(move |e| parent(&e.path) == dir && !hidden(base(&e.path)))
}

// --- Formulae ------------------------------------------------------------------

/// One formula in the inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formula {
    pub name: String,
    pub kegs: Vec<String>,
    /// Only for one keg with a valid receipt; several kegs are listed
    /// without a version.
    pub version: Option<String>,
}

/// The formula inventory (DESIGN 3.7.1, review P88-C10).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormulaInventory {
    pub formulae: Vec<Formula>,
    /// What makes it partial; empty only when complete.
    pub problems: Vec<String>,
}

impl FormulaInventory {
    pub fn complete(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Reads the formula inventory beneath `prefix`.
pub async fn formula_inventory(
    r: &Reader<'_>,
    prefix: &str,
) -> Result<FormulaInventory, ReadError> {
    let mut inv = FormulaInventory::default();
    let res = match r.ask(prefix, vec![list("Cellar", 0, RACKS_MAX)]).await {
        Ok(res) => res,
        Err(ReadError::Root(_, f)) => {
            inv.problems.push(format!("{prefix} did not open ({f})"));
            return Ok(inv);
        }
        Err(e) => return Err(e),
    };
    let cellar = match listing(&res[0]) {
        Ok(l) => l,
        Err(f) => {
            inv.problems
                .push(format!("Cellar is not a readable real directory ({f})"));
            return Ok(inv);
        }
    };
    for p in &cellar.partial {
        inv.problems.push(format!("{}: {:?}", p.path, p.problem));
    }
    let mut racks = Vec::new();
    for e in children(cellar, "Cellar") {
        let name = base(&e.path);
        if e.kind != Kind::Dir || !brew_name_ok(name) || spoiled(cellar, &e.path) {
            inv.problems
                .push(format!("{}: not a rack ({:?})", e.path, e.kind));
        } else {
            racks.push(name.to_owned());
        }
    }
    let res = r
        .ask(
            prefix,
            racks
                .iter()
                .map(|n| list(&format!("Cellar/{n}"), 0, KEGS_MAX))
                .collect(),
        )
        .await?;
    let mut kegs_of = Vec::new();
    for (name, res) in racks.iter().zip(&res) {
        let rack = format!("Cellar/{name}");
        let l = match listing(res) {
            Ok(l) => l,
            Err(f) => {
                inv.problems.push(format!("{rack}: {f}"));
                continue;
            }
        };
        let mut kegs = Vec::new();
        let mut ok = l.complete();
        if !ok {
            inv.problems
                .push(format!("{rack}: more than {KEGS_MAX} kegs or unreadable"));
        }
        for e in children(l, &rack) {
            let keg = base(&e.path);
            if e.kind != Kind::Dir || !keg_ok(keg) || keg_version(keg).is_none() {
                inv.problems.push(format!("{}: not a keg", e.path));
                ok = false;
            } else {
                kegs.push(keg.to_owned());
            }
        }
        if ok {
            kegs_of.push((name.clone(), kegs));
        } else {
            // Listed, without a version: the rest was not read.
            inv.formulae.push(Formula {
                name: name.clone(),
                kegs,
                version: None,
            });
        }
    }
    let reads: Vec<Op> = kegs_of
        .iter()
        .flat_map(|(n, kegs)| {
            kegs.iter()
                .map(move |k| read_receipt(format!("Cellar/{n}/{k}/{RECEIPT}"), &FORMULA_POINTERS))
        })
        .collect();
    let res = r.ask(prefix, reads).await?;
    let mut results = res.iter();
    for (name, kegs) in kegs_of {
        let mut valid = true;
        for k in &kegs {
            let got = results
                .next()
                .ok_or(ReadError::Helper(HelperError::Protocol(
                    "missing result".into(),
                )))?;
            let ok = match fields(got) {
                Ok((doc, f)) => formula_receipt_ok(doc, f, keg_version(k).unwrap_or(k)),
                Err(_) => false,
            };
            if !ok {
                inv.problems
                    .push(format!("Cellar/{name}/{k}: receipt missing or invalid"));
                valid = false;
            }
        }
        let version = match kegs.as_slice() {
            [k] if valid => keg_version(k).map(str::to_owned),
            _ => None,
        };
        inv.formulae.push(Formula {
            name,
            kegs,
            version,
        });
    }
    inv.formulae.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(inv)
}

/// `brew_formula_version` (DESIGN 3.7.1): the record's rack, its one keg
/// or the keg `opt/<name>` links to, and that keg's receipt.
pub async fn formula_version(
    r: &Reader<'_>,
    prefix: &str,
    name: &str,
) -> Result<Reading, ReadError> {
    if !brew_name_ok(name) {
        return Ok(unknown("parse_failed", "invalid formula name"));
    }
    let rack = format!("Cellar/{name}");
    let res = match r
        .ask(
            prefix,
            vec![
                Op::Stat {
                    path: "Cellar".into(),
                },
                list(&rack, 0, KEGS_MAX),
                Op::Readlink {
                    path: format!("opt/{name}"),
                },
            ],
        )
        .await
    {
        Err(ReadError::Root(_, f)) => return Ok(unknown("partial", format!("{prefix}: {f}"))),
        r => r?,
    };
    if !matches!(&res[0], OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::Dir) {
        return Ok(unknown("partial", "Cellar is not a real directory"));
    }
    let l = match listing(&res[1]) {
        Ok(l) => l,
        Err(Failure::NotFound) => return Ok(Reading::NotInstalled),
        Err(f) => return Ok(unknown("partial", format!("{rack}: {f}"))),
    };
    if !l.complete() {
        return Ok(unknown(
            "partial",
            format!("{rack} could not be read whole"),
        ));
    }
    let mut kegs = Vec::new();
    for e in children(l, &rack) {
        let keg = base(&e.path);
        if e.kind != Kind::Dir || !keg_ok(keg) || keg_version(keg).is_none() {
            return Ok(unknown("partial", format!("{} is not a keg", e.path)));
        }
        kegs.push(keg.to_owned());
    }
    let keg = match kegs.as_slice() {
        [] => return Ok(Reading::NotInstalled),
        [k] => k.clone(),
        _ => {
            let linked = match &res[2] {
                OpResult::Ok(Outcome::Link { target }) => kegs
                    .iter()
                    .find(|k| *target == format!("../Cellar/{name}/{k}"))
                    .cloned(),
                _ => None,
            };
            match linked {
                Some(k) => k,
                None => {
                    return Ok(unknown(
                        "opt_link_missing",
                        format!("{} kegs and no opt link to one of them", kegs.len()),
                    ));
                }
            }
        }
    };
    let version = keg_version(&keg).unwrap_or(&keg).to_owned();
    let res = r
        .ask(
            prefix,
            vec![read_receipt(
                format!("{rack}/{keg}/{RECEIPT}"),
                &FORMULA_POINTERS,
            )],
        )
        .await?;
    match fields(&res[0]) {
        Ok((doc, f)) if formula_receipt_ok(doc, f, &version) => Ok(Reading::Version(version)),
        Ok(_) => Ok(unknown("parse_failed", format!("{keg}: invalid receipt"))),
        Err(f) => Ok(unknown("parse_failed", format!("{keg}: receipt {f}"))),
    }
}

// --- Casks ---------------------------------------------------------------------

/// A cask's state (DESIGN 3.7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaskState {
    Installed {
        /// The first comma field of the version directory.
        version: String,
        version_dir: String,
        receipt: CaskReceipt,
    },
    Uncertain(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cask {
    pub token: String,
    pub state: CaskState,
}

/// The cask index (DESIGN 3.7.1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaskIndex {
    /// `Caskroom` opened as a real directory.
    pub root_ok: bool,
    pub casks: Vec<Cask>,
    /// Symlinked token directories: reported, not casks.
    pub symlinked: Vec<String>,
    /// What makes it incomplete; empty only when complete.
    pub problems: Vec<String>,
}

impl CaskIndex {
    pub fn complete(&self) -> bool {
        self.root_ok && self.problems.is_empty()
    }
}

/// The version and timestamp a cask's `.metadata` selects, and the type
/// of its receipt if present; or why it is uncertain.
struct Selected {
    version_dir: String,
    timestamp: String,
    receipt: Option<Kind>,
}

fn select(token: &str, meta: &Listing) -> Result<Selected, String> {
    let dir = format!("Caskroom/{token}/.metadata");
    if !meta.complete() {
        return Err(".metadata could not be read whole".into());
    }
    let receipt = meta
        .entries
        .iter()
        .find(|e| e.path == format!("{dir}/{RECEIPT}"))
        .map(|e| e.kind);
    let mut stamps: Vec<(String, String)> = Vec::new();
    for v in children(meta, &dir) {
        let name = base(&v.path);
        if name == RECEIPT {
            continue;
        }
        if v.kind != Kind::Dir {
            return Err(format!("version entry {name} is not a directory"));
        }
        for t in children(meta, &v.path) {
            let ts = base(&t.path);
            if t.kind != Kind::Dir || !timestamp_ok(ts) {
                return Err(format!("{name}/{ts} is not a metadata timestamp"));
            }
            stamps.push((ts.to_owned(), name.to_owned()));
        }
    }
    let Some(max) = stamps.iter().map(|(t, _)| t.clone()).max() else {
        return Err("no metadata timestamps".into());
    };
    let mut at: Vec<&String> = stamps
        .iter()
        .filter(|(t, _)| *t == max)
        .map(|(_, v)| v)
        .collect();
    at.dedup();
    match at.as_slice() {
        [v] => Ok(Selected {
            version_dir: (*v).clone(),
            timestamp: max,
            receipt,
        }),
        _ => Err("the latest timestamp is in more than one version".into()),
    }
}

/// The second read of each selected cask: its `Casks` directory and, if
/// there is a receipt file, the receipt.
fn second_ops(token: &str, s: &Selected) -> Vec<Op> {
    let meta = format!("Caskroom/{token}/.metadata");
    let mut ops = vec![list_metadata(
        &format!("{meta}/{}/{}/Casks", s.version_dir, s.timestamp),
        0,
    )];
    if s.receipt == Some(Kind::File) {
        ops.push(read_receipt(format!("{meta}/{RECEIPT}"), &CASK_POINTERS));
    }
    ops
}

/// The cask's state from its selection and second read.
fn judge(token: &str, s: &Selected, res: &[OpResult]) -> CaskState {
    let casks = format!(
        "Caskroom/{token}/.metadata/{}/{}/Casks",
        s.version_dir, s.timestamp
    );
    let l = match listing(&res[0]) {
        Ok(l) if l.complete() => l,
        Ok(_) => return CaskState::Uncertain("Casks could not be read whole".into()),
        Err(f) => return CaskState::Uncertain(format!("Casks is not a directory ({f})")),
    };
    let file = [
        format!("{token}.json"),
        format!("{token}.internal.json"),
        format!("{token}.rb"),
    ]
    .into_iter()
    .find_map(|n| l.entries.iter().find(|e| e.path == format!("{casks}/{n}")));
    match file {
        Some(e) if e.kind == Kind::File => {}
        Some(e) => {
            return CaskState::Uncertain(format!(
                "the caskfile {} is not a regular file",
                base(&e.path)
            ));
        }
        None => return CaskState::Uncertain("no caskfile".into()),
    }
    let receipt = match s.receipt {
        None => CaskReceipt::Absent,
        Some(Kind::File) => match fields(&res[1]) {
            Ok((doc, f)) => cask_receipt(doc, f, &s.version_dir),
            Err(f) => CaskReceipt::Invalid(format!("the receipt did not read ({f})")),
        },
        Some(_) => CaskReceipt::Invalid("the receipt is not a regular file".into()),
    };
    CaskState::Installed {
        version: s
            .version_dir
            .split(',')
            .next()
            .unwrap_or(&s.version_dir)
            .to_owned(),
        version_dir: s.version_dir.clone(),
        receipt,
    }
}

/// Reads the cask index beneath `prefix`.
pub async fn cask_index(r: &Reader<'_>, prefix: &str) -> Result<CaskIndex, ReadError> {
    let mut idx = CaskIndex::default();
    let res = match r.ask(prefix, vec![list("Caskroom", 0, CASKS_MAX)]).await {
        Ok(res) => res,
        Err(ReadError::Root(_, f)) => {
            idx.problems.push(format!("{prefix} did not open ({f})"));
            return Ok(idx);
        }
        Err(e) => return Err(e),
    };
    let root = match listing(&res[0]) {
        Ok(l) => l,
        Err(f) => {
            idx.problems
                .push(format!("Caskroom is not a readable real directory ({f})"));
            return Ok(idx);
        }
    };
    idx.root_ok = true;
    for p in &root.partial {
        idx.problems.push(format!("{}: {:?}", p.path, p.problem));
    }
    let mut tokens = Vec::new();
    for e in children(root, "Caskroom") {
        let token = base(&e.path);
        match e.kind {
            Kind::Symlink => idx.symlinked.push(token.to_owned()),
            Kind::Dir if brew_name_ok(token) && !spoiled(root, &e.path) => {
                tokens.push(token.to_owned());
            }
            Kind::Dir => idx
                .problems
                .push(format!("{}: invalid token directory", e.path)),
            // Homebrew lists only directories as casks.
            Kind::File | Kind::Other => {}
        }
    }
    let res = r
        .ask(
            prefix,
            tokens
                .iter()
                .map(|t| list_metadata(&format!("Caskroom/{t}/.metadata"), 1))
                .collect(),
        )
        .await?;
    let mut selected = Vec::new();
    for (token, res) in tokens.iter().zip(&res) {
        match listing(res) {
            Ok(l) => match select(token, l) {
                Ok(s) => selected.push((token.clone(), s)),
                Err(why) => idx.casks.push(Cask {
                    token: token.clone(),
                    state: CaskState::Uncertain(why),
                }),
            },
            // A missing or symlinked `.metadata`: no timestamps.
            Err(f) => idx.casks.push(Cask {
                token: token.clone(),
                state: CaskState::Uncertain(format!("no metadata timestamps ({f})")),
            }),
        }
    }
    let ops: Vec<Op> = selected
        .iter()
        .flat_map(|(t, s)| second_ops(t, s))
        .collect();
    let res = r.ask(prefix, ops).await?;
    let mut at = 0;
    for (token, s) in selected {
        let n = second_ops(&token, &s).len();
        let Some(slice) = res.get(at..at + n) else {
            return Err(ReadError::Helper(HelperError::Protocol(
                "missing result".into(),
            )));
        };
        at += n;
        idx.casks.push(Cask {
            state: judge(&token, &s, slice),
            token,
        });
    }
    idx.casks.sort_by(|a, b| a.token.cmp(&b.token));
    for c in &idx.casks {
        if let CaskState::Installed {
            receipt: CaskReceipt::Invalid(why),
            ..
        } = &c.state
        {
            idx.problems.push(format!("{}: {why}", c.token));
        }
    }
    Ok(idx)
}

/// A cask's `.metadata`, listed one directory at a time (review P246-C3):
/// the directory itself, then each version directory in it, each by its
/// own operation of depth 0, so a reader held to the denylist checks every
/// directory before it is opened. The listings joined are what one listing
/// of depth 1 gives the selection; more than [`METADATA_MAX`] entries in
/// all mark it capped.
async fn metadata_listing(
    r: &Reader<'_>,
    prefix: &str,
    token: &str,
) -> Result<Result<Listing, Failure>, ReadError> {
    let meta = format!("Caskroom/{token}/.metadata");
    let res = r.ask(prefix, vec![list_metadata(&meta, 0)]).await?;
    let mut joined = match listing(&res[0]) {
        Ok(l) => l.clone(),
        Err(f) => return Ok(Err(f)),
    };
    // Review P248-C4: the version directory is a name exploration's
    // bounded listing returns only when `.metadata` holds at most that
    // many entries, hidden ones included; beyond it the listing is not
    // whole, and nothing is selected.
    if !joined.complete() || joined.entries.len() > crate::explore::LIST_MAX {
        joined.capped = true;
        return Ok(Ok(joined));
    }
    let dirs: Vec<String> = children(&joined, &meta)
        .filter(|e| e.kind == Kind::Dir)
        .map(|e| e.path.clone())
        .collect();
    if !dirs.is_empty() {
        let res = r
            .ask(prefix, dirs.iter().map(|d| list_metadata(d, 0)).collect())
            .await?;
        for (d, res) in dirs.iter().zip(&res) {
            match listing(res) {
                Ok(l) => {
                    joined.entries.extend(l.entries.iter().cloned());
                    joined.partial.extend(l.partial.iter().cloned());
                    joined.capped |= l.capped;
                }
                Err(_) => joined.partial.push(Partial {
                    path: d.clone(),
                    problem: Problem::Unreadable,
                }),
            }
        }
    }
    if joined.entries.len() > METADATA_MAX as usize {
        joined.capped = true;
    }
    Ok(Ok(joined))
}

/// `brew_cask_version` (DESIGN 3.7.1): the record's token directory and
/// its metadata, read as the index reads each cask.
pub async fn cask_version(r: &Reader<'_>, prefix: &str, token: &str) -> Result<Reading, ReadError> {
    if !brew_name_ok(token) {
        return Ok(unknown("parse_failed", "invalid cask token"));
    }
    let res = match r
        .ask(
            prefix,
            vec![
                Op::Stat {
                    path: "Caskroom".into(),
                },
                Op::Stat {
                    path: format!("Caskroom/{token}"),
                },
            ],
        )
        .await
    {
        Err(ReadError::Root(_, f)) => return Ok(unknown("partial", format!("{prefix}: {f}"))),
        r => r?,
    };
    if !matches!(&res[0], OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::Dir) {
        return Ok(unknown("partial", "Caskroom is not a real directory"));
    }
    match &res[1] {
        OpResult::Ok(Outcome::Entry(e)) if e.kind == Kind::Dir => {}
        OpResult::Err(Failure::NotFound) => return Ok(Reading::NotInstalled),
        OpResult::Ok(Outcome::Entry(e)) => {
            return Ok(unknown(
                "uncertain",
                format!(
                    "the token directory is a {:?}, which Homebrew skips",
                    e.kind
                ),
            ));
        }
        OpResult::Err(f) => return Ok(unknown("partial", format!("Caskroom/{token}: {f}"))),
        OpResult::Ok(_) => return Ok(unknown("partial", "unexpected answer")),
    }
    let meta = metadata_listing(r, prefix, token).await?;
    let s = match meta.as_ref() {
        Ok(l) => match select(token, l) {
            Ok(s) => s,
            Err(why) => return Ok(unknown("uncertain", why)),
        },
        Err(f) => {
            return Ok(unknown(
                "uncertain",
                format!("no metadata timestamps ({f})"),
            ));
        }
    };
    let res = r.ask(prefix, second_ops(token, &s)).await?;
    Ok(match judge(token, &s, &res) {
        CaskState::Uncertain(why) => unknown("uncertain", why),
        CaskState::Installed {
            receipt: CaskReceipt::Invalid(why),
            ..
        } => unknown("parse_failed", why),
        CaskState::Installed { version, .. } => Reading::Version(version),
    })
}

// --- App ownership ---------------------------------------------------------------

/// `cask_ownership_certain` (DESIGN 3.7.1, review P89-C7, P90-C5): every
/// cask is known and says, explicitly and completely, what it installs.
pub fn cask_ownership_certain(idx: &CaskIndex) -> bool {
    idx.complete()
        && idx.casks.iter().all(|c| {
            matches!(
                &c.state,
                CaskState::Installed {
                    receipt: CaskReceipt::Valid {
                        explicit: true,
                        kinds_named: true,
                        ..
                    },
                    ..
                }
            )
        })
}

/// Who installed an `.app` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppOwner {
    /// A valid app list of this cask names it.
    HomebrewCask(String),
    /// Homebrew did not: only when ownership is certain.
    Vendor,
    Unverified,
}

/// The cask whose valid app list names `bundle`, if any.
fn claimed_by<'i>(idx: &'i CaskIndex, bundle: &str) -> Option<&'i str> {
    idx.casks.iter().find_map(|c| match &c.state {
        CaskState::Installed {
            receipt: CaskReceipt::Valid { apps, .. },
            ..
        } if apps.iter().any(|a| a == bundle) => Some(c.token.as_str()),
        _ => None,
    })
}

/// The listing's label for a bundle in the applications directory.
pub fn app_owner(idx: &CaskIndex, bundle: &str) -> AppOwner {
    match claimed_by(idx, bundle) {
        Some(t) => AppOwner::HomebrewCask(t.to_owned()),
        None if cask_ownership_certain(idx) => AppOwner::Vendor,
        None => AppOwner::Unverified,
    }
}

/// A cataloged app's ownership (DESIGN 3.7.1): *vendor* only if ownership
/// is certain, the record's cask token, if any, is not in the index, and
/// no app list claims the bundle. A claiming cask is named.
pub fn app_record_owner(idx: &CaskIndex, token: Option<&str>, bundle: &str) -> AppOwner {
    if let Some(t) = claimed_by(idx, bundle) {
        return AppOwner::HomebrewCask(t.to_owned());
    }
    let listed = token.is_some_and(|t| idx.casks.iter().any(|c| c.token == t));
    if cask_ownership_certain(idx) && !listed {
        AppOwner::Vendor
    } else {
        AppOwner::Unverified
    }
}

// --- The inventory listing ---------------------------------------------------------

/// The `.app` bundles directly in the applications directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppsListing {
    pub bundles: Vec<String>,
    pub problems: Vec<String>,
}

/// Lists the bundles directly in `apps_root`, at most [`APPS_MAX`].
pub async fn apps(r: &Reader<'_>, apps_root: &str) -> Result<AppsListing, ReadError> {
    let mut out = AppsListing::default();
    let res = match r.ask(apps_root, vec![list("", 0, APPS_MAX)]).await {
        Ok(res) => res,
        Err(ReadError::Root(_, f)) => {
            out.problems.push(format!("{apps_root} did not open ({f})"));
            return Ok(out);
        }
        Err(e) => return Err(e),
    };
    match listing(&res[0]) {
        Ok(l) => {
            for p in &l.partial {
                out.problems.push(format!("{}: {:?}", p.path, p.problem));
            }
            out.bundles = children(l, "")
                .filter(|e| e.kind == Kind::Dir && e.path.ends_with(".app") && !spoiled(l, &e.path))
                .map(|e| e.path.clone())
                .collect();
        }
        Err(f) => out.problems.push(format!("{apps_root}: {f}")),
    }
    Ok(out)
}

/// `brew_list`, rebuilt (DESIGN 3.7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrewInventory {
    pub formulae: FormulaInventory,
    pub casks: CaskIndex,
    pub apps: Vec<(String, AppOwner)>,
    pub apps_problems: Vec<String>,
}

impl BrewInventory {
    /// Nothing is missing from it; a partial inventory never says that
    /// something is absent.
    pub fn complete(&self) -> bool {
        self.formulae.complete() && self.casks.complete() && self.apps_problems.is_empty()
    }
}

/// Reads the inventory beneath `prefix` and the bundles in `apps_root`.
pub async fn inventory(
    r: &Reader<'_>,
    prefix: &str,
    apps_root: &str,
) -> Result<BrewInventory, ReadError> {
    let formulae = formula_inventory(r, prefix).await?;
    let casks = cask_index(r, prefix).await?;
    let listed = apps(r, apps_root).await?;
    let apps = listed
        .bundles
        .iter()
        .map(|b| (b.clone(), app_owner(&casks, b)))
        .collect();
    Ok(BrewInventory {
        formulae,
        casks,
        apps,
        apps_problems: listed.problems,
    })
}
