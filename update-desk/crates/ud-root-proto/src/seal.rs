//! Sealed replies (DESIGN 14.4 *Every message is signed*: every reply is
//! signed too; review P226-C1).
//!
//! The wrapper's answer comes back through the `update-desk` account's SSH
//! login, which the account itself can change (a shell function in its
//! startup files, say), so a line on standard output proves nothing by
//! itself. Every answer the wrapper gives to a message it has
//! authenticated is therefore sealed, on one line:
//!
//! ```text
//! ud-root-reply/1 <64 lower-case hex digits: the HMAC> <body>
//! ```
//!
//! The body is the canonical JSON ([`crate::canonical`]) of a [`Sealed`]:
//! the message's kind, request id, host id, run id and item id, and the
//! whole [`Answer`]. The HMAC-SHA256 is over `ud-root-reply/1`, a newline
//! and the body's **raw bytes**, under a **reply key** made for that one
//! message: the HMAC-SHA256, under the host's request key, of
//! `ud-root-reply-key/1`, a newline and the message's own HMAC
//! ([`ReplyKey::derive`]).
//!
//! - **Domain separation.** A request's HMAC input begins `ud-root/1\n`,
//!   a reply key's `ud-root-reply-key/1\n` (they differ at the eighth
//!   byte), and a reply's HMAC is computed under a reply key, never under
//!   the request key. So a reply can never be read as a request, nor a
//!   request as a reply.
//! - **Binding and freshness.** A reply key belongs to one signed message:
//!   its kind, ids, verb and arguments, output offset and signing time.
//!   A genuine reply opens only for the message it answered; replayed
//!   against another request, or against another `status` of the same
//!   request, it does not open.
//! - The account sees each message and its HMAC on the way in, but never
//!   the request key, so it can make no reply key and no reply.
//!
//! Refusals the wrapper gives before it has authenticated a message (its
//! size, frame or HMAC, an unreadable key) cannot be bound to one and are
//! written unsealed, as a plain [`Answer`] line. The desk reads no field of
//! a line that does not open.

use serde::{Deserialize, Serialize};

use crate::message::{KeyBytes, Kind, RequestMac, decode_with_mac, hex_encode, parse_hex32};
use crate::reply::Answer;

/// A sealed reply's protocol name.
pub const REPLY_PROTOCOL: &str = "ud-root-reply/1";

/// What a reply key is derived from, before the message's HMAC.
const REPLY_KEY_LABEL: &str = "ud-root-reply-key/1";

/// The key that seals, and opens, the reply to one message. It can neither
/// sign nor verify a message, and opens no other message's reply. Its
/// `Debug` shows nothing of it.
#[derive(Clone)]
pub struct ReplyKey([u8; 32]);

impl ReplyKey {
    /// The reply key of the message whose HMAC is `request_mac`, under the
    /// host's request key `key`; `None` if `key` is not usable.
    pub fn derive(key: &dyn RequestMac, request_mac: &[u8; 32]) -> Option<ReplyKey> {
        key.request_mac(&[REPLY_KEY_LABEL.as_bytes(), b"\n", request_mac])
            .map(ReplyKey)
    }

    fn mac(&self, body: &[u8]) -> [u8; 32] {
        crate::hmac::hmac_sha256(&self.0, &[REPLY_PROTOCOL.as_bytes(), b"\n", body])
    }
}

impl std::fmt::Debug for ReplyKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReplyKey(..)")
    }
}

impl PartialEq for ReplyKey {
    fn eq(&self, other: &ReplyKey) -> bool {
        crate::hmac::equal(&self.0, &other.0)
    }
}

impl Eq for ReplyKey {}

/// A sealed reply's body: the message it answers, and the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    pub kind: Kind,
    pub request_id: String,
    pub host_id: String,
    pub run_id: String,
    pub item_id: String,
    pub answer: Answer,
}

/// Why a line is no reply the desk may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsealed {
    /// Not `ud-root-reply/1 <mac> <body>`: unsealed, or garbled.
    NotSealed,
    /// The HMAC does not match under this message's reply key.
    BadMac,
    /// The body is not a [`Sealed`] (unknown or duplicate fields included).
    BadBody,
    /// The body is not its canonical encoding.
    NotCanonical,
}

/// The sealed line for `s` under `key`, without its newline; `None` if
/// it has no canonical form.
pub fn seal(s: &Sealed, key: &ReplyKey) -> Option<Vec<u8>> {
    let body = crate::canonical::to_vec(s).ok()?;
    let mut out = format!("{REPLY_PROTOCOL} {} ", hex_encode(&key.mac(&body))).into_bytes();
    out.extend_from_slice(&body);
    Some(out)
}

/// The reply in `line` (without its newline), in this order: the frame,
/// the HMAC over the raw body under `key` (constant time), parsing with
/// unknown fields refused, the canonical form. Whether it answers the
/// message the caller sent (kind and ids) is the caller's to check.
pub fn open(line: &[u8], key: &ReplyKey) -> Result<Sealed, Unsealed> {
    let rest = line
        .strip_prefix(REPLY_PROTOCOL.as_bytes())
        .and_then(|r| r.strip_prefix(b" "))
        .ok_or(Unsealed::NotSealed)?;
    if rest.len() < 65 || rest[64] != b' ' {
        return Err(Unsealed::NotSealed);
    }
    let given = parse_hex32(&rest[..64]).ok_or(Unsealed::NotSealed)?;
    let body = &rest[65..];
    if !crate::hmac::equal(&given, &key.mac(body)) {
        return Err(Unsealed::BadMac);
    }
    let s: Sealed = serde_json::from_slice(body).map_err(|_| Unsealed::BadBody)?;
    if crate::canonical::to_vec(&s).ok().as_deref() != Some(body) {
        return Err(Unsealed::NotCanonical);
    }
    Ok(s)
}

/// The line the wrapper writes for `answer` to the message in `frame`
/// under the request key `key`, as [`seal`] makes it; `None` if the frame
/// is not a message under `key`. For the desk's test fakes, which answer
/// as the wrapper does.
pub fn seal_for(frame: &[u8], key: &[u8; 32], answer: &Answer) -> Option<Vec<u8>> {
    let (msg, mac) = decode_with_mac(frame, key).ok()?;
    let reply_key = ReplyKey::derive(&KeyBytes(*key), &mac)?;
    seal(
        &Sealed {
            kind: msg.kind,
            request_id: msg.request_id,
            host_id: msg.host_id,
            run_id: msg.run_id,
            item_id: msg.item_id,
            answer: answer.clone(),
        },
        &reply_key,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Message, encode_with_mac};
    use crate::reply::{Refusal, Refused, Reply, State, WrapperId};
    use crate::{LIFETIME_SECS, PROTOCOL};

    const KEY: [u8; 32] = [7; 32];
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210";

    fn status(id: &str, signed_at: i64) -> Message {
        Message {
            kind: Kind::Status,
            request_id: id.into(),
            host_id: "demo-web".into(),
            run_id: "run-1".into(),
            item_id: "item-1".into(),
            act: None,
            output_from: None,
            nonce: None,
            signed_at,
            expires_at: signed_at + LIFETIME_SECS,
        }
    }

    fn answer(id: &str, state: State) -> Answer {
        Answer {
            wrapper: WrapperId {
                version: "0.1.0".into(),
                sha256: Some("ab".repeat(32)),
            },
            test_hooks: false,
            accounts: None,
            separation: None,
            reply: Some(Reply {
                request_id: id.into(),
                state,
                cancel_requested: false,
                submit_failed: false,
                result: None,
                output: None,
                outcome: None,
                nonce: None,
            }),
            refused: None,
        }
    }

    fn key_of(m: &Message) -> (Vec<u8>, ReplyKey) {
        let (frame, mac) = encode_with_mac(m, &KeyBytes(KEY)).unwrap();
        (frame, ReplyKey::derive(&KeyBytes(KEY), &mac).unwrap())
    }

    #[test]
    fn a_sealed_reply_opens_for_its_message_alone() {
        let m = status(ID, 1_800_000_000);
        let (frame, key) = key_of(&m);
        let line = seal_for(&frame, &KEY, &answer(ID, State::Ended)).unwrap();
        let s = open(&line, &key).unwrap();
        assert_eq!(
            (s.kind, s.request_id.as_str(), s.host_id.as_str()),
            (Kind::Status, ID, "demo-web")
        );
        assert_eq!((s.run_id.as_str(), s.item_id.as_str()), ("run-1", "item-1"));
        assert_eq!(s.answer, answer(ID, State::Ended));
        assert!(line.starts_with(b"ud-root-reply/1 "));
        assert!(!line.contains(&b'\n'));
        // Another request's message, or another `status` of the same
        // request a second later: its reply key does not open this reply.
        for other in [status(OTHER, 1_800_000_000), status(ID, 1_800_000_001)] {
            let (_, k) = key_of(&other);
            assert_eq!(open(&line, &k), Err(Unsealed::BadMac));
        }
        // Under another host's request key.
        let (_, mac) = encode_with_mac(&m, &KeyBytes(KEY)).unwrap();
        let k = ReplyKey::derive(&KeyBytes([8; 32]), &mac).unwrap();
        assert_eq!(open(&line, &k), Err(Unsealed::BadMac));
    }

    /// Astra's route (P226-C1): the body rewritten, the request id and
    /// everything else kept, the HMAC left as it was.
    #[test]
    fn a_rewritten_body_does_not_open() {
        let m = status(ID, 1_800_000_000);
        let (frame, key) = key_of(&m);
        let line = String::from_utf8(seal_for(&frame, &KEY, &answer(ID, State::Running)).unwrap())
            .unwrap();
        for forged in [
            line.replace("\"running\"", "\"ended\""),
            line.replace("\"running\"", "\"cancelled_before_start\""),
            line.replace(&"ab".repeat(32), &"cd".repeat(32)),
            line.replacen("ud-root-reply/1 ", "ud-root-reply/1  ", 1),
        ] {
            assert_ne!(forged, line);
            assert!(open(forged.as_bytes(), &key).is_err(), "{forged}");
        }
        let mut cut = line.clone().into_bytes();
        cut.pop();
        assert!(open(&cut, &key).is_err());
    }

    #[test]
    fn unsealed_lines_and_requests_do_not_open() {
        let m = status(ID, 1_800_000_000);
        let (frame, key) = key_of(&m);
        // The plain answer an older wrapper writes, and a pre-authentication
        // refusal.
        let plain = serde_json::to_vec(&answer(ID, State::Ended)).unwrap();
        assert_eq!(open(&plain, &key), Err(Unsealed::NotSealed));
        let refused = Answer {
            reply: None,
            refused: Some(Refused {
                code: Refusal::BadMac,
                detail: None,
            }),
            ..answer(ID, State::Ended)
        };
        let plain = serde_json::to_vec(&refused).unwrap();
        assert_eq!(open(&plain, &key), Err(Unsealed::NotSealed));
        // A request is no reply, even rewritten into a reply's frame.
        assert_eq!(open(&frame, &key), Err(Unsealed::NotSealed));
        let body = &frame[PROTOCOL.len() + 66..];
        let mac = std::str::from_utf8(&frame[PROTOCOL.len() + 1..PROTOCOL.len() + 65]).unwrap();
        let mut as_reply = format!("{REPLY_PROTOCOL} {mac} ").into_bytes();
        as_reply.extend_from_slice(body);
        assert_eq!(open(&as_reply, &key), Err(Unsealed::BadMac));
        // A reply is no request: its HMAC is not the request key's.
        let line = seal_for(&frame, &KEY, &answer(ID, State::Ended)).unwrap();
        let reply_body = &line[REPLY_PROTOCOL.len() + 66..];
        let reply_mac = &line[REPLY_PROTOCOL.len() + 1..REPLY_PROTOCOL.len() + 65];
        let mut as_request = format!("{PROTOCOL} ").into_bytes();
        as_request.extend_from_slice(reply_mac);
        as_request.push(b'\n');
        as_request.extend_from_slice(reply_body);
        assert_eq!(
            crate::message::decode(&as_request, &KEY),
            Err(Refusal::BadMac)
        );
        // The reply key is not the request key.
        let request_key = ReplyKey(KEY);
        assert_ne!(key, request_key);
        assert_eq!(format!("{key:?}"), "ReplyKey(..)");
    }

    #[test]
    fn a_signed_body_must_be_canonical_and_known() {
        let m = status(ID, 1_800_000_000);
        let (_, key) = key_of(&m);
        let sealed = Sealed {
            kind: Kind::Status,
            request_id: ID.into(),
            host_id: "demo-web".into(),
            run_id: "run-1".into(),
            item_id: "item-1".into(),
            answer: answer(ID, State::Ended),
        };
        let text = String::from_utf8(crate::canonical::to_vec(&sealed).unwrap()).unwrap();
        let line = |body: &str| {
            let mut out = format!(
                "{REPLY_PROTOCOL} {} ",
                hex_encode(&key.mac(body.as_bytes()))
            )
            .into_bytes();
            out.extend_from_slice(body.as_bytes());
            out
        };
        assert_eq!(open(&line(&text), &key), Ok(sealed));
        assert_eq!(
            open(&line(&text.replace(":", ": ")), &key),
            Err(Unsealed::NotCanonical)
        );
        assert_eq!(
            open(&line(&text.replacen('{', r#"{"extra":1,"#, 1)), &key),
            Err(Unsealed::BadBody)
        );
        assert_eq!(open(&line("not json"), &key), Err(Unsealed::BadBody));
    }
}
