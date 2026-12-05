//! `journal-read <unit> <since>` (PLAN Task 33 Batch 1; DESIGN 15.2.8 step
//! 5): one service unit's system journal since a time, for the incident
//! record a failed update saves. Only reads. The text is bounded
//! ([`MAX_JOURNAL_BYTES`]) and says whether it was cut; at most
//! [`MAX_LINES`] of the latest lines are asked for.

use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

use ud_root_proto::{JournalText, MAX_JOURNAL_BYTES, Outcome, Refusal};

use crate::Fail;

/// The fixed program.
pub(crate) const JOURNALCTL: &str = "/usr/bin/journalctl";

/// The most lines asked for (**designer's call**).
pub(crate) const MAX_LINES: u32 = 2000;

/// How long the read may take (**designer's call**).
const READ_TIME: Duration = Duration::from_secs(20);

/// The arguments, every one fixed but the checked unit and time.
pub(crate) fn args(unit: &str, since: i64) -> Vec<String> {
    vec![
        "--no-pager".into(),
        "--quiet".into(),
        "--output=short-iso-precise".into(),
        format!("--lines={MAX_LINES}"),
        format!("--since=@{since}"),
        format!("--unit={unit}"),
    ]
}

/// The text of `bytes` within [`MAX_JOURNAL_BYTES`], cut at a character
/// boundary, and whether it was cut.
pub(crate) fn bounded(bytes: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= MAX_JOURNAL_BYTES {
        return (text.into_owned(), bytes.len() > MAX_JOURNAL_BYTES);
    }
    let mut end = MAX_JOURNAL_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// Runs the read; its outcome.
pub(crate) fn read(unit: &str, since: i64) -> Outcome {
    let mut o = crate::step::outcome("journal-read");
    match run(unit, since) {
        Ok((bytes, more)) => {
            let (text, cut) = bounded(&bytes);
            o.journal = Some(JournalText {
                unit: unit.to_owned(),
                since,
                text,
                cut: cut || more,
            });
        }
        Err(f) => {
            o.refused = Some(ud_root_proto::Refused {
                code: f.code,
                detail: f.detail,
            });
        }
    }
    o
}

/// `journalctl`'s output, at most one byte past the bound, and whether it
/// had more.
fn run(unit: &str, since: i64) -> Result<(Vec<u8>, bool), Fail> {
    let failed = || Fail::at(Refusal::Io, JOURNALCTL);
    let mut c = crate::systemd::command(JOURNALCTL);
    c.args(args(unit, since)).stdout(Stdio::piped());
    let mut child = c.spawn().map_err(|_| failed())?;
    let out = child.stdout.take().ok_or_else(failed)?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let r = out.take(MAX_JOURNAL_BYTES as u64 + 1).read_to_end(&mut v);
        r.map(|_| v)
    });
    let deadline = Instant::now() + READ_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().map_err(|_| failed())?.map_err(|_| failed())?;
    let more = bytes.len() > MAX_JOURNAL_BYTES;
    match status {
        Some(s) if s.success() => Ok((bytes, more)),
        // Killed at its bound after the text filled it: the text is what
        // it read.
        None if more => Ok((bytes, true)),
        _ => Err(failed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_fixed() {
        assert_eq!(
            args("demo.service", 1_800_000_000),
            vec![
                "--no-pager",
                "--quiet",
                "--output=short-iso-precise",
                "--lines=2000",
                "--since=@1800000000",
                "--unit=demo.service",
            ]
        );
    }

    #[test]
    fn text_is_bounded_and_marked_cut() {
        let (t, cut) = bounded(b"line one\nline two\n");
        assert_eq!((t.as_str(), cut), ("line one\nline two\n", false));
        let big = vec![b'x'; MAX_JOURNAL_BYTES + 10];
        let (t, cut) = bounded(&big);
        assert!(cut && t.len() == MAX_JOURNAL_BYTES);
        // A multibyte character at the bound is not split.
        let mut v = vec![b'y'; MAX_JOURNAL_BYTES - 1];
        v.extend_from_slice("é".as_bytes());
        let (t, cut) = bounded(&v);
        assert!(cut && t.len() == MAX_JOURNAL_BYTES - 1);
    }
}
