# Implementation Plan: announcement conditions (draft for review)

Implements the [announcement-conditions spec](../../docs/specs/announcement-conditions.md),
approved by the maintainer on 2026-12-08 with decisions D1 to D10, and
its amendment 1 (role metadata, D11 to D22) of the same day.
Tasks: [todo.md](todo.md). Quality bar: [CONSTRAINTS.md](../../CONSTRAINTS.md).

Base: main at the amendment's commits.

## Overview

Announcement entries gain a `conditions` key: folders, files, path
patterns and Saltbox roles, combined with `any`, `all` and `not`, decided
in three values where unknown means shown. The static conditions land
first (Phase A, which also retires the legacy keys). The role tie-in
follows: a reader for each role's `meta/saltbox_role.yml`, the resolver,
validate-config's renamed and ignored variables, and a hidden `resolve`
command for tools (Phase B). Phase C drafts the `conditions` contract for
Saltbox's `schema/` and adds the conformance workflow to sb's CI.
Everything lands before 1.0.0 final (D8), and 1.0.0 ships before
Saltbox's migration change.

## Architecture decisions

From the spec (not reopened here): the `conditions` module in sb-ops; the
resolver as a `roles` module in sb-config (D5); `_paths_location` as the
role's folder (D2); an invalid condition hides its entry with a warning
(D3); no Ansible run; the role metadata as the resolver's only role input
(D11); no template library (D12); verification by the conformance corpus
(D14), which sb's CI also runs (D19).

Choices this plan makes:
1. **The legacy keys retire after the evaluator works.** Task 5 follows
   Tasks 3 and 4, so main never has a state where an entry can't be
   gated at all. Both land before any release.
2. **Two tracks.** Phase A (sb-ops) and Tasks 6 to 8 (sb-config) touch
   different files and can run in parallel; Task 9 needs both.
3. **Schema 1 from the design, checked against Saltbox's file.** sb's
   types follow the design's schema 1 until Saltbox publishes
   `schema/saltbox_role.v1.schema.json`; Task 13 checks them against the
   published file and corpus, and 1.0.0 waits for that.
4. **ADR numbers:** ADR-036 records the role metadata as the
   resolver's input and the verification moving to the corpus (D11,
   D14, D15); ADR-037 retires the legacy keys.

## Phase A: static conditions

### Task 1: docs (XS)

Apply the spec's amendments to the ops and config specs (validate-config's
renamed and ignored variables included) and the capability map; write
`docs/platform-notes/saltbox-role-paths.md` (role_var's key order,
precedence, the instance loop, how the metadata plugin emits the
variables), with the Saltbox revision and the method used; ADR-036.

- Acceptance: each amendment in "Amendments to other specs" is in its
  spec; the platform note cites `role_var.py` and the files it describes,
  with no environment details; ADR-036 records D11, D14 and D15.
- Verify: `scripts/check.sh fast`.
- Files: `docs/specs/ops.md`, `docs/specs/config.md`, the capability
  map, `docs/platform-notes/saltbox-role-paths.md`, ADR-036.
- Dependencies: none. Review: none (docs only).

### Task 2: parse `conditions` (S)

The `Condition` type and its parser; `Announcement` gains `conditions`.
A malformed `conditions` hides that entry with a warning (D3); the rest of
the file still loads. The file's top-level `schema:` (D21): missing
means 1; an unsupported number makes every entry's conditions unknown
(D22).

- Acceptance: every kind and every invalid shape has a test; the limits
  (depth 4, 32 conditions) are enforced; placeholders parse only as a
  whole first component; a file with `schema: 2` shows every entry.
- Verify: `cargo test -p sb-ops announcements`; `full`.
- Files: `crates/ops/src/announcements.rs`,
  `crates/ops/src/announcements/conditions.rs`,
  `crates/ops/src/announcements/conditions/tests.rs`.
- Dependencies: none.

### Task 3: the static evaluator (S)

`Verdict` with Kleene `any`, `all` and `not`; `folder` and `file`;
`applies` takes a per-run context; the `announcement conditions` run-log
record. `update`, `sb announcements` and `preview` use the same path.

- Acceptance: the three-valued tables are tested exhaustively over small
  inputs; links, wrong kinds and an unreadable parent give the spec's
  answers; the log record names the deciding condition.
- Verify: unit tests; `cargo test -p sb --test announcements`; `full`.
- Files: `conditions.rs`, `announcements.rs`, `crates/sb/src/announcements.rs`,
  their tests.
- Dependencies: Task 2.

### Task 4: patterns and `{appdata}` (S)

`folder_match` and `file_match`: a regex per component, anchored,
matched as bytes, the 10,000-entry walk cap. `{appdata}` read strictly:
a plain absolute value, `/opt` when unset, anything else unknown.
`check`'s static rules (structure, paths, patterns with the "use
`folder`" hint).

- Acceptance: the walk stops at the cap and answers unknown; a non-UTF-8
  name matches as bytes; a templated or non-string `server_appdata_path`
  is unknown; each `check` rule has a test asserting its exact text and
  condition path.
- Verify: unit tests; `full`.
- Files: `conditions.rs` (or `conditions/walk.rs`), `check.rs`,
  `check/tests.rs`, `crates/ops/Cargo.toml` (`regex`).
- Dependencies: Task 3. Review: `security-auditor` as well (the walk runs
  as root on patterns from a remote repository).

### Task 5: retire the legacy keys (S)

ADR-037 (D1). The gate ignores `required_folder` and `required_file`;
the parser still accepts them so files with them keep loading; `check`
reports each as an error, "read only by sb-go; use `conditions`" (D13);
`check` also rejects an unsupported `schema:`. The ops spec's MIGRATING and
Differences entries; CHANGELOG.

- Acceptance: an entry with only legacy keys is shown, and `check`
  reports its keys as errors (spec success criterion 7). The tests that pin the old gate
  (`a_required_folder_must_be_a_directory`,
  `a_required_file_must_be_no_directory`,
  `gated_entries_are_left_out_of_the_new_ones`,
  `sandboxs_shape_gives_the_entries_its_folder_allows`, and the
  end-to-end "Gated" and relative-path cases) are replaced by tests of
  the new behaviour, after the maintainer approves the floor guard's
  finding (ADR-029).
- Verify: `full`, with the floor guard's report read.
- Files: `announcements.rs`, `check.rs`, their tests,
  `crates/sb/tests/announcements.rs`, the ADR, CHANGELOG.
- Dependencies: Tasks 3 and 4.

### Checkpoint A

- `full` passes; the reviews ran on Tasks 2 to 5.
- End to end: an entry gated by folders, files and patterns is shown,
  hidden and unknown as the spec says, in `update`, `sb announcements`
  and `preview`.
- The static conditions could ship alone. Maintainer review before
  Phase B.

## Phase B: the role tie-in

### Task 6: the metadata reader (S)

*Sidecars and the `instance:` form below were dropped from schema 1
(spec D34, 2026-12-10).*

Schema 1's types and a strict reader in sb-config: `schema:` read first,
version 1 only; known fields only; quoted strings; the placeholder
grammar and where each placeholder may appear; `instances`, `paths` or
`shared_with`, `sidecars`, `renamed_from`, and `retired:` in a
`roles_retired/` file only. The lookup order: Sandbox's `roles/`, then
Saltbox's, first file wins; then `roles_retired/` in the same order
(D23). A missing, malformed or
unsupported file makes the role unknown, with one run-log record.

- Acceptance: every field, placeholder and invalid shape has a test on
  invented files; an unknown version and a missing file are unknown, not
  errors.
- Verify: `cargo test -p sb-config roles`; `full`.
- Files: `crates/config/src/roles.rs`, `crates/config/src/roles/metadata.rs`,
  its tests, `crates/config/src/lib.rs`.
- Dependencies: none (parallel with Phase A).

### Task 7: resolver, instances and inputs (S)

`localhost.yml` read once per run through ADR-022's pre-pass: duplicate
keys make it unknown; YAML 1.1 non-string scalars are unknown. Instances
for `multi` (a list of non-empty strings, else the metadata's; a plain
string unknown; a user's `<role>_name` ignored) and `single` roles. The
`all.yml` guard.

- Acceptance: each decline rule and each instance rule has a test; the
  guard, tripped, makes everything unknown and logs once.
- Verify: `cargo test -p sb-config roles`; `full`.
- Files: `roles.rs`, `roles/tests.rs`.
- Dependencies: Task 6.

### Task 8: resolver, locations and users' values (S)

Each instance's location: `role_var`'s key order over
`I_paths_location`, its underscore form and `<role>_role_paths_location`;
else the metadata template with `{appdata}`, `{folder}` and `{name}`;
`shared_with`. Users' values: literal text and bare `{{ var }}`
references, one block keeping its type, cycles and anything else
unknown (D9, D12).

- Acceptance: every rule in the spec's "Rules" has a test with an
  expected value derived from schema 1's semantics (spec success
  criterion 2); whisparr's renamed keys resolve as its metadata says.
- Verify: `cargo test -p sb-config roles`; `full`.
- Files: `roles.rs` (maybe `roles/values.rs`), `roles/tests.rs`.
- Dependencies: Task 7.

### Task 9: `role` and `{role:…}` (S)

The evaluator's tie-in; `check`'s role rule (the role exists in
`roles/` or `roles_retired/` and has metadata sb can read); `preview`'s condition line; end-to-end tests; the
cost measured against the 50 ms budget; CHANGELOG.

- Acceptance: `sb update` shows an entry gated by `role` for an invented
  instance name and appdata path and offers its migration once; hides it
  when no instance's folder exists; shows it when unknown or when the
  role has no metadata; the binhex example applies through retired
  metadata; `sb announcements` and `preview` agree with
  `update`; the measurement is in the commit body.
- Verify: `cargo test -p sb --test announcements`; the measurement in the
  capped scope; `full`.
- Files: `conditions.rs`, `check.rs`, `preview.rs`,
  `crates/sb/tests/announcements.rs`, CHANGELOG.
- Dependencies: Tasks 5 and 8. Review: `security-auditor` as well.

### Task 10: renamed and ignored variables (S)

*The sidecar warning and the `instance:` form below were removed, and an
old role-level key that is now an instance's own key isn't reported
(spec D34, 2026-12-10).*

validate-config's `localhost.yml` step reads every role's metadata
(Saltbox's, and Sandbox's when present) and reports old names in
`renamed_from` as errors, with the `instance:` form's own message; a
configured instance's `<instance>_paths_folder` as a warning; a declared
sidecar's `<parent>_<id>_paths_folder` as a warning, marked for removal
after 1.0.x (D20). The differences from sb-go.

- Acceptance: each message is tested with its exact text and position
  (spec success criterion 8); `sb update` fails at its validation step on
  an old name, end to end; a metadata file sb can't read adds no names
  and is logged.
- Verify: `cargo test -p sb --test validate_config`; `full`.
- Files: sb-config's validate-config `localhost.yml` step and its tests,
  `crates/sb/tests/validate_config.rs`, CHANGELOG.
- Dependencies: Task 6.

### Task 11: the hidden `resolve` command (S)

`sb announcements resolve <role>… [--repo] [--json]`: the resolver's
answers as one ADR-034 object, or a table; exit 0 with unknown answers
included, 1 on a fatal error with stdout empty (D18).

- Acceptance: the JSON shape matches the spec's example; an unknown role
  and an unknown location carry their reasons; `--help` and the hidden
  listing follow `preview`'s and `check`'s.
- Verify: `cargo test -p sb --test announcements`;
  `crates/sb/tests/json_contract.rs`; `full`.
- Files: `crates/ops/src/announcements/resolve.rs` and tests,
  `crates/sb/src/main.rs` (the subcommand), the JSON contract test.
- Dependencies: Task 8.

### Checkpoint B

- `full`; the spec's success criteria 1 to 8 hold.
- Maintainer review before Phase C.

## Phase C: the contract and conformance

### Task 12: the `conditions` contract, drafted for Saltbox (S)

The `conditions` schema as `schema/announcements.v1.schema.json` with its
semantics and a corpus of valid and invalid entries with their expected
`check` outcomes, drafted for Saltbox's `schema/` (D17) and kept in the
state folder, not in sb-rust. It states what saltbox-lint asked for: a
stable problem code per case; how depth and the 32-condition limit are
counted; the metacharacter set behind the "use `folder`" hint; the
`{role:…}` name grammar; scalar typing; the file's `schema:` key (D21).

- Acceptance: every `check` rule is covered by a corpus case; sb's
  `check` gives the expected outcome for each (a local run against the
  draft); the saltbox-lint session gets the draft.
- Verify: the local corpus run; `full` for any sb change it needs.
- Files: none in sb-rust, unless the corpus run finds a `check` defect
  (then a test-first fix).
- Dependencies: Task 9. Landing it in Saltbox needs the maintainer's
  authorization.

### Task 13: the conformance workflow (S)

A workflow in sb's CI on every change: check out Saltbox, install the
ansible-core its lock pins, build sb, and run both corpora: the role
corpus through Ansible and through `sb announcements resolve --json`,
and the `conditions` corpus through `sb announcements check` (D19).

- Acceptance: the job's steps pass locally against the draft corpora and,
  once Saltbox publishes them, against Saltbox's; a deliberately changed
  metadata file makes it fail; sb's schema 1 types match the published
  schema (spec success criterion 9).
- Verify: the job's steps run locally in the capped scope; actionlint and
  zizmor at CI's pinned versions.
- Files: `.github/workflows/conformance.yml`.
- Dependencies: Tasks 11 and 12. Pushing the workflow needs the
  maintainer's authorization.

### Checkpoint C

- `full`; success criterion 9 holds against Saltbox's published schema 1
  and corpora.
- Then 1.0.0 (its own authorization), before Saltbox's migration change.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| 1.0.0 (at rc.4) now waits for Saltbox to publish schema 1 and the corpora | High | Phases A and B build against the design's schema 1; Task 13 is the only step that needs Saltbox's files |
| Saltbox's published schema 1 differs from the design | Medium | Task 13 compares them before 1.0.0; a difference is fixed in sb first |
| Saltbox's renames reach users before an sb with the rename check | High | 1.0.0 ships before Saltbox's migration change (Checkpoint C) |
| sb shows legacy-gated entries to everyone until they are migrated | Medium | Saltbox and Sandbox migrate their files to `conditions` in the same window (D1, D13) |
| The pattern walk is slow on a large appdata tree | Medium | The 10,000-entry cap; Task 9 measures against the 50 ms budget |
| Replacing tests that pin the old gate trips the floor guard | Low | Planned in Task 5; the maintainer approves before any `Floor-approved` line |

## Open questions

None. The approved plan's Q1 to Q6 were answered or superseded on
2026-12-08: all phases land before 1.0.0 final; `check` reports the
legacy keys as errors; the contract lives in Saltbox's `schema/` (D17);
the conformance workflow replaces the drift job (D14, D19); sidecars and
the instance loop's shape are saltbox-lint's to enforce, and `role`
counts standalone roles only.
