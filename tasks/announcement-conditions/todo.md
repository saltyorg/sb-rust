# Announcement conditions: tasks

Plan: [tasks/announcement-conditions/plan.md](plan.md) (each task's
acceptance, proof, files and reviews). Every task follows CLAUDE.md and
the plan's conventions: tests first where behaviour changes,
`scripts/check.sh fast` after edits, `task` before hand-back, `full`
before each commit, Conventional Commits with `Library-check:` and
`Review:` lines. All test data is invented. sb runs as root only with
`SB_LOG_DIR` in `target/` or the scratchpad.

## Before Task 1

- [x] The maintainer approves this plan (2026-12-08).

## Phase A: static conditions

- [x] 1: docs: spec amendments, the role-paths platform note, ADR-036.
- [x] 2: parse `conditions` and the file's `schema:`.
- [x] 3: the static evaluator, wired into `applies`; the run-log record.
- [x] 4: patterns and `{appdata}`; `check`'s static rules
      (security-auditor).
- [x] 5: retire the legacy keys (`check` errors); ADR-037 (floor guard
      approval).
- [x] Checkpoint A: `full`; static conditions end to end; maintainer
      review.

## Phase B: the role tie-in

- [x] 6: the metadata reader (parallel with Phase A).
- [x] 7: resolver, instances and inputs; the `all.yml` guard.
- [x] 8: resolver, locations and users' values.
- [x] 9: `role` and `{role:…}`; `check`'s role rule; `preview`; cost
      (security-auditor).
- [x] 10: validate-config's renamed and ignored variables.
- [x] 11: the hidden `resolve` command.
- [x] Checkpoint B: `full`; success criteria 1 to 8; maintainer review
      (2026-12-10).

## Phase C: the contract and conformance

- [x] 12: the `conditions` contract and corpus, drafted for Saltbox; in
      Saltbox's `schema/` on its role metadata branch (2026-12-11).
- [x] 13: the conformance workflow. Its Saltbox and Sandbox refs come from
      the `SALTBOX_REF` and `SANDBOX_REF` repository variables, master when
      unset (the maintainer, 2026-12-11); both are set to the role metadata
      branches until those merge, then deleted.
- [ ] Checkpoint C: criterion 9 against Saltbox's published files; then
      1.0.0, before Saltbox's migration change. Criterion 9 holds in sb's
      CI against the role metadata branches (2026-12-11); it is checked
      again on master once they merge.

## Phase D: before 1.0.0 (the maintainer, 2026-12-12)

- [x] 14: the inventory condition (`variable: <key>`, holds when
      `localhost.yml` sets the key) in contract v1: the spec amendment
      for the maintainer's review, then the evaluator, `check`'s code
      and `preview`; Saltbox's contract and corpus follow it.
- [x] 15: fixes: validate-config's step names `localhost.yml` alone; the
      resolver tells a role folder without metadata from a missing role;
      the rename check reads `resources/roles/` too; `Repos::new` takes
      named fields; Rust 1.100.1; the CHANGELOG's conditions, contract
      and uv lines.
- [x] 16: the release workflow drafts every release, uploads, then
      publishes; rc.5 proves it.
- [ ] Release order: rc.5; 1.0.0 with CI green against the role metadata
      branches; sb-go's hand-off release (it installs sb-rust's newest
      stable release, else updates sb-go); then Saltbox's and Sandbox's
      merges, the ref variables' removal and criterion 9 on master.
