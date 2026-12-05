//! proc: a crash between dispatch and exit is uncertainty, never a rerun
//! (DESIGN 5.2). The executor runs in a separate process that is killed.

mod common;

use std::time::{Duration, Instant};

use common::*;
use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_exec::{ExecError, recover, run_batch};
use ud_store::Store;

#[tokio::test]
#[ignore = "version-1 npm updates never run (DESIGN 15.2.4, 15.2.9); kept until decision 57 removes the version-1 executor"]
async fn crash_after_dispatch_row_is_uncertain_never_rerun() {
    let d = private_tempdir();
    let marker = d.path().join("started");
    let tool = Tool::new(
        d.path(),
        "a",
        "1.0.0",
        &format!("touch {}; sleep 3", marker.display()),
    );
    let state = d.path().join("state");
    let batch = {
        let store = Store::open(&state).unwrap();
        approve(
            &store,
            vec![item(
                "a",
                &tool,
                "1.0.0",
                "1.1.0",
                vec![vec![tool.install(), "1.1.0".into()]],
            )],
            chrono::Utc::now(),
            24,
        )
        // The store (and its instance lock) is dropped here.
    };
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ud-exec-batch"))
        .arg(&state)
        .arg(&batch)
        .arg("/usr/local/bin:/usr/bin:/bin")
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !marker.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the step never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // The executor dies between spawning the step and recording its exit.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    child.wait().unwrap();

    let store = reopen(&state);
    assert_eq!(store.dispatch_count(&batch, "i1.s1").unwrap(), 1);
    assert_eq!(store.batch_items(&batch).unwrap()[0].state, "dispatched");
    let clock = ud_core::clock::SystemClock;
    let fetch = FixtureFetch::new();
    let c = ctx(&store, &LocalTransport, &fetch, &clock);
    let r = recover(&c).await.unwrap();
    assert_eq!(
        r,
        [(batch.clone(), "i1".to_owned(), "needs_decision".to_owned())]
    );
    let it = &store.batch_items(&batch).unwrap()[0];
    assert!(
        it.detail
            .as_deref()
            .unwrap()
            .contains("outcome unknown after a restart"),
        "{it:?}"
    );
    let holds = store.active_holds().unwrap();
    assert_eq!((holds.len(), holds[0].state.as_str()), (1, "quarantined"));
    // Running the batch again does not run the step again.
    assert!(matches!(
        run_batch(&c, &batch).await,
        Err(ExecError::NotApproved(_))
    ));
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(tool.log_lines(), 1, "the script ran once");
    assert_eq!(store.dispatch_count(&batch, "i1.s1").unwrap(), 1);
}
