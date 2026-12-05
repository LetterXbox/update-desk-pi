//! Redaction (DESIGN 9.4): saved secrets in every encoded form, by
//! generation, plus best-effort patterns for key-shaped strings.
//!
//! Saved keys are found in two views of a text:
//! - **as written**, for the raw key and its base64 forms (standard and
//!   URL-safe, at each of the three byte alignments, so a key inside
//!   `base64("user:" + key)` is still found);
//! - **decoded**, where every `%XX`, `\uXXXX` (with surrogate pairs) and
//!   JSON escape (`\"`, `\\`, `\/`, `\b` …) is decoded and each decoded
//!   byte remembers the source text it came from. So any mixture of
//!   percent and JSON escapes, in either hex case, inside or outside a JSON
//!   document (values and names alike), is found and the source span
//!   redacted (review P24-C1 to C3).
//!
//! Every occurrence of every form is redacted, overlapping ones included:
//! with keys `abcdefgh` and `efghijkl`, all of `abcdefghijkl` goes, not
//! `abcdefgh` alone (review P27).
//!
//! The [`Redactor`] keeps one matcher per generation. A replaced or deleted
//! key is *retired*: it stays until every [`KeyUse`] taken for it is
//! dropped and at least ten minutes of monotonic time have passed (review
//! P24-C9). A [`StreamRedactor`] holds back the last `L − 1` characters,
//! `L` being the longest encoding any matcher's key can take, and never
//! cuts inside an escape or a match, so a form split across chunks is still
//! caught and the stream shows what the whole text would.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use std::collections::HashMap;

use aho_corasick::automaton::Automaton;
use aho_corasick::automaton::StateID;
use aho_corasick::dfa::DFA;
use aho_corasick::{Anchored, MatchKind};
use base64::Engine;
use regex::Regex;
use zeroize::{Zeroize, Zeroizing};

use crate::clock::Clock;

/// What a redacted secret is replaced with.
pub const REDACTED: &str = "[REDACTED]";

/// How long a retired matcher stays at least (monotonic time).
pub const RETIRED_FOR: Duration = Duration::from_secs(10 * 60);

/// The literal forms of one secret and the length of its longest
/// encoding. No `Debug`, `Clone` or accessor: the forms are as secret as
/// the key.
pub struct SecretMatcher {
    forms: Vec<Form>,
    longest: usize,
}

/// One literal form, and what an occurrence of it covers beyond it
/// (review P147-C1).
struct Form {
    bytes: Zeroizing<Vec<u8>>,
    /// Characters before it that also carry the secret's bits: the base64
    /// character that mixes the preceding input with the secret's first
    /// byte.
    before: u8,
    /// Characters after it that do: the base64 character that mixes the
    /// secret's last bits with what follows.
    after: u8,
    /// A base64 form: `=` padding after it (up to two) is covered too.
    padded: bool,
}

/// The most an occurrence reaches past its form: one character before, one
/// after and two of padding.
const MAX_EXTENT: usize = 4;

/// The base64 characters that depend only on the secret's bytes, when it
/// follows `offset` (0, 1 or 2) other bytes in the encoded input, and the
/// characters on either side that carry some of its bits.
fn base64_middle(bytes: &[u8], offset: usize, url_safe: bool) -> Form {
    let mut input = Zeroizing::new(vec![0u8; offset]);
    input.extend_from_slice(bytes);
    let encoded = Zeroizing::new(if url_safe {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&*input)
    } else {
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(&*input)
    });
    // The first characters mix in the preceding bytes; the last one may mix
    // in what follows.
    let start = (offset * 8).div_ceil(6);
    let end = (input.len() * 8) / 6;
    Form {
        bytes: Zeroizing::new(
            encoded
                .as_bytes()
                .get(start..end)
                .unwrap_or_default()
                .to_vec(),
        ),
        before: u8::from(!(offset * 8).is_multiple_of(6)),
        after: u8::from(!(input.len() * 8).is_multiple_of(6)),
        padded: true,
    }
}

impl SecretMatcher {
    /// The forms of `secret`. Called only by `ud-secrets`
    /// (`ApiKey::redaction_matcher`).
    pub fn new(secret: &str) -> SecretMatcher {
        let mut forms = vec![Form {
            bytes: Zeroizing::new(secret.as_bytes().to_vec()),
            before: 0,
            after: 0,
            padded: false,
        }];
        for offset in 0..3 {
            for url_safe in [false, true] {
                forms.push(base64_middle(secret.as_bytes(), offset, url_safe));
            }
        }
        forms.retain(|f| !f.bytes.is_empty());
        forms.sort_by(|a, b| a.bytes.as_slice().cmp(b.bytes.as_slice()));
        // One form for equal bytes, covering what either covers.
        forms.dedup_by(|a, b| {
            let same = a.bytes.as_slice() == b.bytes.as_slice();
            if same {
                b.before = b.before.max(a.before);
                b.after = b.after.max(a.after);
                b.padded |= a.padded;
            }
            same
        });
        // Every form (base64 ones too, review P25-C1), each character
        // escaped the longest way: `\uXXXX` per UTF-16 unit or `%XX` per
        // UTF-8 byte; a base64 form with the characters around it it
        // covers, escaped the longest way too (review P147-C1).
        let longest = forms
            .iter()
            .map(|f| {
                let own: usize = match std::str::from_utf8(&f.bytes) {
                    Ok(t) => t
                        .chars()
                        .map(|c| (6 * c.len_utf16()).max(3 * c.len_utf8()))
                        .sum(),
                    Err(_) => 3 * f.bytes.len(),
                };
                own + if f.padded { 6 * MAX_EXTENT } else { 0 }
            })
            .max()
            .unwrap_or(0);
        SecretMatcher { forms, longest }
    }
}

/// A generation of the [`Redactor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenId(u64);

/// Held while anything launched with a key can still produce output (a
/// child process, its readers, the queues they feed). A retired key stays
/// redacted while any is held.
pub struct KeyUse {
    _use: Arc<()>,
}

struct Generation {
    id: u64,
    matcher: SecretMatcher,
    retired_at: Option<Instant>,
    uses: Arc<()>,
}

struct Inner {
    generations: Vec<Generation>,
    next: u64,
    matching: Matching,
}

/// The automata and `L` at one moment. Texts are scanned with a copy taken
/// under the lock, outside it (review P27-C1).
#[derive(Clone, Default)]
struct Matching {
    automaton: Option<Arc<Scanner>>,
    longest: usize,
    /// How many keys have been added so far: a stream that is masking
    /// notices a new key (review P28-C1).
    added: u64,
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex4(b: &[u8]) -> Option<u16> {
    if b.len() < 4 {
        return None;
    }
    b[..4]
        .iter()
        .try_fold(0u16, |acc, &x| Some((acc << 4) | u16::from(hex(x)?)))
}

/// The decoded view of a text: bytes, each with the source span it came
/// from. Escapes are read left to right, as a JSON or URL decoder would.
struct Decoded {
    bytes: Zeroizing<Vec<u8>>,
    /// Source start of each decoded byte, and the length of the source it
    /// came from (at most 12).
    starts: Vec<usize>,
    lens: Vec<u8>,
}

impl Decoded {
    fn span(&self, i: usize) -> (usize, usize) {
        (self.starts[i], self.starts[i] + usize::from(self.lens[i]))
    }
}

/// Which escapes a view decodes. A JSON string keeps `%XX` literal and a
/// URL keeps `\` literal, so each is a view of its own besides the mixed
/// one (review P25-C2).
#[derive(Clone, Copy)]
struct View {
    json: bool,
    percent: bool,
}

const VIEWS: [View; 3] = [
    View {
        json: true,
        percent: false,
    },
    View {
        json: false,
        percent: true,
    },
    View {
        json: true,
        percent: true,
    },
];

/// The decoded view, or `None` when the text has nothing this view
/// decodes (the view would equal the text).
fn decode(text: &str, view: View) -> Option<Decoded> {
    let b = text.as_bytes();
    if !b
        .iter()
        .any(|&c| (view.json && c == b'\\') || (view.percent && c == b'%'))
    {
        return None;
    }
    let mut d = Decoded {
        bytes: Zeroizing::new(Vec::with_capacity(b.len())),
        starts: Vec::with_capacity(b.len()),
        lens: Vec::with_capacity(b.len()),
    };
    let push = |d: &mut Decoded, out: &[u8], span: (usize, usize)| {
        for &x in out {
            d.bytes.push(x);
            d.starts.push(span.0);
            d.lens
                .push(u8::try_from(span.1 - span.0).unwrap_or(u8::MAX));
        }
    };
    let mut i = 0;
    while i < b.len() {
        if view.percent
            && b[i] == b'%'
            && let (Some(h), Some(l)) = (
                b.get(i + 1).and_then(|x| hex(*x)),
                b.get(i + 2).and_then(|x| hex(*x)),
            )
        {
            push(&mut d, &[(h << 4) | l], (i, i + 3));
            i += 3;
            continue;
        }
        if view.json && b[i] == b'\\' {
            if b.get(i + 1) == Some(&b'u')
                && let Some(u) = hex4(&b[i + 2..])
            {
                let low = (b.get(i + 6..i + 8) == Some(b"\\u"))
                    .then(|| hex4(&b[i + 8..]))
                    .flatten()
                    .filter(|l| (0xDC00..0xE000).contains(l));
                let (c, len) = match low {
                    Some(l) if (0xD800..0xDC00).contains(&u) => (
                        char::from_u32(
                            0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(l) - 0xDC00),
                        ),
                        12,
                    ),
                    _ => (char::from_u32(u32::from(u)), 6),
                };
                if let Some(c) = c {
                    let mut buf = [0u8; 4];
                    push(&mut d, c.encode_utf8(&mut buf).as_bytes(), (i, i + len));
                    buf.zeroize();
                    i += len;
                    continue;
                }
            }
            let simple = match b.get(i + 1) {
                Some(b'"') => Some(b'"'),
                Some(b'\\') => Some(b'\\'),
                Some(b'/') => Some(b'/'),
                Some(b'b') => Some(8),
                Some(b'f') => Some(12),
                Some(b'n') => Some(b'\n'),
                Some(b'r') => Some(b'\r'),
                Some(b't') => Some(b'\t'),
                _ => None,
            };
            if let Some(x) = simple {
                push(&mut d, &[x], (i, i + 2));
                i += 2;
                continue;
            }
        }
        let n = text[i..].chars().next().map_or(1, char::len_utf8);
        push(&mut d, &b[i..i + n], (i, i + n));
        i += n;
    }
    Some(d)
}

/// Sorted, merged spans.
fn merge(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (s, e) in spans {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// Strictly overlapping intervals grouped: a point two intervals only share
/// as an end is inside neither, so it does not join them. Intervals shorter
/// than two bytes contain no point.
fn strict_groups(mut v: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    v.retain(|(s, e)| e - s >= 2);
    v.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(v.len());
    for (s, e) in v {
        match out.last_mut() {
            Some(last) if s < last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// The group strictly containing `p`.
fn group_at(groups: &[(usize, usize)], p: usize) -> Option<(usize, usize)> {
    let i = groups.partition_point(|(s, _)| *s < p);
    i.checked_sub(1).map(|i| groups[i]).filter(|(_, e)| p < *e)
}

/// The last position at or before `p` inside no interval of `groups`.
fn free_before(groups: &[(usize, usize)], p: usize) -> usize {
    group_at(groups, p).map_or(p, |(s, _)| s)
}

/// The first position at or after `p` inside no interval of `groups`.
fn free_after(groups: &[(usize, usize)], p: usize) -> usize {
    group_at(groups, p).map_or(p, |(_, e)| e)
}

/// Every decoded view of `text` that differs from it.
fn views(text: &str) -> Vec<Decoded> {
    VIEWS.iter().filter_map(|v| decode(text, *v)).collect()
}

/// The source span of every escape (and multi-byte character) in `views`.
fn escapes(views: &[Decoded]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for d in views {
        let mut last = None;
        for i in 0..d.starts.len() {
            let span = d.span(i);
            if span.1 - span.0 >= 2 && last != Some(span) {
                out.push(span);
                last = Some(span);
            }
        }
    }
    out
}

/// `p`, or the character boundary before it.
fn floor_boundary(text: &str, mut p: usize) -> usize {
    while !text.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// `p`, or the character boundary after it; past the end, `p`.
fn ceil_boundary(text: &str, mut p: usize) -> usize {
    while p < text.len() && !text.is_char_boundary(p) {
        p += 1;
    }
    p
}

impl Inner {
    fn rebuild(&mut self) {
        let mut forms: Vec<Pattern<'_>> = self
            .generations
            .iter()
            .flat_map(|g| {
                g.matcher.forms.iter().map(|f| Pattern {
                    bytes: f.bytes.as_slice(),
                    before: f.before,
                    after: f.after,
                    padded: f.padded,
                })
            })
            .collect();
        // The same key in several generations is one set of patterns
        // (review P28-C2), covering what any of them covers.
        forms.sort_unstable_by(|a, b| a.bytes.cmp(b.bytes));
        forms.dedup_by(|a, b| {
            let same = a.bytes == b.bytes;
            if same {
                b.before = b.before.max(a.before);
                b.after = b.after.max(a.after);
                b.padded |= a.padded;
            }
            same
        });
        self.matching = Matching {
            added: self.matching.added,
            automaton: (!forms.is_empty())
                .then(|| Scanner::new(&forms))
                .flatten()
                .map(Arc::new),
            longest: self
                .generations
                .iter()
                .map(|g| g.matcher.longest)
                .max()
                .unwrap_or(0),
        };
    }

    /// Drops retired generations nothing uses any more, after the minimum
    /// monotonic time.
    fn prune(&mut self, now: Instant) {
        let before = self.generations.len();
        self.generations.retain(|g| match g.retired_at {
            None => true,
            Some(at) => {
                Arc::strong_count(&g.uses) > 1 || now.saturating_duration_since(at) < RETIRED_FOR
            }
        });
        if self.generations.len() != before {
            self.rebuild();
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Patterns looked at in match lists, for the work tests.
    static LIST_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A form as the scanner matches it.
#[derive(Clone, Copy)]
struct Pattern<'a> {
    bytes: &'a [u8],
    before: u8,
    after: u8,
    padded: bool,
}

/// What an occurrence ending at a match state covers: `back` bytes before
/// its end (the longest form and the characters before it that carry the
/// secret's bits), `after` characters after it, and then `=` padding if
/// `padded` (review P147-C1).
#[derive(Clone, Copy, Default)]
struct Reach {
    back: usize,
    after: usize,
    padded: bool,
}

/// Every distinct form of every key, with standard (all-matches)
/// semantics, and for each match state what the forms ending there cover,
/// computed once when the keys change (review P29-C2).
struct Scanner {
    dfa: DFA,
    longest_at: HashMap<StateID, Reach>,
    /// Every distinct form length ending at each match state, for counting
    /// occurrences (not used when redacting).
    lengths_at: HashMap<StateID, Vec<usize>>,
}

impl Scanner {
    fn new(forms: &[Pattern<'_>]) -> Option<Scanner> {
        let dfa = DFA::builder()
            .match_kind(MatchKind::Standard)
            .build(forms.iter().map(|f| f.bytes))
            .ok()?;
        let start = dfa.start_state(Anchored::No).ok()?;
        let mut longest_at = HashMap::new();
        let mut lengths_at = HashMap::new();
        let mut seen = std::collections::HashSet::from([start]);
        let mut todo = vec![start];
        while let Some(sid) = todo.pop() {
            if dfa.is_special(sid) && dfa.is_match(sid) {
                let mut lens = Vec::new();
                let mut reach = Reach::default();
                for k in 0..dfa.match_len(sid) {
                    #[cfg(test)]
                    LIST_WALKS.with(|c| c.set(c.get() + 1));
                    let id = dfa.match_pattern(sid, k);
                    let len = dfa.pattern_len(id);
                    let f = forms[id.as_usize()];
                    reach.back = reach.back.max(len + usize::from(f.before));
                    reach.after = reach.after.max(usize::from(f.after));
                    reach.padded |= f.padded;
                    lens.push(len);
                }
                lens.sort_unstable();
                lens.dedup();
                longest_at.insert(sid, reach);
                lengths_at.insert(sid, lens);
            }
            for b in 0..=255u8 {
                let next = dfa.next_state(Anchored::No, sid, b);
                if seen.insert(next) {
                    todo.push(next);
                }
            }
        }
        Some(Scanner {
            dfa,
            longest_at,
            lengths_at,
        })
    }

    /// For each end position in `hay` where some form ends, the longest
    /// form ending there, with the characters around it that carry the
    /// secret's bits (review P147-C1). Their union is the union of every
    /// occurrence, overlapping ones included, and there is at most one per
    /// byte however many forms overlap (review P28-C2); each byte costs one
    /// transition and at most one lookup (review P29-C2).
    fn covered(&self, hay: &[u8]) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let Ok(mut sid) = self.dfa.start_state(Anchored::No) else {
            return out;
        };
        for (i, &b) in hay.iter().enumerate() {
            sid = self.dfa.next_state(Anchored::No, sid, b);
            if self.dfa.is_special(sid)
                && let Some(r) = self.longest_at.get(&sid)
            {
                let mut end = (i + 1 + r.after).min(hay.len());
                if r.padded {
                    let pad = hay[end..]
                        .iter()
                        .take(2)
                        .take_while(|&&c| c == b'=')
                        .count();
                    end += pad;
                }
                out.push(((i + 1).saturating_sub(r.back), end));
            }
        }
        out
    }
}

impl Scanner {
    /// Every match in `hay`: each form length ending at each position.
    /// For counting only; its size grows with the number of forms.
    /// Adds them to `out` through `map` (to source ranges), and gives up
    /// once `out` would exceed `limit`.
    fn matches(
        &self,
        hay: &[u8],
        map: impl Fn(usize, usize) -> (usize, usize),
        limit: usize,
        out: &mut Vec<(usize, usize)>,
    ) -> Result<(), TooManyMatches> {
        let Ok(mut sid) = self.dfa.start_state(Anchored::No) else {
            return Ok(());
        };
        for (i, &b) in hay.iter().enumerate() {
            sid = self.dfa.next_state(Anchored::No, sid, b);
            if self.dfa.is_special(sid)
                && let Some(lens) = self.lengths_at.get(&sid)
            {
                if out.len() + lens.len() > limit {
                    return Err(TooManyMatches);
                }
                out.extend(lens.iter().map(|len| map(i + 1 - len, i + 1)));
            }
        }
        Ok(())
    }
}

impl Matching {
    /// Source byte ranges of every match of a saved key's forms, as
    /// written or in any decoded view.
    /// At most `limit` of them (review P39-C1).
    fn all_matches(
        &self,
        text: &str,
        views: &[Decoded],
        limit: usize,
    ) -> Result<Vec<(usize, usize)>, TooManyMatches> {
        let mut spans = Vec::new();
        let Some(a) = &self.automaton else {
            return Ok(spans);
        };
        a.matches(text.as_bytes(), |s, e| (s, e), limit, &mut spans)?;
        for d in views {
            a.matches(
                &d.bytes,
                |s, e| (d.span(s).0, d.span(e - 1).1),
                limit,
                &mut spans,
            )?;
        }
        Ok(spans)
    }

    /// Source byte ranges covered by an occurrence of a saved key, as
    /// written or in any decoded view, unmerged; the result does not depend
    /// on where a scan starts (review P27-C1).
    fn occurrences(&self, text: &str, views: &[Decoded]) -> Vec<(usize, usize)> {
        let Some(a) = &self.automaton else {
            return Vec::new();
        };
        // A reach past the form may end inside a character of the text as
        // written; the decoded views map whole characters already.
        let mut spans: Vec<(usize, usize)> = a
            .covered(text.as_bytes())
            .into_iter()
            .map(|(s, e)| (floor_boundary(text, s), ceil_boundary(text, e)))
            .collect();
        for d in views {
            spans.extend(
                a.covered(&d.bytes)
                    .into_iter()
                    .map(|(s, e)| (d.span(s).0, d.span(e - 1).1)),
            );
        }
        spans
    }

    /// Source byte ranges holding a saved key, merged.
    fn spans(&self, text: &str) -> Vec<(usize, usize)> {
        if self.automaton.is_none() {
            return Vec::new();
        }
        merge(self.occurrences(text, &views(text)))
    }

    /// The stream cut before any lookback: all but the last `L − 1`
    /// characters; `None` when the text is no longer than that.
    fn cut(&self, text: &str) -> Option<usize> {
        let hold = self.longest.saturating_sub(1);
        let chars = text.chars().count();
        (chars > hold).then(|| {
            text.char_indices()
                .nth(chars - hold)
                .map_or(text.len(), |(i, _)| i)
        })
    }
}

/// Key-shaped strings that are not saved keys (DESIGN 9.4). Best effort:
/// in streams they are applied to each flushed piece only.
struct Patterns(Vec<(Regex, &'static str)>);

impl Patterns {
    fn new() -> Patterns {
        let p = |re: &str, with: &'static str| (Regex::new(re).expect("static pattern"), with);
        Patterns(vec![
            p(r"(?i)(authorization\s*:\s*)[^\r\n]+", "${1}[REDACTED]"),
            p(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}", "${1}[REDACTED]"),
            p(r"\bsk-[A-Za-z0-9_-]{16,}", "[REDACTED]"),
            p(
                r"(?i)([?&](?:api_key|apikey|api-key|access_token|token|key)=)[^&#\s]+",
                "${1}[REDACTED]",
            ),
            p(r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s@]+@", "${1}[REDACTED]@"),
        ])
    }

    fn apply(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (re, with) in &self.0 {
            if re.is_match(&out) {
                out = re.replace_all(&out, *with).into_owned();
            }
        }
        out
    }
}

/// The most key matches [`Redactor::count_keys`] holds: 1 MiB of ranges.
pub const COUNT_LIMIT: usize = 65_536;

/// [`Redactor::count_keys`] gave up.
#[derive(Debug)]
struct TooManyMatches;

/// The application's redactor, shared by every exit (DESIGN 9.4).
pub struct Redactor {
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    patterns: Patterns,
}

/// `text` with each span replaced by one marker. After a stream flush that
/// ended in a marker, a span at the very start continues it and adds no
/// second marker, as the whole text would show one.
fn replace_spans(text: &str, spans: &[(usize, usize)], after_marker: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for &(s, e) in spans {
        out.push_str(&text[at..s]);
        if !(after_marker && s == 0) {
            out.push_str(REDACTED);
        }
        at = e;
    }
    out.push_str(&text[at..]);
    out
}

impl Redactor {
    pub fn new(clock: Arc<dyn Clock>) -> Redactor {
        Redactor {
            clock,
            inner: Mutex::new(Inner {
                generations: Vec::new(),
                next: 1,
                matching: Matching::default(),
            }),
            patterns: Patterns::new(),
        }
    }

    /// The state, with retired generations that are due dropped.
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.prune(self.clock.monotonic());
        inner
    }

    /// Starts redacting a newly saved key. The holdback of every stream
    /// grows at once.
    pub fn add(&self, matcher: SecretMatcher) -> GenId {
        let mut inner = self.lock();
        let id = inner.next;
        inner.next += 1;
        inner.matching.added += 1;
        inner.generations.push(Generation {
            id,
            matcher,
            retired_at: None,
            uses: Arc::new(()),
        });
        inner.rebuild();
        GenId(id)
    }

    /// The key was replaced or deleted. It stays redacted while any
    /// [`KeyUse`] for it is held, and for at least [`RETIRED_FOR`] of
    /// monotonic time.
    pub fn retire(&self, generation: GenId) {
        let now = self.clock.monotonic();
        let mut inner = self.lock();
        if let Some(g) = inner
            .generations
            .iter_mut()
            .find(|g| g.id == generation.0 && g.retired_at.is_none())
        {
            g.retired_at = Some(now);
        }
    }

    /// A use of `generation`, for anything launched with it. `None` once it
    /// is gone.
    pub fn key_use(&self, generation: GenId) -> Option<KeyUse> {
        let inner = self.lock();
        inner
            .generations
            .iter()
            .find(|g| g.id == generation.0)
            .map(|g| KeyUse {
                _use: g.uses.clone(),
            })
    }

    /// The current matching and a use of every generation it was built
    /// from, taken under one lock: while the [`Pinned`] is held, none of
    /// those generations is dropped, and its decisions are exactly theirs
    /// (review P148-C2). For text rendered again later from what it held,
    /// a root request's output.
    pub fn pin(&self) -> Pinned {
        let inner = self.lock();
        Pinned {
            matching: inner.matching.clone(),
            _uses: inner
                .generations
                .iter()
                .map(|g| KeyUse {
                    _use: g.uses.clone(),
                })
                .collect(),
        }
    }

    /// Where [`Redactor::redact_keys`] hides saved keys in `text`: merged,
    /// sorted byte ranges, each starting and ending on a character
    /// boundary. Replacing each with [`REDACTED`] gives `redact_keys`.
    pub fn key_spans(&self, text: &str) -> Vec<(usize, usize)> {
        self.matching().spans(text)
    }

    /// Only the key-shaped patterns of [`Redactor::redact`], best effort
    /// (DESIGN 9.4), for text whose saved keys are already hidden.
    pub fn redact_patterns(&self, text: &str) -> String {
        self.patterns.apply(text)
    }

    /// How many characters a stream must hold back: the longest encoding of
    /// any active or retired key, minus one.
    pub fn holdback(&self) -> usize {
        self.matching().longest.saturating_sub(1)
    }

    /// The current matching, for use outside the lock.
    fn matching(&self) -> Matching {
        self.lock().matching.clone()
    }

    /// Whether `text` contains a current or retired saved key in any form.
    /// Outbound prompts are refused then; key-shaped patterns do not count
    /// (review P24-C11).
    pub fn contains_secret(&self, text: &str) -> bool {
        !self.matching().spans(text).is_empty()
    }

    /// How many occurrences of current or retired saved keys `text` holds,
    /// in any form: one per distinct source range a key's form matches, so
    /// adjacent, overlapping and nested occurrences (a key inside a longer
    /// one) each count, and one occurrence seen as written and in a decoded
    /// view counts once (reviews P37-C1, P38-C1). Nothing about the keys
    /// themselves is returned.
    ///
    /// Counting holds every match in memory, so it stops at
    /// [`COUNT_LIMIT`] matches and returns `None` (more than it counted);
    /// callers treat that as more occurrences than any count (review
    /// P39-C1).
    pub fn count_keys(&self, text: &str) -> Option<usize> {
        let m = self.matching();
        let mut spans = m.all_matches(text, &views(text), COUNT_LIMIT).ok()?;
        spans.sort_unstable();
        spans.dedup();
        Some(spans.len())
    }

    /// Whether `text` holds something shaped like a key (the patterns
    /// [`Redactor::redact`] applies), saved or not. An outbound prompt
    /// holding one is sent only once the owner confirms (DESIGN 9.4).
    pub fn key_shaped(&self, text: &str) -> bool {
        self.patterns.apply(text) != text
    }

    /// Redacts a complete text: saved keys in every form, then key-shaped
    /// patterns.
    pub fn redact(&self, text: &str) -> String {
        let spans = self.matching().spans(text);
        self.patterns.apply(&replace_spans(text, &spans, false))
    }

    /// Redacts saved (and retired) keys only, in every form, leaving text
    /// that merely looks like a key: for pages and responses whose content
    /// is the owner's own (an `ssh://user@host` destination, say).
    pub fn redact_keys(&self, text: &str) -> String {
        let spans = self.matching().spans(text);
        replace_spans(text, &spans, false)
    }
}

/// A snapshot of a [`Redactor`]'s matching that keeps every generation it
/// was built from (see [`Redactor::pin`]). No `Debug` or `Clone`.
pub struct Pinned {
    matching: Matching,
    _uses: Vec<KeyUse>,
}

impl Pinned {
    /// As [`Redactor::key_spans`], with this snapshot's keys.
    pub fn key_spans(&self, text: &str) -> Vec<(usize, usize)> {
        self.matching.spans(text)
    }

    /// As [`Redactor::holdback`], for this snapshot's keys.
    pub fn holdback(&self) -> usize {
        self.matching.longest.saturating_sub(1)
    }
}

/// How far, by default, a chain of matches may extend before the cut
/// before a stream masks it: this many times `L`.
const CHAIN_LIMIT_FACTOR: usize = 4;

/// Redacts one stream (a message, or a step's output) chunk by chunk.
///
/// Below the chain limit its output is exactly the whole text's. A cut
/// never splits an escape (in any view) or an occurrence: it moves back to
/// the start of the run of strictly overlapping escapes and occurrences
/// around it (review P26-C1). Every occurrence starting before the first
/// cut is complete in the buffer.
///
/// A run reaching more than the limit back from the cut can only be made of
/// overlapping occurrences of saved keys (escapes never overlap one
/// another). It is *masked*: one marker stands for it, and the stream keeps
/// only enough text before the cut (`L` and an escape, from an escape
/// boundary) to see every occurrence crossing it. Masking ends at the first
/// point no occurrence and no escape crosses (review P27-C1). Work per push
/// is then bounded by the chunk, `L` and the limit.
pub struct StreamRedactor {
    redactor: Arc<Redactor>,
    buf: Zeroizing<String>,
    /// The text shown so far ends with a redacted match.
    after_marker: bool,
    /// Masking: the buffer up to here is already covered by the last
    /// marker.
    masked_until: Option<usize>,
    /// A fixed chain limit in bytes, instead of `CHAIN_LIMIT_FACTOR × L`.
    limit: Option<usize>,
    /// The matching's `added` count at the last push.
    seen_added: u64,
    /// Text has left the buffer, shown or masked.
    dropped: bool,
}

impl StreamRedactor {
    pub fn new(redactor: Arc<Redactor>) -> StreamRedactor {
        StreamRedactor {
            redactor,
            buf: Zeroizing::new(String::new()),
            after_marker: false,
            masked_until: None,
            limit: None,
            seen_added: 0,
            dropped: false,
        }
    }

    /// A stream with a fixed chain limit, in bytes (for tests).
    pub fn with_chain_limit(redactor: Arc<Redactor>, bytes: usize) -> StreamRedactor {
        StreamRedactor {
            limit: Some(bytes),
            ..StreamRedactor::new(redactor)
        }
    }

    /// How many bytes the stream holds.
    pub fn held(&self) -> usize {
        self.buf.len()
    }

    /// Keeps `buf[from..]`.
    fn keep_from(&mut self, from: usize) {
        self.dropped |= from > 0;
        let rest = Zeroizing::new(self.buf[from..].to_owned());
        self.buf.clear();
        self.buf.push_str(&rest);
    }

    /// Masks everything before `upto` (at least `cut`): keeps text from an
    /// escape boundary at least `L` and an escape before `cut`, so every
    /// occurrence crossing it is seen, and `from` onwards.
    fn mask_to(
        &mut self,
        m: &Matching,
        escapes: &[(usize, usize)],
        from: usize,
        cut: usize,
        upto: usize,
    ) {
        let groups = strict_groups(escapes.to_vec());
        let back = floor_boundary(&self.buf, cut.saturating_sub(m.longest + 12)).max(from);
        let keep = free_before(&groups, back).max(from);
        self.masked_until = Some(upto.max(cut) - keep);
        self.keep_from(keep);
    }

    /// A key added since the last push may have begun in text the stream
    /// already dropped, shown or not: its occurrence ends within its
    /// longest encoding of the buffer's start, so the stream masks at least
    /// that far, starting a mask (and a marker) if it was not masking
    /// (reviews P28-C1, P29-C1). Returns the marker to show, if any.
    fn note_new_keys(&mut self, m: &Matching) -> &'static str {
        let added = m.added != self.seen_added;
        self.seen_added = m.added;
        if !added || !self.dropped {
            return "";
        }
        self.masked_until = Some(self.masked_until.unwrap_or(0).max(m.longest));
        if self.after_marker {
            ""
        } else {
            self.after_marker = true;
            REDACTED
        }
    }

    /// Adds `chunk`; returns the redacted text that can be shown now. The
    /// held-back tail stays until more text or [`finish`].
    ///
    /// [`finish`]: StreamRedactor::finish
    pub fn push(&mut self, chunk: &str) -> String {
        // Grow by copying into a new zeroizing buffer, so no reallocation
        // frees unzeroized text (review P24-C12).
        if self.buf.capacity() < self.buf.len() + chunk.len() {
            let mut grown =
                Zeroizing::new(String::with_capacity((self.buf.len() + chunk.len()) * 2));
            grown.push_str(&self.buf);
            self.buf = grown;
        }
        self.buf.push_str(chunk);
        let m = self.redactor.matching();
        let out = self.step(&m);
        self.redactor.patterns.apply(&out)
    }

    fn step(&mut self, m: &Matching) -> String {
        let head = self.note_new_keys(m);
        head.to_owned() + &self.advance(m)
    }

    fn advance(&mut self, m: &Matching) -> String {
        let Some(mut cut) = m.cut(&self.buf) else {
            return String::new();
        };
        let mut views = views(&self.buf);
        let mut escapes = escapes(&views);
        if let Some(masked) = self.masked_until {
            let occurrences = m.occurrences(&self.buf, &views);
            let groups = strict_groups(escapes.iter().copied().chain(occurrences).collect());
            let end = free_after(&groups, ceil_boundary(&self.buf, masked));
            if end > cut {
                self.mask_to(m, &escapes, 0, cut, masked);
                return String::new();
            }
            // The chain ended: the text from here scans as in the whole.
            self.masked_until = None;
            self.after_marker = true;
            self.keep_from(end);
            let Some(c) = m.cut(&self.buf) else {
                return String::new();
            };
            cut = c;
            views = crate::redact::views(&self.buf);
            escapes = crate::redact::escapes(&views);
        }
        let matches = m.occurrences(&self.buf, &views);
        let groups = strict_groups(
            escapes
                .iter()
                .copied()
                .chain(matches.iter().copied())
                .collect(),
        );
        let end = free_before(&groups, cut);
        let inside = merge(matches.into_iter().filter(|(_, e)| *e <= end).collect());
        let ends_in_marker = match inside.last() {
            Some(&(_, e)) => e == end,
            None => self.after_marker && end == 0,
        };
        let mut out = replace_spans(&self.buf[..end], &inside, self.after_marker);
        self.after_marker = ends_in_marker;
        let limit = self.limit.unwrap_or(CHAIN_LIMIT_FACTOR * m.longest);
        if cut - end > limit {
            if !self.after_marker {
                out.push_str(REDACTED);
            }
            self.after_marker = true;
            self.mask_to(m, &escapes, end, cut, cut);
        } else {
            self.keep_from(end);
        }
        out
    }

    /// The end of the stream: the rest, redacted. The buffer is zeroized
    /// when `self` drops.
    pub fn finish(mut self) -> String {
        let m = self.redactor.matching();
        let head = self.note_new_keys(&m);
        let from = match self.masked_until {
            None => 0,
            Some(masked) => {
                let views = views(&self.buf);
                let occurrences = m.occurrences(&self.buf, &views);
                let groups =
                    strict_groups(escapes(&views).into_iter().chain(occurrences).collect());
                free_after(&groups, ceil_boundary(&self.buf, masked)).min(self.buf.len())
            }
        };
        let rest = &self.buf[from..];
        let spans = m.spans(rest);
        let after_marker = self.after_marker || self.masked_until.is_some();
        self.redactor.patterns.apply(&format!(
            "{head}{}",
            replace_spans(rest, &spans, after_marker)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matching(keys: &[String], generations: usize) -> Matching {
        let r = Redactor::new(Arc::new(crate::clock::SystemClock));
        for _ in 0..generations {
            for k in keys {
                r.add(SecretMatcher::new(k));
            }
        }
        r.matching()
    }

    /// Review P29-C2: match lists are read once, when the keys change;
    /// scanning reads none, however many forms end at each position.
    /// Review P37-C1: every occurrence counts, adjacent and overlapping
    /// ones included; one occurrence seen as written and decoded counts
    /// once.
    #[test]
    fn count_keys_counts_each_occurrence() {
        let r = Redactor::new(Arc::new(crate::clock::SystemClock));
        r.add(SecretMatcher::new("SyntheticAdjacentKey42"));
        r.add(SecretMatcher::new("abcab"));
        assert_eq!(r.count_keys("plain"), Some(0));
        assert_eq!(r.count_keys("x SyntheticAdjacentKey42 y"), Some(1));
        assert_eq!(
            r.count_keys("SyntheticAdjacentKey42SyntheticAdjacentKey42"),
            Some(2)
        );
        assert_eq!(r.count_keys("abcabcab"), Some(2));
        assert_eq!(r.count_keys("abc\\u0061b"), Some(1));
        assert_eq!(r.count_keys("abcab abc\\u0061b"), Some(2));
        // A key inside a longer one: both count (review P38-C1).
        r.add(SecretMatcher::new("PrefixSyntheticSuffix42"));
        r.add(SecretMatcher::new("SyntheticSuffix42"));
        assert_eq!(r.count_keys("SyntheticSuffix42"), Some(1));
        assert_eq!(r.count_keys("PrefixSyntheticSuffix42"), Some(2));
    }

    /// Review P39-C1: nested keys and long text stop at the limit instead
    /// of holding every match.
    #[test]
    fn count_keys_gives_up_at_the_limit() {
        let r = Redactor::new(Arc::new(crate::clock::SystemClock));
        for n in 8..=64 {
            r.add(SecretMatcher::new(&"a".repeat(n)));
        }
        // About 57 matches per byte.
        assert_eq!(r.count_keys(&"a".repeat(4096)), None);
        assert_eq!(r.count_keys(&"a".repeat(9)), Some(3));
    }

    #[test]
    fn scanning_does_not_walk_match_lists() {
        let nested: Vec<String> = (8..=128).map(|n| "a".repeat(n)).collect();
        let m = matching(&nested, 1);
        assert!(LIST_WALKS.with(|c| c.get()) > 0);
        LIST_WALKS.with(|c| c.set(0));
        let text = "a".repeat(16 * 128);
        let got = m.occurrences(&text, &views(&text));
        assert_eq!(merge(got), [(0, text.len())]);
        assert_eq!(LIST_WALKS.with(|c| c.get()), 0);
    }

    /// Review P28-C2: one interval per byte per view at most, however many
    /// keys and generations overlap, covering what every occurrence covers.
    #[test]
    fn coverage_is_bounded_by_the_text() {
        let text = "a".repeat(4096);
        let same = matching(&["aaaaaaaa".to_owned()], 256);
        let nested: Vec<String> = (8..=128).map(|n| "a".repeat(n)).collect();
        let nested = matching(&nested, 1);
        for m in [same, nested] {
            let v = views(&text);
            let got = m.occurrences(&text, &v);
            assert!(got.len() <= text.len() * (1 + v.len()), "{}", got.len());
            assert_eq!(merge(got), [(0, text.len())]);
        }
        // Every overlapping occurrence is inside the coverage.
        let m = matching(&["abcdefgh".to_owned(), "efghijkl".to_owned()], 1);
        let t = "xxabcdefghijklxx";
        assert_eq!(merge(m.occurrences(t, &views(t))), [(2, 14)]);
    }
}
