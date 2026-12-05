//! The source audit of the follower's boundary (review P210-C1; it
//! replaces review P208's substring blacklist; owner decision 71 replaced
//! its hand-written token reader with a maintained Rust parser).
//!
//! **What enforces the boundary is types.** The follower's functions
//! (`commands/follow.rs`) receive a `Recovery` and a `Ctx`, never
//! `CommandDeps` or `RootDeps`; the transport, the signer and the poll
//! interval sit in `Recovery`'s private fields, so code outside
//! `commands/bound.rs` cannot name them. To reach the host, sign or wait
//! another way, the follower needs a new import or path.
//!
//! **What the audit adds** is a check that no such import, path, macro or
//! await was added. It parses each file with `syn` (a dev-dependency of
//! this crate only) and walks the syntax tree with a visitor, so comments
//! and literals are never code. A file that does not parse fails, and so
//! does any form the visitor does not read (one `syn` keeps only as raw
//! tokens). An allowed macro's arguments are parsed by that macro's own
//! grammar and checked like any other code: `format!`, `assert!` and
//! `debug_assert!` take expressions; `matches!` an expression, a pattern
//! and a guard; `vec!` a list or `x; n`; the prologue's `json!` objects
//! (their keys literals or parenthesised expressions), arrays and
//! expressions. Arguments the grammar does not read fail the audit. An
//! attribute's arguments are parsed as nested attribute syntax and checked
//! the same way. A *name* below is any identifier in the tree, outside
//! `use` items: of an item, a field, a binding, a path segment, a method
//! or a generic parameter (lifetimes and labels are not names). Every
//! refusal found is reported. The rules:
//!
//! - **the follower** (`follow.rs`): refuses any `use` outside an exact
//!   allowlist (and any renaming `as`); any path rooted in a module
//!   (`super::`, `crate::`, a crate, a leading `::`) outside an exact
//!   allowlist; any macro but `format!`, `matches!`, `vec!`, `assert!`
//!   and `debug_assert!` (so `macro_rules!` too); `mod`, `extern` and
//!   `unsafe`; an `async` block or closure; the names of the transport,
//!   the signer, their traits and the dependencies; and every `.await`
//!   except on `rec.run(…)`, `rec.send(…)`, `rec.sleep()` or a call of an
//!   `async fn` defined in the file itself (whose body the same rules
//!   read). There are no store or channel awaits in the follower: the
//!   store is synchronous; an await of either would have to be added here
//!   explicitly.
//! - **the bound** (`bound.rs`): the same import, path, macro and keyword
//!   allowlists, its own; `async` and `.await` only in `Recovery::call`,
//!   `run`, `send` and `sleep` (each defined once); every `self.call(…)`
//!   given one direct closure (`|a| body`, its parameters plain names; not
//!   a block or other expression, whose evaluation would come before
//!   `call` reads the bound; review P212-C2); in `run`, `send` and
//!   `sleep`, every `.await` on `self.call(…)` or inside that closure's
//!   body, and the transport's and the signer's calls and the timer only
//!   inside that body; in `call`, only the await of the future `f` it
//!   was given, and no such call; reads of the `transport`, `signer` and
//!   `poll` fields only in those four; and those names otherwise only
//!   where they are declared and bound (`struct Recovery`, `start`,
//!   `root`).
//! - **the prologue** (`commands.rs`): each entry point's exact suffix
//!   (review P212-C1). After the statement `let (rec, cx) =
//!   Recovery::host(…)?;` (or `root`) in the function's own body come at
//!   most the one permitted failpoint (`ud_store::faults::failpoint("…");`)
//!   and then `follow::host(rec, &cx, …).await` (or `root`) as the
//!   function's final expression: its other arguments each a name, a
//!   reference to one or a field read of one, never `d` or `rd`, and
//!   nothing after the `.await`. So nothing, an aliased wait included,
//!   runs between the boundary and the follower, and nothing after it.
//!   Every `Recovery`, every `follow` (but `mod follow`) and every
//!   `.await` in the prologue must be one such suffix's. Besides: no read
//!   of a `signer` field, no signer, sender or timer name (a `.transport`
//!   read is not refused: the host card's own `transport` field is read
//!   in the prologue, and the transport cannot be used without an await);
//!   no module but `audit`, `bound` and `follow`. The prologue may use the
//!   full dependencies before the boundary (validation and admission), so
//!   its imports are not restricted, and what it does there is checked
//!   only for those names and awaits.
//!
//! **What it does not prove.** It is a syntax-level regression guard: it
//! reads the names and shapes of the syntax tree, not types or resolved
//! paths, and does not model Rust's semantics. It does not look into the
//! methods of the allowlisted types (a new blocking or waiting method on
//! `Store`, `OutputLog` or `HostSpec` called from the follower is not
//! seen); a busy loop on the clock is a wait it cannot see; a synchronous
//! call made before the prologue's boundary through an aliased import is
//! not seen either; and it trusts the compiler to refuse a name that is
//! not in scope. It catches a new import, path, macro, module or await, or
//! a change to the prologue's suffix or to how `call` is given its work,
//! which is what a way around the types would need. The failpoint tests
//! (`ud-exec/tests/commands.rs`) check, for the branches they run, that
//! every call sat between the two checks.

use std::collections::{BTreeMap, BTreeSet};

use quote::ToTokens;
use syn::ext::IdentExt;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{
    Abi, Attribute, Block, Expr, ExprAwait, ExprCall, ExprClosure, ExprField, ExprMethodCall,
    ForeignItem, Ident, ImplItem, ImplItemFn, Item, ItemFn, ItemMod, ItemStruct, ItemUse, Lifetime,
    Lit, Local, Macro, Member, Meta, MetaList, Pat, Path, PathArguments, Signature, Stmt, Token,
    TraitItem, TraitItemFn, Type, TypeParamBound, UseTree, Visibility,
};

const BOUND: &str = include_str!("bound.rs");
const FOLLOW: &str = include_str!("follow.rs");
const PROLOGUE: &str = include_str!("../commands.rs");

/// Which file a source is audited as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Prologue,
    Bound,
    Follow,
}

/// The follower's imports, exactly.
const FOLLOW_USES: &[&str] = &[
    "chrono::DateTime",
    "chrono::Utc",
    "ud_adapters::root::ActRequest",
    "ud_adapters::root::ClientError",
    "ud_adapters::root::OutputLog",
    "ud_adapters::root::RequestId",
    "ud_adapters::root::RunMessage",
    "ud_adapters::root::Scope",
    "ud_adapters::root::go_in_time",
    "ud_adapters::root_output::OVERLAP",
    "ud_adapters::root_output::show_prefix",
    "ud_core::hosts::HostSpec",
    "ud_root_proto::MAX_OUTPUT_BYTES",
    "ud_root_proto::Reply",
    "ud_root_proto::State",
    "ud_store::StoreError",
    "super::bound::Call",
    "super::bound::Ctx",
    "super::bound::Ran",
    "super::bound::Recovery",
    "super::bound::Sent",
    "super::COMMAND_OUTPUT_LIMIT",
    "super::CommandAnswer",
    "super::CommandResult",
    "super::HostResult",
    "super::NEXT_REQUEST_WITHHELD",
    "super::NOT_STARTED",
    "super::RootResult",
    "super::launch_argv",
    "super::output_argv",
    "super::poll_argv",
    "super::read_poll",
    "super::stop_argv",
];

/// The follower's paths rooted in a module, exactly.
const FOLLOW_PATHS: &[&str] = &["serde_json::to_string", "str::to_owned"];

/// The bound's imports, exactly.
const BOUND_USES: &[&str] = &[
    "std::future::Future",
    "std::sync::Arc",
    "std::time::Duration",
    "chrono::DateTime",
    "chrono::Utc",
    "ud_adapters::root::ClientError",
    "ud_adapters::root::OutputLog",
    "ud_adapters::root::RunMessage",
    "ud_adapters::root::RunSigner",
    "ud_adapters::root::Scope",
    "ud_adapters::root::SignError",
    "ud_adapters::root::Signed",
    "ud_adapters::transport::CmdOutput",
    "ud_adapters::transport::FixedEnv",
    "ud_adapters::transport::Transport",
    "ud_adapters::transport::TransportError",
    "ud_core::clock::Clock",
    "ud_core::hosts::HostSpec",
    "ud_core::redact::Redactor",
    "ud_root_proto::Reply",
    "ud_store::Store",
    "ud_store::StoreError",
    "super::CommandDeps",
    "super::Held",
    "super::RootDeps",
    "super::held_refusal",
];

/// The bound's paths rooted in a module, exactly.
const BOUND_PATHS: &[&str] = &[
    "chrono::Duration",
    "std::future::ready",
    "tokio::time::sleep",
    "tokio::time::timeout",
    "ud_adapters::root::send_within",
    "ud_store::faults::failpoint",
];

/// Macros the bound and the follower may use; the prologue also builds
/// its ledger text with `serde_json::json!`.
const MACROS: &[&str] = &["format", "matches", "vec", "assert", "debug_assert"];

/// Calls that reach the host, sign or wait.
const POWER_CALLS: &[&str] = &[
    "sign_run",
    "send_within",
    "send_capped",
    "run_with_input",
    "tokio",
    "thread",
    "sleep",
];

/// The fields and bindings that hold the transport, the signer and the
/// poll interval in the bound.
const POWER_FIELDS: &[&str] = &["transport", "signer", "poll"];

/// The bound's functions that may await and call the transport, the
/// signer or the timer.
const BOUNDED: &[&str] = &["call", "run", "send", "sleep"];

/// Where the bound may name its power fields otherwise: declared in its
/// struct, and bound at the boundary by its functions.
const BINDING_STRUCT: &str = "Recovery";
const BINDING_FNS: &[&str] = &["start", "root"];

/// The innermost function or struct a part of the tree is in (`None`
/// outside both, as in an `impl` header): the bound's rules depend on it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Region {
    None,
    Fn(String),
    Struct(String),
}

impl Region {
    /// `call`, `run`, `send` or `sleep`.
    fn bounded(&self) -> bool {
        matches!(self, Region::Fn(n) if BOUNDED.contains(&n.as_str()))
    }

    /// `Recovery::call`, the primitive.
    fn is_call(&self) -> bool {
        matches!(self, Region::Fn(n) if n == "call")
    }

    /// `struct Recovery`, `start` or `root`.
    fn binding(&self) -> bool {
        match self {
            Region::Fn(n) => BINDING_FNS.contains(&n.as_str()),
            Region::Struct(n) => n == BINDING_STRUCT,
            Region::None => false,
        }
    }
}

impl std::fmt::Display for Region {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Region::None => Ok(()),
            Region::Fn(n) => write!(f, "fn {n}"),
            Region::Struct(n) => write!(f, "struct {n}"),
        }
    }
}

/// Names the follower may not use at all.
const FOLLOW_REFUSED: &[&str] = &[
    "transport",
    "signer",
    "sign_run",
    "send_within",
    "send_capped",
    "run_with_input",
    "tokio",
    "thread",
    "RunSigner",
    "CommandDeps",
    "RootDeps",
];

/// Where a name stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Anywhere not listed below.
    Plain,
    /// After a `.`: a field read or a method's name.
    Field,
    /// A path whose value is read or called through: before a `.`.
    Receiver,
    /// A function's own name, where it is defined.
    Defined,
}

/// What an allowed macro's grammar reads from its arguments.
enum Arg {
    Expr(Expr),
    Pat(Pat),
}

/// The syntax-tree walk: every refusal it finds.
struct Audit {
    kind: Kind,
    errors: Vec<String>,
    /// The `fn NAME` or `struct NAME` items being read, innermost last.
    region: Vec<Region>,
    /// Inside the body of a direct closure given to `self.call` (bound).
    in_call: usize,
    /// The file's own `async fn`s (follower).
    local: BTreeSet<String>,
    /// The methods called on `rec` (follower).
    rec_calls: BTreeSet<String>,
    /// How many times each `fn NAME` and `struct NAME` is defined.
    defined: BTreeMap<Region, usize>,
    /// The `<T>::` or `<T as …>::` before the next path, as its position:
    /// that path's leading `::` follows the `>`.
    qualified: Option<usize>,
}

fn audit(kind: Kind, src: &str) -> Result<(), String> {
    let file = syn::parse_file(src).map_err(|e| format!("the source does not parse: {e}"))?;
    let mut local = AsyncFns::default();
    local.visit_file(&file);
    let mut a = Audit {
        kind,
        errors: Vec::new(),
        region: Vec::new(),
        in_call: 0,
        local: local.0,
        rec_calls: BTreeSet::new(),
        defined: BTreeMap::new(),
        qualified: None,
    };
    a.visit_file(&file);
    a.finish();
    if a.errors.is_empty() {
        Ok(())
    } else {
        Err(a.errors.join("; "))
    }
}

/// The names of a file's `async fn`s.
#[derive(Default)]
struct AsyncFns(BTreeSet<String>);

impl<'ast> Visit<'ast> for AsyncFns {
    fn visit_signature(&mut self, s: &'ast Signature) {
        if s.asyncness.is_some() {
            self.0.insert(s.ident.unraw().to_string());
        }
        visit::visit_signature(self, s);
    }
}

/// A word as it is written: no `r#`.
fn word(i: &Ident) -> String {
    i.unraw().to_string()
}

/// The first token of `t`, a group by its opening delimiter.
fn first_token(t: &impl ToTokens) -> String {
    let Some(tok) = t.to_token_stream().into_iter().next() else {
        return "}".to_owned();
    };
    let s = tok.to_string();
    match s.chars().next() {
        Some(c @ ('{' | '(' | '[')) => c.to_string(),
        _ => s,
    }
}

/// `t` printed without spaces.
fn compact(t: &impl ToTokens) -> String {
    t.to_token_stream().to_string().replace(' ', "")
}

/// The segments of a path expression without a leading `::`, a `<T>::`
/// or generic arguments.
fn plain_path(e: &Expr) -> Option<Vec<String>> {
    let Expr::Path(p) = e else { return None };
    let plain = p.attrs.is_empty()
        && p.qself.is_none()
        && p.path.leading_colon.is_none()
        && p.path.segments.iter().all(|s| s.arguments.is_none());
    plain.then(|| p.path.segments.iter().map(|s| word(&s.ident)).collect())
}

/// The one name a path expression is.
fn plain_name(e: &Expr) -> Option<String> {
    plain_path(e)
        .filter(|p| p.len() == 1)
        .and_then(|mut p| p.pop())
}

/// What an `.await` awaits, if it is a call of a name or a method call
/// on a plain name: the receiver (`Some("::")` for a call of a longer
/// path) and the name.
fn awaited(e: &Expr) -> Option<(Option<String>, String)> {
    match e {
        Expr::MethodCall(m) if m.turbofish.is_none() => {
            plain_name(&m.receiver).map(|r| (Some(r), word(&m.method)))
        }
        Expr::Call(c) => {
            let Expr::Path(p) = &*c.func else {
                return None;
            };
            let last = p.path.segments.last().filter(|s| s.arguments.is_none())?;
            let plain =
                p.qself.is_none() && p.path.leading_colon.is_none() && p.path.segments.len() == 1;
            Some(((!plain).then(|| "::".to_owned()), word(&last.ident)))
        }
        _ => None,
    }
}

/// What an `.await` is on, for a refusal.
fn describe(target: Option<(Option<String>, String)>, base: &Expr) -> String {
    match target {
        Some((Some(r), n)) if r == "::" => format!("…::{n}(…)"),
        Some((Some(r), n)) => format!("{r}.{n}(…)"),
        Some((None, n)) => format!("{n}(…)"),
        None => compact(base),
    }
}

/// Expands a use tree under `prefix` into full paths.
fn use_paths(tree: &UseTree, prefix: &str, out: &mut Vec<String>) {
    let join = |s: &str| {
        if prefix.is_empty() {
            s.to_owned()
        } else {
            format!("{prefix}::{s}")
        }
    };
    match tree {
        UseTree::Path(p) => use_paths(&p.tree, &join(&word(&p.ident)), out),
        UseTree::Name(n) => out.push(join(&word(&n.ident))),
        // Kept with its new name, so no allowlist holds it.
        UseTree::Rename(r) => out.push(format!("{} as {}", join(&word(&r.ident)), word(&r.rename))),
        UseTree::Glob(_) => out.push(join("*")),
        UseTree::Group(g) => {
            for t in &g.items {
                use_paths(t, prefix, out);
            }
        }
    }
}

/// The closure `self.call(…)` is given, if its one argument is a direct
/// closure (`|a, b| body` or `|| body`, its parameters plain names, no
/// `move`, `async` or attribute; review P212-C2): what an argument block
/// or any other expression evaluates runs before `call` reads the bound.
fn direct_closure(args: &Punctuated<Expr, Token![,]>) -> Result<&ExprClosure, String> {
    let closure = match args.first() {
        Some(Expr::Closure(c))
            if args.len() == 1
                && c.attrs.is_empty()
                && c.lifetimes.is_none()
                && c.constness.is_none()
                && c.movability.is_none()
                && c.asyncness.is_none()
                && c.capture.is_none() =>
        {
            c
        }
        first => {
            let tok = first.map_or_else(|| ")".to_owned(), first_token);
            return Err(format!("`self.call` given `{tok}…`, not a direct closure"));
        }
    };
    let plain = closure.inputs.iter().all(|p| match p {
        Pat::Ident(i) => i.attrs.is_empty() && i.subpat.is_none(),
        Pat::Wild(w) => w.attrs.is_empty(),
        _ => false,
    });
    if !plain {
        return Err("a `self.call` closure whose parameters are not plain names".into());
    }
    Ok(closure)
}

/// The statement that builds the bound: `let (rec, cx) =
/// Recovery::host(…)?;` (or `root`), its two names plain.
struct Boundary<'a> {
    local: &'a Local,
    call: &'a ExprCall,
    rec: String,
    cx: String,
    /// `host` or `root`.
    name: String,
}

fn boundary(stmt: &Stmt) -> Option<Boundary<'_>> {
    let Stmt::Local(local) = stmt else {
        return None;
    };
    let Pat::Tuple(t) = &local.pat else {
        return None;
    };
    let init = local.init.as_ref()?;
    if init.diverge.is_some() || t.elems.len() != 2 || t.elems.trailing_punct() {
        return None;
    }
    let names = t
        .elems
        .iter()
        .map(|p| match p {
            Pat::Ident(i)
                if i.attrs.is_empty()
                    && i.by_ref.is_none()
                    && i.mutability.is_none()
                    && i.subpat.is_none() =>
            {
                Some(word(&i.ident))
            }
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let Expr::Try(tried) = &*init.expr else {
        return None;
    };
    let Expr::Call(call) = &*tried.expr else {
        return None;
    };
    if !tried.attrs.is_empty() || !call.attrs.is_empty() {
        return None;
    }
    let path = plain_path(&call.func)?;
    let [head, name] = path.as_slice() else {
        return None;
    };
    if head != "Recovery" || !matches!(name.as_str(), "host" | "root") {
        return None;
    }
    Some(Boundary {
        local,
        call,
        rec: names[0].clone(),
        cx: names[1].clone(),
        name: name.clone(),
    })
}

/// The one statement the prologue may have between the one that builds
/// the `Recovery` and the follower's call: `ud_store::faults::failpoint`
/// of one literal.
fn is_failpoint(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::Call(c), Some(_)) = stmt else {
        return false;
    };
    let literal = match c.args.first() {
        Some(Expr::Lit(l)) => {
            l.attrs.is_empty()
                && matches!(
                    l.lit,
                    Lit::Str(_) | Lit::ByteStr(_) | Lit::CStr(_) | Lit::Byte(_) | Lit::Char(_)
                )
        }
        _ => false,
    };
    c.attrs.is_empty()
        && plain_path(&c.func).is_some_and(|p| p == ["ud_store", "faults", "failpoint"])
        && c.args.len() == 1
        && !c.args.trailing_punct()
        && literal
}

/// A follower's argument that is a name, a reference to one or a field
/// read of one (`&`? name (`.` name)*): its text and its names.
fn simple_arg(e: &Expr) -> Option<(String, Vec<String>)> {
    let (amp, mut cur) = match e {
        Expr::Reference(r) if r.attrs.is_empty() && r.mutability.is_none() => ("&", &*r.expr),
        _ => ("", e),
    };
    let mut fields = Vec::new();
    while let Expr::Field(f) = cur {
        let Member::Named(n) = &f.member else {
            return None;
        };
        if !f.attrs.is_empty() {
            return None;
        }
        fields.push(word(n));
        cur = &f.base;
    }
    let mut names = vec![plain_name(cur)?];
    names.extend(fields.into_iter().rev());
    Some((format!("{amp}{}", names.join(".")), names))
}

/// How an argument that is not a simple one begins.
fn lead(e: &Expr) -> String {
    match e {
        Expr::Call(c) => format!("{}(", compact(&*c.func)),
        Expr::MethodCall(m) => format!("{}.{}(", compact(&*m.receiver), word(&m.method)),
        _ => first_token(e),
    }
}

/// The admitted suffix of an entry point.
struct Suffix<'a> {
    failpoint: Option<&'a Stmt>,
    call: &'a ExprCall,
}

/// `matches!(expr, pattern (if guard)?)`.
fn matches_args(input: ParseStream) -> syn::Result<Vec<Arg>> {
    let mut out = vec![Arg::Expr(input.parse()?)];
    input.parse::<Token![,]>()?;
    out.push(Arg::Pat(Pat::parse_multi_with_leading_vert(input)?));
    if input.peek(Token![if]) {
        input.parse::<Token![if]>()?;
        out.push(Arg::Expr(input.parse()?));
    }
    if input.peek(Token![,]) {
        input.parse::<Token![,]>()?;
    }
    Ok(out)
}

/// `vec![]`, `vec![a, b, …]` or `vec![x; n]`.
fn vec_args(input: ParseStream) -> syn::Result<Vec<Arg>> {
    let mut out = Vec::new();
    if input.is_empty() {
        return Ok(out);
    }
    out.push(Arg::Expr(input.parse()?));
    if input.peek(Token![;]) {
        input.parse::<Token![;]>()?;
        out.push(Arg::Expr(input.parse()?));
        return Ok(out);
    }
    while !input.is_empty() {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        out.push(Arg::Expr(input.parse()?));
    }
    Ok(out)
}

/// `json!(value)`.
fn json_args(input: ParseStream) -> syn::Result<Vec<Arg>> {
    let mut out = Vec::new();
    json_value(input, &mut out)?;
    Ok(out)
}

/// A `json!` value: an object whose keys are string literals or
/// expressions in parentheses, an array, or an expression.
fn json_value(input: ParseStream, out: &mut Vec<Arg>) -> syn::Result<()> {
    if input.peek(syn::token::Brace) {
        let content;
        syn::braced!(content in input);
        while !content.is_empty() {
            if content.peek(syn::LitStr) {
                content.parse::<syn::LitStr>()?;
            } else if content.peek(syn::token::Paren) {
                let key;
                syn::parenthesized!(key in content);
                out.push(Arg::Expr(key.parse()?));
                if !key.is_empty() {
                    return Err(key.error("one expression"));
                }
            } else {
                return Err(content.error("a `json!` key the audit does not read"));
            }
            content.parse::<Token![:]>()?;
            json_value(&content, out)?;
            if content.is_empty() {
                break;
            }
            content.parse::<Token![,]>()?;
        }
    } else if input.peek(syn::token::Bracket) {
        let content;
        syn::bracketed!(content in input);
        while !content.is_empty() {
            json_value(&content, out)?;
            if content.is_empty() {
                break;
            }
            content.parse::<Token![,]>()?;
        }
    } else {
        out.push(Arg::Expr(input.parse()?));
    }
    Ok(())
}

impl Audit {
    fn refuse(&mut self, why: impl Into<String>) {
        self.errors.push(why.into());
    }

    fn region(&self) -> Region {
        self.region.last().cloned().unwrap_or(Region::None)
    }

    /// The rules on a name.
    fn name(&mut self, ident: &Ident, at: Place) {
        let n = word(ident);
        let n = n.as_str();
        // An attribute's path may be a keyword (`#[unsafe(…)]`).
        if matches!(n, "unsafe" | "extern") {
            self.refuse(format!("`{n}` is refused"));
        }
        match self.kind {
            Kind::Follow => {
                if FOLLOW_REFUSED.contains(&n) {
                    self.refuse(format!("the follower names `{n}`"));
                }
            }
            Kind::Prologue => {
                if at == Place::Field && n == "signer" {
                    self.refuse("the prologue reads `.signer`");
                }
                if POWER_CALLS.contains(&n) {
                    self.refuse(format!("the prologue names `{n}`"));
                }
                // The suffix's own are not read as names.
                if n == "Recovery" {
                    self.refuse(
                        "`Recovery` other than in `let (rec, cx) = Recovery::host|root(…)?;`",
                    );
                }
                if n == "follow" {
                    self.refuse("the follower named other than as an entry point's tail");
                }
            }
            Kind::Bound => self.bound_name(n, at),
        }
    }

    fn bound_name(&mut self, n: &str, at: Place) {
        let region = self.region();
        let bounded = region.bounded();
        let defined = at == Place::Defined;
        let power = POWER_CALLS.contains(&n);
        let held = POWER_FIELDS.contains(&n);
        if power && !defined && !bounded {
            self.refuse(format!("`{n}` in the bound's `{region}`"));
        }
        if held && !defined {
            if at == Place::Field && !bounded {
                self.refuse(format!("a read of `.{n}` in the bound's `{region}`"));
            }
            if at != Place::Field && !bounded && !region.binding() {
                self.refuse(format!("`{n}` named in the bound's `{region}`"));
            }
        }
        // Inside `call`: only the future it was given.
        if region.is_call() && power {
            self.refuse(format!("`{n}` used in the bound's `fn call`"));
        }
        // Inside `run`, `send` and `sleep`: only through `self.call`.
        if bounded && !region.is_call() {
            let receiver = held && at == Place::Receiver;
            if (power || receiver) && !defined && self.in_call == 0 {
                self.refuse(format!(
                    "`{n}` used in the bound's `{region}` outside `self.call`'s closure"
                ));
            }
        }
    }

    /// A path: no leading `::`; a path rooted in a module only from the
    /// allowlist; its names. A macro's own name (its last segment) is
    /// checked as a macro.
    fn path(&mut self, path: &Path, last: Place, is_macro: bool) {
        match self.qualified.take() {
            // `<T>::a::b`: what follows `>::` is not rooted in a module.
            Some(0) => {}
            Some(_) => self.module_path(path, is_macro),
            None if path.leading_colon.is_some() => self.refuse("a path that starts with `::`"),
            None => self.module_path(path, is_macro),
        }
        let n = path.segments.len();
        for (i, seg) in path.segments.iter().enumerate() {
            let is_last = i + 1 == n;
            if is_macro && is_last {
                continue;
            }
            let at = if is_last && seg.arguments.is_none() {
                last
            } else {
                Place::Plain
            };
            self.name(&seg.ident, at);
            self.visit_path_arguments(&seg.arguments);
        }
    }

    /// A path whose first segment is a lowercase name followed by `::`, up
    /// to its first uppercase segment or generic arguments, must be on the
    /// allowlist (the follower and the bound).
    fn module_path(&mut self, path: &Path, is_macro: bool) {
        let allowed = match self.kind {
            Kind::Prologue => return,
            Kind::Bound => BOUND_PATHS,
            Kind::Follow => FOLLOW_PATHS,
        };
        let segs: Vec<_> = path.segments.iter().collect();
        let Some(first) = segs.first() else {
            return;
        };
        let turbofish = matches!(
            &first.arguments,
            PathArguments::AngleBracketed(a) if a.colon2_token.is_some()
        );
        if (segs.len() < 2 && !turbofish) || word(&first.ident).starts_with(char::is_uppercase) {
            return;
        }
        let take = if is_macro { segs.len() - 1 } else { segs.len() };
        let mut joined = Vec::new();
        for seg in &segs[..take] {
            let s = word(&seg.ident);
            let stop = s.starts_with(char::is_uppercase) || !seg.arguments.is_none();
            joined.push(s);
            if stop {
                break;
            }
        }
        let joined = joined.join("::");
        if !allowed.contains(&joined.as_str()) {
            self.refuse(format!("the path `{joined}` is not on the allowlist"));
        }
    }

    /// An expression read or called through (before a `.`).
    fn receiver(&mut self, e: &Expr) {
        match e {
            Expr::Path(p) => {
                for a in &p.attrs {
                    self.visit_attribute(a);
                }
                if let Some(q) = &p.qself {
                    self.visit_qself(q);
                }
                self.path(&p.path, Place::Receiver, false);
            }
            _ => self.visit_expr(e),
        }
    }

    /// An `async` block, closure or function in the current region.
    fn asyncness(&mut self, block: bool) {
        let region = self.region();
        match self.kind {
            Kind::Follow if block => self.refuse("an `async` block in the follower"),
            Kind::Bound if !region.bounded() => {
                self.refuse(format!("`async` in the bound's `{region}`"));
            }
            _ => {}
        }
    }

    /// A function: its attributes and visibility outside it, its
    /// signature and body inside its region.
    fn item_fn(
        &mut self,
        attrs: &[Attribute],
        vis: Option<&Visibility>,
        sig: &Signature,
        block: Option<&Block>,
    ) {
        for a in attrs {
            self.visit_attribute(a);
        }
        if let Some(v) = vis {
            self.visit_visibility(v);
        }
        self.region.push(Region::Fn(word(&sig.ident)));
        self.visit_signature(sig);
        if let Some(b) = block {
            self.fn_body(b);
        }
        self.region.pop();
    }

    /// A function's own body; in the prologue, with its entry point's
    /// suffix (review P212-C1).
    fn fn_body(&mut self, block: &Block) {
        if self.kind != Kind::Prologue {
            self.visit_block(block);
            return;
        }
        let stmts = &block.stmts;
        for (i, stmt) in stmts.iter().enumerate() {
            let Some(b) = boundary(stmt) else {
                self.visit_stmt(stmt);
                continue;
            };
            // The statement, but for the `Recovery::host|root` it calls.
            for a in &b.local.attrs {
                self.visit_attribute(a);
            }
            self.visit_pat(&b.local.pat);
            for a in &b.call.args {
                self.visit_expr(a);
            }
            match self.suffix(&b, &stmts[i + 1..]) {
                Ok(s) => {
                    // The failpoint as any code; of the follower's call,
                    // its arguments.
                    if let Some(f) = s.failpoint {
                        self.visit_stmt(f);
                    }
                    for a in &s.call.args {
                        self.visit_expr(a);
                    }
                    return;
                }
                Err(why) => self.refuse(why),
            }
        }
    }

    /// An entry point's exact suffix, after the boundary `b` (review
    /// P212-C1):
    ///
    /// ```text
    /// let (rec, cx) = Recovery::host(…)?;
    /// [ud_store::faults::failpoint("…");]
    /// follow::host(rec, &cx, a, &b, c.f, …).await
    /// }
    /// ```
    ///
    /// (`root` for `root`): at most the permitted failpoint; the
    /// follower's call of the same name, given the bound, a reference to
    /// the context and arguments that are each a name, a reference to one
    /// or a field read of one, never `d` or `rd`; its `.await`; and then
    /// nothing, so the call is the function's final expression.
    fn suffix<'a>(&self, b: &Boundary<'_>, rest: &'a [Stmt]) -> Result<Suffix<'a>, String> {
        let name = &b.name;
        let instead = |what: String| {
            format!(
                "after the statement that builds the bound, `{what}` instead of `follow::{name}(…)`"
            )
        };
        let failpoint = rest.first().filter(|s| is_failpoint(s));
        let k = usize::from(failpoint.is_some());
        let Some(stmt) = rest.get(k) else {
            return Err(instead("}".into()));
        };
        // The follower's call of the same name, awaited, as the whole
        // statement and the function's final expression.
        let call = match stmt {
            Stmt::Expr(Expr::Await(a), None) if a.attrs.is_empty() && k + 1 == rest.len() => {
                match &*a.base {
                    Expr::Call(c)
                        if c.attrs.is_empty()
                            && plain_path(&c.func)
                                .is_some_and(|p| p == ["follow", name.as_str()]) =>
                    {
                        Some(c)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(call) = call else {
            let head = first_token(stmt);
            if head != "follow" {
                return Err(instead(head));
            }
            return Err(format!(
                "`follow::{name}(…).await` is not `{}`'s final expression",
                self.region()
            ));
        };
        // The arguments: the bound, `&` the context, then each `&`? name
        // (`.` name)*.
        for (i, arg) in call.args.iter().enumerate() {
            let Some((text, names)) = simple_arg(arg) else {
                return Err(format!("the follower's call is given `{}…`", lead(arg)));
            };
            if let Some(d) = names.iter().find(|n| matches!(n.as_str(), "d" | "rd")) {
                return Err(format!("the prologue names `{d}` after the boundary"));
            }
            let want = match i {
                0 => Some(b.rec.clone()),
                1 => Some(format!("&{}", b.cx)),
                _ => None,
            };
            if want.is_some_and(|w| w != text) {
                return Err(format!(
                    "the follower's call is given `{text}` for the bound or its context"
                ));
            }
        }
        if call.args.len() < 2 {
            return Err("the follower's call is not given the bound and its context".into());
        }
        Ok(Suffix { failpoint, call })
    }

    /// An allowed macro's arguments, by its grammar, checked as code.
    fn macro_args(&mut self, name: &str, m: &Macro) {
        let parsed = match name {
            "matches" => m.parse_body_with(matches_args),
            "vec" => m.parse_body_with(vec_args),
            "json" => m.parse_body_with(json_args),
            _ => m
                .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
                .map(|p| p.into_iter().map(Arg::Expr).collect()),
        };
        match parsed {
            Ok(args) => {
                for a in &args {
                    match a {
                        Arg::Expr(e) => self.visit_expr(e),
                        Arg::Pat(p) => self.visit_pat(p),
                    }
                }
            }
            Err(e) => self.refuse(format!(
                "the arguments of `{name}!` do not parse as its grammar: {e}"
            )),
        }
    }

    /// An attribute's arguments, as nested attribute syntax.
    fn meta_args(&mut self, l: &MetaList) {
        match l.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) {
            Ok(metas) => {
                for m in &metas {
                    self.visit_meta(m);
                }
            }
            Err(e) => self.refuse(format!(
                "the attribute `{}` has arguments the audit cannot read: {e}",
                compact(&l.path)
            )),
        }
    }

    /// The closure given to `self.call`: its body is inside the call.
    fn call_closure(&mut self, c: &ExprClosure) {
        for p in &c.inputs {
            self.visit_pat(p);
        }
        self.in_call += 1;
        self.visit_return_type(&c.output);
        self.visit_expr(&c.body);
        self.in_call -= 1;
    }

    fn unsupported(&mut self, what: &str, t: &impl ToTokens) {
        self.refuse(format!(
            "{what} the audit does not support (`{}`)",
            first_token(t)
        ));
    }

    /// The rules on the whole file.
    fn finish(&mut self) {
        match self.kind {
            Kind::Follow => {
                for method in ["run", "send", "sleep"] {
                    if !self.rec_calls.contains(method) {
                        self.refuse(format!("the follower never calls `rec.{method}`"));
                    }
                }
            }
            Kind::Bound => {
                let items = BOUNDED
                    .iter()
                    .chain(BINDING_FNS)
                    .map(|f| Region::Fn((*f).into()));
                for item in items.chain([Region::Struct(BINDING_STRUCT.into())]) {
                    let n = self.defined.get(&item).copied().unwrap_or(0);
                    if n != 1 {
                        self.refuse(format!(
                            "`{item}` is defined {n} times in the bound, not once"
                        ));
                    }
                }
            }
            Kind::Prologue => {}
        }
    }
}

/// Visitor methods that refuse a node `syn` kept only as tokens
/// (`Verbatim`) and walk any other.
macro_rules! verbatim {
    ($($method:ident($node:ident, $what:literal)),* $(,)?) => {
        $(
            fn $method(&mut self, n: &'ast $node) {
                match n {
                    $node::Verbatim(t) => self.unsupported($what, t),
                    _ => visit::$method(self, n),
                }
            }
        )*
    };
}

impl<'ast> Visit<'ast> for Audit {
    fn visit_ident(&mut self, i: &'ast Ident) {
        self.name(i, Place::Plain);
    }

    /// A lifetime or a label is not a name.
    fn visit_lifetime(&mut self, _: &'ast Lifetime) {}

    fn visit_path(&mut self, p: &'ast Path) {
        self.path(p, Place::Plain, false);
    }

    /// Read just before the path it qualifies.
    fn visit_qself(&mut self, q: &'ast syn::QSelf) {
        visit::visit_qself(self, q);
        self.qualified = Some(q.position);
    }

    fn visit_item_use(&mut self, u: &'ast ItemUse) {
        for a in &u.attrs {
            self.visit_attribute(a);
        }
        self.visit_visibility(&u.vis);
        if u.leading_colon.is_some() {
            self.refuse("a path that starts with `::`");
        }
        let allowed = match self.kind {
            Kind::Prologue => return,
            Kind::Bound => BOUND_USES,
            Kind::Follow => FOLLOW_USES,
        };
        let mut paths = Vec::new();
        use_paths(&u.tree, "", &mut paths);
        for p in paths {
            if p.contains(" as ") {
                self.refuse(format!("`use {p}` renames an import"));
            } else if !allowed.contains(&p.as_str()) {
                self.refuse(format!("the import `{p}` is not on the allowlist"));
            }
        }
    }

    fn visit_macro(&mut self, m: &'ast Macro) {
        self.path(&m.path, Place::Plain, true);
        let name = m
            .path
            .segments
            .last()
            .map(|s| word(&s.ident))
            .unwrap_or_default();
        let json = self.kind == Kind::Prologue && name == "json";
        if !MACROS.contains(&name.as_str()) && !json {
            self.refuse(format!("the macro `{name}!` is not on the allowlist"));
            return;
        }
        self.macro_args(&name, m);
    }

    fn visit_meta_list(&mut self, l: &'ast MetaList) {
        self.visit_path(&l.path);
        self.meta_args(l);
    }

    fn visit_item_mod(&mut self, m: &'ast ItemMod) {
        for a in &m.attrs {
            self.visit_attribute(a);
        }
        self.visit_visibility(&m.vis);
        if m.unsafety.is_some() {
            self.refuse("`unsafe` is refused");
        }
        let known = self.kind == Kind::Prologue
            && matches!(word(&m.ident).as_str(), "audit" | "bound" | "follow");
        if !known {
            self.refuse("a module declaration is refused");
            self.name(&m.ident, Place::Plain);
        }
        if let Some((_, items)) = &m.content {
            for i in items {
                self.visit_item(i);
            }
        }
    }

    fn visit_item_fn(&mut self, f: &'ast ItemFn) {
        self.item_fn(&f.attrs, Some(&f.vis), &f.sig, Some(&f.block));
    }

    fn visit_impl_item_fn(&mut self, f: &'ast ImplItemFn) {
        self.item_fn(&f.attrs, Some(&f.vis), &f.sig, Some(&f.block));
    }

    fn visit_trait_item_fn(&mut self, f: &'ast TraitItemFn) {
        self.item_fn(&f.attrs, None, &f.sig, f.default.as_ref());
    }

    fn visit_signature(&mut self, s: &'ast Signature) {
        if s.unsafety.is_some() {
            self.refuse("`unsafe` is refused");
        }
        if let Some(abi) = &s.abi {
            self.visit_abi(abi);
        }
        // An `async` before `fn NAME` belongs to that function.
        if s.asyncness.is_some() {
            self.asyncness(false);
        }
        *self.defined.entry(Region::Fn(word(&s.ident))).or_default() += 1;
        self.name(&s.ident, Place::Defined);
        self.visit_generics(&s.generics);
        for i in &s.inputs {
            self.visit_fn_arg(i);
        }
        if let Some(v) = &s.variadic {
            self.visit_variadic(v);
        }
        self.visit_return_type(&s.output);
    }

    fn visit_item_struct(&mut self, s: &'ast ItemStruct) {
        for a in &s.attrs {
            self.visit_attribute(a);
        }
        self.visit_visibility(&s.vis);
        let item = Region::Struct(word(&s.ident));
        *self.defined.entry(item.clone()).or_default() += 1;
        self.region.push(item);
        self.name(&s.ident, Place::Plain);
        self.visit_generics(&s.generics);
        self.visit_fields(&s.fields);
        self.region.pop();
    }

    fn visit_abi(&mut self, _: &'ast Abi) {
        self.refuse("`extern` is refused");
    }

    fn visit_item_extern_crate(&mut self, i: &'ast syn::ItemExternCrate) {
        self.refuse("`extern` is refused");
        visit::visit_item_extern_crate(self, i);
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if i.unsafety.is_some() {
            self.refuse("`unsafe` is refused");
        }
        visit::visit_item_impl(self, i);
    }

    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        if i.unsafety.is_some() {
            self.refuse("`unsafe` is refused");
        }
        visit::visit_item_trait(self, i);
    }

    fn visit_type_bare_fn(&mut self, t: &'ast syn::TypeBareFn) {
        if t.unsafety.is_some() {
            self.refuse("`unsafe` is refused");
        }
        visit::visit_type_bare_fn(self, t);
    }

    fn visit_expr_unsafe(&mut self, e: &'ast syn::ExprUnsafe) {
        self.refuse("`unsafe` is refused");
        visit::visit_expr_unsafe(self, e);
    }

    fn visit_expr_async(&mut self, e: &'ast syn::ExprAsync) {
        self.asyncness(true);
        visit::visit_expr_async(self, e);
    }

    fn visit_expr_closure(&mut self, c: &'ast ExprClosure) {
        if c.asyncness.is_some() {
            self.asyncness(true);
        }
        visit::visit_expr_closure(self, c);
    }

    fn visit_expr_field(&mut self, f: &'ast ExprField) {
        for a in &f.attrs {
            self.visit_attribute(a);
        }
        self.receiver(&f.base);
        if let Member::Named(n) = &f.member {
            self.name(n, Place::Field);
        }
    }

    fn visit_expr_method_call(&mut self, m: &'ast ExprMethodCall) {
        for a in &m.attrs {
            self.visit_attribute(a);
        }
        self.receiver(&m.receiver);
        self.name(&m.method, Place::Field);
        if let Some(t) = &m.turbofish {
            self.visit_angle_bracketed_generic_arguments(t);
        }
        let on = plain_name(&m.receiver);
        let method = word(&m.method);
        if self.kind == Kind::Follow && on.as_deref() == Some("rec") && m.turbofish.is_none() {
            self.rec_calls.insert(method.clone());
        }
        let bounded_call = self.kind == Kind::Bound
            && on.as_deref() == Some("self")
            && method == "call"
            && m.turbofish.is_none();
        if bounded_call {
            match direct_closure(&m.args) {
                Ok(c) => {
                    self.call_closure(c);
                    return;
                }
                Err(why) => self.refuse(why),
            }
        }
        for a in &m.args {
            self.visit_expr(a);
        }
    }

    fn visit_expr_await(&mut self, e: &'ast ExprAwait) {
        for a in &e.attrs {
            self.visit_attribute(a);
        }
        self.receiver(&e.base);
        let target = awaited(&e.base);
        match self.kind {
            Kind::Follow => {
                let ok = match &target {
                    Some((Some(r), n)) if r == "rec" => {
                        matches!(n.as_str(), "run" | "send" | "sleep")
                    }
                    Some((Some(r), n)) if r == "self" || r == "root" => self.local.contains(n),
                    Some((None, n)) => self.local.contains(n),
                    _ => false,
                };
                if !ok {
                    let what = describe(target, &e.base);
                    self.refuse(format!(
                        "the follower awaits `{what}`, not the bound or its own async fn"
                    ));
                }
            }
            Kind::Bound => {
                let region = self.region();
                if !region.bounded() {
                    self.refuse(format!("`await` in the bound's `{region}`"));
                } else if region.is_call() {
                    if !matches!(&target, Some((None, n)) if n == "f") {
                        self.refuse("an `.await` in the bound's `fn call` on other than `f`");
                    }
                } else if !matches!(&target, Some((Some(r), n)) if r == "self" && n == "call")
                    && self.in_call == 0
                {
                    self.refuse(format!(
                        "an `.await` in the bound's `{region}` outside `self.call`'s closure"
                    ));
                }
            }
            // The suffix's own await is not read here.
            Kind::Prologue => {
                let what = describe(target, &e.base);
                self.refuse(format!("the prologue awaits `{what}`, not the follower"));
            }
        }
    }

    // What `syn` keeps only as tokens is not read: it fails.
    verbatim! {
        visit_item(Item, "an item"),
        visit_expr(Expr, "an expression"),
        visit_type(Type, "a type"),
        visit_pat(Pat, "a pattern"),
        visit_impl_item(ImplItem, "an impl item"),
        visit_trait_item(TraitItem, "a trait item"),
        visit_foreign_item(ForeignItem, "a foreign item"),
        visit_lit(Lit, "a literal"),
        visit_type_param_bound(TypeParamBound, "a bound"),
    }
}

#[test]
fn the_real_sources_pass_the_audit() {
    assert_eq!(audit(Kind::Follow, FOLLOW), Ok(()));
    assert_eq!(audit(Kind::Bound, BOUND), Ok(()));
    assert_eq!(audit(Kind::Prologue, PROLOGUE), Ok(()));
}

/// `src` with `add` put before the one occurrence of `anchor`.
fn with(src: &str, anchor: &str, add: &str) -> String {
    assert_eq!(src.matches(anchor).count(), 1, "anchor `{anchor}`");
    src.replacen(anchor, &format!("{add}{anchor}"), 1)
}

/// The audit refuses `src`, for a reason that names `why`.
fn refused(kind: Kind, src: &str, why: &str) {
    match audit(kind, src) {
        Ok(()) => panic!("{kind:?} passed, expected a refusal naming `{why}`"),
        Err(e) => assert!(e.contains(why), "{kind:?}: `{e}` does not name `{why}`"),
    }
}

const FOLLOW_ANCHOR: &str = "    // At most the command's limit is received (review P202-C7).\n";
const BOUND_ANCHOR: &str = "    /// Waits one poll interval";
const PROLOGUE_ANCHOR: &str = "    let launch = Some(command);\n";

#[test]
fn a_transport_alias_is_refused() {
    // Review P210-C1's example, in the prologue and in the follower.
    refused(
        Kind::Prologue,
        &with(
            PROLOGUE,
            PROLOGUE_ANCHOR,
            "    let wire = d.transport;\n    wire.run(&login, &[], d.env, 0, d.limit).await?;\n",
        ),
        "wire.run",
    );
    refused(
        Kind::Prologue,
        &with(
            PROLOGUE,
            PROLOGUE_ANCHOR,
            "    let wire = d;\n    wire.peek(&login).await?;\n",
        ),
        "wire.peek",
    );
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    let wire = cx.store;\n    wire.run(login, &[], 0).await?;\n",
        ),
        "wire.run",
    );
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    let wire = rec.wire();\n    let _ = wire.transport;\n",
        ),
        "transport",
    );
    // After the boundary the prologue no longer names its dependencies.
    refused(
        Kind::Prologue,
        &with_tail("    follow::host(rec, &cx, t.systemd, &login, id, d.deadline, launch).await\n"),
        "`d` after the boundary",
    );
}

/// The host entry point's tail, exactly.
const PROLOGUE_TAIL: &str =
    "    follow::host(rec, &cx, t.systemd, &login, id, deadline, launch).await\n";

/// The prologue with its host tail replaced by `tail`.
fn with_tail(tail: &str) -> String {
    assert_eq!(PROLOGUE.matches(PROLOGUE_TAIL).count(), 1);
    PROLOGUE.replacen(PROLOGUE_TAIL, tail, 1)
}

#[test]
fn only_the_follower_call_follows_the_boundary() {
    // Review P212-C1's example: an aliased blocking wait between the
    // boundary and the follower (the prologue's imports are free).
    let aliased = with(
        PROLOGUE,
        "use std::collections::BTreeMap;\n",
        "use std::thread::sleep as backoff;\n",
    );
    refused(
        Kind::Prologue,
        &with(
            &aliased,
            PROLOGUE_TAIL,
            "    backoff(Duration::from_secs(30));\n",
        ),
        "`backoff` instead of `follow::host(…)`",
    );
    // A statement after the follower's call.
    refused(
        Kind::Prologue,
        &with_tail(
            "    let a = follow::host(rec, &cx, t.systemd, &login, id, deadline, launch).await;\n    \
             a\n",
        ),
        "`let` instead of `follow::host(…)`",
    );
    refused(
        Kind::Prologue,
        &with_tail(
            "    follow::host(rec, &cx, t.systemd, &login, id, deadline, launch).await?;\n    \
             Ok(CommandAnswer::Invalid(String::new()))\n",
        ),
        "not `fn host_command`'s final expression",
    );
    // A dependency read after the await.
    refused(
        Kind::Prologue,
        &with_tail(
            "    follow::host(rec, &cx, t.systemd, &login, id, deadline, launch)\n        \
             .await\n        .map(|a| {\n            let _ = d.poll;\n            a\n        })\n",
        ),
        "not `fn host_command`'s final expression",
    );
    // An argument that is a call, evaluated after the boundary.
    refused(
        Kind::Prologue,
        &with_tail(
            "    follow::host(rec, &cx, t.systemd, &login, id, backoff(deadline), launch).await\n",
        ),
        "given `backoff(…`",
    );
    // The follower called anywhere else.
    refused(
        Kind::Prologue,
        &with(PROLOGUE, PROLOGUE_ANCHOR, "    let _ = follow::host;\n"),
        "other than as an entry point's tail",
    );
    // The one permitted failpoint may stand between the two.
    let failpoint = with(
        PROLOGUE,
        PROLOGUE_TAIL,
        "    ud_store::faults::failpoint(\"command.after_bound\");\n",
    );
    assert_eq!(audit(Kind::Prologue, &failpoint), Ok(()));
}

#[test]
fn work_given_to_call_runs_inside_its_closure() {
    // Review P212-C2's example: signing in an argument block runs before
    // `call` reads the bound.
    let eager = BOUND.replacen(
        ".call(|_| std::future::ready(signer.sign_run(msg, scope)))",
        ".call({\n                let signed = signer.sign_run(msg, scope);\n                \
         |_| std::future::ready(signed)\n            })",
        1,
    );
    assert_ne!(eager, BOUND);
    refused(Kind::Bound, &eager, "not a direct closure");
    // A timer awaited in an argument block, before the closure is made.
    let eager = BOUND
        .replacen(
            "self.call(|left| {",
            "self.call({\n            tokio::time::sleep(poll).await;\n            |left| {",
            1,
        )
        .replacen(
            "tokio::time::sleep(poll.min(left))\n        })",
            "tokio::time::sleep(poll.min(left))\n        }})",
            1,
        );
    assert_eq!(eager.matches("}})").count(), 1);
    refused(Kind::Bound, &eager, "not a direct closure");
    // A closure's parameters are plain names.
    let typed = BOUND.replacen("self.call(|left| {", "self.call(|left: Duration| {", 1);
    assert_ne!(typed, BOUND);
    refused(Kind::Bound, &typed, "not plain names");
}

#[test]
fn a_call_given_a_block_is_refused_for_its_shape_alone() {
    // Review P292-C2: a block that does no work of its own, so only the
    // closure-shape rule can refuse it, and nothing else is refused.
    let shaped = with(
        BOUND,
        "        let (transport, env, timeout) =",
        "        let _ = self.call({ |_| std::future::ready(()) }).await;\n",
    );
    assert_eq!(
        audit(Kind::Bound, &shaped),
        Err("`self.call` given `{…`, not a direct closure".into())
    );
}

#[test]
fn the_power_names_stand_only_where_they_are_bound() {
    // Outside `struct Recovery`, `start` and `root` (and the four bounded
    // functions), the transport's, the signer's and the poll interval's
    // names are refused: a binding, and a struct's field.
    refused(
        Kind::Bound,
        &with(
            BOUND,
            BOUND_ANCHOR,
            "    fn peek(&self) {\n        let transport = 1;\n    }\n\n",
        ),
        "`transport` named in the bound's `fn peek`",
    );
    refused(
        Kind::Bound,
        &format!("{BOUND}\nstruct Other {{\n    signer: u8,\n}}\n"),
        "`signer` named in the bound's `struct Other`",
    );
}

#[test]
fn a_re_export_or_macro_route_is_refused() {
    refused(
        Kind::Follow,
        &with(FOLLOW, "use super::bound::{", "use super::helper::nap;\n"),
        "super::helper::nap",
    );
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    super::bound::nap(&mut rec).await;\n",
        ),
        "super::bound::nap",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    crate::nap();\n"),
        "crate::nap",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    ::tokio::task::yield_now();\n"),
        "starts with `::`",
    );
    refused(
        Kind::Follow,
        &format!("{FOLLOW}\nmacro_rules! nap {{ () => {{}}; }}\n"),
        "macro_rules!",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    nap!(rec);\n"),
        "nap!",
    );
    refused(
        Kind::Follow,
        &format!("{FOLLOW}\nmod nap;\n"),
        "module declaration",
    );
    refused(
        Kind::Bound,
        &with(
            BOUND,
            "use super::{CommandDeps, Held, RootDeps, held_refusal};",
            "pub(super) use ud_adapters::transport::Transport as Wire;\n",
        ),
        "renames an import",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    let nap = async { 1 };\n"),
        "`async` block",
    );
}

#[test]
fn an_unchecked_await_inside_the_bound_is_refused() {
    // A new method that awaits the transport outside the four.
    refused(
        Kind::Bound,
        &with(
            BOUND,
            BOUND_ANCHOR,
            "    pub(super) async fn peek(&mut self, host: &HostSpec) -> bool {\n        \
             self.transport.run(host, &[], self.env, 0, self.call_timeout).await.is_ok()\n    \
             }\n\n",
        ),
        "fn peek",
    );
    // A synchronous signature outside them.
    refused(
        Kind::Bound,
        &with(
            BOUND,
            BOUND_ANCHOR,
            "    pub(super) fn sign(&self, msg: RunMessage<'_>, scope: &Scope<'_>) -> bool {\n        \
             self.signer.sign_run(msg, scope).is_ok()\n    }\n\n",
        ),
        "fn sign",
    );
    // Inside `run`, but not through `self.call`.
    refused(
        Kind::Bound,
        &with(
            BOUND,
            "        let (transport, env, timeout) =",
            "        let _ = self.transport.run(host, argv, self.env, limit, self.call_timeout).await;\n",
        ),
        "outside `self.call`",
    );
    // A wait added to the primitive itself, between its two checks.
    refused(
        Kind::Bound,
        &with(
            BOUND,
            "        // Read again before the answer is used",
            "        tokio::time::sleep(left).await;\n",
        ),
        "fn call",
    );
    // A second `fn run`, in another impl, does not inherit the first's leave.
    refused(
        Kind::Bound,
        &format!(
            "{BOUND}\nimpl NoSigner {{\n    async fn run(t: &dyn Transport) {{\n        \
             let _ = t;\n    }}\n}}\n"
        ),
        "defined 2 times",
    );
}

#[test]
fn a_new_import_is_refused() {
    for import in [
        "use tokio::time::sleep;\n",
        "use ud_adapters::transport::Transport;\n",
        "use super::CommandDeps;\n",
        "use super::bound::*;\n",
        "use std::thread;\n",
    ] {
        let path = import.trim_start_matches("use ").trim_end_matches(";\n");
        refused(
            Kind::Follow,
            &with(FOLLOW, "use super::bound::{", import),
            path,
        );
    }
    // An import inside a function is read too.
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    use tokio::time::sleep;\n"),
        "tokio::time::sleep",
    );
    refused(
        Kind::Bound,
        &with(
            BOUND,
            "use super::{CommandDeps, Held, RootDeps, held_refusal};",
            "use std::thread::sleep;\n",
        ),
        "std::thread::sleep",
    );
}

#[test]
fn comments_and_strings_are_not_code() {
    // What a comment or a string names is not a use of it.
    let src = with(
        FOLLOW,
        FOLLOW_ANCHOR,
        "    // tokio::time::sleep(d.transport).await\n    /* use crate::x; */\n    \
         let _ = (\"tokio::time::sleep\", r#\"x.await\"#, b'\\'', '\"');\n",
    );
    assert_eq!(audit(Kind::Follow, &src), Ok(()));
}

#[test]
fn macro_and_attribute_arguments_are_read() {
    // A refused name, path, await or macro inside an allowed macro's
    // arguments: each is read by that macro's grammar (decision 71).
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    let _ = format!(\"{}\", tokio::time::sleep(d));\n",
        ),
        "the follower names `tokio`",
    );
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    let _ = matches!(id, x if x.is_empty() && rec.peek().await);\n",
        ),
        "the follower awaits `rec.peek(…)`",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    let _ = vec![nap!(); 2];\n"),
        "the macro `nap!`",
    );
    refused(
        Kind::Follow,
        &with(
            FOLLOW,
            FOLLOW_ANCHOR,
            "    debug_assert!(crate::nap(), \"{}\", 1);\n",
        ),
        "the path `crate::nap`",
    );
    refused(
        Kind::Bound,
        &with(
            BOUND,
            BOUND_ANCHOR,
            "    fn peek(&self) -> Vec<bool> {\n        vec![self.signer.is_some()]\n    }\n\n",
        ),
        "a read of `.signer` in the bound's `fn peek`",
    );
    refused(
        Kind::Prologue,
        &with(
            PROLOGUE,
            PROLOGUE_ANCHOR,
            "    let _ = serde_json::json!({ \"a\": [d.transport.peek().await] });\n",
        ),
        "the prologue awaits `d.transport.peek()`",
    );
    // Arguments a macro's grammar does not read fail.
    refused(
        Kind::Follow,
        &with(FOLLOW, FOLLOW_ANCHOR, "    let _ = format!(=);\n"),
        "the arguments of `format!` do not parse",
    );
    refused(
        Kind::Prologue,
        &with(
            PROLOGUE,
            PROLOGUE_ANCHOR,
            "    let _ = serde_json::json!({ key: 1 });\n",
        ),
        "the arguments of `json!` do not parse",
    );
    // An attribute's arguments are read too.
    let host = "pub(super) async fn host(";
    refused(
        Kind::Follow,
        &with(FOLLOW, host, "#[allow(clippy::too_many_arguments)]\n"),
        "the path `clippy::too_many_arguments`",
    );
    refused(
        Kind::Follow,
        &with(FOLLOW, host, "#[cfg(transport)]\n"),
        "the follower names `transport`",
    );
    // The statement that builds the bound has no attribute in it.
    let suffix = format!(
        "    let (rec, cx) = Recovery::host(d, t.run_id, id, deadline, t.held)?;\n{PROLOGUE_TAIL}"
    );
    assert_eq!(PROLOGUE.matches(&suffix).count(), 1);
    let tagged = suffix.replacen("= Recovery", "= #[cfg(all())] Recovery", 1);
    refused(
        Kind::Prologue,
        &PROLOGUE.replacen(&suffix, &tagged, 1),
        "`Recovery` other than in",
    );
}

#[test]
fn every_syntax_form_is_read_or_fails() {
    refused(
        Kind::Follow,
        &format!("{FOLLOW}\nfn broken( {{\n"),
        "the source does not parse",
    );
    // `unsafe` and `extern` wherever the syntax tree keeps them.
    for add in [
        "unsafe impl Send for NoSigner {}",
        "#[unsafe(no_mangle)]\nfn x() {}",
        "fn x(_: Option<unsafe fn()>) {}",
    ] {
        refused(
            Kind::Bound,
            &format!("{BOUND}\n{add}\n"),
            "`unsafe` is refused",
        );
    }
    for add in ["extern crate tokio;", "extern \"C\" fn x() {}"] {
        refused(
            Kind::Bound,
            &format!("{BOUND}\n{add}\n"),
            "`extern` is refused",
        );
    }
    // A path behind `<T>::` is read like any other: here, a receiver;
    // its `::` after the `>` is not a leading one.
    let qualified = with(
        FOLLOW,
        FOLLOW_ANCHOR,
        "    let _ = (<u8 as Default>::default(), <Vec<u8>>::new());\n",
    );
    assert_eq!(audit(Kind::Follow, &qualified), Ok(()));
    refused(
        Kind::Bound,
        &with(
            BOUND,
            "        let (transport, env, timeout) =",
            "        let _ = <Self>::transport.clone();\n",
        ),
        "`transport` used in the bound's `fn run` outside `self.call`'s closure",
    );
    // Forms `syn` keeps only as tokens.
    for (add, what) in [
        ("static A: u8;", "an item"),
        ("fn v() { let box x = y; }", "a pattern"),
        ("impl NoSigner { fn x(); }", "an impl item"),
    ] {
        refused(
            Kind::Bound,
            &format!("{BOUND}\n{add}\n"),
            &format!("{what} the audit does not support"),
        );
    }
}
