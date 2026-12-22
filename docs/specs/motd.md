# Spec: `motd` (approved 2026-11-13)

Approved by the maintainer as drafted (2026-11-13); a change after the
maintainer's read-through becomes a fix
task.

This spec covers the `motd` module of the approved capability map (step 5 of
the build order, with `completion`). It builds `sb motd`, the command
Saltbox's `/etc/update-motd.d/01-motd` runs at every SSH login. The module
builds on `cli-core`, `term-ui`, `exec`, `host`, `config` and `docker`, which
are all approved and built, except for host's service list (see "Amendments
to other specs"). It is one plan, in the slices listed at the end.

## Assumptions

1. **sb-go's command is the reference** (`cmd/motd.go`, `motd/`, read at
   HEAD with motd history up to 4bb2bfe). sb keeps its flags, section keys,
   order, texts and exit codes. Every deviation is listed under
   "Differences from sb-go".
2. **The login is the main use.** Saltbox's `roles/motd` writes
   `01-motd` as `export FORCE_COLOR=1; export CLICOLOR_FORCE=1;
   /usr/local/bin/sb motd --all --title 'Saltbox' --font ivrit --type
   parchment`
   (https://github.com/saltyorg/Saltbox/blob/master/roles/motd/templates/01-motd.j2,
   defaults/main.yml). pam_motd runs it as root with stdout piped, and the
   user waits for it. Latency at login is therefore part of the contract
   (Success criteria 9 to 11).
3. **Saltbox installs** `lsb-release figlet jq toilet boxes` and
   `update-notifier-common` (roles/motd/tasks/main.yml). sb needs `toilet`,
   `boxes`, `loginctl`, `last`, `systemctl` and update-notifier's scripts.
   It does not need `lspci`, `lsb_release`, `uname`, `uptime`, `df` or
   `who`. It reads `/usr/share/misc/pci.ids` (Ubuntu's `pci.ids`
   package, which pciutils depends on) for GPU names when the file is
   there; without it GPUs show by number.
   *Amended 2026-11-28 (the maintainer's decision): every source sb motd
   reads must be on a default 22.04, 24.04 and 26.04 server install (the
   `ubuntu-minimal`, `ubuntu-standard`, `ubuntu-server` and
   `openssh-server` seeds); what Saltbox installs is no source. A default
   26.04 has no `last` (Ubuntu moved it to `wtmpdb`, which no seed
   installs), so Last login reads `/var/log/wtmp` itself, and User
   Sessions and Services ask systemd over D-Bus
   ([ADR-032](../decisions/ADR-032-systemd-over-d-bus.md)), not
   `loginctl` and `systemctl`. The banner's `toilet` and `boxes` stay
   (decision 1; the maintainer's decision of the same day), and so do
   update-notifier's scripts and `apt list`, Package Status' fallbacks
   (`update-notifier-common` is on a default install through
   `ubuntu-server`). The sources are in
   `docs/platform-notes/motd-sources.md`.*
   *Amended 2026-12-02 (the maintainer's decision; decision 30,
   [ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)): sb no
   longer runs `toilet` or `boxes`. It draws the banner with its own ports
   (`sb-toilet`, `sb-boxes`) from the files those packages install, read
   where the programs read them: fonts from `/usr/share/figlet` (the
   `figlet` and `toilet-fonts` packages) and the working directory, the
   box design from boxes' config lookup (`/etc/boxes/boxes-config` from
   the `boxes` package at a login with no `HOME`). A default install has
   none of them, so the banner there is the fallback, as before.*
4. **motd.yml** is `<saltbox root>/motd.yml` (`SB_SALTBOX_DIR` or
   `/srv/git/saltbox`). It is optional. Saltbox writes it with real
   credentials only for the `motd-generate-config` tag (0600, owned by the
   user). Its schema is `<saltbox root>/schema/motd.schema.yml`, identical to
   sb's pinned fixture
   `crates/config/tests/fixtures/saltbox-schemas/motd.schema.yml` (diffed
   2026-11-13).
5. **Root:** motd isn't exempt from cli-core's root rule (cli-core
   decision 3). Under pam_motd it already runs as root, so there is no
   relaunch and no prompt at login.
6. **Host facts in this spec were checked against public sources:**
   pciutils' `lib/names.c` at v3.7.0
   (https://github.com/pciutils/pciutils/blob/v3.7.0/lib/names.c), and the
   crates' sources at the versions named. No host data is quoted here.

## Objective

`sb motd` prints a banner, then one aligned `Key:  value` line per selected
section: system facts, packages, logins, disks, services, containers,
Traefik routers, download queues, downloaders and media servers. It is what
a Saltbox user sees at every SSH login. It must be quick, never hang the
login, never print a credential, and look like sb-go's MOTD except where
listed below.

### Flags (cmd/motd.go:68-100; the contract test checks them)

- **Sections (24):** `--apt --cpu --cpu-info --disk --distro --docker
  --emby --gpu --jellyfin --kernel --login --memory --nzbget --plex
  --processes --qbittorrent --queues --reboot --rtorrent --sabnzbd
  --sessions --systemd --traefik --uptime`, plus `--all`. As in sb-go,
  `--cpu` means the load averages and `--cpu-info` means the CPU model.
  `--traefik` also shows the Certificates line (decision 27), so sb-go's
  flag set stays as it is.
- **Banner (5):** `--title` (default `Saltbox`), `--type` (default `peek`;
  `none` means no box), `--font` (default `ivrit`), `--banner-file` and
  `--banner-file-toilet`.
- **Other:** `--share` and `--generate-config`; `--json`, new in sb
  (decision 28; the contract test lists it as an extension). No `-v/--verbose`
  (decision 9): `-v` is clap's parse error, exit 2, as in every command
  but `install` and `setup`. *Amended 2026-11-18 by the maintainer's decision: `-v` and `--verbose` are accepted, hidden from help, and change nothing; the run prints one notice on stderr before its steps, naming this run in the run log (`-v isn't needed: sb logs full detail to <file> (run <id>)`), once however often the flag is given (crates/sb/src/verbose.rs).*
- No arguments (`cobra.NoArgs`). The help texts are sb-go's.

### Command flow

1. **`--generate-config`** prints an example motd.yml and exits 0. It
   ignores every other flag, as sb-go does (`cmd/motd.go:107-114`).
   - The schema comes from `<root>/schema/motd.schema.yml` through
     `sb_config::schema::load` (decision 18).
   - The output is byte-identical to sb-go's `GenerateExampleConfig`
     (`motd/config.go:36-73`), but for the `colors` block since
     2026-11-19 (Difference 36, below). The sections are written in sb-go's fixed
     order: colors, emby, jellyfin, lidarr, nzbget, plex, qbittorrent,
     radarr, readarr, rtorrent, sabnzbd, sonarr, systemd.
   - Each section gets its `# description` comment. Its values are the
     schema's `example`s, with one example instance per `instances` list.
     Fields are written in the order name, url, apikey, token, user,
     password, timeout, enabled, and strings are quoted as Go's
     `strconv.Quote` does.
   - `colors` takes sb-go's charmtone defaults (`motd/config.go:157-185`),
     so the printed file looks as it does today. *Amended 2026-11-19 by
     the maintainer's decision (Difference 36): `colors` takes motd's
     built-in colours (decision 5), written from `Slot::built_in` in
     sb-go's layout and quoting (`"#RRGGBB"`), so the output is sb-go's
     but for that block.*
   - A schema that won't load is an error naming the file and the cause,
     exit 1.
2. **Selection.** `--all` turns every section on. With no section selected,
   sb fails with sb-go's text, `no information selected to display (use
   --all or specific flags)`, exit 1.
3. **Banner validation.** This runs only when a banner will be drawn, that
   is, with no `--banner-file` and a non-empty `--title`.
   - `--type` must be `none` or one of sb-go's 59 boxes designs
     (`motd/banner.go:18-25`). Otherwise sb fails with `invalid banner type
     specified: X` and the list in 4 columns of 16 (sb-go's layout), exit 1.
   - `--font` is checked only when it is given explicitly. It must be
     `term`, or `<font>.flf`/`.tlf` in `/usr/share/figlet` or the current
     directory (`motd/banner.go:28-54`). Otherwise sb fails with `invalid
     font specified: X` and the fonts, **sorted**, in sb-go's columns,
     exit 1.
   - *Amended 2026-12-02 (decision 30): both checks are unchanged. They
     are sb-go's, run before the banner is drawn; sb-toilet's own lookup
     (`toilet` spec, "Font lookup") then finds the file the check found.*
4. **motd.yml** is read and checked once (decisions 3 and 17), before
   collection starts.
5. **Banner and collection run concurrently** (decision 25). The banner is
   still printed first, before any section line.
   - With `--banner-file`, the file is printed raw, or piped through
     `toilet <args>` when `--banner-file-toilet` is set. The args are
     split with `shlex` and passed as argv, never through a shell.
   - Without one, the banner is `toilet -f <font> <title>`, piped through
     `boxes -d <type> -a hc -p h8` unless the type is `none`
     (`motd/banner.go:88-164`).
   - Each child runs through exec with a 5 s timeout, the input given on
     stdin.
   - A missing `toilet` prints `--- <title> ---` plus sb-go's warning on
     stderr. A missing `boxes` prints toilet's output alone, plus a
     warning. An unreadable banner file is an error, exit 1, with sb-go's
     text `could not read banner file '<path>': <cause>`.
   - *Amended 2026-12-02 (the maintainer's decision; decision 30,
     ADR-035): no child runs. The banner is drawn in process on
     cli-core's blocking pool, still beside collection (decision 25),
     with the same inputs and the same fallbacks:*
     - *The title is `sb_toilet::run(["-f", <font>, <title>])` with
       `/usr/share/figlet` and the working directory (an unreadable one
       left relative, as before), then, unless the type is `none` or empty,
       `sb_boxes::draw(<type>, <toilet's output>, padding 8, colour as
       sb's stdout)` with `Lookup::from_env()`: the same `toilet -f
       <font> <title> | boxes -d <type> -a hc -p h8`, argument for
       argument, so a title that starts with `-` still reads as an
       option.*
     - *Amended 2026-12-15 (Difference 45): the title is
       `sb_toilet::run(["-f", <font>, "--", <title>])`, so a title that
       starts with `-` is drawn as written. A failure's message still
       names `toilet -f <font> <title>`, as sb-go ran it.*
     - *A banner file with `--banner-file-toilet` is
       `sb_toilet::run(<shlex's words>, <the file's bytes>)`.*
     - *"The program is missing" becomes "its files aren't there":
       sb-toilet's failure with `fonts_missing()` (the font doesn't load
       and its directory doesn't exist) takes the missing-toilet path,
       `--- <title> ---` or the file's text raw, with today's warning;
       sb-boxes' `NoConfig` takes the missing-boxes path, toilet's output
       alone with today's warning. The warnings name what is missing
       (Difference 44): `no fonts in <dir>, using fallback banner`, `no
       fonts in <dir>, cannot process banner file` and `no boxes config
       file found, using toilet only`, `<dir>` being the font directory
       looked in.*
     - *Every other failure takes the failing-child path with today's
       warnings: `Error running toilet: …`, `Error creating banner: …`
       with `Command output: …`, `Error creating banner from file: …`,
       `Error running boxes: …` with `Boxes stderr: …`. The message is
       today's: the command as sb-exec showed it (the program's name and
       its arguments joined by spaces, unquoted), then ` exited with code
       <n>`; the output and stderr are toilet's and boxes' own texts and
       codes, byte for byte (an unknown font: `error: could not load font
       <font>`, 255; a design missing from the host's file: `boxes:
       unknown box design -- <type>`, 1).*
     - *boxes' messages on a success (a parent config not found, a design
       skipped for a syntax error) go to the run log, as they were never
       shown.*
6. **Collection.** Each selected section runs as one tokio task, and each
   instance within a section as its own task (decision 11).
   - Each section is capped at 30 s (sb-go's `defaultProviderTimeout`).
     A section that times out shows `Error: provider timed out after
     30s`.
   - A panic in a section shows `Error: panic occurred (<message>)`, with
     the message redacted (decision 12). The other sections still print.
7. **Layout** (sb-go's `displayMotd`, `cmd/motd.go:202-339`):
   - Results come in sb-go's fixed order: Distribution, Kernel, Uptime,
     Load Averages, Processes, CPU, GPU, Memory Usage, Package Status,
     Reboot Status, User Sessions, Last login, Disk Usage, Services,
     Docker, Traefik, Certificates, Download Queues, SABnzbd, NZBGet, qBittorrent,
     rTorrent, Plex, Emby, Jellyfin. sb adds a `Config:` line, first, when
     motd.yml has issues (decision 3).
   - A section with an empty value is hidden.
   - Keys are padded to the longest shown key plus 2, in the label colour.
   - Continuation lines are indented to the value column.
   - One blank line ends the output.
   - Exit 0, whatever a section shows (decision 23).
8. **`--share`** runs one filter over every value line before it is printed
   (decision 7).

### `--json` (decision 28)

`sb motd --json` prints the chosen sections as one line of JSON on
stdout, for scripts and status pages. The conventions are the cli-core
spec's for every `--json`: `"schema": 1` first, fields only ever added
within a schema, stdout pure JSON (cli-core's `json::line`, C0, C1 and
DEL escaped), and a run that stops (Ctrl-C, an error) writes nothing to
stdout. *Amended 2026-11-30: this said `sb docker ps --json` carried
`schema` too, which its bare array didn't until that date.*

- **Selection:** the same section flags and `--all`. No section chosen
  is the selection's error, exit 1. No banner is drawn, and its flags
  aren't read, so an unknown `--type` or `--font` isn't checked.
  `--json` with `--generate-config` is a usage error, exit 2.
- **Values are plain:** no colour, whatever `--color` or
  `CLICOLOR_FORCE` say. `--share` masks every string in the document:
  values, instance names and errors.
- **motd.yml's issues** (the `Config:` line on screen) go to stderr as a
  warning.
- **The document:**
  `{"schema":1,"sections":[{"section":"<name>","state":"<state>",...}]}`,
  the sections in display order. `state` is `shown` (with `value`, or
  `instances` for the HTTP providers), `empty` (the line is hidden:
  nothing to show, or a provider section with no usable instance), or
  `error` (with `error`, the line's text: `Not available`, `Error: …`,
  or a section's sb-go sentence for no answer). Each instance is
  `{"name","value"}` or `{"name","error"}`, sorted by name as on screen.

Each section's `value` (counts are numbers, sizes in bytes where the
source gives bytes; a `text` field is the line as shown, plain), its
keys, and those of each object in it, in the order below (*amended
2026-11-30, decision 28: they were sorted*); keys that are the app's
own text (a queue's `statuses`) are sorted:

| `section` | `value` |
|---|---|
| `distribution` | `name`, `codename` (`null` when none) |
| `kernel` | `release` |
| `uptime` | `seconds`, `text` |
| `load_averages` | `one`, `five`, `fifteen` |
| `processes` | `count` |
| `cpu` | `model`, `sockets`, `cores`, `threads` (cores and threads per socket) |
| `gpu` | `devices`: `[{name}]`; none is `empty` |
| `memory` | `used_bytes`, `free_bytes`, `cached_bytes`, `available_bytes`, `total_bytes` |
| `packages` | `updates` (0 when up to date, `null` when unknown), `text` |
| `reboot` | `required`, `packages` (from the flag file's `.pkgs`), `text`; no reboot is `empty` |
| `sessions` | `active` |
| `last_login` | `user`, `from` (`null` with no login), `text` |
| `disk` | `mounts`: `[{target, used_percent, size_bytes, level}]`, `level` `low`, `high` or `critical` as the bar's colour |
| `services` | `services`: `[{name, display, state, status}]`: the unit, the name shown, systemd's active state, the status as shown |
| `docker` | `total`, `running`, `need_attention`: `[{name, status}]` |
| `traefik` | `running`, `total`, `active`, `need_attention`: `[{name, problem}]`, `text`; the counts `null` when the container isn't up |
| `certificates` | `total`, `valid`, `expiring_soon`, `expired`, `first_not_after` (RFC 3339), `days` (whole days to it, rounded down, so below 0 from the moment it passes: -1 within its first day); the last two `null` when not known; hidden is `empty` |
| `plex`, `emby`, `jellyfin` | per instance: `active`, then each kind the line counts, in snake case and in the line's order (`direct_play`, `transcode`, `direct_stream`, and Plex's `other`, Jellyfin's `remux`, each server's own order) |
| `sabnzbd`, `nzbget` | per instance: `items`, `left`, `size`, `speed` (as shown; `null` when paused), `paused` |
| `qbittorrent`, `rtorrent` | per instance: `down`, `up` (as shown), `downloading`, `seeding`, `stopped`, `errored` |
| `queues` | per instance: `app` (`sonarr`, `radarr`, `lidarr`, `readarr`), `items`, `statuses` (each status's count, the app's text; statuses that read the same once made safe add up, *amended 2026-12-15*) |

An example, `sb motd --kernel --memory --plex --json` (one line,
wrapped here):

```json
{"schema":1,"sections":[
 {"section":"kernel","state":"shown","value":{"release":"6.8.0-90-generic"}},
 {"section":"memory","state":"shown","value":{"used_bytes":5957156864,
  "free_bytes":1264197632,"cached_bytes":6979321856,
  "available_bytes":10737418240,"total_bytes":16694575104}},
 {"section":"plex","state":"shown","instances":[
  {"name":"Plex","value":{"active":1,"direct_play":1,"transcode":0,
   "direct_stream":0,"other":0}}]}]}
```

### Sections

All texts are sb-go's unless the Differences list says otherwise. Any value
that comes from outside sb goes through `DisplayText` (decision 24). That
covers names, statuses, router names, error bodies, display names and
mount points.

| Section | Source in sb | sb-go's source |
|---|---|---|
| Distribution | `/etc/os-release` `PRETTY_NAME` and `VERSION_CODENAME`, formatted as `PRETTY_NAME (codename)` | `lsb_release -ds`, `-cs` |
| Kernel | `rustix::system::uname().release()` | `uname -r` |
| Uptime | `procfs::Uptime`, formatted as procps' `uptime -p` without `up ` (forms pinned per release, below) | `uptime -p` |
| Load Averages | `procfs::LoadAverage`, two decimals, as `/proc/loadavg` prints them | `/proc/loadavg`, then `uptime` |
| Processes | `procfs::process::all_processes()` counted, on the blocking pool | numeric `/proc` dirs, then `ps ax` |
| CPU | `/proc/cpuinfo` read in one pass as `procfs::CpuInfo` reads it, keeping the five fields the line uses (*amended 2026-11-21, performance research round 5: `CpuInfo` keeps every field of every processor, 4 M instructions at a login on many threads*): the model with ` N-Core…` stripped, sockets, cores and threads (`motd/info.go:644-783`) | `/proc/cpuinfo` |
| GPU | sysfs `/sys/bus/pci/devices/*/{class,vendor,device,revision}`, classes 0300, 0302 and 0380, names from the host's `/usr/share/misc/pci.ids` through sb's own parser (decision 2), sb-go's BMC exclusions (`motd/info.go:780-790`) | `lspci` |
| Memory Usage | `procfs::Meminfo`: MemAvailable, or else Free+Cached+Buffers; sb-go's `xG used, free, cached, available, total` | `/proc/meminfo` |
| Package Status | update-notifier's `updates-available` file, then `/usr/lib/update-notifier/apt-check --human-readable --no-esm-messages`, then `apt list --upgradable` (children, 5 s each; `motd/info.go:372-570`) | same |
| Reboot Status | `/var/run/reboot-required` and `.pkgs`; without the flag file the line is hidden (difference 37) | the same files, then `/usr/lib/update-notifier/update-motd-reboot-required` |
| User Sessions | logind over D-Bus (sb-host's `logind`): `org.freedesktop.login1.Manager.ListSessions`, then each session's `Class` and `State` properties, counting the sessions of a login's class that aren't `closing` (decision 6, Difference 7; *amended 2026-11-28, ADR-032: was `loginctl list-sessions` and `show-session`*) | `who` |
| Last login | `/var/log/wtmp` read by sb, glibc's `struct utmp` records newest first, the login chosen and its end read by util-linux `last`'s rules (decision 6, "Last login" below), with sb-go's text `user at Day Mon D HH:MM until HH:MM (dur) from IP` (*amended 2026-11-28: was `last -w -n 5`*) | `last -n 5`, then `lastlog -u root`, then `who -u` |
| Disk Usage | `procfs` mountinfo plus `rustix::fs::statvfs`, with df's rules (below) and the bar of decision 8 | `df -H -x … --output=target,pcent,size` |
| Services | `sb_host::services(filters)` with motd.yml's `systemd` additions and display names (`motd/systemd.go`); the list comes from systemd's manager over D-Bus (*amended 2026-11-28, ADR-032, the host spec's service list: was systemctl's JSON*) | `host.GetFilteredServices` |
| Docker | sb-docker's `connect::standings`: `sb docker ps`'s containers, states and statuses without their ports (decision 13; *amended 2026-12-20: was `connect::rows`*) | `systemctl is-active docker`, `docker ps -a` |
| Traefik | the same listing's `traefik` row, then reqwest `GET http://traefik:8080/api/http/routers` with a 3 s connect timeout (decision 15), its client without the platform's root certificates for a plain-http base and no proxy variable | `docker ps`, `curl` |
| Certificates | Traefik's API: `GET /api/overview`'s `certificates` counts and `GET /api/certificates?sortBy=validUntil&per_page=1`'s one certificate, alongside the routers request (decision 27, below) | none (Difference 34) |
| Download Queues | Sonarr, Radarr, Lidarr and Readarr `/api/v3/queue` (v1 for Lidarr and Readarr), 100 records per page until done, `X-Api-Key`; after a full page, the pages its total says are left four at once, counted in page order | golift.io/starr |
| SABnzbd | `GET <url>/api?mode=queue&output=json&apikey=…` | same |
| NZBGet | JSON-RPC `status` then `listgroups`, with Basic auth | same |
| qBittorrent | `POST /api/v2/auth/login` (1 s), then `GET /api/v2/sync/maindata?rid=0` (20 s), counting every state | autobrr/go-qbittorrent |
| rTorrent | XML-RPC on quick-xml: `system.hostname` (1 s), then one `system.multicall` request with one `d.multicall2` and the two global rates (20 s) | saltydk/go-rtorrent |
| Plex | `GET <url>/status/sessions`, `X-Plex-Token`, JSON | same |
| Emby | `GET <url>/emby/Sessions`, `X-Emby-Token` | same |
| Jellyfin | `GET <url>/Sessions`, `Authorization: MediaBrowser Token="…"` | sj14/jellyfin-go |

**HTTP instances** (sb-go's rules, from the providers' files):
- A section is shown when it exists in motd.yml, `enabled` isn't false
  and it has instances.
- An instance with `enabled: false` is skipped.
- Instances are fetched concurrently and listed by name.
- With one instance, the summary is shown alone. The exception is the Arr
  queues, which always show names. With several, each line starts with
  `Name:` padded, in the app_name colour.
- The default timeout is 1 s per request. A configured `timeout`
  (seconds; fractions only where the schema allows them, Difference 19)
  replaces it. For qBittorrent and rTorrent, it replaces the 20 s data
  timeout, and the 1 s fast check stays. Every timeout is
  capped by what is left of the section's 30 s (sb-go's
  `timeoutFromContext`, `motd/queue.go:551-571`).
- An error shows as `Error: <first line, redacted>` in the error colour.
- Every HTTP client is one `sb_config::http::Http` (reqwest with rustls,
  1 MiB body cap) built once per run. It loads the platform's root
  certificates unless every instance the chosen sections may ask (on, in
  an app section that is on, with a URL) is plain `http` and no proxy
  applies (no `Via` proxy, and under `System` no `HTTP_PROXY`,
  `http_proxy`, `ALL_PROXY` or `all_proxy`), Traefik's rule: such a run
  verifies no certificate, and an https request through it would fail
  its handshake. *Amended 2026-11-21 (performance research, round 5):
  about 15 M instructions and 800 syscalls less on such a file; Saltbox
  writes https URLs, which load them as before.* qBittorrent's main data and
  rTorrent's multicall, which list every torrent, are read whole up to
  64 and 16 MiB, and a larger answer is an error line (verification
  notes, M45).

**Last login, from wtmp** (decision 6, Difference 8; the maintainer,
2026-11-28). These rules are the reference for sb-go too.
- **The file** is `/var/log/wtmp` (`SB_MOTD_WTMP` in the tests), mode
  0664 `root:utmp` on every release, so any user may read it. sshd writes
  it on all three releases (the platform note). It is opened with
  `O_NOFOLLOW | O_NONBLOCK | O_NOCTTY` and read only when it is a
  regular file with one link (`/var/log` is `root:syslog 0775`, so a
  link or a FIFO there must not redirect or hold the read); otherwise it
  reads as missing.
- **The records** are glibc's `struct utmp`, in the machine's byte order,
  as each release's headers and compilers lay it out (glibc 2.35, 2.39
  and 2.43, `bits/utmp.h`; `__WORDSIZE_TIME64_COMPAT32` is 1 on x86_64
  and 0 on aarch64):

  | Field | amd64 offset, size | arm64 offset, size |
  |---|---|---|
  | `ut_type` (short) | 0, 2 | 0, 2 |
  | `ut_pid` | 4, 4 | 4, 4 |
  | `ut_line` | 8, 32 | 8, 32 |
  | `ut_user` | 44, 32 | 44, 32 |
  | `ut_host` | 76, 256 | 76, 256 |
  | `ut_tv.tv_sec` | 340, 4 (unsigned from glibc 2.40, signed before; read unsigned) | 344, 8 (signed) |
  | the record | 384 | 400 |

  A text field ends at its first NUL or at its end (`last`'s
  `mem2strcpy`). Whole records are read from the file's start; a partial
  record at the end is left out, as glibc's reader stops at a short read.
  util-linux `last` aligns its reads to the file's end instead, so a
  partial tail would shift every record it reads.
- **The walk** is util-linux `last`'s `process_wtmp_file` without
  options (`login-utils/last.c` at v2.39.3, the same in v2.37.2 and
  v2.41.3 for these rules:
  https://github.com/util-linux/util-linux/blob/v2.39.3/login-utils/last.c),
  newest record first:
  1. A record's type is corrected as `last` corrects it: a `ut_line`
     starting with `~` is a shutdown (user `shutdown`), a boot (`reboot`)
     or a run level (`runlevel`); otherwise a record that isn't a
     `DEAD_PROCESS` (8) with a user and a line, the user not starting
     with `LOGIN`, is a `USER_PROCESS` (7), and one without a user is a
     `DEAD_PROCESS`.
  2. A shutdown, a boot, and a run level `0` or `6` (`ut_pid & 255`) end
     the boot that the records after it belonged to: the logouts seen so
     far are forgotten, and a login older than it ended `down` after a
     shutdown, else `crash`, at that record's time.
  3. A `DEAD_PROCESS` with a line is a logout, kept by its line. sb
     keeps at most 4,096 lines at once (`last` keeps every one): a
     logout on a new line past them forgets those kept so far, the
     newest, and the walk goes on. A real wtmp has a handful (`pts/N`).
  4. The first `USER_PROCESS` is the last login. Its end is the nearest
     newer logout kept for its line; else, after a boot ended (2), `down` or `crash`; else it is
     open: still logged in, unless `last`'s `is_phantom` says it's gone.
     It is gone when its time is before this boot (now less
     `CLOCK_BOOTTIME`, `last`'s `get_boot_time` in `lib/monotonic.c`;
     `/proc/stat`'s `btime` is the same second), when the user isn't known (`getpwnam`), when
     `/proc/<ut_pid>/loginuid` reads another uid or no number, or, without
     that process or file, when `/dev/<ut_line>` is missing or owned by
     another uid. A `ut_line` that isn't a relative path of plain parts
     (`/x`, `..`) is gone without a look (`last` would stat what it names).
     The `/dev/<ut_line>` owner can still read a login as open when
     another terminal of the same user holds that pty number, as `last`
     does.
  5. **A gone login's end comes from the journal** (the maintainer,
     2026-11-28): sb motd runs as root and can read it. For a login that
     (4) reads gone, with no logout in wtmp, logind's own entries give
     the end, by structured fields alone, never a message's text:
     - of the entries with `MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66`
       (logind's "New session") and `LEADER=<ut_pid>` whose time is
       within 60 s of the wtmp login, either way, the nearest to it; its
       `SESSION_ID` and `_BOOT_ID`;
     - the oldest entry with `MESSAGE_ID=3354939424b4456d9802ca8333ed424a`
       ("Removed session") and that `SESSION_ID` and `_BOOT_ID`, at or
       after the first one's time: the end, which reads as a logout at
       that time, `until HH:MM (duration)`.
     - Both lookups also match `_SYSTEMD_UNIT=systemd-logind.service` and
       `_UID=0`, journald's trusted fields, which it sets from the
       writing process and no client can give (systemd.journal-fields(7),
       "Trusted Journal Fields"; *2026-11-28, the maintainer's decision*):
       `MESSAGE_ID`, `LEADER` and `SESSION_ID` are fields any local user
       can write (`logger --journald`), and root's read takes in the
       users' journals, so a forged "Removed session" would end the
       session early, and 32 forged "New session" entries would hide the
       real one. logind's entries carry both fields on 22.04, 24.04 and
       26.04 (the platform note).
     - The window's edges count (60 s either way, inclusive), and so
       does a removal in the same second as the start. The nearest
       entry decides: one without a `SESSION_ID` or a `_BOOT_ID` gives
       no end, and no other entry is tried.

     sshd's wtmp `ut_pid` is logind's session leader for a normal user's
     login on 22.04, 24.04 and 26.04, and for root's on 26.04: the
     process that writes sshd's `pam_unix` session entries (the platform
     note). For root on 22.04 and 24.04 it isn't, and the lookup finds
     no end (Known limits). logind writes these entries for every class
     but `background` (a terminal login is `user`). Each lookup reads the newest 32 matching
     entries; the two run on the blocking pool within 5 s. No match, a
     journal that can't be opened, read errors that leave no match, or
     the limit: the login stays gone, its text without `until`. The motd
     never fails on the journal. The journal is the host's
     (`SB_JOURNAL_DIR`'s in the tests, as `sb logs`), read as the host's
     release reads it. In journalctl's terms, for sb-go: `journalctl -o
     json -n 32 MESSAGE_ID=8d45620c1a4348dbb17410da57c60c66 LEADER=<pid>
     _SYSTEMD_UNIT=systemd-logind.service _UID=0`, then `journalctl -o
     json -n 32 MESSAGE_ID=3354939424b4456d9802ca8333ed424a
     SESSION_ID=<id> _BOOT_ID=<boot> _SYSTEMD_UNIT=systemd-logind.service
     _UID=0` (each match a different field, so journalctl ANDs them), the
     times from `__REALTIME_TIMESTAMP`.
     Why logind's entries and not sshd's `session closed`: sshd writes
     none when its session process is killed, logind removes the session
     once its last process ends; and sshd's entry has no catalogue ID,
     so finding it among the same process's other entries would need its
     text.
  6. No login, and a missing, unreadable or empty file, read `No recent
     logins`. sb-go's `-n 5` window, in which five newer boots hid a
     login, is gone: the newest login shows however many boots came
     after it.
- **The text** keeps sb-go's forms, the user, date, end and source in
  the value colour:

  | Case | Text |
  |---|---|
  | logged out | `sbuser at Sat Nov 14 23:10 until 23:11 (00:01) from 192.0.2.9` |
  | still logged in | `sbuser at Sat Nov 14 23:10 (still logged in) from 192.0.2.9` |
  | gone, no logout recorded, the journal's end (5) | `sbuser at Sat Nov 14 23:10 until 23:11 (00:01) from 192.0.2.9` |
  | gone, no end anywhere | `sbuser at Sat Nov 14 23:10 from 192.0.2.9` |
  | ended by a shutdown or a crash | `sbuser at Sat Nov 14 23:10 until down (00:01) from 192.0.2.9`, `... until crash (1+02:03) from ...` |
  | no host (a console) | `... from local` |
  | none | `No recent logins` |

  The date is `last`'s ctime form cut to the minute with the day
  unpadded (`%a %b %-d %H:%M`; sb-go joined `last`'s fields with one
  space), the end `%H:%M`, both in the local zone (`/etc/localtime`, else
  UTC; `TZ` isn't read, as the log viewer's). The duration is `last`'s
  `list`: `D+HH:MM` from a day on, else `HH:MM`, minutes and, past a day,
  hours without a sign, and `-00:MM` for less than an hour below zero
  (a clock set back). The source is `ut_host`
  as written, whole (sb-go's `last -n 5` cut it at 16 columns and the
  user at 8), and `local` when it is empty.
- **On 26.04** wtmp holds logins only: systemd 259 ships no `/run/utmp`
  and no `systemd-update-utmp`, so glibc's `logout()` fails at every
  logout, and OpenSSH writes the logout record only when it succeeded
  (`syslogin_perform_logout`,
  https://github.com/openssh/openssh-portable/blob/V_10_2_P1/loginrec.c).
  No boot or shutdown is recorded either. So the last login is `(still
  logged in)` while its process lives; once it is gone, its end comes
  from the journal (5), `until HH:MM (duration)`, and without one there
  it reads `user at Day Mon D HH:MM from IP`.

**Disk Usage, df's rules.** The mounts come from `/proc/self/mountinfo`.
- The filesystem types tmpfs, overlay, fuse.mergerfs and fuse.rclone
  are skipped, as are mount points under /dev, /sys, /proc and /run
  (sb-go's filters), and squashfs (difference 46).
- So are df's dummy filesystems (zero total blocks), and duplicate mounts
  of one device, using coreutils' `filter_mount_list` rule
  (https://github.com/coreutils/coreutils/blob/master/src/df.c).
- Percent is `used / (used + avail)` rounded up, where `used = f_blocks -
  f_bfree` and `avail = f_bavail`, in `f_frsize` units.
- Sizes are df `-H`'s SI form: powers of 1000, rounded up, one decimal
  below 10.
- The line is `%-30s%3d%% used out of %4s`, followed by the bar on the
  next line.
- Levels: low below 80, high below 90, critical from 90.
- The container matrix compares sb's lines with `df`'s on each release
  (Testing).

**GPU names** (decision 2). The device IDs come from sysfs. The names
come from the host's `/usr/share/misc/pci.ids`, the file lspci reads,
through a small parser of sb's own (`gpu.rs`):
- The file is read with cli-core's `read_small`-style cap (8 MiB; the
  file is about 1.4 MB), as UTF-8 with invalid bytes replaced, and only
  the vendor lines (`vvvv  name`) and their device lines (a tab, then
  `dddd  name`) are used. Subsystem lines (two tabs), comments (`#`),
  and the class section (from the first `C ` line on) are skipped. sb
  reads only the wanted vendors' blocks: it jumps to each one's vendor
  line (memmem over the lines that start with the ID's first digit),
  not reading the file line by line (the maintainer, 2026-11-21); a
  block ends at the next line at the left margin. A malformed line in
  those blocks, or one that starts with a wanted vendor's ID, is
  skipped and counted in the run log; the other lines aren't read, so
  their malformed lines aren't counted.
- Each display-class device reads `<vendor> <device>`. Where the device
  ID isn't in the file, it reads `<vendor> Device <dddd>`; where the
  vendor isn't either, `Device <vvvv>:<dddd>`. These are pciutils' forms
  for unknown IDs (`names.c`, `format_name_pair`, names.c:108-113).
- A missing or unreadable file is not an error: every device reads in
  those unknown-ID forms, and the run log records why the file wasn't
  read. lspci without the file names the devices from udev's hwdb, which
  Ubuntu hosts have; without the hwdb too, it writes `Class 0300: Device
  vvvv:dddd`, which sb-go's class match leaves out (Difference 25).
- ` (rev xx)` is appended when the sysfs `revision` is not zero, as lspci
  does. Devices are ordered by PCI address, as lspci orders them.
- Names go through `DisplayText`, like any text sb didn't write.

So the names match lspci's on that host (difference 21), except where
lspci asks udev's hwdb (differences 22 and 25).

**Certificates** (decision 27; the maintainer, 2026-11-17). One line from
Traefik's API (v3.7.0 and later; Saltbox pins `traefik:v3.7`), shown with
`--traefik`. It never reads `acme.json`, which holds the private keys.
- **Requests**, only when the `traefik` row is up, made alongside the
  routers request and limited as it is (3 s to connect, 5 s in all, the
  1 MiB body cap, the same proxy setting):
  - `GET <base>/api/overview`: its `certificates` object, `{"total",
    "warnings", "errors"}`. Traefik counts as a warning a certificate
    with under 30 days left, and as an error one past its `notAfter`
    (`pkg/api/handler_overview.go`, `getCertificatesSection`; its
    generated default certificate is never counted).
  - `GET <base>/api/certificates?sortBy=validUntil&per_page=1`: the one
    certificate that expires first (Traefik sorts by `notAfter`,
    ascending by default), for its `notAfter` (RFC 3339, read with jiff).
    One page of one is all the line needs, so the line pages nothing.
- **The line**, in the format and colours the Traefik line uses
  (`summary`'s slots): the counts in the value colour when all are
  valid; with any expiring, the total and that count in the warning
  colour; with any expired, the total and that count in the error
  colour. `valid` is the total less both. Inside the brackets each count
  shows only when it is above 0 (the maintainer, 2026-11-17):
  `1 certificate (1 expiring soon), next expires in 1 day`, `1
  certificate (1 expired), earliest expired today`.
  - `3 certificates (3 valid), next expires in 38 days`
  - `3 certificates (2 valid, 1 expiring soon), next expires in 12 days`
  - `3 certificates (1 valid, 1 expiring soon, 1 expired), earliest expired 3 days ago`
  - `1 certificate (1 valid), next expires in 61 days` (singular).
  - The days are whole days to or since the first `notAfter`, against
    the host's clock, rounded down: `in 1 day`, `in N days`, and `today`
    when less than a day is left; `1 day ago`, `N days ago`, `today` once
    it has passed. The number, or `today`, takes its state's colour:
    value, warning under 30 days, error once passed.
  - The wordings are the maintainer's choices (2026-11-17): `expiring
    soon` for Traefik's warning, `earliest expired N days ago` once the
    first has passed, and `Traefik is serving no certificates` for a
    total of 0.
- **When it shows nothing else:**
  - The Traefik line already says the container is down or the API isn't
    accessible: the Certificates line is hidden (empty). The line goes by
    its own overview request, made beside the routers': a failure of only
    one of the two, a passing hiccup, shows in only one of the lines.
  - The overview has no `certificates` (Traefik before v3.7.0, or no TLS
    manager): hidden.
  - `total` is 0: `Traefik is serving no certificates`.
  - The overview's status isn't a success (2xx), or its body isn't the
    expected JSON: `Error: unexpected answer from Traefik (HTTP <code>)`
    in the error colour (Difference 11's text).
  - The certificates request fails, or its `notAfter` doesn't parse: the
    counts alone, without `, next expires …`, and a warning in the run log.
- **No domain is shown** (no `sans`, no `commonName`), so `--share` has
  nothing of the line's own to mask; it still runs over the line.
- **The run log** records the section's outcome and time as every
  section's (decision 26), and each failed request as a warning without
  its URL, as Traefik's.

**Secrets** (decision 12). motd.yml's `token`, `apikey` and `password`
(typed `string` in the schema), and SABnzbd's `apikey` query parameter,
never reach stdout, stderr or the run log.
- Credentials travel in headers or Basic auth wherever the API allows
  (4bb2bfe). SABnzbd has to take its key in the query.
- Every error text from a provider is built from reqwest's error
  `without_url()`
  (https://docs.rs/reqwest/0.13.5/reqwest/struct.Error.html#method.without_url),
  then each configured credential is removed with
  `sb_config::secret::hide`, raw and percent-encoded, and replaced by
  `[REDACTED]`. Then it is cut to its first line.
- Run-log records name the instance by its name and its configured base
  URL through `sb_config::http::loggable_url`, with the query removed.
  They never carry the request URL.
- The panic message on its error line and the `Config:` issues get the
  same treatment. The issue line shows only a count. (cli-core's panic
  hook records a panic's own message in the run log as it is, before
  motd's line is made; no known panic carries a credential, M44's
  security review.) The run log gets the issues with their
  positions, through config's `secret_paths` with Task 60's credential
  paths.

### Differences from sb-go (the complete list)

1. **No `-v`** (decision 9): it is a parse error, exit 2, and the detail
   goes to the run log. sb-go printed DEBUG lines to stdout, so they
   ended up in the login MOTD itself. *Amended 2026-11-18 by the maintainer's decision: `-v` and `--verbose` are accepted, hidden from help, and change nothing; the run prints one notice on stderr before its steps, naming this run in the run log (`-v isn't needed: sb logs full detail to <file> (run <id>)`), once however often the flag is given (crates/sb/src/verbose.rs).* The login's
   `sb motd` passes no `-v`, so its output is unchanged.
2. **An invalid motd.yml** prints `Config:  motd.yml has N issue(s); run
   sb validate-config` and skips only the config-driven parts: the HTTP
   sections, the colours, and Services' additions (decision 3). sb-go hid
   every config section silently. A fractional `timeout` is such an
   issue in both, as Saltbox's schema takes a whole number there
   (Difference 19). *Amended 2026-11-21 (decision 29): at login the file is parsed but not
   checked against its schema, as sb-go's motd doesn't validate it
   there either. The line shows for a file that doesn't parse (a syntax
   error, a duplicate key, a tag that doesn't fit its text) or can't be
   read; what only the schema faults reads leniently: a value of another
   type as absent, an unknown key or a section in the older bare-list
   form as nothing, a fractional `timeout` as its fraction.
   validate-config, `sb edit` and `sb update` still check the file.*
3. **The older bare-list form** (`sonarr: [ {...} ]`) is migrated by
   validate-config and `sb update` to the current form (decision 4),
   with a backup of the original; motd itself reads it as an issue under
   difference 2 until then. sb-go's motd read it as it was.
4. **Without motd.yml, or with a colour key absent,** sb's palette applies
   (decision 5). sb-go used its charmtone defaults. *Amended 2026-11-19
   (decision 5): motd's built-in "GitHub Dark Colorblind" colours apply
   there, not sb's palette.* Saltbox always writes
   the colour block, so most hosts look the same in both.
5. **Redaction reads `[REDACTED]`** (term-ui's form). sb-go wrote
   `<redacted>`. Provider errors no longer carry the request URL.
6. **`--share`** masks IP addresses in every line, and host names in the
   last-login source, in every provider error, and wherever a configured
   instance's host appears (decision 7). sb-go masked only the last-login
   IP, and wrote a last-login host name as `xxx.xxx.xxx.xxx`. An address
   std's parser refuses (`192.0.2.300`) stays, where sb-go's pattern masked
   any four dotted numbers in its last-login fallbacks, and `::1` and
   other addresses that start with a colon are masked, which sb-go's
   `\b` before them missed (M47).
7. **User Sessions comes from logind** (decision 6). sb-go read `who`,
   which reads utmp, and utmp is gone on newer Ubuntu. Sessions of the
   classes `manager`, `manager-early` and `background` are not counted
   where `loginctl` reports a class.
   - **Closing sessions are not counted** (the maintainer, 2026-11-15).
     A session whose user has logged out but left a process running
     stays in logind as `closing`; utmp dropped it at the logout, so sb
     drops it too, on every release. Not every release's list carries
     the state (249 and 259 have no `state` field), so one `loginctl
     show-session -p Id -p State <ids>` child reads the counted
     sessions' states. If that child fails (a session gone between the
     two calls stops it), the listed sessions count.
   - **What can still count above sb-go's** (found by the M40 matrix and
     raised with the maintainer): a command run over SSH without a
     terminal (rsync, scp, sftp, Ansible), which logind lists and utmp
     never held, counts, because 26.04 can't tell it from a login (no
     `tty` for either); and, under pam_motd on 22.04 and 24.04, the login
     being made, which utmp gets only after pam_motd has run (the
     platform note).
   - *Amended 2026-11-28 (the maintainer's decision, ADR-032): the
     sessions come from logind over D-Bus, `ListSessions` and each
     session's `Class` and `State` properties, in place of `loginctl`'s
     list and its `show-session` child. The counting stays: the classes
     above and `closing` sessions are left out. D-Bus has every
     session's class on every release, where `loginctl`'s list had it on
     259 only; a command run over SSH without a terminal is of class
     `user` on all three (the platform note), so it still counts. A
     session whose class or state can't be read counts, as one that
     `show-session` didn't answer for did. Without an answer from the
     bus within sb-go's 5 s (dbus stopped, an error), the line reads
     `No active sessions`, as a failed `loginctl` did, and the run log
     gets the cause.*
8. **Last login comes from `last` alone.** The `lastlog` and `who -u`
   fallbacks are dropped (decision 6), and a failure reads `No recent
   logins`. It runs `last -w -n 5`: a long user or an IPv6 source shows
   whole, where sb-go's `last -n 5` cut them at 8 and 16 columns.
   *Amended 2026-11-28 (the maintainer's decision): Last login reads
   `/var/log/wtmp` itself, by `last`'s rules ("Last login, from wtmp"
   above), as a default 26.04 has no `last`. The user and the source are
   whole, as with `-w`. Three texts differ from sb-go's reading of
   `last`: a login that is gone without a logout record reads `user at
   … from IP`, where sb-go read util-linux's `gone - no logout` as
   `until no ()`; a source without a `.` or `:` (a host name) shows as
   written, where sb-go took it for the date and showed `local`; and a
   gone login without a wtmp logout (every ended 26.04 login) takes its
   end from logind's journal entries ("Last login, from wtmp", 5).*
9. **Distribution, Kernel, Uptime, Load Averages, Processes and Disk
   Usage run no children** (decision 16). They show the same text, which
   the container matrix checks against the tools on each release.
10. **Docker uses sb-docker's classification** (decision 13), not sb-go
    motd's own.
    - Problem lines read `ps`'s status texts: `exited (code 1)`,
      `exited (out of memory)`, `created (failed to start)`, `running
      (unhealthy)`, `running (starting)`, `restarting`, `dead`. sb-go
      wrote `stopped (error: 1)` and `stopped`.
    - A container "needs attention" when its role is Problem or Warn.
      Stopped with exit 0, created and paused are Idle, so they are counted
      but not listed. sb-go listed them.
    - The daemon is reached through bollard, and an unreachable daemon
      reads `Error: <cause>` in the error colour.
    - A container whose inspect failed (other than removed since the
      list) needs attention, listed by its short ID as `inspect failed`
      (M41; sb-go ran no inspect, and raised with the maintainer). It
      stays as listed (2026-11-15).
11. **Traefik:** a non-JSON answer, or any answer whose status isn't a
    success (2xx), an empty one included, reads `Error: unexpected answer
    from Traefik (HTTP <code>)`. sb-go's `curl -s` hid connection errors
    and showed "Failed to parse".
12. **qBittorrent counts every state.** allocating, moving,
    checkingResumeData and unknown are counted under their nearest sb-go
    group (moving and allocating as Downloading, checkingResumeData as
    Stopped, unknown as Error). sb-go counted them nowhere.
13. **rTorrent makes one multicall.** `d.is_active` is already in it.
    sb-go made N+1 calls. *Amended 2026-11-20:* the rows' multicall and
    the two rates go as one `system.multicall` request after the
    `system.hostname` check, one round trip where sb-go made three in a
    row; each call's answer and error text are as when asked alone, and
    a failed request reads as the rows' call's. The three share the
    data's one limit (the instance's `timeout` or 20 s), where each had
    its own. An unexpected XML-RPC type is an error line,
    where sb-go panicked and recovered. A status other than 200 is an
    error line too (go-rtorrent parsed whatever came), and a fault reads
    `fault <code>: <message>` (go-rtorrent: `Error: <nil>: <code>:
    <message>`).
14. **Plex doesn't count paused sessions** as active, as Emby already
    doesn't. sb-go counted them.
15. **The font list is sorted.**
16. **The banner is drawn while collection runs** (decision 25). The
    output order is unchanged.
17. **motd.yml is read once per run.** sb-go read it up to 10 times.
18. **Errors** are cli-core's error block. Unknown flags are clap's parse
    error, exit 2 (sb-go: exit 1), as for every sb command.
19. **`timeout` takes fractions only where the schema allows them.**
    Saltbox's schema types `timeout` as `number`, which sb-config, as
    sb-go's validator does, takes as a whole number, so `timeout: 1.5` is
    an issue under Difference 2 today (2026-11-15). The
    model reads fractions, for a schema that allows them; sb-go's `int`
    field couldn't. *Amended 2026-11-21 (decision 29): motd reads the fraction at login, where
    the schema isn't checked; validate-config still reports it.*
20. **A GPU on a non-zero PCI domain** shows its name. sb-go's colon split
    showed `02.0 VGA compatible controller: <name>` there.
21. **GPU names come from the host's `/usr/share/misc/pci.ids`** through
    sb's own parser, with device IDs from sysfs (decision 2), not from an
    `lspci` child. They are the names lspci shows on that host, from the
    same file, in pciutils' forms for unknown IDs. sb-go parsed lspci's
    output. The run log's count of malformed pci.ids lines covers only
    the lines sb reads, the wanted vendors' blocks (the maintainer,
    2026-11-21).
22. **No udev hwdb fallback** for GPU names. pciutils asks the hwdb for an
    ID missing from pci.ids (`names.c:28-31`), and sb doesn't. The hwdb is
    generated from pci.ids, so this matters only where the hwdb is newer
    than the host's file; such a device reads `<vendor> Device <dddd>` in
    sb where lspci names it.
23. **A mount point with a space shows** in Disk Usage (the maintainer,
    2026-11-14). sb-go split df's line with `strings.Fields`, so such a
    row failed its percent parse and was left out.
24. **A file system whose `statvfs` fails is left out on its own**, and
    logged unless the error is EACCES or ENOENT (the maintainer,
    2026-11-14). df's error exit made sb-go show `Not available` for the
    whole section.
25. **A GPU that pci.ids doesn't name shows as `Device vvvv:dddd`** (2026-11-15): its vendor isn't in the host's file, or
    the file is missing or unreadable. lspci would name it from udev's
    hwdb (Difference 22), and sb-go would show that name. Where the file
    is missing and the hwdb doesn't name it either, lspci writes `Class
    0300: Device vvvv:dddd` (checked with pciutils 3.7.0 on 22.04, the
    file moved away, with and without udev's `hwdb.bin`), which sb-go's
    match on the class name leaves out; sb still lists the device.
26. **A provider behind a redirect shows an error line** (M44; raised
    in review). Every provider asks sb-config's `Http`
    ("HTTP instances"), which follows no redirect, so its credential
    headers (`X-Plex-Token`, `X-Emby-Token`, `Authorization`) never go
    to a second host; the line reads `… status code 302` (Jellyfin: `302
    Found`). Go's `http.Client` follows up to ten and forwards those
    custom headers, so a motd.yml pointing at an HTTP address that
    redirects to HTTPS showed values in sb-go. Saltbox's own motd.yml
    points at the containers' internal addresses, which don't redirect.
27. **qBittorrent's main data is asked once** (M45). go-qbittorrent
    retries a failed request and logs in again after a 403; sb shows the
    line for the first failure, inside the login's time budget.
28. **The queues count each record once** (M45). starr's `GetQueue(0,
    100)` shrinks the last page's size while its page number stays
    (`AdjustPerPage`), so above 100 records it asks again for records it
    has and sb-go counted them twice; sb keeps pages of 100. A page of
    more than 100 records counts 100, and a line names at most 20
    statuses (then `…`), cut to sb-config's 2000 characters. *Amended
    2026-12-15:* the characters counted are the ones shown, and the
    counts are coloured after the cut, so the line reads the same with
    colour and without, and no colour code is cut or left open.
29. **The banner file is read up to 1 MiB, without blocking** (M46).
    Any file reads as in sb-go's `os.ReadFile` (`/dev/null` is an empty
    banner), but a larger one, or a pipe whose writer hasn't written yet,
    is the `could not read banner file` error, exit 1, and a FIFO with no
    writer reads as empty instead of hanging the login. Bytes that aren't
    UTF-8 go to toilet as they are, and show as U+FFFD when the file is
    printed raw, where sb-go wrote them as they were.
30. **`--banner-file-toilet` is split by shlex** (M46; decision 22), as
    POSIX shell words: inside double quotes a backslash escapes only
    `$`, `` ` ``, `"`, `\` and a newline, a `#` at a word's start begins
    a comment, and only space, tab and newline separate words. sb-go's
    own splitter dropped a backslash before any character in double
    quotes and split on every Unicode space. toilet's options (`-f
    font`, `-F filter`, `-w width`, quoted names) split the same.
31. **The banner's warnings are sb's `warning:` lines** (M46) with
    sb-go's texts (`warning: toilet command not found, using fallback
    banner`), escaped and in the warn colour, where sb-go wrote
    `Warning: …` and its `Error creating banner: …` lines plain. When
    toilet fails with boxes missing too, the line names toilet's
    failure, where sb-go named boxes first. The banner is toilet's
    stdout alone, where sb-go's `none` type, its boxes-missing path and
    its banner-file path took toilet's stderr into the banner too.
32. **A queue status that reads oddly after its count is reworded**
    (the maintainer, 2026-11-17): `warning` reads `with a warning` or
    `with warnings`, `error` reads `with an error` or `with errors`,
    and `downloadClientUnavailable` reads `with the download client
    unavailable` (`radarr: 3 items in queue, 2 downloading, 1 with a
    warning`). sb-go printed each lowercased as the app named it
    (`7 warning`, `queue.go:654`). The counted field is the record's
    `status`: Sonarr's and Radarr's QueueStatus in their OpenAPI
    documents, which has `warning` and `downloadClientUnavailable` but
    no `error` (that is TrackedDownloadStatus, a field sb doesn't read);
    `error` is kept for an app that sends it, as Lidarr's and Readarr's
    `status` is a free string there. The other QueueStatus values
    (`unknown`, `queued`, `paused`, `downloading`, `completed`, `failed`,
    `delay`, which the maintainer kept as named, and `fallback`, as the
    item is the fallback) and any status sb doesn't know stay as the app
    names them, lowercased.
33. **A permission error is named as one** (maintainer, 2026-11-17).
    When connecting to Docker's Unix socket fails with EACCES or EPERM
    (or bollard reports the socket missing and a `stat` of its path is
    refused that way), Docker's and Traefik's lines
    read `Error: permission denied on Docker's socket (<path>)`, where
    sb-go's Traefik line said `Docker service is not running`; and a
    motd.yml that can't be read for a permission error reads
    `motd.yml can't be read: permission denied`, without the pointer to
    validate-config, which can't fix it. A permission error never claims
    a service is down. motd runs as root (decision 20), so these show
    only where root itself is refused.
34. **A Certificates line after Traefik's** (the maintainer, 2026-11-17;
    decision 27): the certificates Traefik serves, how many expire within
    Traefik's 30 days or have expired, and when the first expires, from
    Traefik's API. sb-go has no such line. It comes with `--traefik`, so
    the flag set is sb-go's.
35. **`--json`** (the maintainer, 2026-11-18; decision 28): the chosen
    sections as JSON, typed. sb-go has no such flag.
36. **`--generate-config` writes motd's built-in colours** (the
    maintainer, 2026-11-19; Command flow step 1, decision 5): the
    `colors` block holds the GitHub Dark Colorblind hexes, where sb-go
    wrote its charmtone defaults. The rest of the file is sb-go's, byte
    for byte. Why: a generated motd.yml then looks as no motd.yml does,
    and matches the `motd_colors` block the maintainer is adding to
    Saltbox; the hexes come from `Slot::built_in`, so the two can't
    drift apart.
37. **Reboot Status runs no script** (the maintainer, 2026-11-20).
    Without `/var/run/reboot-required` sb-go ran update-notifier's
    `update-motd-reboot-required`, which on 22.04, 24.04 and 26.04 is the
    same seven lines: it prints that file when it exists. So it printed
    nothing, but for a flag written between sb-go's check and the
    script's; sb hides the line without starting it, one child fewer at
    each login. With the flag the line is as before.
38. **motd.yml isn't checked against its schema at login** (the
    maintainer, 2026-11-21; decision 29). sb-go's motd reads the file
    into its structs without validating it either. The schema file
    isn't even loaded, so one that won't load no longer shows its own
    `Config:` line at login; validate-config, `sb edit` and `sb update`
    still load it and check the file.

Differences 39 to 44 come with decision 30 (the maintainer, 2026-12-02;
ADR-035). Each was measured on 22.04, 24.04 and 26.04 against the
release's own `toilet` and `boxes` (docs/platform-notes/toilet-and-boxes.md);
they hold for sb-go too, which ran the same programs.

39. **The box shows non-ASCII glyphs at the login** (the maintainer's
    decision). Saltbox's login runs `sb motd` under `env -i`, so boxes ran
    in the C locale and wrote `?` for every byte of a non-ASCII character;
    sb always reads and writes UTF-8, as boxes does under a UTF-8 locale.
    Saltbox's default (`ivrit` in `parchment`) is plain ASCII and doesn't
    change. Measured: 59 of 295 design-and-text cases per release, every
    one a text with non-ASCII glyphs (a `smblock` or `mono9` title, say),
    in every design.
40. **No child process for the banner.** toilet and boxes aren't run, so
    whatever `toilet` or `boxes` is first on `PATH` (a wrapper, a newer
    build in `/usr/local/bin`) no longer matters. The files are read with
    limits instead (each crate's spec, "Limits"), and the drawing keeps the
    children's 5 s as a backstop: past it the banner is `--- <title> ---`
    with `Error creating banner: timed out after 5s`, the drawing left
    behind: a font or design file that is a FIFO or another non-regular
    file, or one over the size limits, doesn't load (toilet's `could not
    load font`, boxes' messages), where the program blocked until sb's
    timeout or read it; a canvas or output past the limits fails with
    `error: banner too large` (toilet's form, exit 255) or `boxes: box too
    large`, where the program ran until the timeout or until sb-exec cut
    its stdout at 1 MiB.
41. **One engine on every release** (toilet 0.3 with libcaca 0.99.beta20,
    boxes 2.3.2), reading each release's own files. Measured identical to
    each release's programs for sb's calls (the title: 200 of 200 font-and-
    title cases; `--banner-file-toilet`: 129 of 129 option cases; boxes:
    295 of 295 under a UTF-8 locale), but for:
    - **an emoji followed by a variation selector** (`❤️`, `☺️`) in a boxed
      title (the `term` font passes it through): the box is one column
      wider, as boxes 2.3.2 counts the pair two columns wide where 2.3.1
      and older counted one;
    - **escape sequences in a boxed title** (an SGR code in a `term` title,
      or a user's colour `.tlf` font): kept when sb's colour is on (at the
      login, with 01-motd's `CLICOLOR_FORCE=1`) and taken out when it is
      off. boxes 2.1.1 and 2.2.1 (22.04, 24.04) always kept them; 2.3.1
      (26.04) took them out unless `TERM` named a terminal with 8 colours,
      which at the login it never does;
    - **`-c`/`--center` and `-F center`** (Debian's patch, ported; the
      maintainer, 2026-12-02) work in `--banner-file-toilet` on every
      release: kept on 26.04, and new on 22.04 and 24.04, where toilet
      refused them (`toilet: invalid option -- 'c'`, exit 1; ``unknown
      filter near `center'``, exit 255);
    - **a user's `~/.boxes` holding `parent :global:`** loads on 22.04
      too, where boxes 2.1.1 refused it; at the login, with no `HOME`, no
      user file is read on any release.
42. **The `term` font draws on a host without the packages.** It needs no
    file, so `--font term` draws the title where a default install, with
    no `toilet`, showed `--- <title> ---` and the missing-toilet warning.
43. **Export formats are refused** in `--banner-file-toilet`: `-E` with
    anything but `utf8`, `utf8cr` or `ansi`, and `--irc` and `--html`,
    fail with toilet's ``unknown export format `<fmt>'``, exit 255, so the
    banner is the file's text with the failing-toilet warnings, where
    toilet wrote HTML, SVG, PostScript, a TGA image or troff into the
    login. `-E list` lists the three formats kept.
44. **The fallback warnings name what is missing** (the maintainer,
    2026-12-02). Where sb-go's motd said `toilet command not found, using
    fallback banner`, `toilet command not found. Cannot process banner
    file.` and `boxes command not found, using toilet only`, sb says `no
    fonts in /usr/share/figlet, using fallback banner` (or the directory
    `-d` named), `no fonts in <dir>, cannot process banner file` and `no
    boxes config file found, using toilet only`: no command runs any
    more, and installing `toilet` alone doesn't bring `ivrit`, which is
    figlet's.
45. **A title that starts with `-` is drawn as written** (2026-12-15).
    sb-go ran `toilet -f <font> <title>` with no `--`, so toilet read
    such a title as its options: `--title -h` printed toilet's help as
    the banner, `--title -v` its version, and `--title "--- Saltbox
    ---"` failed as an unknown option, leaving the fallback banner. sb
    passes `--` before the title. No title drew a banner through an
    option: the title is one argument, so an option in it leaves toilet
    no text to draw.
46. **Disk Usage skips squashfs** (the maintainer, 2026-12-22). sb-go's
    df showed every mounted snap, each a read-only squashfs image, as a
    row at 100% used with a critical bar; a host with a few snaps had
    more such rows than disks. Any squashfs mount is left out, as
    tmpfs is: it reports no free blocks, so every one reads full.

### Scope

- **In:** the `sb-motd` crate; `sb motd` with every flag; the 24
  sections; the banner; motd.yml's model, check and colours;
  `--generate-config`; `--share`; the run log; the platform note for the
  container checks (`docs/platform-notes/motd-sources.md`).
- **Out:**
  - Saltbox's `01-motd` and `motd.yml.j2` (consumer repo, read-only).
  - The legacy Python MOTD (`motd_use_python`).
  - A JSON output: no consumer asks for one (capability map open item
    "Plain/JSON output", decided per command; none here).
- ~~**Later:** a figlet-rs banner if boxes ever gets a library (decision 1).~~
  *Superseded 2026-12-02 by decision 30: the banner is sb's own ports.*

## Tech Stack

New to the binary is `procfs`. Everything else is already in sb or in
Cargo.lock.

| Crate | Version | Why | Docs | In Cargo.lock |
|---|---|---|---|---|
| reqwest (rustls) through `sb_config::http::Http` | 0.13.5 | the thin HTTP clients (map policy 3) | https://docs.rs/reqwest/0.13.5/reqwest/ | yes, in sb |
| serde, serde_json | 1.0.154 | every JSON API | https://docs.rs/serde_json/1.0.154/serde_json/ | yes, in sb |
| quick-xml | 0.43.0 | rTorrent's XML-RPC: write `methodCall`, read `methodResponse` (int, i4, i8, string, array, fault) | https://docs.rs/quick-xml/0.43.0/quick_xml/ | yes |
| procfs (`default-features = false`) | 0.18.0 | meminfo, loadavg, uptime, the process list, mountinfo (cpuinfo in the tests, the scan's reference); 23.7M downloads in 90 days | https://docs.rs/procfs/0.18.0/procfs/ | **no** |
| rustix (`system`, `fs`) | 1.1.6 | `uname`, `statvfs` | https://docs.rs/rustix/1.1.6/rustix/system/fn.uname.html, https://docs.rs/rustix/1.1.6/rustix/fs/fn.statvfs.html | yes, in sb |
| rustix (`time`) | 1.1.6 | Last login's boot time, `CLOCK_BOOTTIME` as `last`'s `get_boot_time` reads it (*added 2026-11-28*) | https://docs.rs/rustix/1.1.6/rustix/time/fn.clock_gettime.html | yes, in sb |
| nix (`user`) | 0.31.3 | Last login's user lookup, `getpwnam_r`, as `last`'s `is_phantom` (*added 2026-11-28*) | https://docs.rs/nix/0.31.3/nix/unistd/struct.User.html#method.from_name | yes, in sb |
| shlex | 2.0.1 | `--banner-file-toilet` args | https://docs.rs/shlex/2.0.1/shlex/fn.split.html | yes |
| sb-toilet, sb-boxes | workspace | the banner, in process (*added 2026-12-02*, decision 30; their specs: [toilet](toilet.md), [boxes](boxes.md); fancy-regex 0.20.2 enters the tree through sb-boxes) | — | new crates |
| regex | 1.13.1 | `--share`'s candidates for IP addresses, each confirmed by `std::net::IpAddr`'s parser | https://docs.rs/regex/1.13.1/regex/ | yes, in sb |
| jiff | 0.2.38 | last-login times in the local zone (`TimeZone::tzif` on `/etc/localtime`; *amended 2026-11-28: M40 passed `last`'s date through as text*) | https://docs.rs/jiff/0.2.38/jiff/ | yes, in sb |
| tokio, tokio-util, futures-util | workspace | tasks, `CancellationToken`, timeouts | https://docs.rs/tokio/latest/tokio/time/fn.timeout.html | yes |
| sb-cli-core, sb-term-ui, sb-exec, sb-host, sb-config, sb-docker | workspace | startup and run log, paint/`DisplayText`/bar, children, services, motd.yml and HTTP, containers | — | yes |
| insta, assert_cmd, `sb_config::testing::Fake`, sb-docker's `testing` | workspace | tests only | — | yes |

**Considered and not used:**
- sysinfo has no `PRETTY_NAME`, codename, `Cached` or `Buffers`
  (sysinfo-0.40.0 `src/unix/linux/system.rs:614-624`). It stays for
  host's release check.
- sysinfo `disk` gives no `f_bfree`, so it can't reproduce df's percent.
- ~~logind over D-Bus (zbus) or sd-login (the `systemd` and `libsystemd`
  crates) for User Sessions: sb has no D-Bus dependency (tui spec) and
  links nothing from libsystemd (ADR-020); `loginctl` is decision 6's
  source.~~ *Reversed 2026-11-28 (the maintainer's decision, ADR-032):
  User Sessions and Services ask logind and systemd over D-Bus, with
  zbus. sd-login stays out (ADR-020: nothing linked from libsystemd).
  Also not used, in ADR-032: logind's `/run/systemd/sessions/<id>` files
  (each starts "This is private data. Do not parse."), systemd's private
  socket (0700 on 24.04 and 26.04, and its protocol isn't stable), and
  Varlink (259 alone, and it lists neither sessions nor timers' next
  runs).*
- utmp-rs for Last login: stale, and 26.04's `last` is wtmpdb's, whose
  records are no utmp file (M40).
- `utmp-rs` is stale, and utmp is going away.
  *Amended 2026-11-28: Last login reads wtmp with sb's own decoder, the
  domain logic of `last`'s rules beside a fixed record layout. utmp-rs
  0.4.0 still doesn't fit: its last release is 2024-09-27, it has 11,885
  downloads in 90 days and 3 dependents (crates.io, 2026-11-28); it reads
  `tv_sec` signed on amd64, where glibc 2.43 writes it unsigned; it fails
  an entry whose user isn't UTF-8; and it would add the `time` crate and
  zerocopy 0.7 beside sb's jiff. The rules over the records are `last`'s
  in any case, which no crate has.*
- wtmpdb's database (rusqlite), lastlog2, `/var/log/lastlog` and the
  journal for Last login (*2026-11-28*): wtmpdb and lastlog2 aren't on a
  default install; lastlog has no logouts and is sized by the highest
  uid; the journal's sshd and logind messages differ by release (26.04's
  `sshd-session`), hold the login being made already, and last as long
  as the journal's retention.
- `dxr`, `qbit-rs`, starr-like crates: map policy 3.
- figlet-rs: decision 1. *Amended 2026-12-02 (decision 30; ADR-035),
  measured against toilet on 22.04, 24.04 and 26.04, 40 fonts × 5
  invented titles:* figlet-rs 1.0.0 31 of 40 for `Saltbox` and 94 of 200
  in all (right-to-left by default, no wrapping, fonts that aren't UTF-8
  fail, no `term`; its zip 0.6.6 fails cargo-deny with six RUSTSEC
  advisories); rusty-figlet 0.3.5 1 of 40 and 5 of 200 (no zipped
  fonts); libcaca-rs 0.1.0 with toilet's glue 25 of 40 and 123 of 200
  (no zipped fonts; 308 downloads); no crate reads boxes' designs. sb's
  ports: 200 of 200 per release, and boxes' 885 of 885.
- rs-release 0.1.12 for os-release: it fails the whole file on a line
  without `=` and undoes no backslash escapes
  (https://docs.rs/rs-release/0.1.12/src/rs_release/lib.rs.html); sb's
  parser follows freedesktop's syntax and still shows a damaged file.
- **pci-ids** 0.2.6 vendors the PCI ID database into the binary ("this
  crate vendors the PCI ID database",
  https://docs.rs/pci-ids/0.2.6/pci_ids/), which measured +3,432,280
  bytes in a minimal production-profile build, and its names are those
  of its snapshot, not the host's. `pciids` 0.1.4 parses the file but
  has had no release since 2020-07-26
  (https://docs.rs/crate/pciids/0.1.4). The search of 2026-11-13
  (https://docs.rs/releases/search?query=pci.ids) missed
  **pciid-parser** 0.8.1, which does read the host's file at run time
  without embedding it (found by M39's library review, 2026-11-14). Its
  `parse_db` ends at the first line it can't parse and takes invalid
  UTF-8 as an I/O error, and its event parser is private
  (https://docs.rs/crate/pciid-parser/0.8.1/source/src/parser.rs), so it
  can't skip and count a malformed line or replace an invalid byte as
  "GPU names" asks. The parser stays sb's own, as domain logic
  (decision 2).

**Binary size.** procfs's cost is measured on the production binary when
it lands; the GPU parser is a few hundred lines of std. An ADR follows
only if the growth crosses the ratchet's tolerance.

*Amended 2026-11-28:* the D-Bus client for User Sessions and Services is
sb-host's, on zbus and zbus_systemd (ADR-032, its sizes and the host
spec's Tech Stack); motd takes no D-Bus crate of its own.

## Commands

```
Check:   scripts/check.sh fast | task | full
Test:    cargo test -p sb-motd -p sb
Matrix:  crates/motd/tests/matrix.sh <22.04|24.04|26.04>   (systemd-booted ubuntu containers; by hand at checkpoints)
Time:    hyperfine --warmup 3 --runs 30 'SB_LOG_DIR=<scratch> SB_SALTBOX_DIR=<fixture> target/production/sb motd --all --title Saltbox --font ivrit --type parchment'
Try:     the production build of sb, run as root with SB_LOG_DIR set (sb motd --all)
```

The matrix and the timing runs are capped with `systemd-run --scope -p
MemoryMax=2G -p CPUQuota=200%`, one at a time.

## Project Structure

```
crates/motd/                 sb-motd
  src/lib.rs                 Options (the flags), run(): selection, check, banner + collection, layout
  src/run.rs                 the parallel runner: tasks, 30 s cap, panics, fixed order
  src/layout.rs              key/value writer, padding, continuation lines
  src/config.rs              motd.yml model, check, colours, --generate-config
  src/redact.rs              credential hiding and --share's filter
  src/banner.rs              the banner through sb-toilet and sb-boxes (*amended 2026-12-02*; toilet/boxes children until then), fallbacks, type and font lists
  src/system.rs              distro, kernel, uptime, load, processes, cpu, memory
  src/gpu.rs                 sysfs scan, the host's pci.ids parser
  src/disk.rs                mountinfo, statvfs, df's rules, bars
  src/packages.rs            package and reboot status
  src/logins.rs              User Sessions (sb-host's logind), Last login's text
  src/wtmp.rs                wtmp's records and `last`'s rules (2026-11-28)
  src/services.rs            Services (host's list, display names)
  src/docker.rs              Docker and Traefik
  src/providers/             arr, plex, emby, jellyfin, sabnzbd, nzbget, qbittorrent, rtorrent
  tests/                     fixtures (synthetic), fake servers, stand-in programs, matrix.sh
crates/sb/src/main.rs        the `motd` command, runtime after parsing
crates/sb/tests/motd.rs      end-to-end runs of the built binary
docs/platform-notes/motd-sources.md   the container checks
```

deny.toml: an entry for `sb-motd` that allows only `sb`. `sb-motd` is added
to the wrappers of `sb-cli-core`, `sb-term-ui`, `sb-exec`, `sb-host`,
`sb-config` and `sb-docker`.

## Code Style

As the built modules do: pure functions for the rules, tested first, with
the I/O at the edge. Each section returns its value and its log record.

```rust
/// df's percent: used over used plus available, rounded up
/// (coreutils src/df.c, `get_dev`), in fragment units.
#[must_use]
pub fn percent(stat: &StatVfs) -> Option<u8> {
    let used = stat.f_blocks.checked_sub(stat.f_bfree)?;
    let total = used.checked_add(stat.f_bavail)?;
    if total == 0 {
        return None; // a dummy filesystem: df leaves it out
    }
    u8::try_from(used.saturating_mul(100).div_ceil(total)).ok()
}
```

## Testing Strategy

Nothing touches a real host's state, and every fixture is synthetic.

- **Unit (most):**
  - the selection rules and sb-go's error texts;
  - the layout (insta snapshots, with colour on and off);
  - every section's formatting from fixture input: procfs types read with
    `FromRead` from fixture files
    (https://docs.rs/procfs/0.18.0/procfs/trait.FromRead.html), sysfs
    trees in a temporary directory, mountinfo plus statvfs results, and
    loginctl and `last` outputs captured from the matrix containers
    (synthetic users) (*amended 2026-11-28: wtmp records the tests build,
    in each architecture's layout: a login alone, one with its logout, a
    reboot and a shutdown after a login, a long user, an IPv6 host, a
    truncated and an empty file, and a session whose process lives or is
    gone; logind's and systemd's answers from a fake bus, sb-host's
    `bus::testing`, never the host's*);
  - df's percent and `-H` sizes (cases taken from coreutils' rounding);
  - procps' uptime forms;
  - GPU names from a synthetic fixture `pci.ids` (written by hand in the
    file's format, with a comment, a subsystem line, a class section, a
    malformed line and a non-UTF-8 byte) and fixture sysfs trees: a
    known vendor and device; an unknown device under a known vendor
    (`<vendor> Device <dddd>`); an unknown vendor (`Device
    <vvvv>:<dddd>`); a device ID that appears only in the class section
    or as a subsystem (not matched); the revision suffix; the BMC
    exclusions; a non-zero PCI domain; ordering by address;
  - the file missing, unreadable (mode 0000 under a non-root test, or a
    directory at the path) and over the cap: no error line, every
    device in the unknown-ID forms (`Device <vvvv>:<dddd>`, and
    `<vendor> Device <dddd>` cannot occur without the file), the run
    log naming the cause;
  - every provider's counting from JSON and XML fixtures (Plex paused,
    every qBittorrent state, an rTorrent fault, i4 and i8);
  - the `--generate-config` golden: sb-go's output on the pinned schema,
    captured once and committed, since it holds only schema examples;
    since 2026-11-19 its `colors` block is motd's built-in colours
    (Difference 36), and a test reads the generated file back as
    motd.yml and finds every slot on its built-in colour;
  - the redaction and `--share` filters (IPv4, IPv6 with and without
    brackets and ports, hosts, short and long credentials, encoded
    credentials).
- **The runner, on tokio's paused clock**
  (https://docs.rs/tokio/latest/tokio/time/fn.pause.html):
  - a section that never ends hits the 30 s cap;
  - an instance timeout is capped by what's left;
  - a panic becomes an error line;
  - the order is fixed whatever the finishing order.
- **HTTP providers on `sb_config::testing::Fake`:**
  - each provider's request (path, method, headers via `seen()`; no
    credential in a URL except SABnzbd's);
  - pagination;
  - qBittorrent's cookie;
  - an error body, a 500, a redirect, an instance that accepts the
    connection and never answers, and a refused connection.
  - The Traefik URL comes from the run's settings, set from
    `SB_MOTD_TRAEFIK_URL` in the tests, as config's `CLOUDFLARE_BASE_URL`
    is.
- **Docker** on sb-docker's fake Engine API: problem rows, counts, the
  `traefik` row, and an unreachable daemon.
- **Certificates** on the same fake Traefik, serving `/api/overview` and
  `/api/certificates` beside the routers, with the clock passed in:
  insta snapshots of each form (all valid, expiring, expired, singular,
  today in both directions, no certificates), and the hidden cases (no
  `certificates` object, Traefik down); a non-JSON overview; a failed
  certificates request (the counts alone); the request's query
  (`sortBy=validUntil&per_page=1`).
- **Children** run as stand-in programs first on `PATH`, as exec's and
  host's tests do: `toilet`, `boxes`, `loginctl`, `last`, `systemctl`.
  (*Amended 2026-11-28: `toilet` and `boxes`; the bus is a fake, and
  wtmp a file the test writes.*) (*Amended 2026-12-02, decision 30: no
  child for the banner and no stand-in. The banner's tests run
  sb-toilet and sb-boxes on fixture fonts and design files (their specs'
  fixtures, copied from upstream unchanged) in temporary directories:
  `Tools`' font directory and `sb_boxes::Lookup`; each fallback with the
  font directory or the config absent; each failing path with a font
  that doesn't load and a design the file lacks. End to end, sb runs with
  its working directory holding a fixture font (toilet's `./<font>`) and
  `BOXES` naming a fixture config, so nothing reads the host's
  `/usr/share/figlet` or `/etc/boxes`. The golden comparisons with the
  real programs are the crates' (their Testing Strategy).*)
  update-notifier's absolute paths come from a `Paths` value the tests
  point at a temporary directory. Cases: missing, failing, hanging past
  5 s, and odd output.
- **End to end** (`crates/sb/tests/motd.rs`, the built binary, as root
  with `SB_TEST_ROOT`, `SB_LOG_DIR` and `SB_SALTBOX_DIR` in the test's
  directory):
  - Saltbox's 01-motd flags with stdout piped and `CLICOLOR_FORCE=1`, which
    should colour the output;
  - `--color=never` and `NO_COLOR`;
  - no motd.yml, an invalid one, and an unloadable schema (*amended
    2026-11-21, decision 29: a file that doesn't parse shows the line,
    one only the schema faults and an unloadable schema don't*);
  - `--share`;
  - `--generate-config`;
  - the error exits.
- **Secrets:** a motd.yml whose every credential is a distinct canary
  (one short, one long, one with characters that percent-encode). The fakes
  echo the request (URL, headers) in error bodies and redirect to URLs
  carrying the canary. SABnzbd's instance points at a refused port. The test
  asserts that no canary, raw or encoded, is in stdout, stderr or the run
  log (CONSTRAINTS.md "Logging" row).
- **Container matrix** (by hand at each checkpoint, as the journal matrix
  is). It runs on `ubuntu:22.04`, `24.04` and `26.04` booted with systemd,
  with a user logged in over SSH twice (once still logged in, once logged
  out) and a tmpfs, a bind mount and a loop filesystem mounted. It
  compares sb's sections with the tools sb-go ran:
  - `lsb_release -ds`/`-cs`, `uname -r`, `uptime -p`;
  - `df -H …` (the same set of mount points, percent and size);
  - `lspci` names, with pciutils installed in the container: sb's GPU
    lines equal lspci's for the same devices, from the container's own
    pci.ids;
  - `who` against logind's count, and the parsing of `last`.
  - *Amended 2026-11-28 (the maintainer's decision): every release is a
    default install, the `ubuntu-minimal`, `ubuntu-standard`,
    `ubuntu-server` and `openssh-server` seeds and nothing else (no
    wtmpdb, which no seed installs). The tools for the comparisons that need one
    (`lsb_release`, `lspci`) are those the seeds bring. User Sessions and
    Last login are checked against real SSH logins, as root and as a
    normal user, under pam_motd and run by hand, and once more with
    dbus stopped; Services against systemd's own list. wtmp's arm64
    layout is checked on each release's arm64 root under QEMU, with
    records sshd wrote there.*
  - The results go to `docs/platform-notes/motd-sources.md` with the
    versions and method, and no host details. A form that differs between
    releases is pinned per release in the unit tests.
- **Timing** (Success criteria 9 to 11): hyperfine on the production build
  against the fixtures, beside sb-go on the same fixtures, both recorded
  in the plan's checkpoint.
- **Gates:** CONSTRAINTS.md as always (changed-line coverage ≥ 90%,
  mutation ≥ 80% on changed code, the ratchets).

## Boundaries

- **Always:**
  - read only: motd changes nothing on the host but the run log;
  - run sb as root only with `SB_LOG_DIR` in `target/` or a
    temporary directory;
  - use synthetic fixtures;
  - send credentials in headers where the API allows;
  - send remote text through `DisplayText`.
- **Ask first:**
  - dependencies beyond the Tech Stack table;
  - any difference from sb-go not listed above;
  - changing a timeout or the 30 s cap (decision 26);
  - a JSON output.
- **Never:**
  - a shell for any child;
  - a credential in argv, a URL other than SABnzbd's, stdout, stderr or
    the log;
  - a write to any service (qBittorrent's login session is the only
    state a request creates, as in sb-go);
  - edits to Saltbox's repository or `01-motd`;
  - host data in a commit.

## Success Criteria

1. **Flags.** The contract test passes against sb-go's motd flags, and
   `-v` is a parse error, exit 2, as in validate-config and docker. Selection, type,
   font and banner-file errors print sb-go's texts (fonts sorted) and
   exit 1.
2. **Layout.** Snapshot tests show sb-go's layout: order, padding,
   continuation lines, hidden empty values, the trailing blank line. A
   manual run of sb-go against the same fakes and fixtures shows only the
   listed differences.
3. **System sections.** Each has unit tests from fixtures. The container
   matrix shows the same text as sb-go's tools on 22.04, 24.04 and 26.04,
   apart from difference 9, recorded in the platform note; GPU names
   equal lspci's from the same pci.ids.
4. **Providers.** Every provider has `Fake` tests for its request shape,
   its counting and its errors. rTorrent makes exactly three calls after
   the check, in one `system.multicall` request. Every qBittorrent state is counted.
5. **motd.yml.**
   - A valid file drives the sections and colours.
   - An invalid file (a pattern miss, a bare list, an unknown key) prints
     the one `Config:` line with the right count. The system sections
     still show, and the HTTP sections don't.
   - An unloadable schema prints the line in its own words. *Amended
     2026-11-21 (decision 29): the schema isn't read at login; the line
     is for a file that doesn't parse, and a file only the schema faults
     is read.*
   - The file is opened once (a test counts it through the run log).
   - `--generate-config` is byte-identical to sb-go's golden. *Amended
     2026-11-19 (Difference 36): to the committed golden, sb-go's output
     with motd's built-in colours in `colors`.*
6. **Secrets.** No canary credential, raw or percent-encoded, appears in
   stdout, stderr or the run log, in any of the secret test's cases.
7. **`--share`.** No IPv4 or IPv6 address, and no configured or error host
   name, is left in any line of a run whose fixtures put them in last
   login, provider errors and Traefik errors.
8. **Colour.** With stdout piped and `CLICOLOR_FORCE=1`, the output is
   coloured. `--color=never` and `NO_COLOR` give none. motd.yml's colours
   appear as truecolor (converted under `SB_COLOR_PROFILE`). An absent key
   takes sb's palette. *Amended 2026-11-19 (decision 5): an absent key
   takes motd's built-in colour for the slot, converted the same way.*
9. **Login budget, fast path.** With every source answering at once
   (fakes, stand-ins, the Saltbox login flags, a motd.yml with one instance
   per provider), `sb motd`'s median wall time is ≤ 500 ms, and not above
   sb-go's median on the same fixtures and machine. Both are recorded.
10. **Login budget, slow sources.** A refused connection adds nothing
    measurable. A source that accepts and never answers adds no more than
    its timeout plus 250 ms (1.25 s with the default). The sections are
    independent: one hung instance delays no other section's result.
11. **Login budget, worst case.** With every source hung (fakes that never
    answer, stand-ins that sleep forever), the run ends within 30.5 s,
    prints every section's line, and leaves no child behind (exec's group
    kill). The banner's children add no time beyond their 5 s cap, because
    they run during collection. *Amended 2026-12-02 (decision 30): the
    banner has no child. It is drawn on the blocking pool beside
    collection, and its slowest case at the crates' limits ends within
    250 ms (each crate's success criteria), so it adds nothing to this
    bound. Saltbox's default banner (`ivrit`, `parchment`) takes under
    1 ms in process, where the two children took 2.3 to 2.5 ms; `sb motd
    --distro --kernel` and `--all` are timed before and after
    (`tasks/banner/plan.md`).*
12. **Logging.** The run log has the sections chosen and each section's
    and instance's elapsed time and outcome. Its errors are already
    redacted, and so is the issue list of an invalid motd.yml, with its
    positions.
13. **Size.** The production binary is measured with procfs and the GPU
    parser linked, within the ratchet's tolerance or with an ADR. `sb
    --help` and `sb version` stay within their budgets.
14. **Library first.** The `library-reviewer` has run on the disk bar, the
    children and the HTTP clients, and each REPLACE finding is fixed or
    declined with its reason in the commit. *Amended 2026-12-02: and on
    the banner's switch to the ports, and the ports' file reading.*

## Decisions

1. ~~**Banner: toilet and boxes stay as children** (maintainer's answer
   E-Q1, 2026-11-13). The figlet-rs test results are recorded in the
   research: all 21 `.tlf` fonts were byte-identical; 11 of 18 `.flf` were
   identical with the RTL override; three failed and three differed.
   Revisit if boxes gains a library.~~ *Superseded 2026-12-02 by decision
   30.*
2. **GPU names: device IDs from sysfs, names from the host's
   `/usr/share/misc/pci.ids` through a small parser of sb's own,** not
   the pci-ids crate and not an lspci child (the maintainer's answer of
   2026-11-13, given after the first E-Q8 answer's pci-ids measured
   +3,432,280 bytes). Reasons: pure Rust, no child process, almost no
   binary growth, and names that match lspci on that host, because lspci
   reads the same file. The parser is domain logic: the one maintained
   crate that parses the host's file at run time, pciid-parser 0.8.1
   (missed by the first search, found at M39), ends at the first line it
   can't parse, where "GPU names" skips and counts it (Tech Stack,
   "Considered and not used"). sb's own parser was kept for that reason
   after the library review (2026-11-15). Differences 21,
   22 and 25.
3. **An invalid motd.yml prints one line and skips only the config
   sections** (decided.md E-Q2).
   - An unreadable file or an unloadable schema is treated the same,
     with its own wording.
   - Services keeps its default filters and drops only motd.yml's
     additions, because the section exists without the file.
4. **An old-format motd.yml is migrated** (the
   maintainer, 2026-11-15, replacing decided.md E-Q3's drop with its
   fix-it issue). Saltbox's schema kept each app section a bare list
   from 742b8772 (2025-09-28) to d7eb9712 (2025-12-04, "V4"), and its
   template wrote `lidarr`, `plex`, `radarr`, `readarr` and `sonarr` as
   lists (`name: []` for an app not installed); 10916e7a moved each list
   under `{enabled, instances}`, the items unchanged. Nothing in Saltbox
   migrates an existing file, so validate-config and the validation in
   `sb update` do (sb-config's `run::validate_file_migrating`):
   - **Old format:** any of the eleven app keys (sonarr, radarr,
     lidarr, readarr, plex, jellyfin, emby, sabnzbd, nzbget,
     qbittorrent, rtorrent) holds a non-empty list.
   - **Checks:** the file must pass V4's schema (kept in sb, as
     Saltbox's checkout has only the current one), and the rewrite must
     pass the current schema with the same values. If either fails,
     nothing changes and the file's issues show as today (a list where
     an object belongs: `must be an object, got a list`).
   - **Rewrite:** each such list becomes `{instances: <list>}`, `enabled`
     absent (on): a new `instances:` line under the key and the list's
     lines indented under it; comments, order and spacing elsewhere
     stay. `rutorrent:` and `systemd.strip_prefixes` are left alone (a
     file with either fails V4, so it isn't migrated).
   - A half-migrated file (some sections already `{instances: …}`) is
     finished: V4, as sb-go's validator, doesn't flag a mapping where it
     declares a list, and the rewrite passes the current schema.
   - **Write:** the original is copied to
     `/opt/saltbox/backups/motd.yml.<UTC stamp>` (`SB_BACKUPS_DIR` in
     tests), as a new file (never through a link) with the original's
     owner and permission bits (no set-id or sticky bit); the folder is
     made if missing (0755, owned as motd.yml is, its missing parents
     root's), and one that is there must be a folder, not a link, owned by
     root or motd.yml's owner and writable by no one else. Then the new
     text replaces motd.yml atomically (a temporary file beside it,
     renamed over it) with the original's owner and mode, unless the file
     changed since it was read; the folders are synced. Root does every
     step through handles on the Saltbox root and the backups folder,
     opened with no link anywhere on their paths, as the Saltbox user owns
     some of those folders: a root, a backups folder or a motd.yml that is
     a link or has one on its path, or a motd.yml with a second name,
     isn't migrated. The file's step shows `Migrated motd.yml to the current
     format (backup: <path>)`, and the check then passes. A failed copy
     or write is a warning, the original unchanged. A rewrite bigger
     than 1 MiB (1,048,576 bytes, the most sb reads motd.yml with) is
     neither backed up nor written: `motd.yml not migrated: <path>: the
     migrated file would be bigger than 1048576 bytes, the most sb
     reads`, and the file is checked as it is (the maintainer,
     2026-12-13). A failed sync of the Saltbox root's folder after the
     rename is a warning after that notice (`motd.yml migrated, but its
     folder wasn't synced: …`), not "not migrated": the new file is in
     place and the backup made (the maintainer, 2026-12-13).
     validate-config's `--json` record carries the notice and the
     warnings too.
   - motd itself doesn't migrate: an old-format file is its `Config:`
     line until validate-config or `sb update` runs. An empty list
     (`radarr: []`) passes validate-config, as in sb-go, and motd reads it
     as an absent section.
5. **motd.yml's colours are honoured over sb's palette** (decided.md
   E-Q4).
   - Nine slots: text.label/value/app_name, status.warning/success/error,
     and progress_bar.low/high/critical.
   - An absent key takes the role sb's palette gives that slot: Accent,
     Ok, Accent2, Warn, Ok, Problem, Ok, Warn, Problem. The value slot
     takes Ok, not Text (the maintainer,
     2026-11-15): sb-go gives value and success the same green
     (`motd/styles.go`), so value, warning and error read as a traffic
     light on disk percents and the Docker and Traefik counts.
   - Each colour is resolved for the colour profile with cli-core's
     `Profile::resolve`. `#abc` means `#aabbcc`.

   *Amended 2026-11-19 by the maintainer's decision: motd's built-in
   colours are the "GitHub Dark Colorblind" palette, GitHub Primer's dark
   colorblind terminal colours as iTerm2-Color-Schemes publishes them
   (https://github.com/mbadolato/iTerm2-Color-Schemes/blob/b4500fc87ea20546f53274df5b6062f557051000/windowsterminal/GitHub%20Dark%20Colorblind.json),
   in place of sb's palette roles. The slots take its blue, green (the
   same blue there), purple, yellow and red; checked against that file
   on 2026-11-19.* Each slot's colour
   is, first to last:

   1. motd.yml's colour for the slot;
   2. a colour sb's theme file sets for motd. The theme file
      (cli-core spec, step 6) has no motd entry, only `color_profile`
      and the palette roles, and none is added: this step is empty, so a
      role the theme file overrides no longer reaches motd's nine slots;
   3. the built-in colour:

   | Slot | Colour |
   |---|---|
   | text.label | `#58A6FF` |
   | text.value | `#58A6FF` |
   | text.app_name | `#BC8CFF` |
   | status.warning | `#D29922` |
   | status.success | `#58A6FF` |
   | status.error | `#EC8E2C` |
   | progress_bar.low | `#58A6FF` |
   | progress_bar.high | `#D29922` |
   | progress_bar.critical | `#EC8E2C` |

   - The built-in colours are resolved as motd.yml's are, with
     `Profile::resolve`: anstyle-lossy's nearest xterm colour under
     `ansi256` (75, 141, 172, 208), and its nearest VGA colour under
     `ansi` (bright blue, bright magenta, yellow, bright red, so the
     three levels stay apart); ADR-006's picks are for sb's roles and
     don't apply. `ascii`, `NO_COLOR` and `--color=never` paint nothing.
   - The bar's empty track stays in the theme's Faint role, so a theme
     file's `faint` still reaches it. `--json` carries no colours.
   - Every other command keeps sb's palette roles, which are unchanged.
6. **Sessions come from logind's JSON and last login from `last`, each
   checked in 22.04, 24.04 and 26.04 containers** (decided.md E-Q5).
   - The arguments (for example `-w`, `--time-format iso`) and the
     parsing are fixed per release by that check (done at M40: the
     verification notes).
   - The first entry that isn't a reboot, shutdown or wtmp line is shown,
     as in sb-go.
   - *Amended 2026-11-28 (the maintainer's decision): sessions come from
     logind over D-Bus (ADR-032), and the last login from
     `/var/log/wtmp`, read by `last`'s rules ("Last login, from wtmp"),
     both checked on the three releases' default installs (Testing).*
7. **`--share` masks IPs and hosts everywhere** (decided.md E-Q6, with
   the maintainer's brief of 2026-11-13).
   - IPs read `xxx.xxx.xxx.xxx` and `xxxx:xxxx:xxxx:xxxx` (sb-go's
     forms), and host names read `[HOST]`.
   - It is one filter over the rendered values, and it doesn't touch the
     run log.
8. **Disk bars are chosen under Library first** (decided.md E-Q7). The
   choice is a term-ui helper, `bar(theme, role, on, ratio, width)`:
   `paint` over `█` repeated `round(width × ratio)` times and `░` for the
   rest, in the Faint role (bubbles' `ViewAs` rounding). The checks:
   - **indicatif** renders a bar only through a draw target
     (`ProgressStyle::format_state` is `pub(crate)`, indicatif-0.18.6
     `src/style.rs:214`), and its stdout target draws nothing when stdout
     isn't a terminal (`src/draw_target.rs:80`), which is the pam_motd
     case.
   - **ratatui** isn't a term-ui dependency. Its inline viewport asks the
     terminal for the cursor position
     (ratatui-core-0.1.2 `src/terminal/inline.rs:396`), which a pipe can't
     answer. Rendering a `LineGauge` into a `Buffer` and turning cells
     into SGR text would be our own rendering code.
   - A "why not" comment with these URLs goes in the code, and the
     library-reviewer runs on it.
9. **Flags as sb-go's** (capability map decision 1), **without `-v`.**
   term-ui decision 9 drops verbose output, and the run log has the
   detail; `-v` is dropped with a parse error, exit 2, as in
   validate-config (config decision 1), docker (docker decision 6), `sb
   list` and every other command. decided.md G-Q1's hidden `-v` is for a
   documented caller that passes it (the served installer's `sb setup
   -v`); Saltbox's `01-motd`, the only documented caller of `sb motd`,
   passes none (assumption 2). Reconciled at integration and settled
   (2026-11-13): `-v` is a parse error, like every
   command but `install` (counted) and `setup` (hidden).
10. **Thin reqwest clients for every provider** (capability map policy 3).
    rTorrent's XML-RPC uses quick-xml (stack table). Not starr,
    jellyfin-go, qbit-rs or dxr.
11. **Parallel collection on tokio** (capability map decision 8), with
    sb-go's timeouts as the reference: 30 s per section, 1 s per HTTP
    request, 20 s for the qBittorrent and rTorrent data after a 1 s check,
    5 s per child, and 3 s to connect to Traefik.
12. **Secrets never reach output or the log** (term-ui decision 8,
    capability map decision 11, CONSTRAINTS.md "Logging"). This covers
    token, apikey and password, and SABnzbd's query key; the mechanism is
    under "Secrets".
13. **Docker through sb-docker's `connect::standings` and `ps::status`**
    (*amended 2026-12-20, docker spec decision 19: was `connect::rows`*). The
    docker spec's Scope says that "`ps`'s status function is the module's
    one container classification", with exit 0 as Idle (maintainer,
    docker spec). The count texts stay sb-go's (difference 10).
14. **Services through `sb_host::services(filters)`** (host spec
    decisions 1 and 4: the texts motd shows stay sb-go's).
15. **Traefik through reqwest and the bollard listing,** not `curl` and
    the docker CLI. This follows the pure-Rust preference recorded in host
    decision 3. Router names and errors go through `DisplayText`.
16. **System facts from /proc, sysfs and syscalls** (host decision 3;
    CLAUDE.md "Library first"). procfs is the library for /proc, rustix
    for `uname` and `statvfs`. os-release is read by sb (freedesktop's
    format,
    https://www.freedesktop.org/software/systemd/man/latest/os-release.html)
    because sysinfo exposes neither key. Children remain only where no file
    or call answers: update-notifier's two scripts, `apt list`,
    `loginctl`, `last`, `toilet`, `boxes`, `systemctl` (inside host).
    *Amended 2026-11-28: update-notifier's two scripts, `apt list`,
    `toilet` and `boxes`; sessions and services are D-Bus calls
    (ADR-032), and Last login reads wtmp.* *Amended 2026-12-02 (decision
    30): update-notifier's two scripts and `apt list`; the banner is
    drawn in process.*
17. **motd.yml is read once** through config's `check_file(settings,
    "motd.yml")`, the one per-file check `sb edit` uses too (cli-core's
    `read_small` at 1 MiB, `sb_config::parse` with ADR-022's acceptance,
    the duplicate keys, the schema rules, no network), and the tree it
    returns is mapped to motd's typed model. The schema is loaded
    strictly (config decision 5). *Amended 2026-11-21 (decision 29):
    through config's `read_file`, the same read and parse without the
    schema; validate-config, `sb edit` and `sb update` keep
    `check_file`.*
18. **`--generate-config` reads Saltbox's schema** (config assumption 2:
    Saltbox owns the schemas, nothing embedded), keeping sb-go's order and
    quoting.
19. **Colour under pam_motd needs no code** (capability map decision 10).
    anstream honours the `CLICOLOR_FORCE` that 01-motd exports (term-ui
    `lib.rs:30-42`). `FORCE_COLOR` isn't read.
20. **Root as every command** (cli-core decision 3).
21. **Every run is logged** (capability map decision 11), each login's
    included.
22. **`--banner-file-toilet` is split with shlex** (stack table) and passed
    as argv through exec. *Amended 2026-12-02 (decision 30): passed as
    toilet's arguments to `sb_toilet::run`.*
23. **Exit codes are sb-go's:** 1 for the selection, type, font, banner
    file and generate-config errors. A failed section is its own error
    line, and the run exits 0.
24. **Remote and config text goes through `DisplayText`** (term-ui,
    "Escape handling").
25. **The banner runs concurrently with collection.** The source is the
    maintainer's brief of 2026-11-13, which makes the login time budget a
    success criterion. Output order is unchanged.
26. **sb-go's 30 s per-section caps stay, with no run-wide cap;** the run
    log records each section's and instance's time (criterion 12). A
    run-wide cap is revisited only on a measured slow login. Reason:
    nothing a slow but healthy instance shows is lost (a large
    qBittorrent `maindata` is why its data timeout is 20 s), and a
    tighter bound has no measured need. Decided from
    recorded rules, 2026-11-13.
27. **Certificates from Traefik's API, never from `acme.json`** (the
    maintainer, 2026-11-17). Traefik renews an ACME certificate 30 days
    before it expires ("By default, Traefik manages 90-day certificates
    and starts renewing them 30 days before their expiry",
    <https://doc.traefik.io/traefik/reference/install-configuration/tls/certificate-resolvers/acme/>),
    the moment its API
    starts counting it as a warning, so a warning that lasts means a
    renewal that fails. The API has the counts and the dates since v3.7.0
    (commit 8b17fc166; `pkg/api` at v3.7.16: `certificate.go`,
    `handler_certificate.go`, `handler_overview.go`, `criterion.go`), and
    it is the address the Traefik line already asks. `acme.json` holds
    the private keys, so motd never opens it. The line is part of the
    Traefik section's flag, with its own key: a new flag would add one to
    sb-go's set, which the contract test pins. Not chosen: a section of
    its own (a new flag), and listing domains (they would need `--share`
    masking, and the count says what needs attention).
28. **`--json` prints the sections as a typed document** (the
    maintainer, 2026-11-18, approving the shape as proposed). One shape
    for every section: its name, its state and a typed value, so a
    script reads a count without parsing the line, and a new field
    never breaks one (add-only within `"schema": 1`). The values come
    from the same reads as the lines, in the same run, so the two never
    disagree. The providers give one value or error per instance, as the
    screen gives one line each. The banner is left out: it is decoration.
    Keys inside a value are sorted (serde_json's map); the document's
    and each section's keys keep the order above. *Amended 2026-11-30
    (the maintainer): a value's keys follow the table's order, as the
    document's do; serde_json's `preserve_order` keeps each object's
    keys in the order sb writes them, and a map keyed by the app's own
    text is still sorted.* Not chosen: the lines
    as strings (a script would parse sb-go's sentences), and a section
    left out when hidden (`empty` says it ran).
29. **No schema check at login** (the maintainer, 2026-11-21;
    performance round 5, motd finding 2, round 3's open item). motd
    reads motd.yml through config's `read_file`: cli-core's read, the
    pre-pass, the parse, the duplicate keys and the tags' fit, no
    schema. The schema's load and rules were 6.6 M instructions of a
    login (9%; 15% with no provider) and 1.3 ms before any section
    started. A file that doesn't parse keeps its `Config:` line; what only
    the schema faults is validate-config's, `sb edit`'s and `sb
    update`'s to report, and motd's model reads it leniently (Difference
    2, amended). sb-go's motd doesn't validate at login either
    (Difference 38).
30. **The banner is drawn by sb's own ports of toilet and boxes** (the
    maintainer, 2026-12-02;
    [ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)), the
    crates `sb-toilet` ([spec](toilet.md)) and `sb-boxes`
    ([spec](boxes.md)), with no child process. They port the newest
    upstream releases, one engine on every Ubuntu release: toilet 0.3
    (commit `57eff2e`) with libcaca 0.99.beta20, and boxes 2.3.2. Fonts and
    the design are read from the host where the programs read them; nothing
    is bundled. The command flow, its fallbacks and its warnings are
    today's (Command flow step 5, amended). `--banner-file-toilet` takes
    every toilet option that draws to a terminal; export formats other
    than `utf8`, `utf8cr` and `ansi` are refused with toilet's error.
    The text is always UTF-8 (Difference 39). Measured on each release's
    files against its packages: identical for sb's calls but for
    Differences 39 to 44. Why: the banner works the same with or without
    the programs installed, on one engine whose output the tests pin, with
    no child at each login; the cost is an estimated 3,300 lines of two
    upstreams' rules to maintain (ADR-035).

## Known limits

- **Which `last` entry a login sees depends on the release.** Under
  pam_motd, 26.04's pam_wtmpdb has already recorded the login being
  made, so Last login shows it ("still logged in"); on 22.04 and 24.04
  sshd writes wtmp after pam_motd, so the previous login shows (the
  M40 matrix). sb-go behaves the same; sb doesn't change it.
  *Amended 2026-11-28: superseded, those runs had wtmpdb installed, which
  a default 26.04 lacks. On default installs sshd writes the login to wtmp
  after pam_motd on all three releases, so Last login shows the previous
  login everywhere (the platform note).*
- **26.04 records no logout** (2026-11-28). systemd 259 ships no
  `/run/utmp`, so glibc's `logout()` fails at each SSH logout and OpenSSH
  writes no logout record to wtmp; no boot or shutdown is recorded
  either. Whether the login is still open comes from `last`'s process
  check, and its end from logind's journal entries ("Last login, from
  wtmp", 5): as far back as the journal keeps them, and at the session's
  removal, which is later than the logout when the user left a process
  running (a closing session has no end yet).
- **A root login killed server-side on 22.04 or 24.04 has no end**
  (2026-11-28). There wtmp's `ut_pid` for root is the session's child,
  not logind's leader (OpenSSH 8.9p1 and 9.6p1: root has no `[priv]`
  monitor of its own; the platform note), so the journal's lookup finds
  nothing, and the line reads without `until`. A logout and a dropped
  client have their wtmp logout, and a normal user's login matches, so
  only that case is affected; no code changes for it (the maintainer,
  2026-11-28).
- **wtmp is rotated** (logrotate's monthly `wtmp` entry): right after a
  rotation it is empty, and Last login reads `No recent logins` until
  the next login, as `last` does. sb doesn't read `wtmp.1`.
- **wtmp's time is 32 bits on amd64:** signed up to glibc 2.39 (22.04,
  24.04), so its records end in 2038 there; unsigned from 2.40 (26.04),
  to 2106. arm64's is 64 bits.
- **A console login** through `login(1)`, and hosts made from cloud
  images rather than the server seeds, weren't part of the matrix.
- **User Sessions and Services need dbus-daemon** (ADR-032), which every
  default install runs; without it they read `No active sessions` and
  the services' error line, as `loginctl` and `systemctl` failed then
  too.
- **GPU names are as current as the host's pci.ids**, as lspci's are;
  `update-pciids` or a newer `pci.ids` package refreshes both.
- **The 30 s cap is sb-go's.** A source that hangs still delays the login
  by up to 30 s (decision 26).
- **Errors inside host's service list** are shown through motd's
  redaction, but systemctl's own texts aren't secret-bearing.

## Verification notes

- **Uptime's forms (M37, 2026-11-14).** Ubuntu 22.04 ships procps-ng
  3.3.17, and 24.04 and 26.04 ship 4.0.4 (Launchpad: `2:3.3.17-6ubuntu2.1`,
  `2:4.0.4-4ubuntu3.3`, `2:4.0.4-9ubuntu1`). Their `uptime -p` differ:
  3.3.17 takes each unit modulo the next (`proc/whattime.c`), while 4.0.4
  takes each unit out of what is left, only when strictly more is left,
  and so prints `0 minutes` after a whole hour, day or week
  (`library/uptime.c`). Ubuntu's one patch there (`library_0_days_users`)
  changes nothing the short form prints. sb picks the form from
  os-release's `VERSION_ID`: 3.3.17's up to 22.04, 4.0.4's after it and
  when the release is unknown. The unit test's 27 cases are the output of
  both versions' own code, copied into a C program fed those uptimes. The
  container matrix (M40) found sb's line equal to `uptime -p`'s on each
  release, at the containers' one uptime. procps 4.0.6
  (Ubuntu 26.10) prints `0 minutes` at exactly 60.00 s where 4.0.4 prints
  nothing; a release shipping it needs a third form when it is supported.
- **CPU and Memory Usage (M37).** The fixtures' expected lines are those of
  sb-go's `GetCpuInfo` and `GetMemoryInfo`, copied into a Go program that
  reads the same fixtures. procfs's `Meminfo` needs the kernel's usual
  fields (MemTotal, MemFree, Buffers, Cached and the others it requires),
  so a file missing one reads `Not available`, where sb-go took a missing
  `Buffers` or `Cached` as zero. Every kernel sb supports writes them.
  procfs's `CpuInfo` ends a value at its second `:`, where sb-go kept the
  rest; no known x86 or KVM model name has one.
- **Reboot Status (M37)** lives in `packages.rs`, beside Package Status
  (Project Structure), with update-notifier's paths in a `Paths` value.
- **Fast-path baseline (M37, 2026-11-14).** `sb motd --distro --kernel
  --uptime --cpu --processes --cpu-info --memory --reboot`, sb's local
  production build against sb-go's HEAD built with `-ldflags="-s -w"`,
  `hyperfine --warmup 3 --runs 30` on one machine under heavy load, stdout
  piped, no motd.yml: median 17.0 ms for sb, 108.4 ms for sb-go. Both
  printed the same values; sb-go's children (`lsb_release`, `uname`,
  `uptime`) are most of its time.
- **procfs's size (M37):** the production glibc binary (cross, ADR-020)
  went from 12,332,552 bytes at M36 to 12,453,032 bytes with procfs and
  the system sections linked: 120,480 bytes (1.0%), within the ratchet's
  5% per change.
- **Disk Usage (M38, 2026-11-14).** df's rules are ported from coreutils
  `src/df.c` v9.4 (Ubuntu 24.04; 26.04's `df` is GNU 9.7, the same rules)
  and gnulib at its pin (`mountlist.c`, `human.c`): the dummy and remote
  types, one entry per device with 9.4's latest-entry comparison (22.04's
  8.32 compares with the first, which differs only for a device with three
  or more entries), the percent and `-H`'s sizes rounded up. The fixture's
  rows were worked by hand; a stand-in container's rows equalled its
  `df`'s. mountinfo is read as bytes and each line parsed by procfs on its
  own, because procfs's `mountinfo()` fails whole on one non-UTF-8 line.
  The bar fills bubbles' `math.Round` cells; indicatif rounds down
  (`format_bar`), one more reason under decision 8.
- **Sessions and Last login (M40, 2026-11-14).** The container matrix
  (`crates/motd/tests/matrix.sh`, the platform note
  `docs/platform-notes/motd-sources.md`) fixed decision 6's arguments:
  `loginctl list-sessions --output=json` up to 24.04 (systemd 249, 255)
  and `--json=short` after (259 ignores `--output=json` and writes its
  table), picked by os-release's `VERSION_ID`; and `last -w -n 5` on
  every release (util-linux on 22.04 and 24.04, wtmpdb on 26.04, whose
  base image lacks it). `-w` keeps a long user or an IPv6 source whole,
  where sb-go's `last -n 5` cut them at 8 and 16 columns. wtmpdb's
  trailer, `wtmpdb begins`, is passed over with util-linux's `wtmp
  begins`. Under pam_motd (an update-motd.d script in the matrix),
  logind already lists the login being made on every release, where
  utmp doesn't yet on 22.04 and 24.04; logind also lists a command run
  over SSH without a terminal, which utmp never holds (Difference 7).
  The rerun of 2026-11-15 added a login that logged out with a process
  left running: logind kept it as `closing` on every release, `loginctl
  show-session -p Id -p State` gave its state on all three, and sb's
  count, without it, equalled who's (26.04: logind's open `user` rows).
- **Docker and Traefik (M41, 2026-11-15).** One sb-docker listing serves
  both sections. It is limited to sb-go's 5 s for its `docker ps` child
  (decision 11's 5 s per child; a daemon that takes the connection and
  doesn't answer, such as docker.socket while dockerd starts, would
  otherwise hold the login for the section's 30 s); past it, the list
  reads as unavailable, sb-go's text for a failed `docker ps`. Traefik's
  call has curl's 3 s connect limit inside the same 5 s, which bounded
  sb-go's `curl` child; past either, the API reads as not accessible.
  The `traefik` row counts as up when it is running, paused or
  restarting, the states `docker ps` without `-a` lists. A socket that
  refuses with a permission error reads as one in both sections
  (Difference 33). Its proxy is
  reqwest's reading of the proxy variables in a run (sb-config's
  `Proxy::System`) and none in the tests. The tests set Traefik's base
  through the settings, which a run reads from `SB_MOTD_TRAEFIK_URL`.
- **motd.yml (M42, 2026-11-15).** The file is read and checked once by
  config's `check_file` after the selection, before collection; its
  settings carry the run's HTTP client (the system's proxy, 1 s), which
  the check doesn't use (no proxy setting read; the HTTP sections get
  their own client with M44). The `Config:` line's texts:
  - `motd.yml has 1 issue; run sb validate-config`, or `N issues`;
  - `motd.yml can't be read; run sb validate-config` for a file that
    can't be read (over the cap included), but `motd.yml can't be read:
    permission denied` when opening it again (without blocking, as
    cli-core's reader opens it) answers EACCES or EPERM (Difference 33);
  - `motd.yml's schema can't be loaded; run sb validate-config`
    (*removed 2026-11-21, decision 29: the schema isn't loaded at
    login*).

  The text is in motd's built-in warning colour (decision 5, amended
  2026-11-19; sb's Warn before), as the file's colours are skipped. Each
  issue, with its position, and each cause go to the run log in
  sb-config's wording, which never shows a credential's value. Without
  the file there is no line and motd's built-in colours apply. motd.yml's colours reach term-ui's `paint_colour` and
  `bar_colour` resolved by cli-core's `Profile::resolve` (amendment 3).
  sb-config's schema now keeps each rule's `example` (as
  `serde_json::Value`) and `description` for the generator. The
  `--generate-config` golden is sb-go's `GenerateExampleConfig` copied
  into a Go 1.27 program, built against sb-go's own module graph
  (charmtone v0.1.0 for the colours), and run on the pinned schema; its
  `colors` block was replaced by motd's built-in colours on 2026-11-19
  (Difference 36). Go's
  `strconv.Quote` and `%v` are reproduced and checked against Go 1.27's
  output; `unicode.IsPrint` beyond ASCII is approximated (marked
  UNVERIFIED in the code), as Saltbox's examples are ASCII.
- **`timeout: 1.5` against the schema (found at M42).** Saltbox's schema
  types `timeout` as `number`, and sb-config's `number` takes whole
  numbers only, as sb-go's `validateNumberValue` does (`must be a whole
  number (integer), got: 1.5`). So a fractional timeout is an issue: it
  shows the `Config:` line and skips the HTTP sections, and Difference
  19's fractions can't be reached through `check_file` (decision 17).
  The model keeps fractions for when the schema allows them. Settled
  (2026-11-15): Differences 2 and 19 say so (M44).
- **An unquoted credential that looks like a number (found at M42's
  review; fixed at M44).** sb-go's fields are Go strings, which yaml.v3
  fills with the scalar's text as written (`decode.go`, `scalar`: `n.Value`
  for any scalar that resolved to something other than a string or
  null), so `password: 0123` is `0123`, not yaml.v3's base-0 octal 83,
  and `apikey: true` is `true`. sb-config's tree now keeps that text on
  each such scalar (`Node::source`) and reads it with `go_string`, which
  motd's model uses for every text field; the schema's credential fields
  have no format, length or pattern, so such a file checks clean.
- **HTTP providers, first half (M44, 2026-11-15).** Plex, Emby,
  Jellyfin, SABnzbd and NZBGet ask one `sb_config::http::Http` built
  when the first of them needs it, with the run's proxy (the one
  Traefik's call takes: reqwest's reading of the proxy variables in a
  run, none in the tests). Each instance is its own task; its request's
  limit is its `timeout` or 1 s, cut to what is left of the 30 s. Their
  error texts are sb-go's where sb wrote them (`plex API returned status
  code N`, `failed to connect to Emby: …`, jellyfin-go's `failed to get
  sessions: 401 Unauthorized`); the transport's and the JSON decoder's
  own words are reqwest's and serde's. Every configured `token`,
  `apikey` and `password` is hidden, raw, query-encoded and
  path-encoded, in error lines, summaries (SABnzbd's sizes are remote
  text), panic messages and the run log, whose instance records give the
  name and the base URL without login or query. The canary test runs
  every provider against fakes that echo the credentials back, in Rust's
  `Debug` escapes too (serde's errors quote a value so) and with
  lowercase percent escapes. Remote text on a line is cut to sb-config's
  2000 characters after the credentials are hidden. An instance's name
  is sb-go's: as written on a summary, trimmed on an error line. The
  instance tasks are a tokio `JoinSet`, so the section's cap aborts them
  all. jellyfin-go counts a session whose `NowPlayingItem` or
  `TranscodingInfo` is `null` as having one, and so does sb.
  Redirects: Difference 26.
- **Services (M43, 2026-11-15).** The list is sb-host's `services` with
  `with_additional(additional_services)`; `enabled: false` hides the
  section, and a file with issues keeps the default filters and names
  (decision 3). When the 30 s cap passes, the runner cancels the run's
  token, which `services` takes, and aborts the task; the abort is what
  ends a hanging systemctl call there, as sb-exec kills a child's group
  when its run is dropped, and the token is for a caller that waits on
  it. Display names and states go through `DisplayText`, and names are
  padded by bytes, as sb-go's `len` does.
- **HTTP providers, second half (M45, 2026-11-16).**
  - **Download Queues** ask Sonarr and Radarr `/api/v3/queue`, Lidarr
    and Readarr `/api/v1/queue`, with starr's parameters (`page`,
    `pageSize=100`, `sortDirection=ascending`, `sortKey=timeleft` and
    the app's `includeUnknown…Items=true`, in Go's sorted order) and
    `X-Api-Key`, pages 1, 2, … until the total is in or a page is empty
    (at most 1000 pages). starr's `AdjustPerPage` shrinks the last
    page's size while the page number stays, so it asks again for
    records it has; sb keeps the size, and each record counts once.
    Every line is named, sorted across the four apps; statuses are
    counted, sorted and lowercased as sb-go's, and reworded where they
    read oddly after their count (Difference 32); starr's error text is
    `api.Get(v3/queue): invalid status code, N >= 300, <message>`.
  - **qBittorrent** logs in with a form (a fixed 1 s), sends back every
    cookie the login set (`SID` up to qBittorrent 5.1, `QBT_SID_<port>`
    from 5.2) with `maindata?rid=0` (the instance's `timeout` or 20 s);
    go-qbittorrent's texts for a ban (403), `Fails.` and other statuses.
    The torrents are counted as serde reads them, on the blocking pool,
    nothing of a torrent kept. A state qBittorrent adds later counts as
    an error, as `unknown` does (Difference 12).
  - **rTorrent** sends `system.hostname` (1 s), then one `d.multicall2`
    over `main` with `d.is_active=`, `d.complete=` and `d.message=`,
    then the two global rates: three calls after the check (Difference
    13). XML-RPC is read with quick-xml: `int`, `i4`, `i8`, `string`,
    an untyped value (a string, by the spec), `array`, a fault's
    `struct`; any other type, or values nested more than 16 deep, is an
    error line. A status other than 200 is an error, where go-rtorrent
    parsed whatever came. Each call's limit is taken when it starts (the
    check a fixed 1 s, the data the instance's `timeout` or 20 s, both cut
    to the section's deadline); the answer is parsed on the blocking
    pool, and the rows are counted and let go before the rates. A Basic
    login echoed back is hidden in its encoded form too.
  - Both torrent clients show `↓<down> ↑<up> | N Downloading | N
    Seeding`, then `N Stopped` and `N Error` wholly in the error colour,
    counts and speeds in the value colour, sb-go's `formatSpeed` (the
    NZBGet sizes' powers of 1024 with `/s`).
  - **The data's body cap (raised in review).** qBittorrent's
    `maindata` lists every torrent (about 1.5 KB each) and rTorrent's
    multicall every row (about 120 bytes): sb-config's 1 MiB would stop
    them near 700 and 9,000 torrents. Those two answers are read whole
    up to 64 MiB (about 40,000 torrents) and 16 MiB (about 130,000), and
    a larger one is the error `the answer is larger than N MiB`
    (`sb_config::http::body_within`); every other provider's answer
    keeps 1 MiB.
  - **Why no count-only route (maintainer, 2026-11-16).** qBittorrent's
    `torrents/count` gives only the total, and `torrents/info` filters
    return whole torrents in groups unlike sb-go's. rTorrent's
    `view.size` views count by `d.state` (paused counts as started), and
    no view holds `d.message` errors. So the full listing stays.
- **`--share` (M47).** One filter ([`redact::Share`]) over every value
  line once the sections are collected, the `Config:` line included,
  never over the banner or the run log. It works on the text between
  sb's own colour codes (anstyle's SGR; remote text went through
  `DisplayText`), so a code touching an address doesn't hide its word
  boundary. In order:
  - the known hosts, as whole names in any case (motd.yml's instances,
    enabled or not, Traefik's base and `DOCKER_HOST`; only names with a
    dot, as a single label is a container on Saltbox's network or
    `localhost`, and masking it would hide the containers' names in
    Docker's line), and every name under a host's registrable domain
    (psl, as sb-config's Cloudflare check), `*.` included (Saltbox serves
    its apps as one domain's subdomains, and a certificate error lists
    the others);
  - in a line holding `Error: `, and in all of Traefik's routers, every
    host-shaped name (dotted labels ending in an alphabetic one), as
    those texts name hosts sb wasn't given (a certificate's names, a
    router's ACME domains). A name after `//` (a URL's host, after a
    scheme or alone) and after `@` (a mail domain, a URL's host after its
    user) is masked; a path's part (after a single `/`, or after a `//`
    inside a path, as `/srv//name`), a call (`api.Get(`), unit and file kinds
    (`.service`, `.sock`, `.yml`) and rTorrent's `system.hostname` stay;
    if the known hosts' pattern can't be built,
    every name is masked instead;
  - IPv6 candidates (a run of hex digits, colons and dots with no letter
    or digit touching it, a colon or dot at either end let go, a
    `%zone` kept), then IPv4 candidates (sb-go's pattern), each
    confirmed by std's parser, so an IPv4 tail goes with its IPv6
    address. Brackets and ports stay (`[xxxx:xxxx:xxxx:xxxx]:443`), and
    times and MAC addresses aren't addresses. Last login's source is
  masked before it is painted, as sb-go's `obscureIP`: an address as its
  mask, a name as `[HOST]`, `local` as it is. Tests: the filter's forms
  (unit), the last-login source on a stand-in `last`, a Plex error
  echoing a configured host, one not configured, an IPv4 and a
  bracketed IPv6 through the report, a Traefik router's ACME error, and
  `sb motd --login --share` end to end. Not masked: a single-label
  last-login host, which sb-go's reading of `last` takes for `local`
  (the name lands in the date, as there); an address cut by the 2000
  characters' cap.
- **The banner (M46).** sb-go's order: the selection, then the type
  (a boxes design, `none` or empty) and a font given (`term`, or
  `<font>.flf`/`.tlf` that `stat` finds in `/usr/share/figlet` or the
  working directory, a directory included, as Go's `os.Stat`), only when
  the title is drawn; then the banner file, read before collection
  starts. The lists are sb-go's columns (four of `  %-16s`), the fonts
  sorted with `term` among them. cli-core's error block shows one line
  per message, so the message is the block's headline and sb writes the
  list under it, then the `details:` line, and ends with exit 1 (as `sb
  install`'s tag suggestions do). The banner is drawn while the sections
  are collected (decision 25): toilet, then boxes with toilet's output
  on stdin, each through sb-exec with the 5 s timeout. A child that
  isn't on `PATH` is the missing case; one that won't start (not
  executable) is a failure with its fallback. After the timeout, sb-exec's
  5 s grace runs before SIGKILL, as for motd's other children, where
  sb-go killed at 5 s; both children together stay inside the sections'
  30 s, as they run beside them (a test with a toilet and a systemctl
  that each take 2 s ends in about 2 s). The output is the banner
  plus the line break sb-go's `fmt.Println` adds, then the sections.
  Tests: stand-ins in temporary directories for every path (boxed, `none`
  and empty types, each tool missing, each failing, a banner file raw and
  through toilet with shlex's words, an unterminated quote), the type and
  font checks on a temporary font directory, sb-go's error texts, and
  `sb motd` end to end with stand-ins first on `PATH` (the other `sb
  motd` tests pass `--title ''`, so the host's toilet never runs).
  *Amended 2026-12-02 (decision 30): no children; sb-toilet and sb-boxes
  draw the banner on the blocking pool, bounded by their limits instead of
  the 5 s timeout. The tests use fixture fonts and design files, not
  stand-ins (Testing Strategy, amended).*
- **motd.yml's migration (2026-11-15; decision 4).** The format history
  was read from Saltbox's public history: V1 742b8772 (2025-09-28, eleven
  app lists), V2 0d39510a (colours; `enabled` on items; url and
  credential required), V3 cf639f83 (`systemd` with `strip_prefixes`),
  V4 d7eb9712 (`strip_prefixes` became `display_names`), V5 10916e7a
  (each app `{enabled, instances}`; today's, with examples changed at
  15fd6785). V4 is pinned in `crates/config/schemas/`. The rewrite is
  line-based on the parsed tree's positions (no YAML emitter keeps
  comments), and both checks plus a value-by-value comparison of the
  two trees guard it. Tests: a list-era file with comments and `[]`
  sections; lists at the key's column, in flow style, with CRLF, deeper
  indented; an item without its url (V4 fails, nothing changes); a
  current file untouched; the backup's owner, mode and path; the
  atomic write (a new inode, no temporary left); the step's notice.
- **Disk Usage beside sb-go (M38):** decided by the maintainer,
  2026-11-14: Differences 23 and 24. Control characters in a mount point are dropped by
  `DisplayText` (decision 24), where df writes `?`.

## Open questions

None. The two raised in research were answered on 2026-11-13: the login time cap
(decision 26, from recorded rules) and the GPU names (decision 2, the
maintainer's answer).

*Added 2026-12-02 with decision 30, and answered the same day by the
maintainer: Q1, the warnings name what is missing (Difference 44); Q2,
Debian's patch is ported (Difference 41). The questions as asked:*

- **Q1. The fallback warnings' wording.** Kept as decided: `toilet
  command not found, using fallback banner`, `toilet command not found.
  Cannot process banner file.` and `boxes command not found, using
  toilet only`, now shown when the fonts' directory or every boxes config
  is absent. Alternative: say what is missing (`no fonts in
  /usr/share/figlet, using fallback banner`; `no boxes design file found,
  using toilet only`), since no command runs any more and installing
  `toilet` alone doesn't bring `ivrit`, which is figlet's.
- **Q2. Debian's `-c`/`--center`.** As written: toilet 0.3 only, so on
  26.04 `-c` and `-F center` give toilet 0.3's errors (Difference 41).
  Alternative: port Debian's patch (about 30 lines, WTFPL-2), keeping them
  on 26.04 and adding them on 22.04 and 24.04, centred in the width (80 or
  `-w`), since toilet under sb never sees a terminal.

## Amendments to other specs

1. **host spec, "systemd services"** (`docs/specs/host.md:266-305`).
   Wording, added after "**Failures.**" (applied 2026-11-13):

   > **Cancellation and time.** `services(filters, token)` takes the
   > caller's `CancellationToken`, which reaches every capture, so motd's
   > section cap and Ctrl-C end it. `list-units`, `list-unit-files` and
   > `list-timers` run concurrently (the first two scoped by the filters'
   > patterns, host spec "How it is read", amended 2026-11-16), then
   > `show` runs on the matched
   > units, so the call takes at most two timeouts (20 s), not four
   > (40 s), inside motd's 30 s cap. The `show` call reads both
   > `ActiveEnterTimestamp` and `StateChangeTimestamp` (the tui spec's
   > amendment to step 4). motd and tui are its consumers (decision 1);
   > this part of the host plan is built before whichever of motd's
   > Services slice and tui's first slice comes first.

   And in "**Matching.**", after the `with_additional` sentence:

   > A configured name that matches no loaded unit or unit file is left
   > out, as sb-go leaves out `not-found` units.

2. **config spec**: the one per-file check, `check_file(settings, file)
   -> Result<Checked, FileError>` (no network; the `Report` and the
   parsed tree), with its step form `run::validate_file(step, settings,
   file, checks)` for `sb edit` and validate-config. The wording is in
   the tui spec's config amendment; motd uses `check_file` for motd.yml
   (decision 17).

3. **term-ui spec**: the bar helper. Wording, after `paint` (applied
   2026-11-13 beside the adapters, where `paint` is described):

   > **`bar(theme, role, on, ratio, width)`:** a one-line usage bar,
   > `█` for the filled part (`round(width × ratio)` cells) in `role` and
   > `░` for the rest in Faint, through `paint`. Its first user is motd's
   > Disk Usage (motd decision 8, with the "why not indicatif or ratatui"
   > evidence).

   And with M42 (2026-11-15), for a colour the caller resolved itself
   (motd.yml's, decision 5): `paint_colour(colour, on, text)`, which
   `paint` calls with the role's colour, and `bar_colour(theme, colour,
   on, ratio, width)`, which `bar` calls, the rest still in `theme`'s
   Faint.

4. **Capability map**:
   - The `motd` row: "System facts (/proc, sysfs, syscalls), packages,
     logins, disks, services, containers and Traefik, plus media-server and
     downloader providers (thin reqwest clients), collected in parallel
     under the login's time budget (motd spec)". Depends on `cli-core`,
     `term-ui`, `exec`, `host`, `config`, `docker`.
   - The stack table gains a row for `procfs` 0.18.0 (backed by the motd
     spec). The quick-xml row's "Backed by" becomes
     the motd spec.
   - The "Commands" row for `motd`: the planning note becomes "spec
     approved; `-v` dropped (motd decision 9)".
   - deny.toml as in Project Structure.

5. **Capability map** (*added 2026-12-02*, decision 30): the `toilet`
   and `boxes` modules, `motd` depending on both, and a stack row for the
   banner's ports (applied with this amendment).

## Suggested slices for the plan

1. **Vertical slice (M):** `sb motd --distro --kernel --uptime --cpu
   --memory --processes --cpu-info --reboot`.
   - clap flags (all 32), the selection and `--all` rules and their
     texts;
   - the runner (cap, panics, order), the layout writer, the run log;
   - the procfs, rustix and os-release sections with fixture tests;
   - colour with `CLICOLOR_FORCE` piped;
   - the fast-path timing baseline beside sb-go.
2. **motd.yml (M):** config's `check_file` amendment, the typed model, the
   `Config:` line, colours, `--generate-config` and its golden.
3. **Disk (S):** mountinfo, statvfs, df's rules, term-ui's `bar` (with the
   library-reviewer).
4. **Packages and GPU (S):** update-notifier sources and children; sysfs
   plus the host-pci.ids parser with its fixture tests.
5. **Logins (M):** the container matrix first (logind JSON and `last` on
   three releases, the platform note), then sessions and last login.
6. **Docker and Traefik (S):** sb-docker's listing, the Traefik client.
7. **Services (S):** after host's `services` slice (amendment 1) lands.
8. **HTTP providers (M, then M):**
   - first, the shared client, the redaction helper and the secret canary
     test, with Plex, Emby, Jellyfin, SABnzbd and NZBGet;
   - then the Arr queues, qBittorrent and rTorrent.
   - The security-auditor runs on this slice (untrusted input, secrets).
9. **Banner (S):** toilet and boxes children, fallbacks, type and font
   checks.
10. **`--share` and the budgets (S):** the filter, then criteria 9 to 11
    measured on the production build. The checkpoint records the numbers.

Each slice is visible through `sb motd` flags, so the maintainer can try
it with the sb binary.
