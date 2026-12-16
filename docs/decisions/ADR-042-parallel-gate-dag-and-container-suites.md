# ADR-042: Parallel gate DAG, direct-syscall sandbox, concurrent integration tests, and parallel container suites

## Status

Accepted (the maintainer, 2026-12-16).

## Date

2026-12-16

## Context

Even after consolidating test binaries (ADR-040) and porting the floor guard
and script tests to parallel Python 3 stdlib (ADR-041), large portions of the
local gate (`scripts/check.sh`), Rust integration test suites, and container
verification suites still executed sequentially or waited on fixed timers:

1. **Per-sandbox fork overhead (`scripts/check.sh` `sandbox_inner`):** Every
   sandboxed invocation executed an $O(N^2)$ bash loop spawning dozens of
   `/usr/bin/mount` and `/sbin/ip` processes to re-mount every entry in
   `/proc/self/mountinfo` read-only and bring loopback up.
2. **Sequential gate stages (`scripts/check.sh`):**
   - `fast` ran non-Cargo checks (`scripts/tests/run.py`, `release.test.sh`,
     `install-gitleaks.test.sh`, `policy.sh`, `test_job.py`, workflow linters,
     `floor-guard.py`, `gitleaks`) serially after `cargo fmt` and `cargo clippy`
     even though none of them touch Cargo's target lock.
   - `task` ran `cargo llvm-cov nextest` (which builds in
     `target/llvm-cov-target`) strictly before `cargo test --doc`,
     `cargo test --profile release-tests`, and `cargo build --release -p sb`
     (which build in `target/`), leaving the two disjoint Cargo target locks
     idle in turn.
   - `task` hardcoded the default `SB_MUTATION_JOBS` to `3` regardless of cgroup
     CPU budget.
   - `full` ran `release_e2e` + `hangup-systemd.sh`, the x86_64 `cross` build +
     three Ubuntu smoke containers, and the aarch64 `cross` build + QEMU smoke
     container serially, and both `cross` builds contended on the same
     `target/cross-gnu` directory.
3. **Legacy process-wide `SPAWNS` mutexes in Rust tests:** Five crates
   (`sb-ops`, `sb-python-env`, `sb-completion`, `sb-docker`, `sb-release`)
   still serialized entire integration test bodies behind static `SPAWNS`
   mutexes originally added before `sb_cli_core::fork_lock` and
   `sb_cli_core::testing::write_program` closed the Linux `ETXTBSY` race.
4. **Serial container suites and blind sleeps:**
   - `crates/completion/tests/shells.sh` ran each Ubuntu release sequentially,
     and `shells-inside.sh` ran `bash`, `zsh`, and `fish` sequentially with
     fixed `sleep 3` shell-startup waits and `sleep 1.5` post-Tab sleeps on
     every case.
   - `crates/journal/tests/{compare,compat,follow,stress}.sh` and
     `install/tests/containers.sh` ran every Ubuntu release sequentially, and
     `.github/workflows/release.yml`'s `containers` job invoked `compat.sh`
     once per new release, repeating Stage 1 fixture generation three times.
   - `crates/sb/tests/hangup-systemd.sh` still depended on `node` for a small
     JSON filter after Node.js was removed from the gate (ADR-041).

## Decision

1. **Direct-syscall sandbox setup (`scripts/sandbox-exec.py`):**
   - Replace the bash `sandbox_inner()` helper with a Python 3.10+ stdlib
     script (`scripts/sandbox-exec.py`) that performs mount namespace setup via
     direct Linux `mount(2)` (`ctypes`) and `ioctl(SIOCSIFFLAGS)` for loopback,
     preserving per-mount VFS flags from `/proc/self/mountinfo` and all
     existing read-only, private `/tmp`, `/run`, `/dev/shm`, `/dev/mqueue`,
     `/proc/sys`, signal-forwarding, and exit-125 semantics.
2. **Parallel DAG execution in `scripts/check.sh`:**
   - Add a signal-safe parallel lane runner (`par_start`, `par_stop`,
     `par_wait_all`) that buffers per-lane output, cancels remaining lanes on
     signal or first failure (`--fail-fast`), preserves exact exit codes, and
     replays logs in deterministic step order.
   - Use unique per-run skip files (`SB_TEST_SKIPS`) and pre-create
     `empty.gitconfig` once under `test_tmp` so concurrent sandboxed lanes never
     collide.
   - Parallelize `fast` across Cargo (`fmt` + `clippy`) and all independent
     script/workflow/floor-guard/gitleaks lanes.
   - Parallelize `task` into two disjoint-lock Cargo lanes: coverage
     (`cargo llvm-cov nextest` in `target/llvm-cov-target`) alongside doc tests,
     `release-tests`, and `cargo build --release -p sb` (in `target/`), running
     `diff-cover`, mutation passes, and the solo `hyperfine` startup benchmark
     afterwards.
   - Scale the default `SB_MUTATION_JOBS` when unset to
     `clamp(scope_cpus / 6, 3, 8)` while retaining the `>= 4` threads-per-job
     floor and explicit `SB_MUTATION_JOBS` override.
   - Parallelize `full` into Wave 1 (fast metadata checks: project coverage,
     `cargo deny`, normal feature checks) followed by Wave 2 (`release_e2e` +
     `hangup-systemd.sh`, x86_64 `cross` + 3 parallel Ubuntu smoke containers,
     and aarch64 `cross` in `target/cross-gnu-arm64` + QEMU smoke), before
     launching the CI rehearsals.
   - Port `crates/sb/tests/hangup-systemd.sh`'s JSON filter from `node` to
     `python3`, and exclude `target/ci-rehearsal` from `scripts/ci-rehearsal.sh`'s
     untracked-file tar snapshot so concurrent rehearsals never race.
3. **Remove obsolete full-test `SPAWNS` serialization:**
   - Wrap the remaining direct `std::process::Command::new` test helper spawns
     in `sb-ops`, `sb-docker`, and `sb-release` with
     `sb_cli_core::fork_lock::forking`.
   - Remove the process-wide `SPAWNS` mutexes from `sb-ops`, `sb-python-env`,
     `sb-completion`, `sb-docker`, and `sb-release` integration/unit test
     suites, replacing `sb-ops`'s with a narrow `RUNNER_LOCK` (`RwLock`) that
     lets all non-migrating `Runner` tests run concurrently while giving
     attached migration tests exclusive access to `sb_term_ui::runner_live()`.
4. **Parallelize container suites and remove blind sleeps:**
   - Parallelize `crates/completion/tests/shells.sh` across releases (keeping
     the glibc refusal pre-check before any container starts), and inside
     `shells-inside.sh` run `bash`, `zsh`, and `fish` concurrently on isolated
     tmux sockets, overlap `ble.sh` fetch/build with earlier tests, and replace
     fixed `sleep 3` / `sleep 1.5` waits with prompt-ready and pane-settle
     polling.
   - Parallelize `crates/journal/tests/{compare,compat,follow,stress}.sh`
     (supporting `SBJ_COMPAT_DIR` and `SBJ_JOBS` concurrency bounds) and
     `install/tests/containers.sh` across releases with deterministic ordered
     output replay and complete container cleanup traps.
   - Invoke each journal suite once with all three releases in
     `.github/workflows/release.yml`'s `containers` job so `compat.sh` builds
     Stage 1 fixtures once instead of three times.

## Consequences

- Every existing test case, assertion, sandbox isolation boundary, coverage
  floor, mutation threshold, startup budget, and container check remains intact
  with no weakened checks.
- Wall-clock gate, Rust `release-tests`, and release `containers` runtimes drop
  dramatically without changing the set of verified behaviours.
- `target/cross-gnu-arm64` holds the local gate's aarch64 `cross` build cache
  separately from `target/cross-gnu` so x86_64 and aarch64 production builds
  overlap with zero Cargo lock contention.
