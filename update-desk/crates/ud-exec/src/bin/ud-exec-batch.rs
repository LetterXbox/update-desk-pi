//! Test helper (not part of the product CLI): runs one approved batch with
//! the local transport, so tests can kill the executor mid-step.
//!
//! Usage: ud-exec-batch <state-dir> <batch-id> <PATH> [HOME]

use std::path::Path;
use std::time::Duration;

use ud_adapters::fetch::FixtureFetch;
use ud_adapters::transport::LocalTransport;
use ud_core::clock::SystemClock;
use ud_exec::{ExecContext, run_batch};
use ud_store::Store;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, state, batch, _path, ..] = args.as_slice() else {
        eprintln!("usage: ud-exec-batch <state-dir> <batch-id> <PATH> [HOME]");
        std::process::exit(2);
    };
    let store = Store::open(Path::new(state)).expect("open the state directory");
    let transport = LocalTransport;
    let fetch = FixtureFetch::new();
    let endpoints = ud_adapters::upstream::Endpoints::default();
    let redact = |s: &str| s.to_owned();
    let ctx = ExecContext {
        store: &store,
        transport: &transport,
        fetch: &fetch,
        endpoints: &endpoints,
        clock: &SystemClock,
        redact: &redact,
        step_timeout: Duration::from_secs(600),
        probe_timeout: Duration::from_secs(30),
        lease: Duration::from_secs(60),
        poll: Duration::from_millis(50),
    };
    match run_batch(&ctx, batch).await {
        Ok(o) => {
            println!("{}", o.state);
            std::process::exit(if o.state == "completed" { 0 } else { 1 });
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(3);
        }
    }
}
