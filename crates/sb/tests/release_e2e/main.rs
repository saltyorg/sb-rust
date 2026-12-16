//! Consolidated seam-free end-to-end tests for `sb` (ADR-040).
//!
//! Every test in this binary needs no binary-side `testing` feature seam
//! and runs against the real non-`testing` release binary in `check.sh full`
//! (`SB_TEST_BINARY=target/release/sb`).

#[path = "../common/mod.rs"]
mod common;
#[path = "../dead_dns/mod.rs"]
mod dead_dns;
#[path = "../logs_containers/mod.rs"]
mod logs_containers;
#[path = "../logs_pty/mod.rs"]
mod logs_pty;
#[path = "../nobody/mod.rs"]
mod nobody;
#[path = "../processes/mod.rs"]
mod processes;
#[path = "../root_gate/mod.rs"]
mod root_gate;
#[path = "../tag_cache/mod.rs"]
mod tag_cache;

mod blank_line;
mod colour;
mod docker;
mod docker_control;
mod docker_control_signals;
mod docker_engine;
mod docker_signals;
mod entropy;
mod errors;
mod help;
mod isolation;
mod json_contract;
mod key_exchange;
mod logs;
mod motd;
mod run_log;
mod theme_config;
mod unprivileged;
mod validate_config;
mod validate_config_signals;
mod verbose;
mod version;
