# ADR-039: the ownership walk is sb's own, by descriptor, not walkdir 3's Cursor

## Status

Accepted (the maintainer, 2026-12-16); amended 2026-12-20 (see
Amendments)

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
  dependency's, and since 2026-12-20 about 200 more that share it among
  threads.
- The walk is revisited if a later walkdir reopens closed listings
  relative to a held descriptor.

## Amendments

### 2026-12-20: four threads walk a root (the maintainer)

The walk of a Saltbox host's trees is system calls, one entry after the
other, in every update. A call's roots still come one after the other;
within one, a thread with nothing to do takes over a directory another
thread just reached.

- **What changes hands is the open directory.** The thread that reached
  it opens it, relative to its parent's descriptor with the same flags,
  and the other thread's walk is rooted at that descriptor: no path is
  opened again, a listing closed past the limit is opened again beneath
  that descriptor, and a link swapped in meanwhile leads nowhere. An
  entry that vanished or was swapped before is skipped as before. A
  directory moved elsewhere after it was handed over is still finished,
  as one whose listing was open was before.
- **The limit of 32 listings holds for all of a call's threads together
  (an update's two checkouts are walked by a call each, maybe at
  once):** eight each, and a directory is handed over only to a thread
  that waits for one, so none is opened to lie in a queue. Beside them,
  as for the one walk before, each thread holds its walk's root and, for
  a moment, a listing being opened. Listings more than eight levels deep
  are now closed and opened again where it took 32 before, so a
  directory moved out of the tree at that moment (`EXDEV` from
  `RESOLVE_BENEATH`) is skipped too, as one that vanished.
- **The order is no longer fixed,** but a directory is still changed
  before what it holds. One thread's walk keeps walkdir's order and
  errors, and its comparison; the tests check that the threads change the
  same entries, each once, as one thread does.
- **The first error stops every thread** and is the call's. Entries that
  one thread would have reached only after it may be changed by then, and
  which of two errors comes first can vary. A run without an error ends
  as before, with the same count for each root in the run log (two names
  of one inode may be counted as two, when two threads reach them at
  once).

Over an invented tree of 49,000 entries in three roots, 13 levels deep,
all with the right owner: 169 to 215 ms with one thread, 72 to 88 ms with
four. With every entry to change: 499 to 691 ms, 171 to 355 ms. Why
not more threads: eight would leave each a share of four listings, and
python-env's verify settled on four over a venv's files.

Why not a crate's parallel walk: ignore 0.4's lists each directory by its
path (`src/walk.rs`, `read_dir`), the case the walk exists to refuse.
