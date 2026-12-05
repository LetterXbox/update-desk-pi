//! The action output of one root request, as the desk receives and shows
//! it (DESIGN 14.4 §2 *Output*, 9.4; review P146).
//!
//! The host decides nothing about what is shown. The desk keeps every
//! byte it has received from offset 0, and asks for more from an offset of
//! its own choosing, signed in the message: [`OutputLog::next_from`], the
//! bytes it holds less an overlap of [`OVERLAP`]. Each answer must echo
//! that offset, carry exactly the bytes the wrapper sends for it, report a
//! file no shorter than what the desk holds, and begin with the overlap
//! the desk already has. Anything else makes the output **discontinuous**:
//! nothing received from then on is shown, and the flag says so.
//!
//! What is shown comes from a **monotone source mask** (review P148).
//! At every answer and every rendering the log pins the redactor (its
//! matching and a use of every generation behind it, taken together,
//! [`Redactor::pin`]), finds every saved key's span in everything received,
//! decoded from byte 0, and sets those bytes in `hidden`, a bitset whose
//! bits are never cleared. The display is the decoded text up to its end,
//! each maximal hidden run shown as one marker; the end leaves out the
//! last `L − 1` characters (the redactor's holdback, the most this log has
//! needed: a key may still be completing there, in any form the redactor
//! knows, an incomplete escape, percent sequence or base64 quantum
//! included), whatever state the host claims, and [`Shown::withheld_bytes`]
//! says how much that is. A byte shown once never turns out to belong to a
//! key: a key completed later was incomplete then, so within that end.
//! Once the output is discontinuous or capped, the end is frozen and can
//! only move earlier; the spans are still found over all that was
//! received, so a key saved later is hidden whole, across a marker or the
//! end. Nothing once hidden shows again, whatever later happens to the
//! redactor's generations. So the desk shows no byte that is part of a
//! saved secret, in any encoding the redactor knows, in the output from
//! byte 0; prefixes not yet resolved stay hidden; after a discontinuity
//! nothing further is shown.
//!
//! A log may receive less than [`MAX_RECEIVED`] ([`OutputLog::with_limit`]:
//! a run's root command keeps 256 KiB, PLAN Task 28 Part A), and says what
//! the host last reported the file's size to be
//! ([`OutputLog::reported_total`]), so the desk can read all it may before
//! it records a request's end (review P202-C7). [`show_prefix`] applies the
//! same rule to a text read once, cut at a limit (review P202-C8).
//!
//! The log tells "no file observed yet" from "an empty file observed"
//! (review P204-C1): once any answer has carried the file, even empty
//! (`reported_total` is `Some(0)`), or a checkpoint says bytes were
//! received, an answer to a request for output that carries none means the
//! file disappeared, and the output is discontinuous. It also keeps whether
//! the latest answer that was asked for output carried the file
//! ([`OutputLog::latest_found_file`]), so the desk can require that
//! evidence when it records a started request's end.

use std::sync::Arc;

use sha2::{Digest, Sha256};
use ud_core::redact::{Pinned, REDACTED, Redactor};
use ud_root_proto::message::hex_decode;
use ud_root_proto::{MAX_OUTPUT_BYTES, Output};

/// How many bytes the desk asks for again, to check the host still has
/// what it sent (**designer's call**).
pub const OVERLAP: usize = 1024;
/// The most output the desk receives for one request (**designer's
/// call**); beyond it, it stops asking and says so.
pub const MAX_RECEIVED: usize = 1024 * 1024;

/// What the desk keeps of a request's output across a restart: the
/// length and SHA-256 of the bytes received (Task 28 stores it with the
/// request).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub received_len: u64,
    pub sha256: [u8; 32],
    pub discontinuous: bool,
    pub capped: bool,
}

/// The output as it may be shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    /// Redacted, from byte 0.
    pub text: String,
    /// Received but not shown: the redactor's held-back tail, and an
    /// incomplete UTF-8 character at the end.
    pub withheld_bytes: usize,
    /// The host's answers stopped matching what the desk holds; nothing
    /// received since is shown.
    pub discontinuous: bool,
    /// [`MAX_RECEIVED`] reached; the desk asks for no more.
    pub capped: bool,
    /// After a restart, the bytes are being received again and checked
    /// against the [`Checkpoint`] before any is shown.
    pub verifying: bool,
}

/// One request's output, as received.
pub struct OutputLog {
    redactor: Arc<Redactor>,
    /// The last snapshot rendered or answered with, and the uses of its
    /// generations: each pin is taken while the last is still held, so no
    /// generation this log has seen is dropped while it lives.
    pin: Pinned,
    /// Bytes of the decoded text that are part of a saved key, ever: never
    /// cleared.
    hidden: Vec<u64>,
    /// The widest holdback the log has needed, in characters: never
    /// narrower.
    hold: usize,
    /// Once discontinuous or capped: the end of what was shown then.
    frozen_end: Option<usize>,
    received: Vec<u8>,
    /// How much of `received` may be shown.
    visible: usize,
    discontinuous: bool,
    capped: bool,
    /// After a restart: the length and hash `received` must reach and
    /// match, and whether it was capped then.
    verify: Option<(usize, [u8; 32], bool)>,
    /// The most this log receives ([`MAX_RECEIVED`] or less).
    limit: usize,
    /// The output file's size as the host last reported it, in an answer
    /// that continued what the log holds; `None` before one did.
    reported: Option<u64>,
    /// Whether the latest answer to a message signed with an offset
    /// carried the file (review P204-C1); `false` before any did.
    latest_found: bool,
}

fn sha256(b: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(b));
    out
}

/// The bytes at the end of `b` that start a UTF-8 character not yet
/// complete.
fn incomplete_tail(b: &[u8]) -> usize {
    for i in 1..=b.len().min(4) {
        let x = b[b.len() - i];
        if x & 0b1100_0000 == 0b1000_0000 {
            continue;
        }
        let need = match x {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        return if need > i { i } else { 0 };
    }
    0
}

impl OutputLog {
    /// A request's output, shown through `redactor`.
    pub fn new(redactor: Arc<Redactor>) -> OutputLog {
        OutputLog::with_limit(redactor, MAX_RECEIVED)
    }

    /// As [`OutputLog::new`], receiving at most `limit` bytes (at most
    /// [`MAX_RECEIVED`], at least 1): at the limit the log is capped and asks
    /// for no more.
    pub fn with_limit(redactor: Arc<Redactor>, limit: usize) -> OutputLog {
        OutputLog {
            limit: limit.clamp(1, MAX_RECEIVED),
            reported: None,
            latest_found: false,
            pin: redactor.pin(),
            redactor,
            hidden: Vec::new(),
            hold: 0,
            frozen_end: None,
            received: Vec::new(),
            visible: 0,
            discontinuous: false,
            capped: false,
            verify: None,
        }
    }

    /// The output of a request the desk followed before a restart. The
    /// bytes are received again from 0 and shown only once they match the
    /// checkpoint; a discontinuous output stays so, with nothing shown.
    pub fn resume(c: &Checkpoint, redactor: Arc<Redactor>) -> OutputLog {
        let len = usize::try_from(c.received_len).unwrap_or(usize::MAX);
        let mut log = OutputLog::new(redactor);
        log.discontinuous = c.discontinuous || len > MAX_RECEIVED;
        log.verify = (len > 0).then_some((len, c.sha256, c.capped));
        log.freeze_if_done();
        log
    }

    /// The decoded text of what may be shown, and how many bytes at its
    /// end wait for the rest of a character.
    fn decoded(&self) -> (String, usize) {
        let basis = &self.received[..self.visible];
        let complete = basis.len() - incomplete_tail(basis);
        (
            String::from_utf8_lossy(&basis[..complete]).into_owned(),
            basis.len() - complete,
        )
    }

    fn is_hidden(&self, i: usize) -> bool {
        self.hidden
            .get(i / 64)
            .is_some_and(|w| w & (1 << (i % 64)) != 0)
    }

    /// Pins the redactor anew (while the old pin is still held), and hides
    /// every span of a saved key in the whole decoded text. Decoding is
    /// append-only, so a bit stays on its byte.
    fn refresh(&mut self) -> String {
        self.pin = self.redactor.pin();
        let (text, _) = self.decoded();
        let words = text.len().div_ceil(64);
        if self.hidden.len() < words {
            self.hidden.resize(words, 0);
        }
        for (a, b) in self.pin.key_spans(&text) {
            for i in a..b {
                self.hidden[i / 64] |= 1 << (i % 64);
            }
        }
        self.hold = self.hold.max(self.pin.holdback());
        text
    }

    /// Where the display ends: before the last `hold` characters, and
    /// never after a frozen end.
    fn shown_end(&self, text: &str) -> usize {
        let chars = text.chars().count();
        let end = if chars <= self.hold {
            0
        } else {
            text.char_indices()
                .nth(chars - self.hold)
                .map_or(text.len(), |(i, _)| i)
        };
        self.frozen_end.map_or(end, |f| f.min(end))
    }

    /// Fixes the end of what is shown, once nothing more will be received.
    fn freeze_if_done(&mut self) {
        if (self.discontinuous || self.capped) && self.frozen_end.is_none() {
            let text = self.refresh();
            self.frozen_end = Some(self.shown_end(&text));
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        match self.verify {
            Some((len, sha, capped)) if !self.discontinuous => Checkpoint {
                received_len: len as u64,
                sha256: sha,
                discontinuous: false,
                capped,
            },
            _ => Checkpoint {
                received_len: self.visible as u64,
                sha256: sha256(&self.received[..self.visible]),
                discontinuous: self.discontinuous,
                capped: self.capped,
            },
        }
    }

    /// The offset to sign in the next `status` or `cancel`; `None` once
    /// the output is discontinuous or capped (ask for none).
    pub fn next_from(&self) -> Option<u64> {
        (!self.discontinuous && !self.capped)
            .then(|| self.received.len().saturating_sub(OVERLAP) as u64)
    }

    /// Takes the output of an answer to a message signed with `from`.
    pub fn accept(&mut self, from: Option<u64>, out: Option<&Output>) {
        if self.discontinuous || self.capped {
            self.refresh();
            return;
        }
        if from.is_some() {
            self.latest_found = false;
        }
        match (from, out) {
            (None, None) => {}
            // No file yet: none was ever observed, so nothing is lost
            // (review P204-C1: an empty file observed before is a file,
            // and its disappearance is not this case).
            (Some(_), None) if !self.file_observed() => {}
            (Some(from), Some(out)) if self.take(from, out) => self.latest_found = true,
            // The file is gone after it was observed, output nobody asked
            // for, or output that does not continue what is held.
            _ => self.discontinuous = true,
        }
        self.refresh();
        self.freeze_if_done();
    }

    /// Whether `out` continues what is held; if so, appends it.
    fn take(&mut self, from: u64, out: &Output) -> bool {
        let held = self.received.len() as u64;
        let Some(bytes) = hex_decode(&out.bytes) else {
            return false;
        };
        let len = bytes.len() as u64;
        let exact = out
            .total
            .checked_sub(from)
            .map(|n| n.min(MAX_OUTPUT_BYTES as u64));
        let consistent =
            out.from == from && from <= held && out.total >= held && exact == Some(len);
        if !consistent {
            return false;
        }
        let overlap = (held - from) as usize;
        let start = from as usize;
        // `len` ≥ `overlap`: the file holds at least what the desk does,
        // and the overlap is smaller than a chunk.
        if bytes.get(..overlap) != Some(&self.received[start..]) {
            return false;
        }
        let limit = self.verify.map_or(self.limit, |(n, _, _)| n);
        let room = limit.saturating_sub(self.received.len());
        let new = &bytes[overlap..];
        self.received.extend_from_slice(&new[..new.len().min(room)]);
        self.reported = Some(out.total);
        match self.verify {
            Some((n, sha, capped)) if self.received.len() == n => {
                if sha256(&self.received) != sha {
                    return false;
                }
                self.verify = None;
                self.visible = n;
                self.capped = capped;
            }
            Some(_) => {}
            None => {
                self.visible = self.received.len();
                // At the cap the desk asks for no more, whatever the file
                // holds.
                if self.received.len() >= self.limit {
                    self.capped = true;
                }
            }
        }
        true
    }

    /// Whether an answer ever carried the output file, even empty, or a
    /// checkpoint says the desk received bytes of it before a restart.
    fn file_observed(&self) -> bool {
        self.reported.is_some() || !self.received.is_empty() || self.verify.is_some()
    }

    /// Whether the latest answer to a message that asked for output (one
    /// signed with an offset, [`OutputLog::next_from`]) carried the file,
    /// and it continued what the log holds (review P204-C1). A log that is
    /// capped or discontinuous asks for no more, so its latest such answer
    /// stays the one before.
    pub fn latest_found_file(&self) -> bool {
        self.latest_found && !self.discontinuous
    }

    /// How many bytes the log holds.
    pub fn received_len(&self) -> usize {
        self.received.len()
    }

    /// The output file's size as the host last reported it, in an answer
    /// that continued what the log holds; `None` if no answer carried the
    /// output (the file was absent, or none was asked for).
    pub fn reported_total(&self) -> Option<u64> {
        self.reported
    }

    /// Whether the host reported more output than the log holds while it
    /// may still ask for it: neither discontinuous nor capped.
    pub fn more_reported(&self) -> bool {
        self.next_from().is_some()
            && self
                .reported
                .is_some_and(|t| t > self.received.len() as u64)
    }

    /// The host's answers stopped matching what the log holds.
    pub fn is_discontinuous(&self) -> bool {
        self.discontinuous
    }

    /// The output as it may be shown now (see the module's comment).
    pub fn render(&mut self) -> Shown {
        let text = self.refresh();
        let (_, pending) = self.decoded();
        let end = self.shown_end(&text);
        let mut out = String::with_capacity(end);
        let mut in_run = false;
        // Spans start and end on character boundaries.
        for (i, c) in text[..end].char_indices() {
            if self.is_hidden(i) {
                if !in_run {
                    out.push_str(REDACTED);
                    in_run = true;
                }
            } else {
                in_run = false;
                out.push(c);
            }
        }
        Shown {
            text: self.redactor.redact_patterns(&out),
            withheld_bytes: pending + (text.len() - end),
            discontinuous: self.discontinuous,
            capped: self.capped,
            verifying: self.verify.is_some() && !self.discontinuous,
        }
    }

    /// Drops the log's hold on the redactor's generations, as if they had
    /// been dropped anyway: only the mask can then keep a key hidden.
    #[cfg(test)]
    fn release_generations(&mut self) {
        let empty = Redactor::new(Arc::new(ud_core::clock::SystemClock));
        self.pin = empty.pin();
    }
}

/// `text`, read once (at most `limit` bytes of a file, and a byte more to
/// tell whether it runs past), shown by [`OutputLog`]'s rule (review
/// P202-C8): every saved key's span is found in all of `text`, in source
/// positions, and only then is the text cut. It ends at `limit` (on a
/// character boundary) and, when `text` runs past `limit`, leaves out the
/// last `L − 1` characters before it too (the redactor's holdback: a key
/// that crosses the cut starts there), as [`Shown::withheld_bytes`] says.
/// Each maximal hidden run is one marker, then the key-shaped patterns
/// apply. [`Shown::capped`] says the text ran past `limit`.
pub fn show_prefix(redactor: &Redactor, text: &str, limit: usize) -> Shown {
    let pin = redactor.pin();
    let spans = pin.key_spans(text);
    let capped = text.len() > limit;
    let mut cut = limit.min(text.len());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let end = if capped {
        let before = &text[..cut];
        let chars = before.chars().count();
        let hold = pin.holdback();
        if chars <= hold {
            0
        } else {
            before
                .char_indices()
                .nth(chars - hold)
                .map_or(cut, |(i, _)| i)
        }
    } else {
        cut
    };
    let mut out = String::with_capacity(end);
    let mut pos = 0;
    let mut in_run = false;
    for &(a, b) in &spans {
        if a >= end {
            break;
        }
        if a > pos {
            out.push_str(&text[pos..a]);
            in_run = false;
        }
        if !in_run {
            out.push_str(REDACTED);
            in_run = true;
        }
        pos = pos.max(b.min(end));
    }
    if pos < end {
        out.push_str(&text[pos..end]);
    }
    drop(pin);
    Shown {
        text: redactor.redact_patterns(&out),
        withheld_bytes: cut - end,
        discontinuous: false,
        capped,
        verifying: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ud_core::clock::TestClock;
    use ud_core::redact::{RETIRED_FOR, SecretMatcher};
    use ud_root_proto::message::hex_encode;

    fn feed(log: &mut OutputLog, file: &[u8]) {
        for _ in 0..3 {
            let from = log.next_from();
            let out = from.map(|f| {
                let start = (f as usize).min(file.len());
                let end = file.len().min(start + MAX_OUTPUT_BYTES);
                Output {
                    from: f,
                    bytes: hex_encode(&file[start..end]),
                    total: file.len() as u64,
                }
            });
            log.accept(from, out.as_ref());
        }
    }

    /// The worst case P148-C2 described: a key saved while the log held no
    /// use of its generation (as a save between taking the uses and the
    /// snapshot left it), then retired, and `RETIRED_FOR` elapsed. Here
    /// the log's hold is released outright; the mask alone keeps the key
    /// and the withheld prefix hidden, continuous or frozen.
    #[test]
    fn mask_keeps_keys_hidden_once_their_generation_is_gone() {
        let clock = Arc::new(TestClock::new(
            chrono::DateTime::parse_from_rfc3339("2026-11-02T10:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        ));
        let r = Arc::new(Redactor::new(clock.clone()));
        let key = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";
        let generation = r.add(SecretMatcher::new(key));
        let whole = format!("{}\nfull {key} here\n{}", "a".repeat(300), "b".repeat(600));
        let partial = format!("{}\nprefix {}", "a".repeat(300), &key[..20]);
        let mut logs = Vec::new();
        for (file, stop) in [
            (&whole, false),
            (&whole, true),
            (&partial, false),
            (&partial, true),
        ] {
            let mut log = OutputLog::new(r.clone());
            feed(&mut log, file.as_bytes());
            if stop {
                log.accept(log.next_from(), None);
            }
            let before = log.render();
            assert!(!before.text.contains(&key[..6]));
            log.release_generations();
            logs.push((log, before));
        }
        r.retire(generation);
        clock.advance(RETIRED_FOR + std::time::Duration::from_secs(60));
        assert_eq!(r.holdback(), 0, "the generation is gone");
        for (log, before) in &mut logs {
            let now = log.render();
            assert_eq!(now.text, before.text);
            assert!(!now.text.contains(&key[..6]), "{}", now.text);
        }
    }

    /// Review P204-C1: no file yet is not a file gone. An answer without
    /// the file before any carried it loses nothing; once one carried it,
    /// even empty, or a checkpoint says bytes were received, an answer
    /// without it makes the output discontinuous. The latest answer asked
    /// for output says whether it carried the file.
    #[test]
    fn an_empty_file_observed_then_missing_is_discontinuous() {
        let r = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        let empty = Output {
            from: 0,
            bytes: String::new(),
            total: 0,
        };
        // Not yet there, then there and empty, then gone.
        let mut log = OutputLog::new(r.clone());
        log.accept(Some(0), None);
        assert!(!log.is_discontinuous());
        assert!(!log.latest_found_file());
        assert_eq!(log.reported_total(), None);
        log.accept(Some(0), Some(&empty));
        assert!(!log.is_discontinuous());
        assert!(log.latest_found_file());
        assert_eq!(log.reported_total(), Some(0));
        log.accept(log.next_from(), None);
        assert!(log.is_discontinuous());
        assert!(!log.latest_found_file());
        // A message that asked for no output leaves the latest answer that
        // did as it was.
        let mut log = OutputLog::new(r.clone());
        log.accept(Some(0), Some(&empty));
        log.accept(None, None);
        assert!(log.latest_found_file());
        // After a restart, a checkpoint with bytes: the file existed.
        let mut held = OutputLog::new(r.clone());
        feed(&mut held, b"some output\n");
        let mut log = OutputLog::resume(&held.checkpoint(), r);
        log.accept(Some(0), None);
        assert!(log.is_discontinuous());
    }

    /// A synthetic saved key with characters of two, three and two bytes
    /// in UTF-8 (review P204's note on P202-C8).
    const MB_KEY: &str = "P\u{e4}55w\u{f6}rd-\u{43a}\u{43b}\u{44e}\u{447}-\u{5bc6}\u{94a5}-Zx9Qk";

    /// The key as written, every UTF-8 byte percent-encoded, and every
    /// UTF-16 unit as a JSON `\uXXXX` escape: none holds a `.`.
    fn mb_forms() -> Vec<(&'static str, String)> {
        let percent: String = MB_KEY.bytes().map(|b| format!("%{b:02X}")).collect();
        let json: String = MB_KEY
            .encode_utf16()
            .map(|u| format!("\\u{u:04x}"))
            .collect();
        vec![
            ("raw", MB_KEY.to_owned()),
            ("percent", percent),
            ("json", json),
        ]
    }

    /// What is shown holds nothing but the filler and markers.
    fn only_filler(text: &str) -> bool {
        text.replace(REDACTED, "").chars().all(|c| c == '.')
    }

    fn mb_redactor() -> Arc<Redactor> {
        let r = Arc::new(Redactor::new(Arc::new(ud_core::clock::SystemClock)));
        r.add(SecretMatcher::new(MB_KEY));
        r
    }

    /// Review P204's note on P202-C8, for a text read once and cut
    /// (`show_prefix`): a multibyte key, as written and encoded, crossing
    /// the cut at every byte of its first characters (so the cut falls
    /// inside a multibyte character), never shows a byte of itself; whole
    /// before the cut, it is one marker.
    #[test]
    fn show_prefix_hides_multibyte_and_encoded_keys_across_the_cut() {
        let r = mb_redactor();
        let limit = 4096;
        for (what, form) in mb_forms() {
            for k in (1..=24).chain([form.len() - 1]) {
                let text = format!("{}{form}{}", ".".repeat(limit - k), ".".repeat(64));
                // As the account read gives it: the limit and a byte more,
                // decoded lossily where the read cut a character.
                let read = String::from_utf8_lossy(&text.as_bytes()[..limit + 1]);
                let shown = show_prefix(&r, &read, limit);
                assert!(shown.capped, "{what} {k}");
                assert!(
                    only_filler(&shown.text),
                    "{what} {k}: {}",
                    &shown.text[shown.text.len().saturating_sub(40)..]
                );
                assert!(
                    shown.text.len() + shown.withheld_bytes <= limit,
                    "{what} {k}"
                );
                assert!(shown.text.len() >= limit / 2, "{what} {k}");
            }
            let whole = format!("..{form}..");
            assert_eq!(
                show_prefix(&r, &whole, limit).text,
                format!("..{REDACTED}.."),
                "{what}"
            );
        }
    }

    /// The same for the output log: the key crossing the first chunk's
    /// end (the chunk boundary inside a multibyte character) and the log's
    /// limit.
    #[test]
    fn output_log_hides_multibyte_and_encoded_keys_across_chunks_and_the_cap() {
        let r = mb_redactor();
        for (what, form) in mb_forms() {
            for k in [1, 2, 3, 4, 5, 9, 13, form.len() - 1] {
                // Across the first chunk's end.
                let file = format!(
                    "{}{form}{}",
                    ".".repeat(MAX_OUTPUT_BYTES - k),
                    ".".repeat(1024)
                );
                // The first chunk alone ends inside the key, for some `k`
                // inside one of its characters.
                let mut first = OutputLog::new(r.clone());
                first.accept(
                    Some(0),
                    Some(&Output {
                        from: 0,
                        bytes: hex_encode(&file.as_bytes()[..MAX_OUTPUT_BYTES]),
                        total: file.len() as u64,
                    }),
                );
                let shown = first.render();
                assert!(!shown.discontinuous, "{what} {k}");
                assert!(only_filler(&shown.text), "{what} {k}");
                let mut log = OutputLog::new(r.clone());
                feed(&mut log, file.as_bytes());
                let shown = log.render();
                assert!(!shown.discontinuous && !shown.capped, "{what} {k}");
                assert_eq!(log.received_len(), file.len(), "{what} {k}");
                assert!(only_filler(&shown.text), "{what} {k}");
                assert!(shown.text.contains(REDACTED), "{what} {k}");
                // Across the log's limit.
                let limit = 8192;
                let file = format!("{}{form}{}", ".".repeat(limit - k), ".".repeat(64));
                let mut log = OutputLog::with_limit(r.clone(), limit);
                feed(&mut log, file.as_bytes());
                let shown = log.render();
                assert!(shown.capped, "{what} {k}");
                assert!(only_filler(&shown.text), "{what} {k}");
                assert!(shown.text.len() >= limit / 2, "{what} {k}");
            }
        }
    }
}
