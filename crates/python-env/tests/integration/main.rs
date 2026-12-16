//! Consolidated integration tests for `sb-python-env` (ADR-040).

/// Serializes stand-in script writes and spawns across all submodules in this
/// test binary (prevents ETXTBSY when `cargo test` shares one process).
pub(crate) static SPAWNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

mod deadsnakes;
mod fact;
mod healing;
mod probes;
mod reconcile;
mod staging;
mod uv;
mod verify;
