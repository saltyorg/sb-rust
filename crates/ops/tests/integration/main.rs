//! Consolidated integration tests for `sb-ops` (ADR-040).

/// Serializes stand-in script writes/spawns and attached runs across all
/// submodules in this test binary (prevents ETXTBSY and `RunnerLive`
/// collisions when `cargo test` shares one process).
pub(crate) static SPAWNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

mod etxtbsy;
mod gha;
mod setup;
mod shared;
mod update;
