//! A conservative reader of systemd unit files and drop-ins, for the unit
//! check (DESIGN 14.4 *Units an apt change brings in*). It reads a file as
//! systemd's `config_parse` does, and refuses it whole where systemd's
//! reading would be uncertain or where the file holds anything this reader
//! does not follow exactly:
//!
//! - **Bytes.** At most [`MAX_FILE`] bytes, UTF-8, with no NUL, no carriage
//!   return, no byte-order mark and no other control character but tab.
//!   systemd skips a leading BOM and treats `\r` and NUL as line ends; this
//!   reader has no need to.
//! - **Lines.** `\n` ends a line. A line whose first character other than
//!   space or tab is `#` or `;` is a comment. A line ending in a backslash
//!   that is not itself escaped (the run of backslashes before the end is
//!   odd) continues on the next; the backslash becomes a space, and the next
//!   line is joined as written. A comment line inside a continuation is
//!   refused: systemd's handling of it has changed between versions. A
//!   logical line longer than [`MAX_LINE`] is refused (systemd's own limit is
//!   1 MiB). A continuation at the end of the file is refused.
//! - **Structure.** Each logical line, stripped of spaces and tabs, is empty,
//!   a section header `[Name]` (refused unless it closes, has no `[`, `]` or
//!   control character inside, and is not empty), or an assignment
//!   `Key=Value` (the key stripped, the value stripped). Refused: a line that
//!   starts with `.` (`.include`, which old systemd versions followed), a
//!   line without `=`, an empty key, a key with characters other than
//!   `[A-Za-z0-9_.-]`, and an assignment before any section.
//!
//! What it returns is every assignment with its section and key, in order.
//! What the check makes of them ([`super::assess`]) is decided by key, in
//! **every** section and **case-insensitively**, so a legacy spelling
//! (`[Service] FailureAction=`) or a key systemd would ignore as unknown
//! (`failureaction=`) is never missed. Values are not unquoted: no directive
//! the check reads takes quotes.

/// The largest unit file or drop-in read (**designer's call**).
pub(crate) const MAX_FILE: usize = 64 * 1024;
/// The longest logical line (**designer's call**).
pub(crate) const MAX_LINE: usize = 16 * 1024;

/// Why a file cannot be read completely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unreadable {
    TooLarge,
    Encoding,
    ControlCharacter,
    LineTooLong,
    CommentInContinuation,
    ContinuationAtEnd,
    BadSection,
    Include,
    NoEquals,
    BadKey,
    OutsideSection,
}

/// One `Key=Value` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assignment {
    pub section: String,
    pub key: String,
    pub value: String,
}

fn ws(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Reads `bytes` completely, or refuses.
pub(crate) fn parse(bytes: &[u8]) -> Result<Vec<Assignment>, Unreadable> {
    if bytes.len() > MAX_FILE {
        return Err(Unreadable::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Unreadable::Encoding)?;
    if text
        .chars()
        .any(|c| (c.is_control() && c != '\t' && c != '\n') || c == '\u{feff}')
    {
        return Err(Unreadable::ControlCharacter);
    }
    let mut out = Vec::new();
    let mut section: Option<String> = None;
    let mut pending: Option<String> = None;
    // `split('\n')` yields a last empty piece after a final newline.
    let lines: Vec<&str> = text.split('\n').collect();
    for (i, raw) in lines.iter().enumerate() {
        if i + 1 == lines.len() && raw.is_empty() {
            break;
        }
        let first = raw.trim_start_matches(ws).chars().next();
        if matches!(first, Some('#' | ';')) {
            if pending.is_some() {
                return Err(Unreadable::CommentInContinuation);
            }
            continue;
        }
        let mut logical = pending.take().unwrap_or_default();
        logical.push_str(raw);
        if logical.len() > MAX_LINE {
            return Err(Unreadable::LineTooLong);
        }
        let run = raw.bytes().rev().take_while(|&b| b == b'\\').count();
        if run % 2 == 1 {
            logical.pop();
            logical.push(' ');
            pending = Some(logical);
            continue;
        }
        line(logical.trim_matches(ws), &mut section, &mut out)?;
    }
    if pending.is_some() {
        return Err(Unreadable::ContinuationAtEnd);
    }
    Ok(out)
}

fn line(
    l: &str,
    section: &mut Option<String>,
    out: &mut Vec<Assignment>,
) -> Result<(), Unreadable> {
    if l.is_empty() {
        return Ok(());
    }
    if l.starts_with('.') {
        return Err(Unreadable::Include);
    }
    if let Some(rest) = l.strip_prefix('[') {
        let name = rest.strip_suffix(']').ok_or(Unreadable::BadSection)?;
        if name.is_empty() || name.contains(['[', ']']) || name.chars().any(char::is_control) {
            return Err(Unreadable::BadSection);
        }
        *section = Some(name.to_owned());
        return Ok(());
    }
    let (k, v) = l.split_once('=').ok_or(Unreadable::NoEquals)?;
    let key = k.trim_matches(ws);
    if key.is_empty()
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err(Unreadable::BadKey);
    }
    let section = section.as_ref().ok_or(Unreadable::OutsideSection)?;
    out.push(Assignment {
        section: section.clone(),
        key: key.to_owned(),
        value: v.trim_matches(ws).to_owned(),
    });
    Ok(())
}

/// The four actions of DESIGN 14.2 step 7.
pub(crate) const ACTION_KEYS: [&str; 4] = [
    "SuccessAction",
    "FailureAction",
    "StartLimitAction",
    "JobTimeoutAction",
];

/// The directives whose names a unit can pull in or activate (**designer's
/// call**): `[Unit]` `Requires=` (and its legacy `RequiresOverridable=`),
/// `Wants=`, `BindsTo=` (and its legacy `BindTo=`), `Upholds=`,
/// `OnFailure=`, `OnSuccess=`; `[Install]` `Also=`, which enabling follows;
/// `[Socket]` `Service=`; `[Timer]` and `[Path]` `Unit=`; `Sockets=` (a
/// service wants its sockets); and `Slice=`. Ordering (`Before=`, `After=`),
/// `Conflicts=`, `Requisite=` and `PartOf=` start nothing and are not read.
pub(crate) const DEPENDENCY_KEYS: [&str; 13] = [
    "Requires",
    "RequiresOverridable",
    "Wants",
    "BindsTo",
    "BindTo",
    "Upholds",
    "OnFailure",
    "OnSuccess",
    "Also",
    "Service",
    "Unit",
    "Sockets",
    "Slice",
];

/// `[Install] Alias=`: names enabling links to the unit.
pub(crate) const ALIAS_KEY: &str = "Alias";

/// Which of the keys the check reads `key` is, compared without case.
pub(crate) fn key_kind(key: &str) -> Option<KeyKind> {
    let is = |k: &str| key.eq_ignore_ascii_case(k);
    if ACTION_KEYS.iter().any(|k| is(k)) {
        Some(KeyKind::Action)
    } else if DEPENDENCY_KEYS.iter().any(|k| is(k)) {
        Some(KeyKind::Dependency)
    } else if is(ALIAS_KEY) {
        Some(KeyKind::Alias)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyKind {
    Action,
    Dependency,
    Alias,
}

/// An action value safe on its own: exactly `none`, or empty (which
/// resets the action to `none`). Anything else, including a value systemd
/// would reject and ignore, is unsafe.
pub(crate) fn action_safe(value: &str) -> bool {
    value.is_empty() || value == "none"
}

/// The words of a list value, split at spaces and tabs as systemd's
/// `extract_first_word` splits it without unquoting. A backslash before a
/// space or tab (an escaped separator), or as the last character, is
/// refused; any other backslash stays in its word, as systemd keeps it
/// (`\x2d` in an escaped name).
pub(crate) fn words(value: &str) -> Option<Vec<&str>> {
    let b = value.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'\\' && b.get(i + 1).is_none_or(|n| *n == b' ' || *n == b'\t') {
            return None;
        }
    }
    Some(value.split(ws).filter(|w| !w.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(text: &str) -> Vec<(String, String, String)> {
        parse(text.as_bytes())
            .unwrap()
            .into_iter()
            .map(|a| (a.section, a.key, a.value))
            .collect()
    }

    fn t(s: &str, k: &str, v: &str) -> (String, String, String) {
        (s.into(), k.into(), v.into())
    }

    #[test]
    fn sections_keys_and_values() {
        assert_eq!(
            kv(
                "[Unit]\nDescription = demo  \n\n[Service]\n\tExecStart=/bin/true\nFailureAction=\n"
            ),
            [
                t("Unit", "Description", "demo"),
                t("Service", "ExecStart", "/bin/true"),
                t("Service", "FailureAction", ""),
            ]
        );
        assert_eq!(
            kv("[X-Mine]\nA=1\n[Unit]\nB=2"),
            [t("X-Mine", "A", "1"), t("Unit", "B", "2")]
        );
        assert!(kv("").is_empty() && kv("\n\n").is_empty());
    }

    #[test]
    fn comments() {
        assert_eq!(
            kv("# c\n; c\n[Unit]\n  # indented\n\t;tab\nA=b # not a comment\n"),
            [t("Unit", "A", "b # not a comment")]
        );
    }

    #[test]
    fn continuations() {
        assert_eq!(
            kv("[Unit]\nWants=a.service \\\n  b.service\nX=1\n"),
            [
                t("Unit", "Wants", "a.service    b.service"),
                t("Unit", "X", "1")
            ]
        );
        // An escaped backslash does not continue the line.
        assert_eq!(
            kv("[Unit]\nA=x\\\\\nB=y\n"),
            [t("Unit", "A", "x\\\\"), t("Unit", "B", "y")]
        );
        // Three backslashes: the last one continues.
        assert_eq!(kv("[Unit]\nA=x\\\\\\\ny\n"), [t("Unit", "A", "x\\\\ y")]);
        // A continued value split before its `=`'s line.
        assert_eq!(
            kv("[Unit]\nFailureAction=\\\nreboot\n"),
            [t("Unit", "FailureAction", "reboot")]
        );
        // Trailing whitespace after a backslash ends the line there.
        assert_eq!(
            kv("[Unit]\nA=x\\ \nB=y\n"),
            [t("Unit", "A", "x\\"), t("Unit", "B", "y")]
        );
    }

    #[test]
    fn a_key_split_by_a_continuation_is_refused() {
        // `Failure Action` holds a space: not a key this reader accepts.
        assert_eq!(
            parse(b"[Unit]\nFailure\\\nAction=reboot\n"),
            Err(Unreadable::BadKey)
        );
    }

    #[test]
    fn refused_input() {
        for (text, why) in [
            (&b"[Unit]\nA=\xff\n"[..], Unreadable::Encoding),
            (b"[Unit]\nA=b\0\n", Unreadable::ControlCharacter),
            (b"[Unit]\r\nA=b\r\n", Unreadable::ControlCharacter),
            (b"\xef\xbb\xbf[Unit]\n", Unreadable::ControlCharacter),
            (b"[Unit]\nA=b\x1b\n", Unreadable::ControlCharacter),
            (
                b"[Unit]\nA=\\\n# c\n b\n",
                Unreadable::CommentInContinuation,
            ),
            (b"[Unit]\nA=b\\\n", Unreadable::ContinuationAtEnd),
            (b"[Unit]\nA=b\\", Unreadable::ContinuationAtEnd),
            (b"[Unit\nA=b\n", Unreadable::BadSection),
            (b"[Unit] # c\n", Unreadable::BadSection),
            (b"[]\n", Unreadable::BadSection),
            (b"[a]b]\n", Unreadable::BadSection),
            (b".include /etc/other.service\n", Unreadable::Include),
            (b"[Unit]\n.include /x\n", Unreadable::Include),
            (b"[Unit]\nWants\n", Unreadable::NoEquals),
            (b"[Unit]\n=x\n", Unreadable::BadKey),
            (b"[Unit]\nA b=x\n", Unreadable::BadKey),
            (b"[Unit]\nA/b=x\n", Unreadable::BadKey),
            (b"A=b\n[Unit]\n", Unreadable::OutsideSection),
        ] {
            assert_eq!(parse(text), Err(why), "{:?}", String::from_utf8_lossy(text));
        }
    }

    #[test]
    fn oversized_input_refused() {
        let mut big = b"[Unit]\n".to_vec();
        big.extend(std::iter::repeat_n(b'#', MAX_FILE));
        assert_eq!(parse(&big), Err(Unreadable::TooLarge));
        let long = format!("[Unit]\nA={}\n", "x".repeat(MAX_LINE));
        assert_eq!(parse(long.as_bytes()), Err(Unreadable::LineTooLong));
        // The cap holds across continuations too.
        let parts = format!("[Unit]\nA=x{}y\n", "x\\\n".repeat(MAX_LINE / 2 + 1));
        assert_eq!(parse(parts.as_bytes()), Err(Unreadable::LineTooLong));
        let fits = format!("[Unit]\nA={}\n", "x".repeat(MAX_LINE - 2));
        assert!(parse(fits.as_bytes()).is_ok());
    }

    #[test]
    fn keys_compared_without_case_and_resets() {
        assert_eq!(key_kind("FailureAction"), Some(KeyKind::Action));
        assert_eq!(key_kind("failureaction"), Some(KeyKind::Action));
        assert_eq!(key_kind("BindTo"), Some(KeyKind::Dependency));
        assert_eq!(key_kind("wants"), Some(KeyKind::Dependency));
        assert_eq!(key_kind("Alias"), Some(KeyKind::Alias));
        assert_eq!(key_kind("After"), None);
        assert!(action_safe("") && action_safe("none"));
        for bad in [
            "reboot",
            "None",
            "poweroff-force",
            "exit",
            "rebooot",
            "none none",
        ] {
            assert!(!action_safe(bad), "{bad}");
        }
    }

    #[test]
    fn list_words() {
        assert_eq!(
            words("a.service  b.target\tc.socket"),
            Some(vec!["a.service", "b.target", "c.socket"])
        );
        assert_eq!(words(""), Some(vec![]));
        assert_eq!(
            words("dev-disk-by\\x2duuid-1.device"),
            Some(vec!["dev-disk-by\\x2duuid-1.device"])
        );
        assert_eq!(words("a\\ b.service"), None);
        assert_eq!(words("a.service\\"), None);
    }
}
