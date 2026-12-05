//! Retiring a record (DESIGN 3.7.6). Deleting a record leaves nothing to
//! say why it went; a retirement keeps the reason, and keeps a lister from
//! offering the same package again as new.

use chrono::{DateTime, Utc};

use crate::catalog::Record;

/// Longest reason kept, in characters.
pub const REASON_MAX: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Retirement {
    pub record_id: String,
    pub host: String,
    pub retired_on: DateTime<Utc>,
    pub reason: String,
    /// The retired record's installed reader, as a suggestion carries it:
    /// with the record ID, the source IDs a later suggestion is matched by.
    pub installed: Option<toml::Table>,
}

impl Retirement {
    /// The retirement of `record`. Its source IDs come from the record
    /// itself, so they always match it.
    pub fn of(record: &Record, reason: &str, at: DateTime<Utc>) -> Result<Self, String> {
        Ok(Retirement {
            record_id: record.id.clone(),
            host: record.host.clone(),
            retired_on: at,
            reason: validate_reason(reason)?,
            installed: record.installed.as_ref().map(|t| t.to_table()),
        })
    }

    /// Whether a suggestion for `host` with this record ID or installed
    /// reader names the retired record.
    pub fn matches(&self, host: &str, record_id: &str, installed: Option<&toml::Table>) -> bool {
        host == self.host
            && (record_id == self.record_id
                || installed.is_some_and(|i| self.installed.as_ref() == Some(i)))
    }
}

/// A reason is 1 to [`REASON_MAX`] characters after trimming, on one line.
pub fn validate_reason(reason: &str) -> Result<String, String> {
    let r = reason.trim();
    if r.is_empty() {
        return Err("Give a reason for retiring the record".into());
    }
    if r.chars().count() > REASON_MAX {
        return Err(format!(
            "The reason must be at most {REASON_MAX} characters"
        ));
    }
    if r.chars().any(char::is_control) {
        return Err("The reason must be one line of printable text".into());
    }
    Ok(r.to_owned())
}

/// Why `record_id` cannot leave `cat`: every remaining record that refers
/// to it as its parent, shares its coordination group, or names it in a
/// custom step's effect set.
pub fn references(cat: &crate::catalog::Catalog, record_id: &str) -> Vec<String> {
    let Some(r) = cat.record(record_id) else {
        return Vec::new();
    };
    let mut why = Vec::new();
    for o in cat.records().iter().filter(|o| o.id != record_id) {
        if o.parent.as_deref() == Some(record_id) {
            why.push(format!("{} is its component", o.id));
        }
        if r.coordination_group.is_some() && o.coordination_group == r.coordination_group {
            why.push(format!("{} shares its coordination group", o.id));
        }
        let in_effect = o
            .update_plan
            .iter()
            .flat_map(|p| &p.custom_steps)
            .flat_map(|s| s.effect.iter().flat_map(|e| &e.records))
            .any(|m| m == record_id);
        if in_effect {
            why.push(format!("{} names it in a custom step's effect set", o.id));
        }
    }
    why
}
