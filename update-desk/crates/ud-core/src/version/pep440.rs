use std::str::FromStr;

use super::{Scheme, VersionError, invalid};

pub(super) fn parse(v: &str) -> Result<pep440_rs::Version, VersionError> {
    if v.trim() != v || v.is_empty() {
        return Err(invalid(Scheme::Pep440, v));
    }
    pep440_rs::Version::from_str(v).map_err(|_| invalid(Scheme::Pep440, v))
}
