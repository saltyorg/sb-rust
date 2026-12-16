# ADR-039: the ownership walk is sb's own, by descriptor, not walkdir 3's Cursor

## Status

Accepted (the maintainer, 2026-12-16)

## Date

2026-12-15

## Context

`ensure_owner_recursive` gives the Saltbox trees to the Saltbox user, as
root. It walked them with walkdir 2.5, which lists and inspects each
entry by its whole path: a directory swapped for a symbolic link during
the walk is then listed, and its entries changed, through the link.

walkdir 3.1.1 adds `cursor::Cursor`, which walks by descriptor and gives
each entry's parent directory. It keeps one descriptor per level unless
`max_open` limits them. Its documentation for that limit
(`CursorBuilder::max_open`, walkdir 3.1.1 `src/cursor/traversal.rs`)
says that enforcing it closes directory streams, that the cursor then
opens subdirectories again by paths from the traversal root, and that "a
symlink inserted into an intermediate path component can redirect
traversal even when `follow_links` is disabled".

## Decision

- The walk is sb's own (`crates/host/src/owner.rs`, `Walk`), on rustix:
  the root opened once, each directory opened relative to its parent
  with `O_NOFOLLOW | O_DIRECTORY`, listed through that descriptor, and
  each entry inspected and changed relative to it (`statat`, `chownat`
  with `AT_SYMLINK_NOFOLLOW`).
- At most 32 listings are open at once. A listing closed past that is
  opened again from the root's descriptor with `openat2`,
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`, so no link is crossed.
- It gives walkdir 2.5's entries in walkdir 2.5's order, with its
  errors, and its tests compare the two. A directory removed or swapped
  before its listing is opened is skipped, and the walk goes on.

## Alternatives

- **walkdir 3.1 `Cursor` without `max_open`:** no reopening by path,
  but one descriptor per level of the tree, unbounded.
- **walkdir 3.1 `Cursor` with `max_open`:** bounded, but it reopens by
  path through any link swapped in, the case the walk exists to refuse.
- **walkdir 2.5 (before):** follows a directory swapped for a link
  mid-walk.

## Consequences

- sb keeps about 300 lines of walk and its tests in place of a
  dependency's.
- The walk is revisited if a later walkdir reopens closed listings
  relative to a held descriptor.
