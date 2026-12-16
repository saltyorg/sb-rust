# ADR-041: Python 3 stdlib floor guard, parallel script tests, and Node.js removal

## Status

Accepted (the maintainer, 2026-12-16).

## Date

2026-12-16

## Context

The repository's diff-scoped quality gate (`scripts/floor-guard.mjs`), its test
suite (`scripts/floor-guard.test.mjs`), and two inline JSON checks in
`scripts/check.sh` (mutation score aggregation and `hyperfine` startup medians)
were the only parts of the local gate and CI workflows requiring a Node.js 24
runtime:

1. **Redundant runtime dependency:** Every supported Ubuntu release and CI
   runner already ships Python 3.10+ (used by `scripts/ci-rehearsal/job.py`,
   `scripts/release.test.sh`, `diff-cover`, `check-jsonschema`, and
   `crates/ansible/tests/fixtures/argparse-ansible-playbook`). Maintaining a
   separate Node.js 24 requirement in `CONSTRAINTS.md`, `scripts/check.sh`,
   `.github/workflows/ci.yml`, and `.github/workflows/release.yml` added an
   extra toolchain install and version check solely for the floor guard and two
   short JSON snippets.
2. **Serial monolithic script test bottleneck:** `scripts/floor-guard.test.mjs`
   grew into a single 4,223-line file running all 214 tests sequentially on one
   CPU core via `node --test`. Most of its wall-clock time came from ~170
   stubbed `scripts/check.sh` invocations each setting up private mount/PID/net
   namespaces (`unshare`) one after another, making the `scripts/` fast-gate
   step dominate local and CI gate runtime whenever any script changed.

## Decision

1. **Port the floor guard to Python 3.10+ stdlib (`scripts/floor-guard.py`):**
   - Replace `scripts/floor-guard.mjs` with `scripts/floor-guard.py` using only
     the Python 3.10+ standard library (zero third-party packages).
   - Preserve the exact CLI (`python3 scripts/floor-guard.py [--base <ref>]`),
     exit codes (`0` clean/reported-only, `1` blocking violations, `2` usage or
     git failure), rule semantics, `Floor-approved:` trailer contract, and
     output format.
   - Scope shell-specific disablers (`return`, `exit`, `|| true`, `|| :`) to
     `.sh` gate scripts and check Python disablers (`sys.exit(0)`,
     `raise SystemExit(0)`, `if False`) on `scripts/floor-guard.py`.
2. **Replace Node.js JSON snippets in `scripts/check.sh` with Python 3 stdlib:**
   - Replace `node -e` for mutation `outcomes.json` scoring and `hyperfine`
     startup median checks with Python 3.10-compatible `python3 -c` snippets.
   - Replace `node` with `python3` in `scripts/check.sh`'s `need` and
     `check_tools` lists.
3. **Modularize and parallelize the gate script test suite (`scripts/tests/`):**
   - Replace the single serial `scripts/floor-guard.test.mjs` with a modular
     `unittest` suite under `scripts/tests/`:
     - `run.py` — stdlib-only parallel runner (`ThreadPoolExecutor`, bounded by
       CPU affinity and cgroup `cpu.max` quota, overridable via
       `SB_SCRIPT_TEST_JOBS`), flattening test suites to individual `TestCase`
       methods for balanced concurrency across cores.
     - `harness.py` — shared scratch-repo fixtures, tool stubs, and a
       non-deadlocking `Popen` runner that reaps `check.sh` while draining
       stdout/stderr on a background thread.
     - Focused modules by area: `test_floor_guard.py`, `test_real_files.py`,
       `test_commit_messages.py`, `test_check_fast.py`, `test_check_task.py`,
       `test_check_full.py`, `test_check_sandbox.py`, and
       `test_ci_rehearsal.py`.
   - Ensure every test uses unique temp directories, process markers, and probe
     names so tests run safely in parallel.
4. **Remove Node.js from the gate and CI workflows:**
   - Remove the `node` row from `CONSTRAINTS.md`'s Tools table, update the
     `Floor guard` and `python3` rows, and remove `actions/setup-node` from
     `.github/workflows/ci.yml` and `.github/workflows/release.yml`.
   - Keep Node inside `scripts/ci-rehearsal/provision.sh` and `job.py` where it
     is required solely to execute third-party JavaScript GitHub Actions
     (`actions/checkout`, `actions/setup-python`) inside rehearsal containers.
   - Update `AGENTS.md`, `docs/testing.md`, and
     `.claude/hooks/reviewer-guidelines.sh` to reference
     `scripts/floor-guard.py` and `scripts/tests/`.

## Alternatives Considered

### Keep Node.js and parallelize `floor-guard.test.mjs`

- Pros: smaller diff, no rewrite of the floor guard.
- Cons: retains the Node.js 24 dependency in `CONSTRAINTS.md` and every CI
  runner job (`actions/setup-node`), and keeps a 4,200-line single-file test
  monolith in a language unused anywhere else in the repository's tooling.
- Rejected: Python 3.10+ is already mandatory across local hosts and CI runners
  for the rest of `scripts/`.

### Rewrite the floor guard in Rust (in-repo or separate repository)

- Pros: compiled single binary, shares the workspace language.
- Cons: keeping it in-repo adds compile time to `fast` and complicates
  bootstrapping before `cargo` checks; moving it to a separate repository splits
  rules tightly coupled to `scripts/check.sh`, `CONSTRAINTS.md`, and `deny.toml`
  across two repos and adds release/checksum management overhead.
- Rejected: Python 3 stdlib starts instantaneously with zero build step and
  lives alongside the gate scripts it guards.

## Consequences

- Gate scripts and their test suite no longer require Node.js locally or in CI
  (`actions/setup-node` removed from `ci.yml` and `release.yml`).
- Script test execution scales across available CPUs instead of running
  serially on a single core, cutting wall-clock runtime by an order of
  magnitude while preserving all behavioral, sandbox, sweeper, and rehearsal
  coverage.
- Updating the `Floor guard` row and removing the `node` row in
  `CONSTRAINTS.md` (`threshold-changed`, `rule-removed`), and introducing
  `scripts/floor-guard.py` (`check-disabled` on its own `--cap-lints` rule and
  clean-exit `return 0`) trigger blocking floor-guard checks, approved by the
  maintainer in the commit trailers per ADR-029.
