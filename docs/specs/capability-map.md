# Capability Map: sb-rust (approved 2026-10-29)

sb-rust is a Rust rewrite, not a line-by-line port, of the Saltbox CLI (`sb`,
currently sb-go). It keeps the user-facing behaviour of `sb` and uses idiomatic
Rust libraries in place of sb-go's internals.

> **Status:** the stack and module boundaries below have been tested by eight
> prototypes (`docs/prototypes/*.md`; their code, removed once each module
> was built, is in git history). Every row in the stack table names
> the prototype that backs it, or says it is untested. The verdicts are
> technical only until the maintainer reviews each prototype's look and
> feel. Reviewed: proto-logs, proto-markdown, proto-facts, proto-runner and
> proto-inline (2026-10-29; its restore prompts deferred). The maintainer
> approved this map on 2026-10-29 with proto-complete's review still open
> (see Open items). Module specs start with `cli-core`.

## Objective

- Replace sb-go with a Rust binary that does the same jobs for Saltbox users.
- **Primary driver:** get out of the charm (bubbletea/lipgloss/bubbles/glamour/
  fang) dependency churn. sb-go pins a pre-release `ultraviolet` commit just to
  get a working lipgloss.
- **Library policy:**
  1. Prefer highly active, widely used crates (recent releases, active repo,
     large download base).
  2. Do not own terminal rendering. Use maintained widgets/renderers instead of
     hand-rolled ANSI, width, or layout code, so their maintainers own the
     edge-case validation, not us.
  3. Hand-roll only thin HTTP API clients where no maintained crate exists
     (Arr, Plex, Emby, Jellyfin, qBittorrent, SABnzbd, NZBGet, rTorrent).

## Decisions (2026-10-28)

1. **Compatibility:** keep sb-go's binary name, subcommands, and flags by
   default. A name may change only when the change is a factual improvement,
   and each change is recorded in the module spec. On-disk files (Saltbox
   config YAML, `saltbox.fact`, venv/uv paths) stay compatible.
2. **Scope:** every sb-go command's functionality is covered. Nothing is cut.
3. **Screens:** all functionality behind sb-go's full-screen screens is kept,
   but every screen is redesigned instead of ported. Each screen's design is
   recorded in the `tui` spec.
4. **Fact editor:** keeps mouse support (crossterm mouse events mapped to
   ratatui layout areas).
5. **Toolchain:** pinned stable Rust, edition 2024, in `rust-toolchain.toml`.
   Bumping it is a deliberate change. 2024 is the latest stable edition
   (checked 2026-11-13 on 1.99.1 and 1.100.0); revisit when a release
   makes the next one stable.
6. **Release binaries:** glibc builds for Linux amd64 and arm64 (Ubuntu,
   as sb-go checks today), built in an image of the oldest release on the
   host spec's runtime list (`ubuntu:22.04` today), so one binary runs on
   every supported release. TLS via rustls with aws-lc-rs, whose C the
   image's GCC compiles. *Amended 2026-11-13 from static musl through
   `cross` ([ADR-020](../decisions/ADR-020-glibc-builds-on-the-oldest-release.md),
   which supersedes ADR-008; built from hardening Tasks 53 and 54).
   musl is revisited when the binary is complete (below).* *Amended
   2026-11-20: aws-lc is built without its CPU-jitter entropy source
   (`AWS_LC_SYS_NO_JITTER_ENTROPY` in `.cargo/config.toml`,
   [ADR-027](../decisions/ADR-027-aws-lc-without-cpu-jitter.md)), which
   cost about 450 M instructions per TLS command.*
7. **Repository:** git repository, intended to be public under saltyorg, so
   the public-repo rules in `CLAUDE.md` apply from the first commit.
8. **Async runtime:** tokio, confirmed by proto-logs. Blocking work (PTY
   readers) runs on threads or `spawn_blocking`. No blocking-HTTP crate.
9. **Unstable-feature dependencies** are allowed only with an exact version
   pin and an ADR. There are currently three:
   - `clap_complete/unstable-dynamic` (dynamic tag completion).
   - ratatui `unstable-rendered-line-info` (`Paragraph::line_count`): used by
     the log viewer, the announcement viewer and inline Markdown output.
   - The `cross` image version used for releases.

   See [ADR-001](../decisions/ADR-001-unstable-feature-pins.md).
10. **Colour:** screens are designed for truecolor and emit it by default,
    as sb-go does. sb-go sets `COLORTERM=truecolor` and a TrueColor
    colorprofile writer unless `SB_COLOR_PROFILE` says otherwise. sb-rust has
    its own truecolor palette, shared by every screen; it is not copied from
    sb-go or charmtone. ratatui with crossterm writes `Color::Rgb` as 24-bit
    SGR whatever the terminal reports, so the default needs no code.

    **Fallback (planned, not built):**
    - Keep sb-go's `SB_COLOR_PROFILE` (`truecolor`, `ansi256`, `ansi`,
      `ascii`) for terminals without truecolor, and honour `NO_COLOR`.
    - Use libraries, with no colour maths of ours.
      - **Recommended:** `anstyle-query` for detection and `anstyle-lossy`
        for RGB to 256/16 conversion. Both are from the rust-cli org and
        widely used. Pair them with ratatui-core's `anstyle` feature for
        conversions.
      - **Alternative:** `termprofile`, which does detection and conversion
        in one crate with a ratatui feature, but has low adoption.
    - The palette is converted once at startup for the chosen profile.
    - Decided in [ADR-002](../decisions/ADR-002-colour-fallback.md):
      forced truecolor, `SB_COLOR_PROFILE` (or the theme config's
      `color_profile`) to step down, one conversion at startup with
      `anstyle-lossy`.

    **Piped output** is plain by default (colour only on a terminal, and
    console's NO_COLOR and CLICOLOR rules). A `--color=auto|always|never` flag (clap's
    `ColorChoice`, the git/ls/cargo convention) forces it either way.
    The install script will run `sb setup` attached to the terminal instead
    (tasks/prototypes/todo.md), so it needs no flag; `--color` stays as a general
    override. Proved in proto-runner and proto-inline; the flag itself is
    `colorchoice-clap` (anstream's clap mixin), which sets anstream's
    choice, and cli-core passes `always`/`never` on to console and to
    crossterm, which otherwise drops colours under NO_COLOR on its own (so
    the ratatui screens honour NO_COLOR already). Open for cli-core: make clap's
    own `--help` follow the flag too (`Command::color`).

    The palette assumes a dark background. Light themes are an open item.

11. **Logging on the host (maintainer, 2026-10-29):** sb always writes
    useful logs on the host, by default, with rotation, so a user (or
    whoever helps them) can see afterwards what happened. sb-go writes no log
    files: its debug output goes to the screen only with `-v`.
    - **Questions the logs must answer:**
      - Which sb command ran, with what version and arguments, and when?
      - Which step failed, and why (exit code, signal)?
      - What did each step print (its complete output, not just the tail on
        screen)?
      - How long did each step take?
    - **Libraries:** `tracing` events, written by `tracing-subscriber` to
      one file, `/var/log/sb/sb.log`, that sb never rotates. *Amended
      2026-12-16 (ADR-038): sb opens the file on its directory's descriptor
      without following a link, and the `File` is the writer, in place
      of tracing-appender's `RollingFileAppender`, which opened it by
      path.* Saltbox's logrotate, which Saltbox already
      manages, rotates and compresses it (maintainer, 2026-10-30; replaces
      daily files pruned by `max_log_files`). The rule:
      docs/platform-notes/logrotate.md. *Confirmed 2026-11-18 (the
      maintainer): the decision stands. sb ships no rotation of its own;
      the rule goes in Saltbox's logrotate role.*
    - **What is logged:**
      - one record per run, with a run id and the entry point (command, and
        whether the install script started it);
      - one record per step: start, end, outcome and elapsed;
      - each step's output lines, tagged with run id and step.

      Logging is general: every run is logged and kept, successful or not.
    - **Verbose by default, no flag (maintainer, 2026-11-01):** sb's own
      output has no verbose mode (term-ui decision 9), so the log must
      hold, by default, everything needed to debug odd behaviour: every
      module logs the detail a debug flag would otherwise have turned on.
      Ansible's own verbosity for installs is passed through separately.
      Only logrotate retires old copies. A failed step's `details:` line
      points at the log and the run id. Proved in proto-runner.
    - **Format:** to be decided in the spec. tracing-subscriber's readable
      key=value format suits users reading the file; its JSON format suits
      tools.
    - **Location:** `/var/log/sb/` when running as root (sb normally is),
      otherwise the user's state directory. To be settled in the spec, with
      file permissions that keep the logs root-only.
    - **Never logged:** secrets. That means fact values, credentials and
      tokens, and any value sb-config's key-name rule
      (`facts::secret::is_secret_key`) calls secret. *Amended 2026-11-18:*
      the screens no longer mask; the rule is for logged text only.

## Assumptions (still open to correction)

1. sb-go stays the shipping binary until sb-rust reaches the parity agreed per
   module. No consumer (Saltbox repo) changes are part of this work.

## Stack (activity checked 2026-10-28; verdicts from prototypes)

Activity data comes from crates.io (90-day downloads, latest release) and the
GitHub API (last push, archived flag).

| Concern | Crate | Latest / released | 90d downloads | Replaces in sb-go | Backed by |
|---|---|---|---|---|---|
| CLI parsing | `clap` 4 (derive) | 4.6.7 / 2026-09 | 267M | cobra, pflag, fang | proto-musl, proto-complete |
| Completions | `clap_complete` + `unstable-dynamic`, exact pin | 4.6.11 / 2026-09 | 34M | completion pkg, tag_completion | proto-complete |
| Man pages | `clap_mangen` | 0.3.3 / 2026-08 | 4.8M | mango | untested |
| Full-screen TUI | `ratatui` + `crossterm` (`event-stream`); exact pins `ratatui =0.30.2` (`crossterm_0_29`, `layout-cache`, `underline-color`, `unstable-rendered-line-info`) and `ratatui-core =0.1.2` with its `anstyle` feature (tui spec). *Amended 2026-11-13 by the tui spec.* | 0.30.2 / 0.29 | 24M / 54M | bubbletea, bubbles, lipgloss | proto-facts, proto-logs |
| Text input / editor | `ratatui-textarea` (ratatui org), staying at 0.9.3 (tui spec). *Amended 2026-11-13 by the tui spec.* | 0.9.3 / 2026-10 | 0.6M | bubbles textinput/textarea | proto-facts, proto-logs |
| ANSI log text in TUI | `ansi-to-tui` (ratatui org) | 8.0.1 / 2026-01 | 3.4M | (lipgloss/ansi handling) | proto-logs |
| Markdown | `tui-markdown` + a small Saltbox `StyleSheet` | 0.3.12 / 2026-10 | 0.2M | glamour | proto-markdown |
| Scrollable panes (small content) | `tui-scrollview` (ratatui org) | 0.6.8 / 2026-09 | 0.1M | bubbles viewport | proto-markdown |
| Dialogs | `tui-popup` (ratatui org). *Amended 2026-11-13 by the tui spec.* | 0.7.7 | — | bubbletea overlays | proto-facts |
| Spinners, progress | `indicatif` (printed-lines pattern) | 0.18.6 / 2026-07 | 54M | bubbles spinner/progress, terminal runner | proto-runner |
| A command's own report drawn live (term-ui's live block; `sb bench`) | `console_static_text`, no default features (its `sized` feature off: the runner passes the size in). *Added 2026-11-22 (the maintainer; term-ui decision 15). Low adoption (1.25M downloads in total, 178K in 90 days, checked 2026-11-22), chosen for a stated reason: it is the maintained crate that redraws inline text in place by counting the rows each line takes at the current width, re-wrapping the last frame when the width changes, which is what keeps a resize from leaving copies; D. Sherret maintains it and Deno's CLI draws its progress with it. indicatif pads its lines and counts lines, not rows (copies after a narrowing, measured in tmux); ratatui's inline viewport clears the screen on a narrowing and queries the cursor on stdout. It brings `vte` 0.13 and `unicode-width` 0.1 beside the tree's newer lines (cargo-deny's duplicate warning only).* | 0.9.0 / 2026-04 | 0.18M | Bubble Tea's inline renderer (sb-go's live views) | the bench-live prototype A' |
| Text width, terminal size | `console` (already pulled in by indicatif): term-ui's text width, padding and truncation (`measure_text_width`, `pad_str`, `truncate_str`), `Term` (size, whether a terminal) and its colour switch. ANSI stripping is term-ui's `DisplayText` on `anstyle-parse` (term-ui spec, "Escape handling"); sb's and term-ui's tests still strip with `strip_ansi_codes` | 0.16.6 / 2026-09 | 94M | lipgloss styles | proto-runner |
| Prompts | `dialoguer` | 0.12.0 / repo active 2026-10 | 19M | restore textinput model | proto-inline |
| Tables | `tabled` (`ansi` feature), terminal width from `console` | 0.22.0 / 2026-09 | 13M | aquasecurity/table, terminal table | proto-inline (replaced comfy-table: no border colour) |
| Colour decision | `anstyle` + `anstream` (clap's own), `colorchoice-clap` for `--color` | 1.0 / 2026 | 227M | lipgloss styles, colorprofile, charmtone | proto-inline |
| Signals | `signal-hook` | 0.4.5 / 2026-10 | 67M | signals pkg | proto-runner |
| Host OS release | `sysinfo` (`system` feature), reading `/etc/os-release`. *Amended 2026-11-13 by the ops spec; its `disk` feature withdrawn 2026-11-16 (ops decision 32: bench lists the mounts through procfs).* | 0.40.0 / 2026-10 | 58M | host/ubuntu.go parser | cli-core (approved 2026-10-30; os_info rejected: runs `lsb_release`) |
| Errors | `anyhow` (bin), `thiserror` (lib modules) | 2026 | 260M / 464M | — | untested |
| Logging | `tracing` + `tracing-subscriber`, one file opened by sb with `openat` and written through `File`'s `MakeWriter` (never rotating; Saltbox's logrotate rotates it; ADR-038) | 0.3.23 (subscriber) / 2026-03 | 346M / 239M (checked 2026-12-15) | terminal/logging (screen only) | proto-runner; decision 11 |
| Async + HTTP | `tokio`, `reqwest` (rustls, aws-lc-rs); sb-host runs the journal reads and the follow's wake wait on tokio's blocking pool, through cli-core's `spawn`, which carries the run's span (host spec, Tech Stack; cli-core spec, "Logging") | 2026-10 | 276M / 234M | net/http, x/net | proto-musl, proto-logs, sb-host |
| Docker | `bollard` | 0.21.1 / 2026-08 | 20M | moby client | proto-musl, proto-logs, proto-inline |
| systemctl JSON output | `serde_json`. *Superseded 2026-11-28 by the D-Bus row below (ADR-032).* | 1.0.154 / 2026-10 | 389M | parsing systemctl's human-readable columns | proto-logs |
| systemd over D-Bus (the service list, logind's sessions) | `zbus` (no default features; `tokio`, `proxy`) with `zbus_systemd`'s `login1` and `systemd1` proxies, in sb-host alone. *Added 2026-11-28 by the maintainer's decision ([ADR-032](../decisions/ADR-032-systemd-over-d-bus.md)).* | 6.5.0 / 2026-11; zbus_systemd 0.26201.0 / 2026-10 | 46.5M; 0.83M | `systemctl`, `loginctl` children (sb-go: `who`, systemctl's columns) | sb-host |
| Timestamps | `jiff` | 0.2.38 / 2026-10 | 98M | time | proto-logs |
| Atomic file saves (facts, config) | `tempfile` (`NamedTempFile::persist`), keeping owner and mode; fact files: a temp file on the pinned directory fd (`rustix::fs::openat`, `O_EXCL`), not tempfile, which re-resolves the path (tui spec, Editors). *Amended 2026-11-13 by the tui spec.* | 3.27.0 / 2026-03 | 227M | os.CreateTemp + rename | proto-facts |
| TOML (sb's own config) | `toml` (serde, parse only) | 1.1.8 / 2026-10 | 286M | viper/koanf config | cli-core (theme file) |
| YAML, typed | sb-config's own deserializer over `saphyr-parser`'s events for the schema files ([ADR-028](../decisions/ADR-028-own-schema-reader.md); `serde-saphyr` 2.0.0 until 2026-11-21, still the proto-markdown prototype's) | saphyr-parser 0.3.3 | — | yaml.v3 | proto-yaml, proto-markdown, config Task 1, performance round 5 |
| YAML, schema-validated config | `saphyr` (`MarkedYaml`, positions, duplicate-key rejection) | 0.3.3 / 2026-10 | 1.1M | yaml.v3 nodes + custom duplicate-key walker | proto-yaml, cli-core (inventory) |
| Schema `pattern` rules | `regex` | 1.13.1 / 2026-07 | 1.3B | (not enforced by sb-go) | proto-yaml, config Task 1 |
| XML-RPC (rTorrent) | `quick-xml` (thin client) | 0.42.0 / 2026-08 | 151M | go-rtorrent | the motd spec. *Amended 2026-11-13 by the motd spec.* |
| System facts from /proc (motd) | `procfs` (no default features). *Amended 2026-11-13 by the motd spec; also cli-core's run lock, its parent pids (2026-11-18).* | 0.18.0 | 23.7M | /proc parsing and `uptime`, `ps` children (motd/info.go) | the motd spec |
| ELF header check (staged sb, saltbox.fact) | `object` (`read_core`, `elf`; no default features). *Amended 2026-11-13 by the release spec.* | 0.41.0 | — | debug/elf (release/asset.go, saltbox/fact.go) | untested (release and python-env specs) |
| Archives (uv, Speedtest) | `tar` + `flate2` (`rust_backend`). *Amended 2026-11-13 by the ops spec.* | 0.4.46 / 1.1.10 | — | archive/tar, compress/gzip | untested (python-env and ops specs) |
| Versions | `semver` | 1.0.28 | 253M | Masterminds/semver | untested |
| Fuzzy match | `strsim` | 0.11.1 (stable, low churn) | 258M | levenshtein | untested |
| Shell quoting | `shlex` | 2.0.1 / 2026-05 | 311M | go-shellquote | untested |
| motd's banner (FIGlet/TOIlet fonts, boxes designs) | sb's own ports, `sb-toilet` and `sb-boxes` ([ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)), on `flate2` (the zipped and gzipped fonts) and `fancy-regex` (boxes' replace rules; lookaround as PCRE2 has it), reading the host's fonts and design file. *Added 2026-12-02 (the maintainer).* | fancy-regex 0.20.2 / 2026-11; flate2 1.1.10 | 120.9M (fancy-regex) | the `toilet` and `boxes` children (motd/banner.go) | the banner research (2026-12-02): ports byte-identical on 22.04, 24.04 and 26.04; the toilet and boxes specs |
| PTY | `portable-pty` (wezterm). *Tests only since 2026-11-18: exec's unused `pty` was removed (exec decision 15); sb's and tui's PTY tests keep it as a dev-dependency.* | 0.9.0 / repo active 2026-10 | 14M | creack/pty | proto-musl, proto-runner |
| Unix syscalls | `rustix` (the workspace's `fs`, `process`, `stdio`, `system` (sb-host's `uname(2)`, host spec assumption 3) and `termios`; sb-host adds `event`, for the follow's wake wait, `journal::FollowWait`, journal spec decision 12, and so does sb-journal's `testing` feature) | 1.1.6 / 2026-10 | 320M | x/sys | proto-runner, sb-host |
| User lookup | `nix` (`user` only, no default features). *0.31.3 since 2026-11-18 (the maintainer), once exec decision 15 left portable-pty, which links 0.28, in test builds only. The binary has 0.31 alone; test builds also carry portable-pty's 0.28. 0.31.4 (2026-11-16) and 0.32.0 (2026-11-14) change nothing in `unistd::User`; 0.32 would be a new choice.* | 0.32.0 / 2026-11 (checked 2026-11-18; sb: 0.31.3) | 244M | os/user | sb-host (the systemd-coredump user's uid, `journal::coredump_uid`; the ownership user's uid and gid, `owner`; host spec, Tech Stack) |
| Directory walk (recursive ownership) | std's `read_dir` and `DirEntry::metadata` (on glibc a `statx` or `fstatat` relative to the open directory, std's source), in walkdir's order with its errors (host spec, assumption 3, amended 2026-11-20); `walkdir` 2.5 is its tests' reference | std | | filepath.WalkDir | sb-host (`owner`; host spec, decision 2) |
| systemd journal files (service logs) | sb's own reader, `sb-journal` (pread only, pure Rust; [ADR-013](../decisions/ADR-013-own-journal-reader.md)), on `siphasher` (siphash24), `lz4_flex` (`safe-decode`), `ruzstd`, `lzma-rust2` (`xz`, without `optimization`), `rustix` (inotify, safe opening) and `itertools` (the merge) | siphasher 1.0.4, lz4_flex 0.14.0, ruzstd 0.9.1, lzma-rust2 0.25.0, rustix 1.1.6, itertools 0.14.0 | — | cmd/logs.go's `journalctl -o json --cursor` polling | proto-journal ([findings](../prototypes/proto-journal.md)), the crate's container matrix on 22.04, 24.04 and 26.04 |
| Restore decrypt | `aes`, `cbc`, `pbkdf2`, `sha1`, `sha2` (RustCrypto) | 2026 | 48–332M | crypto/*, x/crypto/pbkdf2 | untested |
| Self-update | hand-rolled on `reqwest` + `sha2`, sends a `User-Agent` | — | — | selfupdate pkg (keeps digest check) | proto-musl (User-Agent) |
| Testing | `insta` + ratatui `TestBackend`, `assert_cmd`, `rexpect` (PTY smoke) | 2026 | 35M / 20M / 0.4M | — | proto-facts (recommendation) |
| Release build | an `ubuntu:22.04` build image (through `cross` 0.2.5 with a custom image, or `docker run`; Task 53 chooses) | — | — | goreleaser-style build | ADR-020; the glibc build in libsystemd-reader.md |

**Rejected, with reasons:**
- `serde_yaml`: archived and deprecated. `serde_yml`: archived.
  `serde_yaml_ng`/`serde_norway`: last release 2024. serde-saphyr also has no
  generic value type, which is why saphyr covers dynamic config.
- `tui-textarea` (rhysd): no release since 2024-10. `ratatui-textarea` is the
  maintained successor under the ratatui org.
- `termimad`: renders well inline, but it is a second rendering stack (its own
  view types and `unicode-width` 0.1 next to ratatui's 0.2). proto-markdown.
- rustls with `ring` instead of aws-lc-rs: no benefit, because ring compiles C
  too. proto-musl. *Measured again 2026-11-20 against aws-lc without
  CPU jitter: the same speed and 2.09 MB smaller, but no post-quantum
  key exchange, about 30 lines of code, a provider-install rule for
  every HTTP client, and recorded decisions reversed. Declined
  ([ADR-027](../decisions/ADR-027-aws-lc-without-cpu-jitter.md)).*
- Hand-written mouse hit-maps (sb-go's approach): layout rects plus
  `ListState::offset()` do the same in about a quarter of the code.
  proto-facts.
- Journal cursor polling (sb-go's approach): replaced by sb's own journal
  reader (`sb-journal`, ADR-013) for systemd units, and by bollard follow
  streams for containers. proto-logs first replaced it with a `journalctl
  -f` child; the host spec's decision 4 replaced that child: a host CLI
  whose JSON has quirks of its own (fields of 4096 bytes or more `null`
  without `--all`, byte-array lines) and whose `-f -n 0` loses writes made
  while it starts. proto-logs, proto-journal.
- `sdjournal` (0.1.22, run hands-on): skips `.journal~` files without an
  error, its follow can die on a rotation race, it can't page back from a
  cursor, its unit match isn't journalctl's `-u` rule, it carries a RustSec
  advisory through ruzstd 0.8, its bus factor is 1, and it adds about
  640 KB to the binary. proto-journal, ADR-013.
- netdata's `systemd-journal-sdk`: reads through an mmap window with a
  SIGBUS handler and links the C `zstd` crate, against the reader's
  pread-only, pure-Rust and `unsafe_code = "forbid"` constraints. Not run.
  ADR-013.
- The libsystemd `systemd` crate: couldn't link into the static musl
  binary, and systemd's musl support is "incomplete" (ADR-013). With
  glibc builds (ADR-020) it could link. It stays rejected for
  libsystemd-reader.md's reasons, which don't depend on musl (hardening
  plan decision 27).
- `cloudflare` crate: about 86K downloads and last release 2025-03. sb-go only
  calls it in one config validator, so a single `reqwest` call is smaller.
- `self_update`: active, but pulls in archive/extraction stacks we don't need.
- `inquire`/`cliclack`: viable, but `dialoguer` shares the console-rs stack
  with `indicatif`.
- `figlet-rs` 1.0.0, `rusty-figlet` 0.3.5 and `libcaca-rs` 0.1.0 for
  motd's banner (2026-12-02, ADR-035): 31, 1 and 25 of 40 fonts
  identical to toilet for `Saltbox`; figlet-rs's zip 0.6.6 fails
  cargo-deny (six RUSTSEC advisories); no crate reads boxes' designs.

## Modules

| Module id | Responsibility | Depends on | sb-go source |
|---|---|---|---|
| `cli-core` | clap tree, global flags, root relaunch, build info, signals/cancellation (an interrupted run dies of its signal, `$?` 130), error and exit-code policy | — | main.go, cmd/root.go, buildinfo, signals, layout |
| `exec` | Child processes: streamed and captured output; PTY execution with process-group kill on cancel; secrets out of logs, output and errors | cli-core, term-ui | executor |
| `term-ui` | Inline UI only: task runner (indicatif, finished steps printed as lines), tables, prompts with a non-interactive flag for each, one colour decision feeding anstream/tabled/indicatif; one shared sanitizer, `DisplayText`, for every line drawn from given text and every output and notice line logged (term-ui spec, "Escape handling") | cli-core | terminal |
| `host` | Ubuntu/arch/LXC/desktop checks, disk space, apt, systemd service list, logind's sessions (*added 2026-11-28, both over D-Bus*), file ownership; wraps `sb-journal` for the service logs, its blocking reads under tokio's `spawn_blocking` (host spec, decision 6); how many CPU-bound children run at once (host spec, decision 9; *amended 2026-11-22*) | exec, term-ui, journal | host |
| `journal` (`sb-journal`) | sb's own read-only systemd journal reader, pread only and pure Rust: a unit's newest entries, pages back and forward, following ([journal spec](journal.md); [ADR-013](../decisions/ADR-013-own-journal-reader.md)) | — (wrapped by host) | cmd/logs.go's `journalctl` polling |
| `repo` | Git operations on Saltbox/Sandbox checkouts, branch switching ([repo spec](repo.md)) | exec, host, term-ui. *Amended 2026-11-13 by the repo spec.* | git |
| `release` | GitHub release lookup (with User-Agent), version compare, self-update with digest verification ([release spec](release.md)) | cli-core, term-ui, exec. *Amended 2026-11-13 by the release spec.* | release, selfupdate |
| `python-env` | uv-managed Python, Ansible venv build/update, deadsnakes cleanup, saltbox.fact install ([python-env spec](python-env.md)). *Amended 2026-11-13 by the python-env spec.* | exec, term-ui, host, release | python |
| `ansible` | Playbook execution with tags, tag listing/cache, `install`/`list` ([ansible spec](ansible.md)) | exec, host, repo, term-ui, cli-core; deny.toml follows. *Amended 2026-11-13 by the ansible spec.* | ansible, cmd/install, cmd/list |
| `config` | Saltbox YAML: strict schema loading (drift fails loudly), position-carrying validation collecting all issues, `pattern` and `additionalProperties` support, `validate-config`; facts with a line-preserving writer (round-trip tests), locking and drift detection; Saltbox role resolution from each role's metadata for announcement conditions (announcement-conditions spec) | cli-core, term-ui (validate-config); exec, host, ansible, release from the facts half and `sb update` on (config spec) | saltbox, facts |
| `docker` | ps, the container list (kept live by the event stream) and log streams via bollard; start/stop/restart via the Saltbox Docker controller's HTTP API after a `systemctl` check (docker spec) | cli-core, term-ui; exec and an HTTP client from start/stop/restart on | cmd/docker* |
| `motd` | System facts (/proc, sysfs, syscalls), packages, logins, disks, services, containers and Traefik, plus media-server and downloader providers (thin reqwest clients), collected in parallel under the login's time budget ([motd spec](motd.md)). *Amended 2026-11-13 by the motd spec.* | cli-core, term-ui, exec, host, config, docker; toilet, boxes (*added 2026-12-02*, motd decision 30) | motd |
| `toilet` (`sb-toilet`) | sb's port of toilet 0.3 and the parts of libcaca 0.99.beta20 it draws with: toilet's command line, fonts read from the host, filters, terminal exports ([toilet spec](toilet.md); [ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)). *Added 2026-12-02 (the maintainer).* | — (used by motd alone) | motd/banner.go's `toilet` child |
| `boxes` (`sb-boxes`) | sb's port of boxes 2.3.2's drawing for `-a hc -p h<n>`: its config lookup, the whole config grammar, replace rules, generation ([boxes spec](boxes.md); ADR-035). *Added 2026-12-02 (the maintainer).* | — (used by motd alone) | motd/banner.go's `boxes` child |
| `tui` | ratatui screens: one shared streaming log viewer (docker and systemd) with an inline fallback; fact editor (modal editor, mouse); edit picker; announcements viewer (tui-markdown, announcement list, tui-scrollview). Mouse via recorded layout rects on all screens ([tui spec](tui.md)) | docker, host, config | cmd/logs, cmd/dockerLogs, cmd/edit, factui, saltbox/announcements |
| `ops` | Workflow commands: setup, update, branch, branch-sandbox, reinstall-*, update-venv, restore, diag, bench, gha ([ops spec](ops.md)) | all of the above as needed | remaining cmd/* |
| `completion` | Dynamic completion via `CompleteEnv` (one tag completer reading the tag cache); install writes the generated per-shell registration stub ([completion spec](completion.md)) | cli-core, exec, term-ui, ansible, config (the facts reader, for `sb fact get`'s completers); deny.toml's wrappers follow. *Amended 2026-11-13 and 2026-11-22 by the completion spec.* | completion, cmd/tag_completion |

Arrows point one way, with no cycles. `tui` sits above the data modules so that
logs, edit and facts can be built and tested without a terminal.

**Build order:**

1. `cli-core` → `term-ui` → `exec` (exec streams into term-ui's steps)
2. `host` → `repo`, `release`
3. `python-env`, `ansible`
4. `config`, `docker`
5. `motd`, `completion`; later `toilet` and `boxes`, then motd's banner
   on them (*added 2026-12-02*)
6. `tui`
7. `ops`

**First vertical slice (proves the stack end to end):**
`sb version`, `sb docker ps`, and `sb validate-config` on real Saltbox config,
built in that order: `cli-core` → `term-ui` → `docker` + `config`.

## Commands: sb-go's surface and sb-rust's coverage

Every command sb-go offers, read from its `cmd/` package (2026-11-13),
so the planning covers all of them. A row isn't a promise to port the
command as it is: each is decided when its module is specified. Some
may fold into others or go (for example, a solid saltbox-facts install
may make `reinstall-facts` unnecessary). Update a row when a command's
spec is approved or its build lands. "Hidden" means sb-go leaves it out
of `--help`.

| sb-go command | What it does in sb-go | Module | sb-rust | Planning note |
|---|---|---|---|---|
| `version` (`--json`) | Prints the CLI's version | cli-core | built | |
| `validate-config` | Validates Saltbox's config files against their schemas | config | built | `-v` dropped (config decision 1: the run log has the detail). *Amended 2026-11-18: `-v` is accepted, hidden, with a notice naming the run log (the maintainer; cli-core spec, "Command tree").* |
| `docker ps` | Lists containers with their port mappings | docker | built | |
| `docker start` | Starts Saltbox's containers through the Docker controller | docker | built | `-v` dropped (docker decision 6). *Amended 2026-11-18: `-v` is accepted, hidden, with a notice naming the run log (the maintainer; cli-core spec, "Command tree").* |
| `docker stop` (`--ignore`) | Stops them | docker | built | as above |
| `docker restart` (`--ignore`) | Restarts them | docker | built | as above |
| `docker logs` | Shows container logs | tui, docker | removed (the maintainer, 2026-11-18): `sb logs` shows the containers | one picker for docker and journal logs (journal spec decision 8; idea: [log-picker](../ideas/log-picker.md)); built as `sb logs` filtered to containers (M69, M70), then removed: `sb docker logs` is a parse error with a hint naming `sb logs` (tui spec decision 1). *Amended 2026-11-13 by the tui spec; 2026-11-18.* |
| `logs` | Shows logs of Saltbox's systemd services | tui, host, journal | built: services (module build M68), containers (M69), the unified picker's filters (M70) and the inline fallback (M72) | as above; sb-journal and sb-host's follow are built. *Amended 2026-11-13 by the tui spec.* |
| `fact` | Browses and edits saltbox facts interactively | tui | built (module build M54-M56: the page, changes and saving, the mouse and the menu); the manual two-emulator check waits for the maintainer | edits `<appdata>/saltbox/<role>.ini`, not `saltbox.fact`; the role lock only at Save (tui spec decision 38; idea: [fact-editor](../ideas/fact-editor.md)). New in sb: `fact get <app> [<instance>] <key>` prints one value and `fact list [<app> [<instance>]]` the names, `--json` on both, no locks, apps, instances and keys completed from the store (tui spec, difference 40, decisions 43 to 46). *Amended 2026-11-13 by the tui spec, 2026-11-22 (get and list).* |
| `edit <file>` | Opens one config file in an editor: `accounts`, `adv_settings`, `backup_config`, `hetzner_vlan`, `settings`, `inventory` | tui (edit picker) | built (module build M49, M50; the picker of bare `sb edit`, M53) | validates the file after the editor exits (tui spec). *Amended 2026-11-13 by the tui spec.* |
| `install [tags]` (`-v` to `-vvvv`, `-e`, `--skip-tags`, `--no-cache`) | Runs Saltbox, Sandbox or Saltbox-mod playbooks by tag | ansible | built (module build M31; the tag cache and validation, M32 and M33) | `-v` is counted and passed to `ansible-playbook` as `-v` to `-vvvv` (it stays here; elsewhere sb-go's `-v` is accepted with a notice and changes nothing, 2026-11-18); `-e` passes each value whole, so JSON reaches Ansible intact (open items below); the tag cache is shared with `list` and completion |
| `list [query]` (`--include-mod`) | Lists the available tags | ansible | built (module build M34) | |
| `update` (`--keep-branch`, `--reset-branch`, `--skip-self-update`, `--migrations`) | Updates Saltbox and Sandbox: git, venv, self-update, announcements | ops, repo, release | built (module build M84-M86; M87: the new announcements in tui's viewer on a terminal, and the completion refresh) | *Amended 2026-11-13 by the ops spec.* |
| `branch <name>` (required) | Switches the branch Saltbox uses | ops, repo | built (module build M79; the runtime and tags, M85) | *Amended 2026-11-13 by the ops spec.* |
| `branch-sandbox <name>` (required) | Switches the branch Sandbox uses | ops, repo | built (module build M5, on ops since M79; the runtime and tags, M85) | *Amended 2026-11-13 by the ops spec.* |
| `diag` | Runs the diagnostics role | ansible | built (module build M30) | *Amended 2026-11-13 by the ansible spec.* |
| `motd` (about 30 section and banner flags, `--share`, `--generate-config`) | Shows system, media-server and downloader status | motd | built: Distribution and Kernel, the selection, runner and layout (module build M36); the other sections, motd.yml and `--generate-config` (M37-M45); the banner (M46); `--share` (M47) | spec approved; `-v` dropped (motd decision 9). *Amended 2026-11-13 by the motd spec.* *Amended 2026-11-18: `-v` is accepted, hidden, with a notice naming the run log (the maintainer; cli-core spec, "Command tree").* |
| `reinstall-facts` | Reinstalls the saltbox.fact file | python-env | built (module build M19) | forced variants; the normal path heals itself (python-env decisions 1-3). *Amended 2026-11-13 by the python-env spec.* |
| `reinstall-python` | Reinstalls Saltbox's Python (uv) and the Ansible venv | python-env | built (module build M16) | forced variants; the normal path heals itself (python-env decisions 1-3). *Amended 2026-11-13 by the python-env spec.* |
| `reinstall-venv` | Reinstalls the Ansible venv | python-env | built (module build M16) | forced variants; the normal path heals itself (python-env decisions 1-3). *Amended 2026-11-13 by the python-env spec.* |
| `bench` | Runs the bundled bench.sh benchmark | ops | built (module build M77: system and disk; M78: the network rows and Speedtest) | rewritten in Rust (ops spec decision 11): sysinfo, an in-process disk test, the pinned Ookla Speedtest; no vendored script. *Amended 2026-11-13 by the ops spec.* |
| `completion install [bash\|zsh\|fish]`, `completion <shell>` (hidden) | Installs the shell completion registration | completion | built (module build M58; with sb-go's migration and cleanup, M59) | dynamic completion through `CompleteEnv` (proto-complete); unpaused by the maintainer, 2026-11-17, who tests sb's real completion once the CLI is complete. *Amended 2026-11-13 by the completion spec.* |
| `completion generate <shell>` | Writes a completion script to stdout | completion | built (module build M57; Tab completion with it) | as above. *Amended 2026-11-13 by the completion spec.* |
| `setup` (hidden; `--branch`, `--force`, `--keep-branch`, `--reset-branch`, `-v` hidden and ignored) | Installs Saltbox and its dependencies | ops | built (module build M82; M87: the completion refresh) | the first command on a new host. *Amended 2026-11-13 by the ops spec.* |
| `update-venv` (hidden) | Updates the Ansible venv and saltbox.fact | python-env | built (module build M14-M20: a healthy venv kept, the rebuild, uv's install, the fact and deadsnakes) | forced variants; the normal path heals itself (python-env decisions 1-3). *Amended 2026-11-13 by the python-env spec.* |
| `self-update` (hidden; `--yes`, `--channel beta\|release`, and `--force-update` in builds with self-update disabled, raw builds included) | Updates the CLI itself, on the channel baked in at build time (`SB_CHANNEL`) | release | built | sends a User-Agent; keeps the digest check (stack table). *Amended 2026-11-13 by the release spec; channels 2026-11-18.* |
| `announcements` (no flags) | Shows Saltbox's and Sandbox's announcements, each labelled with its repository | ops, tui | built (module build M74: the inline form, then tui's viewer on a terminal, M87's viewer half) | reads Saltbox's and Sandbox's announcements, every one that applies: tui's viewer on a terminal, inline otherwise; "new" and migrations stay with update (ops spec, decisions 27 and 30, difference 45). *Amended 2026-11-13 by the ops spec, 2026-11-15, 2026-11-17 (no flags, both repositories, labelled).* |
| `restore` (hidden) | Fetches and decrypts a user's backed-up files | ops | built (module build M75, M76) | RustCrypto stack (stack table); --user and --password-file, no -v (ops spec; accepted with a notice since 2026-11-18, as on the other 13 commands sb-go gave it). On a terminal tui's restore screen: the form, the live list, the file view (ops decision 32). *Amended 2026-11-17.* |
| `gha` (hidden) | Installs the dependencies Saltbox's GitHub Actions jobs need | ops | built (module build M81) | CI-only |

29 rows: every command sb-go registers, with `docker` and `completion`
listed by their subcommands. On 2026-11-18 (Checkpoint Z), all 29 are
built; later that day the maintainer removed `docker logs`, whose
containers `sb logs` shows, so sb has 28 of them.

## Upstream note (for the maintainer to raise; no consumer changes here)

proto-yaml found that `motd.schema.yml` uses `pattern` (regex) and
`additionalProperties` rules that sb-go's schema struct doesn't define, so
sb-go has never enforced them. sb-rust will.

## When the binary is complete (maintainer's request, 2026-11-04)

To discuss with the maintainer once every module is done, not before:

- **Who owns the config schemas.** Today Saltbox ships them in `schema/`
  and sb reads them at run time, strictly (config spec, assumption 2 and
  decision 5, whose answer to drift is that sb updates itself). The
  alternative is a schema version file in Saltbox, with the rules owned
  by the binary. A design review during the config module (plan Task 13)
  favoured today's setup: Saltbox edits its schemas on its own, mostly
  data-only and together with the matching role change, and a version
  file would make each edit an sb release too. sb would also have to
  embed every past schema version, and sb-go reads `schema/` until it is
  retired. It found one failure today's setup has, a rule key added
  after a user's sb was built breaking that sb's strict load (as
  `validate_when_true` would have when Saltbox added it in February 2026;
  sb-go supported it the same day), and two cheaper fixes for it: a
  `schema_version` key inside the schema files, or a scheduled sb-side
  check that loads upstream's schemas strictly.
  *Decided 2026-11-18 (the maintainer, at Checkpoint Z):* today's setup
  stays, Saltbox's `schema/` read strictly at run time. If the schema
  files need improving, or moving away from YAML for a good reason, sb
  may redesign them to fit, but Saltbox then carries both forms until
  sb-go is retired.
- **The ratchet rows** (maintainer, 2026-11-13; decided 2026-11-18,
  [ADR-025](../decisions/ADR-025-ratchet-enforced.md)). Re-measured with
  every command in place, they are now enforced by `check.sh full` at the
  finished tree's figures: line coverage over `crates/` at least 98.40%
  and function coverage at least 97.66%, each with 0.5 points of
  tolerance (both 97.18% since 2026-12-18, counted without the unit
  tests, [ADR-044](../decisions/ADR-044-unit-tests-in-their-own-files.md)),
  and the production binary at most 21,693,856 bytes, with 5%
  (lowered to 21,031,072 bytes on 2026-11-20, ADR-025's amendment).
  The `sb --help` row is gone; the 10 ms budget and the size ceiling
  stay. Last measured on the
  finished tree, main at c5b79ca (2026-11-18, every module task merged,
  glibc build), the way the gate and ADR-014 measure: coverage 98.40% of
  lines (78,292 of 79,565) and 97.66% of functions (9,580 of 9,810) over
  `crates/`, production binary 21,693,856 bytes, `sb --help` median
  3.90 ms and `sb version` 4.19 ms. Timed side by side on one host and
  load, c5b79ca's release build starts in 3.93 ms (`--help`) and 4.17 ms
  (`version`) against 90e9d4f's 3.70 ms and 4.04 ms. Measured before on
  main at 90e9d4f (2026-11-17): 98.51% of lines, 97.67% of functions,
  20,307,264 bytes, `sb --help` 3.99 ms; and at the hardening plan's
  Checkpoint B (2026-11-13, 964f963): 98.63% of lines, 98.119% of
  functions, 11,843,920 bytes, `sb --help` 2.30 ms. The rows' own
  figures came from older hardware.
- **Release channels and the repository** (decided 2026-11-18, [release
  spec](release.md), "Release channels"). Releases come from
  saltyorg/sb-rust from 1.0.0, with `1.0.0-rc.N` prereleases for
  testing (release spec, decision 14).
  - sb's self-update and the install script fetch from sb-rust. sb-go
    gets a final release whose self-update fetches sb-rust's newest
    release, once sb-rust is declared production-ready: sb-go's change.
  - CI (GitHub Actions in saltyorg/sb-rust) runs `check.sh task` on
    every push and pull request on 22.04, 24.04 and 26.04. A release
    tag runs `check.sh full` and the by-hand container suites, then
    builds and publishes.
  - The channel is baked in at build time (`SB_CHANNEL`: `release`,
    `beta` or `none`), with `--channel` to switch once.
  - amd64 and arm64 binaries are published, each as a plain and a
    `_beta` asset. The arm64 ones are there for when Saltbox supports
    arm64: until then the install script and Saltbox are x86_64 only.
  - `version` and `self-update` run on an unsupported Ubuntu release,
    with a warning.
  - The CI and release workflows are in `.github/workflows/`; a
    release tag is pushed by the maintainer.
- **musl or glibc** (maintainer, 2026-11-13). glibc and musl builds of
  the feature-complete CLI are measured side by side on one host
  (startup, peak memory, the commands' own run times), and the
  maintainer decides whether the difference matters. The figures so far
  are in [ADR-020](../decisions/ADR-020-glibc-builds-on-the-oldest-release.md)'s
  Consequences; a move back to musl supersedes that ADR. **Settled
  (maintainer, 2026-11-17, ahead of Checkpoint Z): glibc with its own
  malloc.** Measured on 90e9d4f, six production builds (glibc and
  static musl, each with its own malloc, mimalloc and jemalloc): glibc
  with its own malloc is the smallest (20.3 MB) and ties for fastest
  with musl and jemalloc on startup (`sb --help` 2.78 against 2.54 ms)
  and on `list`, `motd`, `docker ps` and `validate-config`, at 1 to
  2 MiB more peak memory than musl. Plain musl's malloc costs up to
  12 ms on `motd`; mimalloc 6 to 10 MiB of memory. The method and the
  figures are in ADR-020's "Confirmed" note.
  - **Memory allocators too** (maintainer, 2026-11-16). Each libc build
    is measured with its own malloc and with the widely used Rust global
    allocators (for example mimalloc and jemalloc, through
    `#[global_allocator]`), on the same figures. musl's own malloc is
    the one most often replaced, so a musl build with another allocator
    may land somewhere else than plain musl does. The pair the
    maintainer picks, and its effect on size and startup, goes in the
    ADR that records the choice. **Settled (maintainer, 2026-11-17):
    the libc's own malloc, with glibc; neither mimalloc nor jemalloc
    beats it there** (ADR-020, "Confirmed").
- **A performance pass** (maintainer, 2026-11-16), once the libc and
  allocator choice is settled, so it profiles the build that ships. Each
  command's hot paths are measured and profiled (CPU time, allocations,
  syscalls and I/O, startup) to find where sb's own code could be faster
  or lighter, then changed only where a measurement shows a gain and
  correctness holds: every test, the mutation score and the specs'
  behaviour stay as they are, and each change carries its before and
  after figures. What it finds can also set tighter ratchet rows.
  - **No size reduction that costs any performance, "not even a hint"**
    (the maintainer, 2026-11-18). aws-lc's small build and dropping
    Oniguruma are out. Duplicate code is folded only with zero runtime
    cost, shown by the commands' instruction counts.
  - **Declined after measuring** (2026-11-18):
    - Overlapping Sandbox's fetch in `sb update`: about 0.4 to 0.6 s
      saved per update, but it needs changes in three crates and loses
      the fetch's live progress. *Superseded 2026-11-22 by the
      maintainer (ops decision 46): both git phases run at once, as
      concurrent steps, so the progress stays visible.*
    - Parsing the schemas in parallel: six threads took 0.84 ms off the
      wall time and added 2.6 ms of CPU time (+35%); one thread for
      motd's schema alone took 1.2 ms off and added 8% CPU. Both are a
      CPU regression.
  - **Fixed patterns matched by hand** (2026-11-20, a "Library first"
    divergence with its measurement). regex compiles a pattern on its
    first use in each run, and sb runs once per command, so a fixed
    pattern costs its compile every time. Seven of them are matched by
    hand, each tested against regex's own match on every short text of
    the characters that matter: motd's ` N-Core` tail and digit runs
    (1.2 M instructions at each login), and validate-config's email,
    hostname, URL, `yamlStyleFloat` and `[n]` item (1.9 M, 8% of
    validate-config). regex-lite wasn't taken: a crate new to the tree
    for a few lines each. Patterns a schema or the redaction gives
    stay with regex. An eighth since 2026-12-02: the name sb runs under
    (`^[A-Za-z0-9][A-Za-z0-9._-]*$`, completion's `is_name`), checked in
    every command and every Tab (0.36 M instructions, 5% of `sb
    version`). A ninth since 2026-12-11: Docker's container names
    (`^[A-Za-z0-9][A-Za-z0-9_.-]+$`, sb-config's `is_docker_name`), for
    the instance names users set and the role metadata's own, read in
    every run that resolves roles.
  - **Size: the build profile stays as it is** (maintainer, 2026-11-17).
    The production binary of 90e9d4f is 20,303,872 bytes (11,843,920 on
    964f963). The growth is the features added since, spread over the
    new crates and their use of std, tokio and serde; no single crate
    accounts for it. Three changes were measured in scratch builds,
    with the four offline commands' and a scripted `sb logs` session's
    user-space instructions (`perf stat`):

    | change | size | instructions |
    |---|---:|---|
    | `opt-level = "s"` | 13,685,408 (−32.6%) | +7 to +13% |
    | `panic = "abort"` | 18,279,584 (−10.0%) | −0.1 to −3.4% |
    | no syntax highlighting (tui-markdown without its default feature) | 19,240,408 (−5.2%) | unchanged |

    Kept: opt-level 3 (speed), panic unwinding (motd's sections and the
    runner's steps report a panic and go on; an abort would end the
    run), and syntax highlighting (CONSTRAINTS.md exception E1).
  - **Duplicate generic code folded and routed** (maintainer,
    2026-11-18: no size change may cost any performance). lld's
    identical code folding for the sb binary, and one crate compiling
    psl's lookup, the Markdown rendering and Docker's container listing,
    took 1,071,392 bytes (4.9%) off the production binary at f726634,
    with the commands' instruction counts unchanged (ADR-026). Every
    bollard call went behind sb-docker on 2026-11-20 (ADR-026's
    amendment): another 681,280 bytes, with no command's instruction
    count higher. Boxing `Systemd::services` (78 kB) and `Cmd::capture`
    (16 kB) raised motd's and update's counts, so both stay as they are.
  - **Kept** (the performance pass, 2026-12-02):
    - **sb stays a position-independent executable**
      ([ADR-033](../decisions/ADR-033-sb-stays-pie.md)): a non-PIE build
      started the short commands 12 to 18% faster but drops ASLR for sb's
      own code and data, in a root process handling secrets (declined,
      the maintainer, 2026-12-02).
    - **Docker's poll cap stays 5 s** (decided 2026-11-20; docker spec,
      "Wait"): a job's end is to be seen sooner through the event stream
      of the controller's Rust rewrite, sdc-rust (not yet released),
      which sb follows when it targets sdc-rust, not by polling more
      often.
  - **Declined after measuring** (2026-12-20), on invented data:
    - motd's slow sections started before its quick ones: 0.005 ms, within
      noise. Nearly all the delay was the `/proc` listing, which moved to
      the blocking pool instead.
    - A mountinfo parser of sb's own in place of procfs's: 1.4 M
      instructions at 60 containers, and no shorter login. Leaving out the
      super options, which nothing reads, saves most of it in one line.
    - A second XML-RPC reader that only counts rTorrent's torrents: 6 ms of
      124 ms at 10,000 torrents, most of which is rTorrent's own work.
    - reqwest's `gzip` and `http2`: the apps motd asks are on the same
      host, and the release proxy doesn't compress. HTTP/2 adds 0.8 MB, and
      with gzip a body cap would count decompressed bytes.
    - The signal thread left out for `sb version`: 0.3 ms, for a second way
      a run can end.
    - Only the shown page's help rendered for `sb <command> --help`:
      0.2 ms, and it needs a guard for a flag before the command.
    - Docker's log lines borrowed in the whole-log search: within noise.
    - `sb update`'s reads of a checkout run at once: 20 to 30 ms of 1.2 s.
    - `saltbox_mod` listed beside the other two in `sb list -m`: at most
      one listing, and only when a tag cache is rebuilt in the same run.
    - The inventory and role metadata read while validate-config waits for
      the network: about 12 ms of 220 ms, and the role warnings would have
      to be held back to keep their place in the run log.
- **A phase exploring alternative output designs** (maintainer,
  2026-11-14). The maintainer's design canvas "sb list: refined columns"
  (https://claude.ai/artifact/FLU6EQNhqSh2BHD9NkeHv2) is the starting point, one of the designs to weigh, not a spec. It
  proposes, for `sb list`: bold, coloured headings with tag counts; a
  rule under each heading; "install as sandbox-<tag>"; uniform
  column-major columns (the longest tag plus a gap); and a footer hint.
  The maintainer's notes on it:
  - keep a bit of colour;
  - align the columns across the Saltbox and Sandbox sections, so they
    are easier on the eyes;
  - fix what the canvas gets wrong: no blank line at the top, and the
    cache state shown as a right-aligned "cached" or "rebuilt, repo
    changed" is not how it should look.
  The phase explores alternatives for sb's outputs, this one included,
  once the commands exist; until then the approved looks stand.
  `sb list`'s design was taken forward on 2026-11-16, at the
  maintainer's request: the ansible spec's `sb list` and its decision
  19 have the layout and the maintainer's changes to the canvas.
  `sb motd`'s colours may be revisited in this phase (the maintainer,
  2026-11-17, at Checkpoint M's look: the functionality is approved,
  the colours might change later); its slot tables change them without
  touching the sections' code. They were revisited on 2026-11-19: the
  defaults are the "GitHub Dark Colorblind" palette (motd spec,
  decision 5).
- **Tests on a real machine** (maintainer, 2026-11-13). Every test of
  sb's host-changing commands uses stand-ins (apt-get, ansible-playbook,
  systemctl on `PATH`, a fake GitHub and Engine API), and the by-hand
  containers have no systemd and no Docker daemon. Disposable Ubuntu
  VMs of each supported release (cloud image and cloud-init under
  QEMU/KVM) would run `sb install`, `sb update`, self-update and the
  service and container commands for real, as root. Ideas from
  bootvine's NixOS VM tests: the machine holds at fixed points on a
  marker file, and the check reads the screen as text and waits on an
  event instead of sleeping. Costs: a harness of our own, KVM, heavy CPU
  within the host's cap, slow runs, and CI not yet authorised.

- **Left for later: upstream issues to watch** (2026-11-20).
  - aws-lc#3818 (https://github.com/aws/aws-lc/issues/3818, reported
    against aws-lc-sys 0.46.0, open): a thread whose first `RAND_bytes`
    call comes after process-exit clean-up has begun aborts the
    process. It could reach sb only if a thread made its first TLS
    call while sb exits; whether any sb path can is not checked. Check
    the issue on each aws-lc-sys update. The code is the same with or
    without CPU jitter
    ([docs/platform-notes/aws-lc-entropy.md](../platform-notes/aws-lc-entropy.md)).

- **Left for later: packed relocations** (the maintainer,
  2026-12-02; [ADR-033](../decisions/ADR-033-sb-stays-pie.md)). Packed
  relative relocations (DT_RELR, the linker's `-z pack-relative-relocs`)
  would take part of a non-PIE build's startup gain while keeping PIE,
  but the loader needs glibc 2.36, and the oldest supported release,
  22.04, has 2.35. Revisit when 22.04 is retired, which the maintainer
  expects soon: measure the startup gain on the releases then supported
  before taking it.

- **Left for later: wtmpdb for Last login** (the maintainer,
  2026-11-28). sb motd reads wtmp for the login and the journal for a
  26.04 login's end (motd spec, "Last login, from wtmp"); wtmpdb isn't
  read and isn't installed (docs/platform-notes/motd-sources.md,
  "wtmpdb on 26.04"). Look again:
  - if Ubuntu builds openssh with wtmpdb support (an update for 26.04,
    or 28.04): wtmpdb would then hold terminal logins only, with their
    logouts and real terminals, and could replace the journal's end
    time;
  - if wtmpdb enters main, or a default install brings it.

## Open items carried into module specs

- **`install`'s Ansible pass-through** (maintainer, 2026-11-13; for the
  ansible module spec). Both are requirements, with tests in the spec:
  - **Verbosity:** `-v` is a counted flag (`-v`, `-vv`, `-vvv`, `-vvvv`,
    and `-v -v`), passed to every `ansible-playbook` run as one `-v...`
    argument of the same count. sb-go does this with cobra's `CountVarP`
    (cmd/install.go); clap's `ArgAction::Count` is the equivalent. sb-go
    also turns on its own debug lines with it. Whether sb's does too, or
    leaves that to the run log, is for the spec.
  - **`-e` / `--extra-vars` keeps every value whole.** Each `-e` value
    reaches Ansible as one `--extra-vars` argument, exactly as given:
    JSON with commas (`-e '{"a": 1, "b": [2, 3]}'`), `key=value` pairs,
    and `@file`. Values are never split on commas, joined, or passed
    through a shell. Early sb-go split them on commas, which broke JSON
    with more than one key. It used cobra's `StringSlice`, and sb-go
    bc1be03 (issue #11, 2025-05-31) moved it to `StringArray`. In clap:
    `ArgAction::Append` with no `value_delimiter`, plus
    `allow_hyphen_values` so a value may start with `-`. Each value goes
    to the child as one argv element, `--extra-vars=<value>` (exec's
    argument list, no shell). Not the two elements `--extra-vars <value>`
    that sb-go sends: Ansible's argparse refuses a following element
    that starts with `-` (checked by the ansible research, 2026-11-13).
    The spec's tests cover multi-key JSON, nested quotes, unicode, a
    value starting with `-`, and several `-e`s in order.
- **Manual real-terminal check** (two emulators): mouse use and Shift-drag
  native selection in the fact editor.
- **Logging (decision 11):** the logging spec (format, location,
  retention, secret filtering) and a logging dimension in `CONSTRAINTS.md`
  when it is created. The runner already logs every run and its step
  output (proto-runner).
- **Theme configuration:** the real CLI should let users choose or override
  the colour theme in its config (maintainer review of proto-inline,
  2026-10-29). Every screen already takes its colours from one role-named
  palette (proto-theme), so a theme is a set of values for those roles.
  The config format and where it lives go in the cli-core spec, alongside
  the colour fallback (decision 10).
- **Install script:** moves into this repository (ops spec, "The
  install script"), starting from sb-go's `install.sh` plus `-b`. The
  served installer (`sb_install.sh` in saltyorg/sb, behind
  install.saltbox.dev) no longer captures `sb setup`'s output (checked
  2026-11-13); it passes `-v` and `-b`, so `sb setup` accepts `-v`
  hidden and ignored until the served script is replaced. Publishing
  the new script is a separate, explicitly authorised step. *Amended
  2026-11-13 by the ops spec.*
- **Shell completion:** proto-complete's look and feel is not yet reviewed
  by the maintainer; review it before the `completion` module spec. fish
  registration is generated but untested. Completion runs without sudo
  (cli-core spec), so the tag cache stays readable by any user: `ansible`
  writes it 0644, set explicitly.
- **Runner:** nested subtasks (`insert_after`) and forwarding terminal resize
  to the PTY haven't been prototyped. Evaluate a terminal-emulator crate
  (`vt100`, or termwiz's escape parser) for the output tail instead of the
  custom line splitter.
- **The screens' event loop:** it leaves ratatui's async recipe
  (https://ratatui.rs/recipes/apps/terminal-and-event-handler/) in its
  timers: no 60/s render interval and 4/s tick for every screen, a frame
  timer armed only while a frame is pending and a tick only for a screen
  that asks (perf round 3; the maintainer, 2026-11-21; tui spec, "The
  event loop"). Revisit if the recipe's own timers change.
- **The screens' exit drain:** sb reads the terminal itself for the
  answer to a status query once crossterm's `EventStream` is gone, a
  departure from crossterm 0.29, which parses such an answer into an
  internal event no public call shows and waits a fixed 2 s for its own
  (https://docs.rs/crossterm/0.29.0/crossterm/event/index.html; tui spec,
  "Leaving the screen"; the maintainer, 2026-11-21, a 1 s cap on the
  wait for the answer). Revisit if
  crossterm exposes the answer.
- **Edit picker:** closed by the editors' picker slice (tui spec). It
  reuses the proto-facts and proto-logs patterns (list picker, then
  `$EDITOR`). *Amended 2026-11-13 by the tui spec.*
- **Release tooling:** evaluate cross from git main or `cargo-zigbuild` when CI
  is set up, to drop the old 0.2.5 images and the per-target target-dir
  workaround.
- **Announcements and unmaintained crates:** `tui-markdown`'s default
  `highlight-code` feature pulls in `syntect`, which brings `bincode` and
  `yaml-rust`, both flagged unmaintained by RustSec (cargo-deny,
  2026-10-30). The maintainer kept YAML highlighting: CONSTRAINTS.md
  exception E1, expiring 2027-01-28. Without it, `default-features =
  false` drops syntect (checked in proto-markdown: tests pass, advisories
  clean).
- **Plain/JSON output** for scripted commands (`docker ps` and others): decide
  per command. *Decided 2026-11-30 (the maintainer):* one `--json`
  convention for every command that has it, an object with `"schema":
  1` (cli-core spec, `--json`), and no `--plain` mode.
