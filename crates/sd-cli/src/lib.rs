//! `streamdeck-cli`: scripts and quick tests.
//!
//! - `paint` / `brightness` drive the deck directly when no daemon is running
//!   (brightness goes through the daemon if it is, so it persists).
//! - `gif check` / `gif trim` apply the 300-frame / 4 MB key-animation limits.
//! - `push-tile` / `remote-status` use the LAN API (any machine, needs a token).
//! - `status`, `token`, `asset`, `profile` use local IPC to the daemon.

pub mod direct;
pub mod gif;
pub use sd_client as lan;
