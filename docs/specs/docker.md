# Spec: `docker` (approved 2026-11-03)

Module of the approved capability map (`docker`). The first vertical slice
is `sb version` (done) → `sb docker ps` → `sb validate-config`, built as
`cli-core` → `term-ui` (both done) → `docker` + `config`. This spec covers
the module's shape and builds `sb docker ps`; `start`, `stop`, `restart`,
the container list for the log picker and the log streams are described
so the boundaries are right, and are built later (see Scope).

## Assumptions

1. **`sb docker ps` is sb-go's command with the reviewed changes.** The
   columns, layout, Traefik rule and binding format are sb-go's
   (`cmd/dockerPs.go`); proto-inline's review (maintainer, 2026-10-29)
   kept them and changed: status from an exit-code rule, parallel
   inspect, sorted cell contents, and the theme's colours. Its look is
   term-ui's reviewed table (Checkpoint B). Every other difference from
   sb-go is listed under "Differences from sb-go".
2. **bollard is the Engine API client** (capability map stack table;
   proto-musl built it for musl, proto-logs and proto-inline used it). It
   speaks to the daemon's socket; no `docker` binary is run.
3. **`ps` needs root,** as every sb command but `version` and completion
   (cli-core decision 3). It is the first root-needing command, so
   cli-core's relaunch path first runs end to end here (carried from
   cli-core Task 5, whose two equivalent mutants become catchable).
4. **No runner for `ps`** (decision 1): sb-go prints only the table;
   listing and inspecting take milliseconds (proto-inline: 9 ms).
5. **The rest of the module is not bollard alone.** sb-go's `start`,
   `stop` and `restart` check that the controller's unit file exists, then
   `systemctl is-active saltbox_managed_docker_controller.service` (5 s
   timeout), and call the Saltbox Docker controller's HTTP API on the
   loopback address sb-go's `layout.DockerControllerAPIURL` names (a job,
   then polling `job_status/<id>` every 5 s, at most 60 times; 10 s HTTP
   timeout, 1 MiB response cap). `logs` streams through bollard into the
   tui log viewer (`sb logs`; sb-go's `sb docker logs` is removed, tui
   decision 1, amended 2026-11-18). The capability map's `docker` row is corrected
   accordingly (term-ui decision 6), below.

## Objective

`sb docker ps` lists every container (running or not) with its status, the
port Traefik routes to and its host port bindings, in sb's table look, so
a Saltbox user sees at a glance what runs, what is broken and what is
exposed. It matches sb-go's output for the same containers except where
listed, and it is the first root-needing, Docker-talking command, so it
proves the relaunch path, the async runtime, bollard on musl and the
logging levels end to end.

### `sb docker ps` behaviour

- **Arguments:** none (sb-go: `cobra.NoArgs`); one flag, `--json`
  (decision 2), a third deliberate extension of sb-go's command tree:
  added to the contract test's `EXTENSIONS` and to cli-core's spec
  ("Command tree"). `sb docker`'s and `sb docker ps`'s short and long help
  texts are sb-go's ("Manage Docker
  containers managed by Saltbox"; "List Docker containers with port
  mappings" and its long text); the contract test against sb-go's command
  tree checks the short texts (it compares `about` only), a snapshot test
  the long ones.
- **`sb docker` alone:** its help on stdout, exit 0, as sb-go (sb's
  existing handling of clap's missing-subcommand error already does this;
  a test pins it). With a global flag but no subcommand (`sb docker
  --color=never`) clap reports a missing subcommand, exit 2, as bare `sb
  --color=never` does today (a difference, below).
- **Daemon:** `DOCKER_HOST` with `unix://`, `tcp://` or `http://` is
  followed; unset or empty means bollard's default socket (as sb-go,
  which treats empty as unset). sb reads the variable itself (bollard's
  `connect_with_defaults()` would fail on an empty one), checks it, and
  connects with `Docker::connect_with_host`. bollard's default features
  (`http`, `pipe`; no TLS) are kept. `https://`, `ssh://`,
  `DOCKER_TLS_VERIFY` or `DOCKER_CERT_PATH` stop with an error naming the
  unsupported setting: without TLS compiled in, bollard would otherwise
  connect `tcp://` in plain text where sb-go uses TLS.
- **API version** (amended 2026-11-18: versioned paths, as Docker has
  deprecated unversioned ones; amended 2026-12-15 for bollard 0.22.0).
  sb makes its clients with bollard's `connect_with_unix` or
  `connect_with_http`, by the address's scheme, which pin the version
  they are given and prefix each request's path with `/v<version>`
  (bollard 0.21.1 sent every path unversioned, and sb prefixed them with
  a request modifier). The version is chosen once, on connecting: the
  daemon is asked `/v1.57/version` (bollard's own version); a daemon
  that refuses that with a 400 (older than 1.57, or its oldest above it)
  is asked the unversioned `/version`, which such daemons serve. Every
  later request goes at the daemon's `ApiVersion` capped at bollard's
  1.57, so daemons older and newer than bollard's both work, each
  answering in that version's shape. A daemon whose `MinAPIVersion` is
  above that version, or whose 400 for `/v1.57/version` says 1.57 is too
  old while it serves no unversioned path either (a Docker newer than
  this sb after the removal), is an error, `Docker's API at <address>
  starts at <min>, newer than sb's 1.57: a newer sb is needed`; a daemon
  that refuses both version calls otherwise is the error naming both
  refusals, and one that refused 1.57 without naming its own version an
  error saying so. The unversioned call goes through
  `connect_with_host`, which unpins the version. A daemon whose newest
  version is below 1.57 so takes two version calls on connecting. The
  run log gets the daemon's `Version` and `ApiVersion` and the version
  sb's requests use (bollard's `negotiate_version()` is not used: it
  discards the response's `Version` and never reads `MinAPIVersion`). A
  failed version call (unreachable, a 4xx or 5xx answer) ends the run as
  an unreachable daemon does: error block, exit 1. A good answer without
  `Version` or `ApiVersion` (both optional in bollard's model) logs them
  as unknown and the requests use bollard's 1.57. `DOCKER_API_VERSION`
  is not read (a difference, below). Requests keep bollard's 120 s
  timeout (sb-go has none). Evidence:
  docs/platform-notes/docker-engine-api.md (Checkpoint A).
- **Guarding that behaviour:** bollard is pinned to exactly 0.22.0
  (`=0.22.0`): a release that changed how its constructors pin or
  prefix the version would send another version than the one sb chose,
  so an older daemon would refuse every request;
  `an_old_daemon_answers_at_its_own_version` fails if that happens.
  The fake Engine API records the paths it is sent and the tests assert
  them versioned, `/v1.57/` on a daemon that serves it and the daemon's
  own on an older one. A bollard upgrade re-checks what paths it sends
  and how a version would be chosen.
- **Rows:** every container from the list endpoint (`all=true`); sorted
  by name. A running container's row comes from its list entry alone
  where the list says its health (API 1.52 and later; maintainer,
  2026-11-20): name, state, health, labels and the bindings from its
  `Ports` (moby makes one entry per binding of the same map the inspect
  shows), exit code 0 and not out of memory (moby clears both when a
  container starts). Every other container, and every one on an older
  API, is inspected by ID (as sb-go) for state, health, exit code,
  labels and bindings, at most 16 at a time (`futures-util`'s
  `buffer_unordered`, already in the tree through bollard). The table
  and the JSON are the same either way; a host of running containers
  costs one request instead of one each. The log picker, which shows
  restart counts and times only the inspect has, inspects every
  container. *Amended 2026-11-21 (decision 14):* on a Unix socket
  the list's answer is read into only the fields a row uses (ID, names,
  state, health, ports, and of the labels those a Traefik port can come
  from), by one request beside bollard's model, for `ps`, motd and the
  log picker alike; on `tcp://` and `http://` through bollard's model as
  before. *Amended 2026-12-20 (decision 19):* an inspect is read the same
  way, over connections kept for that one listing, and motd's list leaves
  out the labels and ports, which its rows have no place for.
- **Columns** (headings centred and bold, port columns right-aligned):

  | Column | Content |
  |---|---|
  | Container | the first name without its leading `/`; with no name, the short ID (12 characters, `unknown` when empty), as sb-go |
  | Status | the status rule below |
  | Traefik Port | values of labels containing `traefik.http.services` and `.loadbalancer.server.port`, not containing `-http`, with more than three dot-separated parts (sb-go's rule); empty values dropped, deduplicated, numeric values in numeric order then any others in text order, joined by `, `; in the table each value is one line (newline and carriage return as spaces) cut to 64 characters with `…`, and `--json` keeps it whole |
  | Port Bindings | one per line, `ip:host->port/proto`, host and container ports padded to one width, so the arrows line up in the right-aligned column whatever the address (when the table wraps a narrow column, wrapped lines may not); an unset IP shown as `0.0.0.0`, every IPv6 address in brackets (`[::]`, `[::1]`); bindings without a host port left out; ordered by container port number, then protocol, then IPv4 before IPv6, then address (numerically), then host port |

- **Status rule** (bollard's state and health enums, so every state is
  handled; the text alone tells the states apart):

  | State | Text | Role |
  |---|---|---|
  | running, healthy | `running (healthy)` | ok |
  | running, starting | `running (starting)` | warn |
  | running, unhealthy | `running (unhealthy)` | problem |
  | running, no health check (none, empty or absent) | `running` | ok |
  | exited or stopped, out of memory | `exited (out of memory)`, `stopped (out of memory)` | problem |
  | exited or stopped, code not 0 | `exited (code N)`, `stopped (code N)` | problem |
  | created with a start error (`State.Error` set) | `created (failed to start)` | problem |
  | exited or stopped with 0, created, paused | the state | idle |
  | restarting, dead | the state | problem |
  | removing, stopping | the state | warn |
  | empty or absent | `unknown` | warn |

  The failed-start row follows moby's `daemon/start.go`: a failed first
  start leaves the container `created` with `State.Error` set and exit
  code 128 unless a more specific one was set (platform note).
  bollard's state and health enums have no catch-all, in the list's
  models as in the inspect's: a state or health word it doesn't know
  fails the whole list call (no table, the list-failure error, exit 1)
  or, met only in an inspect, that container's inspect (an inspect
  failure). Docker's words are a fixed set that changes with its API;
  a new one means a bollard upgrade. `stopped` is Podman's word for a
  stopped container (amended 2026-12-15: bollard 0.22.0 reads it); it
  follows the `exited` rows under its own word.
- **Table:** term-ui's `Table` (rounded, a rule between rows, border in
  the Border role, maximum column width 100 as sb-go), fitted to the
  terminal, natural width and plain when piped (`auto`); `--color`,
  `NO_COLOR` and `SB_COLOR_PROFILE` as everywhere. No containers: the
  headings alone, as sb-go.
- **`--json`** (decision 2; *amended 2026-11-30, decisions 15 and 16:
  an object, the cli-core spec's `--json` convention*), written with
  cli-core's `json::line`: compact, keys in the order below, one
  trailing newline, every control character in a string escaped (`\n`,
  `\u001b`, `\u009b`), C1 and DEL included (serde_json escapes only
  U+0000 to U+001F; a label's 8-bit CSI or OSC would otherwise reach a
  terminal). One object:

  | Key | Value |
  |---|---|
  | `schema` | `1` |
  | `containers` | the table's containers in the same order (below) |
  | `errors` | each failed inspect, in the error block's order: `{"id", "error"}`, the container's short ID and the cause (`[]` when none failed) |

  Each container:

  | Key | Value |
  |---|---|
  | `name` | the Container column (the short ID when unnamed) |
  | `id` | the full ID |
  | `state` | Docker's state word (empty when Docker gives none) |
  | `health` | Docker's health word; `null` without a health check (none, empty or absent) |
  | `exit_code` | a number, always (Docker reports 0 for a running container) |
  | `oom_killed` | `true` or `false`, always |
  | `status` | the Status column's text |
  | `role` | the status rule's role: `ok`, `warn`, `problem` or `idle` |
  | `traefik_ports` | the column's values, as strings on purpose (label values are text) |
  | `bindings` | the column's bindings, same ones and same order, each `{"host_ip", "host_port", "container_port", "protocol"}`: the address as Docker gives it (unset as `0.0.0.0`, no brackets), ports as numbers (`null` for one that isn't a number) |

  No containers: `{"schema":1,"containers":[],"errors":[]}`. Never
  coloured. Fields are only ever added, never renamed or removed
  (scripts depend on them). With failed inspects the rest are under
  `containers` and each failure under `errors`, the error block on
  stderr, exit 1; whenever there would be no table (the errors below,
  Ctrl-C), nothing is written to stdout.
  - Example (one line, wrapped here):
    `{"schema":1,"containers":[{"name":"plex","id":"a1b2…","state":"running","health":"healthy","exit_code":0,"oom_killed":false,"status":"running (healthy)","role":"ok","traefik_ports":["32400"],"bindings":[{"host_ip":"0.0.0.0","host_port":32400,"container_port":32400,"protocol":"tcp"}]}],`
    `"errors":[{"id":"0123456789ab","error":"Docker responded with status code 500: boom"}]}`.
  - The release candidates up to 1.0.0-rc.3 printed the bare array of
    containers, with no `schema` and the failures on stderr only
    (decision 15).
- **Errors:**
  - Daemon unreachable, an unsupported `DOCKER_HOST` scheme or TLS
    setting, the version check or the list call failing: no table;
    cli-core's error block naming the address or setting and the cause;
    exit 1.
  - A container removed between list and inspect (404): left out, logged
    at DEBUG (decision 3).
  - Any other inspect failure: the table of the rest, then one error,
    `failed to inspect N container(s)`, with a cause line per container
    naming its short ID (sb-go's `error inspecting container <id>: …`);
    exit 1.
- **Ctrl-C / SIGTERM:** cancels the requests; cli-core's "interrupted" block
  and death by the signal (`$?` 130 / 143; exec decision 7), no table,
  terminal as it was.
- **Logging** (run log, capability-map decision 11; term-ui decision 9,
  verbose by default): the daemon address, the daemon's API version,
  how many containers were listed, how many rows the list gave and how
  many were inspected, each failure with its cause, and the time taken.
  bollard logs through the `log` crate, which sb's tracing subscriber
  doesn't receive today; `tracing-log` (the tokio-rs bridge) forwards
  it. sb's own crates log at DEBUG and
  dependencies at WARN by default (carried from term-ui).

### Differences from sb-go (the complete list)

`ps`'s, below; `start`, `stop` and `restart`'s are their section's list
("Start, stop and restart", Differences from sb-go).

- **Status:** `exited` with code 0 is idle (sb-go: red); `exited` with a
  code names it, `(code N)` or `(out of memory)` (sb-go: bare `exited`);
  `running (unhealthy)` and `restarting` are problem (sb-go: yellow); a
  health status of none or empty reads `running`, ok (sb-go: `running
  (none)`, yellow); `created (failed to start)` if confirmed; created and
  paused are idle (sb-go: yellow). Colours come from the theme's roles,
  not sb-go's fixed 256-colour codes.
- **A container without a state** in its inspect (an artificial case;
  Docker sends one) reads `unknown` (warn); sb-go fails on it
  (maintainer, docker Checkpoint C).
- **Order inside cells:** Traefik ports and bindings sorted (sb-go
  iterates Go maps, so its order varies between runs).
- **IPv6:** every IPv6 address bracketed (sb-go brackets only `::`, so
  `::1:80->80/tcp` is ambiguous there).
- **A vanished container** is skipped (sb-go: an inspect failure, exit 1).
- **`--json`** exists (sb-go has no machine-readable `ps`).
- **`DOCKER_HOST`:** no TLS or ssh; such a setting is an error (sb-go's
  client supports TLS).
- **`DOCKER_API_VERSION`** is not read (sb-go pins its client to it).
- **Requests:** a running container's row from the list on API 1.52 and
  later (sb-go inspects every container); the others inspected at most
  16 at a time (sb-go: one after another); bollard's 120 s request
  timeout (sb-go: none).
- **Piped output:** sb's table is plain and at its natural width. sb-go's
  table library falls back to 80 columns when it can't read a terminal size
  (a pipe), so sb-go's piped table wraps at 80 columns, and it writes its
  bold headings and blue border codes even when piped (only the status
  colour turns off).
- **Errors** are cli-core's error block (sb-go: the bare error text).
- **`sb docker help`:** no such subcommand, as in sb-go's docker group;
  sb's parse error, exit 2.
- **`sb docker <unknown>`:** cli-core's parse error, exit 2 (sb-go:
  `unknown command`, exit 1), as for every sb command; `sb docker` with
  only a global flag is a missing-subcommand error, exit 2 (sb-go: help,
  exit 0).
- **`sb docker logs` is gone** (the maintainer, 2026-11-18; tui decision
  1): `sb logs` shows Saltbox's systemd services and Docker containers in
  one picker. `sb docker logs` is clap's unknown-subcommand error, exit
  2, with the hint `for container logs, use 'sb logs': it shows
  Saltbox's services and Docker containers`. `sb docker` keeps `ps`,
  `start`, `stop` and `restart`; the contract test lists the command in
  `REMOVED`.

### Scope

- **In:** the `docker` crate with `ps`; `sb docker` and `sb docker ps`;
  sb's tokio runtime built after argument parsing, only for commands that
  need it (carried from term-ui); the `log` bridge and the default levels;
  the size ADR for bollard and the first use of term-ui's tables.
- **Later in this module, own plans:**
  - `start`, `stop`, `restart`: need `exec` (for `systemctl`) and an HTTP
    client; sb-go's `--ignore`; the unit-file check and timeouts above.
    sb-go gives them `--verbose/-v`; dropped (decision 6).
  - *Amended 2026-11-13 by the tui spec:*
  - **The picker's container list** is `connect::list` (all containers,
    already). `Row` gains, from the inspect: `restart_count`
    (`RestartCount`), `created` (`Created`), `started_at` and
    `finished_at` (`State.StartedAt`, `State.FinishedAt`; Docker's zero
    time `0001-01-01T00:00:00Z` and an unparsable value read as `None`),
    as `jiff::Timestamp`. `--json`'s keys are unchanged.
  - **`picker_status(row, now)`** returns a symbol, a text, a role and an
    `attention` flag. The text is `ps::status`'s text (the one
    classification), followed by:
    - running: ` · up <duration>`; with a restart count above 0 and up
      less than 10 minutes, ` · restarted N× · up <duration>`, symbol
      `↻`, role Problem, attention;
    - exited, dead: ` · <duration> ago` from `finished_at`;
    - restarting: ` (N×)`.

    The symbol follows the role (`✓` ok, `✗` problem, `◌` warn, `○`
    idle), `↻` for restarting. Attention is role Problem, or the
    10-minute rule. Durations are formatted by a function the caller
    passes (the tui picker passes sb-host's `format_duration`), because
    sb-docker doesn't depend on sb-host (deny.toml).
  - **`logs.rs`, the log reads:** a `Position { time_ns: i128, ordinal:
    u32 }` and a `LogLine { position, stream (stdout, stderr, tty), bytes
    }`, with:
    - `tail(daemon, id, n)`: `tail=n`, `timestamps=true`, no follow;
      when `n` came back, the first entry's second is read again and
      the tail's first entries are numbered after those of that time it
      cut off, so their ordinals match every other read's (found in M63:
      a tail can begin inside entries sharing a time);
    - `older(daemon, id, before, n, created)`: windows of `since =
      floor(t - W)` (at least 1) and `until = ceil(t)`, W starting at
      60 s and doubling, keeping the entries before `before` and the last
      `n` of them, until `n` are found or `since` reaches `created` (then
      `more_older` is false);
    - `newer(daemon, id, after, n)`: `since = floor(t)`, the entries at
      or before `after` dropped, the stream dropped after `n + 1` (the
      extra one sets `more_newer`);
    - `follow(daemon, id, after)`: as `newer` with `follow=true` and no
      count, ending when the daemon ends the stream.

    Every read parses the RFC 3339 nanosecond prefix with jiff, filters
    the window itself too (moby's filter is one-sided), and counts
    ordinals among equal timestamps in the order the daemon sends them.
    A line without a parsable timestamp keeps the previous line's
    position with the next ordinal. A TTY stream's line is given part
    by part as each 16 KiB part's end (the next part's timestamp)
    arrives, not held for its newline, so a line that never gets one
    (`\r` progress) still shows and holds at most one part; bytes past
    two parts without that framing go out as they are. Errors carry the
    daemon's message.
  - **`events.rs`:** `container_events(daemon)`, bollard's `events` with
    `type=container`, yielding the action (`create`, `start`, `die`,
    `destroy`, `rename`, `health_status`, others passed through) and the
    container's ID and name.
  - **A platform note** (docs/platform-notes/docker-logs.md) records the
    daemon probe: `tail` before `since`/`until`, the order of equal
    timestamps, 16 KiB partial lines, `until`'s inclusiveness, with
    Docker's version and the method.
  - **The fake Engine API** serves `/containers/{id}/logs` (multiplexed
    frames and a TTY stream, `tail` applied before `since` and `until` as
    moby does) and `/events`.
- **Not here:** a name filter (proto-inline had one; sb-go has none).

### Capability map correction (term-ui decision 6)

The `docker` row becomes: "ps, the container list (kept live by the event
stream) and log streams via bollard; start/stop/restart via the Saltbox
Docker controller's HTTP API after a `systemctl` check" — depends on
`cli-core`, `term-ui`, and from start/stop/restart on `exec` (for
`systemctl`) and the HTTP client the stack table names. `ps` needs only
`cli-core` and `term-ui`.

## Tech Stack

- bollard 0.22.0 (latest on crates.io, 2026-12), default features.
- hyper-util's legacy client on hyperlocal's `UnixConnector`, the client
  and connector bollard itself uses for a Unix socket, and
  http-body-util, all already in the tree through bollard: the slim
  container list and inspects (decisions 14 and 19).
- tokio (current-thread runtime, as term-ui's demo); futures-util
  (`buffer_unordered`, already a bollard dependency).
- tracing-log, to forward `log` records into the run log.
- axum 0.8: an optional dependency behind `sb-docker`'s `testing` feature
  (the fake Engine API on a Unix listener); not in the release binary.
- term-ui's `Table`; cli-core's exit codes, error block, `Shutdown` and
  run log.

## Commands

```
Check:   scripts/check.sh fast | task | full
Test:    cargo test -p sb-docker -p sb
Live:    SB_LIVE_DOCKER=1 SB_LOG_DIR=<scratch> systemd-run --scope -p MemoryMax=2G -p CPUQuota=200% cargo test -p sb-docker --test live
Try:     the production build of sb, run as root with SB_LOG_DIR set
```

## Project Structure

```
crates/docker/            sb-docker: ps (rows, status rule, Traefik rule,
  src/lib.rs              bindings, table); later start/stop/restart, the
  src/ps.rs               picker's list, log streams
  src/testing.rs          the fake Engine API (`testing` feature)
  tests/                  live test (opt-in)
crates/sb/src/main.rs     the `docker` command group, runtime after parsing
crates/sb/tests/          end-to-end tests on the fake Engine API
docs/specs/docker.md      this spec
docs/decisions/           the size ADR
```

deny.toml's wrapper lists: `sb-docker` added to `sb-cli-core`'s and
`sb-term-ui`'s, and its own entry allowing only `sb`.

## Code Style

As cli-core and term-ui: pure functions for the rules, tested first; the
command wires bollard to them.

```rust
/// Status text and role: sb-go's wording, an exit code deciding whether a
/// stopped container is a problem (proto-inline review).
pub fn status(state: &ContainerState) -> (String, Role) {
    match (state.status, health(state)) {
        (Some(ContainerStateStatusEnum::RUNNING), Some(HealthStatusEnum::HEALTHY)) => {
            ("running (healthy)".into(), Role::Ok)
        }
        // …
    }
}
```

## Testing Strategy

- **Unit (most):** the status rule (every row), the Traefik rule, the
  binding format and order (IPv6, missing host port, padding), display
  name and short ID (sb-go's `TestShortContainerID` cases), row building
  from bollard's model types filled from synthetic JSON fixtures (no host
  data), the table's look (snapshot), no containers, the `--json` output
  (exact string, with and without bindings and health).
- **Fake Engine API:** a test server on a Unix socket in a temporary
  directory answering `/version`, the list and the inspect endpoints from
  fixtures, reached through `DOCKER_HOST`; it drives the built `sb docker
  ps` end to end as root (as sb's other root tests: `SB_TEST_ROOT`,
  `SB_LOG_DIR` in the test's directory). Cases: rows; no containers; a
  vanished container; a failing inspect; an unreachable daemon; an old
  daemon (unversioned paths served at its own older version, versioned
  paths above it refused with 400, as dockerd does, and its responses in
  that version's shape, so bollard's models are shown to parse them; the
  fake records the paths it was sent and the test asserts `/v1.57/version`
  refused, `/version`, then every request at the daemon's version); a
  newer daemon (a field bollard expects left out, an unknown field added);
  a daemon refusing unversioned paths (answered: every path versioned); an
  old one refusing them too (the error naming both refusals); a daemon
  whose oldest version is above bollard's (the newer-sb error); `DOCKER_TLS_VERIFY` set and an
  `https://` host (errors); an empty `DOCKER_HOST`; an
  inspect held open while the test sends SIGINT, then SIGTERM; piped and
  on a PTY; the log records. The server is axum 0.8 on a Unix listener
  (platform note), behind `sb-docker`'s `testing` feature.
- **Relaunch:** cli-core's fake-sudo pattern (tests/relaunch.rs): `sb
  docker ps` run as `nobody` with a stand-in `sudo` first on `PATH`; the
  test asserts the arguments and the marker. A real sudo run would log to
  the host's `/var/log/sb` (sudo drops `SB_LOG_DIR`), so it stays a manual
  maintainer check.
- **Against sb-go:** once, by hand, sb-go pointed at the same fake Engine
  API (single label and binding per container, since Go's map order
  varies) and its output compared with sb's; differences must be the
  listed ones. Not a committed test.
- **Live (opt-in):** `SB_LIVE_DOCKER=1` runs read-only list and inspect
  against the local daemon, capped with systemd-run, one host at a time;
  nothing from it is committed.
- **Gates:** CONSTRAINTS.md as always (changed-line coverage ≥ 90%,
  mutation ≥ 80% on changed code, the ratchets).

## Boundaries

- **Always:** read only from Docker (version, list, inspect); run sb as
  root only with `SB_LOG_DIR` in `target/` or a temporary directory; synthetic
  fixtures.
- **Ask first:** any write to Docker or the controller (start/stop/restart
  are later work); dependencies beyond bollard, futures-util, tracing-log
  and axum (the `testing` feature only); any difference from sb-go not in
  the list above.
- **Never:** run the `docker` binary for `ps`; commit host details
  (container names, addresses, ports from a real host); touch the
  Saltbox repository.

## Success Criteria

1. Rows, columns, names, Traefik ports and binding lines follow sb-go's
   rules (unit tests per rule), differing only as listed; the manual
   comparison with sb-go on the fake Engine API shows no other difference.
2. Every row of the status table has a test, failing against a stub
   first; the text alone tells the states apart.
3. The table is term-ui's reviewed look (snapshot), fits 120, 70 and 50
   columns, and is plain at natural width when piped; `--color=never` and
   `NO_COLOR` write no colour. No containers: headings only.
3a. `--json` prints the documented shape (exact-string tests: key order,
   `null` health, an unnamed container, bindings), `"containers":[]`
   with no containers, never colour codes (even with `--color=always`);
   with a failed inspect the rest under `containers` and the failure
   under `errors` on stdout, the error on stderr, exit 1; with an
   unreachable daemon nothing on stdout, exit 1 (*amended 2026-11-30*;
   the shared `--json` contract test checks these too).
4. Unreachable daemon: one error block, exit 1, no table. A failing
   inspect: the table, then one error naming each container's short ID
   and cause, exit 1. A vanished container: left out, exit 0. An old
   daemon that refuses every path above its version: the table. A TLS or
   ssh `DOCKER_HOST` setting: an error naming it, exit 1, no request
   sent.
5. Not root: `sb docker ps` execs the stand-in sudo with cli-core's
   arguments and marker (fake-sudo test); cli-core Task 5's two
   equivalent mutants are caught.
6. SIGINT or SIGTERM while an inspect is held open: within seconds,
   cli-core's "interrupted" block, death by the signal (`$?` 130 or 143),
   no table (with `--json`,
   nothing on stdout). `ps` changes no terminal state (no runner), so
   there is nothing to restore: the runs are piped, which also checks
   stdout apart from stderr (amended in docker Task 8).
7. The run log records the daemon address, the daemon's version and API
   version (a fake daemon above bollard's 1.57, so logging bollard's capped
   1.57 instead fails the test), the
   counts and each failure; a dependency's WARN record reaches the log
   and its DEBUG record does not (positive and negative control).
8. A root run follows `DOCKER_HOST` (fake Engine API test).
9. `sb --help` stays within its ratchet and `sb version` within the 10 ms
   budget (no runtime built for them). `sb docker ps`'s median is recorded
   beside sb-go's on the same machine, for information (no bar).
10. The production build (x86_64) runs `sb docker ps` against the
    fake Engine API and, by hand, a real daemon.
11. Binary size measured; bollard, hyper and tokio's network stack will
    cross the 5% tolerance, so an ADR records the new size (step by step)
    for the maintainer.

## Start, stop and restart (approved 2026-11-06)

The second plan of this module (Scope, "Later in this module"). It puts
`exec` in sb's binary, and reqwest in sb-docker.

### Objective

`sb docker start`, `sb docker stop [--ignore NAME]...` and `sb docker
restart [--ignore NAME]...` have the Saltbox Docker controller start or
stop the containers Saltbox manages, in its dependency order, and wait
for it to finish, under term-ui's runner: sb-go's behaviour, sb's look,
and a run log of what was asked and answered.

### Commands and help (the contract fixture, sb-go's texts)

| Command | Short | Long |
|---|---|---|
| `start` | Start Docker containers managed by Saltbox | Start Docker containers managed by Saltbox in dependency order. |
| `stop` | Stop Docker containers managed by Saltbox | Stop Docker containers managed by Saltbox in dependency order. |
| `restart` | Restart Docker containers managed by Saltbox | Restart Docker containers managed by Saltbox in dependency order. |

`--ignore` (a value flag, on `stop` and `restart` only): "Containers to
ignore during stop operation (can be specified multiple times)" (`restart`:
"... during restart operation ..."). Repeatable, and each value split on
commas, not trimmed, empty names dropped. cobra's `StringSlice` reads each
value as one CSV record (quotes stripped, a stray quote an error); Docker
names can't hold a comma or a quote (`[a-zA-Z0-9][a-zA-Z0-9_.-]*`), so for
every real name the split is cobra's result. `--json` (a switch, on
all three; decision 17, *added 2026-11-30*): "Print the outcome as
JSON". No positional arguments.
Needs root, as every command but `version`, completion and help.
`-v`/`--verbose` is a parse error (exit 2), as config's. *Amended 2026-11-18 by the maintainer's decision: `-v` and `--verbose` are accepted, hidden from help, and change nothing; the run prints one notice on stderr before its steps, naming this run in the run log (`-v isn't needed: sb logs full detail to <file> (run <id>)`), once however often the flag is given (crates/sb/src/verbose.rs).*

### Steps and labels (term-ui's runner)

A step with no labels of its own in sb-go uses its running label for both
endings (sb-go's runner, `terminal/runner.go`), as here.

| Step | Running | Done | Failed |
|---|---|---|---|
| start (top) | Starting Docker containers | Docker containers started | Docker container start |
| stop (top) | Stopping Docker containers | Docker containers stopped | Docker container stop |
| restart (top) | Restarting Docker containers | Docker containers restarted | Docker container restart |
| service check | Checking Docker controller service | Docker controller service ready | Docker controller service check |
| request | Requesting Docker start job (stop: Requesting Docker stop job) | the same | the same |
| wait | Waiting for Docker start job (stop: Waiting for Docker stop job) | the same | the same |
| restart's stop | Stopping Docker containers | Stopped Docker containers | Stop Docker containers |
| restart's start | Starting Docker containers | Started Docker containers | Start Docker containers |

`start` and `stop`: the service check, the request, the wait, under the
top step. `restart`: the service check, then restart's stop (its request
and wait, with `--ignore`), then restart's start (its request and wait,
no `--ignore`); a failed stop starts nothing.

### Behaviour (sb-go's `cmd/docker*.go`)

- **Service check:**
  - `stat` of the unit file
    `/etc/systemd/system/saltbox_managed_docker_controller.service`:
    missing is "the Docker controller service does not exist"; another
    stat error (ENOTDIR, ELOOP) is "error checking service status: stat
    <path>: <cause>" (Go's text names the path; Rust's error doesn't, so
    sb adds it).
  - Then `systemctl is-active saltbox_managed_docker_controller.service`
    (found on `PATH`, as sb-go), captured through exec with a 5 s
    timeout: exit 0 and stdout `active` after trimming whitespace is
    ready. A non-zero exit, a spawn failure, a timeout or another answer
    is "the Docker controller service is not running": a plain message,
    exec's outcome logged but not chained into the error, so the failure
    block shows sb-go's text alone and not term-ui's child ending.
- **Request:** `POST <base>/start` or `<base>/stop` with `ignore=<name>`
  per ignored name (query-encoded), `Content-Type: application/json`, no
  body. `<base>` is the loopback URL sb-go's `layout.DockerControllerAPIURL`
  names. The path is built segment by segment (a base with a path keeps
  it; `Url::join` would replace its last segment).
  - 200 with a JSON object whose `job_id` isn't blank (after trimming) is
    the job, polled with the ID as sent (sb-go).
  - Failures, each sb-go's text with the cause from reqwest or serde_json
    in place of Go's: "send Docker controller request: <cause>" (a
    transport error or the 10 s timeout); "docker controller request
    failed with status code: N"; "decode Docker controller response:
    <cause>"; "docker controller response is missing job ID".
- **Wait:** `GET <base>/job_status/<id>` (the ID one path segment,
  escaped) at once, then after 250 ms, each wait twice the last up to
  5 s (250 ms, 500 ms, 1 s, 2 s, 4 s, then every 5 s; each wait runs
  from the last answer), for as long as the controller gives the job: its own limit, 600 s for a start and 300 s for a stop (its
  default job timeouts; decision 12), then 15 s more for its own ending.
  At its deadline the controller cancels the job and lists the containers
  again (up to 5 s) before the job reads `failed`, and sb's last poll
  should see that. The last poll comes at the end, the sleep before it
  cut short; no sleep follows it.
  - `completed` ends the step; `pending` and `running` wait.
  - These end the wait at once: `failed` is "job failed", with what the
    controller said of the job (decision 11): its `error` after a colon,
    then the containers that didn't reach the requested state. Those
    are each one its `failed` names, in its order (sorted), then any
    other whose outcome is `failed`, `blocked` or `canceled`.
    - Each shows its outcome, the reason in parentheses and the
      outcome's error, where its `outcomes` entry has them: `plex:
      failed (operation_failed): <Docker's error>`, `radarr: blocked
      (dependency_failed): plex`. A name without an entry shows alone.
    - Containers with the same outcome share a line (`bazarr, lidarr:
      canceled (deadline_exceeded): context deadline exceeded`): at its
      deadline the controller cancels every container it manages.
    - Every text is made safe for one line (cli-core's `exit::escaped`,
      so Docker's quotes stay as they are).
    - Without these fields the text is "job failed" alone.

    Another status is "unknown job status: X".
  - A failed poll (a transport error or timeout, reqwest's cause; "job
    status check failed with status code: N"; "decode job status
    response: <cause>"; "job status response is missing status") is
    asked again after the usual 5 s, however short the schedule's next
    wait would be; three failed polls in a row
    (`FAILED_POLLS_IN_A_ROW`) end the wait with the last one's text
    (decision 10). Failed polls don't lengthen the wait: a failed poll
    that is the last before the limit ends it with its text.
  - At the limit, the job still pending or running: "timeout waiting for
    job completion".
- **HTTP:** reqwest (already in sb through config), each request limited
  to 10 s (`RequestBuilder::timeout`), at most 1 MiB of response read
  (sb-go's `LimitReader`: a body cut by the limit fails as a decode
  error; the first JSON value is read and trailing data ignored, as Go's
  `Decoder`; Go's case-blind keys and `null`s aren't copied: the
  controller writes neither), and
  no proxy: Go's `ProxyFromEnvironment` never proxies a loopback address;
  reqwest's system proxy (`HTTP_PROXY`, `http_proxy`, `ALL_PROXY`) has no
  loopback exception.
  - A small client in sb-docker, not config's `Http`: sb-docker can't
    depend on sb-config (deny.toml allows only `sb` to), and config's
    carries its proxy setting and credential masking, which the
    controller doesn't need.
  - No root certificates for the plain-http controller (reqwest's
    `tls_certs_only` with none): loading the platform's would cost a
    third of the command's CPU for a certificate never asked for. An
    https `SB_DOCKER_CONTROLLER_URL` gets a client with them.
  - No redirects: the controller never answers with one
    (docs/platform-notes/docker-controller.md; decision 8).
- **Ctrl-C or SIGTERM:** the current request or wait ends at once; the
  runner shows its interrupted ending and sb dies by the signal (`$?` 130
  or 143; exec decision 7). During the service check, exec stops
  `systemctl` (SIGTERM, then SIGKILL after exec's 5 s grace) and the
  interrupted outcome is passed on, not read as "not running". The
  controller's job is not cancelled (it has no cancel endpoint), so an
  interrupted request or wait adds an info notice under its step: "the
  controller may still be starting containers; `sb docker ps` shows
  where they are" ("stopping" for a stop; decision 5). The same notice
  follows every other ending without a final job status (decision 10):
  a request not answered or whose answer can't be read (it may have been
  accepted), a wait that gave up (its timeout, failed polls, an unknown
  status). A refused request and a failed job have none: their answers
  are final.
- **Restart's start:** a restart whose stop doesn't end done requests no
  start and says so under its step: "the start wasn't requested: <why>"
  (the stop job failed; the controller refused the stop; sb couldn't
  tell whether the stop finished; the run was interrupted), as does an
  interrupt that lands as the stop's last answer comes, which leaves the
  start's step skipped. A refused start after a done stop says "the
  containers were stopped and stay stopped: the controller refused the
  start". So once the stop is asked for, a restart ends with the start
  requested or such a line (docker-M2).
- **Run log:** the check's answer, each request (method, path, ignored
  names) and answer (status, job ID), each poll's status, the outcome.
  Nothing secret is involved.

### `--json` (decisions 16 and 17, the maintainer, 2026-11-30)

`sb docker start --json`, `sb docker stop [--ignore NAME]... --json`
and `sb docker restart [--ignore NAME]... --json` run as without the
flag, their steps drawn on stderr, and print on stdout one line of JSON
(the cli-core spec's `--json` convention): the outcome of each job sb
asked for, and each container's outcome as the controller reported it.
Help: "Print the outcome as JSON". sb-go has no such flag.

| Key | Value |
|---|---|
| `schema` | `1` |
| `command` | `start`, `stop` or `restart` |
| `outcome` | `done` when every job asked for completed, else `failed` |
| `jobs` | each job sb asked for, in order: one for start and stop; restart's stop, then its start when the stop completed |

Each job:

| Key | Value |
|---|---|
| `action` | `start` or `stop` |
| `id` | the job ID the controller gave, as sent; `null` when it gave none |
| `status` | the controller's last status for the job: `completed` or `failed`; `null` when sb read no final status |
| `outcome` | sb's reading: `done` (completed), `failed` (the job failed), `refused` (the request's answer was another status code: no job), `unknown` (no final status: the request unanswered or its answer unreadable, the wait at its limit, three failed polls in a row, a status sb doesn't know) |
| `error` | `null` when done; the controller's `error` for a failed job (`null` when it gave none); else sb's text for the step's failure, as the failure block's innermost line (`docker controller request failed with status code: 503`, `timeout waiting for job completion`) |
| `containers` | the job's `outcomes` in the controller's order, then each name its `failed` lists without an entry; `[]` when the controller gave none (a refused request, an unknown ending, a job failed while queued) |

Each container: `name`, `outcome` (`changed`, `unchanged`, `ignored`,
`protected`, `blocked`, `failed` or `canceled`), `reason` and `error`,
each the controller's text as sent (control characters escaped by
`json::line`, nothing else changed), `null` where it gave none or gave
only blanks; an entry with a blank name is left out, as on screen. A
name only `failed` lists has `outcome`, `reason` and `error` `null`. The
values are the controller's (docs/platform-notes/docker-controller.md):
sb passes on an outcome or reason it doesn't know as it is.

- **Exit code:** as without `--json`: 0 when the outcome is `done`, 1
  otherwise, the failure block on stderr.
- **No output** on stdout, the ending as without `--json`, when no job
  was asked for: the controller URL that doesn't parse, the service
  check's failure, the HTTP client that can't be built. Nor when the run
  stops (Ctrl-C, SIGTERM, a hangup), even after a job was accepted:
  the interrupted ending and its notice, death by the signal (exec
  decision 7), as every `--json`.
- **A restart** whose stop didn't complete lists that stop alone, and
  its start wasn't requested (the line on stderr says why); one whose
  start was refused or failed lists both.
- Example, `sb docker restart --ignore plex --json` (one line, wrapped
  here):

  ```json
  {"schema":1,"command":"restart","outcome":"failed","jobs":[
   {"action":"stop","id":"5f0c1e2a","status":"completed","outcome":"done","error":null,
    "containers":[{"name":"plex","outcome":"ignored","reason":"requested_ignore","error":null},
     {"name":"radarr","outcome":"changed","reason":null,"error":null}]},
   {"action":"start","id":"9d3b7a41","status":"failed","outcome":"failed",
    "error":"one or more containers did not reach the requested state",
    "containers":[{"name":"plex","outcome":"unchanged","reason":"already_running","error":null},
     {"name":"radarr","outcome":"failed","reason":"operation_failed","error":"port is already allocated"}]}]}
  ```

- **Shape in code:** sb-docker's `control` records each job as its step
  ends (`Jobs`, a list the commands fill), its status answer read for a
  completed job too (`outcomes`), and renders the document
  (`control::json`); sb prints it after the runner finishes, when a job
  was asked for and the run wasn't stopped.
- **Tests:** unit tests on the fake controller for each job outcome
  (done with outcomes, failed with outcomes and a `failed`-only name,
  refused, unknown at the limit, a restart whose stop failed and one
  whose start was refused), the document's exact string, and the built
  sb end to end: the shared `--json` contract test (one object, no ESC
  byte when colour is forced, a failed job's containers, empty stdout
  on a failed service check) and the signal tests (SIGTERM mid-wait,
  piped: empty stdout, death by the signal).

### Differences from sb-go (start, stop and restart)

- No `--verbose/-v` (config decision 1, term-ui decision 9; nothing
  passes it, decision 6): the job ID and the ignored names it showed are
  in the run log. The contract test allows a flag sb-go has and sb
  leaves out.
- An interrupted job gets the notice above (decision 5); sb-go says
  nothing.
- `--json` on all three (decision 17); sb-go has none.
- Every other ending without a final job status gets the notice too,
  and a restart that doesn't request its start says why (decision 10);
  sb-go says only the error.
- Up to three failed polls in a row are ridden out (decision 10); sb-go
  ends the wait at the first.
- A failed job names its containers, with their outcomes (decision 11);
  sb-go says only "job failed".
- The wait lasts as long as the controller's own limit for the job,
  600 s for a start and 300 s for a stop (decision 12); sb-go gives up
  after 60 polls, about 5 minutes.
- The first waits between polls are short and double up to sb-go's 5 s
  (250 ms, 500 ms, 1 s, 2 s, 4 s; maintainer, 2026-11-20): a stop that
  takes 0.3 s ends at 0.75 s, a restart of two such jobs at about 1.5 s,
  where sb-go's first wait of 5 s made them 5 s and 10 s. It costs at
  most four more polls per job.
  - **The 5 s cap stays** (decided 2026-11-20; kept after the
    performance pass, 2026-12-02). Past the short first waits, sb sees a
    job's end on average 2.5 s late, at most 5 s; a 2 s cap would make
    that 1 s and 2 s, a 1 s cap 0.5 s and 1 s, at about 2.5 and 5 times
    the polls of a long job. The way to see the end sooner is an event
    stream, not more polls: the controller's Rust rewrite, sdc-rust (not
    yet released), has one (the first wish below). sb moves to it when
    it targets sdc-rust, instead of lowering the cap.
- sb's runner look and failure block, not sb-go's spinner and its outer
  `error: ...` wrapping; the texts above are the innermost cause.
- `SB_DOCKER_CONTROLLER_URL` and `SB_DOCKER_CONTROLLER_UNIT` replace the
  base URL and the unit file's path (tests and debugging; sb-go
  hard-codes both), as config's `SB_DOCKERHUB_URL`; the unit name given
  to `systemctl` stays fixed. Read as root only; sudo's relaunch drops
  them. A URL that doesn't parse is sb-go's "parse Docker controller URL:
  <cause>", before the runner starts, exit 1.
- Ctrl-C during the service check is the interrupted ending (sb-go:
  "not running"); a `systemctl` past its 5 s gets SIGTERM and exec's
  grace before SIGKILL (sb-go: SIGKILL at 5 s).
- No redirects followed (Go's client follows up to 10, re-sending the
  POST on 307 and 308): the controller never redirects (decision 8), as
  config's services.

### Shape

`sb-docker` gains `control.rs`:
- `Action` (start, stop);
- `Controller { base: Url, unit_file: PathBuf, check_timeout,
  request_timeout, poll_interval: Duration, body_limit: usize, max_polls:
  u32, http }` with `Controller::saltbox()` giving sb-go's values (a unit
  test pins them: 5 s, 10 s, 5 s, 1 MiB, 60), so each behaviour is tested
  with short values;
- `check_service`, `request(action, ignore)` and `wait(job)` as term-ui
  step bodies, failing with a `ControlError`, one variant per failure
  above, sb-go's texts as its `Display` (tests match variants).

sb-docker gains sb-exec (deny.toml already allows it) and reqwest; its
tokio, today behind `testing` only, becomes a plain dependency (`time`
for the poll's sleep). sb's `main.rs` builds the controller, with the two
overrides.

### Testing

- **Unit, on a fake controller** (axum on loopback, `testing` feature, as
  the fake Engine API; it records what it was sent and compares decoded
  query values):
  - a job requested and completed;
  - `--ignore` encoding: sb-go's
    `TestRequestDockerJobUsesContextAndEncodesIgnoredContainers` cases, a
    space and an ampersand;
  - a missing or blank job ID; non-200 on the request and on a poll; a
    transport failure on each;
  - `failed`, with and without containers named, an unknown status, the
    timeout at a short limit; the wait's schedule up to 600 s and
    300 s on tokio's paused clock;
  - cancellation mid-wait: sb-go's
    `TestWaitForJobCompletionHonorsCancellation`;
  - a body over 1 MiB (cut: a decode error), trailing data after the
    JSON (ignored);
  - `HTTP_PROXY`, `http_proxy` and `ALL_PROXY` set, and the request still
    reaches the fake;
  - a 307 answer: "docker controller request failed with status code:
    307", its target never asked.
- **Service check:**
  - a stand-in `systemctl` that prints `active` (also with trailing
    whitespace), prints `inactive`, exits 3, prints `active` but exits 1,
    or sleeps past 5 s;
  - no `systemctl` on `PATH`;
  - the unit file present, missing, or behind a path through a regular
    file (ENOTDIR).
- **End to end:** the built sb as root, `SB_TEST_ROOT`, `SB_LOG_DIR` in
  the test's directory, the two overrides and a stand-in `systemctl`.
  - start; stop with `--ignore a,b --ignore c`; restart (stop then start;
    a failed stop starts nothing); `-v` refused (exit 2);
  - each failure's block, exit 1;
  - SIGINT and SIGTERM mid-wait, during a delayed request answer (both
    with decision 5's notice) and while a stand-in `systemctl` sleeps
    (the interrupted ending, no "not running" block): death by the
    signal, the terminal restored;
  - piped and on a PTY; the run log records; the relaunch through the
    fake sudo, which records its arguments and never runs sb (the
    relaunch drops the overrides, so a relaunched run would reach the
    real controller);
  - `--help` texts (snapshot).
- **Never against the real controller** from a test: it starts and stops
  the host's containers. A by-hand run on a Saltbox host is the
  maintainer's.
- **Each failure first:** every case above is written failing against a
  stub before its code.
- **Size and coverage:** exec (portable-pty, rustix's process features),
  the docker client's reqwest use and tokio's `time` measured against
  ADR-011's 11645408 bytes, and project coverage against its line and
  function values; an ADR if either moves past its tolerance.

### Success criteria

1. Each command's help, steps, labels, requests and texts are the ones
   above (unit tests per rule; the fake controller recording what it was
   sent).
2. Every service-check outcome above has a test, the interrupted one
   included.
3. Every request and wait answer and failure above has a test.
   `Controller::saltbox()`'s values are pinned (5 s check, 10 s request,
   5 s interval, 1 MiB, the 600 s and 300 s limits, the first poll at
   once and the second after 250 ms); the schedule is tested on tokio's
   paused clock.
4. `--ignore` reaches only the stop, encoded; restart stops before it
   starts and starts nothing after a failed stop.
5. No proxy is used for the controller with `HTTP_PROXY`, `http_proxy`
   and `ALL_PROXY` set.
6. Ctrl-C and SIGTERM mid-wait: the interrupted ending with the
   notice, and death by the signal within a second; the terminal
   restored.
7. The run log records the check, the job ID, each poll and the outcome.
8. Not root: the fake-sudo relaunch with cli-core's arguments.
9. `sb --help` and `sb version` within their ratchets; size and coverage
   measured, an ADR past a tolerance.

### Known limits

- **sb can still give up before the controller ends:** the wait's limit
  runs from when sb starts waiting, the controller's from when the job
  starts running (`started_at`), and a job can wait `pending` behind
  another. So "timeout waiting for job completion" can still come while
  the job goes on; the notice then says the controller may still be at
  work, and a restart says its start wasn't requested (decision 10).
  Once a job runs, its answer's `started_at` and `timeout` give the
  controller's own deadline, which sb could follow instead; it keeps the
  fixed limits, which need no clock shared with the controller, until
  the rewrite reports a deadline (the wishes below).
- **The command-tree contract:** these commands leave out sb-go's `-v`,
  as validate-config does; a future full-equality contract test records
  them as dropped flags.

## Decisions (maintainer, 2026-11-03)

1. **No runner for `ps`:** the table alone, as sb-go. term-ui's carried
   runner criteria (the failure block and Ctrl-C endings in sb's own
   commands) move to `sb validate-config`.
2. **`--json` now,** in the shape above.
3. **Vanished containers are skipped,** logged at DEBUG, exit 0.
4. **`DOCKER_HOST` through the sudo relaunch:** sb-go's behaviour;
   cli-core's preserve list is unchanged, so a non-root user's `DOCKER_HOST`
   and `DOCKER_API_VERSION` don't reach the root run (Saltbox's Docker is
   local). Errors and the run log name the address as set, userinfo
   included: Saltbox never sets up a remote or authenticated Docker
   connection (the maintainer, 2026-11-05).

## Decisions (maintainer, 2026-11-06: start, stop and restart)

5. **An interrupted job gets a notice:** the controller can't cancel a
   job, so an interrupted request or wait says the controller may still
   be starting (stopping) containers and points at `sb docker ps`.
6. **No `--verbose/-v`:** nothing passes it to these commands; dropped,
   as config decision 1.
7. **The section approved** with these answers.
8. **No redirects:** the controller's source has none
   (docs/platform-notes/docker-controller.md), so sb follows none.
9. **Today's controller, sb-go's behaviour:** sb follows sb-go against
   the current (Go) controller. The richer feedback a review of the
   controller found (live per-container progress, queue position, a
   cancel endpoint, a version and features check) belongs to the
   controller's Rust rewrite, the maintainer's own work; sb takes it up
   then.

10. **Every ending without a final job status says so** (hardening plan
    decision 17, 2026-11-12; docker-M2): the "controller may still be
    starting (stopping) containers" notice on each, and a few failed
    polls in a row (three) ridden out before it; a restart whose stop
    doesn't end done says its start wasn't requested and why. Listed
    differences from sb-go.

## Decisions (maintainer, 2026-11-18: start, stop and restart)

11. **A failed job names its containers:** each container that didn't
    reach the requested state, with its outcome where the controller
    gives one, under sb-go's "job failed" and the controller's error.
12. **sb waits as long as the controller does:** up to the controller's
    own limit for the job, 600 s for a start (and a restart's start) and
    300 s for a stop, in place of sb-go's 60 polls. An ending without a
    final status keeps decision 10's notice.
13. **A wish list for the controller's Rust rewrite (sdc),** drawn from
    what sb works around today: the section below. It is a list of
    wishes, not a spec of sdc.

## Decisions (maintainer, 2026-11-21: performance round 5)

14. **The container list read slim** (motd finding 3): bollard's
    `list_containers` reads every field of every entry into its model,
    each of a Saltbox container's labels, mounts and networks into
    strings and hashed maps, about 0.16 M instructions an entry, 8.5% of
    a login at 60 containers and a third of `sb docker ps` at 200. On a
    Unix socket sb sends the same request itself
    (`/v<version>/containers/json?all=true&size=false`) and reads the
    answer into the fields a row uses, mapped into bollard's model so
    the rows are built as before, with bollard's request timeout and
    bollard's own error for each failure (`crates/docker/src/slim.rs`,
    "why not bollard's model"). bollard has no request that hands back
    the body. The `/version` call stays as it is (the maintainer
    declined `_ping`). Outputs are byte-identical on Docker 29 and 28.
    A field no row reads is no longer parsed, so an entry bollard's
    model would refuse for one of those fields is listed.
    *Amended 2026-12-15:* the request timeout covers the answer's head
    and its whole body, so a daemon that stalls after its head ends the
    read as a late head does; the body is read up to 64 MiB (some 13,000
    entries) and a longer one is refused, not cut, since a cut list can't
    be read. A body cut short is bollard's own error for it.

## Decisions (maintainer, 2026-11-30: scripted output)

15. **`docker ps --json` is an object,** `{"schema":1,"containers":[…],
    "errors":[…]}`, by the cli-core spec's `--json` convention: every
    `--json` is one object with `"schema": 1`, so it can be versioned and
    carry its errors. The release candidates' bare array changes once,
    before 1.0.0.
16. **Partial failure is in the document:** `ps`'s failed inspects under
    `errors`, start/stop/restart's per job and per container, with the
    human text still on stderr. A fatal error leaves stdout empty, with
    the exit codes as before.
17. **`--json` on `docker start`, `stop` and `restart`:** the outcome of
    each job and each container's outcome, reason and error, from what
    today's controller reports; the steps stay on stderr and stdout
    carries the JSON alone (the shape in "`--json`" above).
18. **Wishes for more granular reporting:** what sb would need from
    the controller's Rust rewrite so `--json` can say more (error codes,
    per-container results, states and times, partial outcomes, readable
    events), added to the wish list below. The maintainer decides how
    they reach that project.

## Decisions (the maintainer, 2026-12-20: performance)

19. **The inspects read slim, over kept connections.** bollard reads
    every field of an inspect into its model, the environment, the host
    config and the health probes' output among them, and the client it
    builds keeps no connection (`pool_max_idle_per_host(0)`), so each
    inspect opens one. Giving it a client that keeps them
    (`connect_with_custom_transport`) would leave the whole model to be
    read. On a Unix socket sb sends the same request itself
    (`/v<version>/containers/<id>/json`) and reads the state (status, out
    of memory, exit code, error, start and finish times, the health
    word), the restart count, the creation time, the published ports and
    the labels a Traefik port can come from, mapped into bollard's model
    so the rows are built as before. The list and the inspects of one
    listing share up to 16 connections, closed when it ends: one kept
    longer could be used after the daemon closed it (dockerd closes no
    idle one while it runs). `tcp://` and
    `http://` stay on bollard.
    - **As decision 14's list:** bollard's error text for each failure,
      the daemon's message included, a 404 left out, at most 16 at a
      time, bollard's request timeout over the head and the whole body,
      and 64 MiB as the most an answer may hold. Unlike bollard's, an
      inspect whose body stalls after its head so ends at the timeout,
      and a field no row reads isn't parsed, so it can't fail one.
    - **The ID in the path:** one to 64 ASCII letters and digits, which
      every Docker ID is. Any other is left to bollard's own inspect,
      which escapes it or refuses it.
    - **motd's list** is read without labels and ports, into a row type
      that has neither ports nor a Traefik column, so nothing can show a
      container's unread ports as none. An entry whose labels or ports
      bollard's model would refuse is listed there; `ps` and the log
      picker refuse one with malformed ports or a malformed Traefik
      service label, as before.

## Wishes for the controller's Rust rewrite (sdc)

The controller is being rewritten in Rust, and things can be added
(decision 13). Each wish below comes from something sb's start, stop and
restart had to work around against today's controller (v1.0.8,
docs/platform-notes/docker-controller.md). Each says why it would help
and what sb would do with it. None is a requirement: sb keeps working
against today's API.

- **Streamed per-container progress or events:** today sb polls
  `job_status` (every 5 s once past its short first waits) and sees
  only `pending`, `running` and the final answer, so a 10-minute start
  shows one spinner with no sign of which container it is on. A stream of per-container events (Server-Sent
  Events or chunked JSON lines: "plex: starting", "plex: healthy",
  "radarr: blocked by plex") would let sb show each container as a
  sub-step of the wait, with no polling and no lag of up to 5 s on the
  end. *sdc-rust, the rewrite (not yet released), has a job event
  stream; sb follows it when it targets sdc-rust, and the poll cap
  stays 5 s until then (2026-12-02).*
- **Outcomes for a job that never ran:** v1.0.8's `outcomes`, `started`,
  `stopped` and `skipped` already cover every job that ran, done or
  failed: sb names a failed job's containers from them (decision 11),
  and could show a summary of a done one ("12 started, 3 already
  running, 1 ignored") today. But a job failed in the queue (a shutdown,
  its start dropped behind a shutdown's stop) has only a reason in
  `error`. Outcomes for the containers it would have touched would let
  sb say which ones were left as they were.
- **Health state in the outcomes:** a container counts as started when
  Docker says so. Its health check result (starting, healthy, unhealthy,
  none) in its outcome, and an option to wait for healthy, would let sb
  report "started but unhealthy" instead of a success the user finds out
  about later. The controller already reads health for its dependency
  ordering (`dependency_unhealthy`).
- **A versioned API with a features check:** sb can't tell which
  controller it talks to. `GET /version` (or a version field in `/ping`)
  with the API version and a list of features would let sb use streaming,
  health and cancel where they exist, and fall back to today's polling
  where they don't, without guessing from error codes.
- **Authentication, or a unix socket:** the controller listens on
  unauthenticated HTTP, on 127.0.0.1:3377 by default, so any local user or container
  with host networking can stop every container. A unix socket owned by
  root (mode 0600), or a token in a root-only file, would limit that to
  root. sb already relaunches as root for these commands, so it could
  use either at no cost to the user. The socket would also take sb's
  no-proxy and no-redirect rules off the table.
- **A cancel endpoint:** Ctrl-C ends sb's wait but not the job (decision
  5), so sb can only say the controller may still be at work.
  `POST /job/{id}/cancel` would let sb cancel the job it started when the
  user interrupts. sb would ask once and wait a few seconds for the
  cancelled status, so the notice could say what was stopped.
- **An explicit "still working" status:** `running` says nothing about
  progress, so sb can't tell a job that is slowly starting 40 containers
  from one that is stuck. A last-activity time or a progress count
  ("14 of 40") in the status would let sb show progress and tell a stuck
  job apart, rather than wait out the whole limit.
- **Its deadline while a job is pending:** sb hard-codes 600 s and 300 s
  because they are the controller's defaults (decision 12). Once a job
  runs, its `started_at` and `timeout` give its deadline. While it is
  `pending`, `started_at` is unset and nothing says how long the queue
  ahead of it will take. A deadline (`expires_at`) in the creation
  answer and the status, and the job's place in the queue, would let sb
  wait exactly as long as the controller will, queue time included, and
  drop the guess (Known limits).
- **The job ID and the job in the creation answer:** returning the same
  object as `job_status` from `POST /start` and `/stop`, with the plan
  (which containers it will touch, which are ignored or protected),
  would let sb show the plan before the wait, and catch a request that
  touches nothing.
- **Machine-readable errors:** errors are free text today (`{"error":
  "Invalid timeout"}`). A stable code beside the text (`queue_full`,
  `blocked`, `shutting_down`) would let sb say what is going on ("the
  controller is blocked: another operation, such as a backup, holds it")
  instead of the raw text.
- **A dry run:** `POST /start?dry_run=true`, answering with the plan and
  no job, would let `sb docker start --dry-run` show what would happen,
  ignored names and dependencies included.

**For `--json`'s more granular reporting** (decision 18, the maintainer,
2026-11-30): what sb would need, beside the wishes above, so that
`docker start`, `stop` and `restart --json` can say more than today's
controller lets them. Each is a wish, additive to the API, so an sb
that doesn't know of it is unaffected:

- **Stable error codes** beside every text, for a refused request
  (blocked, queue full, shutting down, invalid, not found) and for a
  failed job, so `--json` carries the code and a script tells a backup's
  block from a full queue; for a blocked controller, who blocks it and
  until when.
- **Per-container results and states** for every job, a job failed in
  the queue included: each container's outcome, reason and error, and
  its Docker state and health when the job ended.
- **Timings:** when the job was created, started and ended, its
  deadline (queue time included), and when each container's work began
  and settled, so `--json` can time a slow container and a restart's two
  phases apart.
- **Partial outcomes:** what a running job has done so far, and what a
  cancelled or timed-out one had done, in the same shape as a finished
  job's.
- **Events that can be read:** a stream of a job's events (one JSON
  object a line, resumable from the last one read), or a cursor on its
  status, so sb shows each container as it goes instead of polling, and
  a keep-alive, so a silent stream can be told from a dead one.

sb's `--json` keeps today's flat `outcome`, `reason` and `error` strings
and would add such detail as new keys (fields are only added). Whether
the rewrite already offers any of this, and how the wishes reach it, is
the maintainer's.
