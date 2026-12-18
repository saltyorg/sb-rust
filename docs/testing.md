# Testing guide

How tests are structured, placed, and maintained in `sb-rust` (ADR-040). Read
this before adding, moving, or removing tests.

## 1. Layer ownership (put each test in one place)

| Layer | Where it lives | What it owns | What it does NOT own |
|---|---|---|---|
| **Unit tests** | Sibling `tests.rs` (or `tests/` submodule) beside the module under `crates/<crate>/src/` | Pure logic, parsers, formatting, edge cases, state transitions, secret redaction | Duplicating integration flows across crates; testing `src/testing*` fakes |
| **Library integration tests** | `crates/<crate>/tests/integration/` (single binary per crate) | Multi-module workflows, filesystem/git/HTTP/D-Bus/subprocess interactions, full error matrices for that crate | Re-testing another crate's internals |
| **Process-isolated tests** | Dedicated `crates/<crate>/tests/<name>.rs` binary | Only tests that mutate process-global state (tracing subscriber, signal handlers, panic hook, global runner-live atomic, or opt-in `live` daemon/container tests) | Normal subprocess or temp-dir tests that have no global conflict |
| **CLI end-to-end tests** | `crates/sb/tests/release_e2e/` and `crates/sb/tests/seam_e2e/` (plus standalone `hangup`) | CLI wiring, argument routing, exit codes, TTY/PTY and signal handling, JSON contract wiring, ELF/TLS build checks (`entropy`, `key_exchange`), and end-to-end smoke flows | Re-testing detailed library failure matrices already covered by `crates/<lib>/tests/`, or repeating `crates/sb/src/contract.rs` `--help`/arg checks |
| **Property & stateful tests** | Inside the owning crate's `tests.rs` or `tests/integration/` using `proptest` | Multi-step state machines (`ops/update`, `tui/viewer`), write-then-reopen size limits, quoting/parser round-trips, no-value-leak invariants, pagination chunking | Unbounded fuzz loops in `check.sh task` (keep default `proptest` case counts fast, ~32–64 cases; heavy fuzzing stays in scheduled/by-hand harnesses) |
| **Container & live suites** | `crates/*/tests/*.sh`, `install/tests/`, `conformance.yml`, `journal-matrix.yml` | Real Ubuntu releases, real `systemd`/`journalctl`, real shells, real Saltbox/Sandbox conformance | Testing mock/stub scripts that don't need containers |

## 2. Integration test binary rules (avoid binary sprawl)

Every top-level `crates/*/tests/*.rs` file compiles and links as a separate
executable across `cargo llvm-cov nextest`, `cargo test --profile release-tests`,
and every `cargo-mutants` pass.

- **In `crates/sb/tests/`:**
  - **`release_e2e`** (`crates/sb/tests/release_e2e/main.rs`): every CLI test
    that requires **no** binary-side `testing` feature seam. `scripts/check.sh full`
    runs the entire `release_e2e` binary against the real non-`testing` release
    binary (`SB_TEST_BINARY=target/release/sb`), so new seam-free tests gain
    shipped-binary coverage automatically.
  - **`seam_e2e`** (`crates/sb/tests/seam_e2e/main.rs`): CLI tests that require
    a `testing`-feature seam (`SB_TEST_RUN_LOCK_DIR`, `SB_TEST_PYTHON_ENV_ROOT`,
    `SB_RELEASE_TEST_BASES`, `SB_TEST_COMPLETION_ROOT`, `SB_TEST_MACHINE`,
    `SB_BENCH_TEST_NETWORK`, `SB_TEST_QUESTION_HOLD`, `SB_TEST_EXIT_DRAIN_MS`,
    `SB_TEST_REPEAT_WINDOW_MS`).
  - **`hangup`** (`crates/sb/tests/hangup.rs`): kept standalone because
    `crates/sb/tests/hangup-systemd.sh` builds `--test hangup` inside the
    systemd container.
  - Do **not** add new top-level `crates/sb/tests/*.rs` binaries unless an
    external harness builds that single test target.
- **In library crates:** put normal integration tests as submodules of a single
  `crates/<crate>/tests/integration/main.rs` binary. Keep standalone
  `crates/<crate>/tests/<topic>.rs` binaries only for process-global state
  (tracing subscribers, signal handlers, panic hooks, global atomics, or opt-in
  `live` tests) so `cargo test --profile release-tests` remains race-free.

## 3. Honest coverage & mutation scoping

- **Separate `tests.rs` files:** use `#[cfg(test)] mod tests;` with a sibling
  `tests.rs` (or `mod/tests.rs`), never an inline
  `#[cfg(test)] mod tests { ... }` block. `cargo-llvm-cov` automatically
  excludes `tests.rs` files from `lcov.info`; inline test blocks inflate both
  `diff-cover` and project line coverage with test lines. Every module
  outside the `testing` files below follows this since ADR-044, whose
  coverage floors leave the tests out.
- **Excluded from coverage:** `scripts/check.sh` excludes `src/testing*` and
  test/demo helper binaries (`src/bin/(exec-demo|demo|pty_child)\.rs`) from
  `lcov.info` via `--ignore-filename-regex`. Do not write unit tests solely to
  cover test fakes or helper harnesses; let real product tests exercise them.
- **Every crate has a `MUTATION_TESTERS` scope:** `scripts/check.sh` scopes
  every crate's mutation pass to itself plus the crates that exercise it
  (derived from `cargo metadata` reverse dependents; `mutation_check` verifies
  every named crate exists). When adding a crate or adding a crate to a
  `wrappers` list in `deny.toml`, update `MUTATION_TESTERS` in
  `scripts/check.sh` in the same commit.

## 4. What to write vs. what to avoid

- **Do write:**
  - **Multi-step stateful tests** when code manages persistent state, caches,
    retries, or cancellation (`ops/update`, `ops/setup`, `tui/viewer`,
    `python-env`, `config/facts`): test sequences like *step 1 succeeds -> step
    2 fails or cancels -> retry*, asserting invariants after every transition.
  - **Property-based tests (`proptest`)** for parsers, path/shell quoting,
    bounded buffers, write-then-reopen size limits, and secret/value non-leakage.
  - **Contract tests against real tools** (`git`, `dockerd`, `systemd`,
    `journalctl`, `ansible-playbook`) wherever a mock could encode false
    assumptions.
  - **Secret-redaction `Debug` and log tests** for any type holding credentials,
    tokens, or user config values.
- **Avoid:**
  - **Duplicate `--help`, hidden-flag, or extra-arg subprocess tests** in
    `crates/sb/tests/` — `crates/sb/src/contract.rs` and `help` already check
    the full command tree in-process.
  - **Identical multi-width snapshots** — if 80-column and 120-column outputs
    are identical, keep one snapshot and assert equality in code.
  - **Snapshots of test-seam error strings** that cannot appear in a shipped
    binary.
  - **Exact raw ANSI / column-padding assertions** unless the test is
    specifically verifying colour/theme/layout rendering.
  - **Copy-pasted fake HTTP servers or PTY helpers** — reuse shared helpers in
    `crates/sb/tests/common/` and crate `testing` modules.

## 5. Gate scripts and non-Rust tests

- Fast, offline script tests (`install/tests/policy.sh` on `x86_64`,
  `scripts/ci-rehearsal/test_job.py`, the parallel Python gate tests under
  `scripts/tests/` run via `python3 scripts/tests/run.py`,
  `scripts/release.test.sh`, `scripts/install-gitleaks.test.sh`) run in
  `scripts/check.sh fast` whenever the files they cover change (and on a clean
  tree).
- Keep gate scripts and their test harnesses in Python 3.10+ stdlib only (zero
  third-party packages, no Node.js runtime dependency; ADR-041). Keep each test
  method focused and parallel-safe (unique temp directories, markers, and
  probe filenames) so `scripts/tests/run.py` can execute them concurrently.
- `CONSTRAINTS.md` specifies `minimum` local versions for developer/gate tools
  so upgrading host tools does not break sibling branches; `.github/workflows/`
  keeps exact version pins for deterministic CI.
- All test data must be invented, never captured from a real host
  (`AGENTS.md`, Public repository rules).
