# Constraints

sb-rust's quality bar. Read it before writing code. Never weaken it to make a
change pass: loosening a rule needs an ADR, tightening needs none
(CLAUDE.md). The scripts mirror this file; if they drift, this file wins.

Last reviewed: 2026-10-30 by saltydk (maintainer interview: all four
dimensions, failing checks block, stricter numbers, a few minutes per task).

## Scope

Production code: the `crates/` workspace members and the repository's own
tooling.

## Floor (always enforced)

- Formatting is rustfmt's; clippy and rustc warnings are errors.
- `unsafe` is forbidden (`unsafe_code = "forbid"`).
- No `#[allow]` (`clippy::allow_attributes`). A justified exception uses
  `#[expect(lint, reason = "...")]` and a row in the Exceptions table.
- Every child process starts through sb-exec's `Cmd`: `clippy.toml`
  disallows `std::process::Command::new`, `tokio::process::Command::new`
  and portable-pty's `CommandBuilder` constructors, and `check.sh` denies
  that for library and binary code (maintainer, 2026-11-13). Tests,
  examples and `testing`-feature support code may start processes
  directly.
- Every thread and blocking-pool task starts through sb-cli-core's
  `spawn` (`thread`, `scoped_thread`, `blocking`), which carries the
  caller's tracing span, so every run-log record has the run id:
  `clippy.toml` disallows `std::thread::spawn`, `Builder::spawn`,
  `Builder::spawn_scoped`, `Scope::spawn` and tokio's `spawn_blocking`
  (the free function, `Handle`'s, `Runtime`'s and `JoinSet`'s, `_on`
  included), with the same exemptions and the same check (maintainer,
  2026-11-16). Threads a dependency starts itself (hyper-util's
  resolver) are outside it: their records keep no run id, and the run
  log keeps dependencies at WARN only.
- No unfinished work: `todo!`, `unimplemented!` and `dbg!` are denied by
  clippy; `TODO`/`FIXME`/`XXX` comments and empty stubs don't land.
- No test made easier: no new `#[ignore]`, no deleted test, no assertion
  removed from code that stays, without a reason in the commit message.
  A test skips at run time only through sb-cli-core's `testing`
  (`root_tests`, `skip`), which lists each skip in the gate's output; the
  floor guard reports an added early return on the root ask or the euid
  in test code (`skip-added`), for the reviewer.
- No test fails blind: a test never discards a child's stdout or stderr
  unless a comment next to it says why. The output goes to files in the
  test's temporary directory (sb-cli-core's `testing::ChildOutput`), or
  is read (`Command::output`), and the test's failure messages show it;
  the floor guard rejects a new `.stdout(Stdio::null())` or
  `.stderr(Stdio::null())` in test code without that comment (the
  maintainer, 2026-11-25).
- No test depends on the host: a test never depends on the host's data
  files, configuration or environment; a test that must touch the host
  says why next to it, and fails visibly when it can't (the maintainer,
  2026-11-26). The floor guard rejects an added test-code line that names
  a host path (`/usr/share`, `/etc`, `/proc`, `/sys`, `/var`, `/run`), the
  home directory or an environment variable it reads without a comment
  beside it saying why (`host-read`).
- No silenced checker: no `#[coverage(off)]`, `#[mutants::skip]`,
  `gitleaks:allow` or cargo-deny `ignore` without an Exceptions row. A
  zizmor suppression (an entry in `.github/zizmor.yml`, a
  `# zizmor: ignore[...]` comment) has its reason in place, next to it,
  instead of a row (the maintainer, 2026-11-24). check-jsonschema has no
  suppression config: the workflows and actions pass its schemas as they
  are (the maintainer, 2026-11-25).
- No secrets in source, tests or logs.
- Library first (AGENTS.md): every commit changing Rust carries a
  `Library-check:` line.
- Public repository rules (AGENTS.md): commit subjects follow
  Conventional Commits.
- This file is not weakened to make a change pass.

## Enforced with numbers

| Dimension | Rule | Checked by | Runs at | Why this number |
|---|---|---|---|---|
| Format | No diff | `cargo fmt --check -p <crates>` | fast | rustfmt is the style |
| Lint | Zero clippy warnings, with the whole `clippy::pedantic` group and rustc's `missing_debug_implementations` and `trivial_numeric_casts` on for `crates/` (workspace `[lints]`); opting one lint out workspace-wide needs an ADR | `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo clippy --workspace --lib --bins -- -D warnings` for the build without dev-dependency features (the first leaves out `disallowed_methods`, which binds library and binary code only, and the second denies it); `check.sh`'s crate check, that each crate has `[lints] workspace = true` | fast | Warnings left in place get ignored; pedantic catches missing `# Errors` docs, `#[must_use]` and lossy casts (maintainer, 2026-11-05) |
| Floor guard | Zero blocking findings in the diff without the maintainer's approval: the gate's configuration, its thresholds and the suppressions (below), a test's child output discarded and a test's read of the host, each without its reason; removed assertions, removed or deleted tests, changed gate-script lines and a hand-rolled root or euid skip added in test code are printed for the code reviewer and don't block | `python3 scripts/floor-guard.py --base <base>` | fast | Catches the cheap roads to green where a silent change does the most harm; the rest is review's ([ADR-029](docs/decisions/ADR-029-floor-guard-narrowed.md), a loosening by the maintainer's decision, 2026-11-24); ported to Python 3 stdlib with parallel script tests ([ADR-041](docs/decisions/ADR-041-python-gate-and-parallel-script-tests.md)) |
| Secrets | Zero findings in the diff | `gitleaks stdin --redact` on `git diff <base>` plus untracked files | fast | Redacted: the value never reaches a log |
| Workflows | Zero findings in `.github/`: check-jsonschema's on the workflows (GitHub's workflow schema) and on each action's `action.yml` (GitHub's action schema), and zizmor's at its auditor persona on the workflows; a third-party action is pinned to a full commit hash with its version in a comment, saltyorg's own to a published version tag (`.github/zizmor.yml`); a suppression is a `# zizmor: ignore[<audit>]` comment on the finding, with its reason beside it (check-jsonschema has none) | `scripts/workflow-schemas.test.sh`, that the schemas still refuse a broken key or value, then `check-jsonschema --builtin-schema vendor.github-workflows` on `.github/workflows/*.yml` and `check-jsonschema --builtin-schema vendor.github-actions` on `.github/actions/*/action.yml` (the schemas it ships, no settings file), then `zizmor --offline --persona=auditor --no-progress .github/` (`.github/zizmor.yml`); CI's `zizmor-online` job runs zizmor online too, at the same persona, with the job's read-only token, for the audits that ask GitHub (each hash pin's tag comment, impostor commits) | fast when `.github/` changed; full always | Workflows run only on GitHub, so the first push is their first run; zizmor's `unpinned-uses` asks for every action pinned to a hash; the auditor persona runs every audit, so a finding the default persona leaves out still fails (maintainer, 2026-11-24); check-jsonschema in place of actionlint, whose releases lagged GitHub's new workflow syntax ([ADR-030](docs/decisions/ADR-030-check-jsonschema-for-workflows.md), the maintainer, 2026-11-25) |
| Tests | All pass | `check.sh`'s check that no insta pending snapshot (`.pending-snap`, `.snap.new`) is under `crates/`, then `cargo llvm-cov nextest` for the crates' unit and integration tests (the coverage run, excluding `testing.rs`, `testing/` and the test/demo binaries `exec-demo.rs`, `demo.rs` and `pty_child.rs`; nextest's `release-tests` profile: each test in a process of its own, one still running after a minute ended and failed, every failure reported), then `cargo test --doc` for the crates that hold doc tests, then `cargo test` (the `release-tests` cargo profile: the release profile's code, every failure reported; libtest's run, where a binary's tests share a process) for the crates' unit and integration tests in a release build, the doc tests and the release-build run each ended by GNU `timeout` at check.sh's `TEST_RUN_LIMIT_S`, naming the step, then, at full, sb's seam-free test binary once more on the release binary that the startup timing built, through `SB_TEST_BINARY`; each of these runs, the startup timing, the floor guard's own tests, the release scripts' tests (`scripts/release.test.sh`, at fast when `scripts/` or `.github/` changed), the install-script policy tests (`install/tests/policy.sh`, at fast when `install/` changed), and the CI rehearsal job-runner unit tests (`scripts/ci-rehearsal/test_job.py`, at fast when `scripts/ci-rehearsal*` or `.github/` changed), as root in the mutation passes' sandbox (ADR-021: every mount read-only but the run's own `TMPDIR`, `target/` and the tests' log directory, the namespace's own `/proc`, `/dev/pts`, a private `/tmp` and a private `/dev/shm`; `/proc/sys`, `/sys` and `/dev` read-only; `/run` empty; its own loopback and PID namespace); CI asks for the root tests explicitly (ci.yml sets `SB_TEST_ROOT` and keeps it through sudo), and `check.sh` refuses that ask in a run that isn't root, before any stage; hangup's session-scope test, which needs systemd, runs at full, on a systemd of its own in `crates/sb/tests/hangup-systemd.sh`'s container, when a file under `crates/` or `scripts/` changed (on the host architecture the gate's container checks run on; its failure fails the gate) | task | The crates' unit and integration tests run once in each build (ADR-016): a failure that showed only in a release build passed the debug run (maintainer, 2026-11-16); every test run in the sandbox, after a completion test wrote the host's /etc/fish (maintainer, 2026-11-17); the coverage run under nextest, so a hung test ends, and the release-build run under libtest, the run where tests share a process (the test-hardening plan's Q4, the maintainer, 2026-11-26); excluding test fakes and demo binaries keeps coverage honest on production code (ADR-040) |
| Coverage | Changed lines ≥ 90% covered | `cargo llvm-cov nextest --lcov` (excluding `testing*` and demo binaries) + `diff-cover --fail-under=90` | task | Maintainer chose stricter than the 80% default |
| Project coverage (`crates/`) | at least 97.18% of lines, at least 97.18% of functions, totalled over the production files under `crates/` (`tests.rs`, `testing*` and demo binaries excluded); tolerance at most 0.5 points below either, a headroom shared by the changes until a floor is reset; measured as root, as the gate runs (without the root tests coverage reads lower) | `check.sh`'s `project_coverage`: the coverage run's lcov report (`target/lcov.info`), each file's line counts (`LF`, `LH`) and function counts (`FNF`, `FNH`) under `crates/` added up, compared in whole hundredths of a percent; the figures printed every run | full | The production code's figures once every unit test was in its own file ([ADR-044](docs/decisions/ADR-044-unit-tests-in-their-own-files.md)), measured as ADR-025 sets out; enforced once every command was in place (maintainer, 2026-11-18, [ADR-025](docs/decisions/ADR-025-ratchet-enforced.md)); `testing*` and demo binaries excluded under [ADR-040](docs/decisions/ADR-040-testing-and-gate-improvements.md) |
| Mutation | ≥ 80% of viable mutants in changed code caught, totalled over the passes; every workspace crate has a `MUTATION_TESTERS` entry naming the crates whose tests reach it | `cargo mutants --in-diff --test-tool=nextest` per pass, three to eight mutants at once by default, scaled to a sixth of the cgroup's CPUs (cargo-mutants' `--jobs`, check.sh's `SB_MUTATION_JOBS`), their tests and builds sharing one job's threads (of the CPUs of the gate's cgroup, each job's nextest `--test-threads` and the jobs' cargo-mutants `--jobserver-tasks` a part per job, at least four threads, fewer jobs otherwise), each test ended after 60 s and counted as failed (`.config/nextest.toml`'s `mutants` profile), each mutant after 300 s and counted as not caught, each pass as root in private mount and network namespaces (`unshare` plus `scripts/sandbox-exec.py` via Linux `mount` and `ioctl` syscalls): every mount read-only but the pass's directory (its `TMPDIR`), its output and the log directory, the namespace's own `/proc`, `/dev/pts`, a private `/tmp` and a private `/dev/shm`, `/run` empty, its own loopback (the host's PID namespace: ADR-021's limit); score from each `outcomes.json`; the local gate's alone: CI's task job sets `SB_GATE_MUTATION=off`, which check.sh takes in GitHub Actions only, and says it skips the passes | task | Maintainer chose stricter than the 60% default; mutation checks were already part of the work; per-crate scope is ADR-012, extended to every workspace crate in [ADR-040](docs/decisions/ADR-040-testing-and-gate-improvements.md); the per-test timeout and the sandbox are ADR-021; job scaling and the direct-syscall sandbox are [ADR-042](docs/decisions/ADR-042-parallel-gate-dag-and-container-suites.md) |
| Startup | `sb --help` and `sb version` median ≤ 10 ms | `hyperfine --warmup 5 --runs 50`, release build | task | sb-go takes about 18 ms; the prototypes about 2 ms; no per-change row: a millisecond median moves with the host's load, and the budget catches a real regression (maintainer, 2026-11-18, [ADR-025](docs/decisions/ADR-025-ratchet-enforced.md)) |
| Dependencies | No RustSec vulnerability, no unmaintained or yanked crate, only GPL-3.0-compatible licences, crates.io only | `cargo deny --manifest-path crates/sb/Cargo.toml check` (`deny.toml`) | full | External opinion: the RustSec database |
| Architecture | Crates depend only along the capability map's "Depends on" column | cargo-deny `bans.deny` with `wrappers`, one entry per crate (`deny.toml`); `check.sh`'s crate check, that each crate but `sb` has its entry (at fast) | full | The compiler can't see the map; cargo-deny can |
| Binary size | Production glibc binary ≤ 45,711,520 bytes, and `sb version` runs on each release of the host spec's runtime list | `stat` after `cross build --profile production --target x86_64-unknown-linux-gnu` in `build/Dockerfile`'s image of the oldest supported release (`Cross.toml`), in its own target directory (ADR-020); then `docker run` of the binary in an `ubuntu:<release>` container of each release; then the aarch64 production build in the same image, and its `sb version` under QEMU user-mode on the oldest release's arm64 glibc (`build/qemu.Dockerfile`, no binfmt handler); a host of another architecture skips them all with a printed line | full | Never larger than sb-go's binary (2026-10-30); a binary one supported release can't load never ships (ADR-020); arm64 ships too, and its build breaking shows before CI's arm runners (maintainer, 2026-11-18) |
| Production binary size | at most 23815168 bytes; tolerance at most 5% above it, a headroom shared by the changes until the value is reset | `stat` of the same production glibc build, against that size plus the tolerance; the figures printed every run | full | The finished tree's size; Binary size's ceiling above still holds (maintainer, 2026-11-18, [ADR-025](docs/decisions/ADR-025-ratchet-enforced.md); lowered to the tree's size after the size cut of 2026-11-20; raised to the tree's size with the D-Bus client, the wtmp reader and the journal's end, ADR-032, the maintainer, 2026-11-28; raised to the tree's size with the 1.0.1 dependency updates, ADR-025's amendment of 2026-12-16, the maintainer, 2026-12-16) |
| CI rehearsal | ci.yml's `task` job passes on each of its amd64 runners, rehearsed in a container on that Ubuntu release's root filesystem, provisioned as GitHub's runner images are: the image's apt packages, git and rustup, a non-root `runner` user with passwordless sudo, the checkout at `/home/runner/work/sb-rust/sb-rust` in a 0750 home, `/etc/resolv.conf` as systemd-resolved's link into `/run`, as a runner's is (in the gate's sandbox, whose `/run` is empty, it leads nowhere); the job's steps read from ci.yml and run as the runner runs them (each `run` step as written, each action from its pinned commit, `actions/checkout` replaced by a clone of the tree with its uncommitted changes), so its tools come at ci.yml's versions the way CI installs them and `check.sh task` runs as root through sudo, as a push to main does; its root is the container's, with the capabilities the sandbox and the tests use, so the container is no boundary beyond the gate's own root runs; the job runner's own tests first, on that image's Python | `scripts/ci-rehearsal.sh --arch amd64` (`scripts/ci-rehearsal/`: `job.py` and its tests, `provision.sh`), its runners all at once, beside the containers rehearsal when both fit, each container capped at its share of the gate's CPU quota and memory (the containers job's runner, which only drives its Docker sidecar, two CPUs and four GB; each task runner and the sidecar, where that job's builds and suites run, an equal part of the rest, the sidecar also what that leaves over, at least four CPUs and eight GB, thirty-two GB at most, fewer at once otherwise); the gate rehearses amd64 only: arm64 is an opt-in, off by default, for reproducing an arm-specific problem (`scripts/ci-rehearsal.sh --arch arm64`: under QEMU user-mode, `rootfs.sh`, in a user namespace mapped to host ids 100000-165535 with a binfmt_misc handler in its own instance), whose emulation fails tests GitHub's native arm runners pass (docs/platform-notes/binfmt-misc-user-namespaces.md); those runners prove arm64 after a push (the maintainer, 2026-11-25) | full, when a file under `.github/`, `scripts/`, `crates/*/tests/` or `.config/` changed, or `Cargo.lock`, a `Cargo.toml` (the workspace's or a crate's own), a crate's own `build.rs`, a crate's unit tests or testing code under `src/` (a `tests.rs` or `tests/`, a `testing.rs`, `testing/` or `testing_*`), `rust-toolchain.toml` or `CONSTRAINTS.md`; never in GitHub Actions | What only a runner shows fails before a push: a prebuilt tool its release's glibc can't load, a checkout `nobody` can't reach, its release's coreutils (the maintainer, 2026-11-25). Not reproduced: systemd, a VM's kernel (and on arm64 its root), the image's other software and its toolcache (the setup actions download the same builds), the GitHub token, rust-cache's cache service (every run is cold), the post steps, a runner's CPU count |
| Containers rehearsal | release.yml's `containers` job (the completion shells, the journal matrix, the install-script containers) passes, rehearsed on its runner's image as the CI rehearsal provisions it, with a `docker:29-dind` sidecar, privileged (its root is the host's), its API for TLS clients only (the runner holds the client certificate), on a network of its own, sharing the runner's `/home/runner` at the same path (the checkout, and the cargo and rustup homes cross mounts), the sidecar's docker CLI given to the runner, and a tag push faked (`github.ref_name` the tag) | `scripts/ci-rehearsal.sh --containers` (`job.py` driven by release.yml and the job's name), at the same time as the CI rehearsal when the gate's limits give the task job's three runners and the sidecar their floor beside the containers job's runner (a scope of eighteen CPUs and thirty-six GB at least), else after it, when the CI rehearsal passed | full, when a file matching `crates/completion/tests/shells*.sh`, `crates/journal/tests/*.sh`, `install/tests/*`, or `install/install.sh` changed, or release.yml's `containers` job; never for a clean tree, nor in GitHub Actions; by hand before each release tag (release spec) | What only the release's runner shows fails before a tag: a binary built on a newer release than the oldest suite container's, root-owned outputs the runner's user can't remove (the maintainer, 2026-11-27). Not reproduced, besides the CI rehearsal's list: the GitHub token (the job's stable-release probe finds none, so only the live `--repair` sub-cases of the install-script containers skip), a shallow checkout (the clone is whole), a runner's own daemon (the sidecar's images are pulled cold) |
| Commit messages | Each commit after the base: a Conventional Commits subject whose description's first letter is lower case, a `Library-check:` line when it changes Rust, a `Review:` line when it changes a file outside `docs/` and `tasks/`, each `Floor-approved:` line in its form; a true merge is skipped | `scripts/check-commit-messages.sh <base> HEAD` | full, when the base isn't HEAD | Public repository rules and Library first (CLAUDE.md) |
| Review line | The body of every commit that changes a file outside `docs/` and `tasks/` says which reviewers ran, on what diff, and what was fixed or declined | `scripts/check-commit-messages.sh` (`Review:`) | full, when the base isn't HEAD | Fresh-context review, by tier (CLAUDE.md, ADR-016) |
| Logging | Every root run writes its run record and outcome; logs never contain secret values | Tests in `sb-cli-core` (run log) and in each module that handles secrets (facts, accounts, credentials): the test feeds a known secret and asserts it isn't in the captured log | task | Decision 11; the run log is kept on the host |
| Journal matrix | compare.sh, compat.sh, follow.sh and stress.sh pass on each supported release, with only the journal spec's listed Differences | `crates/journal/tests/` (the journal spec, [docs/specs/journal.md](docs/specs/journal.md), "Commands") | by hand (below) | journalctl of each release is the reference the reader must match (journal spec, assumption 4 and success criterion 3) |
| Journal fuzz | The fuzz harness passes, its bounds enforced by itself | the `fuzz` example over seeds from `crates/journal/tests/seeds.sh` (journal spec, "Commands") | by hand (below) | The reader's bounds must hold on damaged and mutated files (journal spec, success criterion 4) |

All of the above but the two journal rows (and the CI rehearsal's opt-in
arm64 runners) run through `scripts/check.sh fast|task|full [base]`.
`fast` runs after edits, `task` before handing work back (a few minutes),
and `full` before committing. In CI, ci.yml runs `task` against a base:
for a pull request its merge base, for a push the commit the push moved
the branch from, so the push's own diff selects the steps and gets
changed-line coverage (mutation is the local gate's, before each commit:
the Mutation row). A push with no usable earlier commit
(a new branch, a force push) runs every step against HEAD. release.yml
runs `full` on each release tag. Every failing check blocks.

What a run covers follows the files that differ from the base
([ADR-016](docs/decisions/ADR-016-lighter-process.md)). A change under
`docs/` and `tasks/` only ends `task` and `full` after the fast checks
(and `full`'s commit messages). The gate scripts' own tests run in `fast`
when a file under `scripts/` changed, and the workflows' linters when a
file under `.github/` changed (at `full`, always). With nothing changed
since the base, every step runs.

The journal matrix and the fuzz harness run by hand, capped, at each
checkpoint and after any task that touches journal reading: a change
under `crates/journal/`, or a version change of one of sb-journal's
dependencies. On GitHub the matrix also runs from
`.github/workflows/journal-matrix.yml`: daily, by hand, and for a pull
request or a push to main that changes the files it lists. afl.rs
fuzzing waits for the maintainer's go-ahead (journal spec, decision 7).
A failing run blocks as a failing check does.

A blocking floor finding (a threshold, a lint level, deny.toml, the
toolchain pin, a tool configuration, a gate step switched off, a new
`#[ignore]`, `#[expect]`, `coverage(off)` or `mutants::skip`, an edit to
zizmor's settings, a new `# zizmor: ignore[...]` comment under
`.github/`, a CONSTRAINTS.md rule or number, a test's child stdout or
stderr discarded, or a test's read of the host, with no comment saying
why) passes only with the maintainer's approval
([ADR-029](docs/decisions/ADR-029-floor-guard-narrowed.md)). An agent asks
the maintainer first and never writes an approval on its own. Approved,
the commit that causes the finding carries
`Floor-approved: <rule> <path> — <reason> (the maintainer, <date>)` in
its body, and until that commit exists the gate is given the same line in
the `FLOOR_APPROVED` environment variable (one line each). The guard
prints each approved finding with its line, and
`scripts/check-commit-messages.sh` checks the line's form. A removed
assertion, a removed or deleted test, a removed or changed gate-script
line and a hand-rolled root or euid skip added in test code are
printed for the code reviewer, who judges each against the commit message; they don't fail
the run.

## Tools

Installed locally; `scripts/check.sh` exits 2 naming any tool that's missing
or not at the version its row asks for, before a stage runs (only checking
tools that the stage and diff will actually execute). Rule: exact is
the same version; major, the same major version; minimum, that version or a
later one. Local tool rules use `minimum` so upgrading host tools does not
break sibling branches; `.github/workflows/` keeps exact pins for
deterministic CI (ADR-040). A row's version is a floor raised by hand
when the gate needs a newer release; Renovate moves only the workflows'
pins and the install scripts and locks, never these rows (ADR-043). Each cargo tool is read from its actual binary's
`--version` on `PATH` (falling back to `cargo install --list` if needed;
`cross` runs with `rustc`'s sysroot on `PATH` and without `rustup`, so it
prints its version without syncing a toolchain); gitleaks from `gitleaks
version`; the others from their `--version`.

| Tool | Version | Rule | Install |
|---|---|---|---|
| cargo-llvm-cov | 0.9.4 | minimum | `cargo install --locked cargo-llvm-cov` (needs the `llvm-tools` component, pinned in `rust-toolchain.toml`) |
| diff-cover | 12.0.0 | minimum | `scripts/install-diff-cover.sh <venv-dir> <bin-dir>`, which installs diff-cover at the version its lock pins, with uv into a virtual environment of its own on Python 3.12 (in CI, actions/setup-python's; on a host with no Python 3.12, uv downloads its own CPython and checks its SHA-256), every package at `scripts/diff-cover/requirements.txt`'s version and hashes (`--require-hashes`, wheels only); the lock is `requirements.in` compiled with the command in its header |
| cargo-mutants | 27.1.0 | minimum | `cargo install --locked cargo-mutants` |
| cargo-nextest | 0.9.152 | minimum | `cargo install --locked cargo-nextest` (runs the mutation passes' tests, ADR-021, the coverage run and sb's tests on the release binary) |
| cargo-deny | 0.22.3 | minimum | `cargo install --locked cargo-deny` |
| hyperfine | 2.0.0 | minimum | `cargo install --locked hyperfine` |
| gitleaks | 8.30.1 | minimum | `scripts/install-gitleaks.sh <bin-dir>`, which downloads the release's prebuilt linux binary and checks its archive against the SHA-256 the script pins for it beside `GITLEAKS_VERSION` (this row's version or a later one) |
| check-jsonschema | 0.40.0 | minimum | `scripts/install-check-jsonschema.sh <venv-dir> <bin-dir>`, which installs check-jsonschema at the version its lock pins, with uv into a virtual environment of its own on Python 3.12 (in CI, actions/setup-python's; on a host with no Python 3.12, uv downloads its own CPython and checks its SHA-256), every package at `scripts/check-jsonschema/requirements.txt`'s version and hashes (`--require-hashes`, wheels only); the lock is `requirements.in` compiled with the command in its header; not under `/tmp`, nor its Python: the schemas' tests run it in the gate's sandbox, whose `/tmp` is its own |
| zizmor | 1.33.1 | minimum | `uv tool install zizmor` |
| jq | 1.6 | minimum | system package (the release scripts and their tests; checked when their step runs) |
| python3 | 3.10 | minimum | system package (runs `scripts/floor-guard.py`, `scripts/sandbox-exec.py`, the parallel gate tests under `scripts/tests/`, `scripts/check.sh`'s JSON checks, `scripts/release.test.sh`'s HTTP stand-in, `scripts/ci-rehearsal/test_job.py`, `crates/sb/tests/hangup-systemd.sh`'s cargo JSON lookup, `install/install.sh`'s release JSON parser, and sb-ansible's argparse stand-in `crates/ansible/tests/fixtures/argparse-ansible-playbook`; ADR-041, ADR-042) |
| script (util-linux) | 2.37 | minimum | system package (gives the colour tests a terminal; they use only `-e`, `-q` and `-c`, which Ubuntu 22.04's 2.37.2 has) |
| cross | 0.2.5 | minimum | `cargo install --locked cross` or prebuilt via `install-action` (the production glibc build, in the image `Cross.toml` names, ADR-020) |
| Docker | 29 | minimum | system package (builds and runs cross's image from `build/Dockerfile`, and the `ubuntu:<release>` containers the binary runs in; the first run pulls them; the CI rehearsal's images and containers, which download what they install) |

## Images the gate keeps

`check.sh full` leaves Docker images of its own on the host, as a
cache: its QEMU check's, and the CI rehearsal's (below).

- `sb-rust-gate/qemu-check:<hash>`, the first 12 hex digits of
  `build/qemu.Dockerfile`'s SHA-256, built only when missing, so a change
  to the file builds a new one. It runs the aarch64 production binary
  under QEMU user-mode (Binary size row). Remove it, and older tags left
  by earlier versions of the file, with
  `docker images sb-rust-gate/qemu-check --format '{{.Repository}}:{{.Tag}}' | xargs -r docker rmi`.

The CI rehearsal (`scripts/ci-rehearsal.sh`) keeps its images, each
named by the first 12 hex digits of the SHA-256 of what makes it, made
only when missing (or with `--rebuild`), an older one of the same kind
removed when its successor is made:

- `sb-rust-rehearsal/launcher:<hash>`: `ubuntu:26.04` with QEMU
  user-mode, the reader of ci.yml and arm64's host side;
- `sb-rust-rehearsal/runner:<release>-amd64-<hash>`: `ubuntu:<release>`
  provisioned (`provision.sh`);
- `sb-rust-rehearsal/runner:<release>-arm64-<hash>`: the launcher with an
  arm64 root filesystem of that release (`rootfs.sh`, `provision.sh`).

Remove them with
`docker images 'sb-rust-rehearsal/*' --format '{{.Repository}}:{{.Tag}}' | xargs -r docker rmi`.
Each provisioning reads runner-images' current package lists, so
`--rebuild` follows a change to GitHub's images.

The containers job's rehearsal (`--containers`) pulls `docker:29-dind`
and keeps it, as the release runs keep `ubuntu:<release>`; the
sidecar's own images go with its storage when it is removed.

cross builds and keeps its own images from `build/Dockerfile`
(`Cross.toml`), and the release runs pull `ubuntu:<release>`.

## Exceptions

Every `#[expect]`, `#[coverage(off)]`, `#[mutants::skip]`, cargo-deny
`ignore` and other suppression in production code has a row here, is
called out in review, and expires. The workflow linters' suppressions
are the exception: an entry in `.github/zizmor.yml` and a
`# zizmor: ignore[...]` comment document their reason in place, next to
the suppression, and have no row; the floor guard blocks a change to
either without the maintainer's approval (the maintainer, 2026-11-24).

| ID | Rule | Path | Reason | Owner | Expires |
|---|---|---|---|---|---|
| E1 | cargo-deny `unmaintained`: RUSTSEC-2025-0141 (bincode 1) | `deny.toml` `[advisories] ignore`; reached through `tui-markdown`'s default `highlight-code` feature (syntect 5.3.0) | YAML highlighting in announcements, chosen by the maintainer (2026-10-30). The crate is unmaintained, not vulnerable, and only reads syntax data built into the binary. No other ratatui Markdown renderer has comparable adoption, and syntect's latest release still needs it. tui-markdown 0.3.15 no longer brings yaml-rust (RUSTSEC-2024-0320), so its ignore is gone (2026-12-15). On expiry: check for a syntect or tui-markdown release without bincode, else decide again | saltydk | 2027-01-28 |
| E2 | clippy `cast_precision_loss` | `crates/config/src/scalar.rs`, the `!!float` of an int | yaml.v3 decodes an int tagged `!!float` as Go's `float64(int64)`, rounded to the nearest `f64` beyond 2^53; sb must give the same value, and std has no conversion from `i64` to `f64` without `as`. On expiry: check for a std rounding conversion from `i64` to `f64` that isn't `as`, else renew | saltydk | 2027-05-06 |
| E3 | clippy `disallowed_methods` (`std::process::Command::new`) | `crates/cli-core/src/root.rs`, `relaunch_as_root` | The sudo relaunch replaces sb's process (`CommandExt::exec`) before the command runs, and cli-core can't use sb-exec, which depends on it. On expiry: check that it is still the only process cli-core starts, else move it | saltydk | 2027-11-14 |
| E4 | clippy `disallowed_methods` (`tokio::process::Command::new`) | `crates/exec/src/run.rs`, `Cmd::command` | sb-exec is where every child process starts; the rule exists to send every other crate here. Its PTY half (`portable_pty::CommandBuilder::new` in `Cmd::pty_child`) went with the unused PTY path, 2026-11-18 (exec decision 15). On expiry: check that this is sb-exec's only spawn site in library code, else renew | saltydk | 2027-11-14 |
| E5 | clippy `disallowed_methods` (`std::process::Command::new`) | `crates/release/build.rs`, the stand-in sb's rustc | The build script runs rustc to compile the stand-in sb that self-update's tests serve (release spec, "Testing strategy"): at build time only, only with the `testing` feature, never inside sb. A build script can't use sb-exec, and without the feature (every release and production build) it starts nothing. On expiry: check that the stand-in is still needed and still built only under `testing` (or that cargo has a stable way to build a test binary other packages' tests can run, artifact dependencies), else renew | saltydk | 2027-11-14 |
| E6 | clippy `disallowed_methods` (`std::thread::Builder::spawn`, `Builder::spawn_scoped`, `tokio::task::spawn_blocking`) | `crates/cli-core/src/spawn.rs`, `thread`, `scoped_thread` and `blocking` | The rule sends every thread and blocking-pool task here, where the caller's span is carried in (`Span::current()` and `in_scope`); these three are where the spawns themselves happen. On expiry: check that they are still the only spawn sites in library and binary code, else renew | saltydk | 2027-11-16 |
