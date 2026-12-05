//! Part D2c's read-only evidence. Bounds apply before evidence is stored.
use serde::{Deserialize, Serialize};

pub fn cgroup_ok(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 4096
        && !s.chars().any(char::is_control)
        && s.split('/')
            .skip(1)
            .all(|c| !c.is_empty() && c != "." && c != "..")
}
pub fn in_cgroup(child: &str, parent: &str) -> bool {
    cgroup_ok(parent)
        && (child == parent
            || child
                .strip_prefix(parent)
                .is_some_and(|s| s.starts_with('/')))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListeningSocket {
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub pid: u32,
    pub cgroup: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemServiceReport {
    pub unit: String,
    pub active_state: String,
    pub sub_state: String,
    pub control_group: String,
    pub listeners: Vec<ListeningSocket>,
    /// Review P330-2: the manager's job on the unit (its `Job` property,
    /// the canonical unit's, whatever name was read): its id, or empty when
    /// there is none. Absent when the report does not say (an older
    /// wrapper's): a recovery after a unit action whose end is not
    /// established waits for it to be present and empty, and an absent one
    /// is unknown, never "no job".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Review P331-1: every unit the manager has a job on now (from
    /// `list-jobs`, read whole), sorted, each once; absent when the report
    /// does not say, which a recovery takes as unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_jobs: Option<Vec<String>>,
}
impl SystemServiceReport {
    pub fn valid(&self) -> bool {
        crate::grammar::service_unit_ok(&self.unit)
            && !crate::SYSTEMD_SPECIAL_UNITS.contains(&self.unit.as_str())
            && [&self.active_state, &self.sub_state]
                .iter()
                .all(|s| crate::grammar::service_result_ok(s))
            && (self.control_group.is_empty() || cgroup_ok(&self.control_group))
            && self.active_jobs.as_ref().is_none_or(|v| {
                v.len() <= crate::reply::MAX_JOB_UNITS
                    && v.iter().all(|u| crate::reply::unit_name_ok(u))
                    && v.windows(2).all(|w| w[0] < w[1])
            })
            && self.job.as_deref().is_none_or(|j| {
                j.is_empty()
                    || (j.len() <= 10
                        && j.bytes().all(|b| b.is_ascii_digit())
                        && !j.starts_with('0'))
            })
            && self.listeners.len() <= 4096
            && self.listeners.iter().all(|l| {
                matches!(l.protocol.as_str(), "tcp" | "udp")
                    && l.pid > 0
                    && l.port > 0
                    && l.address.parse::<std::net::IpAddr>().is_ok()
                    && cgroup_ok(&l.cgroup)
                    && in_cgroup(&l.cgroup, &self.control_group)
            })
    }
}
/// What the current unit graph says of a restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartVerdict {
    Allowed,
    /// The unit is not there.
    Absent,
    /// The graph refuses it, however often it is judged.
    Refused,
    /// It could not be established.
    Unknown,
}

/// Why a restart is refused, at which unit of its closure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartRefusal {
    pub code: crate::Refusal,
    pub unit: String,
    /// The unit's `LoadState`, where it is not loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<String>,
}

/// `service restart-check`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartJudgment {
    pub unit: String,
    pub verdict: RestartVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<RestartRefusal>,
}

impl RestartJudgment {
    pub fn valid(&self) -> bool {
        crate::grammar::service_unit_ok(&self.unit)
            && !crate::SYSTEMD_SPECIAL_UNITS.contains(&self.unit.as_str())
            && (self.verdict == RestartVerdict::Refused) == self.refusal.is_some()
            && self.refusal.as_ref().is_none_or(|r| {
                crate::reply::unit_name_ok(&r.unit)
                    && r.load
                        .as_deref()
                        .is_none_or(crate::grammar::service_result_ok)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDeb {
    pub package: String,
    pub version: String,
    pub sha256: String,
}
impl SavedDeb {
    pub fn valid(&self) -> bool {
        crate::grammar::deb_package_ok(&self.package)
            && crate::grammar::deb_version_ok(&self.version)
            && crate::grammar::sha256_ok(&self.sha256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_restart_judgment_is_a_service_outcome_of_its_own() {
        let outcome = |j: &str| {
            serde_json::from_str::<crate::Outcome>(&format!(
                r#"{{"verb":"service","complete":true,"restart":{j}}}"#
            ))
        };
        for (ok, j) in [
            (true, r#"{"unit":"demo.service","verdict":"allowed"}"#),
            (true, r#"{"unit":"demo.service","verdict":"absent"}"#),
            (true, r#"{"unit":"demo.service","verdict":"unknown"}"#),
            (
                true,
                r#"{"unit":"demo.service","verdict":"refused","refusal":{"code":"unit_query_failed","unit":"gone.service","load":"not-found"}}"#,
            ),
            (
                true,
                r#"{"unit":"demo.service","verdict":"refused","refusal":{"code":"unit_reboot_action","unit":"-.mount"}}"#,
            ),
            (false, r#"{"unit":"demo.service","verdict":"refused"}"#),
            (
                false,
                r#"{"unit":"demo.service","verdict":"allowed","refusal":{"code":"unit_query_failed","unit":"gone.service"}}"#,
            ),
            (
                false,
                r#"{"unit":"demo.service","verdict":"refused","refusal":{"code":"unit_query_failed","unit":"a b"}}"#,
            ),
            (
                false,
                r#"{"unit":"demo.service","verdict":"refused","refusal":{"code":"unit_query_failed","unit":"a.service","load":"<b>"}}"#,
            ),
            (false, r#"{"unit":"reboot.target","verdict":"allowed"}"#),
        ] {
            assert_eq!(outcome(j).unwrap().valid(), ok, "{j}");
        }
        let judged = outcome(r#"{"unit":"demo.service","verdict":"allowed"}"#).unwrap();
        let mut changed = judged.clone();
        changed.changed = true;
        assert!(!changed.valid());
        let mut other = judged;
        other.verb = "host-facts".into();
        assert!(!other.valid());
    }
    #[test]
    fn service_report_validates_socket_identity_and_cgroup_boundaries() {
        let mut s = SystemServiceReport {
            unit: "demo.service".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            control_group: "/system.slice/demo.service".into(),
            listeners: vec![ListeningSocket {
                protocol: "tcp".into(),
                address: "::1".into(),
                port: 8080,
                pid: 12,
                cgroup: "/system.slice/demo.service/child".into(),
            }],
            job: Some(String::new()),
            active_jobs: Some(Vec::new()),
        };
        assert!(s.valid());
        s.listeners[0].cgroup = "/system.slice/demo.service-other".into();
        assert!(!s.valid());
        s.listeners[0].cgroup = s.control_group.clone();
        s.listeners[0].pid = 0;
        assert!(!s.valid());
        s.listeners.clear();
        s.control_group.clear();
        assert!(s.valid());
        s.unit = "systemd-reboot.service".into();
        assert!(!s.valid());
    }
    #[test]
    fn new_outcomes_reject_cross_verb_facts_and_bad_progress() {
        let mut o: crate::Outcome = serde_json::from_value(
            serde_json::json!({"verb":"deb-inventory","complete":true,"saved_debs":[]}),
        )
        .unwrap();
        assert!(o.valid());
        o.changed = true;
        assert!(!o.valid());
        o.changed = false;
        o.verb = "apt-refresh".into();
        assert!(!o.valid());
        let mut o: crate::Outcome = serde_json::from_value(
            serde_json::json!({"verb":"service","complete":false,"changed":true}),
        )
        .unwrap();
        assert!(o.valid());
        o.changed = false;
        assert!(!o.valid());
    }
    #[test]
    fn service_and_inventory_arguments_are_strict() {
        for name in ["demo.service", "demo@instance.service"] {
            assert!(crate::Verb::parse("service", &["status".into(), name.into()]).is_ok());
        }
        for name in [
            "demo.target",
            "demo@.service",
            "demo@a@b.service",
            "systemd-reboot.service",
            "--all",
            "../demo.service",
        ] {
            assert!(crate::Verb::parse("service", &["status".into(), name.into()]).is_err());
        }
        assert!(crate::Verb::parse("deb-inventory", &["demo-tool".into()]).is_ok());
        assert!(crate::Verb::parse("deb-inventory", &[]).is_err());
    }
}
