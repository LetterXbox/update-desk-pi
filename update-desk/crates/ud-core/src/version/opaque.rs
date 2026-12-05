use super::{Scheme, VersionError, invalid};

pub(super) fn validate(v: &str) -> Result<(), VersionError> {
    if v.is_empty() || v.len() > 256 || v.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(invalid(Scheme::Opaque, v));
    }
    Ok(())
}

pub(super) fn validate_digest(v: &str) -> Result<(), VersionError> {
    match v.strip_prefix("sha256:") {
        Some(h) if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {
            Ok(())
        }
        _ => Err(invalid(Scheme::DockerDigest, v)),
    }
}
