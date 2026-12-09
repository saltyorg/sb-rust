# ADR-037: sb no longer reads the announcements' legacy keys

## Status

Accepted (the maintainer, 2026-12-08, with the announcement-conditions
spec's D1 and D13).

## Date

2026-12-08

## Context

sb-go shows an announcement only when its `required_folder` is a
directory and its `required_file` exists and isn't one. sb's 1.0 release
candidates kept that gate, and tests pinned it.

The announcement-conditions spec gives entries a `conditions` key, which
says the same and more: several paths, patterns, negation, and, once
Phase B lands, a deployed role under any instance name and appdata path.
Two gates for one entry would need a rule for when they disagree, and
authors would keep writing the old one. sb-go ignores `conditions` and
reads only the legacy keys, so an entry can't be gated for both tools
with one key.

## Decision

- sb doesn't read `required_folder` and `required_file`. An entry with
  only them is shown to everyone; an entry with `conditions` is decided
  by them alone.
- The parser still accepts the keys, so a file that has them loads, in
  sb and sb-go alike.
- `sb announcements check` reports each as an error: "`<field>` is read
  only by sb-go; use `conditions`". A checked file carries none.
- Saltbox and Sandbox migrate their entries to `conditions` once users
  have moved to sb. Until then, sb-go users see migrated entries
  ungated, and sb users see unmigrated ones ungated.
- The tests that pinned the old gate are replaced by tests of the new
  behaviour, with the maintainer's approval and each removal's reason in
  the commit message (ADR-029).

## Alternatives Considered

### Keep the legacy keys as a fallback for entries without `conditions`

- Pros: an unmigrated entry stays gated in sb.
- Cons: two gates to document, test and keep in step with sb-go's;
  authors keep writing the old keys, and `check` can't steer them off.
- Rejected: the files have two authors, both migrating; a fallback would
  outlive its use.

### Translate the legacy keys into `conditions`

- Pros: no entry changes what it shows.
- Cons: the same two forms in the files, and a silent rewrite of what an
  author wrote.
- Rejected: migrating the files is a one-time edit that `check` enforces.

## Consequences

- Until Saltbox and Sandbox migrate, an entry gated only by the legacy
  keys is shown to every sb user, including users without the folder or
  file it names.
- `check` fails a file that still has the keys, so an author who checks
  the file finds an unmigrated entry before it ships.
- MIGRATING.md and the CHANGELOG say so; the ops spec lists it among the
  differences from sb-go.
