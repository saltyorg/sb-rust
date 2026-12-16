# ADR-040: Testing structure, gate efficiency, and local tool version checks

## Status

Accepted (the maintainer, 2026-12-16).

## Date

2026-12-16

## Context

As the workspace grew to 18 crates, several structural bottlenecks accumulated in
the test suite, local gate (`scripts/check.sh`), and CI workflows:

1. **Integration test binary proliferation:** The workspace built 116
   integration test binaries (`crates/sb/tests/` alone had 40, and 12 library
   crates split non-isolated tests across multiple top-level binaries). Each
   top-level binary pays a full link step in debug, coverage, and mutation
   builds. Meanwhile, `SB_TEST_BINARY` release-binary verification only ran 7 of
   the 22 seam-free CLI test suites.
2. **Coverage dilution:** `cargo llvm-cov nextest` included `src/testing*` fake
   harnesses and demo binaries in `lcov.info`, inflating measured project
   coverage with test-support code rather than production code.
3. **Incomplete mutation-test coverage mapping:** `MUTATION_TESTERS` in
   `scripts/check.sh` listed only 4 crates (`sb-cli-core`, `sb-config`,
   `sb-exec`, `sb-repo`). Changes to any of the other 14 crates ran the entire
   workspace test suite per mutant, and `sb-journal` / `sb-tui` reverse
   dependents were not mapped.
4. **Local tool-version friction:** `CONSTRAINTS.md` pinned 10 local gate tools
   to `exact` versions and `tool_version` read `cargo install --list` before
   checking the binary actually on `PATH`. Local environments with newer patch
   releases (or without optional tools such as `cargo-mutants` during
   non-mutation runs) failed the gate before running any checks.
5. **Unwired fast checks and over-broad triggers:** `install/tests/policy.sh`
   and `scripts/ci-rehearsal/test_job.py` were not wired into `check.sh fast`,
   `cargo test --doc` compiled doc-test harnesses for all 18 crates even though
   only `sb-host` and `sb-term-ui` contain Rust doc tests, and
   `containers_changed` matched every `crates/*/tests/*.sh` file instead of
   only container-hosted suites.
6. **CI workflow redundancy:** `ci.yml` compiled `cargo-mutants` from source in
   `task` even though `task` runs with `SB_GATE_MUTATION=off`, installed
   `cargo-deny` in `task` where `fast` already ran it, and spawned a separate
   7th runner for `untagged`. `journal-matrix.yml` and `release.yml` compiled
   `cross` from source instead of using prebuilt archives, and `release.yml`
   started `gate`, `gate-arm64`, and `containers` before `plan` validated the
   tag.
7. **Low-value test churn and missing property/E2E coverage:** `crates/sb/tests/`
   carried 8 `--help`/error `insta` snapshots duplicating `crates/sb/src/contract.rs`,
   `crates/ops/src/bench/snapshots/` carried 12 byte-identical `-120.snap`
   duplicates of the `-80.snap` fixtures, and 4 crates carried unit tests
   exercising their own `src/testing*` fakes. Conversely, complex parsers,
   stateful TUI logic, shell quoting, and several CLI flags (`sb setup --discard-local`,
   `sb edit` filename aliases, `sb update --verify-venv`, `sb motd --all`) lacked
   property-based or end-to-end coverage.
8. **Cross-agent documentation:** Repository instructions lived exclusively in
   `CLAUDE.md`, requiring duplication or manual discovery for non-Claude coding
   agents, and no testing guide documented layer boundaries to prevent test
   proliferation from recurring.

## Decision

1. **Consolidate integration test binaries and expand release-binary verification:**
   - Merge `crates/sb/tests/` from 40 binaries into 3:
     - `release_e2e` (22 seam-free CLI suites + `logs_containers`),
     - `seam_e2e` (17 `testing`-seam CLI suites),
     - `hangup` (standalone for `hangup-systemd.sh`).
   - Update `scripts/check.sh` to run `-E 'binary_id(sb::release_e2e)'` against
     `SB_TEST_BINARY`, expanding release-binary verification from 7 to 22
     suites, and update `.config/nextest.toml`'s `journal-follow` filter to
     match `binary(release_e2e) & test(/^logs::/)`.
   - Consolidate non-isolated integration tests in 11 library crates into a
     single `tests/integration/main.rs` binary per crate, keeping
     process-global binaries (tracing subscriber, signal handler, panic hook,
     `RunnerLive`-conflicting `attached`/`run`, and live harnesses) standalone.
     Total workspace integration test targets drop from 116 to 49 (36
     standalone + 13 consolidated).
2. **Measure production code honestly in coverage:**
   - Pass `--ignore-filename-regex '(/testing(\.rs|/)|/src/bin/(exec-demo|demo|pty_child)\.rs$)'`
     to `cargo llvm-cov nextest` in `scripts/check.sh` (appending to
     `cargo-llvm-cov`'s built-in `tests.rs`/`tests/` exclusions). Existing
     `PROJECT_LINES_MIN` (98.40%) and `PROJECT_FUNCTIONS_MIN` (97.66%) remain
     unchanged.
3. **Complete `MUTATION_TESTERS` for all 18 workspace crates:**
   - Map every workspace crate in `scripts/check.sh`'s `MUTATION_TESTERS` to the
     workspace crates that exercise it (derived from `cargo metadata` reverse
     dependents, with targeted scopes for `sb-boxes`, `sb-toilet`, and
     `sb-journal`, and adding `sb-tui` → `sb sb-ops`), so mutation runs scope to
     affected packages for every crate.
4. **Local `minimum` tool rules with binary-first probes and exact CI pins:**
   - Change the 10 local tool rules in `CONSTRAINTS.md` from `exact` to
     `minimum`, while retaining exact version pins in `.github/workflows/*.yml`.
   - Read the actual binary's `--version` on `PATH` first in `tool_version`
     (falling back to `cargo install --list`), and skip requiring
     `cargo-mutants` or `diff-cover` when a run will not execute them
     (`SB_GATE_MUTATION=off`, clean tree, or `documents_only`).
5. **Tighten fast checks and CI workflows:**
   - Scope `cargo test --doc` dynamically to crates containing Rust doc-test
     fences, combine `testing_feature_check` and `post_quantum_feature_check`
     into one `cargo tree` pass, narrow `containers_changed` to actual
     container-tested suites, and wire `install/tests/policy.sh` (on `x86_64`)
     and `scripts/ci-rehearsal/test_job.py` into `check.sh fast`.
   - Remove redundant tool installs and fold `untagged` into `task` in `ci.yml`,
     switch `cross` installs to `taiki-e/install-action` in `journal-matrix.yml`
     and `release.yml`, and gate `release.yml`'s `gate` and `gate-arm64` jobs
     on `needs: [plan]` (keeping `containers` without `needs` so
     `scripts/ci-rehearsal.sh --containers` continues to rehearse it
     standalone, and retaining `crates/completion/tests/shells.test.sh`).
6. **Replace low-value test duplication with property and E2E tests:**
   - Remove the 8 redundant `crates/sb/tests/snapshots/` files (and `insta`
     from `crates/sb/Cargo.toml`), the 12 duplicate `*-120.snap` files in
     `crates/ops/src/bench/snapshots/` (asserting `120 == 80` in code), and
     self-tests of `src/testing*` fakes (plus the now-unused `tower`
     dev-dependency).
   - Add `proptest` (`default-features = false, features = ["std"]`) as a
     dev-dependency for property and stateful tests across `sb-ops`,
     `sb-docker`, `sb-tui`, and `sb-config`, always setting
     `failure_persistence: None` for sandbox compatibility.
   - Add end-to-end CLI tests for `sb setup --discard-local`, `sb edit`
     filename aliases, `sb update --verify-venv`, and `sb motd --all`.
7. **Standardize cross-agent instructions and testing guide:**
   - Move shared repository instructions to `AGENTS.md` (with `CLAUDE.md`
     importing `@AGENTS.md` plus Claude-specific addendum) and add
     `docs/testing.md` defining test layer boundaries, consolidation rules, and
     property-testing guidelines.

## Alternatives Considered

### Keep exact tool pins in `CONSTRAINTS.md`

- Pros: local developer machines always match CI patch versions.
- Cons: routine patch releases of `cargo-nextest`, `cargo-llvm-cov`, or
  `diff-cover` block local gate runs even when behavior is identical, and
  optional tools fail runs that never invoke them.
- Rejected: exact pins in `.github/workflows/*.yml` already guarantee
  reproducible CI builds, while `minimum` locally prevents drift below
  required features without blocking newer patch releases.

### Merge all `crates/sb/tests/` into a single binary

- Pros: 1 binary instead of 3.
- Cons: `SB_TEST_BINARY` tests the production release binary, which is compiled
  without `testing` seams; mixing seam-dependent tests into the same binary
  prevents running the full binary cleanly against `target/release/sb`.
  `hangup.rs` is also invoked directly by `hangup-systemd.sh`.
- Rejected: splitting into `release_e2e`, `seam_e2e`, and `hangup` maximizes
  release-binary coverage while keeping link overhead minimal.

## Consequences

- Fewer link steps across debug, coverage, and mutation runs; wider
  release-binary coverage (`release_e2e` covers 22 CLI suites).
- Coverage reports reflect production code rather than test fakes or demos.
- `CONSTRAINTS.md`, `scripts/check.sh`, and `.config/nextest.toml` changes
  trigger blocking floor-guard rules, approved by the maintainer in the commit
  trailers per ADR-029.
- Future agents follow `AGENTS.md` and `docs/testing.md` so consolidated
  harnesses and honest coverage are preserved.
