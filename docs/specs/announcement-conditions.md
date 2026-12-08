# Spec: announcement conditions

**Status:** approved by the maintainer (2026-12-08), with decisions D1 to
D10 as recorded under "Decisions". It stays a spec of its own, referenced
from the ops and config specs (D10); slice 1 applies the amendments, and
the slices are planned under `tasks/announcement-conditions/`.

**Sources:**
- sb-go#67 asks for regex in path conditions;
- sb-go#23 introduced `required_folder` and `required_file`;
- the ops spec, sections "Announcements" and "`sb announcements check`";
- Saltbox's `lookup_plugins/role_var.py`, `inventories/group_vars/all.yml`
  and its roles' `defaults/main.yml` and `tasks/main.yml`, and Sandbox's.

## Objective

Saltbox and Sandbox announcements reach the users they concern and no one
else. That holds even when a user runs a role under other instance names, or
moved `server_appdata_path`. sb never hides an announcement because of its
own limits.

- **Authors** (the Saltbox and Sandbox maintainers) can say in one entry:
  - any of these folders or files exists;
  - all of them exist;
  - this one doesn't exist (yet);
  - a folder matches a pattern;
  - a role is deployed, under any instance name and any appdata path.

  `sb announcements check` catches every mistake in a condition before
  the file ships.
- **Users** see an entry when its conditions hold on their server, and
  when sb can't tell. They don't see it when the conditions provably fail.
- **The core** is the role tie-in: sb works out a role's instances and
  folders from `inventories/host_vars/localhost.yml` and the roles'
  defaults, as Ansible would, **without running Ansible**. The static
  conditions (several paths, patterns, negation) share the same format
  and evaluator.

## Assumptions

1. **Overrides are supported only in `inventories/host_vars/localhost.yml`**
   (the maintainer, 2026-12-07). The following are unsupported, and sb
   doesn't try to resolve them:
   - values set in Saltbox's config files (`settings.yml`,
     `adv_settings.yml` and the rest);
   - a `host_vars/localhost/` folder, or a `localhost.yaml` or
     `localhost.json` file;
   - `-e` extra vars;
   - `server_root_path`.
2. **Roles follow Saltbox's standard role layout:**
   - `<role>_role_paths_location` is
     `{{ server_appdata_path }}/{{ <role>_role_paths_folder }}`, and the
     folder defaults to `<role>_name`;
   - roles with instances loop `include_tasks` over `<role>_instances`,
     setting `<role>_name` to each instance;
   - overrides are scoped by `role_var` (`<instance>_<key>` before
     `<role>_role_<key>`).

   A role that deviates is unknown to the resolver (below), and the
   deviation is reported upstream. The one known deviation today is
   whisparr's compatibility shim (`roles/whisparr/defaults/main.yml`,
   `| default(...)` over the old key names).
3. **sb-go gets no new logic.** sb-go and sb up to 1.0 ignore unknown
   keys in `announcements.yml` (yaml.v3 non-strict; the ops spec,
   "Announcements"). They show an entry gated only by `conditions` to
   everyone.
4. **The checkouts are where sb already looks for them:**
   - Saltbox at the Saltbox root, or `SB_SALTBOX_DIR`;
   - Sandbox at `<server_appdata_path>/sandbox`.

   During `update`, conditions are decided after both checkouts have moved
   (step 10), so they see the new role defaults.
5. **The resolved behaviour is verified, not assumed.** A static resolver
   built to these rules matched Ansible on every value of a 103-case,
   2,657-value matrix, with no mismatches:
   - invented `localhost.yml` files;
   - every role with `_paths_location` in both repositories;
   - ansible-core 2.22.0.

   It declined whisparr and anything outside the template subset. Slice 1
   records the method and versions in `docs/platform-notes/`. The fixtures
   in slice 6 re-check it in sb's tests.

## The `conditions` key

A new optional key on an announcement entry. It holds a list of
conditions, and **every one must hold**.

### Kinds

| Kind | Value | Holds when |
|---|---|---|
| `folder` | a path | the path, or any of its expansions, is a directory (links followed) |
| `file` | a path | the path, or any of its expansions, exists and is not a directory |
| `folder_match` | a pattern | some path matching the pattern is a directory |
| `file_match` | a pattern | some path matching the pattern exists and is not a directory |
| `role` | a role name | `{role:<name>}` (below) is a directory for at least one configured instance |
| `any` | a list of conditions | at least one holds |
| `all` | a list of conditions | every one holds |
| `not` | one condition | it fails |

Each list item is a mapping with exactly one of these keys.

### Paths and patterns

- **A path** is absolute, with no `.` or `..` component. Its first
  component may be a placeholder.
- **A pattern** is a path where every component after the placeholder (if
  any) is a `regex` pattern matched against a whole entry name, as if
  written `^(?:…)$`:
  - names are compared as bytes, case-sensitively;
  - `/` separates components and can't appear inside one;
  - a component with no metacharacters is joined to the path as it is,
    and any other component reads its parent directory with `read_dir`.
- **Placeholders** must be a whole component, and only the first one:
  - `{appdata}` is `server_appdata_path` from `localhost.yml`, or `/opt`
    when it isn't set. A value sb can't read exactly is unknown, not
    `/opt`: a template outside the subset, a duplicate key, or a
    non-string. This differs from cli-core's appdata reader, which falls
    back to `/opt`;
  - `{role:<name>}` is the resolved `_paths_location` of each configured
    instance of role `<name>`. A path that uses it expands to one path
    per instance, and the condition holds if any of them does.

  `{` is regex syntax, but a whole component `{appdata}` or
  `{role:…}` is not a valid regex, so the two readings never collide.

### Examples

```yaml
announcements:
  # A role removed: anyone running either binhex role, any instance name,
  # any appdata path.
  - date: "2027-01-10"
    title: "Removed roles: binhex torrent clients"
    conditions:
      - any:
          - role: delugevpn
          - role: qbittorrentvpn
    message: |
      ...

  # Static: a group of folders, no inventory needed.
  - date: "2027-01-11"
    title: "Old layout"
    conditions:
      - folder_match: "{appdata}/(delugevpn|qbittorrentvpn)\\d*"

  # Not migrated yet: the old folder exists and the new one doesn't.
  - date: "2027-01-12"
    title: "Move your data"
    conditions:
      - folder: "{appdata}/rutorrent"
      - not:
          folder: "{appdata}/rtorrent-rutorrent"

  # A file inside each instance of a role.
  - date: "2027-01-13"
    title: "Sonarr config change"
    conditions:
      - file: "{role:sonarr}/config.xml"
```

### The legacy keys

**sb no longer reads `required_folder` and `required_file`** (D1, the
maintainer, 2026-12-08). Saltbox and Sandbox migrate their files to
`conditions`. An entry with only legacy keys is shown to everyone by sb.
sb-go still reads the legacy keys and ignores `conditions`, so an author
who wants sb-go to hide an entry adds a legacy path that doesn't exist.
`check` flags each legacy key as "read only by sb-go".

Retiring the keys removes behaviour that sb's 1.0 release candidates
had, so it goes through an ADR, and replacing the tests that pinned the
old gate follows the floor guard's approval rule (ADR-029).

## Deciding an entry

Each condition answers **holds**, **fails** or **unknown**.

- **`any`, `all` and `not` use three-valued logic.** `any` holds if one
  holds, fails if all fail, and is otherwise unknown. `all` holds if all
  hold, fails if one fails, and is otherwise unknown. `not` turns holds
  into fails and back, and keeps unknown.
- **The entry is shown when the result holds or is unknown,** and hidden
  when it fails. This is today's rule that a path which can't be checked
  doesn't hide its entry.
- **Paths:**
  - missing, or the wrong kind: fails;
  - any other I/O error (for example permission denied): unknown.
- **Patterns:**
  - the walk stops at the first match of the right kind: holds;
  - a parent that doesn't exist: fails, for that branch;
  - an unreadable directory, or the walk cap reached with no match:
    unknown.
- **Placeholders and `role`:** a value the resolver answers as unknown
  makes the condition unknown.
- **Invalid conditions:**
  - which ones: a malformed structure, an unknown kind, a pattern that
    doesn't compile, an unknown placeholder, a placeholder in the wrong
    place, or a limit exceeded;
  - the effect: the entry is hidden, and the run log warns with the
    entry's date, title and problem (decision D3);
  - the rest of the file loads as before. A malformed `conditions` is
    not a file-level parse issue.
- **Limits:**
  - 10,000 directory entries read per pattern condition;
  - nesting depth 4;
  - 32 conditions per entry.
- **Where it applies:** every place the legacy keys apply today:
  - `update`'s new entries and its migration prompt;
  - `sb announcements`;
  - `sb announcements preview`.
- **Run log:** an `announcement conditions` record per decided entry,
  with `repo`, `date`, `title`, the result, and the deciding condition
  (its kind, value and resolved path). Inventory values other than
  resolved paths are never logged.
- **`sb announcements preview`:** after each listed entry's heading, one
  line with the result and the deciding condition, so an author can see
  why it applies on a test server.

## The role resolver

This is a Saltbox domain module in sb-config (decision D5). For a role
name, it answers:
- its configured instances;
- each instance's `_paths_location`;
- `server_appdata_path`.

Each answer is a value or **unknown**. The resolver never guesses: input
it can't evaluate exactly is unknown.

### Inputs

- **`localhost.yml`, read once per run** through ADR-022's pre-pass, so
  sb accepts what Ansible accepts.
  - Duplicate keys make the whole inventory unknown. validate-config
    already reports them as an error.
  - Values are read as Ansible's YAML 1.1 reads them. A plain scalar that
    YAML 1.1 reads as anything but a string (`yes`, `no`, `on`, `off`,
    `~`, numbers including `0755` and `1_000`, timestamps) makes that
    value unknown.
- **Role defaults, read lazily:** only the named roles and the roles
  their defaults reference.
  - For a Saltbox entry, from Saltbox's `roles/`.
  - For a Sandbox entry, from Sandbox's `roles/`, with Saltbox's defaults
    underneath, as Sandbox's `saltbox_role_defaults` vars plugin loads
    them.

### Rules

These are what Saltbox does, as `role_var.py` and the instance loops
implement it.

- **Precedence**, highest first:
  1. the instance loop's task vars: `<role>_name` set to the instance;
  2. `localhost.yml`;
  3. `server_appdata_path`'s default (`/opt`);
  4. the merged role defaults.

  Any other name from `group_vars/all.yml` or the config files is
  unknown.
- **`role_var`:**
  - The prefix is the instance for instance roles. Otherwise it is the
    resolved `<role>_name`, falling back to the role name.
  - Keys are tried in order: `<prefix><suffix>`, its dash-to-underscore
    form, then `<role>_role<suffix>`.
  - A null value is skipped. If nothing is found, the result is unknown.
- **Instances:**
  - A list of non-empty strings.
  - A plain string is one instance for `with_items` roles, and unknown
    for `loop:` roles. Ansible itself fails on one there.
  - Anything else is unknown.
- **Templates:** the resolver evaluates literal text plus `{{ … }}`
  blocks holding either a bare variable name or
  `lookup('role_var', '<suffix>', role='<role>')` with literal arguments.
  - A template that is exactly one block keeps the value's type.
    Otherwise the parts must be strings, and they are joined.
  - Filters, tests, operators, `{%`, `{#`, whitespace control, YAML tags
    and cycles are unknown.
  - Whether a library such as `minijinja` evaluates this subset is
    decision D4, settled by slice 5's spike and an ADR.
- **Which folder:** `{role:…}` and `role` use `_paths_location`, the
  folder mounted as `/config` (decision D2).

### Guards

These make the resolver return unknown for everything, or for one role,
when Saltbox has changed under it:

| Guard | Scope when it trips |
|---|---|
| The key-selection part of `role_var.py` has a different hash from the one sb was built against | everything unknown |
| `all.yml`'s `server_root_path` or `server_appdata_path` line, or the `traefik_role_var` line, differs from the expected text | everything unknown |
| `ansible.cfg`'s `vars_plugins_enabled` line differs (per repository) | that repository's roles unknown |
| A role's instance loop isn't the standard `include_tasks` over `<role>_instances` that sets only `<role>_name` | that role unknown |
| A role's tasks set `_role_paths_*`, `_instances` or `server_appdata_path` (`set_fact` or include vars) | that role unknown. `postgres/tasks/main2.yml`'s temporary migration container is allowed |
| A role has a `vars/` directory | that role unknown |
A tripped guard writes a run-log record naming it once per run.

**No ansible-core version guard** (D6). A daily drift check in sb's CI
finds behaviour changes instead (slice 11). The guards above stay at run
time, because a user's checkout can be on a branch the daily check
doesn't cover.

### Cost

- No Ansible run.
- A budget of 50 ms on top of today's announcement step, for a file whose
  conditions name up to 10 roles. Slice 8 measures it on the fixtures.

## `sb announcements check`, added rules

Every rule names the entry and the condition's path within it (for
example `conditions[0].any[1]`).

- **Structure:** a list; each item a mapping with exactly one known kind;
  `any` and `all` lists not empty; the nesting and count limits.
- **Paths:** absolute; no empty, `.` or `..` component; a placeholder
  only as a whole first component, and only a known one.
- **Patterns:** each component compiles. The reason is on one line, as
  sb-config words regex errors. A pattern with no metacharacters gets
  the hint "use `folder`" or "use `file`".
- **Roles:** the named role exists in the entry's repository's `roles/`
  (Saltbox's for Saltbox, Sandbox's or Saltbox's for Sandbox). This rule
  runs only when the file is a checkout's own, as the tag rule does.
- **Static resolver check:** the role's defaults resolve on an empty
  inventory. If not, the message is "`role` 'whisparr' can't be resolved
  by sb (not the standard layout); the entry is shown to everyone
  running sb".
- **Legacy keys:** each `required_folder` or `required_file` is flagged as
  "read only by sb-go".

## Differences from sb-go

New entries for the ops spec's list:

- **`conditions`:** sb-go ignores the key and shows the entry to
  everyone.
- **`required_folder` and `required_file`:** sb ignores them; sb-go
  still gates on them.
- **`sb announcements preview`'s condition lines:** new.

## Tech Stack

- `regex` and `regex-syntax`: both already in the dependency tree,
  through sb-config. sb-ops adds them to its manifest.
- `std::fs` for paths and the pattern walk.
- saphyr and ADR-022's pre-pass for YAML.
- `minijinja`, only if decision D4 picks it. It needs an ADR with a
  binary-size measurement, as ADR-004, ADR-009 and ADR-024 did.
- No new process runs.

## Commands

```
scripts/check.sh fast          # after each edit
scripts/check.sh task          # before handing work back
scripts/check.sh full          # before each commit
cargo test -p sb-ops announcements
cargo test -p sb-config roles
cargo test -p sb --test announcements
scripts/capture-role-oracle.sh # slice 6: regenerates the Ansible oracle in a throwaway container
```

Heavy runs go in the resource-capped scope CLAUDE.md prescribes. A run of
the `sb` binary as root needs `SB_LOG_DIR`.

## Project Structure

| Path | What |
|---|---|
| `crates/ops/src/announcements/conditions.rs` (+ `conditions/tests.rs`) | the `conditions` type, its parser, the three-valued evaluator, the pattern walk |
| `crates/ops/src/announcements.rs` | `Announcement` gains `conditions`; `applies` takes a context (the resolver, built once per run) |
| `crates/ops/src/announcements/check.rs` (+ tests) | the added rules |
| `crates/config/src/roles.rs` (+ `roles/tests.rs`) | the resolver and its guards |
| `crates/config/tests/fixtures/saltbox-roles/` | a pinned subset of Saltbox and Sandbox files, copied unchanged, with `PROVENANCE.md`; invented inventories; the oracle's expected values |
| `scripts/capture-role-oracle.sh` | runs ansible-core in a throwaway container over the invented inventories; replaces run-specific values |
| `crates/sb/tests/announcements.rs` | end-to-end cases |
| `docs/platform-notes/saltbox-role-paths.md` | Saltbox's resolution rules, verified, with versions and method |

## Code Style

As the crates around it: domain types, no `#[allow]`, and the sb-go or
Saltbox source cited where a rule comes from.

```rust
/// One condition of an entry's `conditions` (ops spec, "Announcement
/// conditions").
pub enum Condition {
    Folder(PathSpec),
    File(PathSpec),
    FolderMatch(Pattern),
    FileMatch(Pattern),
    Role(RoleName),
    Any(Vec<Condition>),
    All(Vec<Condition>),
    Not(Box<Condition>),
}

/// What a condition, and an entry, comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Holds,
    Fails,
    /// sb can't tell: the entry is shown.
    Unknown,
}
```

## Testing Strategy

- **Unit tests, test first:**
  - parsing every kind and every invalid shape;
  - the three-valued tables for `any`, `all` and `not` (exhaustive over
    small inputs);
  - paths and patterns in temporary directories with invented names:
    links, wrong kinds, missing parents, an unreadable directory, a
    non-UTF-8 name, the walk cap;
  - each placeholder.
- **The resolver against the oracle:** invented inventories, for each
  value in each of the documented, reasonable, simple-template and
  crazy-but-declined tiers.
  - Expected values are Ansible's, captured by the checked-in script in
    a throwaway container from those invented inputs.
  - The Saltbox and Sandbox files are a pinned upstream subset copied
    unchanged, with `PROVENANCE.md`.
  - The test fails on any mismatch. Declined values are listed and must
    match an expected list.
- **Guards:** each one tripped on a modified copy of the fixture files.
- **`check`:** one test per rule, asserting the exact text and the
  condition path.
- **End to end:**
  - `sb update` shows an entry gated by `role` for an invented instance
    name and appdata path, and offers its migration once;
  - the same entry is hidden when no instance's folder exists;
  - an unknown verdict shows it;
  - `sb announcements` and `preview` agree with `update`;
  - `check` reports each problem.
- **Mutation testing:** within the crates' existing scopes (ADR-012).
- **Public repository rules:** all test data is invented. Snapshots fix
  or redact anything that varies by run. Before landing, the fixtures
  are read against the public repository rules.

## Boundaries

- **Always:**
  - Unknown means shown.
  - Decide no condition by running Ansible.
  - Give the legacy keys no meaning: `check` flags them, the gate ignores them.
  - Cite the Saltbox source of every resolver rule.
  - Run `scripts/check.sh full` and the tier's reviewers before each
    commit: code-reviewer and library-reviewer, plus security-auditor,
    because the walk runs as root on patterns from a remote repository.
- **Ask first:**
  - adding `minijinja` or any other dependency;
  - changing the limits;
  - any change to Saltbox, Sandbox, the docs repository or their CI;
  - folding this spec into the ops and config specs.
- **Never:**
  - read Saltbox's config files or secrets for this;
  - log inventory values other than resolved paths;
  - give `required_folder` or `required_file` a new meaning or type;
  - commit host data in fixtures.

## Success Criteria

1. Every kind, combinator and placeholder behaves as the tables above
   say, shown by unit tests.
2. The resolver matches the oracle on every documented and reasonable
   value with no mismatch, and declines only listed values.
3. Each guard, tripped, turns the right scope unknown, and the run log
   names it.
4. The binhex example applies on a server with an instance named
   `qbit-private` under `server_appdata_path: /srv/appdata` (invented),
   and nowhere without one, end to end.
5. `check` reports every invalid shape listed here, with the condition
   path.
6. The announcement step's added time stays within the 50 ms budget on
   the fixtures.
7. An entry with only legacy keys is shown, and `check` flags its legacy
   keys. Every other existing announcement test passes unchanged.
8. The daily drift check runs against current Saltbox and Sandbox master
   with Saltbox's pinned ansible-core, and fails on any mismatch or
   tripped guard.

## Decisions

Taken by the maintainer on 2026-12-08.

| # | Question | Decision |
|---|---|---|
| D1 | The legacy keys | sb no longer reads them; Saltbox and Sandbox migrate to `conditions`. An ADR records the removal |
| D2 | The folder `{role:…}` and `role` mean | `_paths_location` (the `/config` folder) |
| D3 | An invalid condition at run time | Hide the entry, warn in the run log |
| D4 | Template evaluation | Hand-written subset, unless the slice 5 spike shows `minijinja` matches the oracle at an acceptable size cost |
| D5 | Where the resolver lives | A `roles` module in sb-config |
| D6 | ansible-core drift | No run-time version guard; a daily drift check in sb's CI (slice 11) |
| D7 | whisparr | Unknown until Saltbox removes its shim |
| D8 | Release | 1.0.0 |
| D9 | References between `localhost.yml` variables (`"{{ my_root }}/x"`) | Resolved |
| D10 | Where the spec lives | Its own spec, referenced from ops and config |

## Known limits

- **Configured isn't deployed.** `role` checks that the resolved folder
  exists, so a role that was never installed, or was removed by hand,
  answers correctly. Folders left behind by a removed role still count.
- **Unsupported overrides aren't detected:** values outside
  `localhost.yml`, and `-e`.
- **A Saltbox change** that trips a guard turns role conditions unknown,
  so the entries are shown, until an sb release follows it.
- **sb-go** ignores `conditions` and still reads the legacy keys, so
  migrated entries show to every sb-go user. Saltbox and Sandbox migrate
  once users have moved to sb.

## Amendments to other specs

- **ops:**
  - "Announcements": the gate is `conditions` (the
    announcement-conditions spec); `required_folder` and `required_file`
    are no longer read;
  - "`sb announcements check`": the added rules;
  - "`sb announcements preview`": the condition line;
  - the run log record;
  - "Differences from sb-go": the two entries above.
- **config:** the `roles` module (inputs, rules, guards), and the YAML 1.1
  decline rule for the values it reads.
- **capability map:** config's row gains "Saltbox role resolution".

## Suggested slices for the plan

The static conditions land first and ship on their own. The role tie-in
follows behind a spike. Sizes are by the planning skill's table.

1. **Docs (XS):** the platform note on Saltbox's role-path resolution,
   and the amendments applied after approval.
2. **`conditions` parsing (S):** the type, the parser, invalid shapes
   hiding the entry with a warning.
   - **2a. Retire the legacy keys (S):** the ADR (D1); sb stops reading
     `required_folder` and `required_file`; `check`'s "read only by sb-go"
     note; the difference from sb-go and the MIGRATING entry. Tests that
     pinned the old gate are replaced only with the floor guard's
     approval (ADR-029).
3. **Static evaluator (S):** the three-valued logic, `folder`, `file`,
   `any`, `all`, `not`, wired into `applies` with a per-run context; the
   run log record.
4. **Patterns and `{appdata}` (S):** the per-component walk with its cap;
   `{appdata}` read strictly (a plain absolute value, `/opt` when unset,
   anything else unknown), with templates left to slice 7's resolver;
   `check`'s static rules.
   - **Checkpoint A:** the static conditions are end to end and could
     ship alone.
5. **Spike: template evaluation (S):** the hand-written subset against
   `minijinja` on the oracle; the binary-size cost; ADR for D4.
6. **Oracle fixtures (S):** the pinned upstream subset with
   `PROVENANCE.md`, the invented inventories, the capture script and its
   expected values.
7. **Resolver (M):** `localhost.yml` under the YAML 1.1 rule, lazy role
   defaults, precedence, `role_var`, instances, templates; tests against
   the oracle. It splits in two if it touches more than five files.
8. **Guards and cost (S):** every guard with its test; the cost
   measurement against the 50 ms budget.
9. **`role` and `{role:…}` (S):** the evaluator's tie-in, `check`'s role
   rules, `preview`'s condition line, end-to-end tests, CHANGELOG.
   - **Checkpoint B:** the full gate, the reviews, the success criteria.
10. **Contract for linters (S):** the schema as a versioned file
    (structure, kinds, limits, placeholder names, pattern dialect) with a
    corpus of valid and invalid entries and their expected outcomes,
    released with sb so that linters pin it by release tag. sb's own
    tests run the same corpus through `check`.
11. **Daily drift check (S):** a scheduled job in sb's CI that checks out
    Saltbox and Sandbox master, installs the ansible-core Saltbox's lock
    pins, runs the capture script on the invented inventories against the
    live roles, runs sb's resolver on the same inputs, and fails on any
    mismatch or tripped guard (D6). Its failure is the signal to cut an
    sb release. Adding the workflow is local work; pushing it needs the
    maintainer's authorization.

**Upstream work, outside sb-rust.** Each item needs its own
authorization:
- bring roles to the standard layout, whisparr's shim first;
- an authors' page in the docs repository;
- saltbox-lint rules for the `conditions` schema (from the contract) and
  for the standard role layout. Saltbox's and Sandbox's CI already run
  saltbox-lint;
- optionally, `sb announcements check` as a step in Saltbox's CI, where
  `sb gha` already installs sb.
