//! Enrolled-account admission (decision 69 as decision 76 amends it; PLAN
//! Task 28b Part 2 *Admission*, Batch 1.3; reviews P288 §5, P290 §3,
//! P291-C8 and P297).
//!
//! **A pure model.** No route consults it until Batch 4, so nothing it
//! says changes who runs what yet.
//!
//! - **Evidence** ([`Admission`]): decision 69's three states, keyed by
//!   numeric UID with every local alias name, taken from a sealed result
//!   alone ([`Acquired::from_result`]). A result admits only the entry
//!   point and boundary that acquired it ([`Tag`]): "No entry point reuses
//!   another's result, or its own from an earlier boundary" (P291-C8).
//! - **Retired** (DESIGN 15.2.4): decision 76's wrapperless exception, its
//!   policy and its freeze on the click. Account methods follow 15.2.4's
//!   identity rule ([`crate::identity`]); what remains here is read only
//!   for display.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::enrolment::SeparationResult;

/// The three evidence states' names, as P288 §5 gives them.
pub const CHECKED_AUTHORITY: &str = "Checked authority detected";
pub const UNSUPPORTED_OR_UNKNOWN: &str = "Unsupported or unknown";
pub const NO_LISTED_TRIGGER: &str = "No listed trigger found";
/// Their consequences, as P288 §5 gives them.
pub const WATCH_ONLY: &str = "watch-only";
pub const ELIGIBLE: &str = "eligible for other gates";

/// A route by which authority was detected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// UID 0 is watch-only.
    Uid0,
    /// The identity is the control account's UID: an invalid enrolment.
    SharesControlUid,
    /// The identity is Pi's UID: an invalid enrolment.
    SharesPiUid,
    /// A positive effective sudo permission (P290 §3).
    Sudo,
    /// Effective membership of a listed group (the group's name).
    ListedGroup(String),
    /// Effective access to a listed socket (the daemon's name).
    ListedSocket(String),
    /// Access to protected credentials or the protected inventory.
    ControlAsset,
}

impl Route {
    pub fn text(&self) -> String {
        match self {
            Route::Uid0 => "UID 0".into(),
            Route::SharesControlUid => "the control account's UID (an invalid enrolment)".into(),
            Route::SharesPiUid => "Pi's UID (an invalid enrolment)".into(),
            Route::Sudo => "an effective sudo permission".into(),
            Route::ListedGroup(g) => format!("membership of the listed group {g}"),
            Route::ListedSocket(s) => format!("access to the listed {s} socket"),
            Route::ControlAsset => "access to a checked control asset".into(),
        }
    }
}

/// Evidence that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// No sealed separation result (no wrapper, no check, or none bound).
    NoSealedResult,
    /// The sealed result does not name this identity.
    NotInResult,
    /// The result was acquired by another entry point.
    OtherEntryPoint,
    /// The result was acquired at another boundary of this entry point.
    OtherBoundary,
    /// The desk's own machine, which Part 2 does not check (Part 3).
    LocalHost,
    /// The result maps one name to two UIDs (review P298-C2): none of its
    /// identities is resolved.
    ContradictoryIdentity,
    /// The result's binding no longer holds (review P301-C3): the host's
    /// settings or the trusted wrapper changed since it was checked.
    StaleResult,
    Identity,
    Sudo,
    Groups,
    Sockets,
    ControlAssets,
}

impl Missing {
    pub fn text(self) -> &'static str {
        match self {
            Missing::NoSealedResult => "no sealed separation result",
            Missing::NotInResult => "the sealed result does not name this account",
            Missing::OtherEntryPoint => "the result was acquired by another entry point",
            Missing::OtherBoundary => "the result was acquired at an earlier boundary",
            Missing::LocalHost => "Part 2 does not check the desk's own machine (Part 3)",
            Missing::StaleResult => {
                "the result was checked under other host settings or another wrapper"
            }
            Missing::ContradictoryIdentity => {
                "the sealed result gives one name two UIDs, so no identity in it is resolved"
            }
            Missing::Identity => "its identity is not resolved",
            Missing::Sudo => "its sudo policy is not resolved",
            Missing::Groups => "its groups are not resolved",
            Missing::Sockets => "its socket access is not resolved",
            Missing::ControlAssets => "its access to the checked control assets is not resolved",
        }
    }
}

/// Decision 69's evidence states (P288 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Admission {
    /// Checked authority detected: watch-only, with the detected route.
    CheckedAuthority { route: Route },
    /// Unsupported or unknown: watch-only, with the missing evidence.
    Unknown { missing: Missing },
    /// No listed trigger found: eligible for other gates; never described
    /// as "cannot reach root".
    NoListedTrigger,
}

impl Admission {
    pub fn watch_only(&self) -> bool {
        !matches!(self, Admission::NoListedTrigger)
    }

    /// The conservative combination of two states for one UID (review
    /// P298-C2): detected authority before unresolved evidence before no
    /// listed trigger, and between two of a kind the one that sorts first,
    /// so the order the names come in never matters.
    pub fn combine(self, other: Admission) -> Admission {
        let rank = |a: &Admission| match a {
            Admission::CheckedAuthority { .. } => 0,
            Admission::Unknown { .. } => 1,
            Admission::NoListedTrigger => 2,
        };
        match rank(&self).cmp(&rank(&other)) {
            std::cmp::Ordering::Less => self,
            std::cmp::Ordering::Greater => other,
            std::cmp::Ordering::Equal => {
                let key = |a: &Admission| serde_json::to_string(a).unwrap_or_default();
                if key(&self) <= key(&other) {
                    self
                } else {
                    other
                }
            }
        }
    }

    /// Its state's name.
    pub fn label(&self) -> &'static str {
        match self {
            Admission::CheckedAuthority { .. } => CHECKED_AUTHORITY,
            Admission::Unknown { .. } => UNSUPPORTED_OR_UNKNOWN,
            Admission::NoListedTrigger => NO_LISTED_TRIGGER,
        }
    }

    /// `Checked authority detected: watch-only (route: …)`, with the route
    /// or the missing evidence.
    pub fn text(&self) -> String {
        match self {
            Admission::CheckedAuthority { route } => {
                format!(
                    "{CHECKED_AUTHORITY}: {WATCH_ONLY} (route: {})",
                    route.text()
                )
            }
            Admission::Unknown { missing } => {
                format!(
                    "{UNSUPPORTED_OR_UNKNOWN}: {WATCH_ONLY} (missing: {})",
                    missing.text()
                )
            }
            Admission::NoListedTrigger => format!("{NO_LISTED_TRIGGER}: {ELIGIBLE}"),
        }
    }

    /// The state root's sealed check gave (`None`: it gave none, so the
    /// identity is not resolved).
    pub fn of_fact(fact: Option<&ud_root_proto::reply::AdmissionFact>) -> Admission {
        use ud_root_proto::reply::{AdmissionFact, AuthorityRoute, MissingEvidence};
        match fact {
            None => Admission::Unknown {
                missing: Missing::Identity,
            },
            Some(AdmissionFact::NoListedTrigger) => Admission::NoListedTrigger,
            Some(AdmissionFact::Unknown { missing }) => Admission::Unknown {
                missing: match missing {
                    MissingEvidence::Identity => Missing::Identity,
                    MissingEvidence::Sudo => Missing::Sudo,
                    MissingEvidence::Groups => Missing::Groups,
                    MissingEvidence::Sockets => Missing::Sockets,
                    MissingEvidence::ControlAssets => Missing::ControlAssets,
                },
            },
            Some(AdmissionFact::CheckedAuthority { route, detail }) => {
                let named = || detail.clone().unwrap_or_else(|| "unnamed".into());
                Admission::CheckedAuthority {
                    route: match route {
                        AuthorityRoute::Uid0 => Route::Uid0,
                        AuthorityRoute::Sudo => Route::Sudo,
                        AuthorityRoute::ListedGroup => Route::ListedGroup(named()),
                        AuthorityRoute::ListedSocket => Route::ListedSocket(named()),
                        AuthorityRoute::ControlAsset => Route::ControlAsset,
                    },
                }
            }
        }
    }
}

/// The entry points that acquire a result (PLAN *Freshness, per entry
/// point*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    /// A run's start: the pre-start check (`ud_exec::prestart::take_item`).
    RunStart,
    /// Within a run: the update step, each fix attempt, the backup, each
    /// restore and each verification sample.
    WithinRun,
    /// Recovery after a restart.
    Recovery,
    /// A card check.
    CardCheck,
    /// Monitoring reads, per scheduler pass and host.
    MonitoringRead,
    /// A discovery session.
    Discovery,
    /// An exploration call.
    Exploration,
    /// The capability probe and the owner's re-check.
    CapabilityProbe,
}

/// One boundary at which an entry point acquires a result: unique in this
/// process ([`Boundary::next`]), so no two acquisitions share one
/// (**designer's call**).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Boundary(u64);

impl Boundary {
    pub fn next() -> Boundary {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Boundary(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The entry point and boundary that acquired a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub entry: EntryPoint,
    pub boundary: Boundary,
}

impl Tag {
    /// A fresh boundary of `entry`.
    pub fn fresh(entry: EntryPoint) -> Tag {
        Tag {
            entry,
            boundary: Boundary::next(),
        }
    }
}

/// The identities of one sealed result, keyed by UID.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Facts {
    control_uid: u32,
    pi_uid: u32,
    /// Each UID's state, combined over every name sharing it.
    by_uid: BTreeMap<u32, Admission>,
    /// Every local name the result names (aliases included) and its UID.
    names: BTreeMap<String, u32>,
}

/// The facts of `f`, keyed by UID (review P298-C2): every name sharing a
/// UID shares one state, the conservative combination of what the result
/// gives each of them ([`Admission::combine`]), whatever their order and
/// whether an alias is listed under its identity or enrolled on its own.
/// A name given two UIDs makes the whole result unresolved.
fn index(f: &crate::enrolment::CheckedFacts) -> Result<Facts, Missing> {
    let mut names: BTreeMap<String, u32> = BTreeMap::new();
    let mut by_uid: BTreeMap<u32, Admission> = BTreeMap::new();
    let mut name = |n: &String, uid: u32| match names.insert(n.clone(), uid) {
        Some(other) if other != uid => Err(Missing::ContradictoryIdentity),
        _ => Ok(()),
    };
    for n in std::iter::once(&f.control.name).chain(&f.control.aliases) {
        name(n, f.control.uid)?;
    }
    for n in std::iter::once(&f.pi.name).chain(&f.pi.aliases) {
        name(n, f.pi.uid)?;
    }
    for e in &f.enrolled {
        for n in std::iter::once(&e.name).chain(&e.aliases) {
            name(n, e.uid)?;
        }
        let state = match by_uid.remove(&e.uid) {
            Some(prev) => prev.combine(e.admission.clone()),
            None => e.admission.clone(),
        };
        by_uid.insert(e.uid, state);
    }
    Ok(Facts {
        control_uid: f.control.uid,
        pi_uid: f.pi.uid,
        by_uid,
        names,
    })
}

/// The state of `who` under `facts`: UID 0 and the control account's and
/// Pi's UIDs are checked authority; otherwise the UID's combined state.
fn state_of(f: &Facts, who: Who<'_>) -> Admission {
    let uid = match who {
        Who::Uid(u) => u,
        Who::Name(n) => match f.names.get(n) {
            Some(u) => *u,
            None => {
                return Admission::Unknown {
                    missing: Missing::NotInResult,
                };
            }
        },
    };
    let checked = |route| Admission::CheckedAuthority { route };
    if uid == 0 {
        return checked(Route::Uid0);
    }
    if uid == f.control_uid {
        return checked(Route::SharesControlUid);
    }
    if uid == f.pi_uid {
        return checked(Route::SharesPiUid);
    }
    f.by_uid.get(&uid).cloned().unwrap_or(Admission::Unknown {
        missing: Missing::NotInResult,
    })
}

/// The state a page shows for `name` under a result's `facts`, by the same
/// rule as [`admit`], without an entry point (it admits nothing).
pub fn shown_state(facts: &crate::enrolment::CheckedFacts, name: &str) -> Admission {
    match index(facts) {
        Ok(f) => state_of(&f, Who::Name(name)),
        Err(missing) => Admission::Unknown { missing },
    }
}

/// A result as one entry point acquired it at one boundary. Its facts
/// come from a sealed result's alone: a result without them (none, or one
/// refused before its facts were bound, as every result is under Batch
/// 1's gate) admits no one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acquired {
    tag: Tag,
    facts: Option<Result<Facts, Missing>>,
}

impl Acquired {
    pub fn from_result(tag: Tag, result: Option<&SeparationResult>) -> Acquired {
        let facts = result.and_then(|r| r.facts.as_ref()).map(index);
        Acquired { tag, facts }
    }

    pub fn tag(&self) -> Tag {
        self.tag
    }
}

/// An identity to admit: by numeric UID, or by a local name, which the
/// result resolves to its UID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who<'a> {
    Uid(u32),
    Name(&'a str),
}

/// The admission state of `who` at the entry point and boundary `at`,
/// from `acquired` alone (PLAN Batch 1.3):
/// - no result, or one acquired by another entry point or at another
///   boundary: unsupported or unknown;
/// - UID 0, and the control account's or Pi's UID (an enrolled identity
///   colliding with them is an invalid enrolment): checked authority;
/// - otherwise the state the result gives the UID, which every alias name
///   shares; a UID or name the result does not hold: unknown.
pub fn admit(acquired: Option<&Acquired>, at: Tag, who: Who<'_>) -> Admission {
    let unknown = |missing| Admission::Unknown { missing };
    let Some(a) = acquired else {
        return unknown(Missing::NoSealedResult);
    };
    if a.tag.entry != at.entry {
        return unknown(Missing::OtherEntryPoint);
    }
    if a.tag.boundary != at.boundary {
        return unknown(Missing::OtherBoundary);
    }
    match &a.facts {
        None => unknown(Missing::NoSealedResult),
        Some(Err(missing)) => unknown(*missing),
        Some(Ok(f)) => state_of(f, who),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enrolment::{
        CheckedFacts, CheckedIdentity, EnrolledFacts, ResultBinding, ResultOutcome,
    };

    fn result(enrolled: Vec<EnrolledFacts>, control_aliases: Vec<String>) -> SeparationResult {
        SeparationResult {
            outcome: ResultOutcome::Refused,
            reasons: vec!["a reason".into()],
            profile: None,
            checked_at: None,
            binding: ResultBinding {
                settings_sha256: "aa".repeat(32),
                configuration_sha256: "bb".repeat(32),
                wrapper_sha256: "cc".repeat(32),
            },
            facts: Some(CheckedFacts {
                control: CheckedIdentity {
                    name: "update-desk".into(),
                    uid: 990,
                    aliases: control_aliases,
                },
                pi: CheckedIdentity {
                    name: "update-desk-pi".into(),
                    uid: 991,
                    aliases: Vec::new(),
                },
                enrolled,
            }),
            system: None,
        }
    }

    fn enrolled(name: &str, uid: u32, aliases: &[&str], a: Admission) -> EnrolledFacts {
        EnrolledFacts {
            name: name.into(),
            uid,
            aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
            admission: a,
        }
    }

    /// PLAN Batch 1.3, the model half of A7 and C8: UID 0, a refused
    /// alias, a collision with control or Pi, a host without a result, and
    /// a result reused across entry points or boundaries.
    #[test]
    fn identity_admission_states() {
        let r = result(
            vec![
                enrolled("alice", 1001, &["alice2"], Admission::NoListedTrigger),
                enrolled(
                    "bob",
                    1002,
                    &[],
                    Admission::CheckedAuthority { route: Route::Sudo },
                ),
                enrolled(
                    "carol",
                    1003,
                    &[],
                    Admission::Unknown {
                        missing: Missing::Groups,
                    },
                ),
                // Root reported a clean state, but the identity is UID 0,
                // or collides with control or Pi: the desk decides.
                enrolled("toor", 0, &[], Admission::NoListedTrigger),
                enrolled("ctl", 990, &[], Admission::NoListedTrigger),
                enrolled("pi2", 991, &[], Admission::NoListedTrigger),
            ],
            vec!["ud-alias".into()],
        );
        let at = Tag::fresh(EntryPoint::CardCheck);
        let a = Acquired::from_result(at, Some(&r));
        let admit = |who| admit(Some(&a), at, who);
        assert_eq!(admit(Who::Name("alice")), Admission::NoListedTrigger);
        assert_eq!(admit(Who::Uid(1001)), Admission::NoListedTrigger);
        // An alias shares its identity's state, the flagged one's too.
        assert_eq!(admit(Who::Name("alice2")), Admission::NoListedTrigger);
        assert_eq!(
            admit(Who::Name("bob")),
            Admission::CheckedAuthority { route: Route::Sudo }
        );
        assert!(admit(Who::Name("carol")).watch_only());
        // UID 0.
        for who in [Who::Uid(0), Who::Name("toor")] {
            assert_eq!(
                admit(who),
                Admission::CheckedAuthority { route: Route::Uid0 }
            );
        }
        // Collisions with control or Pi, and a control alias (refused).
        for who in [Who::Name("ctl"), Who::Name("ud-alias"), Who::Uid(990)] {
            assert_eq!(
                admit(who),
                Admission::CheckedAuthority {
                    route: Route::SharesControlUid
                },
                "{who:?}"
            );
        }
        assert_eq!(
            admit(Who::Name("pi2")),
            Admission::CheckedAuthority {
                route: Route::SharesPiUid
            }
        );
        // Not in the result.
        for who in [Who::Name("mallory"), Who::Uid(4242)] {
            assert_eq!(
                admit(who),
                Admission::Unknown {
                    missing: Missing::NotInResult
                }
            );
        }
        // A host without a result, and one without facts (Batch 1's gate).
        assert_eq!(
            super::admit(None, at, Who::Name("alice")),
            Admission::Unknown {
                missing: Missing::NoSealedResult
            }
        );
        let bare = SeparationResult {
            facts: None,
            ..r.clone()
        };
        let b = Acquired::from_result(at, Some(&bare));
        assert_eq!(
            super::admit(Some(&b), at, Who::Name("alice")),
            Admission::Unknown {
                missing: Missing::NoSealedResult
            }
        );
        // Reused across entry points, or across boundaries of one.
        let other_entry = Tag {
            entry: EntryPoint::Discovery,
            boundary: at.boundary,
        };
        assert_eq!(
            super::admit(Some(&a), other_entry, Who::Name("alice")),
            Admission::Unknown {
                missing: Missing::OtherEntryPoint
            }
        );
        let later = Tag::fresh(EntryPoint::CardCheck);
        assert_ne!(later.boundary, at.boundary);
        assert_eq!(
            super::admit(Some(&a), later, Who::Name("alice")),
            Admission::Unknown {
                missing: Missing::OtherBoundary
            }
        );
        assert_eq!(a.tag(), at);
        // The words: never "cannot reach root".
        for s in [
            Admission::NoListedTrigger,
            Admission::CheckedAuthority { route: Route::Sudo },
            Admission::Unknown {
                missing: Missing::NoSealedResult,
            },
        ] {
            assert!(!s.text().contains("cannot reach root"));
            assert!(s.text().starts_with(s.label()));
        }
        assert_eq!(
            Admission::NoListedTrigger.text(),
            "No listed trigger found: eligible for other gates"
        );
    }

    /// Review P298-C2: every name sharing a UID shares the most
    /// conservative state any of them has, in either input order, whether
    /// the alias is listed under its identity or enrolled on its own; a
    /// name given two UIDs resolves no identity of the result.
    #[test]
    fn names_sharing_a_uid_share_the_most_conservative_state() {
        let sudo = Admission::CheckedAuthority { route: Route::Sudo };
        let clean = Admission::NoListedTrigger;
        let unknown = Admission::Unknown {
            missing: Missing::Groups,
        };
        let at = Tag::fresh(EntryPoint::MonitoringRead);
        let cases = [
            // Two enrolled names on one UID, in both orders.
            vec![
                enrolled("alice", 1001, &[], sudo.clone()),
                enrolled("alias", 1001, &[], clean.clone()),
            ],
            vec![
                enrolled("alias", 1001, &[], clean.clone()),
                enrolled("alice", 1001, &[], sudo.clone()),
            ],
            // The alias listed under the identity and enrolled on its own.
            vec![
                enrolled("alice", 1001, &["alias"], clean.clone()),
                enrolled("alias", 1001, &[], sudo.clone()),
            ],
            vec![
                enrolled("alias", 1001, &[], sudo.clone()),
                enrolled("alice", 1001, &["alias"], clean.clone()),
            ],
        ];
        for enrolled_list in cases {
            let r = result(enrolled_list.clone(), Vec::new());
            let a = Acquired::from_result(at, Some(&r));
            for who in [Who::Name("alice"), Who::Name("alias"), Who::Uid(1001)] {
                assert_eq!(admit(Some(&a), at, who), sudo, "{who:?} {enrolled_list:?}");
            }
            assert_eq!(shown_state(r.facts.as_ref().unwrap(), "alias"), sudo);
        }
        // Unresolved evidence before no listed trigger, either order.
        for list in [
            vec![
                enrolled("alice", 1001, &[], clean.clone()),
                enrolled("alias", 1001, &[], unknown.clone()),
            ],
            vec![
                enrolled("alias", 1001, &[], unknown.clone()),
                enrolled("alice", 1001, &[], clean.clone()),
            ],
        ] {
            let r = result(list, Vec::new());
            let a = Acquired::from_result(at, Some(&r));
            assert_eq!(admit(Some(&a), at, Who::Name("alice")), unknown);
        }
        // Contradictory mappings: one name, two UIDs (two enrolled entries,
        // or an alias of the control account enrolled with another UID).
        for (list, control_aliases) in [
            (
                vec![
                    enrolled("alice", 1001, &[], clean.clone()),
                    enrolled("alice", 1002, &[], clean.clone()),
                ],
                Vec::new(),
            ),
            (
                vec![enrolled("twin", 1003, &[], clean.clone())],
                vec!["twin".to_owned()],
            ),
            (
                vec![
                    enrolled("alice", 1001, &["bob"], clean.clone()),
                    enrolled("bob", 1002, &[], clean.clone()),
                ],
                Vec::new(),
            ),
        ] {
            let r = result(list, control_aliases);
            let a = Acquired::from_result(at, Some(&r));
            for who in [Who::Name("alice"), Who::Uid(1001), Who::Name("bob")] {
                assert_eq!(
                    admit(Some(&a), at, who),
                    Admission::Unknown {
                        missing: Missing::ContradictoryIdentity
                    }
                );
            }
        }
        // `combine` is symmetric.
        for (x, y) in [(&sudo, &clean), (&unknown, &clean), (&sudo, &unknown)] {
            assert_eq!(x.clone().combine(y.clone()), y.clone().combine(x.clone()));
        }
    }
}
