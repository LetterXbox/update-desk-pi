//! Update Desk's assistant side (DESIGN 6, 7): the provider catalog,
//! endpoint validation, the Pi configuration Update Desk writes, the RPC
//! client and session (Task 15), the tool socket (Task 16), the launch
//! profile and startup contracts (Task 17), the connection test (Task
//! 18), and Pi as the update driver in the update launch mode (Task 28
//! Part C: `update_tools`, `update_driver`).

pub mod conntest;
pub mod jsonl;
pub mod launch;
pub mod providers;
pub mod rpc;
pub mod session;
pub mod startup;
pub mod tools;
pub mod update_driver;
pub mod update_tools;
