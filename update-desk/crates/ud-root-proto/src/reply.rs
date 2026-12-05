//! What the wrapper writes to standard output: one line, an [`Answer`],
//! sealed for the message it answers ([`crate::seal`], review P226-C1),
//! or, for a refusal before the message is authenticated, plain JSON that
//! the desk does not read.

use serde::{Deserialize, Serialize};

/// Why the wrapper refused. Each is a fixed code; [`Refused::detail`] adds
/// at most a fixed path, never message content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// Standard input exceeds [`crate::MAX_MESSAGE_BYTES`].
    TooLarge,
    /// Not `ud-root/1 <mac>\n<body>`.
    BadFrame,
    /// The HMAC does not match.
    BadMac,
    /// The body is not a message (unknown or duplicate fields included).
    BadJson,
    /// The body is a message, but not its canonical encoding.
    NotCanonical,
    /// An id or field breaks its grammar.
    BadMessage,
    /// The request id breaks its grammar.
    BadRequestId,
    /// The host id is not this host's.
    WrongHost,
    Expired,
    /// Signed further in the future than [`crate::FUTURE_SKEW_SECS`].
    FromFuture,
    /// `expires_at` is not `signed_at` + [`crate::LIFETIME_SECS`].
    BadLifetime,
    UnknownVerb,
    BadArgument,
    /// A service command or bounded status acquisition failed.
    ServiceFailed,
    ServiceReportTooLarge,
    DebInventoryTooLarge,
    /// A fixed executable or directory, or one above it, is not owned by
    /// root or is writable by group or others.
    InsecurePath,
    /// The request key file is missing, unsafe or malformed.
    KeyUnusable,
    /// The host-id file is missing, unsafe or malformed.
    HostIdUnusable,
    /// `act` on an id already claimed.
    Reused,
    /// `record-result`, or a `go` (review P229), for an id with no
    /// request file.
    NoSuchRequest,
    /// `record-result` in a state that takes no result; a `go` (review
    /// P229) for a request that is not *claimed* with a nonce (already
    /// *launching*, *started* or ended, or claimed by an `act` that left
    /// no record).
    BadState,
    /// A `go` (review P229) whose nonce, run id or item id is not the
    /// *claimed* request's.
    NonceMismatch,
    /// `record-result` not running inside the request's own unit.
    NotInUnit,
    /// `record-result` with malformed systemd variables.
    BadResult,
    /// `systemctl show` did not answer.
    UnitQueryFailed,
    /// A service closure reached a device or an unenumerated Following group.
    UnitDeviceUnsupported,
    UnitSocketAcceptUnsupported,
    /// `service`: a job queued anywhere in the manager has a
    /// `JobTimeoutAction` other than `none`, so its timeout could reboot or
    /// stop the host while the request runs. One of [`APPROVAL_REFUSALS`]
    /// (review P286-C1).
    UnitQueuedJobUnsafe,
    /// Arguments other than none or `record-result <id>`.
    BadInvocation,
    Io,
    // The unit check of DESIGN 14.4 *Units an apt change brings in* (PLAN
    // Task 27 Part C1). The detail is the unit file, drop-in, entry or
    // package file concerned, when there is one.
    /// A unit the check judges sets `SuccessAction`, `FailureAction`,
    /// `StartLimitAction` or `JobTimeoutAction` to something other than
    /// `none` or empty, in its unit file or drop-in, or in its `systemctl
    /// show` view: an affected unit, a dependency at any depth inside or
    /// outside the apt check's affected set, or a unit of the `service`
    /// verb's closure (reviews P285-C1, P286-C1). Every value systemd
    /// takes there in system mode (`reboot`, `reboot-force`,
    /// `reboot-immediate`, `poweroff`, `poweroff-force`,
    /// `poweroff-immediate`, `halt`, `halt-force`, `halt-immediate`,
    /// `kexec`, `kexec-force`, `soft-reboot`, `soft-reboot-force`, `exit`,
    /// `exit-force`) reboots, powers off, halts, boots another kernel or
    /// restarts the whole userspace (`exit.target` is `poweroff.target`
    /// outside a container), so the code means *a unit's action can reboot
    /// or stop the host*. Any other value is refused the same way,
    /// conservatively. One of [`APPROVAL_REFUSALS`].
    UnitRebootAction,
    /// A unit the check judges names, or has a dependency naming, a reboot
    /// target or one of systemd's shutdown and special-boot units (any of
    /// their names), in a file or a `systemctl show` view, at any depth
    /// (review P286-C1). One of [`APPROVAL_REFUSALS`].
    UnitRebootDependency,
    /// A drop-in of an exempt shutdown or special-boot unit adds a
    /// dependency (DESIGN 14.13).
    UnitSpecialDropIn,
    /// `service`: a unit of the closure has an `OnSuccessJobMode` or
    /// `OnFailureJobMode` other than `fail`, `replace` or
    /// `replace-irreversibly` (isolate, flush, a dependency-bypassing or an
    /// unknown mode). Its only meaning since review P286-C1: a reboot or
    /// shutdown, by action or by name, is `unit_reboot_action` or
    /// `unit_reboot_dependency` wherever it is found. Not an approval
    /// refusal: Pi's fixes may deal with it.
    UnitUnsafeDependency,
    /// A unit file, drop-in or directory the check cannot read completely.
    UnitUnreadable,
    /// A package of the effect set ships a systemd generator (DESIGN 14.13
    /// bounds the exception for `systemd`).
    UnitGenerator,
    /// `systemctl show` reports `NeedDaemonReload=yes`: its view is not
    /// what systemd would load.
    UnitViewStale,
    /// `systemctl show` reports a unit that failed to load.
    UnitLoadError,
    /// A cap of the check was reached, so it cannot be established.
    UnitCheckLimit,
    /// A downloaded package cannot be read: `dpkg-deb` failed, or its
    /// archive is malformed, too large or has an entry the check refuses.
    DebUnreadable,
    /// A downloaded package is not the effect set's package and version.
    DebMismatch,
    /// dpkg's installed version differs from the effect set's.
    InstalledMismatch,
    /// `dpkg-query` failed or answered something unexpected.
    PackageQueryFailed,
    /// An entry of the search path, on disk or in a package, is a link of
    /// a form the check does not follow (review P151), or a search
    /// directory is reached through a link other than merged `/usr`'s.
    UnitLinkUnsupported,
    // The apt verbs (PLAN Task 27 Part C2a). Reported in an [`Outcome`],
    // since they are found inside the request's unit.
    /// A line of `apt-get -s` that names an action (`Inst`, `Remv`,
    /// `Purg`, `Conf`) breaks the effect-set grammar, a package appears
    /// twice, or the output is not UTF-8 or too large.
    AptOutputUnparsed,
    /// apt or dpkg reported a lock held by another process; the detail is
    /// the lock file when it is one of apt's fixed ones. Also (PLAN Task 27
    /// review P168-C3) `backup` or `restore` finding the backup lock
    /// (`/var/lib/update-desk/backup.lock`) held: neither waits.
    AptLocked,
    /// `apt-get` exited with a failure, or ran past its time bound.
    AptFailed,
    /// The simulation removes a package (`Remv` or `Purg`): `apt-upgrade`
    /// never runs one. Also (reviews P164-C1 to P166-C1) a package of the
    /// set would make another package disappear (every path of its list,
    /// installed or candidate, shipped by that package or listed by a third
    /// one, whatever `Replaces` says; set members included), or conflicts
    /// with an installed package outside the set, which dpkg would remove:
    /// the outcome names that package.
    AptRemoval,
    /// The simulated effect set differs from the signed one.
    EffectSetChanged,
    /// `apt-plan-system` cannot plan the selection without removing a
    /// package; the outcome's `blocked` says what apt would remove and hold
    /// back.
    SystemNeedsDecision,
    /// More packages are pending than one vector holds
    /// ([`crate::verb::MAX_LIST`]).
    SystemVectorTooLarge,
    /// An installed package is an instance of a foreign architecture, which
    /// a vector cannot name.
    SystemVectorMultiarch,
    /// The whole installed set holds more packages than one outcome
    /// carries ([`MAX_INSTALLED_SET`], [`MAX_OUTCOME_BYTES`]).
    InstalledSetTooLarge,
    /// No file in apt's archive cache holds an effect set's candidate.
    DownloadMissing,
    /// More than one file in apt's archive cache could hold an effect set's
    /// candidate (two architectures, say).
    DownloadAmbiguous,
    /// What apt was about to hand dpkg is not the checked transaction
    /// (review P158-C1/C2): another package, version, file or hash, a
    /// removal, a configuration outside the effect set, a hook protocol
    /// below version 3, or input the hook cannot read; or the hook never
    /// ran.
    AptTransactionMismatch,
    /// dpkg has unfinished work: a package half-installed, unpacked,
    /// half-configured, awaiting or pending triggers, or needing
    /// reinstallation, or `dpkg --audit` reports something (review
    /// P158-C2). The outcome names the package when there is one.
    DpkgPendingWork,
    // PLAN Task 27 Part C2b.
    /// `apt-repair`: dpkg's pending packages are not the signed ones.
    PendingSetChanged,
    /// `apt-repair` cannot model this state: a half-installed package or
    /// one needing reinstallation (its files may be partial), or a pending
    /// package `apt-get -f install` would also install. Names the package.
    RepairUnsupported,
    /// `apt-keep`: the named version is not the installed one. `backup`
    /// (PLAN Task 27 Part D1): the package is on disk but not `install ok
    /// installed`, so no version before the run can be recorded for it.
    NotInstalled,
    /// dpkg's trigger interest database (`/var/lib/dpkg/triggers`) cannot
    /// be read completely and strictly: missing, not root's, an entry of
    /// another kind or a link, a line outside its grammar, too large, or
    /// activations not yet incorporated (`Unincorp` not empty), review
    /// P163-C1. The detail is the file concerned.
    TriggerInterestsUnreadable,
    /// A package of the set `Breaks` an installed package outside it (or
    /// something that package provides), which dpkg would deconfigure,
    /// running its `prerm deconfigure` (review P164-C1). Names the package.
    AptDeconfigure,
    // PLAN Task 27 Part D1: the apt kind of `backup` and `restore`.
    /// `backup`: no `.deb` of the package's installed version could be
    /// kept from any source (the saved store, apt's cache, `apt-get
    /// download`, a `dpkg-repack` rebuild), or the package is installed for
    /// two architectures, which one kept file cannot restore. Names it.
    NoRestoreMaterial,
    /// `backup`: the run's backup of the item would exceed 2 GiB, or its
    /// manifest more than [`MAX_COVERED`] packages. Names the package.
    BackupLimit,
    /// `backup` or `restore`: the run's manifest on the host is not the one
    /// the desk named (its SHA-256, or none where one exists).
    ManifestChanged,
    /// `backup` or `restore`: the run's backup cannot be read or verified:
    /// missing (a restore), a manifest that does not parse or is not
    /// exactly as the wrapper writes it, or names another run, item or key;
    /// a kept file missing, or not the bytes or size the manifest names.
    /// The detail is the path. (A directory of the backup store that is not
    /// root's alone is `insecure_path`.)
    BackupUnusable,
    /// Review P325-C4: `backup-keep`'s run has no backup on the host, shown
    /// positively: the item's key directory is there and trusted, and the
    /// run's directory, or its manifest, does not exist. Anything else that
    /// cannot be read is `backup_unusable`.
    BackupGone,
    /// `backup apt` or the apt `restore`: the run's manifest keeps a file
    /// without the architecture installed when it was taken, so no file of
    /// it is relied on. Nothing is changed. Names the package, or for a
    /// restore the kept file.
    ArchitectureUnrecorded,
    /// Review P328 (DESIGN 15.2.8 *Outside package changes between a check
    /// and an action*): under dpkg's frontend lock, before a mutation, a
    /// package of the request's comparison vector is not in the state the
    /// phase permits (another package manager changed it, or the evidence
    /// is not there). Nothing further is run in the request; the outcome
    /// names the package. Detection, not proof that nothing else changed.
    HostChanged,
    /// Review P329-4: apt's hook found dpkg's frontend lock not held by the
    /// request's own `apt-get` (a host setting that disabled apt's locking,
    /// or another holder): exclusion is not established, so nothing is
    /// accepted and dpkg does not run.
    LockNotHeld,
    /// Review P329-7: a unit action's systemd job did not reach an end the
    /// wrapper could confirm while it held dpkg's frontend lock: the unit
    /// may still be changing. The desk treats it as uncertain and sends no
    /// further change.
    ServiceJobUnsettled,
    /// Review P330-5: after the package step, whether apt's hook accepted
    /// the request's transaction (so dpkg may have run) cannot be read:
    /// what the step did is not established. The outcome stays *changed*;
    /// nothing further runs, and the desk treats it as terminal: the run's
    /// next Restore is refused, Accept only.
    AcceptanceUnknown,
    /// `restore`: afterwards, a manifest package does not read its version
    /// before the run as `install ok installed`, or its architecture, a
    /// package the run newly
    /// installed is still on disk, or `dpkg --audit` reports something.
    /// Names the package, or `/usr/bin/dpkg` for the audit.
    RestoreUnverified,
    /// `restore` (review P168-C1): apt would purge a package (a `Purg`
    /// line in the simulation, or apt's configuration as the hook reads it
    /// not saying `APT::Get::Purge` is false), where a restore only
    /// removes. Names the package when there is one.
    AptPurge,
    // PLAN Task 27 Part D2a: the path kind of `backup` and `restore`.
    /// `backup path`: a path the backup may not keep (DESIGN 14.5's refused
    /// paths, [`crate::paths::path_refusal`]), named or found while walking
    /// one (a `.ssh` directory beneath it); or a path that is, holds or lies
    /// within one the run's backup already covers. The detail is the path,
    /// when it is a plain one.
    PathRefused,
    /// `backup path`: an entry the backup cannot keep and restore exactly:
    /// not a regular file, directory or symbolic link (a FIFO, socket or
    /// device), a regular file with more than one link, on another file
    /// system than its backed-up path, a name or link target that is not
    /// UTF-8, or extended attributes beyond their bound. Nothing changes.
    EntryUnsupported,
    /// `backup path` or `restore path`: a backed-up path's parent, or a
    /// directory above it, is not a real directory (a link on the way, or
    /// missing where the path existed before the run), or not root's
    /// alone (owned by root, writable by no group or other). The detail is
    /// the directory.
    PathParentUnusable,
    /// `restore path`: the path's sibling, `<name>.ud-restore-<run>`, holds
    /// the entry an earlier restore of this run set aside, and the path was
    /// changed again since (`discard-replaced` clears it). Either verb: the
    /// entry there is not the one the restore set aside (another inode),
    /// and is left as it is. The detail is the path.
    ReplacedEntry,
    /// `restore path`, `discard-replaced` (review P172-C1, P173-C2):
    /// something occupies a path's sibling, `<name>.ud-restore-<run>`, that
    /// the run's restore record does not account for by inode, or that the
    /// record was removing when a request stopped (ambiguous); `backup path`
    /// and `restore path`: a probe's name, `.ud-probe-<run>-a`, `-b` or
    /// `-c`, is taken. It is left as it is, for the owner. The detail is
    /// the path.
    StagingEntry,
    /// `restore path` (review P172-C7): a destination changed between the
    /// restore's plan and its rename (nothing renamed for it), or a rename
    /// displaced another entry than the one planned (the run's journal then
    /// keeps the step, marked uncertain, and every later restore and
    /// discard of the run refuses so until the owner has looked). The
    /// detail is the path.
    DestinationChanged,
    /// `backup path` and `restore path` (review P173): the file system of
    /// a path's parent lacks `renameat2`'s `RENAME_EXCHANGE` or
    /// `RENAME_NOREPLACE` (`EINVAL`), which a restore's one rename needs.
    /// Nothing is kept or moved. The detail is the directory.
    RestoreUnsupported,
    /// `discard-replaced`, or a restore removing a copy a stopped restore
    /// left (review P174-C2): the entry is larger than one removal may take
    /// (entries, bytes of names, or depth). It stays partly removed, its
    /// record retiring, for the owner to remove. The detail is the
    /// directory where the bound was met.
    RemovalLimit,
    // PLAN Task 27 Part D2b: `npm-global`, the compose verbs and the
    // compose kind of `backup` and `restore`.
    /// `npm-global`: npm exited with a failure, or ran past its time bound.
    NpmFailed,
    /// `npm-global`: afterwards, the package's directory does not hold that
    /// package at that version (its `package.json`), or a bin link npm made
    /// for it has a name the desk cannot cover. The detail is the path.
    NpmUnverified,
    /// The compose verbs and the compose kind: `docker`, or its compose
    /// plugin, exited with a failure or ran past its time bound. In `restore
    /// compose`'s check of a kept tag, Docker's failed inspect comes before
    /// the id comparison: a missing tag is this, not `backup_unusable`
    /// (review P285, flag (b)).
    DockerFailed,
    /// Their output is not what the wrapper reads: JSON of another shape, a
    /// field outside its grammar, a container of another service or
    /// project, or too much of it. In `backup compose`, the status report's
    /// grammar is checked before the per-service support checks, so a
    /// reserved `update-desk-backup/` reference is this, not
    /// `compose_unsupported`. Not a global order (review P286-C3): the
    /// effective configuration's check that each requested service is
    /// present comes earlier, before the project name and the report, and
    /// is `compose_unsupported`.
    DockerOutputUnparsed,
    /// A named service is not in the compose file's effective
    /// configuration, or has an image reference the wrapper does not take;
    /// the compose kind of `backup` also: a service built locally
    /// (`build:`), without an image reference, whose containers run
    /// different images, or whose name or run id cannot form the backup
    /// tag. The detail is the compose file.
    ComposeUnsupported,
    /// Raw Compose input uses syntax or external inputs the preflight cannot accept.
    ComposeInputUnsupported,
    /// The interpolation dotenv file sets a Compose, Docker or runtime control.
    ComposeEnvControl,
    /// The effective configuration differs from the signed backup hash.
    ComposeConfigChanged,
    /// A canonical image reference would have to restore to different image ids.
    ComposeImageConflict,
    /// The structured status outcome would exceed its durable record bound.
    ComposeReportTooLarge,
    // PLAN Task 28 Part B2d: the root read of a user-level item's paths.
    /// `path-read`: the read met one of its bounds (its entries, the bytes
    /// of its files, one file's bytes, or its time,
    /// [`crate::rootread`]); nothing of it is returned. The detail is the
    /// path where it was met.
    ReadLimit,
    /// `path-read`: an entry, or a directory on the way to one, is on a
    /// mount the read cannot judge or will not read through: one root's
    /// mount table does not list, a FUSE or network file system
    /// ([`crate::rootread::unread_fs`]), or an unresolved automount point
    /// (review P233-C2). The detail is the path.
    FileSystemUnsupported,
    /// `file-read` (review P238): the item's account could not read the
    /// path itself: root's account database does not name it exactly once
    /// with a uid other than 0, the install root or the file is not its
    /// own, or a directory on the way is not searchable, or the file not
    /// readable, by it (mode bits and POSIX ACLs). The detail is the path.
    AccountAccessDenied,
    /// `file-read dist-info-held` (review P246-C4): a path the derivation
    /// would list, look at or open is on the denylist the read carries
    /// (the built-in patterns and the owner's), so it is not opened and
    /// nothing is read. The detail is the venv, never the derived path,
    /// which may hold a name read from the host.
    ReadPathDenied,
    /// `apt-upgrade` (DESIGN 15.2.2; PLAN Task 33 Batch 1): a candidate's
    /// origin, resolved again inside the call, is not equivalent to the one
    /// the click froze, or is no longer established
    /// ([`crate::origin::compare`]). Nothing was installed; the outcome
    /// names the package.
    OriginChanged,
}

/// The wrapper's refusals that only the owner's new approval could get
/// past (review P215-C4, **designer's call**; review P285-C1 makes the
/// wrapper and the desk read them from here): `apt_removal` (the change
/// removes a package), `unit_reboot_action` (a unit's action can reboot or
/// stop the host), `unit_reboot_dependency` (a unit it brings in, at any
/// depth, is a reboot target, or a shutdown or special-boot unit) and
/// `unit_queued_job_unsafe` (a queued job's timeout action could; review
/// P286-C1). Pi's update driver stops for the owner's approval on them;
/// other refusals, `unit_unsafe_dependency` (a hook job mode) among them,
/// are left to Pi's fixes.
pub const APPROVAL_REFUSALS: [Refusal; 4] = [
    Refusal::AptRemoval,
    Refusal::UnitRebootAction,
    Refusal::UnitRebootDependency,
    Refusal::UnitQueuedJobUnsafe,
];

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::TooLarge => "too_large",
            Refusal::BadFrame => "bad_frame",
            Refusal::BadMac => "bad_mac",
            Refusal::BadJson => "bad_json",
            Refusal::NotCanonical => "not_canonical",
            Refusal::BadMessage => "bad_message",
            Refusal::BadRequestId => "bad_request_id",
            Refusal::WrongHost => "wrong_host",
            Refusal::Expired => "expired",
            Refusal::FromFuture => "from_future",
            Refusal::BadLifetime => "bad_lifetime",
            Refusal::UnknownVerb => "unknown_verb",
            Refusal::BadArgument => "bad_argument",
            Refusal::ServiceFailed => "service_failed",
            Refusal::ServiceReportTooLarge => "service_report_too_large",
            Refusal::DebInventoryTooLarge => "deb_inventory_too_large",
            Refusal::InsecurePath => "insecure_path",
            Refusal::KeyUnusable => "key_unusable",
            Refusal::HostIdUnusable => "host_id_unusable",
            Refusal::Reused => "reused",
            Refusal::NoSuchRequest => "no_such_request",
            Refusal::BadState => "bad_state",
            Refusal::NonceMismatch => "nonce_mismatch",
            Refusal::NotInUnit => "not_in_unit",
            Refusal::BadResult => "bad_result",
            Refusal::UnitQueryFailed => "unit_query_failed",
            Refusal::UnitDeviceUnsupported => "unit_device_unsupported",
            Refusal::UnitSocketAcceptUnsupported => "unit_socket_accept_unsupported",
            Refusal::UnitQueuedJobUnsafe => "unit_queued_job_unsafe",
            Refusal::BadInvocation => "bad_invocation",
            Refusal::Io => "io",
            Refusal::UnitRebootAction => "unit_reboot_action",
            Refusal::UnitRebootDependency => "unit_reboot_dependency",
            Refusal::UnitSpecialDropIn => "unit_special_drop_in",
            Refusal::UnitUnsafeDependency => "unit_unsafe_dependency",
            Refusal::UnitUnreadable => "unit_unreadable",
            Refusal::UnitGenerator => "unit_generator",
            Refusal::UnitViewStale => "unit_view_stale",
            Refusal::UnitLoadError => "unit_load_error",
            Refusal::UnitCheckLimit => "unit_check_limit",
            Refusal::DebUnreadable => "deb_unreadable",
            Refusal::DebMismatch => "deb_mismatch",
            Refusal::InstalledMismatch => "installed_mismatch",
            Refusal::PackageQueryFailed => "package_query_failed",
            Refusal::UnitLinkUnsupported => "unit_link_unsupported",
            Refusal::AptOutputUnparsed => "apt_output_unparsed",
            Refusal::AptLocked => "apt_locked",
            Refusal::AptFailed => "apt_failed",
            Refusal::AptRemoval => "apt_removal",
            Refusal::EffectSetChanged => "effect_set_changed",
            Refusal::SystemNeedsDecision => "system_needs_decision",
            Refusal::SystemVectorTooLarge => "system_vector_too_large",
            Refusal::SystemVectorMultiarch => "system_vector_multiarch",
            Refusal::InstalledSetTooLarge => "installed_set_too_large",
            Refusal::DownloadMissing => "download_missing",
            Refusal::DownloadAmbiguous => "download_ambiguous",
            Refusal::AptTransactionMismatch => "apt_transaction_mismatch",
            Refusal::DpkgPendingWork => "dpkg_pending_work",
            Refusal::PendingSetChanged => "pending_set_changed",
            Refusal::RepairUnsupported => "repair_unsupported",
            Refusal::NotInstalled => "not_installed",
            Refusal::TriggerInterestsUnreadable => "trigger_interests_unreadable",
            Refusal::AptDeconfigure => "apt_deconfigure",
            Refusal::NoRestoreMaterial => "no_restore_material",
            Refusal::BackupLimit => "backup_limit",
            Refusal::ManifestChanged => "manifest_changed",
            Refusal::BackupUnusable => "backup_unusable",
            Refusal::BackupGone => "backup_gone",
            Refusal::ArchitectureUnrecorded => "architecture_unrecorded",
            Refusal::HostChanged => "host_changed",
            Refusal::LockNotHeld => "lock_not_held",
            Refusal::ServiceJobUnsettled => "service_job_unsettled",
            Refusal::AcceptanceUnknown => "acceptance_unknown",
            Refusal::RestoreUnverified => "restore_unverified",
            Refusal::AptPurge => "apt_purge",
            Refusal::PathRefused => "path_refused",
            Refusal::EntryUnsupported => "entry_unsupported",
            Refusal::PathParentUnusable => "path_parent_unusable",
            Refusal::ReplacedEntry => "replaced_entry",
            Refusal::StagingEntry => "staging_entry",
            Refusal::DestinationChanged => "destination_changed",
            Refusal::RestoreUnsupported => "restore_unsupported",
            Refusal::RemovalLimit => "removal_limit",
            Refusal::NpmFailed => "npm_failed",
            Refusal::NpmUnverified => "npm_unverified",
            Refusal::DockerFailed => "docker_failed",
            Refusal::DockerOutputUnparsed => "docker_output_unparsed",
            Refusal::ComposeUnsupported => "compose_unsupported",
            Refusal::ComposeInputUnsupported => "compose_input_unsupported",
            Refusal::ComposeEnvControl => "compose_env_control",
            Refusal::ComposeConfigChanged => "compose_config_changed",
            Refusal::ComposeImageConflict => "compose_image_conflict",
            Refusal::ComposeReportTooLarge => "compose_report_too_large",
            Refusal::ReadLimit => "read_limit",
            Refusal::FileSystemUnsupported => "file_system_unsupported",
            Refusal::AccountAccessDenied => "account_access_denied",
            Refusal::ReadPathDenied => "read_path_denied",
            Refusal::OriginChanged => "origin_changed",
        }
    }
}

/// A request's state as the wrapper reports it (DESIGN 14.4 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// `status`: no request file.
    Unknown,
    /// Claimed by an `act`, never started: `act`'s own answer, with the
    /// claim nonce (review P229), and `status`'s while no `go` has
    /// started it. Inert: only a `go` naming the nonce starts the unit.
    Claimed,
    /// `go`'s answer once it submitted the unit.
    Started,
    /// *Launching* or *started*, the unit loaded.
    Running,
    /// The only state that means the action did not run.
    CancelledBeforeStart,
    StoppedAfterStart,
    Ended,
    /// *Launching* or *started*, the unit gone and no result record; or a
    /// state file that cannot be read, its unit confirmed gone (review
    /// P322-C1). The action may have run; it runs no more.
    Interrupted,
    /// Review P322-C1: the state file cannot be read and the unit is still
    /// there, or cannot be checked: the action may still be running.
    /// Never an end.
    Uncertain,
}

/// What systemd passed to `record-result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRecord {
    pub service_result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<String>,
}

impl ResultRecord {
    /// Every field within systemd's grammar for it.
    pub fn valid(&self) -> bool {
        use crate::grammar::{exit_code_ok, exit_status_ok, service_result_ok};
        service_result_ok(&self.service_result)
            && self.exit_code.as_deref().is_none_or(exit_code_ok)
            && self.exit_status.as_deref().is_none_or(exit_status_ok)
    }
}

/// A chunk of the action's output file (DESIGN 14.4 §2): the bytes from
/// `from`, the offset the desk asked for in its signed message, echoed;
/// exactly `min(MAX_OUTPUT_BYTES, total − from)` of them. Not redacted:
/// the desk keeps every byte it received from offset 0, checks each chunk
/// against what it holds, and redacts the whole from the start (review
/// P146).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub from: u64,
    /// The bytes, as lower-case hex: the output need not be UTF-8, and the
    /// desk compares bytes exactly.
    pub bytes: String,
    /// The file's size when it was read.
    pub total: u64,
}

/// The wrapper that answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperId {
    pub version: String,
    /// The SHA-256 of the file at [`crate::WRAPPER_PATH`], in `status`
    /// answers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The verbs whose package step installs through apt and the `apt-verify`
/// hook (PLAN Task 27 Parts C2a, C2b; the apt `restore`, Part D1).
pub const INSTALLING_VERBS: [&str; 5] = [
    "apt-upgrade",
    "apt-install",
    "apt-repair",
    "restore",
    "apt-upgrade-system",
];

/// A package at a version: one of dpkg's pending packages (`apt-repair`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageVersion {
    pub package: String,
    pub version: String,
}

/// One package of a `deb-installed` read (review P226): dpkg's record of
/// it, read as root by `dpkg-query --show` with fixed arguments. `status`
/// is dpkg's `db:Status-Abbrev`, three characters (desired, status,
/// error flag; `ii ` is installed and healthy), and `version` its
/// `Version`; both absent for a package dpkg does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledDeb {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl InstalledDeb {
    /// As the wrapper writes it: a known package has a status of dpkg's
    /// alphabet (and a version, which dpkg may leave empty for a package
    /// not installed); an unknown one has neither.
    pub fn valid(&self) -> bool {
        let status_ok = |a: &str| {
            let b = a.as_bytes();
            b.len() == 3
                && b"uihrp".contains(&b[0])
                && b"ncHUFWti".contains(&b[1])
                && b" R".contains(&b[2])
        };
        crate::grammar::deb_package_ok(&self.package)
            && match (&self.status, &self.version) {
                (None, None) => true,
                (Some(st), v) => {
                    status_ok(st) && v.as_deref().is_none_or(crate::grammar::deb_version_ok)
                }
                (None, Some(_)) => false,
            }
    }

    /// The installed version, only when dpkg says the package is
    /// installed and healthy (`ii `), as the checker's `dpkg_status`
    /// parser reads one.
    pub fn healthy_version(&self) -> Option<&str> {
        (self.status.as_deref() == Some("ii "))
            .then_some(self.version.as_deref())
            .flatten()
    }
}

/// Sorted by package, each once, every name and version within its
/// grammar, at most [`crate::verb::MAX_LIST`].
pub fn package_versions_ok(v: &[PackageVersion]) -> bool {
    v.len() <= crate::verb::MAX_LIST
        && v.windows(2).all(|w| w[0].package < w[1].package)
        && v.iter().all(|p| {
            crate::grammar::deb_package_ok(&p.package) && crate::grammar::deb_version_ok(&p.version)
        })
}

/// What `apt-keep` did with one package (PLAN Task 27 Part C2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepResult {
    /// Downloaded, confirmed and moved into the store.
    Saved,
    /// The store already held this version, its hash confirmed.
    AlreadySaved,
    /// Not saved: the store would exceed its limit even after eviction, or
    /// its size became unknown after a failure (review P162-C2).
    NoRoom,
    /// Not saved: no configured repository offers this version.
    NotOffered,
    /// Not saved: the download was not this package and version, or not a
    /// root-owned regular file no group or other can write.
    Unconfirmed,
}

/// One package of an `apt-keep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub package: String,
    pub version: String,
    pub result: KeepResult,
    /// The saved file's SHA-256, for `saved` and `already_saved` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl Kept {
    pub fn valid(&self) -> bool {
        let stored = matches!(self.result, KeepResult::Saved | KeepResult::AlreadySaved);
        crate::grammar::deb_package_ok(&self.package)
            && crate::grammar::deb_version_ok(&self.version)
            && match &self.sha256 {
                Some(h) => {
                    stored
                        && h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }
                None => !stored,
            }
    }
}

/// Where a kept `.deb` came from (DESIGN 14.13's order; PLAN Task 27 Part
/// D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebSource {
    /// `apt-keep`'s saved copy in `/var/lib/update-desk/debs/`.
    Saved,
    /// apt's archive cache.
    Cache,
    /// `apt-get download` from a configured repository.
    Download,
    /// Rebuilt from the installed files by `dpkg-repack`: its SHA-256 is
    /// not the archive's (DESIGN 14.13, *rebuilt*).
    Rebuilt,
}

/// A kept `.deb` as the desk sees it: its SHA-256, size and source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptDeb {
    pub sha256: String,
    pub size: u64,
    pub source: DebSource,
    /// The installed package's `Architecture`, which the kept file has too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
}

/// One package the run's backup covers: its version before the run with
/// its kept `.deb`, or *absent* (no version, no file): newly installed by
/// the run, so a restore removes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Covered {
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deb: Option<KeptDeb>,
}

impl Covered {
    /// A version exactly with a kept file; every field in its grammar.
    pub fn valid(&self) -> bool {
        crate::grammar::deb_package_ok(&self.package)
            && self
                .version
                .as_deref()
                .is_none_or(crate::grammar::deb_version_ok)
            && self.version.is_some() == self.deb.is_some()
            && self.deb.as_ref().is_none_or(|d| {
                crate::grammar::sha256_ok(&d.sha256)
                    && d.architecture
                        .as_deref()
                        .is_none_or(crate::grammar::deb_arch_ok)
            })
    }

    /// The kept file was rebuilt, not the archive's.
    pub fn rebuilt(&self) -> bool {
        self.deb
            .as_ref()
            .is_some_and(|d| d.source == DebSource::Rebuilt)
    }
}

/// The most packages one run's apt backup covers (**designer's call**:
/// the largest effect set, [`crate::message::MAX_EFFECTS`]).
pub const MAX_COVERED: usize = crate::message::MAX_EFFECTS;

/// What a backed-up path was before the run (PLAN Task 27 Part D2a).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    File,
    Directory,
    Symlink,
}

/// One path the run's backup covers, as the desk sees it (DESIGN 14.5:
/// "sizes and hashes only"): what it was before the run, or *absent* (no
/// kind: it did not exist, so a restore removes it), how many entries it
/// held (itself included) and the bytes of its regular files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoveredPath {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PathKind>,
    pub entries: u64,
    pub size: u64,
}

impl CoveredPath {
    /// The path in its grammar; absent with nothing, a file or link as one
    /// entry, a directory as at least one; bytes only in a file or a
    /// directory.
    pub fn valid(&self) -> bool {
        crate::grammar::backup_path_ok(&self.path)
            && match self.kind {
                None => self.entries == 0 && self.size == 0,
                Some(PathKind::File) => self.entries == 1,
                Some(PathKind::Symlink) => self.entries == 1 && self.size == 0,
                Some(PathKind::Directory) => self.entries >= 1,
            }
    }
}

/// The most paths one run's backup of one item covers (**designer's
/// call**, PLAN Task 27 Part D2a: a card's 32 backup paths and the kind's
/// own, with room).
pub const MAX_RUN_PATHS: usize = 128;

/// Sorted, each once, every one in its grammar, none within another, at
/// most [`MAX_RUN_PATHS`].
pub fn path_list_ok(paths: &[&str]) -> bool {
    paths.len() <= MAX_RUN_PATHS
        && paths.windows(2).all(|w| w[0] < w[1])
        && paths.iter().all(|p| crate::grammar::backup_path_ok(p))
        && !paths
            .iter()
            .any(|a| paths.iter().any(|b| a != b && crate::paths::within(b, a)))
}

/// One service's kept image in the run's backup (PLAN Task 27 Part D2b;
/// DESIGN 14.5's `container` row): the image reference its effective
/// configuration named before the run, and the image id kept under the tag
/// [`crate::kinds::backup_image_tag`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoveredImage {
    pub service: String,
    pub reference: String,
    pub image_id: String,
}

impl CoveredImage {
    pub fn valid(&self) -> bool {
        crate::grammar::compose_service_ok(&self.service)
            && crate::kinds::docker_component_ok(&self.service)
            && crate::kinds::image_reference_ok(&self.reference)
            && crate::kinds::image_id_ok(&self.image_id)
    }
}

/// The compose kind of the run's backup (PLAN Task 27 Part D2b): the
/// item's compose file, the env files its effective configuration names
/// (and the project's `.env`, where there is one), which the desk covers as
/// paths with the compose file itself (DESIGN 14.5: "the compose file and
/// every env file it names, as backup paths"), and each kept image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoveredCompose {
    pub file: String,
    pub config_sha256: String,
    pub env_files: Vec<String>,
    pub images: Vec<CoveredImage>,
}

/// The most env files one compose kind reports (**designer's call**).
pub const MAX_ENV_FILES: usize = 64;

impl CoveredCompose {
    /// The file and the env files in the backup path grammar, sorted, each
    /// once, the compose file not among them; one to [`crate::verb::MAX_LIST`]
    /// images, sorted by service, each once.
    pub fn valid(&self) -> bool {
        crate::grammar::backup_path_ok(&self.file)
            && crate::grammar::sha256_ok(&self.config_sha256)
            && self.env_files.len() <= MAX_ENV_FILES
            && self.env_files.windows(2).all(|w| w[0] < w[1])
            && self
                .env_files
                .iter()
                .all(|e| crate::grammar::backup_path_ok(e) && *e != self.file)
            && !self.images.is_empty()
            && self.images.len() <= crate::verb::MAX_LIST
            && self.images.windows(2).all(|w| w[0].service < w[1].service)
            && self.images.iter().all(CoveredImage::valid)
            && crate::kinds::image_assignments_ok(&self.images)
    }

    /// The paths a restore needs back before the images (the compose file
    /// and its env files), sorted.
    pub fn paths(&self) -> Vec<String> {
        let mut v: Vec<String> = std::iter::once(self.file.clone())
            .chain(self.env_files.iter().cloned())
            .collect();
        v.sort();
        v
    }
}

/// What `npm-global` installed (PLAN Task 27 Part D2b): the package and the
/// version its `package.json` reads afterwards, and every bin link in the
/// prefix's `bin` directory that points into the package's directory,
/// sorted (what the desk compares with the run's covered set, DESIGN 14.5
/// *Coverage*).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmReport {
    pub package: String,
    pub version: String,
    pub bin_links: Vec<String>,
}

/// The most bin links one `npm-global` reports (**designer's call**).
pub const MAX_BIN_LINKS: usize = 256;

impl NpmReport {
    pub fn valid(&self) -> bool {
        let bin_dir = format!("{}/bin/", crate::kinds::NPM_PREFIX);
        crate::grammar::npm_package_ok(&self.package)
            && crate::grammar::npm_version_ok(&self.version)
            && self.bin_links.len() <= MAX_BIN_LINKS
            && self.bin_links.windows(2).all(|w| w[0] < w[1])
            && self.bin_links.iter().all(|l| {
                l.strip_prefix(&bin_dir)
                    .is_some_and(crate::kinds::npm_bin_name_ok)
            })
    }
}

/// A published port, as `docker inspect` reports it (PLAN Task 27 Part
/// D2b): host address, host port, protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingReport {
    pub host_ip: String,
    pub host_port: u16,
    pub protocol: String,
}

impl BindingReport {
    pub fn valid(&self) -> bool {
        self.host_ip.parse::<std::net::IpAddr>().is_ok()
            && self.host_port > 0
            && matches!(self.protocol.as_str(), "tcp" | "udp" | "sctp")
    }
}

/// One container of a service (DESIGN 14.4's `compose-status` row): id,
/// state, start time, restart count, health status and whether an
/// effective health check exists, image id, and published bindings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerReport {
    pub id: String,
    pub state: String,
    pub started_at: String,
    pub restart_count: u32,
    /// `starting`, `healthy` or `unhealthy`, only with a health check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,
    /// The container's effective configuration has a health check (one
    /// the compose file disables, `NONE`, counts as none).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub healthcheck: bool,
    pub image_id: String,
    pub bindings: Vec<BindingReport>,
}

/// The most bindings one container reports (**designer's call**).
pub const MAX_BINDINGS: usize = 64;

/// Docker's container states.
pub const CONTAINER_STATES: [&str; 7] = [
    "created",
    "running",
    "paused",
    "restarting",
    "removing",
    "exited",
    "dead",
];

/// A start time as Docker writes it (RFC 3339, nanoseconds):
/// `[0-9TZ:.+-]`, 1 to 40 bytes, a digit first.
pub fn docker_time_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && b[0].is_ascii_digit()
        && b.iter()
            .all(|c| c.is_ascii_digit() || b"TZ:.+-".contains(c))
}

impl ContainerReport {
    pub fn valid(&self) -> bool {
        crate::kinds::container_id_ok(&self.id)
            && CONTAINER_STATES.contains(&self.state.as_str())
            && docker_time_ok(&self.started_at)
            && self.health.as_deref().is_none_or(|h| {
                self.healthcheck && matches!(h, "starting" | "healthy" | "unhealthy")
            })
            && crate::kinds::image_id_ok(&self.image_id)
            && self.bindings.len() <= MAX_BINDINGS
            && self.bindings.iter().all(BindingReport::valid)
    }
}

/// One service of `compose-status`: what its effective configuration says
/// (image reference, `build:`, `deploy.replicas`, `scale`) and every
/// container `ps --all` lists for it, stopped ones included, sorted by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceReport {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub build: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deploy_replicas: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    pub containers: Vec<ContainerReport>,
    /// The image id `image` names on the host now (`docker image inspect
    /// <image>`, PLAN Task 28 Part B2c): what an update pulled, which each
    /// container must run (DESIGN 14.13 *The installed image*). Only with
    /// `image`; `None` when the host has no image under that reference (or
    /// Docker could not say). Left out when `None`, so earlier reports keep
    /// their bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_id: Option<String>,
    /// The repository digests Docker records for that image (`docker image
    /// inspect`'s `RepoDigests`, read as root; review P225-C1): each
    /// `<repository>@sha256:<hex>`, the digest of the manifest a pull
    /// resolved (for a multi-platform image, its index's), which the desk
    /// holds to the click's target digest. Only with `image_id`; sorted,
    /// each once, at most [`MAX_REPO_DIGESTS`]. Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repo_digests: Vec<String>,
}

/// The most containers one `compose-status` reports, all services
/// together (**designer's call**).
pub const MAX_CONTAINERS: usize = 512;

/// The most repository digests one service's image reports
/// (**designer's call**).
pub const MAX_REPO_DIGESTS: usize = 64;

/// A repository digest as Docker records it: an image reference naming
/// its manifest by digest, `<repository>@sha256:<64 hex>`, with no tag.
pub fn repo_digest_ok(s: &str) -> bool {
    crate::kinds::is_digest_reference(s)
        && crate::kinds::canonical_image_reference(s).is_some()
        && s.rsplit_once('@').is_some_and(|(name, _)| {
            let slash = name.rfind('/');
            name.rfind(':').is_none_or(|c| slash.is_some_and(|s| c < s))
        })
}

impl ServiceReport {
    pub fn valid(&self) -> bool {
        crate::grammar::compose_service_ok(&self.name)
            && self
                .image
                .as_deref()
                .is_none_or(crate::kinds::image_reference_ok)
            && self.containers.windows(2).all(|w| w[0].id < w[1].id)
            && self.containers.iter().all(ContainerReport::valid)
            && self
                .image_id
                .as_deref()
                .is_none_or(|i| self.image.is_some() && crate::kinds::image_id_ok(i))
            && (self.repo_digests.is_empty() || self.image_id.is_some())
            && self.repo_digests.len() <= MAX_REPO_DIGESTS
            && self.repo_digests.windows(2).all(|w| w[0] < w[1])
            && self.repo_digests.iter().all(|d| repo_digest_ok(d))
    }
}

/// What `compose-status` read (PLAN Task 27 Part D2b; DESIGN 14.4's table):
/// the host's Compose version (`docker compose version --short`, from which
/// the checker judges `up --pull never`), and each named service, sorted.
/// Only reads; the checker's acquisition of it is Part D2c's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeReport {
    pub version: String,
    pub services: Vec<ServiceReport>,
    /// The env inputs the compose file's effective configuration names,
    /// the project's sibling `.env` always among them (present or not), as
    /// `backup compose` requires them covered (PLAN Task 28 Part B2c: the
    /// desk backs them up as paths first). Paths only, sorted, each once;
    /// never their contents. Left out when empty, so earlier reports keep
    /// their bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_files: Vec<String>,
}

impl ComposeReport {
    pub fn valid(&self) -> bool {
        let containers: usize = self.services.iter().map(|s| s.containers.len()).sum();
        crate::kinds::compose_version_ok(&self.version)
            && !self.services.is_empty()
            && self.services.len() <= crate::verb::MAX_LIST
            && self.services.windows(2).all(|w| w[0].name < w[1].name)
            && self.services.iter().all(ServiceReport::valid)
            && containers <= MAX_CONTAINERS
            && self
                .services
                .iter()
                .flat_map(|s| &s.containers)
                .map(|c| &c.id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == containers
            && self.env_files.len() <= MAX_ENV_FILES
            && self.env_files.windows(2).all(|w| w[0] < w[1])
            && self
                .env_files
                .iter()
                .all(|e| crate::grammar::backup_path_ok(e))
    }
}

/// What a finished `backup apt` reports: the SHA-256 of the run's manifest
/// as it now stands, which the next `backup` and the `restore` name, and
/// every package it covers, sorted, each once; and (PLAN Task 27 Part D2a,
/// `backup path`) every path it covers, sorted, each once.
///
/// `unconfirmed` (review P168-C4, P169-C2): the commit of this manifest is
/// not confirmed: the report is the request's intent record (written
/// before the rename, so a worker that stopped after it leaves it as the
/// outcome), or the rename happened but its directory could not be synced.
/// The request's `status` reconciles it with the run's manifest once the
/// request is no longer running (confirmed, or a refusal if the manifest is
/// unchanged), and the desk signs nothing on the run's backup or packages
/// meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupReport {
    pub manifest_sha256: String,
    pub packages: Vec<Covered>,
    /// Left out when empty, so an apt-only report is the bytes Part D1
    /// wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<CoveredPath>,
    /// The compose kind (PLAN Task 27 Part D2b); left out when there is
    /// none, so the earlier parts' reports keep their bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<CoveredCompose>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
}

impl BackupReport {
    pub fn valid(&self) -> bool {
        let paths: Vec<&str> = self.paths.iter().map(|p| p.path.as_str()).collect();
        crate::grammar::sha256_ok(&self.manifest_sha256)
            && self.packages.len() <= MAX_COVERED
            && self
                .packages
                .windows(2)
                .all(|w| w[0].package < w[1].package)
            && self.packages.iter().all(Covered::valid)
            && path_list_ok(&paths)
            && self.paths.iter().all(CoveredPath::valid)
            && self.compose.as_ref().is_none_or(CoveredCompose::valid)
    }
}

/// The largest outcome record the wrapper reads or the desk accepts.
pub const MAX_OUTCOME_BYTES: usize = 512 * 1024;

/// The most packages a `deb-installed` of the whole installed set names.
pub const MAX_INSTALLED_SET: usize = 16384;

/// What an apt verb's step inside the request's unit concluded (PLAN Task
/// 27 Part C2a). `status` and `cancel` return it once written.
///
/// - `effect_set`: the set `apt-get -s` gave (`apt-plan`, `apt-upgrade`),
///   sorted and canonical, also when the step then stopped.
/// - `changed`: `apt-upgrade` only, set once the package step (`apt-get
///   install` without `-s`) is about to start.
/// - `complete`: the step's last word. The only incomplete outcome is the
///   one `apt-upgrade` writes just before the package step, so a step
///   killed during it reads as changed. Only a complete outcome without
///   `changed` says nothing was installed.
/// - `refused`: why the step stopped; none, it finished.
/// - `parser_mismatch`: the live check after the package step refused,
///   with its refusal in `refused` (DESIGN 14.4: a parser mismatch; the
///   desk sends the item to restore).
/// - `package`: the package a refusal is about, where its detail cannot
///   name it (`dpkg_pending_work`, `apt_transaction_mismatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub verb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_set: Option<Vec<crate::message::Effect>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parser_mismatch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// `apt-plan-repair` and `apt-repair`: dpkg's pending packages, at the
    /// versions it recorded (PLAN Task 27 Part C2b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Vec<PackageVersion>>,
    /// `apt-keep`: each package's result, in the request's order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Vec<Kept>>,
    /// `backup`, finished: the run's manifest and what it covers (PLAN
    /// Task 27 Part D1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupReport>,
    /// `restore path` and `discard-replaced` (PLAN Task 27 Part D2a): the
    /// paths whose destination the step changed (a restore: replaced, put
    /// back or moved aside; its provisional record, the ones it is about to
    /// change), or whose kept-aside entry it removed, sorted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// `npm-global`, finished (PLAN Task 27 Part D2b): what it installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<NpmReport>,
    /// `compose-status`, finished: what it read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<ComposeReport>,
    /// `restore compose`: the services whose kept image it put back (its
    /// provisional record, the ones it is about to), sorted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<String>>,
    /// Part D2c: system service state and its TCP/UDP listeners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<crate::SystemServiceReport>,
    /// Part D2c: verified inventory, restricted to the requested packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_debs: Option<Vec<crate::SavedDeb>>,
    /// `deb-installed` (review P226): dpkg's record of each requested
    /// package, sorted, each once; with none requested, of every package
    /// dpkg records but the not-installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<Vec<InstalledDeb>>,
    /// `path-read` (PLAN Task 28 Part B2d): each requested path's record,
    /// sorted by path, each once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<Vec<crate::rootread::PathDigest>>,
    /// `file-read` (PLAN Task 28 Part B2d, second slice): the bytes of the
    /// file a user-level item's version reader reads, as root read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<crate::rootread::FileContent>,
    /// `apt-plan` finished, and `apt-upgrade` past its origin check (PLAN
    /// Task 33 Batch 1; DESIGN 15.2.2): each requested package's candidate
    /// origin, sorted by package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origins: Option<Vec<crate::origin::AptOrigin>>,
    /// `journal-read` (PLAN Task 33 Batch 1; DESIGN 15.2.8 step 5): the
    /// unit's journal since the time asked, bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<JournalText>,
    /// `host-facts` (PLAN Task 33 Batch 2; DESIGN 15.2.8 step 5): the
    /// host's facts for the incident record's host part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostFacts>,
    /// `proc-read` (PLAN Task 33 Batch 3; DESIGN 15.2.7): the processes
    /// found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessReport>,
    /// Review P329's ruling (b) and P330-3: each attempt at a unit action's
    /// judgement that the wrapper refused before submitting anything, in
    /// order, the last one included: every one but the last a view that
    /// moved or a unit query that failed (each then judged again); empty
    /// when the first attempt stood.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retries: Vec<Refused>,
    /// Review P331-1: a unit action's walked units (each one's canonical
    /// `Id`), recorded before it is submitted: the units whose jobs a
    /// recovery waits for when the request did not end with a complete
    /// outcome. Sorted, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub job_units: Vec<String>,
    /// When `apt-plan-system` refused `system_needs_decision`: what apt
    /// would remove, and the selected packages it cannot upgrade without a
    /// removal or a package no source has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Blocked>,
    /// `service restart-check`: what it concluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<Box<crate::RestartJudgment>>,
}

/// What a selection's plan would remove and hold back, each sorted, each
/// once, every name a package's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blocked {
    pub remove: Vec<String>,
    pub held_back: Vec<String>,
}

impl Blocked {
    pub fn valid(&self) -> bool {
        let ok = |v: &[String]| {
            v.len() <= crate::verb::MAX_LIST
                && v.windows(2).all(|w| w[0] < w[1])
                && v.iter().all(|p| crate::grammar::deb_package_ok(p))
        };
        ok(&self.remove)
            && ok(&self.held_back)
            && !(self.remove.is_empty() && self.held_back.is_empty())
    }
}

/// Review P331-1: the most walked units an outcome records.
pub const MAX_JOB_UNITS: usize = 4096;

/// A systemd unit's name as `systemctl` prints it: 1 to 255 printable
/// ASCII bytes, no `/`, with a type suffix (`-.mount`, the root's, starts
/// with `-`).
pub fn unit_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
        && s.rsplit_once('.')
            .is_some_and(|(stem, kind)| !stem.is_empty() && !kind.is_empty())
}

/// Review P330-3: the most attempts at a unit action's judgement, so the
/// most refusals `retries` records.
pub const MAX_RETRIES: usize = 4;

/// The most processes one `proc-read` names (**designer's call**).
pub const MAX_PROCESSES: usize = 16;

/// What `proc-read` found (PLAN Task 33 Batch 3): the path asked, and the
/// processes of the host's own root whose executable is it, or lies under
/// it (a directory), sorted, at most [`MAX_PROCESSES`]. A process running
/// an executable since replaced or removed, or in another root (a
/// container), is never one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessReport {
    pub path: String,
    pub pids: Vec<u32>,
}

impl ProcessReport {
    pub fn valid(&self) -> bool {
        self.pids.len() <= MAX_PROCESSES
            && self.pids.windows(2).all(|w| w[0] < w[1])
            && self.pids.iter().all(|p| *p > 0)
    }
}

/// At most this many bytes of one host fact's text: `/etc/os-release`, or
/// `dpkg --audit`'s report (**designer's call**).
pub const MAX_HOST_FACT_BYTES: usize = 16 * 1024;

/// A bounded text, and whether it was cut at [`MAX_HOST_FACT_BYTES`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactText {
    pub text: String,
    pub cut: bool,
}

impl FactText {
    pub fn valid(&self) -> bool {
        self.text.len() <= MAX_HOST_FACT_BYTES
    }
}

/// What `host-facts` read (PLAN Task 33 Batch 2): each fact, or `None`
/// where it could not be read. The wrapper's own version is the answer's
/// ([`Answer::wrapper`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFacts {
    /// `/etc/os-release`.
    pub os_release: Option<FactText>,
    /// `/proc/sys/kernel/osrelease`, trimmed.
    pub kernel: Option<String>,
    /// `/proc/sys/kernel/random/boot_id`, trimmed.
    pub boot_id: Option<String>,
    /// Bytes free for unprivileged use on `/` and on `/var`.
    pub root_free_bytes: Option<u64>,
    pub var_free_bytes: Option<u64>,
    /// `dpkg --audit`'s report (empty when dpkg has nothing to finish).
    pub dpkg_audit: Option<FactText>,
    /// Review P320-C7: each fact not collected, and why (in the order of
    /// the fields); a fact is collected exactly when it is not here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FactFailure>,
}

/// A host fact `host-facts` could not collect (review P320-C7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactFailure {
    /// `os_release`, `kernel`, `boot_id`, `root_free_bytes`,
    /// `var_free_bytes` or `dpkg_audit`.
    pub fact: String,
    pub reason: String,
}

/// The facts [`HostFacts`] names, in order.
pub const HOST_FACTS: [&str; 6] = [
    "os_release",
    "kernel",
    "boot_id",
    "root_free_bytes",
    "var_free_bytes",
    "dpkg_audit",
];

impl HostFacts {
    pub fn valid(&self) -> bool {
        let short = |s: &Option<String>| {
            s.as_ref()
                .is_none_or(|s| s.len() <= 256 && !s.chars().any(char::is_control))
        };
        let missing = [
            self.os_release.is_none(),
            self.kernel.is_none(),
            self.boot_id.is_none(),
            self.root_free_bytes.is_none(),
            self.var_free_bytes.is_none(),
            self.dpkg_audit.is_none(),
        ];
        let named: Vec<&str> = self.failed.iter().map(|f| f.fact.as_str()).collect();
        let expected: Vec<&str> = HOST_FACTS
            .iter()
            .zip(missing)
            .filter(|(_, m)| *m)
            .map(|(f, _)| *f)
            .collect();
        self.os_release.as_ref().is_none_or(FactText::valid)
            && self.dpkg_audit.as_ref().is_none_or(FactText::valid)
            && short(&self.kernel)
            && short(&self.boot_id)
            && named == expected
            && self
                .failed
                .iter()
                .all(|f| !f.reason.is_empty() && f.reason.len() <= 256)
    }
}

/// At most this many bytes of journal text in one `journal-read`
/// (**designer's call**).
pub const MAX_JOURNAL_BYTES: usize = 64 * 1024;

/// What `journal-read` read: the unit, the text (UTF-8, lossily), and
/// whether the text was cut at [`MAX_JOURNAL_BYTES`] (DESIGN 15.2.8: each
/// text part records whether it is complete).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalText {
    pub unit: String,
    pub since: i64,
    pub text: String,
    pub cut: bool,
}

impl JournalText {
    pub fn valid(&self) -> bool {
        crate::grammar::service_unit_ok(&self.unit)
            && self.since > 0
            && self.text.len() <= MAX_JOURNAL_BYTES
    }
}

impl Outcome {
    /// Whether the wrapper can have written this outcome (review P158-C3:
    /// each verb's writer's invariants, not only the fields' grammars):
    ///
    /// - every verb: an effect set, when present, in its canonical shape; a
    ///   refusal's detail a plain absolute path; a `package` only with a
    ///   refusal, a Debian package name; a parser mismatch only on a
    ///   complete, changed `apt-upgrade` with a refusal;
    /// - `apt-refresh`: complete, unchanged, no effect set;
    /// - `apt-plan`: complete, unchanged; finished (no refusal), it carries
    ///   its effect set, explicitly even when empty;
    /// - `apt-upgrade`, `apt-install`: changed exactly when it carries a
    ///   non-empty effect set without a removal and the package step began;
    ///   so finished, it is changed; unchanged, it has a refusal and is
    ///   complete; incomplete only as the record before the package step
    ///   (changed, no refusal);
    /// - `apt-plan-install` as `apt-plan`; `apt-plan-repair` likewise, its
    ///   finished outcome carrying both its effect set and `pending`;
    /// - `apt-repair`: as `apt-upgrade`, but changed it carries its effect
    ///   set (without a removal, possibly empty) and `pending`, not both
    ///   empty (PLAN Task 27 Part C2b);
    /// - `apt-keep`: complete, unchanged, no effect set; finished, it
    ///   carries `kept`, one valid result per package;
    /// - `backup` (PLAN Task 27 Part D1): complete, unchanged, no effect
    ///   set; exactly one of a refusal and its report;
    /// - `restore`: its effect set may hold removals (the packages the run
    ///   newly installed); changed exactly when that set is non-empty and
    ///   the package step began, as `apt-upgrade`; unchanged, it is
    ///   complete with a refusal, or finished with an empty set (nothing to
    ///   restore);
    /// - `restore path` (PLAN Task 27 Part D2a): `paths` and no effect set;
    ///   changed exactly when `paths` is not empty (the incomplete record
    ///   before its first rename, or the paths it changed); unchanged, it is
    ///   complete with an empty list, refused or not;
    /// - `discard-replaced`: no effect set, `paths` (those whose kept-aside
    ///   entry it removed, or whose journalled step it repaired), changed
    ///   exactly when not empty, incomplete only as the record before it
    ///   removes anything (review P172-C4); or refused, unchanged, without
    ///   `paths`;
    /// - `npm-global` (PLAN Task 27 Part D2b): no effect set; incomplete
    ///   only as the record before npm runs (changed, no refusal);
    ///   finished, changed with its `npm` report; refused, complete, changed
    ///   or not (npm may have run), without a report;
    /// - `compose-status`: complete, unchanged, no effect set, exactly one
    ///   of a refusal and its `compose` report;
    /// - `compose-pull`, `compose-up`: no effect set; incomplete only as the
    ///   record before `docker` runs (changed, no refusal); finished,
    ///   changed; refused, complete, changed or not;
    /// - `restore compose`: `services` and neither an effect set nor
    ///   `paths`, the same rule as `restore path`'s with `services`;
    /// - `pending` only on the repair verbs, `kept` only on `apt-keep`,
    ///   `backup` only on `backup`, `paths` only on these two, `npm` only on
    ///   `npm-global`, `compose` only on `compose-status`, `services` only
    ///   on `restore`; `retries` only on `service`, at most
    ///   [`MAX_RETRIES`], without details, each but the last a
    ///   `unit_view_stale` or `unit_query_failed`, the last one of those or
    ///   the outcome's refusal (review P329's ruling (b), P330-3).
    pub fn valid(&self) -> bool {
        let verb = self.verb.as_str();
        let repairing = matches!(verb, "apt-plan-repair" | "apt-repair");
        let installing = INSTALLING_VERBS.contains(&verb);
        let d2c = self
            .service
            .as_ref()
            .is_none_or(|s| verb == "service" && s.valid())
            && (self.job_units.is_empty()
                || (verb == "service"
                    && self.job_units.len() <= MAX_JOB_UNITS
                    && self.job_units.iter().all(|u| unit_name_ok(u))
                    && self.job_units.windows(2).all(|w| w[0] < w[1])))
            && (self.retries.is_empty()
                || (verb == "service"
                    && self.retries.len() <= MAX_RETRIES
                    && self.retries.iter().all(|r| r.detail.is_none())
                    && self.retries.split_last().is_some_and(|(last, earlier)| {
                        let retried = |c: Refusal| {
                            matches!(c, Refusal::UnitViewStale | Refusal::UnitQueryFailed)
                        };
                        earlier.iter().all(|r| retried(r.code))
                            && (retried(last.code)
                                || self.refused.as_ref().is_some_and(|f| f.code == last.code))
                    })))
            && self.restart.as_ref().is_none_or(|j| {
                verb == "service"
                    && j.valid()
                    && self.service.is_none()
                    && self.refused.is_none()
                    && self.retries.is_empty()
                    && self.job_units.is_empty()
            })
            && self.saved_debs.as_ref().is_none_or(|v| {
                verb == "deb-inventory"
                    && v.len() <= 4096
                    && v.iter().all(crate::SavedDeb::valid)
                    && v.windows(2).all(|w| w[0] < w[1])
            })
            && self.installed.as_ref().is_none_or(|v| {
                verb == "deb-installed"
                    && !v.is_empty()
                    && v.len() <= MAX_INSTALLED_SET
                    && v.iter().all(InstalledDeb::valid)
                    && v.windows(2).all(|w| w[0].package < w[1].package)
            })
            && self.reads.as_ref().is_none_or(|v| {
                verb == "path-read"
                    && !v.is_empty()
                    && v.len() <= crate::verb::MAX_LIST
                    && v.iter().all(crate::rootread::PathDigest::valid)
                    && v.windows(2).all(|w| w[0].path < w[1].path)
                    && v.iter().map(|d| d.entries).sum::<u64>() <= crate::rootread::MAX_READ_ENTRIES
            })
            && self
                .file
                .as_ref()
                .is_none_or(|f| verb == "file-read" && f.valid())
            && self.origins.as_deref().is_none_or(|o| {
                matches!(
                    verb,
                    "apt-plan" | "apt-upgrade" | "apt-plan-system" | "apt-upgrade-system"
                ) && crate::origin::origins_ok(o)
            })
            && self
                .journal
                .as_ref()
                .is_none_or(|j| verb == "journal-read" && j.valid())
            && self
                .host
                .as_ref()
                .is_none_or(|h| verb == "host-facts" && h.valid())
            && self
                .process
                .as_ref()
                .is_none_or(|p| verb == "proc-read" && p.valid())
            && self.blocked.as_ref().is_none_or(|b| {
                verb == "apt-plan-system"
                    && b.valid()
                    && self
                        .refused
                        .as_ref()
                        .is_some_and(|r| r.code == Refusal::SystemNeedsDecision)
            });
        let common = d2c
            && self
                .effect_set
                .as_deref()
                .is_none_or(crate::message::effect_set_ok)
            && self
                .refused
                .as_ref()
                .and_then(|r| r.detail.as_deref())
                .is_none_or(crate::grammar::detail_path_ok)
            && self
                .package
                .as_deref()
                .is_none_or(|p| self.refused.is_some() && crate::grammar::deb_package_ok(p))
            && (!self.parser_mismatch
                || (installing && self.changed && self.complete && self.refused.is_some()))
            && self
                .pending
                .as_deref()
                .is_none_or(|p| repairing && package_versions_ok(p))
            && self.kept.as_deref().is_none_or(|k| {
                // One result per package and version (review P161-C3).
                let mut seen = std::collections::BTreeSet::new();
                k.iter().all(|x| seen.insert((&x.package, &x.version)))
                    && verb == "apt-keep"
                    && !k.is_empty()
                    && k.len() <= crate::verb::MAX_LIST
                    && k.iter().all(Kept::valid)
            })
            && self
                .backup
                .as_ref()
                .is_none_or(|b| verb == "backup" && b.valid())
            && self.paths.as_deref().is_none_or(|p| {
                matches!(verb, "restore" | "discard-replaced")
                    && path_list_ok(&p.iter().map(String::as_str).collect::<Vec<_>>())
            })
            && self
                .npm
                .as_ref()
                .is_none_or(|n| verb == "npm-global" && n.valid())
            && self
                .compose
                .as_ref()
                .is_none_or(|c| verb == "compose-status" && c.valid())
            && self.services.as_deref().is_none_or(|v| {
                verb == "restore"
                    && v.len() <= crate::verb::MAX_LIST
                    && v.windows(2).all(|w| w[0] < w[1])
                    && v.iter().all(|x| crate::grammar::compose_service_ok(x))
            });
        let no_removal = |e: &[crate::message::Effect]| e.iter().all(|x| x.candidate.is_some());
        let planned = self.refused.is_some() || self.effect_set.is_some();
        // A changed request is complete, or the record before its package
        // step (no refusal); an unchanged one is complete.
        let progress = if self.changed {
            self.complete || self.refused.is_none()
        } else {
            self.complete
        };
        let ok = match verb {
            "apt-refresh" => self.complete && !self.changed && self.effect_set.is_none(),
            "apt-plan" | "apt-plan-install" | "apt-plan-system" => {
                self.complete && !self.changed && planned
            }
            "apt-plan-repair" => {
                self.complete
                    && !self.changed
                    && (self.refused.is_some()
                        || (self.effect_set.is_some() && self.pending.is_some()))
            }
            "apt-upgrade" | "apt-install" | "apt-upgrade-system" => {
                let installable = self
                    .effect_set
                    .as_deref()
                    .is_some_and(|e| !e.is_empty() && no_removal(e));
                if self.changed {
                    installable && progress
                } else {
                    self.complete && self.refused.is_some()
                }
            }
            "apt-repair" => {
                let repairable = match (self.effect_set.as_deref(), self.pending.as_deref()) {
                    (Some(e), Some(p)) => no_removal(e) && !(e.is_empty() && p.is_empty()),
                    _ => false,
                };
                if self.changed {
                    repairable && progress
                } else {
                    self.complete && self.refused.is_some()
                }
            }
            "apt-keep" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && (self.refused.is_some() || self.kept.is_some())
            }
            "backup" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.backup.is_some()
            }
            "restore" => match (self.paths.as_deref(), self.services.as_deref()) {
                (Some(_), Some(_)) => false,
                (Some(p), None) => {
                    self.effect_set.is_none()
                        && self.changed != p.is_empty()
                        && (!self.changed || progress)
                        && (self.changed || self.complete)
                }
                (None, Some(p)) => {
                    self.effect_set.is_none()
                        && self.changed != p.is_empty()
                        && if self.changed {
                            progress
                        } else {
                            self.complete && self.refused.is_some()
                        }
                }
                (None, None) => {
                    let set = self.effect_set.as_deref();
                    if self.changed {
                        set.is_some_and(|e| !e.is_empty()) && progress
                    } else {
                        self.complete
                            && (self.refused.is_some() || set.is_some_and(<[_]>::is_empty))
                    }
                }
            },
            // PLAN Task 27 Part D2b.
            "npm-global" => {
                self.effect_set.is_none()
                    && match (self.complete, self.refused.is_some()) {
                        (false, _) => self.changed && self.refused.is_none() && self.npm.is_none(),
                        (true, true) => self.npm.is_none(),
                        (true, false) => self.changed && self.npm.is_some(),
                    }
            }
            "service" => {
                self.effect_set.is_none()
                    && match (self.complete, self.refused.is_some()) {
                        (false, _) => {
                            self.changed
                                && self.refused.is_none()
                                && self.service.is_none()
                                && self.restart.is_none()
                        }
                        (true, true) => self.service.is_none() && self.restart.is_none(),
                        (true, false) => {
                            let read = self.service.is_some() || self.restart.is_some();
                            self.changed != read
                        }
                    }
            }
            "deb-inventory" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.saved_debs.is_some()
            }
            "deb-installed" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.installed.is_some()
            }
            // PLAN Task 28 Part B2d: reads, each exactly one of a refusal
            // and its whole report.
            "path-read" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.reads.is_some()
            }
            // PLAN Task 28 Part B2d, second slice: likewise.
            "file-read" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.file.is_some()
            }
            // PLAN Task 33 Batch 1: likewise.
            "journal-read" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.journal.is_some()
            }
            // PLAN Task 33 Batch 3: likewise.
            "proc-read" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.process.is_some()
            }
            // PLAN Task 33 Batch 3: the mark is the wrapper's own record, not
            // a change of the host's packages.
            "backup-keep" => self.complete && !self.changed && self.effect_set.is_none(),
            // PLAN Task 33 Batch 2: likewise.
            "host-facts" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.host.is_some()
            }
            "compose-status" => {
                self.complete
                    && !self.changed
                    && self.effect_set.is_none()
                    && self.refused.is_some() != self.compose.is_some()
            }
            "compose-pull" | "compose-up" => {
                self.effect_set.is_none()
                    && match (self.complete, self.refused.is_some()) {
                        (false, _) => self.changed && self.refused.is_none(),
                        (true, true) => true,
                        (true, false) => self.changed,
                    }
            }
            "discard-replaced" => {
                self.effect_set.is_none()
                    && match self.paths.as_deref() {
                        // Incomplete only as the record before it removes
                        // anything (review P172-C4).
                        Some(p) => self.changed != p.is_empty() && (!self.changed || progress),
                        // Refused before it read the run's backup.
                        None => self.complete && self.refused.is_some() && !self.changed,
                    }
                    && (self.changed || self.complete)
            }
            _ => false,
        };
        common && ok
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub request_id: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_requested: bool,
    /// `systemd-run` failed or did not answer: the unit may or may not
    /// exist, so this never means *not run*.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub submit_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ResultRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    /// An apt verb's [`Outcome`], once its step wrote one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The claim nonce (review P229): present exactly with
    /// [`State::Claimed`] for a request an `act` claimed with one, in the
    /// `act`'s answer and in `status`'s. A `go` must name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refused {
    pub code: Refusal,
    /// A fixed path the refusal is about, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One answer: exactly one of `reply` and `refused`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub wrapper: WrapperId,
    /// Set only by a build with the `test-hooks` feature. The desk refuses
    /// any answer that sets it, so such a build is never used for real.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_hooks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    /// The accounts check, in the answer to the capability probe's
    /// `status` only ([`crate::PROBE_ITEM_ID`]; PLAN Task 28b Part 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<crate::accounts::AccountsCheck>,
    /// Root's system-item control separation check, in the answer to the
    /// capability probe's `status` only (PLAN Task 28b Part 2 Batch 1).
    /// No wrapper answers it until Batch 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separation: Option<SeparationCheck>,
}

/// The most enrolled identities, aliases per identity and refusals one
/// [`SeparationCheck`] holds (**designer's call**).
pub const MAX_CHECK_ALIASES: usize = 16;
pub const MAX_CHECK_REFUSALS: usize = 64;

/// Root's system-item control separation check (PLAN Task 28b Part 2,
/// *The result*; reviews P288 §2 A1 and P290), sealed in the capability
/// probe's `status` ([`crate::PROBE_ITEM_ID`]) beside Part 1's
/// [`crate::accounts::AccountsCheck`], which is its first stage.
///
/// Every field is optional on the wire (**designer's call**), so that a
/// missing one parses and the desk refuses the result naming it, rather
/// than losing the whole answer. [`SeparationCheck::valid`] checks the
/// grammar of what is present; the desk's binding
/// (`ud_adapters::capability::validate_separation`) decides the rest.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeparationCheck {
    /// The profile, its version and its family ([`crate::profile`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// The host id the wrapper read from [`crate::HOST_ID_PATH`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// The SHA-256 of the wrapper's own executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper_sha256: Option<String>,
    /// The control account: its name, UID and local name aliases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<CheckedIdentity>,
    /// Pi's account: its name and UID (an alias refuses the result).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi: Option<CheckedIdentity>,
    /// Each enrolled per-user account: its name, UID, aliases and
    /// admission state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrolled: Option<Vec<EnrolledIdentity>>,
    /// The transition record's state, nonce, profile version, wrapper
    /// release and digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionFacts>,
    /// The polkit authority's facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polkit: Option<PolkitFacts>,
    /// Root's check time: seconds since the epoch on the host's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    /// Every refusal, each with its reason; present and empty when the
    /// check found none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusals: Option<Vec<CheckRefusal>>,
}

/// An identity as root resolved it: its name, its numeric UID and every
/// other local name sharing that UID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedIdentity {
    pub name: String,
    pub uid: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

impl CheckedIdentity {
    fn valid(&self) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        crate::bundle::account_ok(&self.name)
            && self.aliases.len() <= MAX_CHECK_ALIASES
            && std::iter::once(&self.name)
                .chain(&self.aliases)
                .all(|a| crate::bundle::account_ok(a) && seen.insert(a.as_str()))
    }
}

/// An enrolled per-user account as root checked it, with its decision-69
/// admission fact (`None`: root gave none, which the desk reads as
/// unknown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrolledIdentity {
    pub name: String,
    pub uid: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<AdmissionFact>,
}

/// Decision 69's three evidence states, as root found them (P288 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdmissionFact {
    /// Checked authority detected: watch-only, with the detected route.
    CheckedAuthority {
        route: AuthorityRoute,
        /// The group or socket named, for those routes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Unsupported or unknown: watch-only, with the missing evidence.
    Unknown { missing: MissingEvidence },
    /// No listed trigger found: eligible for other gates.
    NoListedTrigger,
}

/// A route by which root found authority (decision 69's mechanisms;
/// **designer's call** for the names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorityRoute {
    Uid0,
    Sudo,
    ListedGroup,
    ListedSocket,
    ControlAsset,
}

/// Evidence root could not establish (decision 69's mechanisms;
/// **designer's call** for the names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingEvidence {
    Identity,
    Sudo,
    Groups,
    Sockets,
    ControlAssets,
}

/// The transition record's state (Batch 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionState {
    InProgress,
    Complete,
}

/// What the transition record states, as root read it (PLAN Batch 1.1:
/// "the transition record's state, nonce, profile version and wrapper
/// release"; the result carries its digest).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionFacts {
    pub state: TransitionState,
    pub nonce: String,
    pub profile_version: u32,
    /// The SHA-256 of the wrapper release that wrote the record.
    pub wrapper_release: String,
    /// The SHA-256 of the record.
    pub digest: String,
}

/// The polkit authority's state (**designer's call**, the narrowest
/// form; Batch 2.5 judges it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolkitState {
    NotInstalled,
    Inactive,
    Active,
}

/// The polkit authority's facts (**designer's call**): its state, and for
/// an active authority its process's start (boot-clock ticks) and whether
/// the build's load report was found for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolkitFacts {
    pub state: PolkitState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub load_report: bool,
}

impl PolkitFacts {
    /// An active authority has its process's start and load report; any
    /// other state has neither.
    pub fn valid(&self) -> bool {
        match self.state {
            PolkitState::Active => self.process_start.is_some() && self.load_report,
            PolkitState::NotInstalled | PolkitState::Inactive => {
                self.process_start.is_none() && !self.load_report
            }
        }
    }
}

/// Which part of root's check refused (PLAN Batch 2's sections;
/// **designer's call** for the names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckRefusalCode {
    /// An input could not be read.
    Unreadable,
    /// Something the profile does not name.
    Unsupported,
    /// Part 1's accounts check.
    Accounts,
    Identity,
    Nss,
    Shadow,
    Pam,
    Ssh,
    Systemd,
    Polkit,
    Sudo,
    Groups,
    Sockets,
    Assets,
    Processes,
    Aliases,
    Transition,
    TrustedBase,
}

impl CheckRefusalCode {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckRefusalCode::Unreadable => "unreadable",
            CheckRefusalCode::Unsupported => "unsupported",
            CheckRefusalCode::Accounts => "accounts",
            CheckRefusalCode::Identity => "identity",
            CheckRefusalCode::Nss => "nss",
            CheckRefusalCode::Shadow => "shadow",
            CheckRefusalCode::Pam => "pam",
            CheckRefusalCode::Ssh => "ssh",
            CheckRefusalCode::Systemd => "systemd",
            CheckRefusalCode::Polkit => "polkit",
            CheckRefusalCode::Sudo => "sudo",
            CheckRefusalCode::Groups => "groups",
            CheckRefusalCode::Sockets => "sockets",
            CheckRefusalCode::Assets => "assets",
            CheckRefusalCode::Processes => "processes",
            CheckRefusalCode::Aliases => "aliases",
            CheckRefusalCode::Transition => "transition",
            CheckRefusalCode::TrustedBase => "trusted_base",
        }
    }
}

/// One refusal of root's check, with at most a fixed path or an account
/// name as its detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRefusal {
    pub code: CheckRefusalCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl SeparationCheck {
    /// Whether every value present keeps its grammar: names and aliases
    /// the account grammar, each distinct within an identity; hashes and
    /// the nonce theirs; details a fixed path or an account name; the
    /// lists within their bounds. Missing fields are not judged here.
    pub fn valid(&self) -> bool {
        use crate::grammar::{detail_path_ok, host_id_ok, nonce_ok, sha256_ok};
        let detail_ok = |d: &Option<String>| {
            d.as_deref()
                .is_none_or(|d| detail_path_ok(d) || crate::bundle::account_ok(d))
        };
        let word_ok = |w: &str| {
            !w.is_empty()
                && w.len() <= 64
                && w.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        self.host_id.as_deref().is_none_or(host_id_ok)
            && self.wrapper_sha256.as_deref().is_none_or(sha256_ok)
            && self.profile.as_deref().is_none_or(word_ok)
            && self.family.as_deref().is_none_or(word_ok)
            && self.control.as_ref().is_none_or(CheckedIdentity::valid)
            && self.pi.as_ref().is_none_or(CheckedIdentity::valid)
            && self.enrolled.as_ref().is_none_or(|v| {
                v.len() <= crate::bundle::MAX_PER_USER
                    && v.iter().all(|e| {
                        CheckedIdentity {
                            name: e.name.clone(),
                            uid: e.uid,
                            aliases: e.aliases.clone(),
                        }
                        .valid()
                            && match &e.admission {
                                Some(AdmissionFact::CheckedAuthority { detail, .. }) => {
                                    detail_ok(detail)
                                }
                                _ => true,
                            }
                    })
            })
            && self.transition.as_ref().is_none_or(|t| {
                nonce_ok(&t.nonce) && sha256_ok(&t.wrapper_release) && sha256_ok(&t.digest)
            })
            && self.polkit.as_ref().is_none_or(PolkitFacts::valid)
            && self.refusals.as_ref().is_none_or(|r| {
                r.len() <= MAX_CHECK_REFUSALS && r.iter().all(|r| detail_ok(&r.detail))
            })
    }
}

#[cfg(test)]
mod separation_tests {
    use super::*;

    fn check() -> SeparationCheck {
        SeparationCheck {
            profile: Some("debian13-stock".into()),
            profile_version: Some(1),
            family: Some("cloud".into()),
            host_id: Some("demo-web".into()),
            wrapper_sha256: Some("ab".repeat(32)),
            control: Some(CheckedIdentity {
                name: "update-desk".into(),
                uid: 990,
                aliases: Vec::new(),
            }),
            pi: Some(CheckedIdentity {
                name: "update-desk-pi".into(),
                uid: 991,
                aliases: Vec::new(),
            }),
            enrolled: Some(vec![EnrolledIdentity {
                name: "alice".into(),
                uid: 1001,
                aliases: vec!["alice2".into()],
                admission: Some(AdmissionFact::CheckedAuthority {
                    route: AuthorityRoute::ListedGroup,
                    detail: Some("docker".into()),
                }),
            }]),
            transition: Some(TransitionFacts {
                state: TransitionState::Complete,
                nonce: "0f".repeat(16),
                profile_version: 1,
                wrapper_release: "ab".repeat(32),
                digest: "cd".repeat(32),
            }),
            polkit: Some(PolkitFacts {
                state: PolkitState::Active,
                process_start: Some(12345),
                load_report: true,
            }),
            checked_at: Some(1_800_000_000),
            refusals: Some(Vec::new()),
        }
    }

    #[test]
    fn a_separation_check_keeps_its_grammar_and_round_trips() {
        let c = check();
        assert!(c.valid());
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<SeparationCheck>(&json).unwrap(), c);
        // Every field may be missing on the wire; the desk refuses each.
        let empty: SeparationCheck = serde_json::from_str("{}").unwrap();
        assert!(empty.valid());
        assert_eq!(empty, SeparationCheck::default());
        for bad in [
            SeparationCheck {
                host_id: Some("Demo Web".into()),
                ..check()
            },
            SeparationCheck {
                wrapper_sha256: Some("AB".repeat(32)),
                ..check()
            },
            SeparationCheck {
                control: Some(CheckedIdentity {
                    name: "update-desk".into(),
                    uid: 990,
                    aliases: vec!["update-desk".into()],
                }),
                ..check()
            },
            SeparationCheck {
                polkit: Some(PolkitFacts {
                    state: PolkitState::Active,
                    process_start: None,
                    load_report: true,
                }),
                ..check()
            },
            SeparationCheck {
                refusals: Some(vec![CheckRefusal {
                    code: CheckRefusalCode::Pam,
                    detail: Some("not a path".into()),
                }]),
                ..check()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        // An answer without the field reads as before.
        let a: Answer =
            serde_json::from_str(r#"{"wrapper":{"version":"0.1.0"},"refused":{"code":"expired"}}"#)
                .unwrap();
        assert_eq!(a.separation, None);
        assert!(!serde_json::to_string(&a).unwrap().contains("separation"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Effect;

    fn effect(p: &str, i: Option<&str>, c: Option<&str>) -> Effect {
        Effect {
            package: p.into(),
            installed: i.map(Into::into),
            candidate: c.map(Into::into),
        }
    }

    fn upgraded() -> Outcome {
        Outcome {
            verb: "apt-upgrade".into(),
            effect_set: Some(vec![effect("demo-tool", Some("1.0-1"), Some("1.1-1"))]),
            changed: true,
            complete: true,
            refused: None,
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: None,
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: None,
            origins: None,
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        }
    }

    fn refusal(code: Refusal) -> Option<Refused> {
        Some(Refused { code, detail: None })
    }

    fn bare(verb: &str) -> Outcome {
        Outcome {
            verb: verb.into(),
            effect_set: None,
            changed: false,
            complete: true,
            refused: None,
            parser_mismatch: false,
            package: None,
            pending: None,
            kept: None,
            backup: None,
            paths: None,
            npm: None,
            compose: None,
            services: None,
            service: None,
            saved_debs: None,
            installed: None,
            reads: None,
            file: None,
            origins: None,
            journal: None,
            host: None,
            process: None,
            retries: Vec::new(),
            job_units: Vec::new(),
            blocked: None,
            restart: None,
        }
    }

    /// What each verb's writer can write.
    #[test]
    fn outcomes_only_as_the_step_writes_them() {
        let mismatch = Outcome {
            parser_mismatch: true,
            refused: Some(Refused {
                code: Refusal::UnitRebootAction,
                detail: Some("/usr/lib/systemd/system/demo.service".into()),
            }),
            ..upgraded()
        };
        let pending = Outcome {
            refused: refusal(Refusal::DpkgPendingWork),
            package: Some("libother1".into()),
            ..bare("apt-upgrade")
        };
        for ok in [
            upgraded(),
            Outcome {
                complete: false,
                ..upgraded()
            },
            mismatch.clone(),
            Outcome {
                refused: refusal(Refusal::AptTransactionMismatch),
                package: Some("demo-tool".into()),
                ..upgraded()
            },
            pending.clone(),
            // Refused before the simulation, and after it with a removal.
            Outcome {
                refused: refusal(Refusal::AptLocked),
                ..bare("apt-upgrade")
            },
            Outcome {
                refused: refusal(Refusal::AptRemoval),
                effect_set: Some(vec![effect("demo-old", Some("0.5"), None)]),
                ..bare("apt-upgrade")
            },
            Outcome {
                effect_set: Some(vec![]),
                ..bare("apt-plan")
            },
            Outcome {
                effect_set: Some(vec![effect("demo-old", Some("0.5"), None)]),
                ..bare("apt-plan")
            },
            Outcome {
                refused: refusal(Refusal::AptOutputUnparsed),
                ..bare("apt-plan")
            },
            bare("apt-refresh"),
            Outcome {
                refused: refusal(Refusal::AptFailed),
                ..bare("apt-refresh")
            },
        ] {
            assert!(ok.valid(), "{ok:?}");
        }
        for bad in [
            Outcome {
                verb: "apt-remove".into(),
                ..upgraded()
            },
            // Review P158-C3: complete and unchanged with neither a refusal
            // nor an effect set, as `{"verb":"apt-upgrade","complete":true}`.
            bare("apt-upgrade"),
            // Unchanged and finished, with its set.
            Outcome {
                changed: false,
                ..upgraded()
            },
            // Changed without its set, with an empty one, or with a removal.
            Outcome {
                effect_set: None,
                ..upgraded()
            },
            Outcome {
                effect_set: Some(vec![]),
                ..upgraded()
            },
            Outcome {
                effect_set: Some(vec![effect("demo-tool", Some("1.0-1"), None)]),
                ..upgraded()
            },
            // Incomplete with a refusal, or unchanged.
            Outcome {
                complete: false,
                refused: refusal(Refusal::AptFailed),
                ..upgraded()
            },
            Outcome {
                complete: false,
                refused: refusal(Refusal::AptFailed),
                ..bare("apt-upgrade")
            },
            // A parser mismatch without a refusal, unchanged, or elsewhere.
            Outcome {
                parser_mismatch: true,
                ..upgraded()
            },
            Outcome {
                changed: false,
                ..mismatch.clone()
            },
            Outcome {
                parser_mismatch: true,
                refused: refusal(Refusal::UnitRebootAction),
                ..bare("apt-plan")
            },
            // `apt-plan`: finished without its set; changed; incomplete.
            bare("apt-plan"),
            Outcome {
                changed: true,
                effect_set: Some(vec![]),
                ..bare("apt-plan")
            },
            Outcome {
                complete: false,
                effect_set: Some(vec![]),
                ..bare("apt-plan")
            },
            // `apt-refresh` with a set, changed, or incomplete.
            Outcome {
                effect_set: Some(vec![]),
                ..bare("apt-refresh")
            },
            Outcome {
                changed: true,
                ..bare("apt-refresh")
            },
            Outcome {
                complete: false,
                ..bare("apt-refresh")
            },
            // A package without a refusal, or outside its grammar.
            Outcome {
                refused: None,
                ..pending.clone()
            },
            Outcome {
                package: Some("Not A Package".into()),
                ..pending.clone()
            },
            // A detail that is not a plain path; an unsorted effect set.
            Outcome {
                refused: Some(Refused {
                    code: Refusal::AptLocked,
                    detail: Some("held by 1234".into()),
                }),
                ..upgraded()
            },
            Outcome {
                effect_set: Some(vec![
                    effect("zz-demo", None, Some("1")),
                    effect("demo-tool", None, Some("1")),
                ]),
                ..upgraded()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        // The impossible record of the review, as JSON, parses and is
        // refused; omitted fields read as their defaults.
        let o: Outcome = serde_json::from_str(r#"{"verb":"apt-upgrade","complete":true}"#).unwrap();
        assert!(!o.valid());
        let o: Outcome = serde_json::from_str(r#"{"verb":"apt-plan","complete":true}"#).unwrap();
        assert!(!o.valid());
        let o: Outcome =
            serde_json::from_str(r#"{"verb":"apt-plan","complete":true,"effect_set":[]}"#).unwrap();
        assert!(o.valid());
    }

    fn pv(p: &str, v: &str) -> PackageVersion {
        PackageVersion {
            package: p.into(),
            version: v.into(),
        }
    }

    fn kept(result: KeepResult, sha: Option<&str>) -> Kept {
        kept_of("demo-tool", result, sha)
    }

    fn kept_of(package: &str, result: KeepResult, sha: Option<&str>) -> Kept {
        Kept {
            package: package.into(),
            version: "1.0-1".into(),
            result,
            sha256: sha.map(Into::into),
        }
    }

    /// PLAN Task 27 Part C2b's verbs, by their writers.
    #[test]
    fn c2b_outcomes_only_as_their_writers_write_them() {
        let sha = "ab".repeat(32);
        let repaired = Outcome {
            verb: "apt-repair".into(),
            changed: true,
            effect_set: Some(vec![]),
            pending: Some(vec![pv("libpend1", "1.0-1")]),
            ..bare("apt-repair")
        };
        let kept_ok = Outcome {
            kept: Some(vec![
                kept(KeepResult::Saved, Some(&sha)),
                kept_of("libdemo1", KeepResult::NoRoom, None),
            ]),
            ..bare("apt-keep")
        };
        for ok in [
            Outcome {
                verb: "apt-install".into(),
                ..upgraded()
            },
            Outcome {
                effect_set: Some(vec![]),
                ..bare("apt-plan-install")
            },
            Outcome {
                effect_set: Some(vec![]),
                pending: Some(vec![]),
                ..bare("apt-plan-repair")
            },
            Outcome {
                refused: refusal(Refusal::RepairUnsupported),
                package: Some("libhalf1".into()),
                ..bare("apt-plan-repair")
            },
            repaired.clone(),
            Outcome {
                complete: false,
                ..repaired.clone()
            },
            Outcome {
                effect_set: Some(vec![effect("libdep1", None, Some("2.0"))]),
                pending: Some(vec![]),
                ..repaired.clone()
            },
            Outcome {
                refused: refusal(Refusal::PendingSetChanged),
                ..bare("apt-repair")
            },
            kept_ok.clone(),
            Outcome {
                refused: refusal(Refusal::NotInstalled),
                package: Some("demo-tool".into()),
                ..bare("apt-keep")
            },
        ] {
            assert!(ok.valid(), "{ok:?}");
        }
        for bad in [
            // `apt-install` as `apt-upgrade`: no unchanged success.
            bare("apt-install"),
            // A repair plan without `pending`, or without its set.
            Outcome {
                effect_set: Some(vec![]),
                ..bare("apt-plan-repair")
            },
            Outcome {
                pending: Some(vec![]),
                ..bare("apt-plan-repair")
            },
            // A changed repair without `pending`, its set, or with both
            // empty, or with a removal.
            Outcome {
                pending: None,
                ..repaired.clone()
            },
            Outcome {
                effect_set: None,
                ..repaired.clone()
            },
            Outcome {
                pending: Some(vec![]),
                ..repaired.clone()
            },
            Outcome {
                effect_set: Some(vec![effect("libold1", Some("1"), None)]),
                ..repaired.clone()
            },
            // Unchanged and finished.
            Outcome {
                changed: false,
                ..repaired.clone()
            },
            // `pending` elsewhere, unsorted, or twice.
            Outcome {
                pending: Some(vec![]),
                ..upgraded()
            },
            Outcome {
                pending: Some(vec![pv("zz-pend", "1"), pv("libpend1", "1")]),
                ..repaired.clone()
            },
            Outcome {
                pending: Some(vec![pv("libpend1", "1"), pv("libpend1", "2")]),
                ..repaired.clone()
            },
            // `apt-keep`: finished without results, with an empty list, a
            // hash missing or misplaced, changed, with a set; `kept` elsewhere.
            bare("apt-keep"),
            Outcome {
                kept: Some(vec![]),
                ..bare("apt-keep")
            },
            Outcome {
                kept: Some(vec![kept(KeepResult::Saved, None)]),
                ..bare("apt-keep")
            },
            Outcome {
                kept: Some(vec![kept(KeepResult::NotOffered, Some(&sha))]),
                ..bare("apt-keep")
            },
            Outcome {
                kept: Some(vec![kept(KeepResult::AlreadySaved, Some(&"AB".repeat(32)))]),
                ..bare("apt-keep")
            },
            Outcome {
                changed: true,
                ..kept_ok.clone()
            },
            Outcome {
                effect_set: Some(vec![]),
                ..kept_ok.clone()
            },
            Outcome {
                kept: kept_ok.kept.clone(),
                ..upgraded()
            },
            // Review P161-C3: one package and version twice, with the same
            // or another result.
            Outcome {
                kept: Some(vec![
                    kept(KeepResult::Saved, Some(&sha)),
                    kept(KeepResult::NoRoom, None),
                ]),
                ..bare("apt-keep")
            },
            Outcome {
                kept: Some(vec![
                    kept(KeepResult::NotOffered, None),
                    kept_of("libdemo1", KeepResult::NotOffered, None),
                    kept(KeepResult::NotOffered, None),
                ]),
                ..bare("apt-keep")
            },
            // Duplicates in `pending` and in an effect set.
            Outcome {
                effect_set: Some(vec![
                    effect("demo-tool", Some("1.0-1"), Some("1.1-1")),
                    effect("demo-tool", Some("1.0-1"), Some("1.1-1")),
                ]),
                ..upgraded()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
    }

    #[test]
    fn the_largest_backup_report_fits_an_outcome() {
        let report = BackupReport {
            manifest_sha256: "ab".repeat(32),
            packages: (0..MAX_COVERED)
                .map(|n| Covered {
                    package: format!("libdemo-with-a-rather-long-package-name-{n:05}"),
                    version: Some("2:1.2.3+really4.5.6~rc1+dfsg-10+deb13u12".into()),
                    deb: Some(KeptDeb {
                        sha256: "ab".repeat(32),
                        size: u64::from(u32::MAX),
                        source: DebSource::Download,
                        architecture: Some("amd64".into()),
                    }),
                })
                .collect(),
            paths: Vec::new(),
            compose: None,
            unconfirmed: true,
        };
        let o = Outcome {
            backup: Some(report),
            ..bare("backup")
        };
        assert!(o.valid());
        assert!(serde_json::to_vec(&o).unwrap().len() <= MAX_OUTCOME_BYTES);
        for architecture in ["", "AMD64", "a b"] {
            let mut bad = o.clone();
            bad.backup.as_mut().unwrap().packages[0]
                .deb
                .as_mut()
                .unwrap()
                .architecture = Some(architecture.into());
            assert!(!bad.valid(), "{architecture:?}");
        }
    }

    /// PLAN Task 27 Part D1: `backup` reports its manifest or refuses;
    /// `restore` may remove, and may finish with nothing to do.
    #[test]
    fn d1_outcomes_only_as_their_writers_write_them() {
        let sha = "ab".repeat(32);
        let covered = |p: &str, v: Option<&str>, source: DebSource| Covered {
            package: p.into(),
            version: v.map(Into::into),
            deb: v.map(|_| KeptDeb {
                sha256: sha.clone(),
                size: 10_240,
                source,
                architecture: Some("amd64".into()),
            }),
        };
        let report = BackupReport {
            manifest_sha256: sha.clone(),
            packages: vec![
                covered("demo-new", None, DebSource::Saved),
                covered("demo-tool", Some("1.0-1"), DebSource::Rebuilt),
                covered("libdemo1", Some("2.0-1"), DebSource::Cache),
            ],
            paths: Vec::new(),
            compose: None,
            unconfirmed: false,
        };
        assert!(report.packages[1].rebuilt() && !report.packages[2].rebuilt());
        let backed = Outcome {
            backup: Some(report.clone()),
            ..bare("backup")
        };
        let restored = Outcome {
            verb: "restore".into(),
            effect_set: Some(vec![
                effect("demo-new", Some("1.0"), None),
                effect("demo-tool", Some("1.1-1"), Some("1.0-1")),
            ]),
            changed: true,
            ..bare("restore")
        };
        let mut unconfirmed = report.clone();
        unconfirmed.unconfirmed = true;
        for ok in [
            backed.clone(),
            // Review P168-C4: committed, its directory not synced.
            Outcome {
                backup: Some(unconfirmed),
                ..bare("backup")
            },
            Outcome {
                refused: refusal(Refusal::NoRestoreMaterial),
                package: Some("demo-tool".into()),
                ..bare("backup")
            },
            restored.clone(),
            Outcome {
                complete: false,
                ..restored.clone()
            },
            Outcome {
                parser_mismatch: true,
                refused: refusal(Refusal::UnitRebootAction),
                ..restored.clone()
            },
            Outcome {
                refused: refusal(Refusal::RestoreUnverified),
                package: Some("demo-tool".into()),
                ..restored.clone()
            },
            // Nothing to restore, verified; or refused before anything.
            Outcome {
                effect_set: Some(vec![]),
                ..bare("restore")
            },
            Outcome {
                refused: refusal(Refusal::ManifestChanged),
                ..bare("restore")
            },
            Outcome {
                refused: refusal(Refusal::AptRemoval),
                package: Some("demo-other".into()),
                effect_set: restored.effect_set.clone(),
                ..bare("restore")
            },
        ] {
            assert!(ok.valid(), "{ok:?}");
        }
        let mut unsorted = report.clone();
        unsorted.packages.swap(0, 1);
        let mut absent_with_file = report.clone();
        absent_with_file.packages[0].deb = absent_with_file.packages[1].deb.clone();
        let mut version_without_file = report.clone();
        version_without_file.packages[1].deb = None;
        let mut bad_digest = report.clone();
        bad_digest.manifest_sha256 = "AB".repeat(32);
        for bad in [
            // Neither, or both, of a report and a refusal.
            bare("backup"),
            Outcome {
                refused: refusal(Refusal::BackupLimit),
                ..backed.clone()
            },
            Outcome {
                changed: true,
                ..backed.clone()
            },
            Outcome {
                effect_set: Some(vec![]),
                ..backed.clone()
            },
            Outcome {
                backup: Some(unsorted),
                ..bare("backup")
            },
            Outcome {
                backup: Some(absent_with_file),
                ..bare("backup")
            },
            Outcome {
                backup: Some(version_without_file),
                ..bare("backup")
            },
            Outcome {
                backup: Some(bad_digest),
                ..bare("backup")
            },
            // A report on another verb.
            Outcome {
                backup: Some(report.clone()),
                ..upgraded()
            },
            // Changed with nothing in its set; unchanged and finished with
            // something in it; finished with no set at all.
            Outcome {
                effect_set: Some(vec![]),
                ..restored.clone()
            },
            Outcome {
                changed: false,
                ..restored.clone()
            },
            bare("restore"),
            // `apt-upgrade` still never carries a removal.
            Outcome {
                verb: "apt-upgrade".into(),
                ..restored.clone()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
    }
    /// PLAN Task 27 Part D2a: a path backup's report, and the path restore
    /// and `discard-replaced` by their writers.
    #[test]
    fn d2a_outcomes_only_as_their_writers_write_them() {
        let covered = |p: &str, kind: Option<PathKind>, entries: u64, size: u64| CoveredPath {
            path: p.into(),
            kind,
            entries,
            size,
        };
        let report = BackupReport {
            manifest_sha256: "ab".repeat(32),
            packages: Vec::new(),
            paths: vec![
                covered("/opt/demo", Some(PathKind::Directory), 3, 10),
                covered("/opt/demo-link", Some(PathKind::Symlink), 1, 0),
                covered("/srv/new", None, 0, 0),
                covered("/srv/stack/.env", Some(PathKind::File), 1, 0),
            ],
            compose: None,
            unconfirmed: false,
        };
        assert!(report.valid());
        // An apt-only report keeps Part D1's bytes.
        let apt_only = BackupReport {
            paths: Vec::new(),
            ..report.clone()
        };
        assert!(!serde_json::to_string(&apt_only).unwrap().contains("paths"));
        for bad in [
            covered("/opt/demo", None, 1, 0),
            covered("/opt/demo", None, 0, 1),
            covered("/opt/demo", Some(PathKind::File), 2, 0),
            covered("/opt/demo", Some(PathKind::Symlink), 1, 5),
            covered("/opt/demo", Some(PathKind::Directory), 0, 0),
            covered("/opt/../etc", Some(PathKind::File), 1, 0),
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        let mut nested = report.clone();
        nested.paths[1] = covered("/opt/demo/x", None, 0, 0);
        let mut unsorted = report.clone();
        unsorted.paths.swap(0, 2);
        for bad in [nested, unsorted] {
            assert!(!bad.valid(), "{bad:?}");
        }
        let paths = |p: &[&str]| Some(p.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>());
        let restored = Outcome {
            paths: paths(&["/opt/demo", "/srv/new"]),
            changed: true,
            ..bare("restore")
        };
        let discarded = Outcome {
            paths: paths(&["/opt/demo"]),
            changed: true,
            ..bare("discard-replaced")
        };
        for ok in [
            Outcome {
                backup: Some(report.clone()),
                ..bare("backup")
            },
            restored.clone(),
            // The record before the first rename.
            Outcome {
                complete: false,
                ..restored.clone()
            },
            // Stopped after changing some; or before changing any.
            Outcome {
                refused: refusal(Refusal::Io),
                ..restored.clone()
            },
            Outcome {
                refused: refusal(Refusal::PathParentUnusable),
                paths: paths(&[]),
                ..bare("restore")
            },
            // Nothing to put back, verified.
            Outcome {
                paths: paths(&[]),
                ..bare("restore")
            },
            discarded.clone(),
            // Review P172-C4: the record before it removes anything.
            Outcome {
                complete: false,
                ..discarded.clone()
            },
            Outcome {
                paths: paths(&[]),
                ..bare("discard-replaced")
            },
            Outcome {
                refused: refusal(Refusal::ReplacedEntry),
                paths: paths(&[]),
                ..bare("discard-replaced")
            },
        ] {
            assert!(ok.valid(), "{ok:?}");
        }
        for bad in [
            // Changed with no path, or unchanged with some.
            Outcome {
                paths: paths(&[]),
                ..restored.clone()
            },
            Outcome {
                changed: false,
                ..restored.clone()
            },
            // Incomplete and refused, or incomplete and unchanged.
            Outcome {
                complete: false,
                refused: refusal(Refusal::Io),
                ..restored.clone()
            },
            Outcome {
                complete: false,
                paths: paths(&[]),
                ..bare("restore")
            },
            // Both shapes at once; paths elsewhere; unsorted or nested.
            Outcome {
                effect_set: Some(vec![effect("demo-new", Some("1.0"), None)]),
                ..restored.clone()
            },
            Outcome {
                paths: paths(&[]),
                ..bare("backup")
            },
            Outcome {
                paths: paths(&["/srv/new", "/opt/demo"]),
                ..restored.clone()
            },
            Outcome {
                paths: paths(&["/opt", "/opt/demo"]),
                ..restored.clone()
            },
            // `discard-replaced` without its list (and unrefused),
            // incomplete and refused, or with a set.
            bare("discard-replaced"),
            Outcome {
                complete: false,
                refused: refusal(Refusal::Io),
                ..discarded.clone()
            },
            Outcome {
                effect_set: Some(vec![]),
                ..discarded.clone()
            },
            Outcome {
                changed: false,
                ..discarded.clone()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
    }

    /// PLAN Task 27 Part D2b: `npm-global`, the compose verbs and the
    /// compose kind, each as its writer writes it.
    #[test]
    fn d2b_outcomes_only_as_their_writers_write_them() {
        let id = |c: &str| format!("sha256:{}", c.repeat(64));
        let image = |s: &str| CoveredImage {
            service: s.into(),
            reference: format!("demo/{s}:1.0"),
            image_id: id("a"),
        };
        let compose = CoveredCompose {
            file: "/srv/stack/compose.yaml".into(),
            config_sha256: "ab".repeat(32),
            env_files: vec!["/srv/stack/.env".into(), "/srv/stack/web.env".into()],
            images: vec![image("db"), image("web")],
        };
        assert!(compose.valid());
        assert_eq!(
            compose.paths(),
            [
                "/srv/stack/.env",
                "/srv/stack/compose.yaml",
                "/srv/stack/web.env"
            ]
        );
        let mut bad_compose = Vec::new();
        let changes: [fn(&mut CoveredCompose); 10] = [
            |c: &mut CoveredCompose| c.config_sha256 = "AB".repeat(32),
            |c: &mut CoveredCompose| {
                c.images[1].reference = "docker.io/demo/db:1.0".into();
                c.images[1].image_id = format!("sha256:{}", "b".repeat(64));
            },
            |c: &mut CoveredCompose| c.images.clear(),
            |c: &mut CoveredCompose| c.images.reverse(),
            |c: &mut CoveredCompose| c.images[0].service = "Db".into(),
            |c: &mut CoveredCompose| c.images[0].image_id = "a".repeat(64),
            |c: &mut CoveredCompose| c.images[0].reference = "-x".into(),
            |c: &mut CoveredCompose| c.env_files.reverse(),
            |c: &mut CoveredCompose| c.env_files.push("/srv/stack/compose.yaml".into()),
            |c: &mut CoveredCompose| c.file = "stack/compose.yaml".into(),
        ];
        for f in changes {
            let mut c = compose.clone();
            f(&mut c);
            bad_compose.push(c);
        }
        for c in &bad_compose {
            assert!(!c.valid(), "{c:?}");
        }
        let report = BackupReport {
            manifest_sha256: "ab".repeat(32),
            packages: Vec::new(),
            paths: Vec::new(),
            compose: Some(compose.clone()),
            unconfirmed: false,
        };
        assert!(report.valid());
        // Without a compose kind, the earlier bytes.
        let none = BackupReport {
            compose: None,
            ..report.clone()
        };
        assert!(!serde_json::to_string(&none).unwrap().contains("compose"));
        let npm = NpmReport {
            package: "@demo/cli".into(),
            version: "2.0.1".into(),
            bin_links: vec!["/usr/local/bin/demo".into(), "/usr/local/bin/dm".into()],
        };
        assert!(npm.valid());
        for bad in [
            NpmReport {
                bin_links: vec!["/usr/bin/demo".into()],
                ..npm.clone()
            },
            NpmReport {
                bin_links: vec!["/usr/local/bin/dm".into(), "/usr/local/bin/demo".into()],
                ..npm.clone()
            },
            NpmReport {
                version: "^2".into(),
                ..npm.clone()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        let container = ContainerReport {
            id: "c".repeat(64),
            state: "running".into(),
            started_at: "2026-11-01T10:00:00.123456789Z".into(),
            restart_count: 0,
            health: Some("healthy".into()),
            healthcheck: true,
            image_id: id("a"),
            bindings: vec![BindingReport {
                host_ip: "0.0.0.0".into(),
                host_port: 8080,
                protocol: "tcp".into(),
            }],
        };
        let status = ComposeReport {
            version: "2.33.1".into(),
            services: vec![ServiceReport {
                name: "web".into(),
                image: Some("demo/web:1.0".into()),
                build: false,
                deploy_replicas: Some(1),
                scale: None,
                containers: vec![container.clone()],
                image_id: None,
                repo_digests: Vec::new(),
            }],
            env_files: Vec::new(),
        };
        assert!(status.valid());
        // PLAN Task 28 Part B2c: the reference's image id (only with a
        // reference) and the env inputs (sorted, each once, in the path
        // grammar), each left out when absent.
        let mut read = status.clone();
        read.services[0].image_id = Some(id("b"));
        read.services[0].repo_digests = vec![format!("docker.io/demo/web@{}", id("c"))];
        read.env_files = vec!["/srv/stack/.env".into(), "/srv/stack/web.env".into()];
        assert!(read.valid());
        assert!(
            !serde_json::to_string(&status)
                .unwrap()
                .contains("image_id\":null")
        );
        assert!(
            !serde_json::to_string(&status)
                .unwrap()
                .contains("env_files")
        );
        assert!(
            !serde_json::to_string(&status)
                .unwrap()
                .contains("repo_digests")
        );
        let reads: [fn(&mut ComposeReport); 9] = [
            // Review P225-C1: repository digests only with the image id,
            // by digest, without a tag, sorted and each once.
            |c| c.services[0].image_id = None,
            |c| c.services[0].repo_digests[0] = "docker.io/demo/web:1".into(),
            |c| {
                c.services[0].repo_digests[0] =
                    format!("docker.io/demo/web:1@sha256:{}", "c".repeat(64))
            },
            |c| {
                let d = c.services[0].repo_digests[0].clone();
                c.services[0].repo_digests.push(d);
            },
            |c| c.services[0].image_id = Some("b".repeat(64)),
            |c| c.services[0].image = None,
            |c| c.env_files.reverse(),
            |c| c.env_files.push("/srv/stack/web.env".into()),
            |c| c.env_files[0] = "srv/stack/.env".into(),
        ];
        for change in reads {
            let mut bad = read.clone();
            change(&mut bad);
            assert!(!bad.valid(), "{bad:?}");
        }
        for bad in [
            ContainerReport {
                health: Some("healthy".into()),
                healthcheck: false,
                ..container.clone()
            },
            ContainerReport {
                state: "up".into(),
                ..container.clone()
            },
            ContainerReport {
                bindings: vec![BindingReport {
                    host_ip: "localhost".into(),
                    host_port: 80,
                    protocol: "tcp".into(),
                }],
                ..container.clone()
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        let services = |v: &[&str]| Some(v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>());
        let installed = Outcome {
            changed: true,
            npm: Some(npm.clone()),
            ..bare("npm-global")
        };
        let restored = Outcome {
            changed: true,
            services: services(&["db", "web"]),
            ..bare("restore")
        };
        for ok in [
            installed.clone(),
            // The record before npm runs; refused before or after it ran.
            Outcome {
                changed: true,
                complete: false,
                ..bare("npm-global")
            },
            Outcome {
                refused: refusal(Refusal::NpmFailed),
                changed: true,
                ..bare("npm-global")
            },
            Outcome {
                refused: refusal(Refusal::InsecurePath),
                ..bare("npm-global")
            },
            Outcome {
                compose: Some(status.clone()),
                ..bare("compose-status")
            },
            Outcome {
                refused: refusal(Refusal::ComposeUnsupported),
                ..bare("compose-status")
            },
            Outcome {
                changed: true,
                ..bare("compose-pull")
            },
            Outcome {
                changed: true,
                complete: false,
                ..bare("compose-up")
            },
            Outcome {
                changed: true,
                refused: refusal(Refusal::DockerFailed),
                ..bare("compose-up")
            },
            Outcome {
                backup: Some(report.clone()),
                ..bare("backup")
            },
            restored.clone(),
            Outcome {
                complete: false,
                ..restored.clone()
            },
            Outcome {
                refused: refusal(Refusal::BackupUnusable),
                services: services(&[]),
                ..bare("restore")
            },
        ] {
            assert!(ok.valid(), "{ok:?}");
        }
        for bad in [
            // Finished without its report, or unchanged with one.
            Outcome {
                changed: true,
                ..bare("npm-global")
            },
            Outcome {
                npm: Some(npm.clone()),
                ..bare("npm-global")
            },
            Outcome {
                refused: refusal(Refusal::NpmFailed),
                ..installed.clone()
            },
            Outcome {
                complete: false,
                refused: refusal(Refusal::NpmFailed),
                changed: true,
                ..bare("npm-global")
            },
            // A report on another verb.
            Outcome {
                npm: Some(npm.clone()),
                changed: true,
                ..bare("apt-upgrade")
            },
            Outcome {
                compose: Some(status.clone()),
                ..bare("compose-up")
            },
            // compose-status changing, or with both or neither.
            Outcome {
                compose: Some(status.clone()),
                changed: true,
                ..bare("compose-status")
            },
            bare("compose-status"),
            Outcome {
                compose: Some(status.clone()),
                refused: refusal(Refusal::DockerFailed),
                ..bare("compose-status")
            },
            // compose-up finished unchanged.
            bare("compose-up"),
            // restore compose with paths too, unsorted, or elsewhere.
            Outcome {
                paths: Some(vec!["/opt/demo".into()]),
                ..restored.clone()
            },
            Outcome {
                services: services(&["web", "db"]),
                ..restored.clone()
            },
            Outcome {
                services: services(&["web"]),
                changed: true,
                ..bare("compose-up")
            },
            Outcome {
                backup: Some(BackupReport {
                    compose: bad_compose.first().cloned(),
                    ..report.clone()
                }),
                ..bare("backup")
            },
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
    }
}
