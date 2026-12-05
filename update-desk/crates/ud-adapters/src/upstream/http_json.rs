//! A JSON document with the version at an RFC 6901 pointer.

use serde_json::Value;
use ud_core::version::Release;

/// The string or number at `pointer`, trimmed; `None` otherwise.
pub(crate) fn read_pointer(body: &[u8], pointer: &str) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let s = match v.pointer(pointer)? {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!s.is_empty() && s.len() <= 256).then_some(s)
}

pub(super) fn parse(body: &[u8], pointer: &str) -> Option<Vec<Release>> {
    read_pointer(body, pointer).map(|v| vec![Release::new(&v)])
}
