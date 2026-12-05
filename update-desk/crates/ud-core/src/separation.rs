//! The words of Task 28b Part 2's result (PLAN Task 28b Part 2, *The
//! result and its words*, Batch 1.2; reviews P288 §3, P290 §1, P291-Q9 and
//! P297 §2), and the state a host shows from its record.
//!
//! Every quoted text is the contract's, word for word: the label, the
//! nine limits (limits 7 and 9 as P297 §2 words them), the polkit scope,
//! the trust assumption, the four other states, and decision 76's labels.
//! No page, API answer or log line calls a host
//! *separated* without qualification.
//!
//! **Batch 1's gate** ([`PART2_ROUTES_BUILT`]): the desk accepts no
//! *passed* result until Batch 4 has moved the routes. Until then it
//! records every wrapper answer as *refused:* [`ROUTES_NOT_BUILT`].
//!
//! The states' words state the final policy (system items monitor only,
//! enrolled accounts watch-only). Until Batch 4 moves the routes they are
//! not yet enforced, and Batches 1 to 3 are not deployable (P291-C9).

use chrono::{DateTime, Utc};

use crate::admission::{Admission, Missing};
use crate::enrolment::{HostEnrolment, ProfileRef, ResultOutcome, SeparationResult};

/// Whether Part 2's routes are built (Batch 4). While `false`, the desk
/// records no *passed* result.
pub const PART2_ROUTES_BUILT: bool = false;

/// The reason every result is refused until Batch 4.
pub const ROUTES_NOT_BUILT: &str = "Part 2's routes are not built yet";

/// The label (P288 §3), its first line.
pub const PASSED_LABEL: &str = "System-item control separation checks passed";
/// The label's third line (P288 §3).
pub const APPLIES: &str = "Applies to the checked remote-host configuration and execution paths, subject to these limits:";

/// One recorded limit: its title and its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub title: &'static str,
    pub text: &'static str,
}

/// The nine limits (P288 §3; limits 7 and 9 as P297 §2 replaces and
/// extends them).
pub const LIMITS: [Limit; 9] = [
    Limit {
        title: "C6 — Other privileged endpoints",
        text: "Checks cover only the listed account grants and endpoints. Other Unix sockets, TCP endpoints, or privileged services may provide additional authority.",
    },
    Limit {
        title: "C7 — Privileged executables",
        text: "These checks do not inventory all setuid, setgid, or file-capability executables, including those on nonlocal filesystems.",
    },
    Limit {
        title: "C8 — Indirect authority",
        text: "Watch-only blocks direct execution as a flagged account. Shared scripts, configuration, credentials, or other inputs may still let another account acquire its authority, including root.",
    },
    Limit {
        title: "Ambient vulnerabilities",
        text: "Kernel, authentication, service, or privileged-program vulnerabilities are outside these checks.",
    },
    Limit {
        title: "Administrator changes and timing",
        text: "This is an installation/pre-start check, not continuous enforcement. Administrator changes after the check can invalidate it.",
    },
    Limit {
        title: "Prior compromise",
        text: "Passing these checks does not establish that the host was never compromised or has been recovered from privileged compromise.",
    },
    Limit {
        title: "Enrolled-account authority and evidence",
        text: "An admitted enrolled-account run retains that account’s authority. A run permitted by the owner’s wrapperless setting has not passed admission and may have administrative authority. In either case, the account’s own output and mutable files are not independent proof of correctness.",
    },
    Limit {
        title: "Privileged update operations",
        text: "Approved wrapper operations and the privileged code they invoke retain their documented authority. This result does not confine root or certify package scripts.",
    },
    Limit {
        title: "Scope of verification",
        text: "The result establishes the listed identity, policy, and control-channel checks. It does not certify every privilege route, application behavior, or the desk’s own machine. It does not cover user-level execution permitted without an admission check.",
    },
];

/// P290 §1's scope, which "must accompany the recorded limits".
pub const POLKIT_SCOPE: &str = "Polkit authorization is checked for Pi’s dedicated identity. Enrolled accounts’ polkit authority is not inventoried by decision 69. “No listed trigger found” does not establish that an enrolled account cannot obtain administrative authority.";

/// P290 §1's trust assumption, which the install page and the host page
/// state.
pub const TRUST_ASSUMPTION: &str = "Administrators must not use Pi’s identity for administrative sessions or authenticate privileged operations on its behalf.";

/// Decision 76's label (P297 §2, as P302 §3 words it), where the
/// wrapperless exception authorizes work.
pub const WRAPPERLESS_LABEL: &str = "Admission and numeric identity not independently checked — owner enabled wrapperless user-level work. This account may have administrative authority.";

/// P302 §3's account-evidence label, kept by DESIGN 15.2.4: every reading
/// on a remote host where root's accounts check has not passed, and every
/// result derived from it.
pub const TRANSPORT_EVIDENCE_LABEL: &str = "Account evidence — readings through this host’s transport login may be influenced by Pi. They are not independent proof of identity or correctness.";

/// The words for an installed version a reader cannot give (review P293
/// ruling 5, as P298 words it): "Installed version unavailable:
/// ⟨reason⟩." A value kept from before is shown only as historical, never
/// as current. Nothing produces this state until Batch 4's reader rules.
pub fn installed_unavailable(reason: &str, last: Option<(&str, DateTime<Utc>)>) -> String {
    let mut s = format!("Installed version unavailable: {reason}.");
    if let Some((v, at)) = last {
        s.push_str(&format!(
            " Last read {v} at {} (historical, not current).",
            when(&at)
        ));
    }
    s
}

/// What a passed result means for execution (**designer's call**, from
/// DESIGN 14.4 §1: PLAN gives the passed state no consequence sentence).
pub const PASSED_CONSEQUENCE: &str = "Pi's own commands for system items, and exploration, run as \
     Pi's dedicated identity, never as the control account; the control account runs only the \
     fixed control operations.";

/// A host's state (PLAN *The other states*, P291-Q9; decision 76).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    Passed {
        profile: ProfileRef,
        checked_at: DateTime<Utc>,
    },
    Refused {
        reason: String,
        profile: Option<ProfileRef>,
        checked_at: Option<DateTime<Utc>>,
    },
    Unknown {
        missing: String,
    },
    Stale {
        checked_at: Option<DateTime<Utc>>,
        why: String,
    },
    Local,
}

impl HostState {
    pub fn as_str(&self) -> &'static str {
        match self {
            HostState::Passed { .. } => "passed",
            HostState::Refused { .. } => "refused",
            HostState::Unknown { .. } => "unknown",
            HostState::Stale { .. } => "stale",
            HostState::Local => "local",
        }
    }

    /// Whether the host's system items may run Pi's commands: only on a
    /// current passed result.
    pub fn system_items_run(&self) -> bool {
        matches!(self, HostState::Passed { .. })
    }
}

/// An enrolled account's line: its admission evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStatus {
    Admission(Admission),
}

impl AccountStatus {
    pub fn text(&self) -> String {
        match self {
            AccountStatus::Admission(a) => a.text(),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AccountStatus::Admission(Admission::CheckedAuthority { .. }) => "checked_authority",
            AccountStatus::Admission(Admission::Unknown { .. }) => "unknown",
            AccountStatus::Admission(Admission::NoListedTrigger) => "no_listed_trigger",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountLine {
    pub name: String,
    pub uid: Option<u32>,
    pub status: AccountStatus,
}

/// What a host shows: its state, and every enrolled account's line apart
/// from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub state: HostState,
    pub accounts: Vec<AccountLine>,
    /// The evidence labels that go with the host's readings (P302 §3).
    pub notes: Vec<&'static str>,
}

fn when(t: &DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

impl Display {
    /// What a host's row and answers show of it (DESIGN 15.6, A9): its
    /// evidence labels only. The separation words describe a result the
    /// desk no longer acts on, so none is shown.
    pub fn shown(&self) -> &[&'static str] {
        &self.notes
    }

    /// The accounts' states: `alice: …; bob: …`, or `none` without any.
    pub fn accounts_text(&self) -> String {
        if self.accounts.is_empty() {
            return "none".into();
        }
        self.accounts
            .iter()
            .map(|a| format!("{}: {}", a.name, a.status.text()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The label's three lines for a passed result (P288 §3).
    pub fn label(&self) -> Option<[String; 3]> {
        match &self.state {
            HostState::Passed {
                profile,
                checked_at,
            } => Some([
                PASSED_LABEL.to_owned(),
                format!(
                    "Profile: {} · Checked: {}",
                    profile.text(),
                    when(checked_at)
                ),
                APPLIES.to_owned(),
            ]),
            _ => None,
        }
    }

    /// The host's sentence, with the profile and the observation time
    /// where there is one, and its execution consequence.
    pub fn headline(&self) -> String {
        let observed = |p: &Option<ProfileRef>, t: &Option<DateTime<Utc>>| match (p, t) {
            (Some(p), Some(t)) => format!(" Profile: {} · Checked: {}.", p.text(), when(t)),
            (Some(p), None) => format!(" Profile: {}.", p.text()),
            (None, Some(t)) => format!(" Checked: {}.", when(t)),
            (None, None) => String::new(),
        };
        match &self.state {
            HostState::Passed { .. } => {
                let [a, b, c] = self.label().expect("a passed state has its label");
                format!("{a}. {b}. {c} (see the limits). {PASSED_CONSEQUENCE}")
            }
            HostState::Refused {
                reason,
                profile,
                checked_at,
            } => format!(
                "System-item control separation checks did not pass: {reason}. System items on \
                 this host are monitor only. Enrolled accounts: {}.{}",
                self.accounts_text(),
                observed(profile, checked_at)
            ),
            HostState::Unknown { missing } => format!(
                "System-item control separation was not checked: {missing}. Until it is, system \
                 items on this host are monitor only and its enrolled accounts are watch-only."
            ),
            HostState::Stale { checked_at, why } => format!(
                "The system-item control separation result of {} no longer applies: {why}. \
                 Nothing starts on this host until a fresh check passes before the start.",
                checked_at
                    .as_ref()
                    .map_or_else(|| "an earlier check".into(), when)
            ),
            HostState::Local => "Not checked: this is the desk's own machine (Task 28b Part \
                                 3). Part 2 gives it no result."
                .into(),
        }
    }

    /// The whole text: the headline and, apart from it, the enrolled
    /// accounts' states (the refused sentence already names them).
    pub fn text(&self) -> String {
        let mut t = match &self.state {
            HostState::Refused { .. } => self.headline(),
            _ => format!(
                "{} Enrolled accounts: {}.",
                self.headline(),
                self.accounts_text()
            ),
        };
        for n in &self.notes {
            t.push(' ');
            t.push_str(n);
        }
        t
    }
}

/// What the host's record cannot show, besides itself: whether the record
/// was made under the host card as it is now, and the desk's trusted
/// wrapper now.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub settings_current: bool,
    pub trusted_wrapper: Option<&'a str>,
}

/// Why a record holds no result, as the unknown state names it.
fn missing_of(e: &HostEnrolment) -> String {
    let c = &e.capability;
    match (&c.wrapper, c.wrapper_trusted, &c.separation) {
        (None, _, _) => "no trusted root wrapper answered the last check".into(),
        (Some(_), false, _) => {
            "the installed root wrapper is not the desk's trusted release".into()
        }
        (Some(_), true, None) => {
            "Part 1's accounts check has not passed (re-check the host to see why)".into()
        }
        (Some(_), true, Some(_)) => "the installed root wrapper answers no separation check".into(),
    }
}

/// The state a host shows from its record `e` (or, after a probe, the
/// result the probe recorded or would have, `probed`), in `ctx`, under
/// Batch 1's gate ([`PART2_ROUTES_BUILT`]).
pub fn display_of(
    e: &HostEnrolment,
    probed: Option<&SeparationResult>,
    ctx: Context<'_>,
) -> Display {
    display_with(e, probed, ctx, PART2_ROUTES_BUILT)
}

/// As [`display_of`], with the gate given (review P298-C1): while
/// `routes_built` is false, a passed result never shows as passed (it
/// shows *refused:* [`ROUTES_NOT_BUILT`]), and no result's account
/// evidence is shown as established. Tests of the presentation a later
/// batch enables pass `true`; nothing in production does.
pub fn display_with(
    e: &HostEnrolment,
    probed: Option<&SeparationResult>,
    ctx: Context<'_>,
    routes_built: bool,
) -> Display {
    let local = e.destination == crate::enrolment::Destination::Local;
    let result = probed.or(e.capability.separation_result.as_ref());
    // Review P301-C3: whether the result's binding still holds, whatever
    // its outcome: the host card it was checked under, and the trusted
    // wrapper that answered.
    let binding_stale = result.and_then(|r| {
        if !ctx.settings_current {
            Some("the host's settings changed since")
        } else if ctx.trusted_wrapper != Some(r.binding.wrapper_sha256.as_str())
            || e.capability.actionable_wrapper().map(|w| w.sha256.as_str()) != ctx.trusted_wrapper
        {
            Some("the desk's trusted wrapper release changed since")
        } else {
            None
        }
    });
    let state = if local {
        HostState::Local
    } else {
        match result {
            None => HostState::Unknown {
                missing: missing_of(e),
            },
            Some(r) if r.outcome == ResultOutcome::Passed && !routes_built => HostState::Refused {
                reason: ROUTES_NOT_BUILT.into(),
                profile: r.profile.clone(),
                checked_at: r.checked_at,
            },
            Some(r) => match r.outcome {
                ResultOutcome::Refused => HostState::Refused {
                    reason: r.reasons.join("; "),
                    profile: r.profile.clone(),
                    checked_at: r.checked_at,
                },
                ResultOutcome::Passed => match (binding_stale, &r.profile, r.checked_at) {
                    (None, Some(p), Some(t)) => HostState::Passed {
                        profile: p.clone(),
                        checked_at: t,
                    },
                    (why, _, _) => HostState::Stale {
                        checked_at: r.checked_at,
                        why: why.unwrap_or("the result is incomplete").into(),
                    },
                },
            },
        }
    };
    // The accounts: from the result's facts while its binding holds,
    // whatever the system outcome (review P301-C3); never from a stale
    // result, a refused one's included, whose diagnostic stays shown.
    let held = result.and_then(|r| r.facts.as_ref());
    let facts = match &state {
        HostState::Passed { .. } | HostState::Refused { .. }
            if routes_built && binding_stale.is_none() =>
        {
            held
        }
        _ => None,
    };
    let stale_facts = routes_built && held.is_some() && binding_stale.is_some();
    let accounts = e
        .accounts
        .iter()
        .filter(|a| !a.dedicated)
        .map(|a| {
            let found = facts.and_then(|f| f.enrolled.iter().find(|x| x.name == a.name));
            let status = match (&state, facts) {
                (HostState::Local, _) => AccountStatus::Admission(Admission::Unknown {
                    missing: Missing::LocalHost,
                }),
                // The same UID-wide rule as admission (review P298-C2).
                (_, Some(f)) => AccountStatus::Admission(crate::admission::shown_state(f, &a.name)),
                (_, None) if stale_facts => AccountStatus::Admission(Admission::Unknown {
                    missing: Missing::StaleResult,
                }),
                (_, None) => AccountStatus::Admission(Admission::Unknown {
                    missing: Missing::NoSealedResult,
                }),
            };
            AccountLine {
                name: a.name.clone(),
                uid: found.map(|x| x.uid),
                status,
            }
        })
        .collect();
    let accounts_checked = e.capability.wrapper_trusted && e.capability.separation.is_some();
    let mut notes = Vec::new();
    if !local && !accounts_checked {
        notes.push(TRANSPORT_EVIDENCE_LABEL);
    }
    Display {
        state,
        accounts,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review P301-C3: a result's account evidence is shown only while its
    /// binding holds, whatever its outcome. A refused result with facts
    /// whose host settings changed keeps its diagnostic, and its accounts
    /// show as stale, never as eligible.
    #[test]
    fn a_refused_results_account_evidence_goes_stale_with_its_binding() {
        // A refused result that carries Alice's clean evidence (a later
        // batch, the routes built).
        let mut e = with(remote(), ResultOutcome::Refused, true);
        assert!(e.capability.separation_result.is_some());
        let current = display_with(&e, None, ctx(true), true);
        assert_eq!(current.state.as_str(), "refused");
        let alice = |d: &Display| {
            d.accounts
                .iter()
                .find(|a| a.name == "alice")
                .unwrap()
                .status
                .clone()
        };
        assert_eq!(
            alice(&current),
            AccountStatus::Admission(Admission::NoListedTrigger)
        );
        // The host card changes: the diagnostic stays, the evidence is stale.
        let stale = display_with(&e, None, ctx(false), true);
        assert_eq!(stale.state.as_str(), "refused");
        assert!(
            stale.headline().contains(ROUTES_NOT_BUILT),
            "{}",
            stale.headline()
        );
        assert_eq!(
            alice(&stale),
            AccountStatus::Admission(Admission::Unknown {
                missing: Missing::StaleResult
            })
        );
        assert!(
            !stale.text().contains("No listed trigger found"),
            "{}",
            stale.text()
        );
        // So does another trusted wrapper.
        let other = "ef".repeat(32);
        let rewrapped = display_with(
            &e,
            None,
            Context {
                trusted_wrapper: Some(&other),
                ..ctx(true)
            },
            true,
        );
        assert!(
            alice(&rewrapped)
                .text()
                .contains("checked under other host settings")
        );
        // And under the gate nothing is shown as established at all.
        assert_eq!(
            alice(&display_of(&e, None, ctx(true))),
            AccountStatus::Admission(Admission::Unknown {
                missing: Missing::NoSealedResult
            })
        );
        // Review P301-C2: the result is held beside Part 1's record, so a
        // record whose Part 1 check failed keeps it, Part 1 not fabricated.
        let mut failed = remote();
        failed.capability.separation = None;
        let failed = with(failed, ResultOutcome::Refused, true);
        assert_eq!(failed.capability.separation, None);
        assert!(failed.capability.separation_result.is_some());
        assert_eq!(
            display_with(&failed, None, ctx(true), true).state.as_str(),
            "refused"
        );
        // A pass still needs Part 1's success.
        let mut no_pass = remote();
        no_pass.capability.separation = None;
        e = no_pass.clone();
        let mut r = with(remote(), ResultOutcome::Passed, true)
            .capability
            .separation_result
            .unwrap();
        r.binding.configuration_sha256 = e.configuration_sha256();
        e.capability.separation_result = Some(r);
        assert!(
            e.validate()
                .unwrap_err()
                .0
                .contains("Part 1's accounts check")
        );
    }

    /// Review P298-C1: while Part 2's routes are not built, a passed
    /// result, however it came to be held, shows as refused, and no
    /// result's account evidence shows as established.
    #[test]
    fn a_held_pass_is_not_effective_while_the_routes_are_not_built() {
        let e = with(remote(), ResultOutcome::Passed, true);
        let d = display_of(&e, None, ctx(true));
        assert_eq!(d.state.as_str(), "refused");
        assert!(!d.state.system_items_run());
        assert_eq!(d.label(), None);
        assert!(d.headline().contains(ROUTES_NOT_BUILT), "{}", d.headline());
        assert!(d.accounts.iter().all(|a| a.status
            == AccountStatus::Admission(Admission::Unknown {
                missing: Missing::NoSealedResult
            })));
        // The same record with the routes built is passed.
        assert_eq!(
            display_with(&e, None, ctx(true), true).state.as_str(),
            "passed"
        );
    }

    /// Review P293 ruling 5, as P298 words it: an installed version a
    /// reader cannot give, with any kept value shown only as historical.
    #[test]
    fn an_unavailable_installed_version_is_never_shown_as_current() {
        assert_eq!(
            installed_unavailable("this reader runs a program", None),
            "Installed version unavailable: this reader runs a program."
        );
        let t = installed_unavailable(
            "the account is watch-only",
            Some(("1.2.3", DateTime::from_timestamp(1_800_000_000, 0).unwrap())),
        );
        assert!(t.starts_with("Installed version unavailable: the account is watch-only."));
        assert!(
            t.ends_with("Last read 1.2.3 at 2027-01-15 08:00:00 UTC (historical, not current).")
        );
    }

    /// No limit, label or state calls a host separated.
    #[test]
    fn the_words_never_say_separated() {
        let mut all: Vec<&str> = vec![
            PASSED_LABEL,
            APPLIES,
            POLKIT_SCOPE,
            TRUST_ASSUMPTION,
            WRAPPERLESS_LABEL,
            TRANSPORT_EVIDENCE_LABEL,
            PASSED_CONSEQUENCE,
            ROUTES_NOT_BUILT,
        ];
        for l in &LIMITS {
            all.push(l.title);
            all.push(l.text);
        }
        for w in all {
            assert!(!w.to_lowercase().contains("separated"), "{w}");
        }
        assert_eq!(LIMITS.len(), 9);
        const _: () = assert!(!PART2_ROUTES_BUILT);
    }

    use crate::enrolment::{
        CheckedFacts, CheckedIdentity, Destination, EnrolledAccount, EnrolledFacts, HostCapability,
        ResultBinding, Separation, WrapperInstall,
    };

    const SHA: &str = "abababababababababababababababababababababababababababababababab";

    fn remote() -> HostEnrolment {
        let account = |name: &str, dedicated| EnrolledAccount {
            name: name.into(),
            dedicated,
            login_key_id: "key-demo".into(),
            user_manager: true,
        };
        HostEnrolment {
            host_id: "demo-web".into(),
            destination: Destination::Ssh {
                address: "demo-web.example".into(),
                port: 22,
            },
            host_key: Some(format!("SHA256:{}", "A".repeat(43))),
            accounts: vec![
                account("update-desk", true),
                account("alice", false),
                account("bob", false),
            ],
            exploration_roots: Vec::new(),
            account_homes: None,
            capability: HostCapability {
                systemd: true,
                wrapper: Some(WrapperInstall {
                    version: "0.1.0".into(),
                    sha256: SHA.into(),
                }),
                wrapper_trusted: true,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
                separation: Some(Separation {
                    pi_account: "update-desk-pi".into(),
                    login_key_id: "key-demo".into(),
                    user_manager: true,
                }),
                separation_result: None,
            },
        }
    }

    fn with(mut e: HostEnrolment, outcome: ResultOutcome, facts: bool) -> HostEnrolment {
        let profile = ProfileRef {
            name: "debian13-stock".into(),
            version: 1,
            family: "cloud".into(),
        };
        let id = |name: &str, uid| CheckedIdentity {
            name: name.into(),
            uid,
            aliases: Vec::new(),
        };
        let r = SeparationResult {
            outcome,
            reasons: if outcome == ResultOutcome::Refused {
                vec![ROUTES_NOT_BUILT.into()]
            } else {
                Vec::new()
            },
            profile: Some(profile),
            checked_at: Some(DateTime::from_timestamp(1_800_000_000, 0).unwrap()),
            binding: ResultBinding {
                settings_sha256: "aa".repeat(32),
                configuration_sha256: e.configuration_sha256(),
                wrapper_sha256: SHA.into(),
            },
            facts: facts.then(|| CheckedFacts {
                control: id("update-desk", 990),
                pi: id("update-desk-pi", 991),
                enrolled: vec![
                    EnrolledFacts {
                        name: "alice".into(),
                        uid: 1001,
                        aliases: Vec::new(),
                        admission: Admission::NoListedTrigger,
                    },
                    EnrolledFacts {
                        name: "bob".into(),
                        uid: 1002,
                        aliases: Vec::new(),
                        admission: Admission::CheckedAuthority {
                            route: crate::admission::Route::Sudo,
                        },
                    },
                ],
            }),
            system: (outcome == ResultOutcome::Passed).then(|| crate::enrolment::SystemFacts {
                transition_sha256: "cd".repeat(32),
                polkit: ud_root_proto::reply::PolkitFacts {
                    state: ud_root_proto::reply::PolkitState::NotInstalled,
                    process_start: None,
                    load_report: false,
                },
            }),
        };
        e.capability.separation_result = Some(r);
        e.validate().unwrap();
        e
    }

    fn ctx(settings_current: bool) -> Context<'static> {
        Context {
            settings_current,
            trusted_wrapper: Some(SHA),
        }
    }

    /// PLAN Task 28b Part 2 Batch 1.2 (A9), the unit half: the passed,
    /// refused, unknown, stale and local cases (and 15.2.4's account
    /// evidence label), each with its profile and time where there is one, its
    /// execution consequence, and the enrolled accounts' states apart from
    /// system-item eligibility.
    #[test]
    fn scoped_result_displays_its_limits() {
        // Passed: the label, exactly, with the limits' scope named.
        let passed = display_with(
            &with(remote(), ResultOutcome::Passed, true),
            None,
            ctx(true),
            true,
        );
        assert_eq!(passed.state.as_str(), "passed");
        assert!(passed.state.system_items_run());
        let [l1, l2, l3] = passed.label().unwrap();
        assert_eq!(l1, "System-item control separation checks passed");
        assert_eq!(
            l2,
            "Profile: debian13-stock 1 (cloud) · Checked: 2027-01-15 08:00:00 UTC"
        );
        assert_eq!(
            l3,
            "Applies to the checked remote-host configuration and execution paths, subject to these limits:"
        );
        let t = passed.text();
        assert!(
            t.starts_with("System-item control separation checks passed. Profile:"),
            "{t}"
        );
        assert!(t.contains(PASSED_CONSEQUENCE), "{t}");
        assert!(
            t.ends_with(
                "Enrolled accounts: alice: No listed trigger found: eligible for other gates; \
                 bob: Checked authority detected: watch-only (route: an effective sudo \
                 permission)."
            ),
            "{t}"
        );
        // Refused (Batch 1's gate): the reason, monitor only, the accounts
        // apart (none admitted from a gated result, which has no facts).
        let refused = display_of(
            &with(remote(), ResultOutcome::Refused, false),
            None,
            ctx(true),
        );
        assert_eq!(
            refused.text(),
            "System-item control separation checks did not pass: Part 2's routes are not built \
             yet. System items on this host are monitor only. Enrolled accounts: alice: \
             Unsupported or unknown: watch-only (missing: no sealed separation result); bob: \
             Unsupported or unknown: watch-only (missing: no sealed separation result). \
             Profile: debian13-stock 1 (cloud) · Checked: 2027-01-15 08:00:00 UTC."
        );
        assert!(!refused.state.system_items_run());
        assert_eq!(refused.label(), None);
        // Unknown: a Part 1 record alone, and a host whose wrapper answered
        // no check.
        let unknown = display_of(&remote(), None, ctx(true));
        assert_eq!(
            unknown.headline(),
            "System-item control separation was not checked: the installed root wrapper answers \
             no separation check. Until it is, system items on this host are monitor only and \
             its enrolled accounts are watch-only."
        );
        assert!(
            unknown
                .text()
                .contains("alice: Unsupported or unknown: watch-only")
        );
        let mut bare = remote();
        bare.capability.separation = None;
        bare.capability.wrapper = None;
        bare.capability.wrapper_trusted = false;
        assert!(
            display_of(&bare, None, ctx(true))
                .headline()
                .contains("not checked: no trusted root wrapper answered the last check")
        );
        // Stale: the host card changed since, or the trusted wrapper did.
        let e = with(remote(), ResultOutcome::Passed, true);
        let stale = display_with(&e, None, ctx(false), true);
        assert_eq!(
            stale.headline(),
            "The system-item control separation result of 2027-01-15 08:00:00 UTC no longer \
             applies: the host's settings changed since. Nothing starts on this host until a \
             fresh check passes before the start."
        );
        assert!(!stale.state.system_items_run());
        // Review P301-C3: the held evidence shows as stale, never as current.
        assert!(stale.accounts.iter().all(|a| a.status
            == AccountStatus::Admission(Admission::Unknown {
                missing: Missing::StaleResult
            })));
        let other = "ef".repeat(32);
        let rewrapped = display_with(
            &e,
            None,
            Context {
                trusted_wrapper: Some(&other),
                ..ctx(true)
            },
            true,
        );
        assert!(
            rewrapped
                .headline()
                .contains("trusted wrapper release changed")
        );
        // Local: Part 3's.
        let mut local = remote();
        local.destination = Destination::Local;
        local.host_key = None;
        local.capability.separation = None;
        let l = display_of(&local, None, ctx(true));
        assert_eq!(
            l.headline(),
            "Not checked: this is the desk's own machine (Task 28b Part 3). Part 2 gives it no \
             result."
        );
        // DESIGN 15.2.4: the account-evidence label goes with every remote
        // host where root's accounts check has not passed, and only there;
        // the control account is never listed.
        assert!(!unknown.text().contains(TRANSPORT_EVIDENCE_LABEL));
        assert!(!l.text().contains(TRANSPORT_EVIDENCE_LABEL));
        let off = display_of(&bare, None, ctx(true));
        assert!(
            off.text().ends_with(TRANSPORT_EVIDENCE_LABEL),
            "{}",
            off.text()
        );
        assert!(off.accounts.iter().all(|a| a.name != "update-desk"));
        let mut untrusted = remote();
        untrusted.capability.wrapper_trusted = false;
        assert!(
            display_of(&untrusted, None, ctx(true))
                .text()
                .ends_with(TRANSPORT_EVIDENCE_LABEL)
        );
        // A probe's own result is shown before the record holds it.
        let gated = with(remote(), ResultOutcome::Refused, false);
        let shown = display_of(
            &remote(),
            gated.capability.separation_result.as_ref(),
            ctx(true),
        );
        assert_eq!(shown.state.as_str(), "refused");
        // Never an unqualified "separated", in any state.
        for d in [&passed, &refused, &unknown, &stale, &l, &off] {
            assert!(
                !d.text().to_lowercase().contains("separated"),
                "{}",
                d.text()
            );
        }
    }
}
