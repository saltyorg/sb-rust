# Spec: `config` — `sb validate-config` (approved 2026-11-03)

Module of the approved capability map (`config`). The first vertical slice
is `sb version` → `sb docker ps` (done) → `sb validate-config`, built as
`cli-core` → `term-ui` → `docker` + `config`. This spec covers the
module's validation half and builds `sb validate-config`; the facts half
(line-preserving writer, locking, drift detection) and `sb update`'s call
into validation come with their own plans.

**Also in this module, the one Saltbox-user lookup** (the python-env and
ops specs point here): `user::saltbox_user(root: &Path) ->
Result<String, UserError>` (as built in M12: validate-config's
`Settings` carries its HTTP client and service URLs, which this lookup
doesn't need): `user.name` from `<saltbox root>/accounts.yml`, read as
sb-go's `GetSaltboxUser` reads it (host/system.go:69-92): the file
through cli-core's `read_small` and sb-config's YAML entry (ADR-022),
no schema validation, so an unrelated issue elsewhere in the file
doesn't stop `update`. sb-go's texts: `failed to read accounts.yml:
<cause>`, `failed to unmarshal accounts.yml: <cause>`, `user section
not found in accounts.yml`, `user.name not found in accounts.yml`.
Callers add their own wrapping (`error getting saltbox user: <cause>`
in python-env's commands, `get Saltbox user: <cause>` in setup). Its
users: ops (`update`, `branch`, `branch-sandbox`, `setup`), which
passes the name to repo's `fetch_and_reset` as `owner`, and
python-env's commands. *Amended 2026-11-13 by the repo spec (with the
python-env and ops specs).*

## Assumptions

1. **sb-go's command, with the map's decisions.** The files, schema
   rules, validators, network checks and step labels are sb-go's
   (except localhost.yml's label, under Steps)
   (`cmd/validateConfig.go`, `saltbox/`). The capability map's `config`
   row and proto-yaml's verdict ("adopt with changes") change four things:
   every issue is collected and reported with its position (sb-go stops
   at the first schema error, which has no position, and which one comes
   first can change between runs because it walks a Go map); schemas load
   strictly (an unknown schema key, rule type or validator is an error
   instead of being ignored); motd's `pattern` and `additionalProperties`
   are enforced (sb-go ignores them); the output is term-ui's runner.
2. **Saltbox owns the schemas.** They are read at run time from the
   Saltbox checkout (`<saltbox>/schema/*.schema.yml`), as sb-go does;
   nothing is embedded.
3. **It is the first runner command.** term-ui's criteria carried here by
   docker decision 1 are met by it: the failure block and Ctrl-C endings
   and restore in sb's own commands.
4. **It needs root,** as every sb command but `version` and completion
   (cli-core decision 3).
5. **The two network checks stay.** With credentials set, sb-go checks the
   Cloudflare token and the Docker Hub login on every run; so does sb,
   through one `reqwest` client (the stack table's choice over a
   Cloudflare crate).

## Objective

`sb validate-config` tells a Saltbox user, before a run of Saltbox's
playbooks, everything that is wrong with their configuration at once, each
issue with its file, line, column and key path, so they can fix it in one
pass; and confirms that their Cloudflare and Docker Hub credentials work.

### Behaviour

- **Arguments:** none (sb-go: `cobra.NoArgs`); help texts sb-go's
  ("Validate Saltbox configuration files"). One flag, the new `--json`
  (below). No `--verbose/-v` (decision 1).
- **The Saltbox root** is `/srv/git/saltbox`, or `SB_SALTBOX_DIR` when set
  and not empty (tests and debugging, as `SB_CONFIG`; sudo's relaunch
  drops it). It moves cli-core's inventory path too (read at startup for
  the theme), so there is one root.
- **Files**, in sb-go's order:

  | File | Schema | Missing |
  |---|---|---|
  | accounts.yml | schema/accounts.schema.yml | Saltbox's default copied in, else error |
  | adv_settings.yml | schema/adv_settings.schema.yml | Saltbox's default copied in, else error |
  | backup_config.yml | schema/backup_config.schema.yml | Saltbox's default copied in, else error |
  | hetzner_vlan.yml | schema/hetzner_vlan.schema.yml | Saltbox's default copied in, else error |
  | providers.yml | schema/providers.schema.yml, duplicate keys only where the Saltbox checkout has none | Saltbox's default copied in, else error |
  | settings.yml | schema/settings.schema.yml | Saltbox's default copied in, else error |
  | motd.yml | schema/motd.schema.yml | skipped, logged |
  | inventories/host_vars/localhost.yml | none: duplicate keys, then renamed and ignored variables (decision 13) | skipped, logged |

  A missing required file is that file's issue (`required config file not
  found: <path>`); a missing schema for a present file is its issue too
  (`schema file not found: <path>`). Files and schemas are read up to
  1 MiB each (cli-core's cap for config it reads): a larger one is an
  issue. localhost.yml has no cap: cli-core reads it whole
  (`read_inventory`; hardening decision 41), and only its nesting depth
  is limited, below. *Amended by hardening Task 61.*
- **providers.yml** (the maintainer, 2026-11-20; decision 10) holds the
  DNS providers' credentials Traefik's DNS challenge reads (Saltbox's
  roles/traefik/defaults/main.yml, `traefik_dns_provider_<provider>`,
  for the provider adv_settings.yml's `traefik.provider` names). It is
  checked against `schema/providers.schema.yml`, which Saltbox owns
  (assumption 2) and ships from its `develop` branch since 5cd8b0a84
  (2026-12-01), pinned as a test fixture
  (`tests/fixtures/saltbox-schemas/`). **Where the host's Saltbox
  checkout has no such schema** (master, and develop before
  5cd8b0a84), the file gets the check
  localhost.yml gets (the pre-pass, the parse, duplicate keys) and an
  info notice under its step, `schema/providers.schema.yml not found;
  checked for duplicate keys only`, with no issue, so validate-config
  passes on hosts without it. This is an exception to the rule above
  for this one file (`File::schema_optional`); a missing schema of any
  other file stays its issue. A schema that is there but can't be read
  or loaded is an issue, as for every file.
- **A missing file Saltbox ships a default for** (the maintainer,
  2026-11-20; decision 10 for hetzner_vlan.yml and providers.yml,
  decision 11 for all six: accounts.yml, adv_settings.yml,
  backup_config.yml, hetzner_vlan.yml, providers.yml and settings.yml)
  is copied in from Saltbox's default, `<root>/defaults/<file>.default`,
  then checked as any file. Saltbox's playbook reads the default in its
  place (saltbox.yml's `vars_files`); sb makes the file the user edits.
  A copied placeholder fails as one typed in would: Saltbox's
  accounts.yml default gives `user.domain` and `user.email`'s `must not
  equal its configured default value`, two of the placeholders to
  replace (Saltbox's schema doesn't catch its default's password,
  `password12345678`: its `not_equals` names `password1234`, as `sb
  setup`'s copy has it too). The other five defaults pass as they
  ship. The copy:
  - is purely for a file that doesn't exist (the maintainer's rule):
    only when nothing is at the path (`lstat`: a link, even a broken
    one, is left alone and the file's check reports it), and never
    over an existing file, whatever it holds (invalid, empty, not
    YAML): that file is checked as it is;
  - is the default's bytes, read up to 1 MiB through a handle opened
    without following a link or crossing a mount point (cli-core's
    rule for what root reads in the checkout) and checked to be a
    regular file with no other hard link (as `sb config`'s restore
    and motd.yml's migration check); written
    through the Saltbox root's handle (opened with no link on its
    path, as motd.yml's migration does) to a new temporary file
    (`O_EXCL`, never through a link), given the default's owner and
    group (the checkout's owner, the Saltbox user, as repo's update
    leaves it; Saltbox's own copy, its settings role until 2025-10-01,
    took saltbox.yml's, the same owner) and mode 0600 (`sb setup`'s
    copies and update's "Securing Saltbox configuration permissions"
    step), synced, then linked to the file's name (`linkat`, which
    never replaces a file), the temporary name removed and the folder
    synced. A file that appeared meanwhile is kept and checked;
  - shows an info notice under the file's step, `<file> was missing;
    copied Saltbox's default`, and writes a run-log record (`missing
    config file copied from Saltbox's default`, with the file);
  - when the default is missing, keeps today's issue (`required config
    file not found: <path>`) with no notice; when it can't be read, the
    Saltbox root is reached through a link (nothing is written there,
    as for motd.yml's migration) or the copy fails, the same issue,
    after a warning notice `<file> not copied from Saltbox's default:
    <cause>`, a run-log warning, and the warning among the file's
    `--json` issues. *Amended 2026-11-22 (the maintainer): a root
    reached through a link warns for a missing file alone; a file that
    is there is checked with no warning, as under any root. These checks
    support Saltbox as `sb setup` installs it (a clone at
    /srv/git/saltbox); neither Saltbox's nor Sandbox's CI runs them, so
    they give a linked root no handling beyond this (`sb gha`'s linked
    root is ops' contract);*
  - runs wherever a missing file would be the file's issue:
    validate-config, `sb update`'s validation step, and `sb edit`
    (before the editor opens, and after it when the editor removed the
    file; tui spec, Editors);
  - takes no run lock (cli-core spec, Run lock: validate-config and
    `edit` never take it, and update holds it already). It needs none:
    it creates the file only where none is and all at once (a reader
    sees no file or the whole copy, and never a replaced one), and a
    playbook reading meanwhile sees the default's values either way;
  - in a build for tests, never under `/srv` (as motd.yml's migration);
  - a known limit: sb killed between the temporary file's creation and
    its removal leaves `.<file>.<pid>.<hex>.sb-tmp` (the default's
    bytes, 0600) in the root, as motd.yml's migration can.
- **Saltbox's schema** (pinned at
  tests/fixtures/saltbox-schemas/providers.schema.yml) is strict
  where Saltbox's use is clear: the sections and keys Traefik reads
  (roles/traefik/defaults/main.yml), so an unknown section or key is
  an issue; `cloudns.email` an email, `powerdns.api_url` a URL,
  `namedotcom.server` a hostname, `netcup.customer_number` a whole
  number. It is permissive where it isn't: every section and key is
  optional (adv_settings.yml's `traefik.provider` picks the one used,
  and the format can't tie them), and values are untyped strings. A
  leftover `duck` section, Duck DNS's name before Saltbox renamed it
  `duckdns` in 2022, is an unknown field like any other, and sb
  migrates nothing (the maintainer, 2026-12-01). A section a user adds
  for a provider Saltbox doesn't list is an issue (the format has no
  way to allow extra top-level keys).
- **Steps** (term-ui's runner, titled "sb validate-config"): one parent
  step, "Validating Saltbox configuration" → "Saltbox configuration
  validated" (a failed file makes it read term-ui's "sub-step failed"),
  and under it one step per file, "Validating <file>" → "Validated
  <file>", failing as "Validation of <file>" with that file's issues in
  its failure block (localhost.yml's step names the file alone,
  "Validating localhost.yml": the whole path would be cut off in term-ui's
  label column; its issues and notice keep the path. sb-go's "(no
  duplicates)" is dropped, as the step also checks renamed variables;
  the maintainer, 2026-12-12). Every file
  is validated (decision 2), each failed one with its own block; a failed
  credential check shows its own block too, besides any block of
  accounts.yml's own issues. Under accounts.yml, the two credential checks
  run as concurrent sibling steps, "Validating Cloudflare API credentials"
  → "Cloudflare API credentials validated" (failure "Cloudflare API
  credentials validation"), the same for "Docker Hub credentials"; both
  always run to their end and report, through term-ui's new group mode
  that lets every sibling finish (decision 3). A check with no credentials
  set isn't started: an info notice under accounts.yml's step says it was
  skipped ("no Cloudflare credentials set; skipped"). Warnings (sb-go's
  short-password text, without its `WARNING:`: the notice's `!` marks
  it already) are notices under their file's step. A failed
  file's block has no log pointer: when the run failed, the pointer comes
  once after the tree (`details: <file> (run <id>)`, cli-core's label),
  then `Fix with: sb edit accounts, sb edit settings`, naming the `sb
  edit` subcommand of each file with issues (`Results::with_issues`;
  not a missing file, which `sb edit` can't open, nor one whose
  credential check alone failed). Under `--json` both lines stay on
  stderr with the steps, so stdout holds the document alone. sb
  update's validation step keeps the pointer under each failed step, as
  its other steps do.
- **One file** (for `sb edit` and `sb motd`; tui and motd specs):
  *Amended 2026-11-13 by the tui and motd specs.*
  - `check_file(settings, file) -> Result<Checked, FileError>` reads one
    entry of `FILES` and its schema as validate-config does (cli-core's
    `read_small` and 1 MiB cap, or `read_inventory` with none for
    localhost.yml, the YAML pre-pass, the parse, duplicate
    keys, the schema rules and the warnings), with no network request.
    `Checked` holds the `Report` (issues with positions, warnings, the
    issue count) and the parsed tree, so a caller that needs the values
    (motd's typed model) reads the file once. `FileError` is a read or
    schema-load failure, worded as validate-config words it.
  - providers.yml is one of `FILES` (*amended 2026-11-20*, decision
    10; it was `run::PROVIDERS`, outside them, with no schema): required,
    capped, its schema optional while Saltbox has none, its default
    copied in when missing, as hetzner_vlan.yml's. `File` carries
    `schema_optional` and `default` (the default's path under the root)
    for these.
  - `run::validate_file(step, settings, file, checks)` draws
    `check_file`'s result under the caller's step exactly as `run` does
    for that file. `checks` is `Checks::Run` (validate-config and `sb
    update`: accounts.yml's credential checks as concurrent sibling
    steps) or `Checks::Skip`, which makes no request and adds the notice
    `credential checks skipped; sb validate-config runs them` when the
    file has credentials set. `run` calls it for each file with
    `Checks::Run`, so the paths never differ. It returns the issue count
    for the caller's log. *As built (M48):* `step` is the file's own
    step, which the caller opens with `run::file_labels(file)` (so `sb
    edit` can draw it at the top level); the count comes back on the
    error the step fails with, `run::Issues::count()`, and is in
    `check_file`'s "config file checked" log record. `FileError` also
    names a missing file: `Missing` (required, the issue) or `Skipped`
    (optional, the info notice). The tree comes back as `tree::Tree`,
    which drops level by level, so a deep file's tree can be dropped on
    any stack.
- **When the checks run:** after accounts.yml's own validation, and only for
  a section with no issues of its own (an unknown key or a format error
  inside `cloudflare:` or `dockerhub:` skips that check too). Structure
  errors (a scoped token mixed with a global key, `api` without `email`, no
  `user.domain`, a half-set Docker Hub login) are accounts.yml issues, and
  that check is then skipped. The same rule covers a value a check reads
  from another section: an issue on `user.domain`, the zone the
  Cloudflare check asks about, skips that check with the notice
  `Cloudflare check skipped: fix user.domain first` (validate-config's;
  `sb edit`, which runs no check, gives its own notice), so a mistyped
  domain isn't reported as a token that can't see its zone. (sb-go starts the checks during the walk,
  loses their results when the walk fails, and reports the structure errors
  from the checks' own steps.)
- **Issues:** `<file>:<line>:<column>: <key path>: <message>`, the file
  relative to the Saltbox root, sorted by position (a value taken from
  an alias at the alias). "is required" points
  at the parent key (a missing top-level key at 1:1), "unknown field" at
  the key. Messages keep sb-go's wording where it has one (`field
  'user.email' must be a valid email address` becomes `accounts.yml:3:10:
  user.email: must be a valid email address`); sb-go's `required_with`
  list prints as `a, b` rather than Go's `[a b]`. Control characters in
  any echoed value are escaped (cli-core's rule for group-writable
  config).
- **Secrets** (term-ui decision 8): `cloudflare.api`,
  `cloudflare.scoped_token`, `dockerhub.token` and every `password`-typed
  field are secrets; so are the credentials the schemas type `string`
  (*amended by hardening Task 60*): accounts.yml's `apprise` (a URL that
  carries a token), backup_config.yml's `backup.restore_service.pass`,
  and motd.yml's `token` (emby, jellyfin, plex), `apikey` (lidarr,
  radarr, readarr, sabnzbd, sonarr) and `password` (nzbget, qbittorrent,
  rtorrent) of each `<app>.instances` item. A test checks the list
  against the pinned schemas. A key with one of their names is a
  secret too where the schema doesn't place it (`user: [{pass: …}]`;
  *amended by hardening Task 46*): no issue, notice, output line or log
  record prints their values (an issue on one names the key, never the
  value), and `not_equals` never prints the value it compared. A key
  whose name holds a secret word (the editors' rule, tui spec
  "Editors", Secrets: `pass`, `secret`, `token`, `key`, `api`,
  `apprise`, `auth`, `credential`, `hook`, in any case) is a secret as
  well, on the schema and off it, whatever its type: a provider field
  Saltbox's schema adds as a `string` (`apikey`) is masked before the
  list above names it (2026-11-18). providers.yml's credentials are on
  the list (2026-11-20): `cloudns.password`, `duckdns.token`,
  `dynu.api_key`, `godaddy.api_key`, `godaddy.api_secret`,
  `hetzner.api_key`, `linode.token`, `namecheap.api_key`,
  `namecheap.api_user`, `namedotcom.api_token`, `netcup.api_key`,
  `netcup.api_password`, `porkbun.api_key`, `porkbun.secret_key`,
  `powerdns.api_key` and `powerdns.api_url` (the last two of these
  names a user and a URL; the key-name rule masks them anyway, and the
  list test asks for every such string). It masks a few values that aren't
  secret (`ssh_key`; the `authelia` section, tag errors under it
  included); masking too much is harmless.
- **Parsing:** one YAML document, as Ansible's loader wants (a second
  is refused); an
  empty file is an empty mapping (every required key missing, as sb-go);
  a root that isn't a mapping is one issue. The layouts accepted are
  libyaml's, Ansible's parser: cli-core's YAML pre-pass rewrites the text
  before saphyr reads it, for validate-config and the inventory read
  alike ([ADR-022](../decisions/ADR-022-yaml-pre-pass.md); the hardening
  plan's decision 28). A file is parsed once: the pre-pass's own parse
  of the text as written feeds the duplicate-key check and the loader,
  and only a text that parse can't stand for is parsed again: one
  rewritten, ending in the block scalar below, or nested past 256 levels,
  and a localhost.yml with an alias or a tag on its root (ADR-022;
  *amended 2026-12-20*; the refusals keep their order). What Ansible's
  loader refuses, sb refuses before its own rules (decision 38): a
  second document or content after the first one's end, a `:` with no
  key, an anchor defined twice, a
  collection as a mapping key, a tag Ansible's loader has no constructor
  for (`!custom`; it takes the YAML types' tags and its own `!unsafe` and
  `!vault`, which sb reads as their strings, as yaml.v3 does; but not on
  a merge key's value, an item of its list or an `!!omap` or `!!pairs`
  item, whose own tag Ansible's loader never constructs; the
  maintainer, 2026-12-10, matching Ansible's loader), a `=` or
  `<<` value (YAML 1.1's value and merge tags, which it has no
  constructor for: plain, or under `!`, `!unsafe` or `!vault` in any
  style; as a plain key, `=` is text and `<<` a merge key), a node its
  constructor refuses (`!!int abc`, `!!str [a]`, `!vault {}`, `!vault 5`,
  a plain impossible date such as `2027-02-30`, plain `0b_`, a merge
  key's value that isn't a mapping or a list of them, an `!!omap` item
  that isn't a mapping of one key: the issue names the tag, never the
  value), a control
  character, NEL, LS and PS, a byte order mark past the file's start
  (libyaml reads one there as a column or as text), and the rest listed in
  docs/platform-notes/yaml-acceptance.md, with the few rare forms where sb
  and Ansible's loader still differ (kept differences). A block scalar at the end of a
  file without a final line break ends without one, as in libyaml and
  yaml.v3 (saphyr adds one; sb takes it off).
  Nesting is limited to 23,000 levels, under the depth Ansible's loader
  takes before it crashes (measured in that note); the limit is on depth,
  never on length, since localhost.yml is as long as its owner makes it.
  A syntax error is that file's issue, with saphyr's
  line and column in the file as written, or the pre-pass's for what
  it refuses. *Amended by hardening Tasks 43, 59 and 61, and the module
  build's byte order mark follow-up.* Merge keys (`<<`) aren't followed
  (saphyr doesn't; yaml.v3 does), so a `<<` key is an unknown field: a
  difference, below.
- **Duplicate keys:** a check on the parser's events comes before the
  loader's answer and reports every duplicate in the file, each with its
  key path and its position and the first one's (*amended by the module
  build's duplicate-key follow-up*: with every earlier one listed, the
  report of a key repeated N times grew as N²). A file with duplicates is not
  schema-validated further (sb-go's decode fails there too); its
  duplicates are its issues. So too a value that can't be decoded as its
  tag, as yaml.v3 decodes it (`!!int 1:30`, which Ansible reads as 90;
  one Ansible's loader refuses too, `!!int abc`, is refused while
  parsing), or a mapping key that is a collection: those are the
  file's issues, its rules and credential checks don't run. (sb-go:
  yaml.v3 lists each duplicate with line numbers for the schema-backed
  files; its own walker lists localhost.yml's with paths and counts, no
  positions.)
- **Schema rules**, as sb-go's `SchemaRule`: `type` (object, array,
  string, boolean, number, float, and the type validators below),
  `required`, `required_when_true`, `validate_when_true`, `required_with`,
  `not_equals`, `format` (email, hostname, url), `min_length` /
  `max_length` (bytes), `properties`, `items`, `custom_validator`;
  `description` and `example` are accepted, and no check reads them
  (sb-go uses them to generate examples; so does `sb motd
  --generate-config`, which reads them since motd's M42: `example` is
  kept as written, any YAML value with string keys); plus `pattern` and
  `additionalProperties`.
  Semantics as sb-go, including its quirks, each pinned by a test:
  unknown config keys are errors; `string`, `boolean`, `array` and
  `object` values aren't type-checked, except that a list with items
  where an object with `properties` or `additionalProperties` belongs is
  an issue at the list, `must be an object, got a list` (a credential
  section keeps its own structure issue; *amended by hardening Task
  60*, a difference, below). motd.yml's older bare lists of instances
  are migrated to the current form before its check, when the file
  passes Saltbox's last list-form schema and the rewrite passes the
  current one, with a backup (`run::validate_file_migrating`, motd spec,
  decision 4; the maintainer, 2026-11-15); one left is the same plain
  issue; empty non-required values are
  skipped; `required: true` with a null value passes unless another rule
  rejects null; `required_with` fires only for a present-but-empty key;
  array items look up `required_when_true` and the like on the array's
  parent; an object without `properties` (or `additionalProperties`)
  accepts any keys; Ansible
  booleans are true/yes/on/1 and false/no/off/0 as strings (any case),
  or YAML booleans, and an unquoted `1`/`0` (an integer) is rejected as
  in sb-go. Where yaml.v3 and saphyr resolve scalars differently (octal
  and hex forms, `1_000`, large integers), sb follows yaml.v3's result:
  it resolves plain scalars itself from their source text, which
  saphyr's loader keeps with `early_parse(false)` (quoted scalars
  arrive unescaped, with their style), following yaml.v3's rules
  (domain code, a test at each edge). *Wording amended from Task 1's
  findings, approved at Checkpoint A.*
- **`pattern`:** a Rust `regex` (no lookaround or backreferences), an
  unanchored search as JSON Schema's, on string values only (a non-string
  with a pattern: `must be a string`), checked after `min_length` and
  `max_length`, before the type's own checks. A pattern that doesn't compile
  fails schema loading, naming the schema file, the pattern and its
  position. The plan's first task checks the pinned schemas' patterns:
  that they compile under Rust's syntax, mean the same as their ECMA-262
  reading (`\d` is Unicode in Rust) and anchor themselves. A string that
  doesn't match is an issue, exit 1, from the start (decision 4).
- **`additionalProperties`:** with `properties` and no
  `additionalProperties`, other keys are errors (sb-go's unknown field);
  with neither, any keys are accepted (as sb-go). A rule (as motd's schema
  uses it, and proto-yaml implemented) checks the value of every key outside
  `properties`; `false` forbids such keys; `true` allows them (new: sb-go
  has no way to). As with sb-go's other object rules, a scalar where the
  mapping belongs skips them (type flexibility), pinned by a test; a list
  with items is an issue (Task 60).
- **Strict loading:** an unknown schema key, rule type, format, validator
  name, or a malformed value is an error naming the schema file and the
  line and column (and the key or value at fault, where there is one;
  the schema reader reports positions, not key paths). Everywhere, also
  in a user's run (decision 5). The reader is sb's own, over
  saphyr-parser's events (decision 12, ADR-028): a duplicate key in any
  mapping, a second document, an anchor or alias, a tag, a merge key
  (`<<`) and a character YAML doesn't allow are refused, naming the
  line and column; collections nest at most 64 deep, a file holds at
  most 250,000 nodes.
- **Validators.** Type validators (usable as `type`): `ansible_bool`
  (sb-go trims for `required_when_true` but not here: kept),
  `subdomain`, `hostname`, `directory_path`, `url`, `timezone`
  (decision 7, as Go's `LoadLocation`: `auto` in any case first, as
  sb-go; `UTC`, `Local` and empty accepted; a name containing `..` or
  starting with `/` or `\` rejected before any file is opened; else
  the file of exactly that name, `posix/` and `right/` included, under
  `ZONEINFO` when it names a directory, then `/usr/share/zoneinfo/`,
  `/usr/share/lib/zoneinfo/`, `/usr/lib/locale/TZ/` and
  `/etc/zoneinfo`, in that order, each file read up to 10 MB (Go's
  limit) and parsed with jiff's `TimeZone::tzif`. The first place
  holding a valid TZif file of that name wins; a missing file, a
  directory, a FIFO or anything else that isn't a regular file (opened
  without blocking, a link followed as Go follows it), a larger file or
  one that isn't TZif moves on to the next;
  the name is invalid only when none has one), `cron_time`,
  `rclone_template` (dropbox/google/sftp/nfs in any case, or an absolute
  path that must exist), `ssh_key_or_url`,
  `password` (its short-password warning only through `type: password`,
  as in sb-go). Custom validators (`custom_validator`), sb-go's registry
  exactly: `validate_ansible_bool`, `validate_subdomain`,
  `validate_hostname`, `validate_directory_path`, `validate_url`,
  `validate_timezone`, `validate_cron_time`, `validate_rclone_template`,
  `validate_ssh_key_or_url`, `validate_password_strength`,
  `validate_whole_number`, `validate_positive_number`,
  `validate_cloudflare_config`, `validate_dockerhub_config`;
  not `validate_rclone_remote` (decision 6).
- **Cloudflare** (`validate_cloudflare_config`): with a global key,
  `GET /user`, and beside it `GET /zones?name=<zone>` (the zone is
  `user.domain`'s registrable domain under the public suffix list,
  ICANN and private sections, as x/net's), each answer taken in sb-go's
  order: the key's failure is the one reported, whatever came back
  first; with a token, the zone lookup alone. Then
  `GET /zones/<id>/settings/ssl`; SSL mode `flexible` or `off` is an
  error. Any zone-list or SSL-settings failure (refused, not found,
  network error, timeout) gives sb-go's guidance text for the credential
  kind after the cause, where the cause is the HTTP status and
  Cloudflare's own error messages (or the transport error), escaped and
  capped. Each request: 10 s, and cloudflare-go's retries (two more
  attempts with backoff on connection errors, 408, 409, 429 and 5xx,
  honouring `Retry-After-Ms` and `Retry-After`, capped at 60 s, and
  `x-should-retry`), so a check can take longer than 10 s. The base URL
  follows `CLOUDFLARE_BASE_URL` when set, as cloudflare-go
  does (tests and debugging; plain `http://` allowed; sudo's relaunch
  drops it); its other environment variables (credentials, custom
  headers) aren't read: a listed difference (sb-go's client adds them
  beside the configured credentials; sudo's env reset usually drops
  them).
- **Docker Hub** (`validate_dockerhub_config`): `POST
  https://hub.docker.com/v2/users/login/` with a properly encoded JSON body
  (sb-go formats it unescaped), 10 s, no retries (sb-go's plain client);
  non-200 is an error with the status and Docker Hub's `message` (its
  `details` when there is none), escaped and capped. The URL follows
  `SB_DOCKERHUB_URL` when set (tests and debugging; sudo drops it).
- **HTTP:** one reqwest client, rustls with the system's roots and
  `HTTPS_PROXY` honoured (as Go's default transport); response bodies
  read up to 1 MiB.
- **Ending:** all valid: exit 0. Any issue: the failed files' blocks,
  exit 1. Ctrl-C / SIGTERM: the runner's interrupted ending, death by the
  signal (`$?` 130 / 143; exec decision 7), terminal restored.
- **Logging** (verbose by default): each file, its issues, each check's
  outcome and timing; never a secret's value.
- **`--json`** (decision 9, the maintainer, 2026-11-18): the same run,
  its steps on stderr, and on stdout one line of compact JSON (cli-core's
  `json::line`: keys in this order, one trailing newline, every control
  character escaped, C1 and DEL included), never coloured. Fields are
  only ever added, never renamed or removed; `schema` rises only on a
  breaking change.

  | Key | Value |
  |---|---|
  | `schema` | `1` |
  | `files` | one object per file, in the order above |
  | `checks` | one object per credential check accounts.yml asks for or skips |

  - **A file:** `file` (as the table names it), `outcome`, `issues`,
    and `notices` when it has any (*added 2026-11-20*): the info
    notices its step showed, each a string (a default copied in, a
    schema the host's Saltbox doesn't have, motd.yml migrated with its
    backup's path: one per migration) (the maintainer, 2026-12-13).
    - `outcome` is `validated` (no issue, its checks passed), `skipped`
      (an optional file not there; `reason`, the notice's text) or
      `failed` (an issue, a failed check, or a file or schema that
      couldn't be read: `error`, the block's text).
    - Each issue: `file`, `line`, `column`, `path` (the dotted key, `""`
      for the file itself), `severity` (`error`) and `message`. A
      warning of the parse, or one its step showed (a default not
      copied, motd.yml not migrated, its folder not synced after the
      migration), is an issue with `severity` `warning`, `line` and
      `column` `null` and `path` `""`.
  - **A check:** `check` (`cloudflare`, `dockerhub`), `outcome`
    (`validated`; `skipped`, with `reason`: no credentials set, or a
    value it reads has an issue, `Cloudflare check skipped: fix
    user.domain first`; `failed`, with `message`, the step's error).
  - **Exit code:** unchanged: 0 when every file validated or skipped, 1
    otherwise, with the failed files' blocks on stderr.
  - **No output** on stdout when the run stops (Ctrl-C, SIGTERM, an
    error before the files): the ending as without `--json` (the cli-core
    spec's `--json` convention, *amended 2026-11-30*).
  - Example: `{"schema":1,"files":[{"file":"accounts.yml","outcome":"validated","issues":[]},{"file":"settings.yml","outcome":"failed","issues":[{"file":"settings.yml","line":12,"column":3,"path":"downloads.path","severity":"error","message":"must be an absolute path"}]},{"file":"motd.yml","outcome":"skipped","reason":"motd.yml not found; skipped","issues":[]}],"checks":[{"check":"cloudflare","outcome":"validated"},{"check":"dockerhub","outcome":"skipped","reason":"no Docker Hub credentials set; skipped"}]}`.

- **Renamed and ignored variables in localhost.yml** (decision 13; the
  announcement-conditions spec, "Renamed and ignored variables"): after
  the duplicate-key check, the step reads every role's
  `meta/saltbox_role.yml` (Saltbox's `roles/` and `resources/roles/`, as
  the resolver reads them, and Sandbox's `roles/` when that
  checkout exists, at `<server_appdata_path>/sandbox` or
  `SB_SANDBOX_DIR`; not `roles_retired/`) and reports each top-level key
  that is an old name in a role's `renamed_from` as an issue naming the
  new key, and a configured instance's `<instance>_paths_folder`, which
  Ansible ignores, as a warning. An old role-level key that is now an
  instance's own key is a valid override and gets neither (decision 14).
  Matching is by exact name. A metadata file sb can't read adds no
  names, and the run log says so. *Amended 2026-12-11 by the
  announcement-conditions spec (D14).*

### Differences from sb-go (the complete list)

- Every issue in every file, with positions, sorted (sb-go: the first
  schema error of the first failing file, without a position).
- Strict schema loading; `pattern` and `additionalProperties` enforced.
- Both credential checks always finish and report; structure errors are
  accounts.yml issues; a check without credentials says it skipped
  (sb-go: lost check results when the walk fails, structure errors in the
  check steps, "validated" for a skipped check).
- term-ui's runner and failure blocks (sb-go: its Bubble Tea tree and
  fang's error badge); no `DEBUG:` lines on stdout (the run log has them).
- Merge keys (`<<`) aren't followed.
- A syntax error has saphyr's position and wording: where its scanner
  stops, at the end of the file for an unclosed flow sequence (yaml.v3
  counts the line differently and words it its own way). A tab libyaml
  refuses has sb's wording at the tab.
- The YAML accepted is libyaml's, so Ansible's (ADR-022): yaml.v3 also
  accepts the tab layouts libyaml refuses (a tab-only line, a tab before
  a top-level key, `-\tvalue`), and refuses a flow collection or quoted
  scalar continued left of its key's column; yaml.v3 and sb-go also read
  what libyaml refuses (a second document, of which they read the
  first; a `:` with no key; an anchor defined twice; a control
  character; junk after an indented first mapping), and yaml.v3 reads a
  tag Ansible's loader has no constructor for (`!custom`) as its string;
  sb refuses them all.
  A few layouts libyaml and saphyr read differently are refused though
  libyaml accepts them (`[?x]`, `*x: 1`, a block scalar's spaces-only
  lines before its end when it has no content; the note lists them). Where libyaml
  and saphyr still differ (saphyr's own refusals:
  docs/platform-notes/yaml-acceptance.md), sb follows saphyr. NEL, LS and PS (U+0085, U+2028, U+2029), line breaks to
  libyaml and not to saphyr, are refused wherever they are, even where
  libyaml reads them as saphyr would; so is a byte order mark past the
  file's first character (a column or text to libyaml).
- Nesting deeper than 23,000 levels is refused (yaml.v3 has no limit),
  and so is flow nesting deeper than 255, saphyr-parser's own limit,
  which libyaml takes.
- A duplicate key reads `<path>: duplicate key (also at line L, column
  C)` (sb-go: yaml.v3's `mapping key "k" already defined at line L` for
  the schema-backed files, its walker's `<path> (appears N times)` for
  localhost.yml).
- A missing motd.yml or localhost.yml is a step with a "not found;
  skipped" notice (sb-go: no step; a line only with `--verbose`).
- Files (localhost.yml excepted, read whole as sb-go reads it), schemas
  and HTTP response bodies read up to 1 MiB each; control
  characters in echoed values and remote text escaped.
- Cloudflare failures show the HTTP status and Cloudflare's own messages
  (sb-go: cloudflare-go's error text) before sb-go's guidance.
- A failed run ends with the run log's pointer and a `Fix with: sb edit
  ...` line for the files with issues (sb-go: neither).
- The short-password warning drops sb-go's `WARNING: ` (the notice's
  `!` is the marker), and a failed Docker Hub login reads `Docker Hub
  authentication failed` (sb-go: `docker hub`, and `docker Hub` without
  a reason).
- An issue on `user.domain` skips the Cloudflare check with a notice
  (sb-go asked Cloudflare about the bad zone and showed the token
  guidance).
- `SB_SALTBOX_DIR`, `SB_DOCKERHUB_URL` and `SB_BACKUPS_DIR` (motd.yml's
  migration backups; tests and debugging; sb-go hard-codes the first
  two and has no migration; sudo's relaunch drops them).
- An old-format motd.yml is migrated before its check (motd spec,
  decision 4); sb-go's validate-config skipped a list where an object
  belongs.
- Docker Hub's login body properly encoded; `CLOUDFLARE_CUSTOM_HEADERS`
  and cloudflare-go's other environment variables not read.
- `required_with`'s list printed as `a, b`.
- `not_equals` takes its value as serde-saphyr 2.0.0 resolved it, which
  sb's schema reader keeps (ADR-028): unquoted
  `yes`, `on` and `y` are booleans, `017` is 17 and a date is a string
  (yaml.v3: the strings, 15, and a `time.Time` that matches a date in the
  config). Saltbox quotes its `not_equals` values.
- A list with items where the schema describes an object's keys
  (`user:\n  - pass: x`) is an issue at the list (sb-go's
  `validateFieldWithTypeFlexibility`, saltbox/yaml_schema.go, walks an
  object only when the value is a `map[string]any` and returns nil
  otherwise, so the list's keys go unchecked there). An empty list passes,
  as in sb-go.
- A nested mapping with a key that isn't a string (`1:`, `true:`) is
  checked like any other (sb-go's yaml.v3 decodes it into a map its rules
  skip, so its keys and values go unchecked there).
- A `type: float` string in Go's hex-float form (`0x1p-2`) isn't a
  float (Go's `ParseFloat` reads it).
- `validate_whole_number`'s "got:" shows a timestamp as written (Go
  prints its `time.Time`); `validate_directory_path` doesn't fail when
  the working directory can't be read (sb-go does, for a relative path).
  No pinned schema uses either.
- The credential checks follow no redirects (Go's client follows up to
  10, re-sending a login's body): neither service redirects, and
  following one would send the credentials on.
- A proxy variable applies to loopback addresses too (Go's transport
  never proxies `localhost` or a loopback IP); only a test or debugging
  base URL is ever loopback.
- A `!!binary` scalar keeps its text (yaml.v3 decodes the base64); no
  Saltbox file uses one.
- `validate_positive_number` refuses a float that is NaN or +Inf
  (`.nan`, `.inf`), as it refuses -Inf: `must be greater than 0, got:
  NaN` (or `+Inf`). sb-go's `v <= 0` passed both. No pinned schema uses
  the validator.
- Plain scalars resolve as yaml.v3's (YAML 1.2 core, as sb-go), not as
  Ansible's PyYAML resolver (YAML 1.1): `yes`, `no`, `on` and `off` stay
  strings, which the schema rules read as Ansible booleans anyway;
  `12:30` is a string, not 750; `1e3` is a float; an integer past 64
  bits is a float (the YAML corpus's resolution lines).
- `ZONEINFO` naming a zip file (Go reads one) isn't read: sb reads it
  only as a directory; nor is Go's last fallback, the build machine's
  `$GOROOT/lib/time/zoneinfo.zip`, which only a host with a Go
  installation at that path has (decision 7).
- With a global key, `GET /user` and the zone lookup go at once, on two
  connections (maintainer, 2026-11-20: at 100 ms per answer
  validate-config takes 220 ms instead of 320 ms, for about 2 M more
  instructions, the second connection's TLS handshake; sb-go and
  cloudflare-go ask one after the other). The results, their
  texts and the order they are reported in are sb-go's; a refused key
  may now find the zone lookup sent too.
- A delay Cloudflare names (`Retry-After-Ms`, `Retry-After` in seconds or
  as a date) waits at most 60 s (maintainer, 2026-11-05;
  cloudflare-go waits as long as the server says, so one answer could
  hold the step for an hour).
- `--json` (decision 9): sb-go has no machine-readable validate-config.
- providers.yml is checked (decision 10): against
  `schema/providers.schema.yml`, or for duplicate keys alone where the
  Saltbox checkout has no such schema (sb-go doesn't check the file).
- A missing config file Saltbox ships a default for (accounts.yml,
  adv_settings.yml, backup_config.yml, hetzner_vlan.yml, providers.yml,
  settings.yml) is copied in from Saltbox's default, 0600, the
  default's owner, with a notice, then checked (decisions 10 and 11;
  sb-go reports a missing required file as an error and doesn't look
  at providers.yml).
- No `--verbose/-v` (decision 1): `-v` is a parse error, exit 2.
  *Amended 2026-11-18 by the maintainer's decision: `-v` and `--verbose` are accepted, hidden from help, and change nothing; the run prints one notice on stderr before its steps, naming this run in the run log (`-v isn't needed: sb logs full detail to <file> (run <id>)`), once however often the flag is given (crates/sb/src/verbose.rs).*
- No `validate_rclone_remote` (decision 6): a schema naming it fails
  loading, naming it.
- localhost.yml's renamed variables are issues, and an instance's
  ignored `_paths_folder` key is a warning (decisions 13 and 14); sb-go
  checks only duplicate keys.
- A schema file with an anchor, an alias, a tag or a merge key fails
  loading, naming the line (decision 12; sb-go's yaml.v3 reads them).
  So does one with a byte order mark past its start or content after a
  document's end (`...`), which serde-saphyr's parser read in some
  places; a quoted scalar continued at its key's indentation reads, as
  in yaml.v3 (serde-saphyr refused it). A block scalar that ends the
  file on a blank line with no final line break can keep one line
  break more than serde-saphyr gave it (saphyr-parser's reading).

### Other specs

- **cli-core:** `config::INVENTORY` (cli-core spec, theme) moves with
  `SB_SALTBOX_DIR`; that spec gets the amendment with this module's first
  task that touches it.

- **announcement-conditions:** sb-config's `roles` module (the metadata
  reader, the resolver and its guards) and the YAML 1.1 decline rule for
  the values it reads are specified there (its D5 and "The role
  resolver"); this spec points to it.

### Capability map correction

The `config` row's dependencies become: `cli-core`, `term-ui` (for
validate-config, through the runner); `exec`, `host`, `ansible` and
`release` from the facts half and `sb update` on. deny.toml's wrappers
follow (`sb-config` allowed on `sb-cli-core` and `sb-term-ui`; only `sb`
on `sb-config`).

## Tech Stack

- saphyr 0.4.1 (0.3.3 when specified; amended 2026-12-15) `MarkedYaml`
  for the config files (positions on every node; already in sb for the
  inventory) and saphyr-parser's events for the duplicate-key check, both
  from cli-core's pre-pass (ADR-022; no dependency); the schema
  files read into serde's derived rules (typed, `deny_unknown_fields`)
  by sb's own deserializer over saphyr-parser's events, cli-core's
  pre-pass used only for a text saphyr refuses as written (decision 12,
  [ADR-028](../decisions/ADR-028-own-schema-reader.md); serde-saphyr 2.0
  read them before); `regex` for `pattern`.
- reqwest (rustls, aws-lc-rs; the stack table) for the two checks; `psl`
  for the public suffix list (both sections, compiled in) and `jiff`
  (`TimeZone::tzif` on the zoneinfo file sb finds as Go does; decision
  7; only the features `tzif` needs, checked on docs.rs in Task 7, not
  jiff's own zoneinfo lookup) for `timezone`. Evidence:
  [saltbox-schemas.md](../platform-notes/saltbox-schemas.md),
  [musl-c-dependencies.md](../platform-notes/musl-c-dependencies.md).
  *Amended from Task 1's findings, approved at Checkpoint A.*
- term-ui's runner; cli-core's exit codes, `Shutdown`, run log, secrets.

## Commands

```
Check: scripts/check.sh fast | task | full
Test:  systemd-run --scope -p MemoryMax=8G -p CPUQuota=400% cargo test -p sb-config -p sb
Try:   the production build as root with SB_LOG_DIR set
```

## Project Structure

```
crates/config/            sb-config: schema loading, rules, validators,
  src/                    the duplicate-key pass, the credential checks,
                          validate-config's steps
  tests/fixtures/         synthetic config sets; Saltbox's schemas at a
                          pinned upstream commit
  src/run.rs              `check_file` and `validate_file` (amended
                          2026-11-13 by the tui spec)
crates/sb/src/main.rs     the validate-config command
docs/specs/config.md      this spec
```

## Testing Strategy

- **Unit (most):** every rule, validator and message against synthetic
  YAML, sb-go's own test tables (its validator and schema tests) ported
  case by case; strict loading; duplicate keys with positions; sorting;
  the scalar edges; the secret fields never echoed. Timeouts injectable,
  so timeout tests take milliseconds.
- **Real schemas:** Saltbox's `schema/` copied into the fixtures from the
  public upstream repository at a pinned commit (never from a live
  checkout), with a provenance note (repository URL, commit, GPL-3.0);
  the loader accepts them, and a valid synthetic config set passes them.
  The pin moves by hand with a check.
- **Fixture sets:** a valid synthetic config set (no real hosts, domains
  or tokens) and broken variants through `SB_SALTBOX_DIR`; proto-yaml's
  many-errors case copied in: every issue found.
- **HTTP fakes:** Cloudflare and Docker Hub answered by a local server
  through `CLOUDFLARE_BASE_URL` and `SB_DOCKERHUB_URL`: success, each
  refusal's guidance, flexible SSL, retries, timeouts. No test calls the
  real services.
- **Through the binary** (root-gated, `SB_TEST_ROOT=1`, `SB_LOG_DIR`
  under the test's directory): the runner's look (steps, concurrent
  checks, notices), the failure blocks with exit 1 (term-ui criterion 4),
  Ctrl-C and SIGTERM endings and restore on a PTY with a check held open
  (criterion 6), piped plain output, the run log without any known secret.
- **Parity (by hand, once):** sb and sb-go on the same fixture set, sb-go
  run in a private mount namespace with the fixtures bind-mounted over
  `/srv/git/saltbox` (its paths are fixed), its Cloudflare check pointed
  at the fake through `CLOUDFLARE_BASE_URL`; no Docker Hub credentials
  in that set (sb-go's URL can't be redirected). Only the listed
  differences.
- **On real config (by hand):** the maintainer runs the production build
  on a real host.

## Boundaries

- **Always:** read-only on Saltbox files, but for motd.yml's migration
  and the default copies (decision 10); tests on fixtures only; secrets
  marked where they're read.
- **Ask first:** writing to any Saltbox file outside the facts half's
  specified saves (tui spec, Editors; *amended 2026-11-13 by the tui
  spec*); calling the
  real Cloudflare or Docker Hub APIs from a test; a term-ui API change
  beyond decision 3's group mode; a difference from sb-go not listed.
- **Never:** read or change a real Saltbox checkout in tests or reviews;
  commit config, domains, tokens or results from a real host.

## Success Criteria

1. Every rule, validator and message has unit tests (sb-go's cases
   included); strict loading fails on an unknown schema key, rule type,
   format or validator and on a pattern that doesn't compile, naming it;
   Saltbox's pinned schemas load.
2. A broken fixture set yields every issue, each with file, line, column
   and key path, sorted; the valid set yields none.
3. Duplicate keys: every one, with path and positions, in schema-backed
   files and localhost.yml; such a file isn't schema-validated further.
4. Missing required file or schema: that file's issue; missing motd.yml or
   localhost.yml: skipped and logged; a file over 1 MiB: an issue, but
   localhost.yml, which is read at any length.
5. The credential checks against fakes: success; each failure's text with
   its guidance; retries (Cloudflare) and none (Docker Hub); a timeout;
   structure errors as accounts.yml issues; skipped with a notice without
   credentials; both finish when one fails.
6. No secret's value (tokens, keys, passwords) in any output, issue,
   notice or log record (a known-secret test through the binary).
7. Through the binary: the runner's steps with the checks concurrent and
   warnings as notices; any issue: each failed file's block, exit 1; all
   valid: exit 0.
8. Ctrl-C / SIGTERM during a held credential check: interrupted, `$?` 130
   / 143, terminal restored (PTY).
9. Piped: plain lines, no escape codes; `--color` and NO_COLOR as
   everywhere.
10. Startup budget kept; binary size measured, with an ADR if past the
    tolerance (reqwest and rustls will be).
11. The maintainer runs it on a real host's config (the slice's goal).
12. `check_file` and `validate_file` give the same issues for a file as
    `run` does (a test over the fixture sets), and neither makes a request
    with `Checks::Skip`. *Amended 2026-11-13 by the tui spec* (numbered 13
    in its wording; 12 is the next free number here).
13. providers.yml (decision 10): a valid file passes its schema; each
    kind of violation (an unknown section or key, a bad email, URL or
    hostname, a non-number customer number, a list where a section
    belongs) is an issue; without the schema, duplicate keys only and
    the notice, exit 0; its credentials never in any output, `--json`
    or the run log.
14. The default copies (decision 10): a missing hetzner_vlan.yml or
    providers.yml is copied, 0600, the default's owner, with the notice
    and the record, and then checked; a link in the way is never
    followed or replaced; a missing default keeps the missing-file
    issue.

## Decisions (maintainer, 2026-11-03)

1. **No `--verbose/-v`:** dropped, as term-ui decision 9 already decided
   (no verbose mode; the run log carries the debug detail by default).
   The same holds for docker start/stop/restart.
2. **Every file in one run:** every file is validated and every issue
   shown, each failed file with its own block.
3. **Checks that don't stop each other:** term-ui gains a group mode
   that lets every sibling finish and collects their results (a term-ui
   spec amendment with this module's plan); both credential checks always
   report.
4. **`pattern` misses are errors** from the start.
5. **Strict loading everywhere:** sb updates itself, so a user's sb keeps
   up with Saltbox's schemas; schema drift stays with development builds,
   where it fails loudly.
6. **`validate_rclone_remote` left out** while no Saltbox schema uses it
   (the plan's first task checks the pinned schemas); a schema that
   starts to fails loading, naming it.
7. **Timezones as Go (Checkpoint A, 2026-11-03):** jiff's own lookup
   differs from Go's `LoadLocation` (case-insensitive names, no `posix/`
   or `right/`, `TZDIR` rather than `ZONEINFO`;
   [saltbox-schemas.md](../platform-notes/saltbox-schemas.md)). sb
   resolves the file path as Go does (the rules under Validators) and
   parses it with jiff, so results match sb-go (they agree on every zone
   zic writes; only a TZif file with a malformed footer, which Go
   accepts, is refused); tests pass a fixture zoneinfo directory. Only a
   `ZONEINFO` zip file isn't read (listed under the differences).
8. **musl builds through `cross` (Checkpoint A, 2026-11-03):** aws-lc-sys
   compiles C, so check.sh's production musl build moves to `cross`
   ([ADR-008](../decisions/ADR-008-musl-builds-through-cross.md)), with
   the commit that first links it (plan Task 11). *Superseded by
   [ADR-020](../decisions/ADR-020-glibc-builds-on-the-oldest-release.md)
   (2026-11-13): a glibc build in an `ubuntu:22.04` image, whose GCC
   compiles aws-lc-sys.*
9. **`--json`** (the maintainer, 2026-11-18, the shape as proposed): for
   scripts, monitoring and CI, beside `sb version --json` and `sb docker
   ps --json`, in the shape under Behaviour.
10. **providers.yml checked, two defaults copied** (widened to all six
    by decision 11) (the maintainer,
    2026-11-20): providers.yml gets a schema (sb's draft, for Saltbox's
    `schema/`) and is checked by validate-config; providers.yml and
    hetzner_vlan.yml are required, and a missing one is copied from
    Saltbox's default instead of failing. Decided here from the recorded
    rules: a missing providers schema is a notice, not an issue (the
    general rule would fail every host until Saltbox ships it); the
    copy takes no run lock (Behaviour, the copy's rules). *Amended
    2026-12-01 (the maintainer): Saltbox ships the schema from its
    develop branch since 5cd8b0a84, without sb's `duck` section; a
    leftover `duck` is an unknown field, and sb migrates nothing.*
11. **Every default copied** (the maintainer, 2026-11-20, after decision
    10): the copy covers every file Saltbox ships a
    `defaults/<file>.default` for, all six required files. "The copy is
    purely a file doesn't exist thing": an existing file is never
    replaced, even when it is empty, doesn't parse or fails
    validation.
12. **sb's own schema reader** (the maintainer, 2026-11-21, performance
    round 5, infra finding 1;
    [ADR-028](../decisions/ADR-028-own-schema-reader.md)): the schema
    files are read from saphyr-parser's events into the derived rules,
    in place of serde-saphyr, whose layer was a third of
    validate-config's work and of motd's check. Scalars resolve as
    serde-saphyr's did. Anchors, aliases, tags and merge keys are
    refused with an error naming the file and the line: Saltbox's
    schemas use none.
13. **Renamed and ignored variables** (the maintainer, 2026-12-08; the
    announcement-conditions spec's D11, D13, D16 and D20): validate-config's
    localhost.yml step reports old names from the roles' `renamed_from` as
    issues and two kinds of ignored or newly effective path keys as
    warnings, so `sb update`'s validation (ops spec, step 11) stops on a
    rename on the update that brings it. *The sidecar warning is
    superseded by decision 14.*
14. **The final role metadata format** (the maintainer, 2026-12-10; the
    announcement-conditions spec's D34, which supersedes D16 and D20):
    schema 1 is trimmed to `schema`, `instances`, `paths` (`folder` and
    `location`, or `shared_with` alone), `renamed_from` with `{name}`
    entries only, and `retired`. Schema 1 has no sidecars, so the
    warning for a sidecar's `<parent>_<id>_paths_folder` is removed, and
    without the `instance:` form so is the issue for an old name that
    now sets one instance: such a key is a valid override of that
    instance, with no warning or error.
