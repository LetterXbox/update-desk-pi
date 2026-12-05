//! Update Desk adapters: transports (local, SSH, fake), the SSH
//! compatibility check, installed-version probes, upstream release sources
//! and the check runner.

pub mod admission;
pub mod app_state;
pub mod apt;
pub mod brew;
pub mod capability;
pub mod checker;
pub mod checker_fetch;
pub mod compose_check;
pub mod discovery;
pub mod docs;
pub mod enroll;
pub mod explore;
pub mod fetch;
pub mod health;
pub mod helper;
pub mod probes;
pub mod readers;
pub mod render;
pub mod root;
pub mod root_output;
pub mod runner;
pub mod ssh_compat;
pub mod transport;
pub mod upstream;
pub mod wrapper_release;
pub mod xfer_release;

pub mod checker_root;
