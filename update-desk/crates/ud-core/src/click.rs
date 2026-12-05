//! The click snapshot (DESIGN 14.1 item 5; PLAN Task 24b): what one Update
//! click fixed for each item. Immutable once written: a card, host or
//! observation that changes later does not change a clicked item.
//!
//! The commands are not here: Pi chooses them during the run (14.5). The
//! record id and catalog revision fix the card's `installed`, `upstream`,
//! `update`, `health` and `backup` sections; `card_sha256` is the SHA-256
//! of that record's canonical TOML in that revision, so a reader can check
//! it has the card the click saw (**designer's addition**).
//!
//! These are types only. The click transaction that compares and writes
//! them is Task 27b's; the executor that reads them is Task 28's.

use chrono::{DateTime, Utc};

use sha2::{Digest, Sha256};

use crate::catalog::Record;
use crate::enrolment::{self, Destination, WrapperInstall};
use crate::hosts;
use crate::machine::item_key_ok;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ClickError(pub String);

/// The most items one click snapshots (**designer's call**).
pub const MAX_ITEMS: usize = 256;

/// The most items one owner's click may select (DESIGN 14.1 item 1; PLAN
/// Task 27b part 2; **designer's call**). The Inventory's selection form
/// carries each ticked row's fields, so a full selection at the longest
/// ids stays well inside the web guard's 64 KiB form limit (about 27 KiB
/// at 100), and an item not started 6 hours after the click expires (14.1
/// item 6), so a larger batch would mostly expire. [`MAX_ITEMS`] stays the
/// snapshot's own bound.
pub const MAX_SELECTED: usize = 100;
const _: () = assert!(MAX_SELECTED <= MAX_ITEMS);

/// The hex SHA-256 of a record's canonical TOML ([`Record::to_toml`]): the
/// card a snapshot item fixes, in its catalog revision.
pub fn card_sha256(r: &Record) -> String {
    Sha256::digest(r.to_toml().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A batch, click or item id: 1-128 of `[A-Za-z0-9._-]`.
pub fn id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

/// A version as observed: 1-128 characters, no whitespace or control
/// character.
fn version_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= 128
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// An observation the row showed, by its sequence number, and the version
/// it carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedVersion {
    pub observation: i64,
    pub version: String,
}

/// The apt origin types the snapshot freezes (PLAN Task 33 Batch 1).
pub use ud_root_proto::origin::{AptOrigin, origins_ok};

/// One item of a click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickItem {
    pub item_id: String,
    /// [`crate::machine::ItemIdentity::key`] of the item.
    pub item_key: String,
    pub host_id: String,
    pub enrolment_rev: i64,
    pub destination: Destination,
    /// `None` exactly for a local host.
    pub host_key: Option<String>,
    /// The enrolled account the item runs as, and its login key.
    pub account: String,
    pub login_key_id: String,
    pub record_id: String,
    /// The catalog revision: the card revision.
    pub catalog_rev: i64,
    pub card_sha256: String,
    pub installed: ObservedVersion,
    pub upstream: ObservedVersion,
    pub target_version: String,
    /// The wrapper as enrolled, if the host has one.
    pub wrapper: Option<WrapperInstall>,
    /// The owner's host setting *user files are on network storage* as the
    /// click saw it (owner decision 50), frozen: on, a user-level item's
    /// root read that the wrapper refuses falls back to the account's own
    /// evidence, labelled; off, it fails.
    pub user_files_on_network: bool,
    /// An apt item's candidates' origins as the check's plan read them,
    /// frozen (PLAN Task 33 Batch 1; DESIGN 15.2.2): every one established,
    /// sorted by package. Pre-start reads them again, and the item's
    /// `apt-upgrade` carries them to the wrapper, which compares them
    /// inside the call. Empty for any other item, and for a snapshot from
    /// before them, which the desk's driver does not run.
    pub apt_origins: Vec<AptOrigin>,
    /// An account npm item's origin, frozen (PLAN Task 33 Batch 5; DESIGN
    /// 15.2.2): the registry its install names, read again before it runs.
    /// `None` for any other item.
    pub npm_origin: Option<crate::npm_origin::NpmOrigin>,
    /// The approval of the card's `command` check the click rests on,
    /// frozen (DESIGN 15.2.3): every run of the check
    /// for this item needs exactly that approval still live. `None` for a
    /// card without one.
    pub command_approval: Option<crate::approval::Frozen>,
    /// The system packages row's item: the vector's two frozen sets (its
    /// selected set's origins in `apt_origins`), and the tracked items'
    /// health units the click covers restarting. `None` for a tracked item.
    pub system: Option<SystemClick>,
}

/// What a click of the system packages row freezes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemClick {
    pub selection: crate::system::Selection,
    /// The tracked items' health units the selection changes, as the row
    /// listed them ([`crate::system::restartable_of`]): the only units the
    /// run may restart.
    pub restart: Vec<String>,
    /// The host's tracked apt items as the click's catalog held them, sorted
    /// by record id: the run reads each one's typed health checks.
    pub tracked: Vec<crate::system::Tracked>,
}

/// One click: its batch and the items it fixed, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickSnapshot {
    pub batch_id: String,
    /// Generated when the page was rendered (14.1 item 3).
    pub click_id: String,
    pub created_at: DateTime<Utc>,
    pub items: Vec<ClickItem>,
}

impl ClickItem {
    pub fn validate(&self) -> Result<(), ClickError> {
        let e = |m: String| ClickError(format!("item {:?}: {m}", self.item_id));
        if !id_ok(&self.item_id) {
            return Err(e("invalid item id".into()));
        }
        if !item_key_ok(&self.item_key) {
            return Err(e("invalid item key".into()));
        }
        if !hosts::validate_id(&self.host_id) || !hosts::validate_id(&self.record_id) {
            return Err(e("invalid host or record id".into()));
        }
        if self.enrolment_rev < 1 || self.catalog_rev < 1 {
            return Err(e("revisions start at 1".into()));
        }
        self.destination.validate().map_err(|x| e(x.0))?;
        let key_ok = match (&self.destination, &self.host_key) {
            (Destination::Local, None) => true,
            (Destination::Ssh { .. }, Some(fp)) => enrolment::fingerprint_ok(fp),
            _ => false,
        };
        if !key_ok {
            return Err(e(
                "an SSH host needs a host key, and a local one has none".into()
            ));
        }
        hosts::validate_user(&self.account).map_err(|x| e(x.to_string()))?;
        if !enrolment::key_id_ok(&self.login_key_id) {
            return Err(e("invalid login key id".into()));
        }
        if !enrolment::sha256_hex_ok(&self.card_sha256) {
            return Err(e("card_sha256 must be 64 lower-case hex digits".into()));
        }
        let observed = self.system.is_none();
        for (what, o) in [("installed", &self.installed), ("upstream", &self.upstream)] {
            if (observed && o.observation < 1) || !version_ok(&o.version) {
                return Err(e(format!("invalid {what} observation")));
            }
        }
        if let Some(sys) = &self.system {
            let names: Vec<&str> = sys
                .selection
                .selected
                .iter()
                .map(|(p, _)| p.as_str())
                .collect();
            let origins: Vec<&str> = self
                .apt_origins
                .iter()
                .map(|o| o.package.as_str())
                .collect();
            if sys.selection.vector < 1
                || sys.selection.selected.is_empty()
                || names != origins
                || self
                    .apt_origins
                    .iter()
                    .zip(&sys.selection.selected)
                    .any(|(o, (_, c))| o.version != *c)
                || !sys.restart.windows(2).all(|w| w[0] < w[1])
                || !sys.restart.iter().all(|u| crate::catalog::valid_unit(u))
                || !sys
                    .tracked
                    .windows(2)
                    .all(|w| w[0].record_id < w[1].record_id)
                || !sys.tracked.iter().all(|t| {
                    t.unit.as_deref().is_none_or(crate::catalog::valid_unit)
                        && t.process.as_deref().is_none_or(|p| p.starts_with('/'))
                        && t.compose
                            .as_ref()
                            .is_none_or(|c| c.file.starts_with('/') && !c.services.is_empty())
                        && t.packages
                            .iter()
                            .all(|p| ud_root_proto::grammar::deb_package_ok(p))
                })
                || crate::system::restartable_of(&sys.selection, &sys.tracked) != sys.restart
            {
                return Err(e(
                    "the system row's selection, its origins or its units are not well formed"
                        .into(),
                ));
            }
        }
        if !version_ok(&self.target_version) {
            return Err(e("invalid target version".into()));
        }
        if let Some(w) = &self.wrapper {
            w.validate().map_err(|x| e(x.0))?;
        }
        if !origins_ok(&self.apt_origins) || self.apt_origins.iter().any(|o| !o.established()) {
            return Err(e("invalid or unresolved apt origins".into()));
        }
        Ok(())
    }
}

impl ClickSnapshot {
    pub fn validate(&self) -> Result<(), ClickError> {
        if !id_ok(&self.batch_id) || !id_ok(&self.click_id) {
            return Err(ClickError("invalid batch or click id".into()));
        }
        if self.items.is_empty() || self.items.len() > MAX_ITEMS {
            return Err(ClickError(format!("a click snapshots 1-{MAX_ITEMS} items")));
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut keys = std::collections::BTreeSet::new();
        for i in &self.items {
            i.validate()?;
            if !ids.insert(i.item_id.as_str()) {
                return Err(ClickError(format!("item id {:?} appears twice", i.item_id)));
            }
            if !keys.insert(i.item_key.as_str()) {
                return Err(ClickError(format!(
                    "item {:?} is the same item as another in this click",
                    i.item_id
                )));
            }
        }
        for sys in self.items.iter().filter(|i| i.system.is_some()) {
            if self
                .items
                .iter()
                .any(|o| o.host_id == sys.host_id && o.item_id != sys.item_id)
            {
                return Err(ClickError(format!(
                    "a click holds either {}'s system packages row or its tracked rows, not both",
                    sys.host_id
                )));
            }
        }
        Ok(())
    }
}

/// What the installed version, read again just before an item starts,
/// decides (DESIGN 14.1 item 6; PLAN Task 28 Part A).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreStart {
    /// Unchanged since the click: the item starts.
    Start,
    /// Equal to or newer than the target: the item ends *already up to
    /// date*, and nothing runs.
    AlreadyUpToDate,
    /// Anything else: the item ends *changed since the click*, and why.
    ChangedSinceClick(String),
}

/// The pre-start decision for an item whose click saw `clicked` installed
/// and `target` as the target, given the installed version read now
/// (`None`: not installed). Compared under the card's scheme as the row's
/// decision compares them ([`crate::update_row`]): an unordered scheme
/// (a digest, `opaque`) is up to date only when it equals the target.
pub fn prestart_decision(
    scheme: crate::version::Scheme,
    clicked: &str,
    target: &str,
    now: Option<&str>,
) -> PreStart {
    // No text here repeats a version read, now's or the click's: the run
    // page shows it, in no-password viewing mode too (owner decision 53,
    // review P244-C2).
    let Some(now) = now else {
        return PreStart::ChangedSinceClick(
            "the item is no longer installed, though the click saw it installed".into(),
        );
    };
    if now == clicked {
        return PreStart::Start;
    }
    match crate::version::compare(scheme, now, target) {
        Ok(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater) => PreStart::AlreadyUpToDate,
        Ok(std::cmp::Ordering::Less) | Err(crate::version::VersionError::Unordered) => {
            PreStart::ChangedSinceClick(format!(
                "the installed version changed since the click, and is not the target {target} \
                 or newer"
            ))
        }
        Err(_) => PreStart::ChangedSinceClick(format!(
            "the installed version changed since the click, and cannot be compared with the \
             target {target}"
        )),
    }
}
