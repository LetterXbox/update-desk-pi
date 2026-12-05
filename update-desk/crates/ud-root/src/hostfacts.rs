//! `host-facts` (PLAN Task 33 Batch 2; DESIGN 15.2.8 step 5): the host's
//! facts for the incident record's host part, which a failed update saves
//! before it restores. Only reads: three small files, the free space of two
//! file systems, and `dpkg --audit` through the fixed program. Each fact is
//! bounded and is `None` where it cannot be read; the verb itself never
//! fails for one fact.

use std::io::Read;
use std::time::Duration;

use ud_root_proto::{FactFailure, FactText, HostFacts, MAX_HOST_FACT_BYTES, Outcome};

/// How long `dpkg --audit` may take (**designer's call**: DESIGN 15.2.8's
/// 20 seconds per source).
const AUDIT_TIME: Duration = Duration::from_secs(20);

const OS_RELEASE: &str = "/etc/os-release";
const KERNEL: &str = "/proc/sys/kernel/osrelease";
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";

/// `bytes` as text within [`MAX_HOST_FACT_BYTES`], cut at a character
/// boundary; `more`: the source had more.
pub(crate) fn bounded(bytes: &[u8], more: bool) -> FactText {
    let text = String::from_utf8_lossy(bytes);
    let mut end = text.len().min(MAX_HOST_FACT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    FactText {
        cut: more || end < text.len(),
        text: text[..end].to_owned(),
    }
}

/// At most [`MAX_HOST_FACT_BYTES`] of `path`, and whether it had more;
/// else why not (review P320-C7).
fn read_text(path: &str) -> Result<FactText, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{path} cannot be opened ({e})"))?;
    let mut v = Vec::new();
    f.take(MAX_HOST_FACT_BYTES as u64 + 1)
        .read_to_end(&mut v)
        .map_err(|e| format!("{path} cannot be read ({e})"))?;
    let more = v.len() > MAX_HOST_FACT_BYTES;
    v.truncate(MAX_HOST_FACT_BYTES);
    Ok(bounded(&v, more))
}

/// One short line: a kernel release or a boot id.
fn read_line(path: &str) -> Result<String, String> {
    let t = read_text(path)?;
    let line = t.text.trim();
    if t.cut || line.is_empty() || line.len() > 256 || line.chars().any(char::is_control) {
        return Err(format!("{path} does not hold one short line"));
    }
    Ok(line.to_owned())
}

fn free_bytes(path: &str) -> Result<u64, String> {
    let s = rustix::fs::statvfs(path).map_err(|e| format!("statvfs {path} failed ({e})"))?;
    s.f_bavail
        .checked_mul(s.f_frsize)
        .ok_or_else(|| format!("the free space of {path} overflows"))
}

fn audit() -> Result<FactText, String> {
    crate::apt::trusted_dpkg().map_err(|_| "dpkg is not the trusted program".to_owned())?;
    let (status, out) =
        crate::units::run::stream(crate::apt::DPKG, &["--audit".to_owned()], AUDIT_TIME, |o| {
            let mut v = Vec::new();
            o.take(MAX_HOST_FACT_BYTES as u64 + 1)
                .read_to_end(&mut v)
                .map(|_| v)
        })
        .map_err(|e| format!("dpkg --audit did not finish ({e:?})"))?;
    let mut v = out.map_err(|_| "dpkg --audit's report cannot be read".to_owned())?;
    // `dpkg --audit` exits 0 with an empty report, and 1 with findings.
    if !(status.success() || status.code() == Some(1)) {
        return Err(format!("dpkg --audit failed ({status})"));
    }
    let more = v.len() > MAX_HOST_FACT_BYTES;
    v.truncate(MAX_HOST_FACT_BYTES);
    Ok(bounded(&v, more))
}

/// `r`'s value; its failure is added to `failed` under `fact` (review
/// P320-C7).
fn keep<T>(fact: &str, r: Result<T, String>, failed: &mut Vec<FactFailure>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(mut reason) => {
            let mut end = reason.len().min(256);
            while !reason.is_char_boundary(end) {
                end -= 1;
            }
            reason.truncate(end);
            failed.push(FactFailure {
                fact: fact.to_owned(),
                reason,
            });
            None
        }
    }
}

/// Runs the reads; the outcome.
pub(crate) fn read() -> Outcome {
    let mut o = crate::step::outcome("host-facts");
    let mut failed = Vec::new();
    o.host = Some(HostFacts {
        os_release: keep("os_release", read_text(OS_RELEASE), &mut failed),
        kernel: keep("kernel", read_line(KERNEL), &mut failed),
        boot_id: keep("boot_id", read_line(BOOT_ID), &mut failed),
        root_free_bytes: keep("root_free_bytes", free_bytes("/"), &mut failed),
        var_free_bytes: keep("var_free_bytes", free_bytes("/var"), &mut failed),
        dpkg_audit: keep("dpkg_audit", audit(), &mut failed),
        failed,
    });
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review P320-C7: a fact that cannot be read is named with its
    /// reason, and the others are kept.
    #[test]
    fn a_missing_fact_is_named_with_its_reason() {
        let mut failed = Vec::new();
        assert_eq!(
            keep("kernel", read_line("/nonexistent/osrelease"), &mut failed),
            None
        );
        assert_eq!(
            keep("boot_id", Ok("x".to_owned()), &mut failed),
            Some("x".to_owned())
        );
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].fact, "kernel");
        assert!(failed[0].reason.contains("cannot be opened"), "{failed:?}");
    }

    #[test]
    fn texts_are_bounded_at_a_character_boundary() {
        let t = bounded("é".repeat(MAX_HOST_FACT_BYTES).as_bytes(), false);
        assert!(t.cut && t.text.len() <= MAX_HOST_FACT_BYTES);
        let t = bounded(b"ok\n", false);
        assert_eq!((t.text.as_str(), t.cut), ("ok\n", false));
        assert!(bounded(b"ok", true).cut);
    }
}
