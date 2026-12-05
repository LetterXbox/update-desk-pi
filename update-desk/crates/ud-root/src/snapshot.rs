//! Review P328 (DESIGN 15.2.8 *Phase-specific state predicates*,
//! *Intermediate fields*): apt's checkpoint after its last dpkg call.
//!
//! apt runs `DPkg::Post-Invoke` once, after the last dpkg call of its
//! package step and before it releases dpkg's frontend lock. The wrapper
//! adds `apt-snapshot <id>` there (`crate::apt::install_args`). It records
//! dpkg's database and the await trigger interests, which the step's
//! later checks read and which cannot be derived from the signed inputs
//! (trigger lists among them), so they are bound to the request while the
//! lock is still apt's. Once apt has exited, the step takes the frontend
//! lock itself and compares the live database with this record: any
//! difference, or no record at all, is `host_changed`, and nothing more
//! runs (`crate::step`).
//!
//! What it does not do: between apt's exit and the step taking the lock,
//! another package manager that leaves the recorded state identical (a
//! same-version reinstall, a change outside dpkg's database) goes
//! unseen. DESIGN 15.2.8 states that residue; the help page says it.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Write;

use serde::{Deserialize, Serialize};
use ud_root_proto::grammar::request_id_ok;
use ud_root_proto::{REQUESTS_DIR, Refusal};

use crate::apt::PackageStatus;
use crate::checks::{self, Want};
use crate::{Fail, state};

/// The checkpoint's argument: `ud-root apt-snapshot <id>`.
pub(crate) const SNAPSHOT_ARG: &str = "apt-snapshot";

/// The largest checkpoint written or read (**designer's call**).
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 32 << 20;

/// What apt's checkpoint recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    /// dpkg's database, as `crate::apt::statuses` reads it.
    pub statuses: Vec<PackageStatus>,
    /// The packages with an await trigger interest
    /// (`crate::interest::await_interests`).
    pub interests: BTreeSet<String>,
}

impl Snapshot {
    /// The state read now.
    pub(crate) fn read() -> Result<Snapshot, (Fail, Option<String>)> {
        Ok(Snapshot {
            statuses: crate::apt::statuses()?,
            interests: crate::interest::await_interests().map_err(|f| (f, None))?,
        })
    }
}

fn note(line: &str) {
    let _ = writeln!(std::io::stdout(), "ud-root: apt-snapshot: {line}");
}

/// `apt-snapshot <id>`: 0 recorded; 1 not (apt then fails its package
/// step, so the step refuses); a gate failure exits with
/// [`crate::silent_status`] and writes nothing. Only inside the request's
/// own unit, once its hook accepted the transaction.
pub(crate) fn run(arg: &OsStr) -> Result<i32, Fail> {
    let id = arg
        .to_str()
        .filter(|s| request_id_ok(s))
        .ok_or(Refusal::BadRequestId)?;
    if !crate::in_unit(&ud_root_proto::unit_name(id)) {
        return Err(Fail::new(Refusal::NotInUnit));
    }
    checks::trusted(REQUESTS_DIR, Want::PrivateDir, Refusal::InsecurePath)?;
    if !state::step_claimed(id) || !state::read_verdict(id).is_some_and(|v| v.accepted) {
        return Err(Fail::new(Refusal::BadState));
    }
    // Review P329-4: only under the request's own apt's frontend lock; a
    // record that cannot be taken so is not written, and the step then
    // refuses (`host_changed`).
    if let Err((f, _)) = crate::frontend::held_by_request(id) {
        note("dpkg's frontend lock is not held by this request's apt: nothing is recorded");
        return Err(f);
    }
    match Snapshot::read() {
        Ok(s) => {
            state::write_snapshot(id, &s)?;
            note("recorded dpkg's database under apt's lock");
            Ok(0)
        }
        Err((f, p)) => {
            note(&format!(
                "dpkg's database could not be read: {}{}",
                f.code.as_str(),
                p.map(|p| format!(" ({p})")).unwrap_or_default()
            ));
            Ok(1)
        }
    }
}
