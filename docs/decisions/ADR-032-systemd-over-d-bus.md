# ADR-032: logind's sessions and the service list over D-Bus (zbus)

## Status

Accepted (the maintainer, 2026-11-28).

## Date

2026-11-28

## Context

sb must work on each supported release's default install: a 22.04,
24.04 or 26.04 server with the `ubuntu-minimal`, `ubuntu-standard`,
`ubuntu-server` and `openssh-server` seeds. A package Saltbox installs
is no source (the maintainer, 2026-11-28). sb motd's User Sessions ran
`loginctl` (two children: the list, then `show-session` for the
states), and sb-host's service list, which motd's Services, `sb logs`
and the log picker share, ran `systemctl` three or four times
(`list-units`, `list-unit-files`, `show`, `list-timers`).

Both programs are on every default install, but they are clients of
systemd's D-Bus API, which is the documented, stable interface
(https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html,
https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.systemd1.html).
Their output is not as stable: `loginctl list-sessions` takes
`--output=json` up to systemd 255 and needs `--json=short` on 259, which
249 and 255 refuse, so sb picked the option by release; `show` and
`show-session` have no JSON and were parsed as `KEY=VALUE` blocks.

Measured on default installs in containers (the motd platform note's
method; each figure the median of 50 whole-process runs on 4 shared
cores, so relative):

| | 22.04 | 24.04 | 26.04 |
|---|---:|---:|---:|
| `loginctl` list + `show-session`, ms | 3.6 + 3.9 | 3.9 + 4.1 | 2.8 + 2.9 |
| the same over D-Bus (zbus probe), ms | 1.95 | 1.95 | 1.70 |
| `systemctl` list-units / list-unit-files / show, ms | 3.4 / 7.4 / 3.9 | 4.2 / 6.3 / 6.0 | 4.3 / 11.1 / 6.8 |

The Services client's own work drops from about 10 M instructions
(three systemctl children) to about 0.6 M. The system bus and these
read-only calls answer every user, root or not, on all three releases.

## Decision

sb-host talks to logind and systemd over the system bus with **zbus**
6.5 (no default features; `tokio` and `proxy`) and **zbus_systemd**
0.26201's generated proxies (`login1`, `systemd1`,
`zbus-async-tokio`). Only sb-host depends on them; motd and the picker
keep sb-host's types.

- `Logind::sessions()`: `ListSessions`, then each session's `Class` and
  `State`, within 5 s. motd's counting is unchanged.
- The service list (`Systemd::services`, `services_timed`): the calls
  systemctl makes, `ListUnitsByPatterns` and
  `ListUnitFilesByPatterns`, then the units' timestamps and the timers'
  next runs as properties, the next run computed as `list-timers`'
  `calc_next_elapse`. Its public types, filters and errors stay.
- Every other `systemctl` sb runs stays a child (the Docker controller's
  `is-active`, the playbooks' and the tests' own); so does every other
  program.
- The bus address is zbus's: `DBUS_SYSTEM_BUS_ADDRESS`, else
  `/var/run/dbus/system_bus_socket`. The tests point it at a fake bus
  of their own; none reaches the host's.

This reverses the motd spec's "sb has no D-Bus dependency" and the tui
spec's note on it.

## Alternatives Considered

### Keep `loginctl` and `systemctl` (the status quo)

- **Pros:** no new crate; already built and tested; they are on every
  default install.
- **Cons:** a version-picked option for loginctl's JSON; text parsing
  for `show` and `show-session`; two to four children at every login.
- **Declined** by the maintainer for the documented API.

### logind's `/run/systemd/sessions/<id>` files (as fastfetch reads them)

- **Pros:** about 1.1 ms, no crate, no bus.
- **Cons:** each file starts "This is private data. Do not parse."; it
  covers sessions only.
- **Rejected.**

### sd-login and sd-bus through libsystemd (the `systemd`, `libsystemd` crates)

- **Rejected:** sb links nothing from libsystemd (ADR-020), and no
  pure-Rust sd-login exists.

### systemd's private socket (`/run/systemd/private`), peer to peer

- **Rejected:** its protocol isn't a stable interface, it is 0700 on
  24.04 and 26.04, and zbus's peer-to-peer mode failed against it on
  every release.

### Varlink

- **Rejected:** systemd 259 alone, and it lists neither sessions nor
  timers' next runs.

### logind-zbus and systemd-zbus

- **Rejected:** typed proxies too, but on zbus 5, last released
  2025-05-20, with 40,551 and 46,774 downloads in 90 days.

## Consequences

- **New crates in the binary:** zbus, zbus_macros, zbus_utils,
  zbus_systemd, zcheapstr and zruntime (the z-galaxy project's and
  zbus_systemd's), with the small crates they bring. All are MIT or
  MIT/Apache-2.0, and cargo-deny's checks apply.
- **Size:** a standalone production-profile probe measured zbus at about
  +947 KB, 72% of the binary ratchet's 1.31 MB headroom at the time. In
  sb, with the wtmp reader and the journal's end beside it, the x86_64
  production binary went from 20,770,016 to 22,592,544 bytes (+1,822,528,
  8.8%): zbus about 937 KiB of code, std about 307 KiB, sb-host about
  133 KiB, tokio about 71 KiB (its `net` half) and serde about 69 KiB more
  (cargo-bloat's `--crates`, text sizes). That is 509,919 bytes past the
  ratchet's tolerance (ADR-025: 21,031,072 bytes plus 5%), so the ratchet
  takes the new size by the maintainer's decision, or the change waits;
  the ceiling (45,711,520) holds.
- **dbus-daemon is needed,** as loginctl and systemctl needed it: with it
  stopped, User Sessions reads `No active sessions` and Services shows
  its error line, as they did when those children failed.
- **The tests** run a fake bus (sb-host's `bus::testing`: a zbus server,
  peer to peer, that answers `Hello` and serves invented sessions, units
  and timers), in the tests of sb-host, motd and `sb logs`; the
  `testing` feature alone turns on zbus's `service` and `p2p`.
- **A timer of another name** that triggers a matched service isn't
  read: only `<name>.timer` is, where `list-timers --all` read every
  timer on the host.
