//! Canonical JSON for snapshot hashes (DESIGN 4.4): object keys sorted by
//! their UTF-8 bytes, no insignificant whitespace, integers only, and every
//! string (keys included) in Unicode NFC.
//!
//! Strings that are not NFC are **refused**, not normalized: normalizing
//! would let two byte-different argv values hash the same, and the
//! executor's "recompute and refuse on mismatch" check would then miss a
//! substitution.

use std::collections::BTreeMap;

use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanonicalError {
    #[error("a string is not in Unicode NFC: {0:?}")]
    NotNfc(String),
    #[error("non-integer numbers are not allowed")]
    Float,
    #[error("the value could not be serialized: {0}")]
    Serialize(String),
}

fn check_nfc(s: &str) -> Result<(), CanonicalError> {
    if icu_normalizer::ComposingNormalizerBorrowed::new_nfc().is_normalized(s) {
        Ok(())
    } else {
        Err(CanonicalError::NotNfc(s.to_owned()))
    }
}

fn write_str(out: &mut Vec<u8>, s: &str) -> Result<(), CanonicalError> {
    check_nfc(s)?;
    let quoted = serde_json::to_string(s).map_err(|e| CanonicalError::Serialize(e.to_string()))?;
    out.extend_from_slice(quoted.as_bytes());
    Ok(())
}

fn write(out: &mut Vec<u8>, v: &Value) -> Result<(), CanonicalError> {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.extend_from_slice(i.to_string().as_bytes());
            } else if let Some(u) = n.as_u64() {
                out.extend_from_slice(u.to_string().as_bytes());
            } else {
                return Err(CanonicalError::Float);
            }
        }
        Value::String(s) => write_str(out, s)?,
        Value::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write(out, x)?;
            }
            out.push(b']');
        }
        Value::Object(o) => {
            let sorted: BTreeMap<&str, &Value> = o.iter().map(|(k, v)| (k.as_str(), v)).collect();
            out.push(b'{');
            for (i, (k, x)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_str(out, k)?;
                out.push(b':');
                write(out, x)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// The canonical bytes of `v`.
pub fn canonical_json(v: &Value) -> Result<Vec<u8>, CanonicalError> {
    let mut out = Vec::new();
    write(&mut out, v)?;
    Ok(out)
}

/// The SHA-256 of a value's canonical JSON.
pub fn canonical_sha256<T: serde::Serialize>(v: &T) -> Result<[u8; 32], CanonicalError> {
    let value = serde_json::to_value(v).map_err(|e| CanonicalError::Serialize(e.to_string()))?;
    Ok(Sha256::digest(canonical_json(&value)?).into())
}

/// Lower-case hex of a digest.
pub fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}
