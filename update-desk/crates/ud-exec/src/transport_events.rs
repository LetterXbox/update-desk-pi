//! Review P329's ruling (a), the coordinator's follow-up, and P330-8: what
//! a run's transport has in force about how it reaches the host (its SSH
//! commands cannot share one connection, so each logs in on its own) goes
//! on the record of every run it affects, as a `transport` step, once per
//! run, login and reason, with the label every end of the run shows. A
//! fallback, never a refusal. The transport keeps its fallbacks standing
//! (never drained), so a later item of a batch that shares the transport
//! is shown them too. Recorded before each command's admission, for that
//! command's login; and before each step the run records and before its
//! end, for every login of the transport (the host's), so none is missed.

use std::collections::BTreeSet;

use ud_adapters::transport::Transport;
use ud_store::{Store, StoreError};

/// The user of a transport event's login (`<user>@<host id>`).
fn user_of(login: &str) -> &str {
    login.split_once('@').map_or(login, |(u, _)| u)
}

/// Records on `run_id` each fallback `transport` has in force that its
/// record lacks: for the login `user` when given (a command about to be
/// admitted), else for every login.
pub(crate) fn record(
    store: &Store,
    transport: &dyn Transport,
    run_id: &str,
    user: Option<&str>,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(), StoreError> {
    let events = transport.take_events();
    if events.is_empty() {
        return Ok(());
    }
    let recorded: BTreeSet<(String, String)> = store
        .run_steps(run_id)?
        .into_iter()
        .filter(|s| s.kind == ud_store::STEP_TRANSPORT)
        .filter_map(|s| {
            let v: serde_json::Value = serde_json::from_str(&s.detail_json).ok()?;
            Some((
                v["login"].as_str()?.to_owned(),
                v["what"].as_str()?.to_owned(),
            ))
        })
        .collect();
    for e in events {
        if user.is_some_and(|u| u != user_of(&e.login))
            || recorded.contains(&(e.login.clone(), e.what.clone()))
        {
            continue;
        }
        let mut detail = serde_json::Map::new();
        detail.insert("login".into(), e.login.into());
        detail.insert("what".into(), e.what.into());
        detail.insert(
            ud_store::TRANSPORT_LABEL_KEY.into(),
            ud_store::TRANSPORT_LABEL.into(),
        );
        store.record_run_step(
            run_id,
            ud_store::STEP_TRANSPORT,
            &serde_json::Value::Object(detail).to_string(),
            at,
        )?;
    }
    Ok(())
}
