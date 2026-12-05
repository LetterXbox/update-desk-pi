//! The root wrapper's protocol (DESIGN 14.4 §2), shared by the wrapper
//! (`ud-root`) and the desk, so the two cannot drift: the fixed paths, the
//! message and answer types, canonical JSON, HMAC-SHA256, the sealed
//! replies ([`seal`], review P226-C1), and the grammars of request ids and
//! verb arguments.

pub mod accounts;
pub mod bundle;
pub mod canonical;
pub mod denylist;
pub mod fixtures;
pub mod grammar;
pub mod hmac;
pub mod kinds;
pub mod message;
pub mod origin;
pub mod paths;
pub mod profile;
pub mod reply;
pub mod rootread;
pub mod seal;
pub mod verb;

pub use kinds::NPM_PREFIX;
pub use message::{
    Act, Effect, KeyBytes, Kind, Message, RequestMac, decode, decode_with_mac, effect_set_ok,
    encode, encode_with_mac, same_effect_set,
};
pub use reply::{
    Answer, BackupReport, BindingReport, Blocked, ComposeReport, ContainerReport, Covered,
    CoveredCompose, CoveredImage, CoveredPath, DebSource, FactFailure, FactText, HOST_FACTS,
    HostFacts, INSTALLING_VERBS, InstalledDeb, JournalText, KeepResult, Kept, KeptDeb, MAX_COVERED,
    MAX_HOST_FACT_BYTES, MAX_INSTALLED_SET, MAX_JOURNAL_BYTES, MAX_OUTCOME_BYTES, MAX_PROCESSES,
    MAX_RETRIES, MAX_RUN_PATHS, NpmReport, Outcome, Output, PackageVersion, PathKind,
    ProcessReport, Refusal, Refused, Reply, ResultRecord, ServiceReport, State, WrapperId,
    package_versions_ok, path_list_ok,
};
pub use seal::{REPLY_PROTOCOL, ReplyKey, Sealed, Unsealed};
pub use verb::{ServiceAction, Verb, VerbError};
mod service;
pub use service::{
    ListeningSocket, RestartJudgment, RestartRefusal, RestartVerdict, SavedDeb,
    SystemServiceReport, cgroup_ok, in_cgroup,
};

/// The frame's protocol name.
pub const PROTOCOL: &str = "ud-root/1";

/// What the capability probe's `status` carries where an item id would
/// (PLAN Task 27 Part E). The wrapper answers that `status` alone with its
/// check of the accounts ([`accounts::AccountsCheck`], PLAN Task 28b).
pub const PROBE_ITEM_ID: &str = "capability-probe";

/// The wrapper (DESIGN 14.4 §2), root-owned, mode 0755.
pub const WRAPPER_PATH: &str = "/usr/local/libexec/update-desk/ud-root";
/// Request files: `<id>` claims and locks a request, `<id>.state` holds
/// its state, `<id>.out` the action's output. Root-owned, mode 0700.
pub const REQUESTS_DIR: &str = "/var/lib/update-desk/requests";
/// The host's request key: 64 lower-case hex digits; root-owned, mode
/// 0600 (**designer's call**).
pub const KEY_PATH: &str = "/etc/update-desk/request-key";
/// The host id the desk knows this host by, beside the key; root-owned,
/// mode 0600 (**designer's call**).
pub const HOST_ID_PATH: &str = "/etc/update-desk/host-id";

/// A message expires this long after signing (DESIGN 14.4, designer's
/// call: 15 minutes).
pub const LIFETIME_SECS: i64 = 900;
/// The desk refuses to sign for a host whose clock differs from its own
/// by more than this (DESIGN 14.4: 2 minutes).
pub const MAX_CLOCK_OFFSET_MS: i64 = 120_000;
/// How far ahead of the host's clock a message may be signed
/// (**designer's call**): the desk's 2-minute limit, since a host 2
/// minutes behind the desk sees every message signed 2 minutes ahead,
/// plus 30 seconds for drift since the offset was measured.
pub const FUTURE_SKEW_SECS: i64 = 150;
/// The least life a `go` is signed with (review P230-C1, **designer's
/// call**): the desk caps a `go`'s expiry at its command's deadline, and
/// one that would expire sooner than this is not signed (too little time
/// to reach the host); the request is cancelled instead.
pub const GO_MIN_LIFETIME_SECS: i64 = 10;
/// The unit's deadline (DESIGN 14.4, designer's call: 15 minutes).
pub const RUNTIME_MAX_SECS: u32 = 900;
/// The unit's stop timeout (PLAN Task 28 review P229, **designer's
/// call**): set on every transient unit, with `SendSIGKILL=yes`, so a
/// host's `DefaultTimeoutStopSec` and a child ignoring `SIGTERM` cannot
/// stretch the stop at `RuntimeMaxSec`, a `cancel`'s or a shutdown's.
/// Belt and braces only: the desk derives no release rule from it, and
/// holds a request until a sealed answer shows it terminal.
pub const STOP_TIMEOUT_SECS: u32 = 90;
/// The cap on standard input.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// The most output bytes one answer carries (**designer's call**).
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// The reboot targets of DESIGN 14.2 step 7: no unit an item or an apt
/// change brings in may depend on them.
pub const REBOOT_TARGETS: [&str; 4] = [
    "reboot.target",
    "poweroff.target",
    "halt.target",
    "kexec.target",
];

/// systemd's own shutdown and special-boot units, and its sleep units
/// (owner decision 54: a suspended host is down until woken), as DESIGN
/// 14.13 lists them and `ud_core::machine::SYSTEMD_SPECIAL_UNITS` repeats
/// them (a test in `ud-adapters` keeps the two equal). Their unit files are
/// exempt from the unit check only when owned by `systemd` and unmodified;
/// never as dependencies, and the `service` verb refuses every one.
pub const SYSTEMD_SPECIAL_UNITS: [&str; 27] = [
    "reboot.target",
    "poweroff.target",
    "halt.target",
    "kexec.target",
    "soft-reboot.target",
    "exit.target",
    "systemd-reboot.service",
    "systemd-poweroff.service",
    "systemd-halt.service",
    "systemd-kexec.service",
    "systemd-soft-reboot.service",
    "systemd-exit.service",
    "system-update-cleanup.service",
    "systemd-storagetm.service",
    "systemd-battery-check.service",
    "system-update.target",
    "storage-target-mode.target",
    "initrd.target",
    "sleep.target",
    "suspend.target",
    "hibernate.target",
    "hybrid-sleep.target",
    "suspend-then-hibernate.target",
    "systemd-suspend.service",
    "systemd-hibernate.service",
    "systemd-hybrid-sleep.service",
    "systemd-suspend-then-hibernate.service",
];

/// The transient unit a `go` starts (review P229): the action's identity.
pub fn unit_name(request_id: &str) -> String {
    format!("ud-req-{request_id}.service")
}
