# Spec: announcement conditions

**Status:** approved by the maintainer (2026-12-08), with decisions D1 to
D10 as recorded under "Decisions". Amendment 1, approved by the maintainer
(2026-12-08): the role resolver reads each role's metadata
file instead of its defaults, following the role metadata design the
maintainer chose on 2026-12-08 (D11 to D23). It stays a spec of its own,
referenced from the ops and config specs (D10); slice 1 applies the
amendments, and the slices are planned under
`tasks/announcement-conditions/`.

**Sources:**
- sb-go#67 asks for regex in path conditions;
- sb-go#23 introduced `required_folder` and `required_file`;
- the ops spec, sections "Announcements" and "`sb announcements check`";
- the role metadata format: `roles/<role>/meta/saltbox_role.yml`, schema
  1, published by Saltbox as a frozen file
  (`schema/saltbox_role.v1.schema.json`) with a semantics page;
- Saltbox's `lookup_plugins/role_var.py` (the key order schema 1 keeps)
  and `inventories/group_vars/all.yml`.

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
  folders from `inventories/host_vars/localhost.yml`, Saltbox's config
  files and the roles' metadata files, as Ansible would, **without running Ansible**. The static
  conditions (several paths, patterns, negation) share the same format
  and evaluator.

## Assumptions

1. **Overrides are supported in `inventories/host_vars/localhost.yml`**
   (the maintainer, 2026-12-07) **and in Saltbox's config files**
   (`settings.yml`, `adv_settings.yml` and the rest), which outrank it
   and can hold values paths are built from (the maintainer,
   2026-12-09). The following are unsupported, and sb doesn't try to
   resolve them:
   - a `host_vars/localhost/` folder, or a `localhost.yaml` or
     `localhost.json` file;
   - `-e` extra vars;
   - a `server_root_path` the user sets, which makes
     `server_appdata_path`'s default unknown.
2. **Roles describe themselves in a metadata file** (D11):
   `roles/<role>/meta/saltbox_role.yml` declares the role's instances
   (`single` or `multi`), its folder and location as templates over fixed
   placeholders, and its renamed variables (D34). Saltbox's
   `saltbox_role_defaults` vars plugin turns it into the variables Ansible
   uses, so the file is the single source for both. saltbox-lint keeps
   roles in step with it in Saltbox's and Sandbox's CI. A role without the
   file, or with a schema version sb wasn't built for, is unknown to the
   resolver. Until Saltbox's migration lands, that is every role, so
   `role` entries are shown.
3. **sb-go gets no new logic.** sb-go and sb up to 1.0 ignore unknown
   keys in `announcements.yml` (yaml.v3 non-strict; the ops spec,
   "Announcements"). They show an entry gated only by `conditions` to
   everyone.
4. **The checkouts are where sb already looks for them:**
   - Saltbox at the Saltbox root, or `SB_SALTBOX_DIR`;
   - Sandbox at `<server_appdata_path>/sandbox`, or `SB_SANDBOX_DIR`
     (D14).

   During `update`, conditions are decided after both checkouts have moved
   (step 10), so they see the new role defaults.
5. **The resolved behaviour is verified, not assumed.**
   - Before the metadata, a static resolver built to `role_var`'s rules
     matched Ansible on every value of a 103-case, 2,657-value matrix
     (invented `localhost.yml` files, every role with `_paths_location`
     in both repositories, ansible-core 2.22.0).
   - The metadata design's proof gave the expected paths on ansible-core
     2.22.0 for every case it covered: overrides, precedence, sidecars and
     a Sandbox-like run.
   - From then on, a conformance corpus of invented inventories runs
     through Ansible and through sb in Saltbox's and Sandbox's CI on every
     change, and fails on any difference (D14).

   Slice 1 records the method and versions in `docs/platform-notes/`.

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
| `variable` | a variable name | `localhost.yml` sets the name at its top level, whatever the value (D37) |
| `any` | a list of conditions | at least one holds |
| `all` | a list of conditions | every one holds |
| `not` | one condition | it fails |

Each list item is a mapping with exactly one of these keys. A value is a
string, and an empty string is invalid. A value is typed as YAML 1.1
types it, as Ansible's loader does (D27):

- a plain, untagged scalar is a string unless one of YAML 1.1's implicit
  types matches it (PyYAML's resolvers, sb-config's port of them): a bool
  (`yes`, `no`, `on`, `off`, `true`, `false` and their capitalised
  forms), an integer (`0755`, `0x1f`, `1_000`, `1:30`), a float (`1.5`,
  `.inf`), null or a timestamp (`2027-01-10`). `role: yes` is therefore
  not a string, though yaml.v3 reads it as one; `1e3` and `0o17` are
  strings to YAML 1.1, though yaml.v3 reads them as numbers;
- a quoted or tagged scalar is typed as before: a quoted one is a
  string, a tagged one is what its tag says. This differs from
  ansible-core 2.22.0 for `!unsafe`, `!vault` and `!`, which it resolves
  again as YAML 1.1 does: `role: !unsafe yes` is a string to sb and
  `True` to Ansible (kept: the tag says the text is meant as text).

A value that isn't a string makes its condition invalid, at run time as
in `check` (D3). A role name is a lower-case ASCII letter, then
lower-case letters, digits and `_`, as schema 1 names roles. A variable
name is an ASCII letter or `_`, then ASCII letters, digits, `_` and `-`
(an instance's key, such as `sonarr-4k_paths_location`), at most 255
bytes; it is compared with `localhost.yml`'s keys exactly as written.

What Ansible's loader refuses fails the whole file, as it fails
Saltbox's own load of the file (D31, D33), wherever it is: a plain `<<`
or `=` value, or one under `!`, `!unsafe` or `!vault` in any style
(YAML 1.1's merge and value tags, which its constructor doesn't
construct), is `ANN-F001`; a node its constructor refuses is `ANN-F004`:
a tagged value that doesn't fit its tag (`role: !!int abc`), a plain
value whose YAML 1.1 type can't be built (`role: 2027-02-30`, an
impossible date; `role: 0b_`), `!vault` on a value that isn't a string,
a merge key's value that isn't a mapping or a list of them, an `!!omap`
item that isn't a mapping of one key. cli-core's YAML pre-pass refuses
them all, for every config file sb reads, but for the few kept
differences docs/platform-notes/yaml-acceptance.md lists (`!!int "٣"`,
`!!str {=: 1}`, a misfit tag on an anchored merge value an alias
reuses). At run time a file that
doesn't load is warned about and none of its entries is shown, so such
a condition no longer just hides its entry. A quoted, untagged `"<<"`
or `"="` is a string.

An alias inside its own anchor (`x: &a [*a]`) fails the file too
(`ANN-F001`), wherever it is (D35). Ansible's loader builds a structure
that holds itself there and saphyr reads a bad value, but the file is
sb's alone. As a mapping key it is a collection key, which the pre-pass
refuses for every config file, as Ansible's loader does.

### The file's version

A file names the version of the `conditions` contract it follows with a
top-level `schema:` beside `announcements:` (D21). A file without it
follows version 1, and sb supports version 1.

- `check`: an unsupported number is an error, and so is a `schema:`
  that isn't a number. It is one problem for the file, whether or not
  the file has entries (D28); the entries' own rules still apply.
- At run time: in a file with an unsupported number, every entry's
  conditions are unknown, so each entry is shown, with one run-log record
  (D22).
- sb-go, and sb's 1.0 release candidates, ignore the key.

### Paths and patterns

- **A path** is absolute, with no empty, `.` or `..` component (so no
  `//` and no trailing `/`; `/` alone is invalid). Its first component
  may be a placeholder.
- **A pattern** is a path where every component after the placeholder (if
  any) is a `regex` pattern matched against a whole entry name, as if
  written `^(?:…)$`:
  - names are compared as bytes, case-sensitively;
  - `/` separates components and can't appear inside one;
  - a component with no metacharacters (one regex-syntax parses to its
    own text, so `-`, `#`, `&` and `~` outside a class count as plain;
    an escape such as `\.` does not) is joined to the path as it is,
    and any other component reads its parent directory with `read_dir`.
- **Placeholders** must be a whole component, and only the first one:
  - `{appdata}` is `server_appdata_path` from the config files or
    `localhost.yml`, or `/opt` when it isn't set. A value sb can't read exactly is unknown, not
    `/opt`: a template outside the subset, a duplicate key, or a
    non-string. This differs from cli-core's appdata reader, which falls
    back to `/opt`;
  - `{role:<name>}` is the resolved `_paths_location` of each configured
    instance of role `<name>`. A path that uses it expands to one path
    per instance, and the condition holds if any of them does.

  A placeholder is `{word}` or `{word:…}` with a word of lower-case
  letters and `_`, and no `}` after the colon (`\{[a-z_]+(?::[^}]*)?\}`).
  Text of that shape anywhere but as the whole first
  component (`/srv/{appdata}-old`, `{appdata}/{role:x}.bak`) is invalid,
  in a path as in a pattern. Other braces are text in a path and regex
  syntax in a pattern (`a{2,3}`, `{Appdata}`), so the two readings never
  collide.

### Examples

```yaml
announcements:
  # A role removed: anyone running either binhex role, any instance name,
  # any appdata path. Both roles' metadata is kept in roles_retired/.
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
sb-go still reads the legacy keys and ignores `conditions`, so migrated
entries are shown to every sb-go user. `check` reports each legacy key
as an error (D13), so a checked file carries none.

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
- **`variable`:** sb reads `inventories/host_vars/localhost.yml` once
  per run, as the resolver reads it (Inputs, below), but without the
  `all.yml` guard, which concerns only the appdata path:
  - the name is a top-level key, with any value (null, empty and values
    sb can't use included): holds;
  - no such key, or no file: fails;
  - a file sb can't read exactly (an I/O error, YAML Ansible's loader
    refuses, a duplicate key, a root that isn't a mapping), or a
    top-level merge key or key sb can't read as a string, either of
    which may set the name: unknown.
  A plain key YAML 1.1 reads as another type (`yes:`) isn't a string key
  to Ansible, so it sets no variable of that name. Only Ansible's
  inventory is read: Saltbox's config files, group variables and `-e`
  are not.
- **Invalid conditions:**
  - which ones: a malformed structure, an unknown kind, a pattern that
    doesn't compile, an unknown placeholder, a placeholder in the wrong
    place, a variable name that isn't one, or a limit exceeded;
  - the effect: the entry is hidden, and the run log warns with the
    entry's date, title and problem (decision D3);
  - the rest of the file loads as before. A malformed `conditions` is
    not a file-level parse issue; what the YAML entry itself refuses
    (ADR-022: a duplicate key, Ansible's loader errors) still fails the
    file, as everywhere else in it.
- **Limits:**
  - 10,000 directory entries read per pattern condition, and 100,000 per
    run across all of them; past either, a pattern with no match is
    unknown, and the walk opens no further directory;
  - a value at most 4,096 bytes long, and each component at most 255
    (Linux's `PATH_MAX` and `NAME_MAX`: nothing longer can exist); a
    longer one is invalid;
  - each regex component compiles to at most 64 KiB (regex's
    `size_limit`), and its syntax nests at most 200 deep, as
    regex-syntax's `nest_limit` counts it: each group, bracketed class
    and repetition operator adds a level, so within a 255-byte component
    a run of repetitions reaches it (`a` and 200 `*` is at the limit); a
    larger or deeper one is invalid. sb checks this when it reads the
    file and compiles a component again only when a walk reaches it;
  - nesting depth 4: a condition in `conditions` is at depth 1, and each
    `any`, `all` or `not` puts its members one deeper;
  - 32 conditions per entry, each `any`, `all` and `not` counted as well
    as its members. *Amended 2026-12-15:* the count is taken before the
    conditions are decoded, so an entry past it is refused for that
    (`ANN-C007`) whatever else is wrong in it, and none of its patterns
    is compiled; nothing nested deeper than 4 is counted.
- **Where it applies:** every place the legacy keys apply today:
  - `update`'s new entries and its migration prompt;
  - `sb announcements`;
  - `sb announcements preview`.
- **Run log:** an `announcement conditions` record per decided entry,
  with `repo`, `date`, `title`, the result, and the deciding condition
  (its kind, value and resolved path). Inventory values other than
  resolved paths are never logged: for `variable`, the record names the
  variable and its answer, never what `localhost.yml` sets it to.
- **`sb announcements preview`:** after each listed entry's heading, one
  line with the result and the deciding condition (its kind, value, own
  answer and the path it checked), so an author can see why it applies on
  a test server. An entry without `conditions` has no such line.

## The role resolver

This is a Saltbox domain module in sb-config (decision D5). For a role
name, it answers:
- its configured instances;
- each instance's `_paths_location`;
- `server_appdata_path`.

Each answer is a value or **unknown**. The resolver never guesses: input
it can't evaluate exactly is unknown.

### Inputs

- **`localhost.yml` and Saltbox's config files, read once per run**
  through ADR-022's pre-pass, so sb accepts what Ansible accepts; the
  config files as cli-core reads them elsewhere, at most 1 MiB each.
  - Duplicate keys make the whole inventory, or every config file,
    unknown. validate-config
    already reports them as an error.
  - Values are read as Ansible's YAML 1.1 reads them. A plain scalar that
    YAML 1.1 reads as anything but a string (`yes`, `no`, `on`, `off`,
    `~`, numbers including `0755` and `1_000`, timestamps) makes that
    value unknown.
- **Role metadata, read lazily:** `roles/<role>/meta/saltbox_role.yml`
  for the named roles, and for the roles a `shared_with` names.
  - For a Saltbox entry, from Saltbox's `roles/`, then
    `resources/roles/` (its `ansible.cfg`'s `roles_path`).
  - For a Sandbox entry, from Sandbox's `roles/`, then Saltbox's; the
    first file found wins, as in Ansible's role search.
  - **A removed role** (D23): when a repository removes a role, its
    metadata file moves unchanged to `roles_retired/<role>.yml` at that
    repository's root, with a top-level `retired:` date added. The
    resolver falls back to it, in the same repository order, when no
    `roles/` holds the role. Users' `localhost.yml` keeps their instances
    and overrides after a removal, so a removed role resolves as it did.
    Ansible never reads these files.
  - sb reads `schema:` first and supports version 1. Another version, a
    malformed file (an unknown field such as `sidecars`, an unquoted
    value, a placeholder outside the grammar or out of place, a `paths`
    that has neither both `folder` and `location` nor `shared_with`
    alone) or a
    missing file makes that role unknown, with one run-log record per
    role.
  - sb implements schema 1 in its own types and never reads the JSON
    Schema file (D15).

### Rules

These are what Saltbox does, as schema 1's semantics page and
`role_var.py` define it.

- **Precedence**, highest first:
  1. the instance loop's task vars: `<role>_name` set to the instance;
  2. Saltbox's config files, merged as the `saltbox_config` vars plugin
     merges them: `accounts`, `settings`, `adv_settings`,
     `backup_config`, `providers`, `hetzner_vlan`, each the user's
     `<name>.yml` if it is a file, else the shipped
     `defaults/<name>.yml.default`, a later file's top-level key
     replacing an earlier one's;
  3. `localhost.yml`;
  4. `server_appdata_path`'s default (`/opt`);
  5. the metadata.

  Any other name from `group_vars/all.yml` is unknown, and so is a name
  Jinja or Ansible defines (`true`, `none`, `omit`, `hostvars`,
  `ansible_*` and the rest). A `server_root_path` the user sets moves
  `server_appdata_path`'s default, so that default is then unknown. A
  config file sb can't read (not YAML Ansible accepts, a list of
  mappings, a merge key) makes every answer unknown.
- **Instances:**
  - `multi`: `<role>_instances` from the config files or
    `localhost.yml` (as every name below), a list of non-empty
    strings, else the metadata's list. Each name must be one Docker
    accepts for a container (`[a-zA-Z0-9][a-zA-Z0-9_.-]+`), as Saltbox
    names each instance's container after it; any other is unknown, so
    no `/` or `..` reaches a path. A plain string or anything else is
    unknown. A `<role>_name` set by the user is ignored, as Ansible
    ignores it.
  - `single`: `<role>_name` (a name Docker accepts), else the
    metadata's name.
- **Location of an instance `I`:** the first non-null of
  `I_paths_location` and its dash-to-underscore form, then
  `<role>_role_paths_location` (`role_var`'s key order). That last key
  is the user's when set, a null making `role_var` fail (unknown), and
  otherwise the metadata's `location` template, where:
  - `{appdata}` is `server_appdata_path`;
  - `{folder}` is the user's `<role>_role_paths_folder`, else the
    metadata's `folder` template;
  - `{name}` is `I`.

  A per-instance `I_paths_folder` is ignored, as `role_var` ignores it
  (validate-config warns about it, below). A location that isn't an
  absolute path, or has a `..`, a control character or an invisible or
  direction mark, is unknown, and its reason doesn't quote it.
- **`shared_with: O`:** the role's location is role `O`'s location for
  `O`'s single name.
- **Values users write** (D9, D12, D26): literal text, or text with
  `{{ … }}` blocks that each hold a variable name: `server_appdata_path`,
  `<role>_name` (bound to the instance), `<role>_role_paths_folder`, or
  another key of the config files or `localhost.yml`. The config files'
  values are templates too, as the plugin loads them.
  - A name may be followed by keys into its mappings, as Jinja finds a
    dict's keys: `user.name`, `user['name']` or `user["name"]`, with
    whitespace between tokens. A missing key is unknown, as Ansible
    fails on it. A dotted key Jinja reads as an attribute of Ansible's
    mapping instead (`items`, `get` and the other dict methods, or any
    `_`-prefixed name) is unknown, and so are indexes (`list.0`,
    `list[0]`) and a subscript with a backslash. So is a subscript key
    with a control character or an invisible or direction mark, or longer
    than 255 bytes: reasons quote keys. A reference may reach any key,
    `accounts.yml`'s included; the path it builds is a resolved path like
    any other.
  - A template that is exactly one block keeps the value's type.
    Otherwise the parts must be strings, and they are joined.
  - Lookups, filters, tests, operators, calls, `{%`, `{#`, whitespace
    control, YAML tags and cycles are unknown.
  - **Limits:** references nest at most 32 deep, one answer follows at
    most 1,000 of them, a value it reads or builds is at most 4,096 bytes
    long (a path's limit), and mappings are kept 16 deep, the file's root
    the first; past any of them the answer is unknown.
  - Keys are read as Ansible's YAML 1.1 reads them: a plain key that
    types as anything but a string (`yes: v`, `1: v`) names nothing, as
    Ansible's key is then a bool or a number; a tagged key, or one sb
    can't read, makes every key its mapping doesn't name unknown.
  - A YAML 1.1 null is passed over where `role_var` passes it over (a
    per-instance location key); anywhere else it is unknown. A value
    tagged `!unsafe` is typed as a plain scalar, quoted or not, as
    Ansible's constructor types it; a string is then used as written,
    as Ansible never templates it.
- **Sidecars don't count** (F3): `role: postgres` means the standalone
  postgres role. An author who means a sidecar writes its folder, for
  example `folder: "{role:arcane}/postgres"`.
- **Which folder:** `{role:…}` and `role` use `_paths_location`, the
  folder mounted as `/config` (decision D2).

### Guards

- **The metadata itself** (above): a role whose file is missing,
  malformed or of an unsupported schema version is unknown.
- **`all.yml`'s `server_root_path` or `server_appdata_path` line**
  differs from the expected text: everything unknown.

Each tripped guard writes a run-log record naming it once per run.

The layout guards of the approved spec (`role_var.py`'s hash, the
instance loop, tasks setting paths, a `vars/` directory, the
`vars_plugins_enabled` line) are gone. saltbox-lint enforces the layout
in Saltbox's and Sandbox's CI, and the conformance corpus checks the
meaning on every change (D14).

### Cost

- No Ansible run.
- A budget of 50 ms on top of today's announcement step, for a file whose
  conditions name up to 10 roles. Slice 7 measures it on the fixtures.

## Renamed and ignored variables (validate-config)

An amendment to the config spec. validate-config's `localhost.yml` step
reads the metadata of every role in Saltbox's `roles/` and
`resources/roles/` (its `ansible.cfg`'s `roles_path`, as the resolver
reads them), and in Sandbox's `roles/` when the checkout exists (not
`roles_retired/`), and reports each top-level key of
`localhost.yml` that:

- **is an old name in a role's `renamed_from`: an error** (D13). The
  message names the new key:

  ```
  inventories/host_vars/localhost.yml:12:1: whisparr_paths_folder: renamed to whisparr_role_paths_folder (role whisparr)
  ```

  An old role-level key that is now an instance's own key, such as
  `whisparr_paths_location` for the instance `whisparr`, is a valid
  override: `renamed_from` doesn't list it, and sb reports nothing
  (D34). `sb update` runs validate-config after pulling
  (ops spec, `sb update` step 11), so a user meets the error on the
  update that brings the rename.
- **is `<instance>_paths_folder` for a configured instance of a `multi`
  role, as written or with `-` read as `_`: a warning** that Ansible
  ignores it, naming the `_paths_location` key in the same form as the
  key that works:

  ```
  inventories/host_vars/localhost.yml:14:1: sonarr-4k_paths_folder: Ansible ignores this key; use sonarr-4k_paths_location to move the instance 'sonarr-4k' (role sonarr)
  ```
- One finding per key: an old name is an issue even when it is also an
  instance's ignored folder key. Roles whose instances sb can't tell add
  no warnings, with a run-log record; their instances are resolved only
  when the file sets a `_paths_folder` key no old name covers.

Matching is by exact name only. A metadata file sb can't read adds no
names, and a run-log record says so. These are new differences from
sb-go, whose validate-config has no such check.

## `sb announcements resolve` (hidden)

A new hidden command, beside `preview` and `check` and with the same
root rule, for tools: Saltbox's and Sandbox's conformance corpus, and
sb's own CI (D18).

- **Arguments:** one or more role names; `--repo <saltbox|sandbox>`
  (default `saltbox`) says whose roles they are, as an entry of that
  repository would see them; `--json`.
- **Inputs:** the checkouts, `localhost.yml` and the config files
  exactly as the
  announcement gate reads them, so `SB_SALTBOX_DIR` and
  `SB_SANDBOX_DIR` point it at test trees. sudo's relaunch drops both
  variables, so CI runs sb as root, or as
  `sudo SB_SALTBOX_DIR=… SB_SANDBOX_DIR=… sb`.
- **Output:** with `--json`, one object per ADR-034:

  ```json
  {"schema":1,"appdata":"/srv/appdata","roles":[{"role":"sonarr","instances":[{"name":"sonarr","location":"/srv/appdata/sonarr"},{"name":"sonarr-4k","location":"/data/s4k"}]},{"role":"example","unknown":"no roles directory has role example"}]}
  ```

  An unknown answer carries its reason in place of the instances; an
  unknown location gives `"location": null` with a `reason`, and an
  unknown `appdata` `"appdata": null` with an `appdata_reason`. Without
  `--json`, an `appdata:` line, then a table with a row per instance and
  one per role whose instances are unknown; every value printed is
  escaped for a terminal (a role name is the caller's text).
- **Exit:** 0 when the answers were produced, unknown ones included; 1
  on a fatal error, with stdout empty: the Saltbox checkout, or for
  `--repo sandbox` the Sandbox one, isn't a directory.

## `sb announcements check`, added rules

Every rule names the entry and the condition's path within it (for
example `conditions[0].any[1]`). Each problem line ends with its code,
as Saltbox's contract `schema/announcements.v1.md` lists them, in
brackets (D29):

```text
  entry 2 (2027-01-11, "Old layout"): conditions[0].folder_match: `{appdata}/sonarr-uhd` has no metacharacters; use `folder` [ANN-C040]
```

A note and the closing count aren't problems and carry no code. The
codes are stable: a code keeps its meaning in every version of the
contract.

- **Version:** `schema:`, when present, is a supported number.
- **Structure:** a list; each item a mapping with exactly one known kind;
  `any` and `all` lists not empty; the nesting and count limits.
- **Paths:** absolute; no empty, `.` or `..` component; a placeholder
  only as a whole first component, and only a known one; within the
  length limits.
- **Patterns:** each component compiles, within the size and nesting
  limits. The reason is on one line, as
  sb-config words regex errors. A pattern with no metacharacters gets
  the hint "use `folder`" or "use `file`". The hint is a problem: it is
  counted, and `check` exits 1.
- **Roles:** each role a `role` or a `{role:…}` path names exists in
  the entry's repository's roles directories or `roles_retired/` (Saltbox's for
  Saltbox, Sandbox's or Saltbox's for Sandbox), and has a metadata file sb
  can read. If not, the message is "`role` 'example' has no metadata sb
  can read; the entry is shown to everyone running sb". This rule runs
  only when the file is a checkout's own.
- **Legacy keys:** each `required_folder` or `required_file` is an error:
  "read only by sb-go; use `conditions`" (D13).
- **Entry keys:** an entry's keys are `date`, `title`, `message`,
  `migration` and `conditions`, and the legacy keys above. Any other key
  is an error naming it, once, in the file's order (D30): "`condition`
  isn't an entry key; the keys are date, title, message, migration and
  conditions". At run time sb ignores it, as sb-go does. A merge key
  (`<<`, plain or tagged `!`) is unsupported in announcements files
  (D32): sb doesn't merge it, and the error says so ("merge keys (`<<`)
  aren't supported in announcements files"); a quoted `"<<"` is an
  ordinary key, with the message above. The keys of `migration` and the file's
  top-level keys aren't checked.

Each rule's code:

| Rule | Code |
|---|---|
| The file doesn't load: YAML Ansible's loader refuses, a tag it has no constructor for (a `<<` or `=` value included), or an alias inside its own anchor | `ANN-F001` |
| The file doesn't load: a duplicate key | `ANN-F002` |
| The file doesn't load: its root isn't a mapping | `ANN-F003` |
| The file doesn't load: a field of the wrong type, or a node Ansible's constructor refuses (a tagged or plain value its type can't build, `!vault` on a non-string, a bad merge value or `!!omap` item) | `ANN-F004` |
| The file can't be read | `ANN-F005` |
| Version: an unsupported number; not a number | `ANN-F010`; `ANN-F011` |
| A missing field (ops spec); a date that isn't one; the same date and title as an earlier entry | `ANN-E001`; `ANN-E002`; `ANN-E003` |
| Entry keys | `ANN-E004` |
| Legacy keys | `ANN-E010` |
| The message's HTML; its undefined reference link (ops spec) | `ANN-E020`; `ANN-E021` |
| A required migration without a tag; a tag the repository lacks (ops spec) | `ANN-E030`; `ANN-E031` |
| Structure: not a list; a condition not a mapping; no kind or several; an unknown kind; empty; too deep; too many | `ANN-C001` to `ANN-C007`, in that order |
| A value that isn't a string | `ANN-C010` |
| Paths: not absolute; an empty component; a `.` or `..` component; an unknown placeholder; a misplaced placeholder; a role name (a `role` value, or in `{role:…}`) that isn't one; too long; a component too long | `ANN-C020` to `ANN-C027`, in that order |
| Patterns: doesn't compile; past the size limit; past the nesting limit | `ANN-C030`; `ANN-C031`; `ANN-C032` |
| The "use `folder`" or "use `file`" hint | `ANN-C040` |
| Roles | `ANN-C050` |
| A `variable` value that isn't a variable name (a character outside the set, or longer than 255 bytes) | `ANN-C060` |

## Differences from sb-go

New entries for the ops spec's list:

- **`conditions`:** sb-go ignores the key and shows the entry to
  everyone.
- **`required_folder` and `required_file`:** sb ignores them; sb-go
  still gates on them.
- **`sb announcements preview`'s condition lines:** new.
- **validate-config's renamed and ignored variables:** new; sb-go has no
  such check.

## Tech Stack

- `regex` and `regex-syntax`: both already in the dependency tree,
  through sb-config. sb-ops adds them to its manifest.
- `std::fs` for paths and the pattern walk.
- saphyr and ADR-022's pre-pass for YAML, for `localhost.yml`, the
  config files and the metadata files.
- No template library: the subset users write is small enough to evaluate
  by hand (D12).
- No new process runs.

## Commands

```
scripts/check.sh fast          # after each edit
scripts/check.sh task          # before handing work back
scripts/check.sh full          # before each commit
cargo test -p sb-ops announcements
cargo test -p sb-config roles
cargo test -p sb --test announcements
cargo test -p sb --test validate_config
```

Heavy runs go in the resource-capped scope CLAUDE.md prescribes. A run of
the `sb` binary as root needs `SB_LOG_DIR`.

## Project Structure

| Path | What |
|---|---|
| `crates/ops/src/announcements/conditions.rs` (+ `conditions/tests.rs`) | the `conditions` type, its parser, the three-valued evaluator, the pattern walk |
| `crates/ops/src/announcements.rs` | `Announcement` gains `conditions`; `applies` takes a context (the resolver, built once per run) |
| `crates/ops/src/announcements/check.rs` (+ tests) | the added rules |
| `crates/config/src/roles/metadata.rs` (+ tests) | schema 1's types and strict reader |
| `crates/config/src/roles.rs` (+ `roles/tests.rs`) | the resolver and its guards |
| `crates/config/src/` (validate-config's `localhost.yml` step) | the renamed and ignored variables |
| `crates/ops/src/announcements/resolve.rs` (+ tests) | the hidden `resolve` command |
| `.github/workflows/` (a new conformance workflow) | Saltbox's corpora against sb on every change (D19) |
| `crates/sb/tests/announcements.rs`, `crates/sb/tests/validate_config.rs` | end-to-end cases |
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
- **The metadata reader:** invented metadata files for every field,
  placeholder and invalid shape, and an unsupported version.
- **The resolver:** invented metadata and inventories in temporary
  directories, for each rule above, with expected values derived from
  schema 1's semantics page. Agreement with Ansible is the conformance
  corpus's job (D14), not a captured oracle in sb.
- **validate-config:** each rename, each warning, and a metadata file sb
  can't read.
- **Guards:** each one tripped on invented files.
- **`check`:** one test per rule, asserting the exact text, the
  condition path and the code.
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
  - adding any dependency;
  - changing the limits;
  - any change to Saltbox, Sandbox, the docs repository or their CI;
  - folding this spec into the ops and config specs.
- **Never:**
  - log inventory or config-file values other than resolved paths and
    instance names (container names, which the paths and the keys
    `<instance>_paths_location` hold anyway), or quote any other value
    in the resolver's reasons, which are logged (the files hold
    secrets); a reason names keys only;
  - give `required_folder` or `required_file` a new meaning or type;
  - commit host data in fixtures.

## Success Criteria

1. Every kind, combinator and placeholder behaves as the tables above
   say, shown by unit tests.
2. The resolver gives schema 1's documented result for every rule, on
   invented metadata and inventories, and unknown for every input outside
   them.
3. Each guard, tripped, turns the right scope unknown, and the run log
   names it.
4. The binhex example applies on a server with an instance named
   `qbit-private` under `server_appdata_path: /srv/appdata` (invented),
   and nowhere without one, end to end.
5. `check` reports every invalid shape listed here, with the condition
   path.
6. The announcement step's added time stays within the 50 ms budget on
   the fixtures.
7. An entry with only legacy keys is shown, and `check` reports its
   legacy keys as errors. Every other existing announcement test passes
   unchanged.
8. validate-config reports every renamed key as an error and each ignored
   instance folder key as a warning, with the messages above.
9. sb's resolver gives the same instances and locations as Ansible on
   the conformance corpus (D14), and `check` gives the expected outcome
   for every entry of the `conditions` corpus, both in sb's CI (D19).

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

Amendment 1, the maintainer's decisions of 2026-12-08 on the role
metadata design:

| # | Question | Decision |
|---|---|---|
| D11 | The resolver's input | Each role's `meta/saltbox_role.yml` (schema 1), not its defaults. Variable names keep `role_var`'s scheme; only irregular names are renamed |
| D12 | Templates (supersedes D4) | No library: users' values are literal text or bare variable references (D9) |
| D13 | The legacy keys in `check`; renamed variables | Both are errors |
| D14 | Verification (supersedes D6 and slice 11) | A conformance corpus in Saltbox's and Sandbox's CI on every change; no daily drift job. In CI the Sandbox checkout isn't at `<server_appdata_path>/sandbox`, so `SB_SANDBOX_DIR` moves it, as `SB_SALTBOX_DIR` moves the Saltbox root |
| D15 | How sb gets the schema | sb implements schema 1 in code; published versions are frozen files in Saltbox, never copied |
| D16 | Sidecar folders now set through `role_var` | Accepted; validate-config warns when a user has one set that now moves the sidecar's data, naming the location key that keeps it. *Superseded by D34:* schema 1 has no sidecars, so a sidecar's keys stay in its role's defaults, as before the metadata |
| D17 | Where the `conditions` contract for linters lives | In Saltbox's `schema/`, as frozen versioned files with their corpus, beside the role schema; read from the tree, never copied |
| D18 | How the conformance corpus asks sb | `sb announcements resolve --json` (hidden) |
| D19 | sb's own CI | Runs Saltbox's role conformance corpus and the `conditions` corpus from a Saltbox checkout on every sb change |
| D20 | How long D16's warning stays | Through 1.0.x. *Superseded by D34,* with D16 |
| D21 | How a file names its contract version | A top-level `schema:`; missing means 1 |
| D22 | A file with an unsupported version, at run time | Its entries' conditions are unknown, so the entries are shown |
| D23 | A removed role's metadata | Kept unchanged in `roles_retired/<role>.yml` with a `retired:` date; the resolver falls back to it |

Amendment 2, the maintainer's decisions of 2026-12-09 on the resolver:

| # | Question | Decision |
|---|---|---|
| D24 | Saltbox's config files | Read at Ansible's precedence, above `localhost.yml`, as their values feed paths; a value sb can't read is never quoted in a reason |
| D25 | The evaluation limits | References nest at most 32 deep, an answer follows at most 1,000, a value is at most 4,096 bytes |
| D26 | References into mappings (`{{ user.name }}`, which Saltbox's home and rclone paths use) | Resolved as Jinja resolves a dict's keys; what Jinja would read as an attribute, a method or an index is unknown |

Amendment 3, the maintainer's decisions of 2026-12-10 on `check`:

| # | Question | Decision |
|---|---|---|
| D27 | How a condition's value is typed | As YAML 1.1 (Ansible's loader): a plain scalar YAML 1.1 reads as anything but a string is not a string; quoted and tagged values as before, so `role: !unsafe yes` stays a string though ansible-core 2.22.0 resolves it to `True` |
| D28 | An unsupported `schema:` in a file with no entries | Reported: the version is the file's problem, whatever its entries |
| D29 | Problem codes | Each problem line `check` prints ends with its code from Saltbox's contract |
| D30 | An entry key the contract doesn't define | A `check` problem (`ANN-E004`); ignored at run time |
| D31 | A plain `<<` or `=` value, and a tagged value that doesn't fit its tag | As Ansible's loader: the file fails (`ANN-F001`, `ANN-F004`), in sb-config's loader for every config file |
| D32 | A merge key in an announcements file | Unsupported, and `check` says so (`ANN-E004`); a quoted `"<<"` key is an ordinary unknown key |
| D33 | What else Ansible's loader refuses: an impossible plain date or timestamp, `!vault` on a non-string, a merge of a non-mapping, a bad `!!omap` or `!!pairs` item, plain `0b_` and `0x_`, a `=` or `<<` under `!`, `!unsafe` or `!vault` in any style | Refused too, as Ansible's loader refuses them (`ANN-F001` for `=` and `<<`, `ANN-F004` for the rest), but for the kept differences the YAML platform note lists |

Amendment 4, the maintainer's decisions of 2026-12-10 on the final role
metadata format:

| # | Question | Decision |
|---|---|---|
| D34 | Schema 1 as Saltbox publishes it (supersedes D16 and D20) | Schema 1 kept, trimmed: `schema`; `instances` (`single` or `multi`); `paths` with both `folder` and `location`, or `shared_with` alone; `renamed_from` with `{name}` entries only (no `instance:`); `retired`. The placeholders are `{appdata}`, `{name}` and `{folder}`, only in a role's paths, and a location starts with `{appdata}/`. Sidecars, their fields and the `{parent.*}` placeholders are dropped, so validate-config's sidecar warning goes. Instance names users set keep Docker's rule; the metadata's own names follow schema 1's pattern. *Amended 2026-12-11: Saltbox's schema 1 adopted Docker's rule for the metadata's names, `^[A-Za-z0-9][A-Za-z0-9_.-]+$`, two characters at least, so both follow the one rule.* A metadata error fails Saltbox's whole run. An old role-level key that is now an instance's own key is a valid override, with no warning or error |
| D35 | An alias inside its own anchor in an announcements file | Refused, `ANN-F001`, wherever it is: the file is sb's alone (the maintainer, 2026-12-12) |
| D36 | What defines an announcements file's YAML rules (the yardstick of D27, D31 and D33) | sb's own rules, fixed for contract version 1, as the contract lists them: drawn from ansible-core 2.22.0's loader, which Saltbox's and Sandbox's CI apply to their own files through ansible-lint, with libyaml 0.2.5 as the syntax. A later ansible-core changes them only by a new decision. A condition's value stays typed as YAML 1.1 (D27) (the maintainer, 2026-12-12) |

Amendment 5, the maintainer's decision of 2026-12-12, in contract
version 1 before any release reads it:

| # | Question | Decision |
|---|---|---|
| D37 | An entry for users whose inventory sets a variable, such as an old per-instance key whose meaning changed | A `variable` condition: holds when `localhost.yml` sets the name at its top level, with any value; fails when it doesn't or there is no file; unknown when sb can't read the file exactly. Only `localhost.yml`, the name matched exactly as written, no value match. A name that isn't one is `ANN-C060`; a name no role knows isn't reported. The file stays `schema: 1` |

D7 (whisparr) is superseded too: whisparr gets metadata like any role;
its `whisparr_paths_folder` is renamed, and `whisparr_paths_location` is
the own key of the instance named whisparr (D34). D8 holds: everything here lands before
1.0.0 final.

## Known limits

- **Configured isn't deployed.** `role` checks that the resolved folder
  exists, so a role that was never installed, or was removed by hand,
  answers correctly. Folders left behind by a removed role still count.
- **Unsupported overrides aren't detected:** values outside
  `localhost.yml` and the config files, and `-e`.
- **Roles without metadata sb can read** (none before Saltbox's
  migration, or a newer schema version) are unknown, so their entries are
  shown, until Saltbox migrates or an sb release supports the version.
- **sb 1.0.0 must reach users before Saltbox's renames land,** so that
  validate-config reports them. sb updates itself before it pulls
  Saltbox.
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
- **config:** the `roles` module (the metadata reader, the resolver, its
  guards), the YAML 1.1 decline rule for the values it reads, and
  validate-config's renamed and ignored variables, with their entries in
  "Differences from sb-go".
- **capability map:** config's row gains "Saltbox role resolution".

## Suggested slices for the plan

The static conditions land first and could ship on their own; 1.0.0
waits for all of it (D8). Sizes are by the planning skill's table.

1. **Docs (XS):** the platform note on Saltbox's role-path resolution,
   and the amendments applied after approval.
2. **`conditions` parsing (S):** the type, the parser, invalid shapes
   hiding the entry with a warning.
   - **2a. Retire the legacy keys (S):** the ADR (D1); sb stops reading
     `required_folder` and `required_file`; `check`'s error (D13); the
     difference from sb-go and the MIGRATING entry. Tests that pinned the
     old gate are replaced only with the floor guard's approval (ADR-029).
3. **Static evaluator (S):** the three-valued logic, `folder`, `file`,
   `any`, `all`, `not`, wired into `applies` with a per-run context; the
   run log record.
4. **Patterns and `{appdata}` (S):** the per-component walk with its cap;
   `{appdata}` read strictly (a plain absolute value, `/opt` when unset,
   anything else unknown), with templates left to slice 6's resolver;
   `check`'s static rules.
   - **Checkpoint A:** the static conditions are end to end.
5. **Metadata reader (S):** schema 1's types, the strict reader, the
   version rule, the lookup order across Sandbox and Saltbox; tests on
   invented files.
6. **Resolver (M):** `localhost.yml` under the YAML 1.1 rule, instances,
   locations, `shared_with`, users' values, the `all.yml` guard; tests on
   invented metadata and inventories. It splits in two if it touches more
   than five files.
7. **`role` and `{role:…}` (S):** the evaluator's tie-in, `check`'s role
   rule, `preview`'s condition line, end-to-end tests, the cost
   measurement, CHANGELOG.
8. **Renamed and ignored variables (S):** validate-config's errors and
   warnings, the config spec's amendment, the differences from sb-go,
   end-to-end tests.
   - **Checkpoint B:** the full gate, the reviews, the success criteria
     except 9.
9. **Contract for linters (S):** the `conditions` schema as a versioned
   file (structure, kinds, limits, placeholder names, pattern dialect)
   with a corpus of valid and invalid entries and their expected
   outcomes, drafted for Saltbox's `schema/` (D17) and kept outside the
   repository until Saltbox takes it. sb's unit tests use invented
   entries.
10. **`resolve` and conformance in CI (S):** the hidden `resolve`
    command (D18); a workflow in sb's CI that checks out Saltbox,
    installs its pinned ansible-core, and runs both corpora against sb
    (D19). Writing the workflow is local work; pushing it needs the
    maintainer's authorization.
    - **Checkpoint C:** success criterion 9, then the 1.0.0 release,
      before Saltbox's migration change.

**Upstream work, outside sb-rust.** Each item needs its own
authorization:
- Saltbox publishes schema 1, its semantics page and the conformance
  corpus with its CI job, and the `conditions` contract and corpus
  (D17); schema 1 allows `retired:` in `roles_retired/` files only, and
  removing a role moves its metadata there (D23); then the migration changes in Saltbox and
  Sandbox, and Sandbox's Saltbox checkout in CI;
- saltbox-lint's metadata, layout and mount rules, and its rules for the
  `conditions` schema (from the contract). Saltbox's and Sandbox's CI
  already run saltbox-lint;
- an authors' page in the docs repository;
- optionally, `sb announcements check` as a step in Saltbox's CI, where
  `sb gha` already installs sb.
