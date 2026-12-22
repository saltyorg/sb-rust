# motd's sources beside the tools sb-go ran

## Default installs (2026-11-28)

Verified 2026-11-28 for Last login, User Sessions and Services (motd
spec, Differences 7 and 8, "Last login, from wtmp"; ADR-032), on each
release's **default install**: the rule is that sb motd reads nothing a
default server lacks (the maintainer, 2026-11-28). The earlier runs below
installed `wtmpdb` on 26.04, which no default install has.

**Software:** the `ubuntu:22.04`, `ubuntu:24.04` and `ubuntu:26.04`
images, amd64, with the `ubuntu-minimal`, `ubuntu-standard`,
`ubuntu-server` and `openssh-server` seeds from each release's archive
and nothing else:

| Release | glibc | systemd | dbus | OpenSSH | util-linux | `last` |
|---|---|---|---|---|---|---|
| 22.04 | 2.35 (2.35-0ubuntu3.15) | 249 (249.11-0ubuntu3.23) | 1.12.20 | 8.9p1 | 2.37.2 | util-linux's |
| 24.04 | 2.39 (2.39-0ubuntu8.12) | 255 (255.4-1ubuntu8.19) | 1.14.10 | 9.6p1 | 2.39.3 | util-linux's |
| 26.04 | 2.43 (2.43-2ubuntu2.7) | 259 (259.9-0ubuntu0.1) | 1.16.2 | 10.2p1 | 2.41.3 | none (`wtmpdb` not installed) |

**Method:** one throwaway container per release, the seeds installed,
then booted with systemd as PID 1 in a private cgroup namespace (as the
matrix below). Inside, as root: a synthetic user logged in over SSH
four times (twice logged out again, once left logged in, once a command
without a terminal), with an `/etc/update-motd.d/` script copying what
`/var/log/wtmp` held at each login under pam_motd; wtmp's records read
with a decoder of glibc's layout; logind's sessions and their `Class`,
`Type` and `State`, and systemd's units and timers, read with `busctl`
as root and as the user; then `dbus.socket` and `dbus.service` stopped
and the bus asked again. The record layout: a C program printing
`sizeof` and `offsetof` of `struct utmp`, built with each release's
`gcc` and `libc6-dev`, and with `gcc-aarch64-linux-gnu` and
`libc6-dev-arm64-cross` of the same glibc, the arm64 build run under
QEMU user-mode.

### What a default install has

- **`last`:** on 22.04 and 24.04, util-linux's. 26.04 has none: Ubuntu
  moved it to the `wtmpdb` package in 24.10 (Launchpad bug 2084854),
  which no seed installs; nor are `lastlog`, `lastlog2` or `utmpdump`
  there.
- **`/var/log/wtmp`** is `0664 root:utmp` on all three, readable by any
  user, and sshd appends a login record to it on all three (on 26.04,
  `sshd-session`). On 22.04 and 24.04 it also holds the boot and run
  level records and a logout (`DEAD_PROCESS`, the same line, no user)
  after each login that ended.
- **26.04's wtmp holds logins only.** systemd 259 ships no `/run/utmp`
  (24.04's 255 creates it at boot from a tmpfiles line) and no
  `systemd-update-utmp`, which writes the boot and shutdown records.
  At logout sshd calls glibc's `logout()`, which fails without
  `/run/utmp`, and OpenSSH writes the wtmp logout only when it
  succeeded (`syslogin_perform_logout`, OpenSSH 10.2p1's `loginrec.c`);
  the journal has `syslogin_perform_logout: logout() returned an error`
  at each logout.
- **Under pam_motd** wtmp held the previous login on all three releases:
  sshd writes the new login after the PAM session, and so after
  pam_motd's scripts.
- **`struct utmp`:** on amd64 (`__WORDSIZE_TIME64_COMPAT32` 1) 384
  bytes: `ut_type` at 0, `ut_pid` 4, `ut_line` 8 (32 bytes), `ut_user`
  44 (32), `ut_host` 76 (256), `ut_tv.tv_sec` 340, 4 bytes, signed on
  2.35 and 2.39 and unsigned on 2.43. On arm64 (the macro 0) 400 bytes:
  the same up to `ut_host`, an 8-byte `ut_session` at 336 and a 64-bit
  `tv_sec` at 344. `struct utmpx` has the same size on both.
- **logind over D-Bus:** `ListSessions` and each session's properties
  answer root and the user alike. `Class` is there on all three (249's
  `loginctl` list didn't show it); the SSH command without a terminal
  is a session of class `user`, type `tty` and no `TTY` on all three,
  as the logins are; 26.04 lists the user's service manager as class
  `manager`.
- **systemd over D-Bus:** `ListUnitsByPatterns` answers the user too.
  A timer's `NextElapseUSecRealtime` and `NextElapseUSecMonotonic` are
  microseconds, 0 when unset, and its `Triggers` names the service it
  starts, as `list-timers`' `activates` does.
- **logind's journal entries:** each SSH login's "New session"
  (`MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66`) and "Removed session"
  (`MESSAGE_ID=3354939424b4456d9802ca8333ed424a`) entries carry
  `SESSION_ID`, `LEADER` and `_BOOT_ID` on all three releases, and
  for a normal user's login `LEADER` is the PID sshd writes into the
  login's wtmp record, compared for each login: the process that also
  writes sshd's `pam_unix` session entries (`_PID`). For a root login on
  22.04 (OpenSSH 8.9p1) and 24.04 (9.6p1) they differ: root's session has
  no `[priv]` monitor of its own, and wtmp's PID is the session's child,
  not logind's leader (each login's `loginctl show-session -p Leader`
  beside `utmpdump`'s `USER_PROCESS` PID and `ps`'s `sshd:` processes, for
  a root and a user login left open). On 26.04 (10.2p1) they are equal for
  both. sshd's
  own entries (`SYSLOG_IDENTIFIER` `sshd` on 22.04 and 24.04,
  `sshd-session` on 26.04) carry that PID as `_PID`, its `session
  closed` entry in the session's scope, after one still in
  `ssh.service`. After a logout and after a dropped client (the client
  killed), both sshd's `session closed` and logind's removal were
  written, the removal up to a second later. After the session process
  was killed (`kill -9` of that PID), neither was written while the
  session's own processes ran: logind removes the session when its last
  process ends, sshd never.
- **logind's entries are journald's to vouch for:** its "New session"
  and "Removed session" entries carry `_SYSTEMD_UNIT=systemd-logind.service`
  and `_UID=0` on 22.04, 24.04 and 26.04, fields journald sets from the
  writing process. A user's `logger --journald` entry with the same
  `MESSAGE_ID`, `SESSION_ID` and `LEADER` is stored, as the user's
  (`_UID` the user's), and root's read shows it (the matrix: a forged removal of an
  open session, the session killed over a minute later; sb took the
  real removal).
- **dbus stopped** (`dbus.socket` and `dbus.service`): the socket file
  stays and refuses the connection; `busctl` and `loginctl` both fail
  with `Failed to connect to bus: Connection refused` (259: `Failed to
  connect to system scope bus via local transport: Connection
  refused`).

## wtmpdb on 26.04 (2026-11-28)

Verified 2026-11-28, for the decision to read neither wtmpdb nor have it
installed (the maintainer, 2026-11-28; the capability map's note says
when to look again).

**Software:** a 26.04 default install (the seeds above) plus `wtmpdb`
and `libpam-wtmpdb` 0.75.0-5ubuntu1 (universe; they bring
`libwtmpdb0`), OpenSSH 10.2p1 (`V_10_2_P1`).

**Method:** a systemd-booted container of that install, with real SSH
terminal logins as root and as a user, SFTP sessions, `ssh host cmd`
commands, a terminal and an SFTP session opened together, a dropped
client, a server-killed `sshd-session`, a poweroff and a second boot,
and a rotation of the database on a copy; what wtmp, wtmpdb and the
journal held after each, and OpenSSH's source at `V_10_2_P1`.

- **wtmp holds terminal sessions only.** sshd records a login when its
  monitor allocates the session's pseudo-terminal (`mm_answer_pty` in
  `monitor.c`), and the logout in `session_pty_cleanup2` (`session.c`),
  which returns at once for a session without a terminal. SFTP, scp and
  `ssh host cmd` never reach wtmp.
- **Ubuntu's openssh records nothing into wtmpdb** (Launchpad bug
  2130851; its openssh task Won't Fix, 2025-12-02), so `pam_wtmpdb`
  alone writes it, and sshd sets `PAM_TTY` to `ssh` for every connection
  (`auth-pam.c`, `PAM_TTY_KLUDGE`). Every SSH connection becomes a row
  with the terminal `ssh`: a terminal can't be told from a transfer.
  Debian builds openssh `--with-wtmpdb` (upstream commit 96b64056c8, "Add
  wtmpdb support as Y2038 safe wtmp replacement"), which records from
  the same terminal-only path with the real terminal, and its PAM
  configuration leaves sshd out.
- **`pam_wtmpdb` runs in `common-session`,** before an `/etc/pam.d/sshd`
  motd line (pam_motd's, or a `pam_exec` one), so the login being made
  is already recorded when the motd runs.
- **Other defects:** the install imports the existing wtmp, whose 26.04
  logins have no logouts, so they stay open; the yearly rotation starts
  an empty database whose row IDs restart, and a logout, written by row
  ID, can land on another login's row; a server-killed `sshd-session`
  never gets its logout.

## Earlier runs (2026-11-14 and 2026-11-15)

These ran with `wtmpdb` installed on 26.04 and checked the `loginctl`
and `last` that sb used then; the section above supersedes them where
they differ.

Verified 2026-11-14 for the `motd` module (modules plan Task M40; motd
spec, "Testing Strategy", "Container matrix", decision 6 and Differences
7, 8 and 9). Rerun 2026-11-15 with a closing session added (the
maintainer's decision on Difference 7).

**Software:** the `ubuntu:22.04`, `ubuntu:24.04` and `ubuntu:26.04`
images, amd64, with each release's own packages installed from its
archive:

| Release | systemd (logind, loginctl) | `last` | procps (`uptime`) |
|---|---|---|---|
| 22.04 | 249 (249.11-0ubuntu3; 249.11-0ubuntu3.23 at the rerun) | util-linux 2.37.2 | 3.3.17 |
| 24.04 | 255 (255.4-1ubuntu8; 255.4-1ubuntu8.18 at the rerun) | util-linux 2.39.3 | 4.0.4 |
| 26.04 | 259 (259.9-0ubuntu0.1) | wtmpdb 0.75.0 | 4.0.4 |

**Method:** `crates/motd/tests/matrix.sh`, one throwaway container per
release, booted with systemd as PID 1 in a private cgroup namespace (not
privileged: `CAP_SYS_ADMIN` only to remount its own cgroup and to mount,
`/sys` and `/proc/sys` read-only, no devices). Inside it, as root:

1. sshd started, and a synthetic user logged in over SSH three times:
   once logged out again, once logged out with a process left running
   (`nohup sleep 600 &`; its session stays, `closing`), and once still
   logged in.
2. A tmpfs mounted, and an anonymous volume bound a second time under a
   name with a space.
3. From step 1 on, an `/etc/update-motd.d/` script ran sb's `--sessions`
   and `--login`, `who` and `last` at each login, under pam_motd.
4. sb's `--distro`, `--kernel`, `--uptime`, `--sessions`, `--login`,
   `--disk` and `--gpu` lines compared with `lsb_release -ds`/`-cs`,
   `uname -r`, `uptime -p`, `who` (or logind's own table where utmp is
   gone), `last -w -n 5`, `df -H -x tmpfs -x overlay -x fuse.mergerfs -x
   fuse.rclone --output=target,pcent,size` with sb-go's `/dev`, `/sys`,
   `/proc` and `/run` rows dropped, and `lspci`'s display controllers
   with sb-go's exclusions. The script adds `-x squashfs` to df from
   2026-12-22 (motd spec, difference 46); no squashfs is mounted in
   these containers, so the results below are unchanged by it.
5. `last -w -n 5`, loginctl's JSON and `loginctl show-session -p Id -p
   State` of every session written as the unit tests' fixtures
   (`crates/motd/tests/fixtures/logins/<release>/`, removed 2026-11-28
   with the `loginctl` and `last` parsing), the kernel release
   and the boot time replaced by placeholders.
6. A command run over SSH without a terminal, and the counts again.

A loop file system was not mounted: the container has no devices.

## What the tools do

- **loginctl's JSON:** `loginctl list-sessions --output=json` writes a
  JSON array on 249 and 255. 259 takes `--output=json` without an error
  and writes its table; its JSON needs `--json=short`, which 249 and 255
  refuse (`unrecognized option`). sb picks the option by os-release's
  `VERSION_ID`: `--output=json` up to 24.04, `--json=short` after.
- **Session fields:** 249 writes `session`, `uid`, `user`, `seat`, `tty`;
  255 adds `state`, `idle` and `since`; 259 adds `leader` and `class`,
  and lists the user's service manager as a session of class `manager`
  beside the login (`user`). Its SSH session has no `tty`.
- **who:** on 22.04 and 24.04 it lists the one open login, as logind
  does. On 26.04 it lists nothing: utmp is no longer written.
- **last:** 26.04's base image has no `last`; it comes with the `wtmpdb`
  package. util-linux and wtmpdb write the same columns, with three
  changes in wtmpdb: the line `Day Mon D HH:MM - still logged in`
  (util-linux has no dash), the SSH login's terminal as `ssh` (util-linux:
  `pts/0`), and the trailer `wtmpdb begins ...` (util-linux: `wtmp
  begins ...`). Without `-w` both cut the user at 8 and the source at 16
  columns; with it they are whole. The first entry is the login still
  open (motd spec, Known limits).
- **Sessions beside who:** after the logins of step 1, sb's count
  (logind's sessions, the service manager's and the closing ones left
  out) equalled who's on 22.04 and 24.04 and logind's own open `user`
  rows on 26.04. A command run over SSH without a terminal (`ssh host
  cmd`) is a logind session but no utmp entry: with one running, who
  counted 1 (26.04: 0) and sb 2 on every release.
- **Closing sessions:** the login that logged out with a process left
  running stayed in logind's list as `closing` on all three releases
  (logind's states:
  https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html),
  and left utmp at the logout. Only 255 reports a session's `state` in
  the list. `loginctl show-session -p Id -p State <id>...` answers on
  every release with one block per session (`Id=`, `State=`), blocks
  apart by an empty line. Given an ID that isn't known, it prints the
  blocks before it, an error, and stops with exit 1.
- **At login, under pam_motd:** an update-motd.d script ran sb, `who`
  and `last` during each SSH login (Saltbox's 01-motd runs from the same
  place). logind already listed the login being made on every release,
  so sb counted it (and, at the third login, not the closing one); `who`
  counted nothing yet on 22.04 and 24.04 (sshd writes utmp after the PAM
  session opens; on 26.04 utmp isn't written).
  Last login on 22.04 and 24.04 was the previous login (wtmp gets the
  new one after pam_motd), and on 26.04 the login being made, `still
  logged in` (pam_wtmpdb runs before pam_motd).
- **The other sections:** Distribution, Kernel, Uptime and Disk Usage
  equalled the tools' text on all three releases (Difference 9), the
  tmpfs left out and the volume shown once. GPU equalled lspci's
  display controllers with sb-go's exclusions; the containers saw only
  controllers both sides exclude, so the names themselves rest on the
  unit tests of pciutils' forms.
