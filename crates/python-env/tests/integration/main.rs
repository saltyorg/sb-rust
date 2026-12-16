//! Consolidated integration tests for `sb-python-env` (ADR-040).
//!
//! Stand-in executables are written via `sb_cli_core::testing::write_program`,
//! production executable writes (`uv`, `wrappers`, `sb_release::download`)
//! hold `sb_cli_core::fork_lock::writing`, and `sb-exec` holds
//! `sb_cli_core::fork_lock::forking`, so tests run concurrently without a
//! process-wide `SPAWNS` mutex (ADR-042).

mod deadsnakes;
mod fact;
mod healing;
mod probes;
mod reconcile;
mod staging;
mod uv;
mod verify;
