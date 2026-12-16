//! Consolidated integration tests for `sb-completion` (ADR-040).

/// Serializes stand-in script writes and spawns across all submodules in this
/// test binary (prevents ETXTBSY when `cargo test` shares one process).
pub(crate) static SPAWNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

mod install;
mod refresh;
