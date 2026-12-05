//! P177-C2: a bounded, deliberately restricted YAML reader before Compose.
//! ASCII source, block mappings/sequences and plain or quoted scalars only.
//! Unicode values can use JSON-style escapes in double quotes. No aliases,
//! anchors, tags, merge keys, directives, flow collections or multiline
//! scalars. Unsupported syntax is refused, never handed to another parser.
use crate::{
    Fail,
    checks::{self, Want},
};
use serde_json::{Map, Value};
use ud_root_proto::Refusal;

const CAP: u64 = 1 << 20;
fn refused(file: &str) -> Fail {
    Fail::at(Refusal::ComposeInputUnsupported, file)
}
#[derive(Clone)]
struct Line {
    indent: usize,
    text: String,
}

// A separator outside quotes. Reject unterminated strings and unsupported
// escapes later in scalar(); comments cannot conceal a YAML key.
fn outside(s: &str, wanted: char) -> Result<Option<usize>, ()> {
    let mut quote = None;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some('"'), '\\') => {
                chars.next().ok_or(())?;
            }
            (Some('\''), '\'') if chars.peek().is_some_and(|(_, c)| *c == '\'') => {
                chars.next();
            }
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c == wanted => return Ok(Some(i)),
            _ => {}
        }
    }
    if quote.is_some() { Err(()) } else { Ok(None) }
}
fn scalar(s: &str) -> Result<Value, ()> {
    if s.is_empty() {
        return Err(());
    }
    if s.starts_with('"') {
        let v: Value = serde_json::from_str(s).map_err(|_| ())?;
        return if v.is_string() { Ok(v) } else { Err(()) };
    }
    if s.starts_with('\'') {
        if !s.ends_with('\'') || s.len() < 2 {
            return Err(());
        }
        let inner = &s[1..s.len() - 1];
        let mut chars = inner.chars();
        let mut out = String::new();
        while let Some(c) = chars.next() {
            if c == '\'' && chars.next() != Some('\'') {
                return Err(());
            }
            out.push(c);
        }
        return Ok(Value::String(out));
    }
    if s == "[]" {
        return Ok(Value::Array(Vec::new()));
    }
    if s == "{}" {
        return Ok(Value::Object(Map::new()));
    }
    if s.starts_with([
        '&', '*', '!', '[', '{', '|', '>', '%', '@', '`', '?', ':', '#',
    ]) || s == "-"
        || s.starts_with("- ")
        || s.contains(": ")
        || s.ends_with(':')
        || s.contains(['\'', '"', '\\'])
    {
        return Err(());
    }
    if s == "~" || s.eq_ignore_ascii_case("null") {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.into())))
}
fn pair(text: &str) -> Result<(String, &str), ()> {
    let i = outside(text, ':')?.ok_or(())?;
    let (key, value) = (&text[..i], &text[i + 1..]);
    // YAML simple keys are limited to 1,024 source characters. Source
    // here is ASCII; quotes, escapes and spaces before the colon count.
    if i > 1024 || !value.is_empty() && !value.starts_with(' ') {
        return Err(());
    }
    let key = scalar(key.trim())?.as_str().ok_or(())?.to_owned();
    if key.is_empty() || key == "<<" {
        return Err(());
    }
    Ok((key, value.trim()))
}
fn block(lines: &[Line], at: &mut usize, depth: usize) -> Result<Value, ()> {
    if depth > 64 {
        return Err(());
    }
    let indent = lines.get(*at).ok_or(())?.indent;
    let sequence = lines[*at].text == "-";
    let mut array = Vec::new();
    let mut map = Map::new();
    while *at < lines.len() && lines[*at].indent == indent {
        let line = &lines[*at];
        if sequence {
            if line.text != "-" {
                return Err(());
            }
            *at += 1;
            if *at == lines.len() || lines[*at].indent <= indent {
                return Err(());
            }
            array.push(block(lines, at, depth + 1)?);
        } else {
            let (key, rest) = pair(&line.text)?;
            *at += 1;
            let value = if rest.is_empty() {
                if *at < lines.len() && lines[*at].indent > indent {
                    block(lines, at, depth + 1)?
                } else {
                    Value::Null
                }
            } else {
                scalar(rest)?
            };
            if map.insert(key, value).is_some() {
                return Err(());
            }
        }
        if *at < lines.len() && lines[*at].indent > indent {
            return Err(());
        }
    }
    Ok(if sequence {
        Value::Array(array)
    } else {
        Value::Object(map)
    })
}
fn parse(raw: &str) -> Result<Value, ()> {
    let mut lines = Vec::new();
    for original in raw.lines() {
        // YAML has additional Unicode line breaks (NEL, LS, PS) and BOM
        // rules. This reader never guesses their structural meaning.
        if !original.is_ascii() || original.chars().any(|c| c.is_control()) {
            return Err(());
        }
        let end = match outside(original, '#')? {
            Some(i) if i == 0 || original.as_bytes()[i - 1].is_ascii_whitespace() => i,
            _ => original.len(),
        };
        let line = original[..end].trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let body = &line[indent..];
        if body == "---" || body == "..." || body.starts_with('%') {
            return Err(());
        }
        if let Some(rest) = body.strip_prefix("- ") {
            lines.push(Line {
                indent,
                text: "-".into(),
            });
            // Scalar list entries become a private one-key mapping, then
            // unwrapped below. Mapping entries keep their actual keys.
            let text = if pair(rest).is_ok() {
                rest.to_owned()
            } else {
                format!("__scalar: {rest}")
            };
            lines.push(Line {
                indent: indent + 2,
                text,
            });
        } else {
            lines.push(Line {
                indent,
                text: body.into(),
            });
        }
        if lines.len() > 65_536 {
            return Err(());
        }
    }
    if lines.first().is_none_or(|l| l.indent != 0) {
        return Err(());
    }
    let mut at = 0;
    let mut v = block(&lines, &mut at, 0)?;
    if at != lines.len() {
        return Err(());
    }
    fn unwrap(v: &mut Value) -> Result<(), ()> {
        match v {
            Value::Array(a) => {
                for v in a {
                    if let Some(m) = v.as_object_mut()
                        && m.contains_key("__scalar")
                    {
                        if m.len() != 1 {
                            return Err(());
                        }
                        *v = m.remove("__scalar").ok_or(())?;
                    }
                    unwrap(v)?;
                }
            }
            Value::Object(m) => {
                for (k, v) in m {
                    if k == "__scalar" {
                        return Err(());
                    }
                    unwrap(v)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    unwrap(&mut v)?;
    Ok(v)
}
fn read(file: &str) -> Result<String, Fail> {
    checks::trusted(file, Want::PackageFile, Refusal::InsecurePath)?;
    let bytes = checks::open_regular(file)
        .and_then(|f| checks::read_capped(f, CAP))
        .ok()
        .flatten()
        .ok_or_else(|| refused(file))?;
    String::from_utf8(bytes).map_err(|_| refused(file))
}
pub(crate) fn dotenv(file: &str) -> String {
    format!("{}/.env", file.rsplit_once('/').map_or("", |(p, _)| p))
}
fn env_path(file: &str, p: &str) -> Result<String, Fail> {
    let parent = file.rsplit_once('/').map_or("", |(p, _)| p);
    let p = if p.starts_with('/') {
        p.into()
    } else {
        format!("{parent}/{p}")
    };
    if !ud_root_proto::grammar::backup_path_ok(&p)
        || ud_root_proto::paths::path_refusal(&p).is_some()
    {
        return Err(refused(file));
    }
    Ok(p)
}
fn inspect(v: &Value, file: &str, env: &mut Vec<String>) -> Result<(), Fail> {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                if matches!(
                    k.as_str(),
                    "include"
                        | "build"
                        | "label_file"
                        | "configs"
                        | "secrets"
                        | "credential_spec"
                        | "provider"
                ) || k == "extends"
                    && !(v
                        .as_str()
                        .is_some_and(ud_root_proto::grammar::compose_service_ok)
                        || v.as_object().is_some_and(|m| {
                            m.len() == 1
                                && m.get("service")
                                    .and_then(Value::as_str)
                                    .is_some_and(ud_root_proto::grammar::compose_service_ok)
                        }))
                {
                    return Err(refused(file));
                }
                if k == "env_file" {
                    let entries = match v {
                        Value::Array(a) => a.as_slice(),
                        _ => std::slice::from_ref(v),
                    };
                    for e in entries {
                        let path = if e.is_string() {
                            e.as_str()
                        } else {
                            e.get("path").and_then(Value::as_str)
                        }
                        .ok_or_else(|| refused(file))?;
                        if let Some(m) = e.as_object()
                            && m.keys()
                                .any(|k| !matches!(k.as_str(), "path" | "required" | "format"))
                        {
                            return Err(refused(file));
                        }
                        env.push(env_path(file, path)?);
                    }
                }
                inspect(v, file, env)?;
            }
        }
        Value::Array(a) => {
            for v in a {
                inspect(v, file, env)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// P178: Compose exports dotenv entries into its own process environment.
/// Sources and reasons for these conservative namespaces are in DESIGN 14.4.
fn control_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    [
        "COMPOSE_",
        "DOCKER_",
        "BUILDKIT_",
        "BUILDX_",
        "OTEL_",
        "GRPC_",
        "GO",
        "XDG_",
        "SSH_",
        "GIT_",
        "SSL_",
        "LC_",
        "LD_",
        "DYLD_",
        "BASH_",
        "COBRA_",
        "MOBY_",
        "CONTAINERD_",
        "ROOTLESSKIT_",
        "WSL_",
        "DEBUG_",
        "TERM",
    ]
    .iter()
    .any(|prefix| key.starts_with(prefix))
        || matches!(
            key.as_str(),
            "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "FTP_PROXY"
                | "HOME"
                | "USER"
                | "LOGNAME"
                | "PATH"
                | "PATHEXT"
                | "SHELL"
                | "TMPDIR"
                | "TEMP"
                | "TMP"
                | "LANG"
                | "LANGUAGE"
                | "TZ"
                | "NO_COLOR"
                | "CLICOLOR"
                | "CLICOLOR_FORCE"
                | "FORCE_COLOR"
                | "NORAW"
                | "RUNEWIDTH_EASTASIAN"
                | "DEBUG"
                | "BROWSER"
                | "PAGER"
                | "USERPROFILE"
                | "APPDATA"
                | "LOCALAPPDATA"
                | "PROGRAMDATA"
                | "PROGRAMFILES"
                | "SYSTEMROOT"
                | "WINDIR"
                | "COMSPEC"
                | "IFS"
                | "CDPATH"
                | "ENV"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PWD"
                | "HOMEDRIVE"
                | "HOMEPATH"
                | "REQUEST_METHOD"
                | "RES_OPTIONS"
                | "LOCALDOMAIN"
                | "HOSTALIASES"
                | "ZONEINFO"
                | "SOURCE_DATE_EPOCH"
                | "POSIXLY_CORRECT"
        )
}

/// Literal ASCII assignments only: optional `export `, spaces, single-line
/// quotes, blank lines and comments. No expansion, escapes, unset entries,
/// duplicate keys or alternative separators. This validates; it never expands.
pub(crate) fn validate_dotenv(raw: &str) -> Result<(), Refusal> {
    let bad = Refusal::ComposeInputUnsupported;
    if raw.len() as u64 > CAP {
        return Err(bad);
    }
    let mut keys = std::collections::BTreeSet::new();
    for (n, original) in raw.lines().enumerate() {
        if n >= 65_536 || !original.is_ascii() || original.chars().any(|c| c.is_control()) {
            return Err(bad);
        }
        let line = original.trim_matches(' ');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .unwrap_or(line)
            .trim_start_matches(' ');
        let (key, value) = line.split_once('=').ok_or(bad)?;
        let key = key.trim_end_matches(' ');
        if key.is_empty()
            || key.len() > 128
            || !(key.as_bytes()[0].is_ascii_alphabetic() || key.starts_with('_'))
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || !keys.insert(key)
        {
            return Err(bad);
        }
        // Even an empty or false control is refused; values cannot authorize it.
        if control_key(key) {
            return Err(Refusal::ComposeEnvControl);
        }
        let value = value.trim_matches(' ');
        let literal = if value.starts_with(['\'', '"']) {
            let quote = value.as_bytes()[0] as char;
            let (literal, tail) = value[1..].split_once(quote).ok_or(bad)?;
            let tail = tail.trim_start_matches(' ');
            if !tail.is_empty() && !tail.starts_with('#') {
                return Err(bad);
            }
            literal
        } else {
            let literal = value.split_once(" #").map_or(value, |(v, _)| v);
            if literal.contains(['#', '\'', '"']) {
                return Err(bad);
            }
            literal
        };
        if literal.contains(['$', '\\']) {
            return Err(bad);
        }
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub(crate) struct Inputs {
    pub env_files: Vec<String>,
    /// Exact interpolation input bytes, not its rendered or expanded values.
    /// None (absent) and Some("") (present/empty) are different inputs.
    pub dotenv: Option<String>,
}

/// Every interpolation/env input is known and checked before Docker runs.
pub(crate) fn check(file: &str) -> Result<Inputs, Fail> {
    let raw = read(file)?;
    let v = parse(&raw).map_err(|_| refused(file))?;
    let top = v.as_object().ok_or_else(|| refused(file))?;
    if top.keys().any(|k| {
        !matches!(
            k.as_str(),
            "version" | "name" | "services" | "networks" | "volumes"
        )
    }) || !top.get("services").is_some_and(Value::is_object)
    {
        return Err(refused(file));
    }
    let mut env = vec![dotenv(file)];
    inspect(&v, file, &mut env)?;
    env.sort();
    env.dedup();
    if env.len() > ud_root_proto::reply::MAX_ENV_FILES {
        return Err(refused(file));
    }
    let mut dotenv_raw = None;
    for p in &env {
        match std::fs::symlink_metadata(p) {
            Ok(_) => {
                let raw = read(p)?;
                if *p == dotenv(file) {
                    validate_dotenv(&raw).map_err(|code| Fail::at(code, p))?;
                    dotenv_raw = Some(raw);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let parent = p
                    .rsplit_once('/')
                    .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
                checks::trusted(parent, Want::RootDir, Refusal::InsecurePath)?;
            }
            Err(_) => return Err(Fail::at(Refusal::Io, p)),
        }
    }
    Ok(Inputs {
        env_files: env,
        dotenv: dotenv_raw,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn yaml_simple_key_source_limit() {
        assert!(pair(&format!("{}: value", "x".repeat(1024))).is_ok());
        assert!(pair(&format!("{}: value", "x".repeat(1025))).is_err());
        // Quoting and escapes count in source characters, not decoded length.
        assert!(pair(&format!("\"{}\": value", "x".repeat(1022))).is_ok());
        assert!(pair(&format!("\"{}\": value", "x".repeat(1023))).is_err());
        assert!(
            parse(&format!(
                "services:\n  web:\n    labels:\n      {}: value",
                "x".repeat(1025)
            ))
            .is_err()
        );
    }

    #[test]
    fn dotenv_subset_is_literal_bounded_and_unambiguous() {
        for valid in [
            "",
            "# comment\n",
            "APP=\n",
            "export APP = literal # comment\n",
            "APP='with spaces # literal' # comment\r\nOTHER=123\r\n",
            "APP=\"quoted\"\n",
        ] {
            assert_eq!(validate_dotenv(valid), Ok(()), "{valid:?}");
        }
        for bad in [
            "APP",
            "APP: value",
            "APP=value\nAPP=other",
            "APP=${OTHER}",
            "APP='${OTHER}'",
            "APP=\"unclosed",
            "APP='value' trailing",
            "APP=a\\b",
            "APP='multiple\nlines'",
            "APP=one\u{2028}DOCKER_HOST=other",
            "APP=a\tvalue",
            "1APP=value",
            "export export APP=value",
            "APP=bad#comment",
        ] {
            assert_eq!(
                validate_dotenv(bad),
                Err(Refusal::ComposeInputUnsupported),
                "{bad:?}"
            );
        }
        assert!(validate_dotenv(&format!("{}=x", "A".repeat(129))).is_err());
        assert!(validate_dotenv(&"#\n".repeat(65_537)).is_err());
        assert!(validate_dotenv(&format!("APP={}", "x".repeat(CAP as usize))).is_err());
    }

    #[test]
    fn dotenv_execution_controls_are_never_application_inputs() {
        for key in [
            "COMPOSE_REMOVE_ORPHANS",
            "COMPOSE_FUTURE_CONTROL",
            "DOCKER_HOST",
            "DOCKER_FUTURE_CONTROL",
            "BUILDX_BUILDER",
            "BUILDKIT_PROGRESS",
            "http_proxy",
            "HTTPS_PROXY",
            "NO_PROXY",
            "GODEBUG",
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "GRPC_XDS_BOOTSTRAP",
            "ROOTLESSKIT_STATE_DIR",
            "XDG_RUNTIME_DIR",
            "HOME",
            "PATH",
            "SSL_CERT_FILE",
            "SSH_AUTH_SOCK",
            "GIT_CONFIG",
            "LD_PRELOAD",
            "NO_COLOR",
            "CLICOLOR",
            "LC_ALL",
            "TMPDIR",
            "COBRA_ACTIVE_HELP",
            "BASH_COMP_DEBUG_FILE",
            "DEBUG",
            "RUNEWIDTH_EASTASIAN",
            "NORAW",
            "TERM",
        ] {
            for value in ["", "false", "true"] {
                assert_eq!(
                    validate_dotenv(&format!("export {key} = '{value}' # ignored")),
                    Err(Refusal::ComposeEnvControl),
                    "{key}"
                );
            }
        }
    }

    #[test]
    fn restricted_yaml_parses_structure_and_refuses_ambiguous_syntax() {
        let v=parse("services:\n  web:\n    image: demo/web:1\n    env_file:\n      - path: /srv/a.env\n        required: true\n      - /srv/b.env\n    ports:\n      - '8080:80'\n").unwrap();
        assert_eq!(v["services"]["web"]["env_file"][0]["path"], "/srv/a.env");
        assert_eq!(v["services"]["web"]["env_file"][1], "/srv/b.env");
        for raw in [
            "services: {web: {image: x}}",
            "services:\n  web: &base\n    image: x",
            "services:\n  web: *base",
            "services:\n  web:\n    image: x\n    image: y",
            "---\nservices: {}",
            "services:\n  web:\n    image: demo/web:1\u{2028}include:\u{2028}  - other.yaml",
            "services:\n  web:\n    command: |\n      test",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }
}
