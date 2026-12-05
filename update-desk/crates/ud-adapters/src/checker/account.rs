//! The account an install root belongs to, settled before step 5 (DESIGN
//! 15.2.4 *Finding the account*, 3.7.0, 14.2 step 5; PLAN Task 33 Batch 6).
//!
//! An install root inside an enrolled per-user account's home is read
//! through that account's own login and its own read helper, never through
//! the control login's: the candidates are the accounts whose home, as the
//! control login's `getent passwd` reports it, contains the root; exactly
//! one must remain, its home must be a directory it owns reached without a
//! link, the identity rule must accept it, its helper must be staged, and
//! that helper must read the root as the account's directory. Anything
//! else refuses the read with a fixed class.

use ud_core::checker::{PathFact, PathKind, class};
use ud_core::enrolment::HostEnrolment;
use ud_core::hosts::HostSpec;
use ud_core::machine::{MachineSections, Update};

use super::{CheckTarget, CheckerDeps, argv, item_identity, path_facts, reader, run};
use crate::helper::{StagedHelper, reads_in_process};

/// How the install root is read.
#[derive(Debug, Clone)]
pub(crate) enum Route {
    /// Through the host's login: the root is in no enrolled per-user
    /// account's home, the card has none, or the desk reads in its own
    /// process.
    Control,
    Account(Box<Account>),
    /// Not read at all.
    Refused(&'static str),
}

/// The install root's account, settled.
#[derive(Debug, Clone)]
pub(crate) struct Account {
    pub name: String,
    pub uid: u32,
    pub login: HostSpec,
    pub staged: StagedHelper,
}

impl Account {
    /// `base` as this account reads it.
    pub fn target<'a>(&'a self, base: &CheckTarget<'_>) -> CheckTarget<'a> {
        CheckTarget {
            host: &self.login,
            staged: Some(self.staged.clone()),
            logins: base.logins.clone(),
            account_staged: Vec::new(),
            account_context: true,
            account_machine: base.account_machine.clone(),
        }
    }
}

/// `path` and each directory above it, from `/` down.
fn components(path: &str) -> Vec<String> {
    let mut out = vec!["/".to_owned()];
    let mut p = String::new();
    for c in path.split('/').filter(|c| !c.is_empty()) {
        p.push('/');
        p.push_str(c);
        out.push(p.clone());
    }
    out
}

/// Whether `home` contains `root`, component by component.
pub(crate) fn contains(home: &str, root: &str) -> bool {
    let h = components(home);
    let r = components(root);
    h.len() <= r.len() && h.iter().zip(&r).all(|(a, b)| a == b)
}

/// Whether every one of `paths` has a fact that is a directory (never a
/// link), and the last is owned by `uid`.
fn plain_dirs_owned(facts: &[PathFact], paths: &[String], uid: u32) -> bool {
    let fact = |p: &str| facts.iter().find(|f| f.path == p);
    paths
        .iter()
        .all(|p| fact(p).is_some_and(|f| f.kind == PathKind::Dir))
        && paths
            .last()
            .and_then(|p| fact(p))
            .is_some_and(|f| f.uid == Some(uid))
}

/// Why no account's login may be used on `target` now (DESIGN 15.2.4):
/// the host's machine id, read again through the control login, is
/// unreadable, the desk's own, or not the recorded current one. `None`
/// when it may.
pub(crate) async fn fresh_machine(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
) -> Option<&'static str> {
    let id = argv(&["cat", "/etc/machine-id"]);
    let fresh = match run(deps, target.host, &id).await {
        Ok(o) if o.code == Some(0) => ud_core::identity::machine_id_sha256(&o.stdout),
        _ => None,
    };
    let m = &target.account_machine;
    ud_core::identity::fresh_machine_refusal(
        m.desk.as_deref(),
        m.recorded.as_deref(),
        fresh.as_deref(),
    )
}

/// The control's route for an install root no enrolled per-user account's
/// home contains, unless it lies in the home of the host's Pi account
/// (`pi`, the control account's name with `-pi`, as the control login
/// reads it): an account the identity rule refuses (DESIGN 15.2.4). A host
/// with no such account keeps the control's route; one whose accounts
/// cannot be read is refused.
async fn in_pi_home(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    pi: Option<&str>,
    root: &str,
) -> Route {
    let Some(pi) = pi else {
        return Route::Control;
    };
    let pi_home = match run(deps, target.host, &argv(&["getent", "passwd", pi])).await {
        Ok(o) if o.code == Some(0) => super::parse_passwd_homes(&o.stdout).remove(pi),
        Ok(o) if o.code == Some(2) => return Route::Control,
        _ => return Route::Refused(class::ACCOUNT_HOMES_UNREAD),
    };
    match pi_home {
        Some(home) if home.starts_with('/') && contains(&home, root) => {
            Route::Refused(class::ACCOUNT_PI)
        }
        Some(home) if home.starts_with('/') => Route::Control,
        _ => Route::Refused(class::ACCOUNT_HOMES_UNREAD),
    }
}

/// Settles how `m`'s install root is read on `target`: only an account
/// kind's (npm, pip, `self_update`, `script`); any other is the control's.
pub(crate) async fn settle(
    deps: &CheckerDeps<'_>,
    target: &CheckTarget<'_>,
    m: &MachineSections,
    enrolment: Option<&HostEnrolment>,
) -> Route {
    if reads_in_process(target.host) {
        return Route::Control;
    }
    if !matches!(
        m.update,
        Update::Npm { .. } | Update::Pip { .. } | Update::SelfUpdate { .. } | Update::Script { .. }
    ) {
        return Route::Control;
    }
    let (Some(root), Some(e)) = (ud_core::checker::install_root(m), enrolment) else {
        return Route::Control;
    };
    let per_user: Vec<&str> = e
        .accounts
        .iter()
        .filter(|a| !a.dedicated)
        .map(|a| a.name.as_str())
        .collect();
    let control = e
        .accounts
        .iter()
        .find(|a| a.dedicated)
        .map(|a| a.name.as_str())
        .unwrap_or_default();
    let pi = ud_root_proto::accounts::pi_account_for(control);
    if per_user.is_empty() {
        return in_pi_home(deps, target, pi.as_deref(), &root).await;
    }
    let mut a = argv(&["getent", "passwd"]);
    a.extend(per_user.iter().map(|n| (*n).to_owned()));
    let out = match run(deps, target.host, &a).await {
        Ok(o) if o.code == Some(0) => o.stdout,
        _ => return Route::Refused(class::ACCOUNT_HOMES_UNREAD),
    };
    let homes = super::parse_passwd_homes(&out);
    let Some(uids) = ud_core::identity::parse_passwd(&out) else {
        return Route::Refused(class::ACCOUNT_HOMES_UNREAD);
    };
    let mut found = Vec::new();
    for n in &per_user {
        let (Some(home), Some(uid)) = (homes.get(*n), uids.get(*n)) else {
            return Route::Refused(class::ACCOUNT_HOMES_UNREAD);
        };
        if !home.starts_with('/') {
            return Route::Refused(class::ACCOUNT_HOMES_UNREAD);
        }
        if contains(home, &root) {
            found.push((*n, home.clone(), *uid));
        }
    }
    let (name, home, uid) = match found.as_slice() {
        [] => return in_pi_home(deps, target, pi.as_deref(), &root).await,
        [one] => one.clone(),
        _ => return Route::Refused(class::ACCOUNT_AMBIGUOUS),
    };
    if fresh_machine(deps, target).await.is_some() {
        return Route::Refused(class::ACCOUNT_MACHINE);
    }
    let home_path = components(&home);
    match path_facts(&reader(deps, target), std::slice::from_ref(&home)).await {
        Ok(f) if plain_dirs_owned(&f, &home_path, uid) => {}
        _ => return Route::Refused(class::ACCOUNT_HOME_OWNER),
    }
    let Some(login) = target.login(name).cloned() else {
        return Route::Refused(class::ACCOUNT_NO_LOGIN);
    };
    let Some(bound) = target.account_staged.iter().find(|h| h.account == name) else {
        return Route::Refused(class::ACCOUNT_READER_UNSTAGED);
    };
    if crate::capability::login_key_id(&login).ok().as_deref() != Some(bound.login_key_id.as_str())
    {
        return Route::Refused(class::ACCOUNT_LOGIN_KEY);
    }
    let staged = bound.staged.clone();
    if item_identity(deps, target.host, &login, name, control)
        .await
        .is_err()
    {
        return Route::Refused(class::ACCOUNT_REFUSED);
    }
    let account = Account {
        name: name.to_owned(),
        uid,
        login,
        staged,
    };
    let below: Vec<String> = components(&root)
        .into_iter()
        .skip(home_path.len() - 1)
        .collect();
    match path_facts(
        &reader(deps, &account.target(target)),
        std::slice::from_ref(&root),
    )
    .await
    {
        Ok(f) if plain_dirs_owned(&f, &below, uid) => Route::Account(Box::new(account)),
        Ok(_) => Route::Refused(class::ACCOUNT_ROOT_OWNER),
        Err(_) => Route::Refused(class::ACCOUNT_READER_FAILED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_home_contains_a_root_component_by_component() {
        assert!(contains("/home/demo", "/home/demo"));
        assert!(contains("/home/demo", "/home/demo/.npm-global"));
        assert!(contains("/home/demo/", "/home/demo/x"));
        assert!(!contains("/home/demo", "/home/demo2/x"));
        assert!(!contains("/home/demo/x", "/home/demo"));
        assert!(contains("/", "/opt/x"));
    }

    /// A Homebrew item is no account kind: its Cellar is read through the
    /// host's login as before, with nothing asked to find an account, even
    /// with a per-user account enrolled (a macOS host has no `getent`).
    #[tokio::test]
    async fn a_brew_card_keeps_the_control_route() {
        use ud_core::checker::{Author, CheckInput};
        use ud_core::enrolment::{
            Destination, EnrolledAccount, HostCapability, HostEnrolment, WrapperInstall,
        };
        let card = "card_version = 2\nid = \"demo-mac-demo\"\nname = \"Demo\"\nkind = \"app\"\nhost = \"demo-mac\"\n\
             [installed]\ntemplate = \"brew_formula_version\"\nformula = \"demo\"\nprefix = \"/opt/homebrew\"\n\
             [upstream]\nadapter = \"npm_registry\"\npackage = \"demo\"\nscheme = \"semver\"\nchannel = \"latest\"\n\
             [update]\nkind = \"brew\"\nformula = \"demo\"\n\
             [health]\ncommand = { argv = [\"/opt/homebrew/bin/demo\", \"--version\"] }\n\
             [backup]\n";
        let account = |name: &str, dedicated: bool| EnrolledAccount {
            name: name.into(),
            dedicated,
            login_key_id: "key".into(),
            user_manager: false,
        };
        let e = HostEnrolment {
            host_id: "demo-mac".into(),
            destination: Destination::Local,
            host_key: None,
            accounts: vec![account("update-desk", true), account("demo", false)],
            exploration_roots: vec!["/opt/homebrew".into()],
            account_homes: None,
            capability: HostCapability {
                systemd: false,
                wrapper: None::<WrapperInstall>,
                wrapper_trusted: false,
                dpkg_repack: false,
                clock_offset_ms: 0,
                observed_at: chrono::Utc::now(),
                separation: None,
                separation_result: None,
            },
        };
        let input = CheckInput::new(card, "demo-mac", Some((1, &e)), Author::Owner, vec![]);
        let parsed =
            ud_core::checker::parse_card(&input, &ud_core::templates::ProbeRegistry::builtin())
                .unwrap();
        let transport = crate::transport::FakeTransport::new(|_, argv| panic!("ran {argv:?}"));
        let http = crate::checker_fetch::CheckerHttp::new().unwrap();
        let fetch = crate::fetch::FixtureFetch::new();
        let endpoints = crate::upstream::Endpoints::default();
        let env = crate::transport::FixedEnv::standard(None);
        let redact = |s: &str| s.to_owned();
        let deps = CheckerDeps {
            transport: &transport,
            upstream: &http,
            installed_fetch: &fetch,
            endpoints: &endpoints,
            env: &env,
            timeout: std::time::Duration::from_secs(5),
            redact: &redact,
            stats: None,
            command: None,
            wrapper: None,
        };
        let host =
            HostSpec::ssh("demo-mac", "Demo", "update-desk", "192.0.2.10", None, None).unwrap();
        let target = CheckTarget::of(&host, None);
        let route = settle(&deps, &target, &parsed.machine, Some(&e)).await;
        assert!(matches!(route, Route::Control), "{route:?}");
        assert!(transport.calls().is_empty());
    }
}
