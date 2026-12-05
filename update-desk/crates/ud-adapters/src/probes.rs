//! Installed-version probes: render a template, run it, classify the
//! result (DESIGN 3.2, 3.3).
//!
//! Running the program and reading its own version (`registry_version`,
//! an owner-trusted custom command, a service's HTTP version endpoint, a
//! local image digest) is `verified`. Reading package-manager metadata
//! (`npm ls`, the Python metadata reader, `dpkg-query`) is `metadata_only`.

use std::time::Duration;

use ud_core::evidence::ObsState;
use ud_core::hosts::HostSpec;
use ud_core::templates::{
    DPKG_CONFIG_REMAINS, DPKG_NOT_INSTALLED, DPKG_UNHEALTHY_PREFIX, DpkgState, ProbeRegistry,
    Rendered, Stream, Template, dpkg_state, render,
};

use crate::fetch::HttpFetch;
use crate::transport::{FixedEnv, Transport, TransportError};
use crate::upstream::read_pointer;

/// Captured output per stream is capped at this size.
pub const PROBE_OUTPUT_LIMIT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub state: ObsState,
    pub version: Option<String>,
    pub observed_path: Option<String>,
    pub error_class: Option<String>,
    /// What was run or fetched, for display.
    pub target: String,
    /// Raw output (stdout, then stderr) before redaction.
    pub raw: Vec<u8>,
    /// An `os_packages` row's claim (DESIGN 3.7.3).
    pub os: Option<ud_core::evidence::OsClaim>,
}

impl ProbeOutcome {
    pub(crate) fn new(state: ObsState, target: String) -> Self {
        ProbeOutcome {
            state,
            version: None,
            observed_path: None,
            error_class: None,
            target,
            raw: Vec::new(),
            os: None,
        }
    }

    pub(crate) fn failed(state: ObsState, class: &str, target: String) -> Self {
        let mut o = Self::new(state, target);
        o.error_class = Some(class.to_owned());
        o
    }
}

/// The state a successful read of this template is worth.
pub fn success_state(t: &Template) -> ObsState {
    match t {
        Template::NpmGlobalVersion { .. }
        | Template::PipVersion { .. }
        | Template::DpkgVersion { .. }
        | Template::BrewFormulaVersion { .. }
        | Template::BrewCaskVersion { .. }
        | Template::RuntimeStateVersion { .. }
        | Template::ReleaseLinkVersion { .. }
        | Template::AptUpdates { .. } => ObsState::MetadataOnly,
        _ => ObsState::Verified,
    }
}

pub(crate) fn transport_failure(e: &TransportError, target: String) -> ProbeOutcome {
    let (state, class) = match e {
        TransportError::NotFound => (ObsState::Unknown, "not_found"),
        TransportError::PermissionDenied => (ObsState::AccessDenied, "permission_denied"),
        TransportError::Timeout => (ObsState::Offline, "timeout"),
        TransportError::OutputTooLarge => (ObsState::Unknown, "output_too_large"),
        TransportError::Connect(_) => (ObsState::Offline, "connect"),
        TransportError::HostKey => (ObsState::AccessDenied, "host_key"),
        TransportError::AuthDenied => (ObsState::AccessDenied, "auth"),
        TransportError::Refused(_) => (ObsState::Unknown, "refused"),
        TransportError::Io(_) => (ObsState::Unknown, "io"),
    };
    ProbeOutcome::failed(state, class, target)
}

/// Runs an installed-axis probe through `transport`. HTTP probes are run
/// by [`probe_http_json`] instead.
pub async fn probe_installed(
    host: &HostSpec,
    template: &Template,
    reg: &ProbeRegistry,
    transport: &dyn Transport,
    env: &FixedEnv,
    timeout: Duration,
) -> ProbeOutcome {
    let rendered = match render(template, reg) {
        Ok(r) => r,
        Err(_) => {
            return ProbeOutcome::failed(
                ObsState::Unknown,
                "not_renderable",
                template.name().into(),
            );
        }
    };
    let (argv, parser, stream) = match rendered {
        Rendered::Argv {
            argv,
            parser,
            stream,
        } => (argv, parser, stream),
        Rendered::HttpGet { url, .. } => {
            return ProbeOutcome::failed(ObsState::Unknown, "needs_http", url);
        }
        // File-based readers run through `crate::brew`, never as a program.
        Rendered::FileRead { reader, .. } => {
            return ProbeOutcome::failed(ObsState::Unknown, "needs_file_read", reader.into());
        }
        Rendered::AptEvidence { .. } => {
            return ProbeOutcome::failed(
                ObsState::Unknown,
                "needs_apt_evidence",
                template.name().into(),
            );
        }
    };
    let target = format!("{} {}", host.id, argv.join(" "));
    let out = match transport
        .run(host, &argv, env, PROBE_OUTPUT_LIMIT, timeout)
        .await
    {
        Ok(o) => o,
        Err(e) => return transport_failure(&e, target),
    };
    let mut raw = out.stdout.clone().into_bytes();
    if !out.stderr.is_empty() {
        raw.extend_from_slice(b"\n--- stderr ---\n");
        raw.extend_from_slice(out.stderr.as_bytes());
    }
    let mut o = ProbeOutcome::new(ObsState::Unknown, target);
    o.raw = raw;
    o.observed_path = out.program_path.clone();
    if let Template::DpkgVersion { package } = template {
        classify_dpkg(&mut o, package, &out);
        return o;
    }
    if out.code != Some(0) {
        let denied =
            out.stderr.contains("Permission denied") || out.stdout.contains("Permission denied");
        o.state = if denied {
            ObsState::AccessDenied
        } else {
            ObsState::Unknown
        };
        o.error_class = Some(match out.code {
            Some(c) if denied => format!("permission_denied_exit_{c}"),
            Some(c) => format!("exit_{c}"),
            None => "signal".into(),
        });
        return o;
    }
    let text = match stream {
        Stream::Stdout => &out.stdout,
        Stream::Stderr => &out.stderr,
    };
    match parser.parse(text) {
        Some(v) => {
            o.state = success_state(template);
            o.version = Some(v);
        }
        None => o.error_class = Some("unparsed".into()),
    }
    o
}

/// The four results of `dpkg_version`: installed, absent, unhealthy or a
/// failed query. Absence is claimed only when dpkg itself says so.
fn classify_dpkg(o: &mut ProbeOutcome, package: &str, out: &crate::transport::CmdOutput) {
    let class = match out.code {
        Some(1)
            if out.stdout.is_empty()
                && out.stderr == format!("dpkg-query: no packages found matching {package}\n") =>
        {
            DPKG_NOT_INSTALLED.to_owned()
        }
        Some(0) if out.stderr.is_empty() => match dpkg_state(&out.stdout) {
            Some(DpkgState::Installed { version }) => {
                o.state = ObsState::MetadataOnly;
                o.version = Some(version);
                return;
            }
            Some(DpkgState::Absent { config_remains }) => if config_remains {
                DPKG_CONFIG_REMAINS
            } else {
                DPKG_NOT_INSTALLED
            }
            .to_owned(),
            Some(DpkgState::Unhealthy { abbrev }) => format!("{DPKG_UNHEALTHY_PREFIX}{abbrev}"),
            None => "unparsed".to_owned(),
        },
        Some(0) => "unexpected_stderr".to_owned(),
        Some(c) if out.stderr.contains("Permission denied") => {
            o.state = ObsState::AccessDenied;
            format!("permission_denied_exit_{c}")
        }
        Some(c) => format!("exit_{c}"),
        None => "signal".to_owned(),
    };
    o.error_class = Some(class);
}

/// Reads a version from a service's JSON endpoint.
pub async fn probe_http_json(fetch: &dyn HttpFetch, url: &str, pointer: &str) -> ProbeOutcome {
    let resp = match fetch
        .get(url, "application/json", crate::fetch::DEFAULT_MAX_BYTES)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let state = match e {
                crate::fetch::FetchError::Connect | crate::fetch::FetchError::Timeout => {
                    ObsState::Offline
                }
                _ => ObsState::Unknown,
            };
            return ProbeOutcome::failed(state, e.class(), url.to_owned());
        }
    };
    let mut o = ProbeOutcome::new(ObsState::Unknown, url.to_owned());
    if !(200..300).contains(&resp.status) {
        o.state = if matches!(resp.status, 401 | 403) {
            ObsState::AccessDenied
        } else {
            ObsState::Unknown
        };
        o.error_class = Some(format!("http_{}", resp.status));
        o.raw = resp.body;
        return o;
    }
    match read_pointer(&resp.body, pointer) {
        Some(v) => {
            o.state = ObsState::Verified;
            o.version = Some(v);
        }
        None => o.error_class = Some("unparsed".into()),
    }
    o.raw = resp.body;
    o
}
