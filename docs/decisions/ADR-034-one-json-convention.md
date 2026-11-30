# ADR-034: one `--json` convention, and no plain mode

## Status

Accepted (the maintainer, 2026-11-30).

## Date

2026-11-30

## Context

Seven commands had `--json` before 1.0.0: `version`, `docker ps`,
`validate-config`, `list`, `motd`, `fact get` and `fact list`. All
printed one compact line, never coloured, and left stdout empty on a
fatal error. They differed in two ways:

- `docker ps` and `fact list` printed a bare array with no `schema`;
  `validate-config`, `list` and `motd` were objects with `"schema": 1`;
  `version` and `fact get` were objects without one. A bare array can
  carry neither a version nor its errors.
- A partial failure showed three ways: inside the document
  (validate-config's `outcome: failed`, `list`'s `errors`, motd's
  `state: error`), or only on stderr with the rest on stdout
  (`docker ps`'s failed inspects).

The one machine consumer in public Saltbox code is its CI reading `sb
version --json | jq .uv_version`; sb's self-update and release workflow
read `version --json` too. No public source asks for `--plain`, field
selection or pretty output. 1.0.0 is unreleased, so a shape change now
reaches only release-candidate testers.

motd's values were built as `serde_json::Value` objects, whose map is a
`BTreeMap` by default, so their keys printed sorted, not in the order
the motd spec's table gives.

## Decision

- **Every `--json` is one JSON object with `"schema": 1` first**
  (cli-core spec, `--json`). `docker ps --json` becomes
  `{"schema":1,"containers":[…],"errors":[…]}` and `fact list --json`
  `{"schema":1,"facts":[…]}`; `version --json` and `fact get --json`
  gain `schema` and keep every other key. Within a schema, fields are
  only added; `schema` rises per command for a change that would break
  a reader.
- **Partial failure is reported inside the document**, as a per-item
  outcome or an `errors` list, with the human text still on stderr and
  the exit code the command's own. A fatal error leaves stdout empty.
- **`--json` on `docker start`, `stop` and `restart`**, from what today's
  controller reports (docker spec, decision 17).
- **No `--plain` mode:** `--json` is how scripts read sb; the bordered
  tables stay for people.
- **motd's value keys keep their written order** through serde_json's
  `preserve_order` feature, set in the workspace's dependency so every
  crate's `Map` is the same `IndexMap` in every build (a feature unifies
  across the build, <https://doc.rust-lang.org/cargo/reference/features.html#feature-unification>;
  serde_json's `Map` docs, <https://docs.rs/serde_json/1.0.154/serde_json/struct.Map.html>).
  Where sb copies Go's `json.Marshal`, which sorts a map's keys (motd's
  `--generate-config` examples, Traefik's router errors), it sorts first
  with `Value::sort_all_objects`, the method serde_json documents for
  that. A map keyed by an app's own text (a queue's statuses) is sorted
  with `Map::sort_keys`.

## Alternatives Considered

### Keep the shapes, document "`schema` wherever the top level is an object"

- Pro: no change for anyone.
- Con: a bare array can never carry a version or its errors, so
  `docker ps` could never report a failed inspect in its JSON.
- Rejected: the change is cheapest before 1.0.0.

### JSON Lines for lists (Docker's `--format json`)

- Pro: streams, and greps line by line.
- Con: no envelope for a version or errors, and unlike the commands
  that print objects already.
- Rejected: one shape for every command, so no command has to move
  from one to the other later, which would break its readers.

### Errors as JSON on stderr

- Rejected: a script then reads two streams, and stderr also carries
  the steps and the error block people read.

### A `--plain` (tab-separated) mode, or one chosen when piped

- Con: a third format to keep stable; chosen when piped it would break
  the support pastes, which are piped `sb docker ps` output.
- Rejected: no consumer asks for it; `--json` with jq covers scripts.

### Typed structs for motd's values

- Pro: the order is each struct's declaration, checked by the compiler,
  with no feature that reaches other crates.
- Con: about thirty values across the sections and providers rewritten,
  and `--share`'s masking of every string, keys included, rewritten for
  each type, where today it walks one `Value`.
- Rejected: `preserve_order` keeps the values and the masking as they
  are; its reach into other crates is covered by the sorts above and
  each crate's tests (an `IndexMap`'s equality ignores order, so
  comparisons and cache.json's "unchanged" check are unaffected).

## Consequences

- Release-candidate testers' scripts that read `docker ps --json` or
  `fact list --json` as arrays change once (`.containers[]`,
  `.facts[]`); the CHANGELOG says so.
- The shared contract test (`crates/sb/tests/json_contract.rs`) runs
  every `--json` command, so a new one, or a change to one, is held to
  the convention.
- `version --json`'s readers are unaffected: Saltbox's CI and the
  release workflow read keys with jq, and self-update reads `version`
  and `channel` by name, ignoring other keys (1.0.0-rc.3's reader too,
  checked by an rc.3 build updating itself to a binary that prints
  `schema`).
- Every `serde_json::Map` in sb keeps insertion or source order, so a
  new place that needs sorted keys sorts them itself.
