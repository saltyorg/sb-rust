# ADR-036: announcement conditions resolve roles from Saltbox's role metadata

## Status

Accepted (the maintainer, 2026-12-08, with amendment 1 of the
announcement-conditions spec: its D11, D12, D14 and D15).

## Date

2026-12-08

## Context

A `role:` announcement condition must find where each configured
instance of a Saltbox or Sandbox role keeps its data, under the user's
instance names and appdata path, without running Ansible. The
approved spec did that from the roles' `defaults/main.yml`:

- it evaluated the Jinja in those defaults with a template subset;
- six run-time guards (`role_var.py`'s hash, the instance loop's shape,
  tasks or `vars/` setting paths, the `vars_plugins_enabled` line, the
  `all.yml` appdata lines) turned roles unknown when Saltbox changed
  under them;
- an Ansible oracle captured in sb's fixtures, and a daily drift job in
  sb's CI, checked that sb still agreed with Ansible.

A static resolver built that way matched Ansible on all 2,657 values of
103 invented cases (the platform note `saltbox-role-paths.md`). But it
reverse-engineered a layout no file declared, and every check that kept
it honest lived in sb, after the fact. whisparr's compatibility shim
already sat outside it.

At the same time, Saltbox and Sandbox were standardising their path
variables, and the maintainer asked for changes on their side rather
than workarounds in sb, with saltbox-lint enforcing the new format.

## Decision

- **Each role declares its instances and paths** in
  `roles/<role>/meta/saltbox_role.yml` (schema 1). Saltbox owns the
  format and publishes each version as a frozen file in its `schema/`.
  Saltbox's `saltbox_role_defaults` vars plugin turns the file into the
  variables Ansible uses, so it is the one source for both.
- **sb's resolver reads only that file and `localhost.yml`.** It
  implements schema 1 in its own types; a missing or malformed file, or
  another version, makes the role unknown, and its entries are shown.
  Variable names keep `role_var`'s scheme and key order.
- **No template library.** Users' values are literal text or bare
  `{{ var }}` references; anything else is unknown.
- **Verification moves to the corpus.** A conformance corpus of invented
  inventories runs through Ansible and through sb (`sb announcements
  resolve --json`) on every change in Saltbox's and Sandbox's CI, and in
  sb's. saltbox-lint enforces the layout the guards used to check. The
  run-time guards go, except the `all.yml` appdata lines; so do the
  captured oracle and the daily drift job.

## Alternatives Considered

### Keep reading role defaults (the approved spec)

- Pros: no change upstream; proven on 2,657 values.
- Cons: sb evaluates Jinja it doesn't own; six guards and a daily job to
  notice drift; whisparr and any future irregular role are unknown.
- Rejected: the maintainer chose a declared format over sb
  reverse-engineering one.

### Strict defaults enforced by lint, no new file

- Pros: no new file kind; Ansible unchanged.
- Cons: sb still parses defaults and their templates; the "standard
  line" is a convention, not a contract with a version.
- Rejected in favour of a file with a schema version both tools read.

### A record of what was deployed, written by each run

- Pros: answers "deployed", not "configured".
- Cons: needs every role to write it, and says nothing for a server not
  run since; a new mechanism in every role.
- Rejected: a larger change for a narrower gain.

## Consequences

- sb needs no template evaluation, no `role_var.py` hash and no drift
  job; the resolver is small enough to test fully on invented files.
- Until Saltbox's migration lands, every role is unknown to sb, so
  `role:` entries are shown to everyone.
- sb depends on a schema version: a newer one makes roles unknown until
  an sb release supports it, and saltbox-lint must support a version
  before Saltbox uses it.
- Removed roles keep their metadata in `roles_retired/`, so conditions
  on them still resolve.
- Renamed variables become validate-config errors, so sb 1.0.0 has to
  reach users before Saltbox's renames do.
