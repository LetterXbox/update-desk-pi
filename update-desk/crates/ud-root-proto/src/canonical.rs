//! Canonical JSON for root wrapper messages (DESIGN 14.4 §2): object keys
//! sorted by their UTF-8 bytes, no insignificant whitespace, integers only,
//! strings as `serde_json` writes them (UTF-8, only the escapes JSON
//! requires). A received body must be byte-equal to the canonical form of
//! what it parses to, so one message has exactly one encoding.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

/// Why a value has no canonical form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonicalError {
    Float,
    Serialize,
}

/// The canonical bytes of `v`.
pub fn to_vec<T: Serialize>(v: &T) -> Result<Vec<u8>, CanonicalError> {
    let v = serde_json::to_value(v).map_err(|_| CanonicalError::Serialize)?;
    let mut out = Vec::new();
    write(&mut out, &v)?;
    Ok(out)
}

fn write_str(out: &mut Vec<u8>, s: &str) -> Result<(), CanonicalError> {
    let q = serde_json::to_string(s).map_err(|_| CanonicalError::Serialize)?;
    out.extend_from_slice(q.as_bytes());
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
            // Sorted here, whatever map type `serde_json` was built with.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_sorted_compact_utf8() {
        let v = json!({"b": [1, -2, {"z": null, "a": true}], "a": "é\"\n", "B": 0});
        assert_eq!(
            String::from_utf8(to_vec(&v).unwrap()).unwrap(),
            r#"{"B":0,"a":"é\"\n","b":[1,-2,{"a":true,"z":null}]}"#
        );
    }

    #[test]
    fn floats_refused() {
        assert_eq!(to_vec(&json!({"a": 1.5})), Err(CanonicalError::Float));
    }

    /// Sorting is by UTF-8 bytes: an upper-case key sorts before a
    /// lower-case one, and a longer key after its prefix.
    #[test]
    fn byte_order() {
        let v = json!({"ab": 1, "a": 2, "Z": 3, "é": 4});
        assert_eq!(
            String::from_utf8(to_vec(&v).unwrap()).unwrap(),
            r#"{"Z":3,"a":2,"ab":1,"é":4}"#
        );
    }
}
