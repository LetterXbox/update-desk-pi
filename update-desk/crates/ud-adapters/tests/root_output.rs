//! unit: a root request's output as the desk receives and shows it
//! (DESIGN 14.4 §2 *Output*; PLAN Task 27 Part B, review P146). A
//! simulated host answers each poll as the wrapper would, from a file it
//! controls; the desk's [`OutputLog`] decides what is shown.

use std::sync::Arc;

use base64::Engine;
use ud_adapters::root_output::{MAX_RECEIVED, OVERLAP, OutputLog};
use ud_core::clock::{SystemClock, TestClock};
use ud_core::redact::{RETIRED_FOR, Redactor, SecretMatcher};
use ud_root_proto::message::hex_encode;
use ud_root_proto::{MAX_OUTPUT_BYTES, Output};

const KEY: &str = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";

fn redactor() -> Arc<Redactor> {
    let r = Arc::new(Redactor::new(Arc::new(SystemClock)));
    r.add(SecretMatcher::new(KEY));
    r
}

/// What the wrapper answers for `from` when its file holds `file`.
fn answer(file: &[u8], from: u64) -> Output {
    let start = (from as usize).min(file.len());
    let end = file.len().min(start + MAX_OUTPUT_BYTES);
    Output {
        from,
        bytes: hex_encode(&file[start..end]),
        total: file.len() as u64,
    }
}

/// One poll of a host whose output file now holds `file`.
fn poll(log: &mut OutputLog, file: &[u8]) {
    let from = log.next_from();
    let out = from.map(|f| answer(file, f));
    log.accept(from, out.as_ref());
}

/// Polls until the desk holds all of `file` (or stops asking).
fn poll_all(log: &mut OutputLog, file: &[u8]) {
    for _ in 0..(file.len() / MAX_OUTPUT_BYTES + 3) {
        poll(log, file);
    }
}

/// Nothing of `form` (in runs of `w` characters) or of the raw key (in
/// runs of 6) shows in `text`.
fn hidden(text: &str, form: &str, w: usize) -> bool {
    let w = w.min(form.len());
    (0..=form.len() - w).all(|i| !text.contains(&form[i..i + w]))
        && (0..=KEY.len() - 6).all(|i| !text.contains(&KEY[i..i + 6]))
}

fn json_unicode(s: &str) -> String {
    s.chars().map(|c| format!("\\u{:04x}", c as u32)).collect()
}

fn percent(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

/// The base64 characters of `enc` (the encoding of `prefix` bytes, the
/// key and `suffix` bytes) that carry any of the key's bits, with the `=`
/// padding that directly follows.
fn base64_span(prefix: usize, enc: &str) -> (usize, usize) {
    let first = prefix * 8 / 6;
    let mut end = ((prefix + KEY.len()) * 8).div_ceil(6);
    end += enc[end..]
        .bytes()
        .take(2)
        .take_while(|&c| c == b'=')
        .count();
    (first, end)
}

/// The key in each form the redactor knows; the run length whose absence
/// shows none of it is visible; and the part of the form that must be
/// redacted, exactly (review P147-C1).
fn forms() -> Vec<(String, String, usize, (usize, usize))> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let url = base64::engine::general_purpose::URL_SAFE;
    let mut out = vec![
        ("raw".to_owned(), KEY.to_owned(), 6, (0, KEY.len())),
        // An even run of backslashes before the key: a cut after the first
        // backslash would flip the parity (review P146-C1). The
        // backslashes themselves show; no run of the key may.
        (
            "even backslashes".to_owned(),
            format!("{}{KEY}", "\\".repeat(6)),
            usize::MAX,
            (6, 6 + KEY.len()),
        ),
        (
            "even backslashes, escaped first character".to_owned(),
            format!("{}{}{}", "\\".repeat(8), json_unicode(&KEY[..1]), &KEY[1..]),
            usize::MAX,
            (8, 8 + 6 + KEY.len() - 1),
        ),
    ];
    let j = json_unicode(KEY);
    out.push(("JSON \\u".to_owned(), j.clone(), 12, (0, j.len())));
    let pc = percent(KEY);
    out.push(("percent".to_owned(), pc.clone(), 9, (0, pc.len())));
    // Every alignment before the key and every tail after it, standard and
    // URL-safe: the boundary characters and padding are part of the span.
    for prefix in ["", "u", "us", "demo:"] {
        for suffix in ["", "~", "~~", "~~~"] {
            for (engine, name) in [(&b64, "base64"), (&url, "url-safe base64")] {
                let enc = engine.encode(format!("{prefix}{KEY}{suffix}"));
                let span = base64_span(prefix.len(), &enc);
                out.push((format!("{name} {prefix:?}+key+{suffix:?}"), enc, 12, span));
            }
        }
    }
    out
}

/// What the whole file must show once redacted: the form's span as one
/// marker, everything else as it is.
fn expected(file: &[u8], at: usize, span: (usize, usize)) -> String {
    let text = std::str::from_utf8(file).unwrap();
    format!("{}[REDACTED]{}", &text[..at + span.0], &text[at + span.1..])
}

fn file_with(form: &str, before: usize) -> Vec<u8> {
    let mut f = format!("{}\nline: ", "a".repeat(before)).into_bytes();
    f.extend_from_slice(form.as_bytes());
    f.extend_from_slice(format!("\n{}\nDone\n", "b".repeat(900)).as_bytes());
    f
}

/// Every form, with an answer ending at every offset inside it: nothing
/// of the key shows, before or after the rest arrives.
#[test]
fn encoded_keys_straddling_answers_at_every_offset() {
    let r = redactor();
    for (name, form, w, span) in forms() {
        let file = file_with(&form, 700);
        let at = file.len() - form.len() - 900 - 7;
        assert_eq!(&file[at..at + form.len()], form.as_bytes());
        let want = expected(&file, at, span);
        // Through the marker and a little after it: no single character
        // carrying the key's bits shows.
        let through = at + span.0 + "[REDACTED]".len() + 5;
        for o in 0..=form.len() {
            let mut log = OutputLog::new(r.clone());
            poll(&mut log, &file[..at + o]);
            let first = log.render();
            assert!(hidden(&first.text, &form, w), "{name} at {o}");
            assert!(
                want.starts_with(&first.text),
                "{name} at {o}: {}",
                first.text
            );
            poll_all(&mut log, &file);
            let shown = log.render();
            assert!(hidden(&shown.text, &form, w), "{name} at {o}");
            assert!(
                want.starts_with(&shown.text),
                "{name} at {o}: {}",
                shown.text
            );
            assert!(shown.text.len() >= through, "{name}: the rest shows");
            assert!(!shown.discontinuous && shown.text.contains("bbbb"));
        }
    }
}

/// Small answers: the file grows by `step` bytes a poll, so answers end
/// at every place in turn, the 64 KiB chunk edge included. Every rendering
/// is a prefix of the exact expected redaction.
#[test]
fn encoded_keys_fetched_in_small_steps_and_across_a_full_chunk() {
    let r = redactor();
    for (name, form, w, span) in forms() {
        for step in [1, 3, 7] {
            let file = file_with(&form, 300);
            let want = expected(&file, file.len() - form.len() - 907, span);
            let mut log = OutputLog::new(r.clone());
            for end in (0..=file.len()).step_by(step).chain([file.len()]) {
                poll(&mut log, &file[..end]);
                let shown = log.render();
                assert!(
                    hidden(&shown.text, &form, w),
                    "{name} step {step} end {end}"
                );
                assert!(
                    want.starts_with(&shown.text),
                    "{name} step {step} end {end}"
                );
            }
            assert!(!log.render().discontinuous);
        }
        // The key across the edge of the wrapper's 64 KiB answer.
        for into in [1, form.len() / 2, form.len() - 1] {
            let file = file_with(&form, MAX_OUTPUT_BYTES - 7 - into);
            let want = expected(&file, MAX_OUTPUT_BYTES - into, span);
            let mut log = OutputLog::new(r.clone());
            poll(&mut log, &file);
            assert_eq!(log.next_from(), Some((MAX_OUTPUT_BYTES - OVERLAP) as u64));
            assert!(want.starts_with(&log.render().text), "{name} edge {into}");
            poll_all(&mut log, &file);
            let shown = log.render();
            assert!(hidden(&shown.text, &form, w), "{name} edge {into}");
            assert!(want.starts_with(&shown.text), "{name} edge {into}");
            assert!(shown.text.contains("bbbb"));
        }
    }
}

/// The action writes a key one byte at a time and the desk polls after
/// every byte; then it stops half-way (cancelled), and the half key stays
/// hidden for good, whatever the host says of the request.
#[test]
fn key_written_byte_by_byte_and_cancelled_mid_key_stays_hidden() {
    let r = redactor();
    for (name, form, w, _) in forms() {
        let file = file_with(&form, 500);
        let at = file.len() - form.len() - 900 - 7;
        let mut log = OutputLog::new(r.clone());
        for end in 0..=at + form.len() {
            poll(&mut log, &file[..end]);
            assert!(hidden(&log.render().text, &form, w), "{name} after {end}");
        }
        let cut = &file[..at + form.len() / 2];
        let mut log = OutputLog::new(r.clone());
        for _ in 0..5 {
            poll(&mut log, cut);
        }
        let shown = log.render();
        assert!(hidden(&shown.text, &form, w), "{name}: {}", shown.text);
        assert!(
            shown.withheld_bytes > 0,
            "the tail is withheld, and says so"
        );
        assert!(shown.text.starts_with("aaaa"));
    }
}

/// The host shrinks, replaces or rewrites the file: the output turns
/// discontinuous and nothing new is shown, ever.
#[test]
fn shrink_replacement_and_rewrite_are_discontinuous() {
    let r = redactor();
    let original = file_with(KEY, 3000);
    let head = &original[..2500];
    let mut changed: Vec<(&str, Vec<u8>)> = vec![("shrink", head[..2000].to_vec())];
    let mut replaced = original.clone();
    replaced[2400..2500].copy_from_slice(&[b'z'; 100]);
    changed.push(("replacement", replaced));
    let mut same_size = head.to_vec();
    same_size[2490] = b'Z';
    changed.push(("same-size rewrite", same_size));
    changed.push(("emptied", Vec::new()));
    for (name, after) in changed {
        let mut log = OutputLog::new(r.clone());
        poll(&mut log, head);
        let before = log.render();
        poll(&mut log, &after);
        let shown = log.render();
        assert!(shown.discontinuous, "{name}");
        assert_eq!(shown.text, before.text, "{name}: nothing new");
        assert_eq!(log.next_from(), None, "{name}: no more asked");
        poll_all(&mut log, &original);
        assert_eq!(log.render().text, before.text, "{name}");
    }
    // A file that disappears is a discontinuity too.
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, head);
    log.accept(log.next_from(), None);
    assert!(log.render().discontinuous);
    // Bytes rewritten before the overlap are never read again: the desk
    // keeps showing what it received.
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, head);
    let before = log.render();
    let mut early = original.clone();
    early[10] = b'Z';
    poll_all(&mut log, &early);
    let shown = log.render();
    assert!(!shown.discontinuous && shown.text.starts_with(&before.text));
    assert!(!shown.text.contains('Z'));
}

#[test]
fn desk_total_is_capped() {
    let r = redactor();
    let file = vec![b'x'; MAX_RECEIVED + 300_000];
    let mut log = OutputLog::new(r.clone());
    for _ in 0..40 {
        poll(&mut log, &file);
    }
    let shown = log.render();
    assert!(shown.capped && !shown.discontinuous);
    assert_eq!(log.next_from(), None);
    assert_eq!(log.checkpoint().received_len, MAX_RECEIVED as u64);
}

/// After a restart, the bytes are received again from 0 and shown only
/// once they match the checkpoint; other bytes show nothing.
#[test]
fn checkpoint_resumes_only_when_the_bytes_match() {
    let r = redactor();
    let file = file_with(KEY, 2000);
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, &file[..1500]);
    let shown = log.render();
    let cp = log.checkpoint();
    assert_eq!(cp.received_len, 1500);

    let mut again = OutputLog::resume(&cp, r.clone());
    assert_eq!(again.next_from(), Some(0));
    assert!(again.render().verifying && again.render().text.is_empty());
    poll(&mut again, &file);
    assert_eq!(again.render().text, shown.text, "the same bytes again");
    poll_all(&mut again, &file);
    assert!(again.render().text.len() > shown.text.len());

    let mut other = file.clone();
    other[100] = b'Q';
    let mut forged = OutputLog::resume(&cp, r.clone());
    poll_all(&mut forged, &other);
    let f = forged.render();
    assert!(f.discontinuous && f.text.is_empty(), "{f:?}");

    let mut gone = cp.clone();
    gone.discontinuous = true;
    let mut log = OutputLog::resume(&gone, r.clone());
    assert_eq!(log.next_from(), None);
    poll_all(&mut log, &file);
    assert!(log.render().text.is_empty());
}

#[test]
fn incomplete_character_at_the_end_is_withheld() {
    let r = Arc::new(Redactor::new(Arc::new(SystemClock)));
    let file = "progress: ключ".as_bytes();
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, &file[..file.len() - 1]);
    let shown = log.render();
    assert_eq!(shown.text, "progress: клю");
    assert_eq!(shown.withheld_bytes, 1);
    poll(&mut log, file);
    assert_eq!(log.render().text, "progress: ключ");
}

/// A key withheld at the end of the output is retired, and its minimum
/// retention runs out (controlled clock): neither a continuous log nor one
/// frozen by a discontinuity shows it, since each still holds the key's
/// generation; once the logs are gone, the generation goes (review
/// P147-C2).
#[test]
fn retired_key_stays_hidden_while_the_output_can_be_shown() {
    let clock = Arc::new(TestClock::new(
        chrono::DateTime::parse_from_rfc3339("2026-11-02T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    ));
    let r = Arc::new(Redactor::new(clock.clone()));
    let generation = r.add(SecretMatcher::new(KEY));
    let file = format!("{}\nkey: {}", "a".repeat(600), &KEY[..20]).into_bytes();
    let mut continuous = OutputLog::new(r.clone());
    poll(&mut continuous, &file);
    let before_continuous = continuous.render();
    let mut stopped = OutputLog::new(r.clone());
    poll(&mut stopped, &file);
    let before_stopped = stopped.render();
    // A missing answer: discontinuous, its display frozen.
    stopped.accept(stopped.next_from(), None);
    assert!(stopped.render().discontinuous);
    r.retire(generation);
    clock.advance(RETIRED_FOR + std::time::Duration::from_secs(60));
    assert!(r.holdback() > 0, "the logs keep the key's generation");
    for (log, before) in [
        (&mut continuous, &before_continuous),
        (&mut stopped, &before_stopped),
    ] {
        let now = log.render();
        assert_eq!(now.text, before.text);
        assert_eq!(now.withheld_bytes, before.withheld_bytes);
        assert!(!now.text.contains(&KEY[..6]));
    }
    drop((continuous, stopped));
    assert_eq!(r.holdback(), 0, "nothing holds it any more");
}

/// After it is frozen, the display can only be masked further: a key
/// saved later hides its text too.
#[test]
fn frozen_output_masks_keys_saved_later() {
    let r = redactor();
    let later = "demo-later-saved-key-0123";
    let file = format!(
        "{}\nfound {later} here\n{}",
        "a".repeat(100),
        "b".repeat(600)
    );
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, file.as_bytes());
    log.accept(log.next_from(), None);
    assert!(log.render().text.contains(later));
    r.add(SecretMatcher::new(later));
    let shown = log.render();
    assert!(!shown.text.contains(later) && shown.text.contains("found [REDACTED] here"));
}

/// Exactly 1 MiB received is capped: the desk asks for no more.
#[test]
fn capped_at_exactly_the_desk_total() {
    let r = redactor();
    let file = vec![b'x'; MAX_RECEIVED];
    let mut log = OutputLog::new(r.clone());
    poll_all(&mut log, &file);
    assert!(log.render().capped);
    assert_eq!(log.next_from(), None);
}

/// A key saved after the display froze, overlapping a marker already
/// shown: the mask is found again over everything received, so the new
/// key is hidden whole, after a discontinuity and after the cap (review
/// P148-C1).
#[test]
fn key_saved_later_across_a_marker_is_hidden_whole() {
    for capped in [false, true] {
        let r = redactor();
        let tail = format!("{KEY}-later-tail");
        let mut file = format!("{}\nfound {tail} more\n", "a".repeat(100)).into_bytes();
        let fill = if capped {
            MAX_RECEIVED - file.len()
        } else {
            900
        };
        file.extend(std::iter::repeat_n(b'b', fill));
        let mut log = OutputLog::new(r.clone());
        poll_all(&mut log, &file);
        if !capped {
            log.accept(log.next_from(), None);
        }
        let first = log.render();
        assert_eq!((first.capped, first.discontinuous), (capped, !capped));
        assert!(first.text.contains("found [REDACTED]-later-tail more"));
        r.add(SecretMatcher::new(&tail));
        let shown = log.render();
        assert!(
            shown.text.contains("found [REDACTED] more"),
            "capped {capped}"
        );
        assert!(!shown.text.contains("later-tail"));
    }
}

/// A key saved later that crosses the frozen end: its visible start is
/// hidden too, since the whole key is in what was received. (Shorter than
/// the saved key, so the holdback, and with it the end, stays put.)
#[test]
fn key_saved_later_across_the_frozen_end_is_hidden() {
    let r = redactor();
    let hold = r.holdback();
    let new = "zq-crossing-key-0001";
    // The display ends `hold` characters before the end: 10 into `new`.
    let file = format!("{}{new}{}", "a".repeat(600), "c".repeat(hold - 10));
    let mut log = OutputLog::new(r.clone());
    poll(&mut log, file.as_bytes());
    log.accept(log.next_from(), None);
    let first = log.render();
    assert!(first.text.ends_with(&new[..10]), "{}", &first.text[590..]);
    r.add(SecretMatcher::new(new));
    assert_eq!(r.holdback(), hold);
    let shown = log.render();
    assert!(
        shown.text.ends_with("a[REDACTED]"),
        "{}",
        &shown.text[590..]
    );
    assert!(!shown.text.contains("zq-"));
}
