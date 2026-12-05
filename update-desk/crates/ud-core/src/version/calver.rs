//! Calendar versions: dot- or dash-separated numeric components, compared
//! numerically. Missing trailing components count as zero.

use std::cmp::Ordering;

use super::{Scheme, VersionError, invalid};

pub(super) fn parse(v: &str) -> Result<Vec<u64>, VersionError> {
    if v.is_empty() {
        return Err(invalid(Scheme::Calver, v));
    }
    v.split(['.', '-'])
        .map(|c| {
            if c.is_empty() || c.len() > 18 || !c.bytes().all(|b| b.is_ascii_digit()) {
                Err(invalid(Scheme::Calver, v))
            } else {
                c.parse().map_err(|_| invalid(Scheme::Calver, v))
            }
        })
        .collect()
}

pub(super) fn compare(a: &[u64], b: &[u64]) -> Ordering {
    let n = a.len().max(b.len());
    (0..n)
        .map(|i| {
            a.get(i)
                .copied()
                .unwrap_or(0)
                .cmp(&b.get(i).copied().unwrap_or(0))
        })
        .find(|o| o.is_ne())
        .unwrap_or(Ordering::Equal)
}
