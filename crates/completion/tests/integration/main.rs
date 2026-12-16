//! Consolidated integration tests for `sb-completion` (ADR-040).
//!
//! Stand-in executables are written via `sb_cli_core::testing::write_program`,
//! so tests run concurrently without a process-wide `SPAWNS` mutex (ADR-042).

mod install;
mod refresh;
