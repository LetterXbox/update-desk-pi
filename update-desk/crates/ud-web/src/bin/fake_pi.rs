//! `ud-assistant`'s `fake_pi`, built in this package too: Cargo tells only
//! the package that has a binary where it is, and this package's tests
//! start it as Pi (PLAN Task 19).

#[path = "../../../ud-assistant/src/bin/fake_pi.rs"]
mod fake;

fn main() {
    fake::main();
}
