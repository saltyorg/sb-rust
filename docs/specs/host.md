# Spec: `host` (approved 2026-11-08)

Module of the approved capability map (`host`): what sb needs to know about,
and change on, the machine it runs on. That covers the setup checks, disk
space, apt, file ownership and the systemd service list. The build order
puts `host` next (step 2, ahead of `repo` and `release`). The crate already
holds the supported-release check every command runs first (cli-core spec,
startup step 1). This spec covers the rest of the module, its shape and
its tests.

The behaviour comes from sb-go 35a7acc (2026-10-28), package `host/`
(apt.go, ownership.go, systemd.go, system.go, ubuntu.go). Two pieces are
left out: benchmark.go and the journal log stream (Scope).

## Assumptions

1. **All children go through exec** (exec spec). host builds
   `sb_exec::Cmd` values:
   - read-only queries use `capture`;
   - apt uses `stream` into the caller's term-ui `Step`.

   host draws nothing and spawns no process of its own. It returns errors
   and never prints. exec's decision 4 (maintainer, 2026-11-04) named
   "apt progress" as `pty`'s first user. No apt call here needs a
   terminal: with `DEBIAN_FRONTEND=noninteractive` and a non-tty stdout,
   apt prints plain lines. So exec's decision 4 is amended (decision 7):
   `pty`'s first user moves to a later module.
2. **No `-v` and no verbose flag.** The maintainer chose no `-v` for docker
   (2026-11-06), and the runner's step already shows the output tail and
   logs every line. sb-go's `verbose` parameters become step output and
   run-log records:
   - apt's streamed output;
   - the "installed successfully" lines;
   - the file dumps in `AddAptRepositories`.

   Inside sb-go's `Task.RunStreaming`, executor.go:572-577 already forced
   apt output into the task pane whatever `verbose` said, so this keeps
   sb-go's visible behaviour.
3. **Library calls replace children where the answer is a syscall:**
   - `rustix::system::uname().machine()` replaces `uname -m`. The
     workspace rustix gains its `system` feature.
   - `rustix::fs::statvfs` replaces `unix.Statfs`. Its `fs` feature is
     already on.
   - `std::os::unix::fs::lchown` replaces `os.Lchown`.
   - `walkdir` 2.5 replaces `filepath.WalkDir`, with
     `follow_links(false)` and `follow_root_links(false)`. walkdir follows
     a symlinked root by default. sb-go's WalkDir lstats the root and
     doesn't descend.
     *Amended 2026-11-20 (performance round 3, ops finding 2):* the walk
     is std's `read_dir` with each entry's `DirEntry::metadata` (on
     glibc Linux a `statx` or `fstatat` relative to the directory already
     open: std's source, not its docs; on musl an `lstat`), in walkdir's
     order and with its errors, entry for entry (walkdir's `metadata` is
     an `lstat` of the whole path: 28-40% more instructions over a venv).
     walkdir stays the reference its tests compare against.
     *Amended 2026-12-15:* the walk holds descriptors, not paths: the
     root is opened once, each directory below it is opened relative to
     its parent with `O_NOFOLLOW` and `O_DIRECTORY` and listed through
     that descriptor, and each entry is inspected and changed relative to
     it (rustix's `openat`, `Dir`, `statat` and `chownat` with
     `AT_SYMLINK_NOFOLLOW`), so a directory swapped for a link mid-walk is
     never followed. A listing closed past the open-listing limit is
     opened again from the root's descriptor with `openat2`,
     `RESOLVE_BENEATH` and `RESOLVE_NO_SYMLINKS`; its failure is one
     error naming that directory. A directory removed, or swapped for a
     link or for something else, before its listing is opened is skipped
     as a vanished entry is, and the walk goes on. walkdir 3.1's `Cursor`
     walks by descriptor too, but past its `max_open` it opens again by
     path (ADR-039).
     *Amended 2026-12-20 (the maintainer):* four threads walk a root. A
     thread with nothing to do takes over a directory another one just
     reached and opened as above: its descriptor changes hands, never its
     path. At most 32 listings are open in all for each call. Entries are changed in no
     fixed order, a directory before what it holds; a directory moved out
     of the tree while its listing is opened again is skipped as a vanished
     one is; the first error stops every thread and is returned, and
     entries after it in the walk's old order may be changed by then
     (ADR-039).
     A hard link in a tree is changed as any regular file is: its inode
     is shared, so every name for it changes owner, the ones outside the
     tree included, as with sb-go's `lchown` and any recursive `chown`.
     That is acceptable: the trees are the Saltbox user's own, and with
     `fs.protected_hardlinks` (on by default on Ubuntu) a user can make a
     hard link only to a file it owns or can read and write, so the walk
     can't be led to hand over a file the user had no access to.
4. **The service list's facts come from systemctl's JSON output**
   (proto-logs, maintainer-reviewed 2026-10-29), not sb-go's parsing of
   human-readable columns. Times are read with `--timestamp=utc`
   (`Thu 2026-01-15 09:30:00 UTC`), which avoids sb-go's locale and
   time-zone parsing: systemd writes the weekday in English whatever the
   locale (`format_timestamp`, src/basic/time-util.c, v249) and the time
   in UTC, so one fixed format is parsed, with jiff. systemd 249 (22.04)
   rejects `--timestamp=unix` ("Invalid value: unix"); the `unix` style
   came with v251 (systemd's v251 NEWS). *Amended 2026-11-13 (module
   build, M2), from this assumption's intent: one code path, no version
   probe.* The
   texts motd shows stay sb-go's (motd/systemd.go). proto-logs' picker status
   rule belongs to the picker in `tui`, not here.
   *Amended 2026-11-28 (the maintainer's decision,
   [ADR-032](../decisions/ADR-032-systemd-over-d-bus.md)): the facts come
   from systemd's manager over D-Bus, its documented stable interface
   (https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.systemd1.html),
   through zbus and zbus_systemd's typed proxies, not from systemctl.
   Times are D-Bus's microseconds since the epoch, so nothing is parsed;
   0 is no time. logind's sessions, for motd's User Sessions, come the
   same way (`logind`, below).*
5. **The supported lists stay in host:**
   - the runtime list (22.04, 24.04, 26.04), already here;
   - setup's list (24.04, 26.04).

   Both are sb-go's `layout.go` values.

## Objective

One crate answers the host questions for every later module:

- **setup** (`ops`): its checks.
- **setup and gha** (`ops`): apt, repositories included, and ownership.
- **update** (`ops`): disk space.
- **install** (`ansible`): the LXC and disk-space checks.
- **python-env:** apt and ownership.
- **repo:** recursive ownership after a reset.
- **motd and tui:** the systemd service list; tui reads it again every
  5 s while its picker shows. *Amended 2026-11-13 by the tui spec.*

Every answer carries sb-go's texts, so a user who knows sb-go's errors sees
the same ones. Every child has a timeout or a stated reason for none, and
stops on Ctrl-C through exec.

### Release checks (ubuntu.go, system.go)

- **`check_support()`:** already built. It uses the runtime list and
  sb-go's three error texts.
- **`check_setup_support()`:** uses setup's list. Its error reads
  `UNSUPPORTED OS - Install cancelled: <cause>. Supported OS versions:
  24.04, 26.04`.
- **`ubuntu_release()`:** os-release's `VERSION_ID` through sysinfo, as
  sb-journal's `Release` (journal spec, assumption 2). It serves
  python-env's deadsnakes rule (`22.04` only) and replaces sb-go's
  `ParseOSRelease` caller. A missing `VERSION_ID` gives
  `UbuntuReleaseError::NoVersion`, with `check`'s text; one that names no
  supported release gives `UbuntuReleaseError::Unsupported`, carrying
  sb-journal's `ReleaseError`.

### Setup checks (system.go)

| Check | How | Passes | Errors (sb-go's texts) |
|---|---|---|---|
| `check_architecture` | `uname(2)` machine | `x86_64` | `UNSUPPORTED CPU Architecture - Install cancelled: <arch> is not supported. Supported: x86_64` |
| `check_lxc` | `systemd-detect-virt -c`, capture, 5 s | a non-zero exit with output `none`; or success with any container other than `lxc` (compared lowercased) | `UNSUPPORTED VIRTUALIZATION - Install cancelled: Running in an LXC container is not supported`; otherwise `could not detect virtualization using systemd-detect-virt: <cause>, output: <out>` |
| `check_desktop` | the installed-state query of `ubuntu-desktop` (below) | not installed | `UNSUPPORTED DESKTOP INSTALL - Install cancelled: Only Ubuntu Server is supported`; a failed query gives `unexpected error checking for desktop environment: <cause>` |

The output that `check_lxc` matches is stdout and stderr together, as in
sb-go.

sb-go's desktop check used `dpkg -l`. That command also exits 0 for a
package dpkg only remembers (`un`, `rc`). So an Ubuntu Server that once had
the desktop removed is refused. sb-rust asks for the installed state
(difference 2). sb-go's `dpkg command failed with unexpected exit code`
text has no counterpart: dpkg-query's failures arrive as the query error.

### Disk space (system.go)

`check_disk_space(paths)` resolves each path to its nearest existing
ancestor, then checks each filesystem once, de-duplicated by `f_fsid`.

- **Walking up:** only a path that isn't there (a dangling link
  included) walks up to its parent. A lookup that fails otherwise (a
  symlink loop, a permission error, a file where a folder on the path
  belongs (ENOTDIR), a failing mount) is unreadable, not absent: `unable
  to check disk usage for <path>: <cause>`, naming the path it failed
  on, and no parent is measured (difference 15; the maintainer,
  2026-12-13).

- **Free space:** `f_bavail × f_frsize`. sb-go multiplied by `f_bsize`.
  The two are equal on ext4 and xfs, and `f_frsize` is the POSIX unit
  (difference 10).
- **Used:** sb-go's formula, `(f_blocks − f_bavail) / f_blocks × 100`.
  This is not df's formula, and the message depends on it.
- **Fails when** free space is under 2 GiB, with `INSUFFICIENT DISK SPACE
  - Install cancelled: <path> is <n.n>% full (<size> free). Free up space
  on <path> before continuing`.
- **Sizes** use sb-go's `formatBytes`: `N B`, or `%.1f` in KiB up to EiB.
- **Other errors** nest as sb-go's do: `unable to check disk usage for
  <path>: <cause>`. Zero blocks gives `unable to check disk usage for
  <path>: filesystem stats for <path> reported zero blocks`.
- **The run log** gets each filesystem's total, free and used space, and
  each skipped duplicate. sb-go printed these as debug lines.
- **`disk_space_error(path)`** builds the failure text with 100% and 0
  free, for install's hidden `--force-disk-full`.
- **`free_space(path) -> u64`:** the `f_bavail × f_frsize` of the path's
  nearest existing ancestor, which `check_disk_space` uses and bench
  calls. *Amended 2026-11-13 by the ops spec.*

### apt (apt.go)

**The policy.** Every apt-get call is `apt-get -o
Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold <args>`.

- **Environment:** `DEBIAN_FRONTEND=noninteractive` and
  `NEEDRESTART_MODE=l` are added to the inherited environment.
- **Output:** streamed into the caller's step.
- **Errors:** exec's, carrying apt's own messages.
- **Lock wait:** `install`, `remove` and `autoremove` also get
  `-o DPkg::Lock::Timeout=240` (decision 3).

**The installed-state query (`installed_within(name, limit)`).** Runs
`dpkg-query -W -f=${db:Status-Abbrev} <name>` (capture, 5 s for
`check_desktop`, sb-go's timeout there; its 10 s public form,
`package_installed`, went with python-env's libpq-dev check,
2026-11-21).
- True only for `ii`.
- Exit 1 means unknown or not installed: false.
- Any other failure gives `query package <name>: <cause>`.

**`install(step, packages)`.** Runs `install -y <packages>`.
- Error: `failed to install packages '<a, b>': <cause>`.
- No timeout. An install's length depends on the packages and the mirror,
  and Ctrl-C still stops it.

**`remove(step, packages)` and `autoremove(step)`.** Run `remove -y
<packages>` and `autoremove -y`, python-env's deadsnakes cleanup. No
timeout, for the same reason as `install`.

**Two read-only apt queries for python-env's deadsnakes cleanup.**
*Amended 2026-11-13 by the python-env spec (H2).*
- `package_list()`: `dpkg-query -W
  -f=${binary:Package}\t${source:Package}\t${db:Status-Abbrev}\t${Version}\n`
  (capture, 10 s), returned as rows of four fields. Error: `list
  packages: <cause>`.
- `package_policy(name)`: `apt-cache policy -- <name>` (`--` so a name is
  never read as an option; capture, 10 s, with
  `LC_ALL=C` so the `***` and origin lines parse whatever the locale),
  returned as text; python-env parses it. Error: `query package policy
  <name>: <cause>`.

**`remove_sources_mentioning(needle, backup, run_id) -> Result<Vec<PathBuf>, _>`.**
*Amended 2026-11-13 by the python-env spec (H3).* Moves each regular
file directly in `sources.list.d` (on host's `/etc/apt` root field) whose
content contains `needle`, and (amended 2026-11-15) each symlink there
whose target's content does, out of it, into a root-only
`/var/backups/sb/<backup>/<run id>/`, and returns what it moved: each
file's new path in that directory, in name order, so the caller has the
count and the directory for its step line. `backup` is a `&'static str`
folder name, never input (python-env passes `deadsnakes`); `run_id` is
the run log's (cli-core's `RunLog::id()`; host isn't given the run log,
as for `add_repositories`), letters and digits. An empty `needle` and a missing
`sources.list.d` move nothing. "Contains" ignores ASCII case, as
sb-go lowercases a source's text (*amended 2026-11-15, module build
M20*). A symlink is moved, as a link, when
its target's content contains `needle`: apt reads the target, so a
symlinked list left in place would stay active. The link is read with
`readlinkat` through the handle; its target (a relative one resolved
against `sources.list.d`, as the kernel resolves it for apt) is opened
`O_PATH | O_NOFOLLOW` through the handle, which opens nothing, and
`fstat`ed; only a regular file is reopened read-only through that
handle, and at most 1 MiB of it read (a larger target fails before
anything moves: it may live outside the root-only directory). The
target is never opened for writing and never moved.
A link that reaches no regular file in that one step (dangling, a link
to another link, to a directory or anything else) is left alone, as is
a subdirectory. *Amended 2026-11-15 (maintainer, module build
follow-up "Before M20"); `O_NOFOLLOW` binds the target's last
component, so a directory link on its path resolves as it does for
apt.* It uses the same fenced directory handles and folder scheme
as `add_repositories`' cleanup (ops spec decisions 5 and 28): both
directories are fixed paths (the root arguments exist for tests only);
`sources.list.d` is opened `O_DIRECTORY | O_NOFOLLOW` and refused when
it is a symlink, not root's, or group- or world-writable, and so are
`/var/backups/sb` and `<backup>` (created 0700 when missing); the run's
directory is created 0700 with `mkdirat`, exclusively, only when there
is something to move; each entry is `lstat`ed and read through the
handle and moved with `renameat` between the two handles, and across
filesystems (`EXDEV`) copied with its bytes and mode, synced, then
unlinked through the handle. Each name is logged before it moves
(difference 14).

**`sources_mentioning(needle) -> Result<Vec<PathBuf>, SourcesError>`.**
*Added 2026-11-15 (maintainer, module build follow-up "Before M20").*
Read-only: the entries `remove_sources_mentioning` would move, by the
same rule (regular files and symlinks, the same one-link reading of a
target) through the same checked `sources.list.d` handle, returned as
their paths in `sources.list.d`, in name order. Nothing is created or
moved. An empty `needle` and a missing `sources.list.d` name nothing; a
refused directory gives `refusing to clean <dir>: <reason>`, and an
entry that can't be read `error reading <path>: <cause>`. python-env
re-checks with it after its cleanup and `update_lists` (a second
`remove_sources_mentioning` under the same run id would be refused,
the run's backup directory already existing).

**`update_lists(step)`.** Runs `update` with retries.
- *Added 2026-11-20 (performance round 3, ops finding 5), removed
  2026-11-21:* a record of whether `update_lists` succeeded in the run
  (`lists_refreshed()`, `sharing_lists_with(other)`), read only by
  python-env's libpq-dev install, which is gone (python-env decision
  26); so is `package_installed`, the desktop check keeping its own
  query.
- **Attempts:** up to 3, each with a 2 min timeout.
- **Retry when** the attempt timed out, or its stderr (`Streamed`'s
  stderr tail, as sb-go matched `RunVerbose`'s stderr) names one of:
  - `Mirror sync in progress`
  - `File has unexpected size`
  - `Hashes of expected file`
- **Delays:** 5 s, then 10 s.
- **Ctrl-C:** an interrupted attempt is never retried.
- **Texts:** sb-go's.
  - Errors: `failed to update package lists: <cause>` and `failed to
    update package lists: context cancelled during retry: <cause>`.
  - Retry lines: `apt-get update timed out after 2m0s (attempt n/3),
    retrying in 5s...` and `apt-get update failed (attempt n/3), retrying
    in 5s due to transient mirror sync error...`, in Go's duration
    format.
- **Lock:** `update` locks `/var/lib/apt/lists/lock`, which
  `DPkg::Lock::Timeout` doesn't cover. An attempt that fails on apt's
  `Could not get lock /var/lib/apt/lists/lock` text waits 5 s and tries
  again, within the same 240 s budget as the dpkg lock, outside the 3
  mirror attempts (decision 5).

**`add_repositories(step, run_id)`.** Used by setup and gha. `run_id` is the run log's id (cli-core's `RunLog::id()`; host isn't given the run log), naming the backup directory; it must be a plain name (letters and digits). It reads the codename
from `lsb_release -sc`'s stdout only (capture, 5 s; error `error getting
Ubuntu release codename: <cause>`). Then it applies sb-go's release rules
on a given root:

- **Accepted codenames:** `jammy` (legacy `sources.list`), and `noble` or
  `resolute` (DEB822). Any other codename fails before anything changes:
  `unsupported Ubuntu release: <x>`.
- **Cleanup:** clears every entry in `sources.list.d`; on DEB822
  releases it keeps `ubuntu.sources`. The entries are moved into a
  root-only `/var/backups/sb/apt-sources/<run id>/`, not deleted. Both
  directories are fixed paths (the function's root arguments exist for
  tests only). `sources.list.d` is opened with `O_DIRECTORY |
  O_NOFOLLOW`; a symlink, or a directory not owned by uid 0 or
  writable by group or others, fails before anything is moved
  (`refusing to clean <dir>: <reason>`), and so do `/var/backups/sb`
  and `apt-sources` (created 0700 when missing); the run's directory is
  created 0700, exclusively, only when there is something to move.
  Each entry is `lstat`ed through the handle and moved with `renameat`
  between the two handles, so a link is moved, never followed; across
  filesystems (`EXDEV`) it is copied, synced, then unlinked through the
  handle. A subdirectory fails, as in sb-go (`error removing <p>:
  <cause>`). The names are logged before they move, and the step
  reports their count and the backup directory (ops spec decisions 5
  and 28; difference 13). *Amended 2026-11-13 by the ops spec.*
- **jammy:** appends the four archive lines to `sources.list` and rewrites
  it without blank or duplicate lines.
- **DEB822:** writes `ubuntu-archive.sources` (sb-go's exact content), but
  only when `ubuntu.sources` doesn't already name `archive.ubuntu.com` or
  `security.ubuntu.com`.
- **Saving:** files are written through `tempfile` (stack table: atomic
  saves, keeping owner and mode).
  - New files get 0644.
  - A symlinked `sources.list` is written at its target.
  - The temporary file is created in the same directory under a name apt
    ignores silently (`Dir::Ignore-Files-Silently`; the plan checks the
    pattern against apt's source).
  - sb-go truncated in place (difference 8).

**Waiting for the dpkg lock (decision 3).** sb-go polls
`/var/lib/dpkg/lock-frontend` with `flock`. apt and dpkg hold it with an
`fcntl` record lock, and on Linux the two kinds don't see each other. So
sb-go's wait goes straight on, and apt-get then fails if
unattended-upgrades holds the lock.

`DPkg::Lock::Timeout=<seconds>` makes apt retry the frontend lock once a
second, printing `Waiting for cache lock: <holder>`. Source, apt 2.4.13
and main:
- `GetLockMaybeWait` in apt-pkg/deb/debsystem.cc waits only when the
  timeout is non-zero and a progress object is given.
- `install` and `remove` pass one: `CacheFile::OpenForInstall()` opens
  with an `OpTextProgress` (apt-private/private-cachefile.h).

The 240 s is about sb-go's intended total for its 24 attempts. sb-go's
texts `failed waiting for apt lock`, `context cancelled while waiting for
apt lock` and `timed out waiting for apt lock after 24 attempts` go away.
apt's own `Could not get lock …` / `Unable to acquire the dpkg frontend
lock …` replace them (difference 1).

The plan's first apt task verifies this on a real host and records it in
`docs/platform-notes/apt.md`:
- **Method:** `install -y` of an installed package, as root, under the
  resource cap, against a lock the test holds itself, with `-o
  Debug::Locking=1`.
- **Why not `apt-get -s`:** it sets `Debug::NoLocking` and never waits.
- **Also checked:** whether the waiting line arrives with `\r` updates on
  a non-tty, which `Step` shows at the next line (exec spec).

Until it is verified, the code marks difference 1 UNVERIFIED.

### Ownership (ownership.go)

- **`ensure_owner(user, paths)`:** for each path, `lstat`, then `lchown`
  to the user's uid and primary gid when either differs.
  - A missing path is skipped.
  - An empty or unknown user skips everything, as in sb-go.
  - A symlink itself is changed, never its target.
- **`ensure_owner_recursive(user, paths)`:** the same over a walk
  (assumption 3).
  - The roots are walked one after the other, each on four threads; the
    first error ends the call.
  - A missing root is skipped.
  - A symlinked root changes only the link.
  - An entry that disappears mid-walk is skipped, and the walk goes on.
    sb-go ended the whole walk silently there (difference 11).
- **User lookup:** `nix::unistd::User::from_name` (decision 2), with
  nix's `user` feature, at 0.31 (*amended 2026-11-18, the maintainer*:
  first the 0.28 portable-pty linked, so no second copy; since exec
  decision 15 portable-pty is in test builds only, so the binary has
  nix 0.31 alone and test builds carry both). glibc's `getpwnam_r` goes
  through NSS (`/etc/nsswitch.conf`, `files` first on Ubuntu), as every
  other program on the host does (ADR-020; musl's read `/etc/passwd` and
  asked nscd only if one ran). sb-go's pure-Go lookup reads `/etc/passwd`
  alone. With `files` first they agree on every user in `/etc/passwd`;
  glibc can also find a user that only systemd-userdb knows, which sb-go
  can't.
- **Errors** nest as sb-go's do:
  - `look up user <u>: <cause>`
  - `inspect ownership of <p>: <cause>`
  - `set ownership of <p>: <cause>`
  - `set recursive ownership of <root>: set ownership of <p>: <cause>`
- **The run log** gets the count of entries changed per root, not each
  path: `/srv/git/saltbox` holds thousands.

### systemd services (systemd.go)

*Amended 2026-11-13 by the tui and motd specs.*

`services(filters, token)` returns one record per matching service unit.
Each record holds:
- the name;
- the active and sub state;
- the unit-file state;
- when the unit entered its active state;
- when the unit last changed state (`StateChangeTimestamp`), for the log
  picker's "failed 2h ago" (tui spec);
- its timer, when one exists: the timer's active and sub state, and its
  next run.

**Matching.** sb-go's filters: the prefix `saltbox_managed_` and the exact
name `docker`. `with_additional(names)` adds motd's configured names, with
`.service` stripped. A configured name that matches no loaded unit or
unit file is left out, as sb-go leaves out `not-found` units. The result
is sorted by name, without duplicates, and `not-found` units are dropped.

*Amended 2026-11-28 (ADR-032): how it is read, over D-Bus.* One
connection to the system bus (`DBUS_SYSTEM_BUS_ADDRESS`, else
`/var/run/dbus/system_bus_socket`, as zbus and sd-bus find it), then two
rounds, each limited to 10 s, at most 20 s in all, and each ended by the
caller's token:
1. `org.freedesktop.systemd1.Manager.ListUnitsByPatterns([], patterns)`
   with the `.service` and `.timer` patterns below, beside
   `ListUnitFilesByPatterns([], patterns)` with the `.service` ones (the
   calls `systemctl list-units --all` and `list-unit-files` make; a unit
   file's name is its path's last part). Connecting is part of this
   round.
2. At once: each selected matched unit's `ActiveEnterTimestamp` and
   `StateChangeTimestamp` (`org.freedesktop.systemd1.Unit`), on the
   object path the listing gave (a unit only on disk, not loaded, has
   neither, as `show` gave `n/a`); and each matched service's timer's
   `Triggers`, `NextElapseUSecRealtime` and `NextElapseUSecMonotonic`.
   A timer's next run is systemctl's `calc_next_elapse` from
   `list-timers`: with a monotonic time set (not 0 or `UINT64_MAX`), the
   realtime now plus its distance from the monotonic now, the earlier of
   that and the realtime time when that is set too; else the realtime
   time (src/systemctl/systemctl-list-units.c at v249, v255 and v259:
   https://github.com/systemd/systemd/blob/v255/src/systemctl/systemctl-list-units.c).
   The service it is for is each unit the timer triggers, as
   `list-timers`' `activates`. Only the matched services' own timers
   (`<name>.timer`) are read, where `list-timers --all` read every
   timer: a timer of another name that triggers a matched service isn't
   seen.
The rules of the steps below (patterns, matching, the selection) are
unchanged. A failed connection or listing is the error below, its cause
zbus's; a failed property read leaves that service's fields empty, and
the run log gets why.

**How it is read** (until 2026-11-28). Each call below is a capture with a 10 s timeout.
The two listings are scoped by the filters' patterns, after `--`: a
prefix filter is `<prefix>*`, an exact name (a default or one of motd's
configured services) `<name>`, each as `<…>.service` (and `<…>.timer`
for `list-units`). systemctl matches patterns with fnmatch(3)
("Parameter Syntax",
https://www.freedesktop.org/software/systemd/man/latest/systemctl.html#Parameter%20Syntax)
and `FNM_NOESCAPE` (systemd's source, not the page: v249's
`list_units_filtered` and `unit_file_get_list`), so a `\` in a name (a
systemd escape such as `\x2d`) stays as it is and matches itself, and a
filter's own `*`, `?` and `[` become `[*]`, `[?]` and `[[]`.
No filter lists nothing, with no call. *Amended 2026-11-16 (the
maintainer): an unscoped `list-unit-files` read every unit file, about
1.2 s for a few hundred on systemd 249, so `sb motd --all` took about
1.2 s where sb-go's per-filter `list-units` took about 0.12 s; scoped,
each listing takes a few milliseconds.* The match runs again on what
comes back (the filters above), so an extra row changes nothing.
1. `systemctl list-units --type=service,timer --all --output=json --
   <patterns>`. Timers and their states come from the same call.
2. `systemctl list-unit-files --type=service --output=json --
   <patterns>`, so unloaded, disabled leftovers still appear
   (proto-logs).
3. `systemctl list-timers --all --output=json`, for next runs, only
   when a matched service has a loaded timer.
4. One `systemctl show --timestamp=utc
   --property=Id,ActiveEnterTimestamp,StateChangeTimestamp` over the
   matched units, for both timestamps, each `<English weekday>
   %Y-%m-%d %H:%M:%S UTC`. `n/a` (249's text for no time), an empty
   value, a missing property or any other text reads as unknown
   (assumption 4, amended). motd asks it for the active units only, the
   only ones whose line shows a time; the log picker asks for all, and
   no call is made when there is none to ask.

**Failures.**
- A failed `list-units` or `list-unit-files` is an error: `failed to list
  systemd services: <cause>`. sb-go named the pattern, one call per
  filter (difference 6).
- A failed `list-timers` or `show` leaves those fields empty (both
  timestamps for `show`), as sb-go ignores those errors.

**Cancellation and time.** `services(filters, token)` takes the
caller's `CancellationToken`, which reaches every capture, so motd's
section cap and Ctrl-C end it. `list-units` and `list-unit-files` run
concurrently, then `show` and `list-timers`, also concurrently, so
the call takes at most two timeouts (20 s), not four (40 s), inside
motd's 30 s cap. *Amended 2026-11-21 (performance research, round 5):
the three listings ran at once, but systemd answers its calls one
after another, so every login waited for `list-timers --all`, which
reads every timer on the host (about 6 ms of PID 1 on systemd 249),
though its answer is used only for a matched service with a timer,
which most hosts don't have; and `show` costs about 1.25 ms for each
unit more.* The `show` call reads both
`ActiveEnterTimestamp` and `StateChangeTimestamp` (the tui spec's
amendment to step 4). motd and tui are its consumers (decision 1);
this part of the host plan is built before whichever of motd's
Services slice and tui's first slice comes first.

**sb-go's formatting** comes with the facts, for motd:
- **`format_duration`:** `FormatDuration`'s forms, `Ns`, `Nm Ns`, `Nh Nm`
  and `Nd Nh`, with a zero minor unit left out.
- **`format_next_in`:** a run already due reads `soon`; an unknown time
  reads empty.
- **The runtime:** now minus the active-enter time. sb-go computed it from
  the monotonic timestamp and `/proc/uptime`, falling back to the wall
  clock. The UTC wall-clock timestamp gives the same value in one step.

### logind's sessions (*added 2026-11-28, ADR-032*)

`Logind::sessions()` lists logind's sessions for motd's User Sessions
(motd spec, Difference 7): `org.freedesktop.login1.Manager.ListSessions`,
then each session's `Class` and `State` properties at once, on the
object path the list gave
(https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html).
Each session is its ID with its class and state, `None` where the
property couldn't be read (a session gone between the calls); which ones
count is motd's rule. The whole call is limited to 5 s (sb-go's limit
for `who`); no bus, a refused connection, an error or the limit is
`SessionsError`, with zbus's cause. Both the system bus and these reads
are open to every user.

### A session's end from the journal (*added 2026-11-28*)

`sessions::session_end(journal, leader, login)` is when logind removed
the session whose leader is `leader`, begun at `login` (motd's Last
login, for a wtmp login without a logout): the newest "New session"
entry (`MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66`) with
`LEADER=<leader>` within 60 s of `login`, then the oldest "Removed
session" entry (`MESSAGE_ID=3354939424b4456d9802ca8333ed424a`) with its
`SESSION_ID` and `_BOOT_ID`, not before it (systemd's
`src/login/logind-session.c`, `session_start` and `session_finalize`, at
v249 and v259; logind writes both at `LOG_DEBUG` for a `background`
session, absent at its default level, and the removal only for a session
that started). Both lookups also match journald's trusted
`_SYSTEMD_UNIT=systemd-logind.service` and `_UID=0`, which no client can
forge (the users' `logger --journald` can write the rest). Fields only,
through sb-journal's queries; each lookup reads the newest 32 entries.
`None` when either entry is missing, or the nearest new-session entry
lacks `SESSION_ID` or `_BOOT_ID`.

### Differences from sb-go (the complete list)

Pinned tests are named in Success criteria.

1. **apt waits for the dpkg lock itself** (`DPkg::Lock::Timeout`) on
   install, remove and autoremove. sb-go's `flock` poll can't see apt's
   lock, and its three wait texts are gone.
2. **The desktop check asks for the installed state** (`ii`). A removed
   `ubuntu-desktop` no longer blocks setup.
3. **The codename is `lsb_release -sc`'s stdout only.** sb-go mixed in
   stderr.
4. **`uname -m` becomes `uname(2)`:** same answer, no child.
5. **No verbose output.** apt output always streams into the step.
   sb-go's verbose and debug messages go to the run log (assumption 2).
6. **The service list reads systemctl's JSON.** It also shows unloaded,
   disabled leftovers. One listing error replaces sb-go's per-pattern
   text. *Amended 2026-11-28 (ADR-032): it reads systemd over D-Bus.*
7. **Timeouts sb-go doesn't have:** 10 s on `package_installed`'s
   `dpkg-query` for python-env (until its libpq-dev check went,
   2026-11-21; sb-go's desktop check already had 5 s, which stays),
   10 s on each `systemctl` query (*2026-11-28: on each of the service
   list's two D-Bus rounds*), and 5 s on `lsb_release`. A hung call would hang sb-go.
8. **`add_repositories` writes atomically,** keeping owner and mode,
   instead of truncating in place.
9. **The runtime comes from the active-enter wall-clock timestamp**
   (`--timestamp=utc`, assumption 4), not the monotonic one plus
   `/proc/uptime`.
10. **Free space uses `f_frsize`,** not `f_bsize`.
11. **An entry that vanishes during a recursive chown is skipped,** and
    the walk continues.
12. **`update_lists` waits for the lists lock** by retrying on apt's lock
    error (decision 5); sb-go failed at once.
13. The sources.list.d cleanup refuses a symlinked, foreign-owned or
    group- or world-writable directory, works through directory handles,
    and moves the entries into /var/backups/sb/apt-sources/<run id>/
    instead of deleting them (sb-go deleted by path). *Amended 2026-11-13
    by the ops spec.*
14. The deadsnakes source files are moved into
    `/var/backups/sb/deadsnakes/<run id>/` through fenced handles instead
    of deleted by path (python-env decision 22). *Amended 2026-11-13 by
    the python-env spec.* A matching symlink is moved as a link, as
    sb-go's `os.Remove` removes the link; a link whose target can't be
    reached in one step (dangling, chained, to a directory or a FIFO) is
    left alone, where sb-go follows every link, fails its whole cleanup
    on a dangling one or one to a directory, and waits on a FIFO.
    *Amended 2026-11-15.*
15. **The disk check walks up only past a missing path.** sb-go's
    `nearestExistingPath` walks up past any `os.Stat` error, so a symlink
    loop or an unreadable mount had a parent's filesystem measured; sb
    reports the lookup error, naming the path (the maintainer,
    2026-12-13).

Note: sb-go's `UpdatePackageLists` comment says the delays are 5/10/20 s,
but the third delay never runs. sb-rust's docs say 5 s and 10 s, which is
what both do.

### Scope

**In:**
- the release, setup, disk-space, apt, ownership and service-list parts
  above;
- their tests;
- the platform note on apt's lock wait.

**Out, with their owners:**
- **`RunBenchmark`:** `ops` (`sb bench`), its only caller. It needs
  `release`'s verified download, which host can't depend on.
- **`GetSaltboxUser`:** `config`. It reads `accounts.yml`, and Saltbox
  YAML is config's. host takes the user name as an argument.
- **`RelaunchAsRoot`:** `cli-core`. Already built.
- **The journal log stream:** decisions 4 and 6 (the `sb-journal` crate,
  with its own spec).

### Capability map correction

- **`host` row:** "Ubuntu/arch/LXC/desktop checks, disk space, apt,
  systemd service list, file ownership". The journal moves to the
  `sb-journal` crate, which host wraps (decision 6).
- **`ansible` row:** gains `host`, for install's checks.
- **`config` row:** reads the Saltbox user for `ops` and `python-env`.
- **`ops` row:** gains the benchmark.
- **Stack table:**
  - walkdir and nix (`user`) get rows;
  - rustix's row gains `system`.
- **deny.toml:**
  - add `sb-host` to the wrappers of `sb-exec`, `sb-term-ui` and
    `sb-cli-core` (the run log);
  - `sb-host`'s own entry allows `sb` and the later modules as each
    arrives.
- **proto-logs' findings, "Map impact"** (docs/prototypes/proto-logs.md): put the `journalctl -f` stream in
  host. Decision 4 overrides that.
- **exec spec, decision 4:** "apt progress" is no longer `pty`'s first
  user (assumption 1); the first module that runs a child needing a
  terminal takes that role. Confirmed (decision 7); exec.md decision 4
  carries the amendment.
- **`sb-journal` (decision 6), with the crate's spec:**
  - a module row or a note under `host`;
  - a stack-table row for the reader;
  - the rejected list's "replaced by `journalctl -f`" corrected;
  - a deny.toml entry allowing `sb-host`, plus sb-journal's own name
    for its self dev-dependency, which cargo-deny counts as a
    parent (the sb-journal plan, "Code with no user yet");
  - the ADR for the library-first divergence.

## Tech Stack

- **exec** (`Cmd`, `capture`, `stream`) and **term-ui's `Step`**
- **sysinfo 0.40** (`system`): os-release, already here
- **rustix 1.1:**
  - `system::uname`, through the new `system` feature;
  - `fs::statvfs`;
  - `event::poll` and `event::eventfd`, through the `event` feature
    (sb-host's own; the workspace entry is unchanged): the follow's wake
    wait, `journal::FollowWait` (journal spec, decision 12).
- **walkdir 2.5:** new to the binary, already in the lockfile
  (*amended 2026-11-20:* the ownership walk is std's now, assumption 3;
  walkdir is a test dependency of sb-host, and in the binary through
  python-env's manifest walk)
- **nix 0.31,** `user` (*amended 2026-11-18, the maintainer*: was 0.28,
  the version portable-pty linked; see Ownership). Also the
  systemd-coredump user's uid for the journal's unit query (`journal::coredump_uid`, `look up user <u>: <cause>`)
- **tokio 1.54** (the workspace entry; host uses `rt`): the blocking pool,
  through cli-core's `spawn` (which carries the run's span; *amended
  2026-11-16*), for the journal's blocking reads, `journal::page` and `journal::drain`
  (journal spec, assumption 3 and API: a correction to this list), and
  for the wake wait's `poll`, `journal::FollowWait`. Not `AsyncFd`, whose
  constructors 1.54.1 deprecates as unsound (journal spec, decision 12)
- **serde and serde_json:** systemctl's JSON (*until 2026-11-28*)
- **zbus 6.5 and zbus_systemd 0.26201** (*added 2026-11-28, ADR-032*):
  the system bus client, zbus with no default features and `tokio` and
  `proxy` (its `service` and `p2p` only in the `testing` feature, for
  the fake bus); zbus_systemd's generated proxies, its `login1` and
  `systemd1` features, `zbus-async-tokio`. zbus: 46.5 M downloads in 90
  days, 778 dependents; zbus_systemd: 0.83 M in 90 days, released with
  each systemd version (crates.io, 2026-11-28)
- **jiff 0.2:** times
- **tempfile 3:** atomic saves
- **thiserror:** errors, one enum per part, with sb-go's texts
- **tokio-util's `CancellationToken`:** through exec

## Commands

```
Check:   scripts/check.sh fast | task | full
Test:    cargo test -p sb-host
Live:    SB_LIVE_HOST=1 SB_LOG_DIR=<scratch> systemd-run --scope -p MemoryMax=1G -p CPUQuota=100% cargo test -p sb-host --test live -- --test-threads=1
```

The live test is opt-in. It is read-only, except the lock check in Testing.

## Project Structure

```
crates/host/src/lib.rs          re-exports; the release checks (existing)
crates/host/src/setup.rs        architecture, LXC, desktop
crates/host/src/disk.rs         disk space
crates/host/src/apt.rs          policy, installed, install/remove, update
crates/host/src/apt/sources.rs  the repository rules on a given root
crates/host/src/owner.rs        ownership
crates/host/src/systemd.rs      service list and sb-go's formatting
crates/host/src/journal.rs      sb-journal re-exported; coredump uid; helpers
crates/host/src/cores.rs        CPU-bound children at once (decision 9)
crates/host/src/testing.rs      stand-in programs (`testing` feature)
crates/host/tests/journal.rs    the journal helpers on crafted files
crates/host/tests/live.rs       opt-in live test
docs/platform-notes/apt.md      the lock-wait check
```

**Paths.** Program paths (`apt-get`, `dpkg-query`, `systemctl`,
`systemd-detect-virt`, `lsb_release`) and root paths (`/etc/apt`) are
fields with sb-go's defaults. Their setters:
- live behind the `testing` feature (M-TEST-UTIL);
- except where an environment override is specified later, as docker's
  `SB_DOCKER_CONTROLLER_UNIT` was.

**Injected functions.** `statvfs` and `lchown` are injected functions, as
sb-go stubs them (M-MOCKABLE-SYSCALLS).

## Code Style

As docker's control module:
- the rules are pure functions over parsed values, tested first;
- the query functions build a `Cmd` and parse its capture;
- no `#[allow]`;
- output only through steps and the run log.

```rust
/// sb-go's desktop rule on dpkg's abbreviated status: only an installed
/// `ubuntu-desktop` (`ii`) refuses setup.
fn installed(status: &str) -> bool {
    status.trim() == "ii"
}
```

## Testing Strategy

- **Unit (most):**
  - **Checks:** the LXC answers (including uppercase and a non-1 exit),
    the desktop states (`ii`, `rc`, unknown, a query failure).
  - **Disk:** thresholds, the used formula, fsid de-duplication over a
    stubbed `statvfs`, and the `formatBytes` boundaries.
  - **apt:** the policy's argv and environment for each operation, and
    the retry decision for each mirror text, a timeout and an
    interruption.
  - **Repositories, on temp trees:** sb-go's four `apt_test.go` cases;
    unchanged on refusal; a symlinked `sources.list`; mode and owner
    kept.
  - **systemctl parsing:** JSON fixtures from systemd 249 (22.04), 255
    (24.04) and 26.04's systemd. Also `format_duration`,
    `format_next_in` and the matching rules. *Amended 2026-11-28: the
    service list and logind's sessions against a fake bus in the test
    (`bus::testing`: a peer-to-peer zbus server that answers `Hello` and
    serves invented units, timers and sessions), never the host's bus;
    `calc_next_elapse` on invented times.*
  - **Ownership on a temp tree** through an injected lchown: an unknown
    user skips; a symlink is changed and its target isn't; a symlinked
    root changes only the link; a vanished entry is skipped.
- **Stand-in programs:** shell scripts written to a temp directory, under
  docker's ETXTBSY guard.
  - an apt-get exiting 23 with stderr;
  - one printing a mirror error twice, then succeeding;
  - one that never ends, under a shortened attempt timeout;
  - a dpkg-query exiting 1 and 2;
  - Ctrl-C during apt, ending the child within exec's grace.

  No test runs the real apt-get against the developer's host. sb-go's
  `TestInstallPackage_*` tests do.
- **Live (opt-in, as root, capped):**
  - the setup checks;
  - disk space on `/`;
  - the service list;
  - the lock wait, by the method under apt.
- **Bars** (CONSTRAINTS.md):
  - changed lines ≥90%;
  - mutation ≥80%;
  - project coverage within the ratchet.

## Boundaries

- **Always:** sb-go's texts; exec for every child; a timeout or a stated
  reason for none; the step for output.
- **Ask first:**
  - any new dependency beyond decision 2;
  - any change to apt's policy beyond the lock timeout;
  - anything touching `/etc/apt` outside `add_repositories` (with
    `/var/backups/sb` as its backup target) and
    `remove_sources_mentioning` (the second allowed writer, with
    `/var/backups/sb/<backup>` as its backup target). *Amended 2026-11-13
    by the ops and python-env specs.*
- **Never:**
  - change packages or ownership on the developer's host in a test;
  - read or touch `/srv/git/saltbox` in a test;
  - put host details in the platform note (method and versions only).

## Success Criteria

1. Every function returns sb-go's result and text on the inputs from
   sb-go's tests, and on the cases under Testing.
2. Differences 2, 3, 5–8 and 10–12 are pinned by unit or stand-in tests.
   Difference 1 is pinned by the argv test and the platform note.
   Difference 4 by a unit test on the parsed machine. Difference 9 by the
   runtime test.
3. apt's lock wait is verified on a real host and recorded in
   `docs/platform-notes/apt.md`.
4. No child outlives Ctrl-C by more than exec's grace plus 1 s.
5. `scripts/check.sh full` passes. Binary size and startup stay within
   the ratchet: host's new code reaches the binary only when a command
   uses it.
6. The capability map, stack table and deny.toml carry the corrections
   above.

## Decisions (maintainer, 2026-11-08)

1. **First users:** every part is built now, as a library with
   stand-in-program tests, as exec was. Each part is wired by its first
   consumer:
   - ownership: `python-env` or `repo`, whichever is built first;
   - apt: `python-env`;
   - the checks: setup and install;
   - the service list: `motd` and `tui`, built by the first of the tui
     and motd plans.

   *Amended 2026-11-13 by the python-env and tui specs:* the deny.toml
   entry for `sb-host` allows `sb-python-env`.
2. **Dependencies:** nix (`user`) for the uid/gid lookup, and walkdir.
3. **apt's lock wait:** apt's own `DPkg::Lock::Timeout`, not a poll in sb.
4. **The journal log stream:** sb reads the journal files itself with a
   small pure-Rust reader, not a `journalctl` child and not sdjournal
   (bus factor 1, RustSec advisory through ruzstd, looser unit match,
   mmap without a SIGBUS handler). sb refuses unsupported releases, so the
   reader supports exactly the formats and `-u` rules of the supported
   ones, extended with each new LTS. It is proven first in
   `prototypes/proto-journal` (tasks/prototypes Task 11; removed in the
   sb-journal plan's Task 12, its findings in
   [docs/prototypes/proto-journal.md](../prototypes/proto-journal.md)) on
   22.04, 24.04 and 26.04 containers; its spec section follows the
   prototype's review.
   *Amended by decision 6:* the reader's spec comes with the
   `sb-journal` crate.
5. **The lists lock:** `DPkg::Lock::Timeout` doesn't reach `apt-get
   update`, which takes `/var/lib/apt/lists/lock` with no wait
   (apt-pkg/update.cc, apt-pkg/acquire.cc at apt 2.4.13). `update_lists`
   retries on apt's own lock error, every 5 s up to 240 s; no lock code of
   sb's own. sb-go had the same gap (difference 12).
6. **The journal reader's verdict and home:** proto-journal is adopted
   (FINDINGS.md, "adopt with changes"). The reader becomes its own crate,
   `sb-journal`, which sb-host wraps for the service logs; its spec comes
   with that crate. Before the crate, several agents in parallel look for
   performance, reliability and feature improvements relevant to Saltbox,
   and their results go back into the prototype's findings.
7. **The exec amendment is confirmed:** "apt progress" is no longer
   `pty`'s first user (assumption 1). The first module that runs a child
   needing a terminal takes that role.
8. **The spec is approved** as written above.
9. **How many CPU-bound children run at once** (2026-11-22, with
   ansible's decision 22): `cores::children_at_once`, one per physical
   core sb may run on (sysfs's topology of the CPUs in its affinity
   mask, SMT siblings counted once), no more than
   `available_parallelism`, in turn when the topology can't be read.
   Moved here from python-env, whose environment check's probes took it
   first (python-env's `Env::probes_at_once` defaults to it), so
   ansible's tag listings can take it too without ansible depending on
   python-env. ansible's manifest gains `sb-host`, an edge the capability
   map's ansible row and deny.toml's wrappers already allow.
