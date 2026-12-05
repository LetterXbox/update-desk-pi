//! The owner's one-time approval on a card (DESIGN 15.2.3; 2.1, *Command
//! approval*): of an origin the desk could not establish, or of a
//! `command` health check. It binds the record the desk displayed, its card
//! revision, the host's enrolment, the account and the exact approved
//! inputs, and lapses when any of them changes or the owner withdraws it.
//! It never replaces the owner's Update click.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What an approval covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// An account npm item's registry (DESIGN 15.2.2).
    Origin,
    /// A `command` health check (DESIGN 15.2.7).
    Command,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Origin => "origin",
            Kind::Command => "command",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "origin" => Some(Kind::Origin),
            "command" => Some(Kind::Command),
            _ => None,
        }
    }
}

/// What the approval is bound to: the record as the desk displayed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub record_id: String,
    /// The card's digest ([`crate::click::card_sha256`]), the identity the
    /// row and the click use for the card.
    pub card_sha256: String,
    pub host_id: String,
    /// The host's enrolment revision.
    pub enrolment_rev: i64,
    /// The enrolled account the item runs as.
    pub account: String,
}

/// The exact inputs the owner approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Inputs {
    /// An npm package's registry for its scope, in its prefix.
    Origin {
        package: String,
        prefix: String,
        registry: String,
    },
    /// A `command` health check's argv.
    Command { argv: Vec<String> },
}

impl Inputs {
    pub fn kind(&self) -> Kind {
        match self {
            Inputs::Origin { .. } => Kind::Origin,
            Inputs::Command { .. } => Kind::Command,
        }
    }
}

/// A stored, live approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub approval_id: i64,
    pub binding: Binding,
    pub inputs: Inputs,
    /// [`digest`] of the binding and the inputs.
    pub digest: String,
}

/// An approval as a click freezes it, beside what it approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frozen {
    pub approval_id: i64,
    pub digest: String,
}

impl Approval {
    pub fn frozen(&self) -> Frozen {
        Frozen {
            approval_id: self.approval_id,
            digest: self.digest.clone(),
        }
    }
}

/// The digest an approval records (DESIGN 15.2.3): of the record id, the
/// card revision, the host enrolment, the account and every approved
/// input.
pub fn digest(b: &Binding, i: &Inputs) -> String {
    let text = serde_json::to_string(&(b, i)).expect("an approval serializes");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Approval {
    /// Whether this approval is still bound to `now`, the record as the
    /// desk sees it, and its digest is the one its fields give.
    pub fn binds(&self, now: &Binding) -> bool {
        &self.binding == now && digest(&self.binding, &self.inputs) == self.digest
    }

    /// Why this approval no longer covers `now`, or `None` when it does.
    pub fn lapsed(&self, now: &Binding) -> Option<&'static str> {
        let b = &self.binding;
        if digest(b, &self.inputs) != self.digest {
            Some("its record does not match its digest")
        } else if b.record_id != now.record_id || b.card_sha256 != now.card_sha256 {
            Some("the card has a new revision")
        } else if b.host_id != now.host_id || b.enrolment_rev != now.enrolment_rev {
            Some("the host's enrolment changed")
        } else if b.account != now.account {
            Some("the item's account changed")
        } else {
            None
        }
    }
}

/// The live approval of `kind` among `approvals` bound to `now`, if any.
pub fn live<'a>(approvals: &'a [Approval], kind: Kind, now: &Binding) -> Option<&'a Approval> {
    approvals
        .iter()
        .find(|a| a.inputs.kind() == kind && a.binds(now))
}

/// What the page offers the owner to approve on a row: the record as the
/// row sees it and the inputs the desk observed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub binding: Binding,
    pub inputs: Inputs,
}

/// The page's warning for an approved command (DESIGN 3.1, 15.2.3).
pub fn command_warning(account: &str, host: &str) -> String {
    format!(
        "This command runs with the full rights of {account} on {host}. Update Desk cannot tell \
         whether it is read-only. It runs repeatedly and automatically: at every re-check of the \
         card, the scheduled ones included, and at every verification and restore confirmation. \
         Exiting 0 does not make it read-only."
    )
}
