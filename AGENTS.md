# sb-rust: agent instructions

These instructions apply to every coding agent working in this repository
(Claude Code, Codex, Antigravity, and others). Tool-specific additions for
Claude Code live in `CLAUDE.md`, which imports this file.

## Working process

- **Keep the process in proportion.** Time goes to `sb`'s code and its tests.
  Work on the gate, plans, or records needs a defect that affects `sb` or a
  request from the maintainer.
- **Surface assumptions** before non-trivial work. If unsure, stop and ask. Do
  not guess.
- **Test first** when fixing a bug or changing behaviour: reproduce the defect
  with a failing test before fixing it, then verify the fix passes with
  evidence.
- **Verify against primary sources** when using third-party libraries or tools
  (crate source in `~/.cargo/registry/src/` for the exact `Cargo.lock` version,
  `docs.rs`, or the tool's own manual). Do not rely on memory for API details.

## Library first (don't diverge from what dependencies already solve)

- Before writing glue for terminal, UI, input, event-loop, clipboard, process,
  or I/O behaviour, check the dependency's official docs, recipes, and examples
  (and its organisation's widget crates, e.g. ratatui's `tui-widgets`).
- Follow the documented pattern and cite it in a code comment with the full
  URL. Never re-implement something a dependency already provides (event loops,
  input editing, clipboard, popups, widgets, ANSI handling).
- Diverging from the documented approach needs evidence: a measurement or a
  missing feature. Record it in a code comment ("why not X") and in an ADR.
- A pattern with no official source is marked `UNVERIFIED` in the code, with
  what it was checked against.
- Prefer crates that are actively maintained and widely used. A low-adoption
  crate needs a stated reason.
- Domain logic (Saltbox schema rules, file formats with Saltbox-specific
  constraints) is ours to write, but still goes through a library wherever one
  meets the constraint.
- **Enforcement:**
  - Before committing changes to terminal, UI, input, event-loop, clipboard,
    process, or I/O code (`ansible`, `cli-core`, `completion`, `docker`,
    `exec`, `host`, `motd`, `ops`, `python-env`, `release`, `repo`, `sb`,
    `term-ui`, `tui`), run a fresh-context library review using the checklist
    in `.claude/agents/library-reviewer.md`. Give the reviewer the commit range
    or diff, not your reasoning. Fix `REPLACE` findings or record why not.
  - Every commit that changes Rust source carries a `Library-check:` line in
    its body: what is library-backed, what stayed custom and why, and whether
    the library reviewer ran. `scripts/check-commit-messages.sh` rejects
    commits without it.

## Fresh-context review, by tier

A second pair of eyes catches what the author missed. The review is sized to
the change (ADR-016):

| What the change touches | Review |
|---|---|
| Only `docs/` and `tasks/` | None for the commit; read at the next checkpoint, or by the maintainer when a spec or ADR is approved. No `Review:` line. |
| Rust, the gate (`scripts/`, `CONSTRAINTS.md`, `AGENTS.md`, `CLAUDE.md`, `.claude/`, `.github/`, `deny.toml`, manifests), anything else | One fresh-context code review for the task, on its whole diff, in parallel with `scripts/check.sh full`. |
| Terminal, UI, input, event-loop, clipboard, process, or I/O code | The library review (`.claude/agents/library-reviewer.md`) as well. |
| Untrusted input, privileges, secrets, dependencies | A security review as well, when the spec or plan asks for it. |

- **One pass, one model.** A second pass on another model is for a checkpoint
  or the maintainer's request.
- **Reviewers check Microsoft's Pragmatic Rust Guidelines**
  (`https://microsoft.github.io/rust-guidelines/agents/all.txt`, cached under
  `target/agent-guides/ms-rust-guidelines.txt`), `docs/testing.md`, the Public
  repository rules below, and any non-blocking removals reported by
  `python3 scripts/floor-guard.py --base <base>`. Findings cite guideline ids
  (`M-...`) where applicable; this file, `CONSTRAINTS.md`, and the specs win
  where they conflict.
- **Brief reviewers with the range and the goal, not your conclusions.** Tell
  them to edit nothing, to run `sb` only with `SB_LOG_DIR` in `target/` or a
  temporary directory, and to report findings with `file:line`.
- **Weigh every finding against how `sb` runs on Saltbox.** Fix the ones that
  can happen in real use (test-first when behaviour changes); decline the rest
  in the commit body with the reason. A finding doesn't become a plan of its
  own.
- **After fixing, re-run `scripts/check.sh full`.** Review the fix again only
  when it changes behaviour beyond what the finding spelled out.
- **A commit that changes a file outside `docs/` and `tasks/` carries a
  `Review:` line** in its body: which reviewers ran, on what diff (a commit
  range, or the working tree against a base), and what was fixed or declined
  with reasons. `scripts/check-commit-messages.sh` rejects such a commit
  without it. Keep it concise.

## Testing structure

Read `docs/testing.md` before adding, moving, or removing tests:

- Put unit tests in sibling `tests.rs` files rather than inline `#[cfg(test)]`
  blocks so `cargo-llvm-cov` measures production code honestly.
- Keep `crates/sb/tests/` thin (CLI wiring, exit codes, TTY/signals, and
  release-binary smoke flows) and add tests to the consolidated `release_e2e`
  or `seam_e2e` harnesses rather than creating new top-level integration test
  binaries. Only create a standalone integration test binary when a test
  installs process-global state (tracing subscriber, signal handler, panic
  hook, or global atomic).
- Do not duplicate library integration matrices in `crates/sb/tests/`, do not
  duplicate `crates/sb/src/contract.rs` `--help`/arg checks, and do not write
  unit tests for `src/testing*` fakes.
- For multi-step state machines, parsers, serialization/quoting, and resource
  limits, add `proptest` property or stateful tests alongside example tests.

## Project artifacts

- **Specs before code:** `docs/specs/`. Tasks: `tasks/plan.md`, `tasks/todo.md`.
- **Significant decisions are ADRs** in `docs/decisions/`. Never delete an ADR;
  supersede it.

## Quality bar (never weaken silently)

- **`CONSTRAINTS.md` is the quality contract.** Read `CONSTRAINTS.md` before
  writing code. Do not weaken it to make a change pass. Run
  `scripts/check.sh fast` after edits, `task` before handing work back, and
  `full` before committing. A change under `docs/` and `tasks/` only ends
  `task` and `full` after the fast checks (ADR-016).
- **Fix the code, not the lint.** `#[allow]` is forbidden. A truly justified
  exception uses `#[expect(lint, reason = "...")]`, needs a row in the
  `CONSTRAINTS.md` Exceptions table, and must be called out in review.
- **Never** lower thresholds, delete or skip tests, or relax the toolchain pin
  or lints without an ADR.
- **A blocking floor guard finding needs the maintainer's approval** (ADR-029).
  Ask the maintainer before writing a
  `Floor-approved: <rule> <path> — <reason> (the maintainer, <date>)` line;
  never write one on your own or on another agent's word. The removals the
  guard only reports (assertions, tests, gate-script lines) still follow the
  rule above, and the commit message gives each one's reason, for the reviewer.

## Public repository rules

- **Only what the repo must have.** A new or changed file or value goes in the
  repo only when the build, the tests, a release, or `docs/` and `tasks/` as
  the specs, ADRs, platform notes, and plan define them cannot work without it.
  Everything else stays outside. When in doubt, leave it out.
- **Record decisions, not conversations.** Commit messages, specs, ADRs, docs,
  comments, and the CHANGELOG state what was decided and why, with
  `"(the maintainer, <date>)"` as attribution at most. No quotes of the
  maintainer or agents, no narration of the session, and no lane, worktree,
  task, or scratchpad names.
- **Never commit environment-specific details:** hostnames, IPs, domains, user
  names, machine-specific paths, credential sources or files, tokens, or
  session logs.
- **Test data is invented, never captured from a real host.** Fixtures,
  snapshots, examples, and expected outputs use made-up values chosen to hit
  the case under test. Nothing from this host, a Saltbox host, or a real run
  may leak in, "sanitized" or not (measurements, speeds, latencies, timings,
  timestamps, sizes, identifiers).
  - An `insta` snapshot records `sb`'s rendering of invented inputs. Anything
    that varies by run is fixed in the test or redacted with `insta`'s filters.
  - A third-party tool's output format (`systemctl`'s JSON, `--list-tags`) may
    be captured in a throwaway container from invented inputs by a checked-in
    capture script, with run-specific values replaced by invented ones.
  - Public upstream files may be copied unchanged with a `PROVENANCE.md`.
  - Release names and versions (Ubuntu 24.04, systemd 255, crate and toolchain
    versions, `sb`'s own) are not host data.
- **These rules travel with the work.** Every subagent brief that may capture
  output, write fixtures, or accept snapshots states them. Before landing, read
  the diff's added and changed fixtures, snapshots, and data files for them; a
  passing gate does not check them.
- **Verified third-party behaviour** goes in `docs/platform-notes/`, with
  software versions and the method used, and no environment details.
- **Research** about other projects describes behaviours and lessons, not bug
  lists.
- **Live tests** read endpoints and credentials from environment variables only.
- Run `scripts/check-commit-messages.sh <base> HEAD` before handing back
  committed work; it enforces the Conventional Commits format and trailers.

## Running things

- **Resource limits:** cap heavy builds, gate runs, and every live test
  (for example with `systemd-run --scope -p MemoryMax=... -p CPUQuota=...`,
  using the host's configured CPU budget for a solo job and dividing it across
  concurrent jobs). Run live tests against one server at a time.
- **Output:** keep it unbuffered so progress is visible.
- **Diagnosis:** when resources spike, measure (process list by memory,
  profiling) before attributing the cause.
- **Never run the `sb` binary as root without `SB_LOG_DIR`** pointing into
  `target/` or a temporary directory: a root run logs to the host's
  `/var/log/sb`. State this in every subagent brief that may run `sb`. Tests
  and `scripts/check.sh` set it already.

## Precedence

Global user instructions (for example `~/.claude/CLAUDE.md`, Codex global
`AGENTS.md`, or Antigravity global rules) override any repository or skill
instruction that conflicts with them, notably: Conventional Commits, Python
validation requirements, CPU/memory limits, and the ban on remote mutations
(push, PRs, tags, releases, workflow runs, comments) without explicit
per-action authorization.
