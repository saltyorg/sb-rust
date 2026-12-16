//! Consolidated integration tests for `sb-ops` (ADR-040).
//!
//! Stand-in executables are written via `sb_cli_core::testing::write_program`,
//! production executable writes hold `sb_cli_core::fork_lock::writing`, and
//! child spawns hold `sb_cli_core::fork_lock::forking`, so tests run
//! concurrently without a process-wide `SPAWNS` mutex (ADR-042).
//!
//! [`RUNNER_LOCK`] only coordinates `sb_term_ui::runner_live()`: tests whose
//! `Runner` never launches an attached child share the read lock concurrently,
//! while tests that suspend a `Runner` to launch an attached migration child
//! (`ansible-playbook`) take the write lock so `runner_live()` is false.

pub(crate) static RUNNER_LOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

mod etxtbsy;
mod gha;
mod setup;
mod shared;
mod update;
