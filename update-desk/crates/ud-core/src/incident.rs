//! The incident record (PLAN Task 33 Batch 1; DESIGN 15.2.8 step 5):
//! versioned data, `ud-incident/1`, that a failed verification saves before
//! anything restores, and that a firefight (Stage 2) starts from.
//!
//! Every part is marked *collected*, *failed* (with the reason) or *not
//! attempted*, so a lost connection or an unreadable journal gives a
//! partial record, never a missing one. A text part says whether it is
//! complete or was cut, and log text is marked untrusted: it comes from
//! the host and the software that failed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The record's schema (**designer's call**).
pub const SCHEMA: &str = "ud-incident/1";

/// The parts, in the order DESIGN 15.2.8's table lists them.
pub const PARTS: [&str; 8] = [
    "incident",
    "card",
    "versions",
    "update_log",
    "health",
    "journal",
    "backups",
    "host",
];

/// How a part was collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartState {
    Collected,
    Failed,
    NotAttempted,
}

/// One part of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    pub state: PartState,
    /// Why it failed or was not attempted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Text from the host or the failing software (logs, command output):
    /// data, never instructions.
    #[serde(default)]
    pub untrusted: bool,
    /// For a text part: whether it is whole (`false`: cut at its bound).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(default)]
    pub data: serde_json::Value,
}

impl Part {
    pub fn collected(name: &str, data: serde_json::Value) -> Part {
        Part {
            name: name.to_owned(),
            state: PartState::Collected,
            reason: None,
            untrusted: false,
            complete: None,
            data,
        }
    }

    pub fn failed(name: &str, reason: &str) -> Part {
        Part {
            name: name.to_owned(),
            state: PartState::Failed,
            reason: Some(reason.to_owned()),
            untrusted: false,
            complete: None,
            data: serde_json::Value::Null,
        }
    }

    pub fn not_attempted(name: &str, reason: &str) -> Part {
        Part {
            state: PartState::NotAttempted,
            ..Part::failed(name, reason)
        }
    }

    /// Marked untrusted, and whole or cut.
    pub fn text(mut self, complete: bool) -> Part {
        self.untrusted = true;
        self.complete = Some(complete);
        self
    }
}

/// The record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncidentRecord {
    pub schema: String,
    pub incident_id: String,
    pub host_id: String,
    pub batch_id: String,
    pub item_id: String,
    pub run_id: String,
    /// Who opened it: `desk` (a failed verification).
    pub opened_by: String,
    pub opened_at: DateTime<Utc>,
    /// `captured`, then `restored`, `not_restored` or `uncertain`.
    pub state: String,
    pub parts: Vec<Part>,
}

impl IncidentRecord {
    pub fn new(
        incident_id: &str,
        ids: (&str, &str, &str, &str),
        opened_at: DateTime<Utc>,
    ) -> IncidentRecord {
        let (host_id, batch_id, item_id, run_id) = ids;
        IncidentRecord {
            schema: SCHEMA.to_owned(),
            incident_id: incident_id.to_owned(),
            host_id: host_id.to_owned(),
            batch_id: batch_id.to_owned(),
            item_id: item_id.to_owned(),
            run_id: run_id.to_owned(),
            opened_by: "desk".to_owned(),
            opened_at,
            state: "captured".to_owned(),
            parts: Vec::new(),
        }
    }

    /// Sets part `p`, replacing one of the same name.
    pub fn put(&mut self, p: Part) {
        match self.parts.iter_mut().find(|x| x.name == p.name) {
            Some(x) => *x = p,
            None => self.parts.push(p),
        }
    }

    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }

    /// Whether every part of [`PARTS`] is here, each exactly once, and no
    /// other: the shape a saved record has.
    pub fn complete_shape(&self) -> bool {
        self.schema == SCHEMA
            && self.parts.len() == PARTS.len()
            && PARTS
                .iter()
                .all(|n| self.parts.iter().filter(|p| p.name == *n).count() == 1)
    }

    /// Whether some part is not collected: a partial record.
    pub fn partial(&self) -> bool {
        self.parts.iter().any(|p| p.state != PartState::Collected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_record_names_each_part() {
        let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut r = IncidentRecord::new("inc-1", ("demo-vm", "b1", "i1", "r1"), at);
        for n in PARTS {
            r.put(Part::collected(n, serde_json::json!({})));
        }
        assert!(r.complete_shape() && !r.partial());
        r.put(Part::failed(
            "journal",
            "the wrapper refused: insecure_path",
        ));
        assert!(r.complete_shape() && r.partial());
        assert_eq!(r.part("journal").unwrap().state, PartState::Failed);
        let j = serde_json::to_string(&r).unwrap();
        assert!(j.contains("\"schema\":\"ud-incident/1\""));
        assert_eq!(serde_json::from_str::<IncidentRecord>(&j).unwrap(), r);
        let t = Part::collected("journal", serde_json::json!({"text": "x"})).text(false);
        assert!(t.untrusted && t.complete == Some(false));
    }
}
