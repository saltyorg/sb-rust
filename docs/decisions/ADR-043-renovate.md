# ADR-043: Renovate, with exact pins never automerged

## Status

Accepted (maintainer, 2026-11-18); amended 2026-11-24, 2026-12-15 and
2026-12-17 (see Amendments).
Numbered ADR-026 until 2026-12-17, a number the identical code folding
ADR also holds; renumbered to ADR-043 so each number names one decision.
Earlier commits that cite ADR-026 about Renovate mean this ADR.

## Date

2026-11-18

## Context

sb-rust's dependencies move through Cargo, but several pinned values
live outside it:
- uv's version (`crates/cli-core/src/build_info.rs`, `UV_VERSION`);
- the Rust toolchain (`rust-toolchain.toml`);
- the release build image (`build/Dockerfile`, ADR-020);
- Speedtest's archives, as a version with a size and SHA-256 per
  architecture (`crates/ops/src/bench/speedtest.rs`);
- the gate's tools (CONSTRAINTS.md's Tools table);
- the GitHub Actions of `.github/workflows/`.

Four crates are pinned exactly, because a patch release can change an
unstable feature or an API sb relies on: clap_complete, and ratatui with
ratatui-core (ADR-001), and bollard (docker spec, "API version").
sb-go's `.github/renovate.json` is the style and preset base.

## Decision

`.github/renovate.json`:

1. **Ordinary crates:**
   - Patch updates are grouped and automerged once CI passes on their
     PR (see Precondition).
   - Minor updates are grouped and major updates open one PR each (a
     monorepo's packages together, `config:recommended`), both for
     review.
   - Everything runs weekly (`schedule:weekly`). Vulnerability fixes run
     at any time, from GitHub's alerts and from OSV, which carries
     RustSec.
2. **Always a PR, never automerged:**
   - **clap_complete and bollard:** one PR each, with ADR-001's
     procedure, the `=` kept.
   - **ratatui and ratatui-core:** each ratatui release requires its own
     ratatui-core, so they move together in one PR. ratatui-widgets, a
     transitive dependency, moves with Cargo.lock's weekly maintenance
     PR, which is never automerged either, so its version is read
     against ADR-001.
   - **The toolchain:** through Renovate's own `rust-toolchain` manager.
     CONSTRAINTS.md moves it only with an ADR.
   - **The build image:** Renovate pins its digest and then follows it.
     The tag never moves, as ADR-020 fixes the oldest supported release.
   - **Every regex-managed value:** uv, Speedtest and the gate's tools.
3. **Speedtest:**
   - Renovate follows the version in Ookla's download URLs, read from
     Ookla's CLI page with a custom datasource. It can't recompute the
     archives' sizes and digests. That would need a download-and-hash
     `postUpgradeTasks` step: the hosted app allows only an undocumented
     approved set, and this step isn't assumed to be in it.
   - So its PR waits for approval on the dependency dashboard, and the
     size and digest are updated by hand in the same PR.
   - The bench unit test pins each archive's URL as a literal, with its
     size and digest, so a version-only PR fails CI and can't merge half
     done.
4. **The Tools table:** its exact pins are tracked from their
   registries, each with its install line where that repeats the
   version:
   - cargo-llvm-cov, cargo-mutants, cargo-nextest, cargo-deny,
     hyperfine and cross from crates.io;
   - diff-cover from PyPI;
   - gitleaks from GitHub releases. A gitleaks major release would also
     need its Go module path (`/v8`) changed by hand.

   Go (`minimum`) and node (`major`) are system packages with a range,
   not a pin, so they aren't tracked. cross builds in `build/Dockerfile`'s
   image (ADR-020).
5. **GitHub Actions** are grouped as sb-go's: minor and patch together,
   majors apart.
6. **Automerge is Renovate's own** (`platformAutomerge: false`). Renovate
   merges only after checking the branch's statuses itself, and rebases
   a branch that is behind before merging (`rebaseWhen`'s default with
   automerge), so a group isn't merged on a result from an old base.

## Precondition

Renovate automerges once every status it sees is green, and the config
names no check. Already today, journal-matrix.yml runs on PRs that
change Cargo.lock, so a patch PR could merge on that workflow alone.

So, before Renovate is turned on for the repository:
- a CI workflow must run `scripts/check.sh task` on PRs;
- branch protection must require that workflow's status, so GitHub
  refuses Renovate's merge without it.

Both are the maintainer's to do when the repository is created.

## Alternatives considered

- **Automerge minor updates too:** rejected. A crate's minor release
  can change behaviour that sb's tests don't cover, so each is read.
- **Let the exact pins follow patch automerge:** rejected (ADR-001).
  Their patch releases are the risk the pins exist for.
- **Dependabot:** rejected. sb-go uses Renovate, and Dependabot has no
  regex managers for the values outside Cargo.

## Amendments

- 2026-11-24 (maintainer, before the first push): third-party GitHub
  Actions are pinned to full commit hashes with their version in a
  comment, `uses: owner/repo@<40-hex> # vX.Y.Z`, and
  `helpers:pinGitHubActionDigests` keeps each digest and comment in
  step; saltyorg's own actions stay on their published version tags
  (`pinDigests: false`). The gate's zizmor (CONSTRAINTS.md, Workflows)
  requires the hashes. Item 4 gains actionlint (GitHub releases) and
  zizmor (PyPI), each tracked in CONSTRAINTS.md and in the workflows'
  install lines.
- 2026-11-24 (the maintainer: install-action without its unchecked
  fallback): item 4's cargo-installed tools are tracked in the workflows
  too, in install-action's tool lists and in the arm64
  `cargo install --locked cargo-mutants --version` lines, so a bump moves
  them with CONSTRAINTS.md's row. A version newer than the pinned
  install-action's manifest fails CI until that action's update lands
  (`fallback: none`).
- 2026-11-24 (the maintainer: diff-cover as a locked tool): item 4's
  diff-cover is installed from a hash-pinned lock,
  `scripts/diff-cover/requirements.txt`, which the `pip-compile` manager
  regenerates from `requirements.in` (`pip_requirements` is off for it,
  as it would bump a pin without its hashes); the lock and the Tools row
  are one group, and lock file maintenance refreshes the rest. The
  workflows' uv, which installs it, is tracked with the uv sb installs
  (`build_info.rs`), so both move in one PR.
- 2026-12-15 (the maintainer: diff-cover on Python 3.12): diff-cover 11
  and later need Python 3.11, above Ubuntu 22.04's python3 (3.10).
  `scripts/install-diff-cover.sh` builds its environment on Python 3.12,
  as check-jsonschema's (ADR-030): actions/setup-python's in CI, and on a
  host without 3.12 a uv-managed CPython that uv checks against its
  SHA-256. The lock is compiled for 3.12. CONSTRAINTS.md's python3 row
  keeps its 3.10 minimum for the scripts that still run on the system
  Python.
- 2026-12-15 (the maintainer: action inputs and the QEMU image): the
  github-actions manager's `uses-with` dep type, the versions passed as
  action inputs, is off. Item 4's custom regex managers track
  install-action's tool lists with their Tools rows; setup-node's node
  stays untracked (item 4) and setup-python's Python moves by hand with
  diff-cover's and check-jsonschema's environments. `build/qemu.Dockerfile`
  is a build image under item 2: its tag never moves, as its check runs
  the aarch64 binary on the oldest supported release's arm64 glibc
  (ADR-020), and its digest is still followed.
- 2026-12-17 (the maintainer: the Tools rows are fixed floors): since
  ADR-040 the Tools rows are `minimum` rules for local tools, while the
  workflows keep exact pins. Item 4 now tracks only the workflows' pins,
  the install scripts and the locks; Renovate never edits CONSTRAINTS.md's
  Tools rows, whose versions are floors raised by hand when the gate
  needs a newer release. The rows' install text no longer repeats a
  version that moves (diff-cover's and check-jsonschema's come from their
  locks, gitleaks' from its install script, zizmor's install has no
  pin). The gate-tools rule matches the tools by name, and setup-node,
  which no workflow uses any more, is no longer mentioned. The status no
  longer describes the config as written for a repository yet to exist:
  the repository and its CI exist, so the Precondition is met.
