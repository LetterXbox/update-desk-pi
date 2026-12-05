//! unit: redaction (DESIGN 9.4; PLAN Task 13). The forms each test looks
//! for are built here independently of the implementation.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use ud_core::clock::TestClock;
use ud_core::redact::{REDACTED, Redactor, SecretMatcher, StreamRedactor};

const KEY: &str = "sk-test-Ab9/x+Yz_Q7~kL2mN4pR";
/// A key with a non-ASCII character and a quote, for the JSON forms.
const KEY2: &str = "zeta\"Ké/9fT2Lmq";

fn t0() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc)
}

fn redactor(keys: &[&str]) -> (Arc<Redactor>, Arc<TestClock>) {
    let clock = Arc::new(TestClock::new(t0()));
    let r = Arc::new(Redactor::new(clock.clone()));
    for k in keys {
        r.add(SecretMatcher::new(k));
    }
    (r, clock)
}

fn json_unicode(s: &str, upper: bool) -> String {
    s.encode_utf16()
        .map(|u| {
            if upper {
                format!("\\u{u:04X}")
            } else {
                format!("\\u{u:04x}")
            }
        })
        .collect()
}

fn percent_all(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

fn b64(bytes: &[u8], url: bool) -> String {
    if url {
        base64::engine::general_purpose::URL_SAFE.encode(bytes)
    } else {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }
}

/// Every complete form a key may appear in, as a test sees it, with the
/// part that must not survive redaction.
fn forms(key: &str) -> Vec<(String, String)> {
    let json = serde_json::to_string(key).unwrap();
    let mut out: Vec<(String, String)> = [
        key.to_owned(),
        json[1..json.len() - 1].to_owned(),
        json[1..json.len() - 1].replace('/', "\\/"),
        json_unicode(key, false),
        json_unicode(key, true),
        percent_all(key),
        percent_all(key).to_lowercase(),
    ]
    .into_iter()
    .map(|f| (f.clone(), f))
    .collect();
    for user in ["", "o:", "ow:"] {
        for url in [false, true] {
            let enc = b64(format!("{user}{key}").as_bytes(), url);
            out.push((enc.clone(), b64_core(&enc).to_owned()));
        }
    }
    out
}

/// The part of a base64 encoding that only the key's bytes determine,
/// minus a margin, so a test can check it is gone.
fn b64_core(enc: &str) -> &str {
    &enc[3..enc.len() - 3]
}

fn assert_clean(out: &str, key: &str, gone: &str) {
    assert!(!out.contains(key), "raw key in {out:?}");
    assert!(!out.contains(gone), "{gone:?} in {out:?}");
    assert!(out.contains(REDACTED), "{out:?}");
}

#[test]
fn redacts_raw_and_json_escaped_unicode_form() {
    let (r, _) = redactor(&[KEY, KEY2]);
    for key in [KEY, KEY2] {
        for upper in [false, true] {
            let u = json_unicode(key, upper);
            let out = r.redact(&format!("{{\"error\":\"bad key {u}\"}}"));
            assert!(!out.contains(&u), "{out}");
            assert!(out.contains(REDACTED), "{out}");
            // Also outside a JSON document (a log line quoting a body).
            let out = r.redact(&format!("upstream said: bad key {u} (400)"));
            assert_eq!(out, format!("upstream said: bad key {REDACTED} (400)"));
        }
        let out = r.redact(&format!("key={key} end"));
        assert_eq!(out, format!("key={REDACTED} end"));
    }
}

/// A JSON body escaping only some characters is caught after unescaping.
#[test]
fn redacts_mixed_json_escapes() {
    let (r, _) = redactor(&[KEY]);
    let mixed = KEY.replacen('-', "\\u002d", 1).replace('/', "\\/");
    let out = r.redact(&format!("{{\"message\":\"rejected {mixed}\"}}"));
    assert!(!out.contains("Ab9") && out.contains(REDACTED), "{out}");
}

#[test]
fn redacts_percent_and_base64_forms() {
    let (r, _) = redactor(&[KEY, KEY2]);
    for key in [KEY, KEY2] {
        for form in [percent_all(key), percent_all(key).to_lowercase()] {
            let out = r.redact(&format!("GET /?q={form}&x=1"));
            assert!(!out.contains(&form), "{out}");
        }
        // Minimal percent-encoding, as a URL query would carry it.
        let minimal: String = key
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let out = r.redact(&format!("next={minimal}"));
        assert!(!out.contains(&minimal), "{out}");
        // Basic authentication: the key after users of every length mod 3,
        // in both alphabets.
        for user in ["", "o", "ow", "owner", "owner1", "admin:x"] {
            for url in [false, true] {
                let enc = b64(format!("{user}:{key}").as_bytes(), url);
                let out = r.redact(&format!("Authorization: Basic {enc}"));
                assert!(!out.contains(b64_core(&enc)), "{user} {out}");
                // Also bare, where the header pattern does not apply.
                let out = r.redact(&format!("credentials {enc} end"));
                assert!(!out.contains(b64_core(&enc)), "{user} {url} {out}");
            }
        }
        for url in [false, true] {
            let enc = b64(key.as_bytes(), url);
            let out = r.redact(&format!("value {enc} end"));
            assert!(!out.contains(b64_core(&enc)), "{out}");
        }
    }
}

#[test]
fn redacts_secret_split_across_chunks() {
    let (r, _) = redactor(&[KEY]);
    let mut s = StreamRedactor::new(r.clone());
    let (a, b) = KEY.split_at(7);
    let mut out = s.push(&format!("hello {a}"));
    out.push_str(&s.push(&format!("{b} world")));
    out.push_str(&s.finish());
    assert_eq!(out, format!("hello {REDACTED} world"));
}

#[test]
fn redacts_every_encoded_form_split_at_every_position() {
    let (r, _) = redactor(&[KEY, KEY2]);
    for key in [KEY, KEY2] {
        for (form, gone) in forms(key) {
            let text = format!("before «{form}» after");
            let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            for &cut in &cuts {
                let mut s = StreamRedactor::new(r.clone());
                let mut out = s.push(&text[..cut]);
                out.push_str(&s.push(&text[cut..]));
                out.push_str(&s.finish());
                assert_clean(&out, key, &gone);
                assert!(
                    out.starts_with("before «") && out.ends_with("» after"),
                    "{out}"
                );
            }
            // One character per chunk.
            let mut s = StreamRedactor::new(r.clone());
            let mut out = String::new();
            for c in text.chars() {
                out.push_str(&s.push(&c.to_string()));
            }
            out.push_str(&s.finish());
            assert_clean(&out, key, &gone);
            let whole = r.redact(&text);
            assert_eq!(out, whole, "stream and whole agree for {form:?}");
        }
    }
}

#[test]
fn holdback_grows_when_key_saved() {
    let (r, _) = redactor(&[]);
    assert_eq!(r.holdback(), 0);
    let mut s = StreamRedactor::new(r.clone());
    // Nothing to hold back yet: text flows through.
    assert_eq!(s.push("abc"), "abc");
    r.add(SecretMatcher::new(KEY));
    // At least every UTF-16 unit of the key as `\uXXXX`.
    assert!(r.holdback() >= 6 * KEY.len() - 1);
    let (a, b) = KEY.split_at(10);
    let first = s.push(&format!(" {a}"));
    assert!(
        !first.contains(a),
        "held back after the key was saved: {first}"
    );
    let rest = format!("{first}{}{}", s.push(b), s.finish());
    // Text had already left the stream when the key was saved, so the
    // stream masks one key length from there (review P29-C1); the space is
    // hidden with the key.
    assert_eq!(rest, REDACTED);
}

#[test]
fn retired_key_redacted_until_keyuse_dropped_and_10min() {
    let (r, clock) = redactor(&[]);
    let old = r.add(SecretMatcher::new(KEY));
    let using = r.key_use(old).unwrap();
    let new = r.add(SecretMatcher::new(KEY2));
    r.retire(old);
    let line = format!("late {KEY}");
    // In use and recent.
    assert!(!r.redact(&line).contains(KEY));
    clock.advance(Duration::from_secs(11 * 60));
    // Still in use after ten minutes.
    assert!(!r.redact(&line).contains(KEY));
    drop(using);
    // No use left and ten minutes passed: dropped.
    assert!(r.redact(&line).contains(KEY));
    // Back to what the current key alone needs.
    let (only, _) = redactor(&[KEY2]);
    assert_eq!(r.holdback(), only.holdback());
    // The current key is unaffected.
    assert!(!r.redact(KEY2).contains("Lmq"));
    let _ = new;

    // Not in use, but retired less than ten minutes ago: still redacted.
    let (r, clock) = redactor(&[]);
    let g = r.add(SecretMatcher::new(KEY));
    r.retire(g);
    clock.advance(Duration::from_secs(9 * 60));
    assert!(!r.redact(KEY).contains(KEY));
    clock.advance(Duration::from_secs(2 * 60));
    assert!(r.redact(KEY).contains(KEY));
}

#[test]
fn key_shaped_patterns() {
    let (r, _) = redactor(&[]);
    for (text, gone) in [
        ("Authorization: Bearer abcdefgh12345678", "abcdefgh12345678"),
        ("auth bearer abcdefgh12345678 ok", "abcdefgh12345678"),
        ("using sk-abcdefghijklmnopqrstu", "abcdefghijklmnopqrstu"),
        ("GET /v1?api_key=s3cr3tvalue&x=1", "s3cr3tvalue"),
        ("GET /v1?token=s3cr3tvalue", "s3cr3tvalue"),
        ("https://user:pa55word@example.com/x", "pa55word"),
    ] {
        let out = r.redact(text);
        assert!(
            !out.contains(gone) && out.contains(REDACTED),
            "{text} -> {out}"
        );
        assert!(r.key_shaped(text), "{text}");
    }
    assert!(!r.key_shaped("plain words, a URL https://example.com/x?page=2"));
}

#[test]
fn contains_secret_for_outbound_prompts() {
    let (r, _) = redactor(&[KEY]);
    assert!(r.contains_secret(&format!("please use {KEY}")));
    assert!(r.contains_secret(&json_unicode(KEY, false)));
    assert!(!r.contains_secret("nothing here"));
}

/// A key spelled with a mixture of escapes, as the review built them.
fn mixed_forms(key: &str) -> Vec<String> {
    let mut first = key.chars();
    let c0 = first.next().unwrap();
    let rest: String = first.collect();
    let pct_mixed: String = key
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            if i % 2 == 0 {
                format!("%{b:02X}")
            } else {
                format!("%{b:02x}")
            }
        })
        .collect();
    vec![
        format!("%{:02x}{rest}", c0 as u32),
        pct_mixed,
        format!("\\u{:04x}{}", c0 as u32, rest.replace('/', "\\/")),
        format!("\\u{:04X}{}", c0 as u32, rest.replace('+', "%2B")),
    ]
}

/// Review P24-C2: mixed encodings outside JSON, and outbound detection.
#[test]
fn redacts_mixed_encodings_anywhere() {
    let key = "ab9/x+Yz_Q7~kL2mN4pR";
    let (r, _) = redactor(&[key]);
    for m in mixed_forms(key) {
        assert!(r.contains_secret(&m), "{m}");
        let out = r.redact(&format!("log: {m} end"));
        assert_eq!(out, format!("log: {REDACTED} end"), "{m}");
    }
}

/// Review P24-C3: JSON object names are checked too.
#[test]
fn redacts_json_object_names() {
    let key = "ab9/x+Yz_Q7~kL2mN4pR";
    let (r, _) = redactor(&[key]);
    let doc = r#"{"ab9\/x+Yz_Q7~kL2mN4pR":"bad key"}"#;
    assert!(r.contains_secret(doc));
    let out = r.redact(doc);
    assert!(!out.contains("Yz_Q7"), "{out}");
}

/// Review P24-C1: a mixed-escaped key in a long JSON document, streamed at
/// every boundary and in one push, agrees with whole-text redaction.
#[test]
fn mixed_json_stream_agrees_with_whole() {
    let key = "ab9/x+Yz_Q7~kL2mN4pR";
    let (r, _) = redactor(&[key]);
    for m in mixed_forms(key) {
        let text = format!(
            "{{\"error\":\"rejected {m}\",\"pad\":\"{}\"}}",
            "p".repeat(1000)
        );
        let whole = r.redact(&text);
        assert!(!whole.contains("Yz_Q7"), "{whole}");
        let mut s = StreamRedactor::new(r.clone());
        let one = format!("{}{}", s.push(&text), s.finish());
        assert_eq!(one, whole);
        for cut in (0..text.len()).filter(|i| text.is_char_boundary(*i)) {
            let mut s = StreamRedactor::new(r.clone());
            let mut out = s.push(&text[..cut]);
            out.push_str(&s.push(&text[cut..]));
            out.push_str(&s.finish());
            assert_eq!(out, whole, "cut {cut}");
        }
    }
}

/// A cut between two backslashes must not change how the rest decodes.
/// The tail length moves the stream's own cut across the escape.
#[test]
fn stream_cut_never_splits_an_escape() {
    let key = "ab9/x+Yz_Q7~kL2mN4pR";
    let (r, _) = redactor(&[key]);
    let rest = &key[1..];
    for prefix in ["", "\\\\", "\\\\\\\\", "%25"] {
        for tail in 80..140 {
            let text = format!("qq{prefix}\\u0061{rest}{}", "t".repeat(tail));
            let whole = r.redact(&text);
            assert!(!whole.contains("Yz_Q7"), "{whole}");
            let mut s = StreamRedactor::new(r.clone());
            let mut out = String::new();
            for c in text.chars() {
                out.push_str(&s.push(&c.to_string()));
            }
            out.push_str(&s.finish());
            assert_eq!(out, whole, "{prefix:?} tail {tail}");
        }
    }
}

/// Review P24-C9: the ten-minute minimum is monotonic time; wall-clock
/// adjustments either way change nothing.
#[test]
fn retirement_uses_monotonic_time() {
    let (r, clock) = redactor(&[]);
    let g = r.add(SecretMatcher::new(KEY));
    r.retire(g);
    clock.set_wall(t0() + chrono::Duration::minutes(30));
    assert!(
        r.contains_secret(KEY),
        "a forward wall jump is not time passing"
    );
    clock.set_wall(t0() - chrono::Duration::days(1));
    assert!(r.contains_secret(KEY));
    clock.advance(Duration::from_secs(10 * 60));
    assert!(!r.contains_secret(KEY));
}

/// Review P24-C11: key-shaped patterns are redacted but are not saved
/// keys.
#[test]
fn patterns_are_not_saved_keys() {
    let (r, _) = redactor(&[KEY]);
    let doc = r#"{"message":"Bearer unrelated12345"}"#;
    assert!(!r.contains_secret(doc));
    assert!(r.redact(doc).contains(REDACTED));
}

fn u_escape_all(s: &str) -> String {
    s.encode_utf16().map(|u| format!("\\u{u:04x}")).collect()
}

/// Review P25-C1: a base64 form written as `\uXXXX` is longer than any
/// encoding of the key itself; streaming one character at a time still
/// agrees with whole-text redaction.
#[test]
fn escaped_base64_stream_agrees() {
    let keys = ["ab9/x+Yz_Q7~kL2mN4pR", KEY2];
    let (r, _) = redactor(&keys);
    for key in keys {
        for user in ["", "o:", "ow:", "owner:"] {
            for url in [false, true] {
                let enc = b64(format!("{user}{key}").as_bytes(), url);
                let text = format!("auth {} done", u_escape_all(&enc));
                let whole = r.redact(&text);
                assert!(whole.contains(REDACTED), "{whole}");
                let mut s = StreamRedactor::new(r.clone());
                let mut out = String::new();
                for c in text.chars() {
                    out.push_str(&s.push(&c.to_string()));
                }
                out.push_str(&s.finish());
                assert_eq!(out, whole, "{user} {url}");
            }
        }
    }
}

/// Review P25-C2: escape-looking text inside a saved key is literal in the
/// encoding that does not decode it.
#[test]
fn literal_escape_sequences_inside_keys() {
    let pct_key = "ab%61/x+Yz_Q7~kL2mN4pR";
    let bs_key = "ab\\u0061/x+Yz_Q7~kL2m";
    let (r, _) = redactor(&[pct_key, bs_key]);
    // JSON keeps `%61` literal; `/` is escaped.
    let doc = r#"{"error":"ab%61\/x+Yz_Q7~kL2mN4pR"}"#;
    let v: serde_json::Value = serde_json::from_str(doc).unwrap();
    assert_eq!(v["error"], pct_key);
    assert!(r.contains_secret(doc));
    assert!(!r.redact(doc).contains("Yz_Q7"));
    // A URL keeps `\` literal; it percent-encodes it.
    let url = "/v1?k=ab%5Cu0061%2Fx%2BYz_Q7~kL2m&x=1";
    assert!(r.contains_secret(url), "{url}");
    // JSON escapes the backslash.
    let doc = serde_json::to_string(&serde_json::json!({ "k": bs_key })).unwrap();
    assert!(r.contains_secret(&doc), "{doc}");
    for text in [doc.as_str(), url] {
        let whole = r.redact(text);
        let mut s = StreamRedactor::new(r.clone());
        let mut out = String::new();
        for c in text.chars() {
            out.push_str(&s.push(&c.to_string()));
        }
        out.push_str(&s.finish());
        assert_eq!(out, whole);
    }
}

/// A small deterministic generator for chunk sizes and encodings.
fn xorshift(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// `text` streamed in chunks: one character each (`every` = 1) or cut
/// before a character with probability 1/`every`.
fn streamed(r: &Arc<Redactor>, text: &str, every: u64, seed: &mut u64) -> String {
    let mut s = StreamRedactor::new(r.clone());
    let mut out = String::new();
    let mut at = 0;
    for (i, _) in text.char_indices() {
        if every == 1 || xorshift(seed).is_multiple_of(every) {
            out.push_str(&s.push(&text[at..i]));
            at = i;
        }
    }
    out.push_str(&s.push(&text[at..]));
    out.push_str(&s.finish());
    out
}

/// Review P26-C1: a run of adjacent matches may end in the prefix of a
/// longer key; the stream must not flush that prefix as a finished match.
#[test]
fn adjacent_matches_never_flush_a_prefix_of_a_longer_key() {
    let tail = "SYNTHETIC_PRIVATE_TAIL";
    let (r, _) = redactor(&["abcdefgh", &format!("abcdefgh{tail}")]);
    let run = "abcdefgh".repeat(r.holdback() / 8 + 2);
    let text = format!("{run}{tail}");
    let whole = r.redact(&text);
    assert_eq!(whole, REDACTED);
    // The review's two pushes.
    let mut s = StreamRedactor::new(r.clone());
    let mut out = s.push(&run);
    out.push_str(&s.push(tail));
    out.push_str(&s.finish());
    assert_eq!(out, whole);
    let mut seed = 0x5eed;
    for every in [1, 3, 17, 101] {
        assert_eq!(streamed(&r, &text, every, &mut seed), whole, "{every}");
    }
}

/// Adjacent matches are one marker in the whole text; a stream flushed
/// between them shows one too.
#[test]
fn adjacent_matches_one_marker_in_streams() {
    let (r, _) = redactor(&["abcdefgh"]);
    let text = format!("{}{}", "abcdefgh".repeat(40), "z".repeat(100));
    let whole = r.redact(&text);
    assert_eq!(whole.matches(REDACTED).count(), 1);
    let mut seed = 7;
    for every in [1, 2, 9, 64] {
        assert_eq!(streamed(&r, &text, every, &mut seed), whole, "{every}");
    }
}

/// Overlapping keys, matched in different views, streamed in random
/// chunks: exactly the whole-text result.
#[test]
fn overlapping_cross_view_matches_stream_exactly() {
    let keys = [
        "abcdefgh",
        "defghijk",
        "%61bcdefg",
        "bcdefg%6",
        "bcdefg\\",
        "\\u0061bc",
        "aaaaaaaa",
        "aaaaaaab",
    ];
    let (r, _) = redactor(&keys);
    let mut seed = 0x184181;
    let encode = |s: &str, mode: u64, seed: &mut u64| -> String {
        s.chars()
            .map(|c| match (mode, xorshift(seed) % 3) {
                (_, 0) => c.to_string(),
                (0, _) | (2, 1) => json_unicode(&c.to_string(), xorshift(seed).is_multiple_of(2)),
                _ => percent_all(&c.to_string()),
            })
            .collect()
    };
    for _ in 0..1500 {
        let mut text = String::new();
        for _ in 0..8 {
            let key = keys[(xorshift(&mut seed) % keys.len() as u64) as usize];
            let mode = xorshift(&mut seed) % 3;
            text.push_str(&encode(key, mode, &mut seed));
            if xorshift(&mut seed).is_multiple_of(2) {
                text.push(' ');
            }
        }
        text.push_str(&"z".repeat(r.holdback() + 12));
        let whole = r.redact(&text);
        let every = [1, 4, 30][(xorshift(&mut seed) % 3) as usize];
        assert_eq!(streamed(&r, &text, every, &mut seed), whole, "{text:?}");
    }
}

/// Review P26-C5: a URL keeps `\u0061` literal, so only the percent-only
/// view finds this key (the mixed view decodes it to `a`).
#[test]
fn percent_only_view_keeps_backslash_escapes_literal() {
    let key = "ab\\u0061/x+Yz_Q7~kL2m";
    let (r, _) = redactor(&[key]);
    let url = r"ab\u0061%2Fx%2BYz_Q7~kL2m";
    assert!(r.contains_secret(url));
    assert_eq!(r.redact(url), REDACTED);
}

/// Keys whose raw and percent-decoded matches overlap end to end, so a run
/// of one forms a single chain (review P27-C1).
const CHAIN_KEYS: [&str; 2] = ["%61bcdefgh", "bcdefgha"];

/// Review P27-C1: a long chain is masked, the stream holds a bounded
/// amount and does bounded work, and for a chain made only of matches the
/// output is still exactly the whole text's.
#[test]
fn long_chains_are_masked_with_bounded_holding() {
    let (r, _) = redactor(&CHAIN_KEYS);
    let hold = r.holdback();
    let longest = hold + 1;
    let text = format!(
        "head {}{} tail",
        "%61bcdefgh".repeat(4000),
        "z".repeat(hold + 100)
    );
    let whole = r.redact(&text);
    assert_eq!(whole.matches(REDACTED).count(), 1);
    for chunk in [1, 7, 64, 1000] {
        let mut s = StreamRedactor::new(r.clone());
        let mut out = String::new();
        let mut at = 0;
        while at < text.len() {
            let next = (at + chunk).min(text.len());
            out.push_str(&s.push(&text[at..next]));
            at = next;
            assert!(
                s.held() <= hold + 4 * longest + longest + 24 + chunk,
                "chunk {chunk}: holds {} at {at}",
                s.held()
            );
        }
        out.push_str(&s.finish());
        assert_eq!(out, whole, "chunk {chunk}");
    }
}

/// The review's chain below the limit: nothing is shown until it ends,
/// and the result is the whole text's.
#[test]
fn short_chains_are_exact() {
    let (r, _) = redactor(&CHAIN_KEYS);
    for count in [1, 5, 20] {
        let text = "%61bcdefgh".repeat(count);
        let mut s = StreamRedactor::new(r.clone());
        let mut out = s.push(&text);
        assert_eq!(out, "");
        out.push_str(&s.finish());
        assert_eq!(out, r.redact(&text));
    }
}

/// With any chain limit, down to none, masking only ever hides more: keys
/// and filler use different characters, and after the markers only filler
/// is left; the filler after the last key is shown in full.
#[test]
fn masking_never_shows_key_text() {
    let keys = [
        "abcdefgh",
        "defghijk",
        "%61bcdefg",
        "bcdefg%6",
        "bcdefg\\",
        "\\u0061bc",
        "aaaaaaaa",
        "aaaaaaab",
        CHAIN_KEYS[0],
        CHAIN_KEYS[1],
    ];
    let (r, _) = redactor(&keys);
    let mut seed = 0x27c1;
    let encode = |s: &str, mode: u64, seed: &mut u64| -> String {
        s.chars()
            .map(|c| match (mode, xorshift(seed) % 3) {
                (_, 0) => c.to_string(),
                (0, _) | (2, 1) => json_unicode(&c.to_string(), xorshift(seed).is_multiple_of(2)),
                _ => percent_all(&c.to_string()),
            })
            .collect()
    };
    let filler = |s: &str| s.chars().all(|c| c == 'Z' || c == ' ');
    let mut used = 0;
    for case in 0..1500 {
        let mut text = String::new();
        for _ in 0..(4 + xorshift(&mut seed) % 40) {
            let key = keys[(xorshift(&mut seed) % keys.len() as u64) as usize];
            let mode = xorshift(&mut seed) % 3;
            text.push_str(&encode(key, mode, &mut seed));
            match xorshift(&mut seed) % 4 {
                0 => text.push(' '),
                1 => text.push('Z'),
                _ => {}
            }
        }
        let tail = "Z".repeat(r.holdback() + 12);
        text.push_str(&tail);
        let whole = r.redact(&text);
        if !filler(&whole.replace(REDACTED, "")) {
            continue; // a key the whole text leaves partly shown
        }
        used += 1;
        let limit = (xorshift(&mut seed) % 64) as usize;
        let mut s = StreamRedactor::with_chain_limit(r.clone(), limit);
        let mut out = String::new();
        let mut at = 0;
        for (i, _) in text.char_indices() {
            if xorshift(&mut seed).is_multiple_of(5) {
                out.push_str(&s.push(&text[at..i]));
                at = i;
            }
        }
        out.push_str(&s.push(&text[at..]));
        out.push_str(&s.finish());
        let shown = out.replace(REDACTED, "");
        assert!(
            filler(&shown),
            "case {case} limit {limit}: {text:?} -> {out:?}"
        );
        assert!(out.ends_with(&tail), "case {case}: {out:?}");
        // Masked text is never shown twice.
        assert!(
            shown.len() <= whole.replace(REDACTED, "").len(),
            "case {case} limit {limit}: {text:?} -> {out:?}"
        );
    }
    assert!(used > 800, "{used}");
}

/// Review P27: overlapping occurrences of two keys are both redacted; the
/// second key's tail is not left showing.
#[test]
fn overlapping_occurrences_are_all_redacted() {
    let (r, _) = redactor(&["abcdefgh", "efghijkl"]);
    assert_eq!(r.redact("x abcdefghijkl y"), format!("x {REDACTED} y"));
    // Two keys ending at the same place: the longer one decides.
    let (r, _) = redactor(&["aaaaaaaa", "Xaaaaaaaa"]);
    assert_eq!(r.redact("_Xaaaaaaaa_"), format!("_{REDACTED}_"));
    // A key overlapping itself.
    let (r, _) = redactor(&["abababab"]);
    assert_eq!(r.redact("ababababab!"), format!("{REDACTED}!"));
}

/// A stream that ends while masking shows nothing of the held context; for
/// a chain of matches only, the result is the whole text's.
#[test]
fn stream_finishing_while_masked_is_exact_for_match_chains() {
    let (r, _) = redactor(&CHAIN_KEYS);
    let text = format!("head {}Z Z", "%61bcdefgh".repeat(400));
    let whole = r.redact(&text);
    assert_eq!(whole, format!("head {REDACTED}Z Z"));
    for chunk in [3, 50, 700] {
        let mut s = StreamRedactor::new(r.clone());
        let mut out = String::new();
        let body = &text[..text.len() - 3];
        for piece in body.as_bytes().chunks(chunk) {
            out.push_str(&s.push(std::str::from_utf8(piece).unwrap()));
        }
        out.push_str(&s.push("Z Z"));
        out.push_str(&s.finish());
        assert_eq!(out, whole, "chunk {chunk}");
    }
}

/// Escapes touching matches end to end do not join them into a chain: no
/// masking, and the stream is exact under a small limit.
#[test]
fn touching_escapes_do_not_form_chains() {
    let (r, _) = redactor(&["abcdefgh"]);
    let text = format!(
        "{}{}",
        "abcdefgh%41".repeat(200),
        "z".repeat(r.holdback() + 5)
    );
    let whole = r.redact(&text);
    assert_eq!(whole.matches("%41").count(), 200);
    let mut seed = 11;
    for every in [1, 3, 40] {
        let mut s = StreamRedactor::with_chain_limit(r.clone(), 16);
        let mut out = String::new();
        let mut at = 0;
        for (i, _) in text.char_indices() {
            if every == 1 || xorshift(&mut seed).is_multiple_of(every) {
                out.push_str(&s.push(&text[at..i]));
                at = i;
            }
        }
        out.push_str(&s.push(&text[at..]));
        out.push_str(&s.finish());
        assert_eq!(out, whole, "{every}");
    }
}

/// Review P28-C1: a key saved while a stream is masking may have begun in
/// text the stream already dropped; its tail is not shown, whether the
/// stream ends at once or leaves masking first.
#[test]
fn key_added_while_masking_stays_hidden() {
    let tail = "SYNTHETIC_PRIVATE_TAIL";
    for (finish_directly, chunk) in [(true, 1000), (false, 1000), (false, 1), (false, 5)] {
        let (r, _) = redactor(&CHAIN_KEYS);
        let prefix = "%61bcdefgh".repeat(200);
        let mut s = StreamRedactor::new(r.clone());
        let mut out = s.push(&prefix);
        assert_eq!(out, REDACTED);
        r.add(SecretMatcher::new(&format!(
            "{}{tail}",
            "%61bcdefgh".repeat(30)
        )));
        // Filler between more of the chain and the tail makes the stream
        // re-trim its context before the tail arrives.
        let suffix = if finish_directly {
            tail.to_owned()
        } else {
            format!(
                "{}{tail}{}",
                "%61bcdefgh".repeat(3),
                "Z".repeat(r.holdback() + 50)
            )
        };
        for piece in suffix.as_bytes().chunks(chunk) {
            out.push_str(&s.push(std::str::from_utf8(piece).unwrap()));
        }
        out.push_str(&s.finish());
        // The mask fails closed: it may hide some filler too, never key
        // text.
        let whole = r.redact(&format!("{prefix}{suffix}"));
        let shown = out.replace(REDACTED, "");
        assert!(
            shown.chars().all(|c| c == 'Z'),
            "{finish_directly} {chunk}: {out:?}"
        );
        assert!(shown.len() <= whole.replace(REDACTED, "").len());
        assert!(out.starts_with(REDACTED));
    }
}

/// Review P28-C3: leaving masking must not split an escape (`\\` here),
/// which would pair the following backslashes differently and expose an
/// encoded key; with a zero limit and with the default one.
#[test]
fn masking_exit_keeps_escape_alignment() {
    let source = r"\u0061bcdefg\\\u0061bcdefgh";
    let cases: [(&[&str], String, Option<usize>); 2] = [
        (&[r"\u0061bcdefg\", "abcdefgh"], String::new(), Some(0)),
        (
            &[
                "%61bcdefgh",
                "bcdefgha",
                r"bcdefgh\u0061bcdefg\",
                "abcdefgh",
            ],
            "%61bcdefgh".repeat(200),
            None,
        ),
    ];
    for (keys, head, limit) in cases {
        let (r, _) = redactor(keys);
        let text = format!(
            "{head}{source}{}",
            "Z".repeat(r.holdback() + 8 - source.len())
        );
        for finish_directly in [true, false] {
            let mut s = match limit {
                Some(l) => StreamRedactor::with_chain_limit(r.clone(), l),
                None => StreamRedactor::new(r.clone()),
            };
            let mut out = s.push(&text);
            assert_eq!(out, REDACTED);
            let more = if finish_directly {
                String::new()
            } else {
                "Z".repeat(100)
            };
            out.push_str(&s.push(&more));
            out.push_str(&s.finish());
            let shown = out.replace(REDACTED, "");
            assert!(
                shown.chars().all(|c| c == 'Z'),
                "{limit:?} {finish_directly}: {out:?}"
            );
        }
    }
}

/// Retiring the longest key while masking shrinks `L`; the stream still
/// agrees with the whole text.
#[test]
fn key_retired_while_masking() {
    let (r, clock) = redactor(&["aaaaaaaa"]);
    let large = r.add(SecretMatcher::new(&"Q".repeat(100)));
    let prefix = "a".repeat(10_000);
    let mut s = StreamRedactor::new(r.clone());
    let mut out = s.push(&prefix);
    assert_eq!(out, REDACTED);
    r.retire(large);
    clock.advance(Duration::from_secs(601));
    let tail = format!("{}Z", "a".repeat(100));
    out.push_str(&s.push(&tail));
    out.push_str(&s.finish());
    assert_eq!(out, r.redact(&format!("{prefix}{tail}")));
}

/// Many generations of one key and many nested keys over a long run: the
/// result is right and the stream holds a bounded amount.
#[test]
fn many_overlapping_keys_stay_bounded() {
    let mut keys: Vec<String> = (8..=128).map(|n| "a".repeat(n)).collect();
    keys.extend(std::iter::repeat_n("aaaaaaaa".to_owned(), 64));
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let (r, _) = redactor(&refs);
    let text = format!("{}Z", "a".repeat(20_000));
    let mut s = StreamRedactor::new(r.clone());
    let mut out = String::new();
    let mut max_held = 0;
    for piece in text.as_bytes().chunks(512) {
        out.push_str(&s.push(std::str::from_utf8(piece).unwrap()));
        max_held = max_held.max(s.held());
    }
    out.push_str(&s.finish());
    assert_eq!(out, format!("{REDACTED}Z"));
    assert!(max_held < 6 * (r.holdback() + 1) + 512, "{max_held}");
}

/// Review P29-C1: a key saved after a stream flushed a redacted run (no
/// masking) may have begun in that run; its tail is not shown, whether the
/// stream ends at once, flushes filler, starts masking afterwards or had
/// the tail buffered already.
#[test]
fn key_added_after_a_redacted_flush_stays_hidden() {
    let tail = "SYNTHETIC_PRIVATE_TAIL";
    for mode in ["finish", "flush", "masking", "buffered"] {
        let (r, _) = redactor(&["abcdefgh"]);
        let prefix = "abcdefgh".repeat(200);
        let mut s = StreamRedactor::new(r.clone());
        let mut out = s.push(&prefix);
        assert_eq!(out, REDACTED);
        if mode == "buffered" {
            out.push_str(&s.push(tail));
        }
        r.add(SecretMatcher::new(&format!(
            "{}{tail}",
            "abcdefgh".repeat(30)
        )));
        let suffix = match mode {
            "flush" => format!("{tail}{}", "Z".repeat(r.holdback() + 50)),
            "masking" => {
                r.add(SecretMatcher::new("efghabcd"));
                format!("{tail}{}", "abcdefgh".repeat(4000))
            }
            "buffered" => String::new(),
            _ => tail.to_owned(),
        };
        out.push_str(&s.push(&suffix));
        out.push_str(&s.finish());
        let shown = out.replace(REDACTED, "");
        assert!(shown.chars().all(|c| c == 'Z'), "{mode}: {out:?}");
    }
}

/// Review P29-C3: a mask end inside an unescaped multi-byte character is
/// rounded to a character boundary, leaving masking and at a masked finish.
#[test]
fn mask_ends_round_to_character_boundaries() {
    for n in 30..36 {
        for direct in [true, false] {
            for filler in ["界", "😀"] {
                let (r, _) = redactor(&["aaaaaaaa"]);
                let prefix = "a".repeat(2000);
                let mut s = StreamRedactor::new(r.clone());
                let mut out = s.push(&prefix);
                assert_eq!(out, REDACTED);
                r.add(SecretMatcher::new(&format!(
                    "{}{}",
                    "a".repeat(n),
                    "SYNTHETIC_PRIVATE_TAIL"
                )));
                let count = if direct {
                    r.holdback() / 2
                } else {
                    r.holdback() + 500
                };
                let suffix = format!("SYNTHETIC_PRIVATE_TAIL{}", filler.repeat(count));
                out.push_str(&s.push(&suffix));
                out.push_str(&s.finish());
                let shown = out.replace(REDACTED, "");
                assert!(
                    shown.chars().all(|c| filler.contains(c)),
                    "{n} {direct} {filler}"
                );
            }
        }
    }
}

/// Several keys saved while masking, with multi-byte filler and small
/// chunks.
#[test]
fn several_keys_added_while_masking() {
    for chunk in [1, 5, 1000] {
        for filler in ["Z", "界", "😀"] {
            let (r, _) = redactor(&CHAIN_KEYS);
            let prefix = "%61bcdefgh".repeat(200);
            let mut s = StreamRedactor::new(r.clone());
            let mut out = s.push(&prefix);
            assert_eq!(out, REDACTED);
            for n in [30, 40] {
                r.add(SecretMatcher::new(&format!(
                    "{}SYNTHETIC_PRIVATE_TAIL",
                    "%61bcdefgh".repeat(n)
                )));
            }
            let suffix = format!("SYNTHETIC_PRIVATE_TAIL{}", filler.repeat(r.holdback() + 50));
            let chars: Vec<char> = suffix.chars().collect();
            for c in chars.chunks(chunk) {
                out.push_str(&s.push(&c.iter().collect::<String>()));
            }
            out.push_str(&s.finish());
            let shown = out.replace(REDACTED, "");
            assert!(
                shown.chars().all(|c| filler.contains(c)),
                "{chunk} {filler}"
            );
        }
    }
}

/// Review P30-C1: a key saved just before `finish`, with no push between,
/// is noticed by `finish` itself; after redacted output it adds no marker,
/// after plain output it adds one.
#[test]
fn key_added_just_before_finish() {
    let tail = "SYNTHETIC_PRIVATE_TAIL";
    // The stream's output so far ends in a marker.
    let (r, _) = redactor(&["abcdefgh"]);
    let mut s = StreamRedactor::new(r.clone());
    let mut out = s.push(&"abcdefgh".repeat(200));
    out.push_str(&s.push(tail));
    assert_eq!(out, REDACTED);
    r.add(SecretMatcher::new(&format!(
        "{}{tail}",
        "abcdefgh".repeat(30)
    )));
    out.push_str(&s.finish());
    assert_eq!(out, REDACTED);
    // The stream's output so far ends in plain text.
    let (r, _) = redactor(&["abcdefgh"]);
    let mut s = StreamRedactor::new(r.clone());
    let filler = "Z".repeat(r.holdback() + 20);
    let mut out = s.push(&filler);
    out.push_str(&s.push(tail));
    assert!(!out.is_empty() && out.chars().all(|c| c == 'Z'), "{out:?}");
    r.add(SecretMatcher::new(&format!("ZZZZZZZZ{tail}")));
    out.push_str(&s.finish());
    assert!(out.ends_with(REDACTED), "{out:?}");
    assert!(!out.contains("SYNTHETIC"), "{out:?}");
}

/// Saved keys only: key-shaped text the owner wrote stays.
#[test]
fn redact_keys_leaves_patterns() {
    let (r, _) = redactor(&[KEY]);
    let text = format!("ssh://deploy@host Bearer abcdefghijkl {KEY}");
    assert_eq!(
        r.redact_keys(&text),
        format!("ssh://deploy@host Bearer abcdefghijkl {REDACTED}")
    );
    assert!(!r.redact(&text).contains("deploy@"));
}

// --- PLAN Task 27 Part B, review P147-C1: base64 boundary characters ---

/// The base64 characters that carry any bit of `key` in `enc`, the encoding
/// of `prefix ++ key ++ suffix`, as a char range, with the `=` padding that
/// directly follows when there is no suffix data in between.
fn key_chars(prefix: usize, key: usize, enc: &str) -> (usize, usize) {
    let first = prefix * 8 / 6;
    let mut end = ((prefix + key) * 8).div_ceil(6);
    end += enc[end..]
        .bytes()
        .take(2)
        .take_while(|&c| c == b'=')
        .count();
    (first, end)
}

/// Every alignment (0, 1 or 2 bytes before the key) and every tail (padding
/// or 1 to 3 bytes after it), standard and URL-safe: exactly the characters
/// that carry the key's bits, boundary characters and padding included,
/// become one marker, and everything else shows.
#[test]
fn base64_forms_hide_their_boundary_characters_and_padding() {
    const KEY32: &str = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";
    for key in [KEY32, &KEY32[..31], &KEY32[..30]] {
        let (r, _) = redactor(&[key]);
        for prefix in ["", "u", "us", "user:", "demo-x"] {
            for suffix in ["", "~", "~~", "~~~"] {
                let input = format!("{prefix}{key}{suffix}");
                for engine in [
                    base64::engine::general_purpose::STANDARD,
                    base64::engine::general_purpose::URL_SAFE,
                ] {
                    let enc = engine.encode(&input);
                    let (a, b) = key_chars(prefix.len(), key.len(), &enc);
                    let text = format!("<<{enc}>> after");
                    let want = format!("<<{}{REDACTED}{}>> after", &enc[..a], &enc[b..]);
                    assert_eq!(
                        r.redact(&text),
                        want,
                        "key {} prefix {prefix:?} suffix {suffix:?}",
                        key.len()
                    );
                    // A stream gives the same, pushed in small pieces.
                    let mut st = StreamRedactor::new(r.clone());
                    let mut out = String::new();
                    for piece in text.as_bytes().chunks(5) {
                        out.push_str(&st.push(std::str::from_utf8(piece).unwrap()));
                    }
                    out.push_str(&st.finish());
                    assert_eq!(out, want, "stream, prefix {prefix:?} suffix {suffix:?}");
                }
            }
        }
    }
}

/// The character before a form, as written, is a multi-byte one (where
/// the mixed base64 character would be): the marker starts on its
/// boundary, not inside it.
#[test]
fn base64_reach_stops_at_character_boundaries() {
    let key = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";
    let (r, _) = redactor(&[key]);
    let enc = base64::engine::general_purpose::STANDARD.encode(format!("u{key}"));
    let text = format!("{}é{}", &enc[..1], &enc[2..]);
    assert_eq!(r.redact(&text), format!("{}{REDACTED}", &enc[..1]));
}

// --- PLAN Task 27 Part B, review P148: spans, pins, flushing streams ---

/// `key_spans` reports exactly what `redact_keys` hides.
#[test]
fn key_spans_are_what_redact_keys_hides() {
    let key = "Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ";
    let (r, _) = redactor(&[key, "second-saved-key"]);
    let b64 = base64::engine::general_purpose::STANDARD.encode(format!("us{key}~"));
    for text in [
        format!("plain {key} and second-saved-key"),
        format!("json \"{}\" end", json_unicode(key, false)),
        format!("b64 <{b64}> é"),
        format!("{key}{key}second-saved-key"),
        "nothing here".to_owned(),
    ] {
        let mut built = String::new();
        let mut at = 0;
        for (a, b) in r.key_spans(&text) {
            assert!(text.is_char_boundary(a) && text.is_char_boundary(b));
            built.push_str(&text[at..a]);
            built.push_str(REDACTED);
            at = b;
        }
        built.push_str(&text[at..]);
        assert_eq!(built, r.redact_keys(&text), "{text}");
    }
}

/// A pin decides with the generations it was taken with, and keeps them
/// while held, retired or not.
#[test]
fn pin_decides_with_and_holds_its_generations() {
    let (r, clock) = redactor(&[]);
    let first = r.add(SecretMatcher::new("first-saved-key-0001"));
    let pin = r.pin();
    r.add(SecretMatcher::new("second-saved-key-0002"));
    let text = "a first-saved-key-0001 b second-saved-key-0002 c";
    assert_eq!(pin.key_spans(text).len(), 1, "the pin predates the second");
    assert_eq!(r.key_spans(text).len(), 2);
    r.retire(first);
    clock.advance(ud_core::redact::RETIRED_FOR + Duration::from_secs(60));
    assert!(
        r.contains_secret("first-saved-key-0001"),
        "the pin keeps it"
    );
    drop(pin);
    assert!(!r.contains_secret("first-saved-key-0001"));
}

/// Streams in 5-byte pieces with enough text around the base64 form to
/// flush before the end, its boundary characters and padding written as
/// JSON escapes too: every emitted prefix is a prefix of the exact
/// expected text (review P148 note).
#[test]
fn base64_streams_flush_exact_prefixes() {
    let key = &"Kq7vT2mX9pL4sR8wZ1nB6yH3cF5gJ0dQ"[..31];
    let (r, _) = redactor(&[key]);
    let esc = |c: char| format!("\\u{:04x}", c as u32);
    let enc = base64::engine::general_purpose::STANDARD.encode(format!("u{key}"));
    let e: Vec<char> = enc.chars().collect();
    assert_eq!((e.len(), e[43]), (44, '='));
    let plain = enc.clone();
    let escaped = format!(
        "{}{}{}{}{}",
        e[0],
        esc(e[1]),
        e[2..42].iter().collect::<String>(),
        esc(e[42]),
        esc(e[43])
    );
    let before = "x".repeat(r.holdback() + 50);
    let after = "y".repeat(r.holdback() + 50);
    for form in [plain, escaped] {
        let text = format!("{before} {form} {after}");
        let want = format!("{before} {}{REDACTED} {after}", e[0]);
        let mut st = StreamRedactor::new(r.clone());
        let mut out = String::new();
        let mut flushed_early = 0;
        for piece in text.as_bytes().chunks(5) {
            let got = st.push(std::str::from_utf8(piece).unwrap());
            flushed_early += got.len();
            out.push_str(&got);
            assert!(want.starts_with(&out), "{out}");
        }
        assert!(flushed_early > before.len(), "pushes flushed past the form");
        out.push_str(&st.finish());
        assert_eq!(out, want);
    }
}
