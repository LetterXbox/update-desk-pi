//! `ud-xfer`, the account helper (DESIGN 14.5 *As built (PLAN Task 28
//! Part B2)*): what keeps a user-level item's paths, and puts them back by
//! one rename each, as the item's account, without sudo.
//!
//! - [`proto`]: the `ud-xfer/1` protocol and the entry model, shared by
//!   the helper and the desk.
//! - [`host`] (Linux): the helper itself, the program `ud-xfer`, installed
//!   root-owned at [`proto::HELPER_PATH`] during the host's explicit setup
//!   and run as the item's account. It keeps nothing on the host but the
//!   item's lock file, in the account's runtime directory (review P219-C2,
//!   P221-C3): the authoritative backup and the journal of its renames are
//!   the desk's, since the account could alter a copy or a record kept
//!   there (14.5 *Backups*).
//! - [`desk`]: the desk's own store of those backups, in its state
//!   directory (owner-only, 0700): the files once per content, the
//!   manifest, and the restore record.
//!
//! **Why a separate program** (**designer's call**): not a mode of the
//! staged read helper, which the desk stages into the account's own cache
//! (the account could replace it) and whose contract is reads only; not a
//! mode of the root wrapper, whose sudo rule allows no arguments and whose
//! entry points stay root-only. The helper is unprivileged: it can do
//! nothing the account cannot already do to its own files, which is why it
//! may run as the account (an honest limit: another process of the account
//! can interfere with it, as with any of the account's files).

pub mod desk;
#[cfg(target_os = "linux")]
pub mod host;
pub mod proto;
