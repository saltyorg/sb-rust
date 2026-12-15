# ADR-038: The run log is opened on its directory's descriptor

## Status

Proposed (2026-12-15); awaits the maintainer's acceptance.

## Date

2026-12-15

## Context

The run log is `/var/log/sb/sb.log` (capability map, decision 11). Until
1.0.0 sb checked the directory by its path (owner, mode, contents),
made it root-only by its path, and handed the path to tracing-appender's
`RollingFileAppender`, built with `Rotation::NEVER`
(<https://docs.rs/tracing-appender/0.2.5/tracing_appender/rolling/struct.Builder.html>).
The appender opens `<dir>/sb.log` by path with `OpenOptions::append` and
`create`, following any link (tracing-appender 0.2.5 `rolling.rs`,
`create_writer`), and offers no way to open the file from a descriptor.

So a root run followed links twice: at the directory, between the check
and the open, and at `sb.log` itself. A link at `sb.log` to another file
would have had that file appended to as root. Root may still make
`/var/log/sb` a link on purpose (another disk), and that has to keep
working.

## Decision

- `RunLog::open` refuses a directory name with a `..` in it (the link
  before it would be followed unchecked), and looks at the directory,
  its name without a trailing separator, without following a link. A
  link is followed only when the user running sb owns the link itself;
  another user's link is refused, and the link is looked at again after
  the open: one replaced in between (another link, or no longer the
  user's own) is refused. A directory is opened with `O_NOFOLLOW`.
  Anything else is refused.
- Every later step works on that one descriptor: the owner check
  (`fstat`), the listing of its entries before a lock-down (rustix's
  `Dir::read_from`; each entry a regular file of the running user with
  one of sb's log names), the lock-down (`fchmod` to 0700), and a second
  listing after it, since nothing can be added once it is 0700.
- `sb.log` is opened on the descriptor with
  `openat(O_WRONLY|O_CREAT|O_APPEND|O_NOFOLLOW|O_NONBLOCK|O_NOCTTY|O_CLOEXEC, 0644)`
  (<https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html>) and must be a
  regular file of the user running sb with one link: a hard link at that
  name would hand the records to whatever file it names. `O_NONBLOCK`
  keeps a FIFO at that name from holding the open (ENXIO without a
  reader); a regular file's writes ignore it.
- The opened `File` is tracing-subscriber's writer: tracing-subscriber
  implements `MakeWriter` for `File`, each record one unbuffered write
  through `&File`
  (<https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/fmt/writer/trait.MakeWriter.html>).
  tracing-appender is no longer a dependency.

## Alternatives Considered

### Keep tracing-appender and check `sb.log` before building it

- Pros: no change of writer.
- Cons: the appender still opens by path, after the check, so a link put
  there in between is followed; it can't be given a descriptor.
- Rejected: the check can't close the window the open leaves.

### `Mutex<File>` as the writer

- Pros: tracing-subscriber's documented writer for a shared file.
- Cons: its `make_writer` panics on a poisoned lock, and the appender
  never serialised writers: it wrote through a shared `&File`.
- Rejected: `File`'s own `MakeWriter` keeps the appender's behaviour
  (concurrent appends through `&File`, no buffer, nothing to flush at
  exit) without the lock.

## Consequences

- The log is written as before: one file, never rotated by sb, appended
  to, each run opening it afresh, so Saltbox's logrotate rule needs no
  change (docs/platform-notes/logrotate.md).
- A root `/var/log/sb` that links to another directory still works, and
  its target is made root-only as a directory would be. Another user's
  link at that name, and an `sb.log` that is a link, are refused with a
  warning, and sb runs without a log.
- The owner check covers the final link at the moment of the lstat.
  Further links in the chain it points through aren't checked (an
  admin's link to a path with links of its own keeps working, which
  `openat2`'s `RESOLVE_NO_SYMLINKS` would refuse). A window remains
  between the two looks at the link: a writer of its parent directory
  (`/var/log` is group-writable for syslog, without the sticky bit) that
  swaps the link and puts the original back before the second look is
  not seen. The descriptor checks that follow bound what such a swap can
  reach: the directory opened must belong to the user running sb, and
  is either 0700 already or holds only sb's logs before it is made 0700,
  and `sb.log` in it must be that user's, with no other name.
- The capability map's logging row names tracing-subscriber's `File`
  writer in place of tracing-appender.
