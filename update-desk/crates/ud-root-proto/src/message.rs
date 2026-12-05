//! Signed messages (DESIGN 14.4 §2) and their framing.
//!
//! On standard input the wrapper reads exactly one frame:
//!
//! ```text
//! ud-root/1 <64 lower-case hex digits: the HMAC>\n<body>
//! ```
//!
//! The body is the message's canonical JSON ([`crate::canonical`]), with
//! nothing after it. The HMAC-SHA256 is under the host's request key, over
//! `ud-root/1`, a newline and the body's **raw bytes**, so a body is
//! authenticated before it is parsed, and the protocol name binds it to
//! this protocol.

use serde::{Deserialize, Serialize};

use crate::grammar::{
    deb_arch_ok, deb_package_ok, deb_version_ok, host_id_ok, nonce_ok, record_id_ok, request_id_ok,
    verb_name_ok,
};
use crate::reply::Refusal;
use crate::{LIFETIME_SECS, MAX_MESSAGE_BYTES, PROTOCOL};

/// A message kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Act,
    Status,
    Cancel,
    /// The second invocation of a root action (PLAN Task 28 review P229):
    /// an `act` only claims its id and answers *claimed* with a fresh
    /// claim nonce; only a `go` naming that nonce starts the unit.
    Go,
}

/// One package of an expected effect set: `installed` is `None` for a
/// package newly installed, `candidate` is `None` for one removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
}

/// The largest output offset a message may name (1 TiB).
pub const MAX_OUTPUT_FROM: u64 = 1 << 40;

/// At most this many effect entries and arguments.
pub const MAX_EFFECTS: usize = 1024;
pub const MAX_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 256;

/// What an `act` asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Act {
    pub verb: String,
    pub args: Vec<String>,
    /// Sorted by package, each package once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_set: Option<Vec<Effect>>,
    /// An owner approval (DESIGN 14.6), for the approved verbs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// `apt-upgrade` only (DESIGN 15.2.2; PLAN Task 33 Batch 1): the
    /// candidates' origins the click froze. The wrapper resolves them again
    /// inside the same call and refuses any that is not equivalent
    /// ([`crate::origin::compare`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origins: Option<Vec<crate::origin::AptOrigin>>,
    /// Review P328 (DESIGN 15.2.8 *The comparison vector*): the state the
    /// host must be in before this mutation, compared under dpkg's frontend
    /// lock and held through it. Separate from the effect set and the
    /// backup's coverage; only on the apt workflows' mutating verbs
    /// ([`vector_verb`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vector: Option<Vector>,
}

/// Review P328 (DESIGN 15.2.8 *The comparison vector*): every package the
/// run's backup covers, unchanged and absent ones included; the system
/// selection's frozen excluded packages; and the tracked packages whose
/// units the desk operates (both Batch 4's, empty until then). Being in it
/// authorizes no change to a package and extends no restore coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vector {
    pub covered: Vec<Expected>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<Expected>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked: Vec<Expected>,
}

impl Vector {
    /// The vector of `covered` alone (a tracked row's run).
    pub fn covered(covered: Vec<Expected>) -> Vector {
        Vector {
            covered,
            excluded: Vec::new(),
            tracked: Vec::new(),
        }
    }

    /// Each package once, sorted: a package in two parts must expect the
    /// same state in both, or [`Vector::ok`] refuses it.
    pub fn all(&self) -> Vec<Expected> {
        let mut v: Vec<Expected> = self
            .covered
            .iter()
            .chain(&self.excluded)
            .chain(&self.tracked)
            .cloned()
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Canonical: each part as [`baseline_ok`] has it, `covered` not empty,
    /// at most [`MAX_EFFECTS`] packages in all, and no package expected in
    /// two states.
    pub fn ok(&self) -> bool {
        let all = self.all();
        !self.covered.is_empty()
            && baseline_ok(&self.covered)
            && baseline_ok(&self.excluded)
            && baseline_ok(&self.tracked)
            && all.len() <= MAX_EFFECTS
            && all.windows(2).all(|w| w[0].package != w[1].package)
    }
}

/// Review P328: the verbs that may carry a comparison vector, the apt
/// workflows' mutations: the package steps (`apt-upgrade`, `apt-install`,
/// `apt-upgrade-system`, `restore apt`), a path restore, and a unit's
/// start, stop or restart.
pub fn vector_verb(verb: &str, args: &[String]) -> bool {
    let first = args.first().map(String::as_str);
    match verb {
        "apt-upgrade" | "apt-install" | "apt-upgrade-system" => true,
        "restore" => matches!(first, Some("apt" | "path")),
        // Review P329 (the sweep): what a path restore set aside, removed.
        "discard-replaced" => true,
        "service" => matches!(first, Some("start" | "stop" | "restart")),
        _ => false,
    }
}

/// Review P328 (DESIGN 15.2.8 *Phase-specific state predicates*): dpkg's
/// `db:Status-Abbrev` as a settled state, one definition for the wrapper
/// and the desk. `Some(true)`: installed, no pending triggers, no error
/// flag (`?i `, whatever the desired state); `Some(false)`: not on disk
/// (`?n ` or configuration files only, `?c `); `None`: anything else
/// (unpacked, half-installed, half-configured, triggers pending or
/// awaited, an error flag), which no settled comparison accepts.
pub fn settled_status(abbrev: &[u8]) -> Option<bool> {
    settled_with(abbrev, &[], &[])
}

/// Review P329-9: dpkg's status and its trigger lists agree: an installed
/// package (`i`) has neither pending nor awaited triggers,
/// triggers-pending (`t`) only pending ones, triggers-awaited (`W`) awaited
/// ones. Review P330-7: an absent one (not installed, `n`, or config files
/// only, `c`) has neither: lists that say otherwise contradict its absence.
/// Other states carry no trigger lists to check.
pub fn triggers_consistent(abbrev: &[u8], pending: &[String], awaited: &[String]) -> bool {
    match abbrev.get(1) {
        Some(b'i' | b'n' | b'c') => pending.is_empty() && awaited.is_empty(),
        Some(b't') => !pending.is_empty() && awaited.is_empty(),
        Some(b'W') => !awaited.is_empty(),
        _ => true,
    }
}

/// [`settled_status`] with the trigger lists where they are known
/// (review P329-9): a settled installed package has no pending or awaited
/// triggers.
pub fn settled_with(abbrev: &[u8], pending: &[String], awaited: &[String]) -> Option<bool> {
    if !triggers_consistent(abbrev, pending, awaited) {
        return None;
    }
    match abbrev {
        [_, b'i', b' '] => Some(true),
        [_, b'n' | b'c', b' '] => Some(false),
        _ => None,
    }
}

/// One package at the state a step expects: installed at `version`, or
/// (none) not installed; and of `architecture`, where the expected state is
/// the one the run's backup recorded.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
}

/// A list of expected states in its canonical shape: at most [`MAX_EFFECTS`] entries,
/// sorted by package, each once, within the grammars.
pub fn baseline_ok(b: &[Expected]) -> bool {
    b.len() <= MAX_EFFECTS
        && b.windows(2).all(|w| w[0].package < w[1].package)
        && b.iter().all(|e| {
            deb_package_ok(&e.package)
                && e.version.as_deref().is_none_or(deb_version_ok)
                && e.architecture
                    .as_deref()
                    .is_none_or(|a| e.version.is_some() && deb_arch_ok(a))
        })
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub kind: Kind,
    pub request_id: String,
    pub host_id: String,
    pub run_id: String,
    pub item_id: String,
    /// Present exactly for `act`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<Act>,
    /// For `status` and `cancel`: the offset of the output to answer
    /// from, chosen by the desk ([`crate::reply::Output`]); none, no
    /// output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_from: Option<u64>,
    /// Present exactly for `go`: the claim nonce of the request's
    /// *claimed* answer ([`crate::reply::Reply::nonce`]), 32 lower-case
    /// hex digits (review P229).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// Unix seconds, on the desk's clock.
    pub signed_at: i64,
    /// `signed_at` + [`LIFETIME_SECS`]; for a `go`, at most that and
    /// later than `signed_at` (review P230-C1: the desk caps a `go`'s life
    /// at its command's deadline, so the host refuses a late one).
    pub expires_at: i64,
}

impl Message {
    /// Every grammar and the fixed lifetime; not the clock or the host.
    pub fn check(&self) -> Result<(), Refusal> {
        if !request_id_ok(&self.request_id) {
            return Err(Refusal::BadRequestId);
        }
        if !host_id_ok(&self.host_id) || !record_id_ok(&self.run_id) || !record_id_ok(&self.item_id)
        {
            return Err(Refusal::BadMessage);
        }
        let full = self.signed_at.checked_add(LIFETIME_SECS);
        let lifetime_ok = match self.kind {
            // Review P230-C1: a `go` may expire sooner, never later.
            Kind::Go => {
                full.is_some_and(|f| self.expires_at > self.signed_at && self.expires_at <= f)
            }
            _ => full == Some(self.expires_at),
        };
        if self.signed_at <= 0 || !lifetime_ok {
            return Err(Refusal::BadLifetime);
        }
        if self.output_from.is_some_and(|f| f > MAX_OUTPUT_FROM)
            || (matches!(self.kind, Kind::Act | Kind::Go) && self.output_from.is_some())
        {
            return Err(Refusal::BadMessage);
        }
        // A nonce exactly for `go`, within its grammar (review P229).
        match (&self.kind, self.nonce.as_deref()) {
            (Kind::Go, Some(n)) if nonce_ok(n) => {}
            (Kind::Act | Kind::Status | Kind::Cancel, None) => {}
            _ => return Err(Refusal::BadMessage),
        }
        match (&self.kind, &self.act) {
            (Kind::Act, Some(a)) => a.check(),
            (Kind::Status | Kind::Cancel | Kind::Go, None) => Ok(()),
            _ => Err(Refusal::BadMessage),
        }
    }

    /// Against the host's clock (Unix seconds): not expired, and not
    /// signed more than [`crate::FUTURE_SKEW_SECS`] ahead of it.
    pub fn check_time(&self, now: i64) -> Result<(), Refusal> {
        if now >= self.expires_at {
            return Err(Refusal::Expired);
        }
        if self.signed_at > now.saturating_add(crate::FUTURE_SKEW_SECS) {
            return Err(Refusal::FromFuture);
        }
        Ok(())
    }
}

impl Act {
    fn check(&self) -> Result<(), Refusal> {
        if !verb_name_ok(&self.verb) {
            return Err(Refusal::UnknownVerb);
        }
        let arg_ok = |a: &String| {
            !a.is_empty() && a.len() <= MAX_ARG_BYTES && !a.chars().any(char::is_control)
        };
        if self.args.len() > MAX_ARGS || !self.args.iter().all(arg_ok) {
            return Err(Refusal::BadArgument);
        }
        if self
            .effect_set
            .as_deref()
            .is_some_and(|e| !effect_set_ok(e))
        {
            return Err(Refusal::BadArgument);
        }
        if self
            .approval_id
            .as_deref()
            .is_some_and(|a| !record_id_ok(a))
        {
            return Err(Refusal::BadMessage);
        }
        if self.origins.as_deref().is_some_and(|o| {
            o.is_empty() || !crate::origin::origins_ok(o) || o.iter().any(|x| !x.established())
        }) {
            return Err(Refusal::BadArgument);
        }
        if self
            .vector
            .as_ref()
            .is_some_and(|v| !v.ok() || !vector_verb(&self.verb, &self.args))
        {
            return Err(Refusal::BadArgument);
        }
        Ok(())
    }
}

/// An effect set in its canonical shape: at most [`MAX_EFFECTS`] entries,
/// sorted by package with each package once, every name and version within
/// its grammar, and each entry installed, a candidate, or both. The
/// wrapper's apt verbs, the unit check and the desk read an effect set only
/// in this shape (PLAN Task 27 Part C2a).
pub fn effect_set_ok(effects: &[Effect]) -> bool {
    let entry_ok = |e: &Effect| {
        deb_package_ok(&e.package)
            && (e.installed.is_some() || e.candidate.is_some())
            && e.installed.as_deref().is_none_or(deb_version_ok)
            && e.candidate.as_deref().is_none_or(deb_version_ok)
    };
    effects.len() <= MAX_EFFECTS
        && effects.windows(2).all(|w| w[0].package < w[1].package)
        && effects.iter().all(entry_ok)
}

/// Whether two effect sets are the same, field by field: their canonical
/// JSON encodings are byte-equal (`apt-upgrade`'s comparison of the signed
/// set with the one it simulates).
pub fn same_effect_set(a: &[Effect], b: &[Effect]) -> bool {
    match (crate::canonical::to_vec(&a), crate::canonical::to_vec(&b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Something that can compute the request HMAC: the desk's stored key, or
/// the key bytes the wrapper read.
pub trait RequestMac {
    /// The HMAC of the concatenation of `parts`, or `None` if this is not
    /// a usable request key.
    fn request_mac(&self, parts: &[&[u8]]) -> Option<[u8; 32]>;
}

/// Raw request key bytes.
pub struct KeyBytes(pub [u8; 32]);

impl RequestMac for KeyBytes {
    fn request_mac(&self, parts: &[&[u8]]) -> Option<[u8; 32]> {
        Some(crate::hmac::hmac_sha256(&self.0, parts))
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Exactly 32 bytes as 64 lower-case hex digits.
pub fn parse_hex32(s: &[u8]) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.chunks(2).enumerate() {
        out[i] = hex_val(pair[0])? << 4 | hex_val(pair[1])?;
    }
    Some(out)
}

/// The key file's content: 64 lower-case hex digits and at most one
/// newline.
pub fn parse_key_file(content: &[u8]) -> Option<[u8; 32]> {
    parse_hex32(content.strip_suffix(b"\n").unwrap_or(content))
}

fn hex(b: &[u8]) -> String {
    hex_encode(b)
}

/// Lower-case hex.
pub fn hex_encode(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(b.len() * 2);
    for x in b {
        out.push(char::from(D[usize::from(x >> 4)]));
        out.push(char::from(D[usize::from(x & 0x0f)]));
    }
    out
}

/// The bytes of lower-case hex `s`; `None` for anything else.
pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    b.chunks(2)
        .map(|p| Some(hex_val(p[0])? << 4 | hex_val(p[1])?))
        .collect()
}

fn mac_parts(body: &[u8]) -> [&[u8]; 3] {
    [PROTOCOL.as_bytes(), b"\n", body]
}

/// The frame for `msg`, checked first, under `key`.
pub fn encode(msg: &Message, key: &dyn RequestMac) -> Result<Vec<u8>, Refusal> {
    encode_with_mac(msg, key).map(|(frame, _)| frame)
}

/// As [`encode`], with the frame's HMAC, which binds the wrapper's reply
/// to this message ([`crate::seal::ReplyKey::derive`], review P226-C1).
pub fn encode_with_mac(
    msg: &Message,
    key: &dyn RequestMac,
) -> Result<(Vec<u8>, [u8; 32]), Refusal> {
    msg.check()?;
    let body = crate::canonical::to_vec(msg).map_err(|_| Refusal::BadMessage)?;
    let mac = key
        .request_mac(&mac_parts(&body))
        .ok_or(Refusal::KeyUnusable)?;
    let mut out = format!("{PROTOCOL} {}\n", hex(&mac)).into_bytes();
    out.extend_from_slice(&body);
    if out.len() > MAX_MESSAGE_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok((out, mac))
}

/// The message in `input`, in this order: the size cap, the frame, the
/// HMAC over the raw body (constant time), parsing with unknown fields
/// refused, the canonical form, then every grammar ([`Message::check`]).
/// The clock and the host id are the caller's to check.
pub fn decode(input: &[u8], key: &[u8; 32]) -> Result<Message, Refusal> {
    decode_with_mac(input, key).map(|(msg, _)| msg)
}

/// As [`decode`], with the frame's HMAC once it is verified: what the
/// wrapper's reply is bound to ([`crate::seal`], review P226-C1).
pub fn decode_with_mac(input: &[u8], key: &[u8; 32]) -> Result<(Message, [u8; 32]), Refusal> {
    if input.len() > MAX_MESSAGE_BYTES {
        return Err(Refusal::TooLarge);
    }
    let prefix = format!("{PROTOCOL} ");
    let rest = input
        .strip_prefix(prefix.as_bytes())
        .ok_or(Refusal::BadFrame)?;
    if rest.len() < 65 || rest[64] != b'\n' {
        return Err(Refusal::BadFrame);
    }
    let given = parse_hex32(&rest[..64]).ok_or(Refusal::BadFrame)?;
    let body = &rest[65..];
    let want = crate::hmac::hmac_sha256(key, &mac_parts(body));
    if !crate::hmac::equal(&given, &want) {
        return Err(Refusal::BadMac);
    }
    let msg: Message = serde_json::from_slice(body).map_err(|_| Refusal::BadJson)?;
    let canonical = crate::canonical::to_vec(&msg).map_err(|_| Refusal::NotCanonical)?;
    if canonical != body {
        return Err(Refusal::NotCanonical);
    }
    msg.check()?;
    Ok((msg, given))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    fn status(id: &str) -> Message {
        Message {
            kind: Kind::Status,
            request_id: id.into(),
            host_id: "demo-web".into(),
            run_id: "run-1".into(),
            item_id: "item-1".into(),
            act: None,
            output_from: None,
            nonce: None,
            signed_at: 1_800_000_000,
            expires_at: 1_800_000_000 + LIFETIME_SECS,
        }
    }

    const ID: &str = "0123456789abcdef0123456789abcdef";

    /// Signs `body` as it is, canonical or not.
    fn frame(body: &[u8]) -> Vec<u8> {
        let mac = crate::hmac::hmac_sha256(&KEY, &mac_parts(body));
        let mut out = format!("{PROTOCOL} {}\n", hex(&mac)).into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn an_expected_architecture_is_of_an_expected_version() {
        for (version, architecture, ok) in [
            (Some("1.0"), None, true),
            (Some("1.0"), Some("amd64"), true),
            (Some("1.0"), Some("all"), true),
            (Some("1.0"), Some(""), false),
            (Some("1.0"), Some("AMD64"), false),
            (None, Some("amd64"), false),
            (None, None, true),
        ] {
            let e = |architecture: Option<&str>| Expected {
                package: "demo-tool".into(),
                version: version.map(Into::into),
                architecture: architecture.map(Into::into),
            };
            assert_eq!(
                baseline_ok(&[e(architecture)]),
                ok,
                "{version:?} {architecture:?}"
            );
            let two = Vector {
                tracked: vec![e(None)],
                ..Vector::covered(vec![e(architecture)])
            };
            assert_eq!(two.ok(), ok && architecture.is_none(), "one state only");
        }
    }

    #[test]
    fn round_trip_and_canonical_body() {
        let m = status(ID);
        let f = encode(&m, &KeyBytes(KEY)).unwrap();
        assert_eq!(decode(&f, &KEY), Ok(m));
        let body = &f[75..];
        assert_eq!(
            std::str::from_utf8(body).unwrap(),
            r#"{"expires_at":1800000900,"host_id":"demo-web","item_id":"item-1","kind":"status","request_id":"0123456789abcdef0123456789abcdef","run_id":"run-1","signed_at":1800000000}"#
        );
    }

    #[test]
    fn mac_checked_before_parsing() {
        let mut f = encode(&status(ID), &KeyBytes(KEY)).unwrap();
        assert_eq!(decode(&f, &[8; 32]), Err(Refusal::BadMac));
        // Garbage under a wrong MAC is a MAC failure, not a parse failure.
        let mut g = f[..75].to_vec();
        g.extend_from_slice(b"not json");
        assert_eq!(decode(&g, &KEY), Err(Refusal::BadMac));
        let last = f.len() - 2;
        f[last] ^= 1;
        assert_eq!(decode(&f, &KEY), Err(Refusal::BadMac));
    }

    #[test]
    fn non_canonical_bodies_refused_even_when_signed() {
        let canonical = crate::canonical::to_vec(&status(ID)).unwrap();
        let text = String::from_utf8(canonical.clone()).unwrap();
        for body in [
            format!("{text}\n"),
            format!(" {text}"),
            text.replace(":", ": "),
            text.replace("\"kind\"", "\"\\u006bind\""),
            // Keys out of order.
            text.replacen(r#""expires_at":1800000900,"#, "", 1)
                .replacen('}', r#","expires_at":1800000900}"#, 1),
        ] {
            assert_eq!(
                decode(&frame(body.as_bytes()), &KEY),
                Err(Refusal::NotCanonical),
                "{body}"
            );
        }
        // Unknown, duplicate and null fields.
        for body in [
            text.replacen('{', r#"{"extra":1,"#, 1),
            text.replacen('{', r#"{"kind":"act","#, 1),
        ] {
            assert_eq!(
                decode(&frame(body.as_bytes()), &KEY),
                Err(Refusal::BadJson),
                "{body}"
            );
        }
        let with_null = text.replacen(r#""item_id""#, r#""act":null,"item_id""#, 1);
        assert_eq!(
            decode(&frame(with_null.as_bytes()), &KEY),
            Err(Refusal::NotCanonical)
        );
        assert_eq!(decode(&frame(&canonical), &KEY), Ok(status(ID)));
    }

    #[test]
    fn frames_and_sizes() {
        let f = encode(&status(ID), &KeyBytes(KEY)).unwrap();
        assert_eq!(decode(&f[10..], &KEY), Err(Refusal::BadFrame));
        let upper = String::from_utf8(f.clone())
            .unwrap()
            .replacen("ud-root/1 ", "ud-root/2 ", 1);
        assert_eq!(decode(upper.as_bytes(), &KEY), Err(Refusal::BadFrame));
        let big = vec![b'x'; MAX_MESSAGE_BYTES + 1];
        assert_eq!(decode(&big, &KEY), Err(Refusal::TooLarge));
    }

    #[test]
    fn grammars_and_lifetime() {
        for id in [
            "0123456789ABCDEF0123456789abcdef",
            "0123",
            "../../etc/passwd",
        ] {
            assert_eq!(
                encode(&status(id), &KeyBytes(KEY)),
                Err(Refusal::BadRequestId)
            );
            let body = crate::canonical::to_vec(&status(id)).unwrap();
            assert_eq!(decode(&frame(&body), &KEY), Err(Refusal::BadRequestId));
        }
        let mut m = status(ID);
        m.expires_at += 1;
        assert_eq!(m.check(), Err(Refusal::BadLifetime));
        let mut m = status(ID);
        m.act = Some(Act {
            verb: "apt-refresh".into(),
            args: vec![],
            effect_set: None,
            approval_id: None,
            origins: None,
            vector: None,
        });
        assert_eq!(m.check(), Err(Refusal::BadMessage));
        m.kind = Kind::Act;
        assert_eq!(m.check(), Ok(()));
        let mut m = status(ID);
        m.kind = Kind::Act;
        assert_eq!(m.check(), Err(Refusal::BadMessage));
    }

    /// Review P230-C1: only a `go` may be signed for a shorter life, and
    /// never a longer one, nor none.
    #[test]
    fn only_a_go_may_expire_early() {
        let mut go = status(ID);
        go.kind = Kind::Go;
        go.nonce = Some(ID.into());
        assert_eq!(go.check(), Ok(()));
        for (expires, ok) in [
            (go.signed_at + 1, true),
            (go.signed_at + 60, true),
            (go.signed_at, false),
            (go.signed_at + LIFETIME_SECS + 1, false),
        ] {
            let m = Message {
                expires_at: expires,
                ..go.clone()
            };
            assert_eq!(m.check().is_ok(), ok, "{expires}");
            assert_eq!(
                Message {
                    kind: Kind::Status,
                    nonce: None,
                    ..m
                }
                .check(),
                Err(Refusal::BadLifetime)
            );
        }
        let early = Message {
            expires_at: go.signed_at + 60,
            ..go
        };
        assert_eq!(early.check_time(early.signed_at + 59), Ok(()));
        assert_eq!(
            early.check_time(early.signed_at + 60),
            Err(Refusal::Expired)
        );
    }

    #[test]
    fn clock() {
        let m = status(ID);
        assert_eq!(m.check_time(m.signed_at), Ok(()));
        assert_eq!(m.check_time(m.expires_at - 1), Ok(()));
        assert_eq!(m.check_time(m.expires_at), Err(Refusal::Expired));
        assert_eq!(m.check_time(m.signed_at - crate::FUTURE_SKEW_SECS), Ok(()));
        assert_eq!(
            m.check_time(m.signed_at - crate::FUTURE_SKEW_SECS - 1),
            Err(Refusal::FromFuture)
        );
    }

    #[test]
    fn output_offsets_only_for_status_and_cancel() {
        let mut m = status(ID);
        m.output_from = Some(4096);
        assert_eq!(m.check(), Ok(()));
        let f = encode(&m, &KeyBytes(KEY)).unwrap();
        assert_eq!(decode(&f, &KEY), Ok(m.clone()));
        m.output_from = Some(MAX_OUTPUT_FROM + 1);
        assert_eq!(m.check(), Err(Refusal::BadMessage));
        let mut a = status(ID);
        a.kind = Kind::Act;
        a.act = Some(Act {
            verb: "apt-refresh".into(),
            args: vec![],
            effect_set: None,
            approval_id: None,
            origins: None,
            vector: None,
        });
        a.output_from = Some(0);
        assert_eq!(a.check(), Err(Refusal::BadMessage));
    }

    #[test]
    fn hex_round_trip() {
        let b = [0u8, 1, 0x7f, 0x80, 0xff];
        assert_eq!(hex_encode(&b), "00017f80ff");
        assert_eq!(hex_decode("00017f80ff").as_deref(), Some(&b[..]));
        for bad in ["0", "0G", "AB", "a b "] {
            assert_eq!(hex_decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn key_files() {
        let hexkey = "07".repeat(32);
        assert_eq!(parse_key_file(hexkey.as_bytes()), Some(KEY));
        assert_eq!(parse_key_file(format!("{hexkey}\n").as_bytes()), Some(KEY));
        for bad in [
            format!("{hexkey}\n\n"),
            "0A".repeat(32),
            format!(" {hexkey}"),
            hexkey[..62].to_owned(),
        ] {
            assert_eq!(parse_key_file(bad.as_bytes()), None, "{bad:?}");
        }
    }
}
