//! Consolidated `testing`-seam end-to-end tests for `sb` (ADR-040).
//!
//! Tests in this binary depend on `testing`-feature environment seams
//! (`SB_TEST_RUN_LOCK_DIR`, `SB_TEST_PYTHON_ENV_ROOT`, `SB_RELEASE_TEST_BASES`,
//! `SB_TEST_COMPLETION_ROOT`, `SB_TEST_MACHINE`, `SB_BENCH_TEST_NETWORK`, etc.).

#[path = "../common/mod.rs"]
mod common;
#[path = "../conditions/mod.rs"]
mod conditions;
#[path = "../nobody/mod.rs"]
mod nobody;
#[path = "../processes/mod.rs"]
mod processes;
#[path = "../raw_pty/mod.rs"]
mod raw_pty;
#[path = "../root_gate/mod.rs"]
mod root_gate;
#[path = "../sb_go_files/mod.rs"]
mod sb_go_files;
#[path = "../tag_cache/mod.rs"]
mod tag_cache;

mod announcements;
mod ansible;
mod ansible_signals;
mod bench;
mod branch;
mod branch_sandbox;
mod completion;
mod edit;
mod fact;
mod gha;
mod host_check;
mod python_env;
mod restore;
mod run_lock;
mod self_update;
mod setup;
mod update;
