//! Seeds a state directory with the example catalog, a saved scope and
//! synthetic evidence for manual visual QA. Ignored unless UD_QA_STATE
//! names a directory: `UD_QA_STATE=/path cargo test -p ud-web --test
//! qa_seed -- --ignored`. Never touches a real host or registry.

mod common;

use chrono::{Duration, Utc};
use common::examples;
use ud_core::evidence::{Axis, CheckOrigin, NewObservation, ObsState};
use ud_core::version::Release;
use ud_store::{Actor, CheckScope, Store};

#[test]
#[ignore = "manual QA helper"]
fn seed_qa_state() {
    let Ok(dir) = std::env::var("UD_QA_STATE") else {
        return;
    };
    let s = Store::open(std::path::Path::new(&dir)).unwrap();
    s.save_catalog(&examples(), Actor::Owner, 0).unwrap();
    let draft = s.scope().unwrap();
    s.save_scope(&draft.set, Actor::Owner, 0).unwrap();
    let now = Utc::now();
    let h = s
        .begin_check(
            CheckScope::All,
            CheckOrigin::Owner,
            now - Duration::minutes(5),
        )
        .unwrap();
    let at = now - Duration::minutes(4);
    let obs = |id: &str, axis, st, v: Option<&str>| {
        let mut o = NewObservation::new(id, axis, st, at);
        o.parsed_version = v.map(Into::into);
        o
    };
    let rel = |vs: &[(&str, &[&str])]| -> Vec<Release> {
        vs.iter()
            .map(|(v, tags)| {
                let mut r = Release::new(v);
                r.tags = tags.iter().map(|t| (*t).to_owned()).collect();
                r
            })
            .collect()
    };
    s.append_observation(
        &h,
        obs(
            "example-cli",
            Axis::Installed,
            ObsState::MetadataOnly,
            Some("3.4.1"),
        ),
        ud_core::evidence::ReadingSource::Desk,
    )
    .unwrap();
    let mut u = obs("example-cli", Axis::Upstream, ObsState::Fetched, None);
    u.releases = rel(&[
        ("3.4.1", &[]),
        ("3.5.0", &["latest"]),
        ("4.0.0-rc.1", &["next"]),
    ]);
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    s.append_observation(
        &h,
        obs(
            "example-cli-plugin",
            Axis::Installed,
            ObsState::MetadataOnly,
            Some("1.2.0"),
        ),
        ud_core::evidence::ReadingSource::Desk,
    )
    .unwrap();
    let mut u = obs(
        "example-cli-plugin",
        Axis::Upstream,
        ObsState::Fetched,
        None,
    );
    u.releases = rel(&[("1.2.0", &["latest"])]);
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    s.append_observation(
        &h,
        obs(
            "demo-node",
            Axis::Installed,
            ObsState::Verified,
            Some("22.19.0"),
        ),
        ud_core::evidence::ReadingSource::Desk,
    )
    .unwrap();
    let mut u = obs("demo-node", Axis::Upstream, ObsState::Fetched, None);
    u.releases = rel(&[("22.19.0", &[])]);
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    let mut off = obs("example-tool", Axis::Installed, ObsState::Offline, None);
    off.error_class = Some("connect".into());
    s.append_observation(&h, off, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    let mut u = obs("example-tool", Axis::Upstream, ObsState::Fetched, None);
    u.releases = rel(&[("2.8.0", &[]), ("2.9.0", &[])]);
    s.append_observation(&h, u, ud_core::evidence::ReadingSource::Desk)
        .unwrap();
    s.finish_check(&h, at).unwrap();
    println!("seeded {dir}");
}
