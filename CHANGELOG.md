# Changelog

All notable changes to sb are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and sb uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Prereleases
are tagged `X.Y.Z-rc.N`.

## [Unreleased]

### Changed

- **The install script logs its details to `/var/log/sb/sb.log`** (with
  a run id and a `details:` pointer on failure, matching `sb`) instead
  of gating them behind `-v`/`--verbose`. `-v` and `--verbose` are
  still accepted with a notice pointing to the run log and are omitted
  from usage.

### Fixed

- **The install script no longer requires `file(1)`.** Minimal Ubuntu
  24.04 and 26.04 cloud images omit `file`, causing fresh installs to
  fail before `sb setup` runs (which installs `file` itself). The
  installer now checks the downloaded binary's 64-bit x86-64 ELF header
  directly with `python3`.

## [1.0.1] - 2026-12-22

### Changed

- **validate-config points at a block scalar's `|` or `>`** when it
  reports an issue with that value, as Ansible's YAML parser does. It
  pointed at the value's first line.
- **The install script needs python3 and sha256sum,** which every
  supported Ubuntu server release has. It checks the download's SHA-256
  against the release's digest before running it, and refuses a release
  without one. `--repair` refuses a release older than the installed sb,
  except going from a prerelease to the release channel.
- **`SB_RESTORE_URL` takes plain `http://` only for a loopback host**
  (`localhost`, 127.0.0.0/8 or `::1`), which sb reaches directly, never
  through a proxy; any other host needs `https://`.
- **`sb completion install` keeps a completion file it won't read** (a
  link, something that isn't a regular file, or a file over 1 MiB) with
  a `Preserved …; not read: …` line, instead of reading it whole.
- **`sb restore` refuses a Saltbox root that is a symbolic link,** and
  writes each restored file relative to the opened root, so a link can't
  redirect them.
- **Less waiting:** `sb update` sets file ownership on four threads,
  `sb logs` opens and searches sooner, Tab after `sb install` no longer
  reads the inventory for a tag that can't be Sandbox's, and
  `sb validate-config` no longer parses each file's YAML twice.
- **sb installs uv 0.14.0,** up from 0.13.15. uv's download cache is
  kept. This uv no longer reads `UV_NATIVE_TLS`: to have it trust the
  host's certificates, set `UV_TLS_CA_STORE=system` or
  `UV_SYSTEM_CERTS=1`, which sb passes on to it.
- **`sb bench` runs Ookla's Speedtest 1.3.0,** up from 1.2.0. Ookla
  lists fixes for tests that failed where DNS doesn't answer IPv6
  queries, and for HTTPS connections that failed on some Linux devices.
- **`sb bench` says `Rate limit`** for a speed test that Ookla refuses
  because too many ran from the same address, instead of `Test failed`.
- **`sb setup` and `sb gha` install git, curl and the repository tools in
  one apt run,** under one progress line.
- **A malformed field that sb doesn't read in a container's Docker details
  no longer fails that container** in `sb docker ps`, `sb logs` and the
  login message, when Docker is on its Unix socket. Malformed ports or
  labels in Docker's container list no longer cost the login message the
  whole list.

### Fixed

- **`sb logs`' follow no longer misses a journal file's entries** when
  journald rotates a file while the follow lists the journal directory.
  The renamed file then opened after its successor, and its entries were
  taken for copies of entries already shown.
- **The login message's Disk Usage leaves out snaps** and any other
  squashfs image. Each is a read-only image with no free space, so it
  always showed 100% used with a red bar.
- **`sb bench`'s Montreal test uses Beanfield's server.** Ookla removed
  the one it used, so its row said `Server gone`.
- **Ctrl-C early in `sb update`** no longer leaves `'master' is not a
  valid branch name` in the run log.
- `sb setup` clones Saltbox from `https://github.com/saltyorg/Saltbox.git`,
  the repository's own name. GitHub redirected the lowercase name, so
  existing checkouts keep working unchanged.
- **The restore form takes a paste.** A user name or password pasted
  into `sb restore`'s form, from a password manager for one, left the
  field empty.
- **`sb docker ps` shows Podman's `stopped` containers** the way it
  shows `exited` ones. Under Podman, one stopped container failed the
  whole list.
- **Ctrl-C and SIGTERM end `sb logs` piped to a reader that stopped
  reading,** such as a paused `less`. sb waited until the reader read
  again or a second Ctrl-C forced it out.
- **A colour left on in a step's output stays on the step's lines.** A
  line of a step's output or a notice that set a colour without
  resetting it could colour the rows after it and, at the end, the
  shell's prompt. A child's coloured block over several lines still
  shows its colour on each of them.
- **`sb restore` shows a failed file's reason as plain text.** An escape
  sequence in it showed its payload or parameters as text, and its lines
  ran together.
- **`sb motd --share`** masks a host name in an error's URL
  (`https://[HOST]/v1`) and an e-mail domain (`admin@[HOST]`), which
  stayed shown.
- **Docker's container list** (`sb docker ps`, motd's Docker and Traefik
  lines, the log picker) ends at the request timeout when the daemon
  stalls part way through its answer, and refuses a list larger than
  64 MiB instead of reading it without a limit.
- **`sb install`** passes a tag starting with `-` to Ansible as a tag:
  the tags go as one `--tags=<tags>` argument, which the `Executing
  Ansible playbook with command:` line shows. `sb setup`'s clone, and
  its `git remote add` over an existing folder, put `--` before the
  repository's URL.
- **`sb update`, `sb update-venv` and the reinstall commands** fail the
  build when `/srv/ansible/releases` or `/srv/python/releases` is a link,
  instead of making the new release wherever it points; a release
  replaced while uv works in it fails the build too.
- **The Ansible command wrappers** in `/usr/local/bin` are written only
  for the virtual environment's own commands (`ansible*`, `certbot`,
  `apprise`) with plain names; another `ansible*` program is skipped
  with a notice, and a manifest naming any other program is rebuilt.
- **`sb update`, `sb update-venv` and the reinstall commands** rebuild
  an Ansible virtual environment moved out of `/srv/ansible/releases`, or
  whose manifest names a Python outside `/srv/python/releases`, instead
  of failing at the cleanup; that Python is no longer run or reused. A
  `/srv` that is a link to another disk no longer fails that cleanup.
- **`sb setup` and `sb gha`** refuse a default config file
  (`defaults/*.default`) that is a link or not a regular file instead of
  copying what it points at; they and `sb update` work on the Saltbox
  folder through one handle from listing to securing, so a link swapped
  in meanwhile isn't followed. A Saltbox folder that is itself a link
  is refused by `sb setup` and `sb update` (`sb gha` follows it); a
  default with other hard links is refused, and a config file with
  other hard links keeps its mode, with a warning.
- **The run log** in `/var/log/sb` is opened without following a link
  at `sb.log` or another user's link at the folder, and an `sb.log` that
  is another user's file or has a second name (a hard link) is not
  written to: each is refused with a warning, and the run goes on
  without a log. A folder root made a link to another disk still works.
- **git commands sb runs** (the Saltbox and Sandbox updates, the
  checkout's commit in the Ansible environment's manifest) no longer
  take an inherited `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, object
  directory or `GIT_TRACE*` setting, which could point them at another
  repository or add lines to their output.
- **The Ansible environment's pin files** (`.python-version`,
  `.uv-version`) and its manifest are read only as plain files of at
  most 1 MiB: a link, a FIFO or a device there is an error instead of
  being read until it ends. The requirements lock beside them is hashed
  only as a plain file too: a link, a FIFO or a device there is an
  error instead of hanging `sb update`.
- **Ctrl-C while `sb update` checks the installed saltbox.fact's
  version** ends the run as interrupted, where it first warned that the
  fact couldn't be run and started an update step.
- **`sb logs`' follow** reads a journal file's new entries 512 at a
  time and keeps its place when a burst fills a poll, where it read the
  whole backlog's list at once and, after a full poll, walked the list
  from its start again: a large burst slowed each poll down.
- **`sb motd --title`** draws a title that starts with `-` as written
  (`--- Saltbox ---`, `-h`), where it was read as one of toilet's
  options and printed toilet's help or the fallback banner.
- **`sb motd`'s queue lines** (Sonarr, Radarr, Lidarr, Readarr) cut a
  line past 2,000 characters by the text it shows, then colour its
  counts: the cut could fall inside a colour code, which broke the line
  or carried its colour into the lines after it.
- **`sb logs` follows a container with a TTY** through a line that
  never ends, such as a `\r` progress bar: it shows the line 16 KiB at a
  time, as Docker stores it, where it showed nothing until a newline
  came and kept the whole line in memory meanwhile.
- **A log search that stops at 10,000 matches** still shows the notice
  for entries it couldn't read on the way, as a search that reaches the
  log's end does.
- **A second Ctrl-C** ends the programs sb started, in every command
  (Ansible and an editor still take Ctrl-C themselves). `sb setup`,
  `sb branch`, `sb motd`, `sb bench` and the Ansible environment's
  commands could leave one that ignored the first Ctrl-C running (git,
  apt, uv). In `sb bench` it also removes the speed test's temporary
  `/tmp/sb-bench-*` directory, which was left behind.
- **`sb setup` and `sb gha` generate the en_US.UTF-8 locale only when it's
  missing.** They looked for it under a name `locale -a` doesn't print,
  and generated it again on every run.
- **The install script names why it couldn't get the latest release:**
  curl's or wget's error for the proxy and for GitHub,
  where it only said both failed. With `-v` it also shows the proxy's
  error when GitHub then answers.

## [1.0.0] - 2026-12-15

The first release of sb in Rust. It replaces [sb-go](https://github.com/saltyorg/sb-go)
with the same commands. [MIGRATING.md](MIGRATING.md) lists the changes
you could trip over.

### Added

- **Release channels:** `release` follows stable releases, and `beta`
  follows prereleases too. `sb self-update --channel` switches once, and
  `install.sh --beta` installs beta.
- **arm64 builds** of sb, published for when Saltbox supports arm64. The
  install script and Saltbox stay x86_64 only until then; a hand-installed
  arm64 sb updates itself on its channel.
- **A run log,** `/var/log/sb/sb.log`, for every root run, with a run id in
  each record and a pointer to it when a command fails (not under a
  failed playbook, whose own output on the screen says why).
- **A new log viewer** for `sb logs`: one live picker for services and
  containers, search across the whole log, wrap and mouse support. A log's text comes from `journalctl -u` or `docker
  logs`, as Saltbox's docs use. Piped, `sb logs | head` ends when head
  does, even on a quiet log, as `journalctl -f` does.
- **`sb fact`'s editor**, a settings page with search and a changes
  panel. To get a value out, select it with Shift-drag or use `sb fact
  get`.
- **`sb fact get <app> <instance> <key>`** prints one fact's value alone
  on stdout, so `TOKEN=$(sb fact get plex plex token)` works, and
  **`sb fact list`** lists the apps, instances and keys (never values).
  `--json` on both. They work while `sb fact` is open, and Tab completes
  the names. sb-go's `sb fact` took no arguments.
- **`sb edit` validates the file you edited** and offers to edit it again.
- **validate-config reports outdated variables in localhost.yml** that
  Saltbox's and Sandbox's role metadata names: a renamed variable is an error naming
  its new name, so the update that brings a rename stops until it is
  fixed. An instance's `_paths_folder` key, which Ansible ignores, is a
  warning naming the location key that moves the instance.
- **validate-config checks providers.yml** (the DNS providers' credentials)
  after hetzner_vlan.yml, against `schema/providers.schema.yml` where
  the Saltbox checkout has it, and for duplicate keys otherwise. A
  leftover `duck:` section (Duck DNS's name until Saltbox renamed it in
  2022) is reported as an unknown field: remove it (Saltbox reads
  `duckdns`; move its token there if that section is missing). Its keys, tokens and passwords
  never show. `sb update` and `sb edit providers`
  check it the same way.
- **A missing config file is created from Saltbox's default:**
  accounts.yml, settings.yml, adv_settings.yml, backup_config.yml,
  hetzner_vlan.yml and providers.yml, from `defaults/<file>.default`
  (mode 0600, owned as the default is), with a notice, by
  validate-config, `sb update` and `sb edit`. Only a file that doesn't
  exist is created: an existing one is never replaced, even if it is
  empty or broken. A copied placeholder (accounts.yml's domain and
  email) then fails validation until you fill it in. sb-go reported a
  missing file as an error.
- **A Certificates line in `sb motd`** (with `--traefik`), from Traefik's
  API.
- **A theme file,** `<appdata>/sb/config.toml`: the built-in theme, with
  the colour depth and colours per role.
- **`sb docker ps --json`.**
- **`--json` on `sb docker start`, `stop` and `restart`:** each job's
  outcome and each container's outcome, reason and error, as the Docker
  controller reports them. The steps still show on stderr.
- **One shape for every `--json`:** a single JSON object on one line,
  with `"schema": 1` first. A partial failure (a container that couldn't
  be inspected, a tag listing that failed) is reported inside it; a
  fatal error leaves stdout empty. Output is never coloured.
- **`sb list --refresh`** rebuilds the Saltbox and Sandbox tag caches
  before listing: after roles were edited locally, or to time the
  rebuild (the run log has each step's time).
- **Both tag caches are rebuilt at once** on 2 or more physical cores, when
  both need it: `sb list`, `sb install`'s tag check and `sb update` take
  the longer of the two listings, not both one after the other (about
  2.5 s instead of 5 s). On 1 core they run one after the other, as
  before.
- **`sb update --verify-venv`** (hidden while its cost is tried): checks
  every file of the Ansible virtual environment against its package's
  record, and the Python against a manifest sb writes when it installs
  it, and rebuilds what differs. It catches damage the health checks
  don't, such as a package Saltbox doesn't import at startup.
- **`sb update` says what moved:** each checkout's commit range, the
  tags its pull added or removed, and how to apply the update (`sb
  install saltbox`, or `core` plus your apps). The run log keeps the
  commits and the tag changes. When an update stops after a pull and
  before it compared the announcements, a checkout whose announcements
  changed gets the `sb announcements preview` command that shows them,
  even when the failure came after its reset (a submodule update).
- **Migrations sb didn't run are named:** after a failed or interrupted
  migration, Ctrl-C in the announcement viewer, or the `Run all
  migration tags?` question left without an answer, a warning lists
  each one as the `sb install` line that runs it, or says to run `sb
  update` again, which offers them.
- **An update that stops before its migrations question is answered
  offers them again:** sb records each checkout's commit before its
  pull in `/var/lib/sb`, and the next update compares the announcements
  from there, so a failed pull, tag listing or interrupted question
  doesn't lose a required migration. `sb setup` making a new Saltbox
  checkout removes Saltbox's record, and a successful `sb announcements
  preview --run-migrations` from the recorded commit removes the
  record. sb-go offered them once.
- **`sb update` asks before discarding local work** in the Saltbox and
  Sandbox checkouts: local commits, tracked changes (staged ones too,
  even when the file on disk matches the last commit) and untracked
  files. Declining leaves that checkout as it is; without a terminal sb
  stops and names `--discard-local`. `sb branch`, `sb branch-sandbox` and
  `sb setup --force` do the same.
- **Flags for every question,** so commands run unattended:
  `update --migrations` and `--discard-local`, `setup --keep-branch` and `--reset-branch`,
  `restore --user` and `--password-file`, `edit --no-edit-again`.
- **Host-changing commands run one at a time.** A second one waits for the
  first, and says so.
- **Longer help with examples,** and parse errors laid out with hints
  (the best guess first, `sb list` for `sb install` without tags, and
  Docker's own command for one container), wrapped to the terminal.
- **`sb edit` takes the file's name** too: `sb edit accounts.yml`, and
  `sb edit localhost` for the inventory.
- **`version` and `self-update` on an unsupported Ubuntu release,** with a
  warning, so such a host can still update sb.
- **Announcement conditions:** an entry's `conditions` say who sees it:
  a folder or file that exists, a folder or file that matches a pattern,
  a role that is deployed under any instance name and appdata path
  (`role`, and `{role:<name>}` in a path), a variable that localhost.yml
  sets, whatever its value (`variable`, so an entry about a key reaches
  only the users who set it), and `any`, `all` and `not` of those. sb
  shows an entry when they hold, and when it can't tell. An entry whose
  conditions are invalid is hidden, with a warning in the run log, until
  the file is fixed.
  `sb announcements check` checks them, `sb announcements preview`
  says why each entry applies, and the hidden `sb announcements resolve`
  prints the roles' instances and locations sb finds, for Saltbox's and
  Sandbox's conformance tests.
- **`sb announcements check` ends each problem with its code,** such as
  `[ANN-C040]`, the stable code the announcements contract
  (`schema/announcements.v1.md`, which Saltbox publishes with its role
  metadata) gives the rule, so
  CI and other checkers can match problems by code. It also reports an
  entry key it doesn't know, such as the typo `condition:` (sb itself
  still ignores such a key), a merge key (`<<`), which announcements
  files don't support, and a `schema:` it doesn't support even in a file
  with no entries yet. A condition's plain value is typed as Ansible's
  YAML 1.1 loader types it: `role: yes` or `role: off` is a bool, not a
  role name, so quote such a value.

### Changed

- **`sb update` and `sb setup --force` clean up the old Git hooks:** they
  remove the links Saltbox's hooks script left in the Saltbox
  checkout's `.git/hooks` and put back a hook of yours it had moved to
  `<name>.local`, one line for each change. sb-go left them.
- **For release-candidate testers: `sb docker ps --json` and `sb fact
  list --json` changed shape.** Both printed a bare JSON array up to
  1.0.0-rc.3; they now print an object: `{"schema":1,"containers":[…],
  "errors":[…]}` and `{"schema":1,"facts":[…]}`. A script that read
  `.[]` reads `.containers[]` or `.facts[]` instead. `sb version --json`
  and `sb fact get --json` gain `"schema": 1` and keep every other key.
- **`sb motd --json` keeps each value's keys in the documented order**
  (`used_bytes` before `free_bytes`), where the release candidates
  sorted them.
- **A Saltbox branch without a pinned Python works again,** such as the
  pre-* branches: with no `.python-version`, sb uses the newest Python
  3.12 its uv offers, installs `requirements-saltbox.txt` without hashes
  and says so on every run. Without `.uv-version` there is no uv minimum.
  Moving back to a pinned branch rebuilds the venv.
- **A Saltbox branch that pins a Python sb's uv can't install** stops
  before anything is installed, with `this Saltbox branch needs Python
  X.Y.Z, which this sb's uv (U.V.W) can't install; run sb self-update`.
- **sb installs uv 0.13.15** where sb-go installs 0.13.10. Each replaces
  `/usr/local/bin/uv` with its own version when they differ, so a host
  that runs both swaps uv on each run, which does no harm; it ends once
  sb-go is gone.
- **Prompts read the terminal, not stdin.** With no terminal and no
  answering flag, sb stops and names the flag.
- **validate-config is stricter.** It checks every schema rule
  (`pattern`, `additionalProperties`), refuses YAML that libyaml or
  Ansible's loader refuses (a plain `=` or `<<` value, a tagged value
  that doesn't fit its tag, such as `!!int abc`, an impossible plain
  date such as `2027-02-30`, `!vault` on a value that isn't a string, a
  merge key whose value isn't a mapping; a few rare forms differ, listed
  in the YAML platform note), and reports each issue with its position.
  A failed run ends with the `sb edit` command for each file with issues
  (`Fix with: sb edit accounts`).
- **Parse errors exit 2** (sb-go exited 1).
- **A failed playbook exits with Ansible's own code** (sb-go exited 1), and
  Ctrl-C during one exits 99, Ansible's (sb-go exited 130): `sb install`
  and update's migrations.
- **The install script falls back to GitHub** when the release proxy's
  answer fails or is cut off; sb-go's parsed the partial answer.
- **`sb install --no-cache`'s help says what it does:** "Skip the tag
  cache and tag validation" (sb-go's said "always perform tag checks",
  though the flag skipped them, as it still does).
- **`-v`/`--verbose` no longer changes the output** of the commands that
  had it; it is accepted with a note, and the run log keeps the detail.
  `install` keeps `-v` to `-vvvv` for Ansible.
- **A blank line before the prompt:** on a terminal, every run ends
  with one blank line after its last line, unless it ends in one
  already. Pipes and logs get the same bytes as before.
- **One tree per command run,** printed once, at the end, with every
  time in one column: `sb update` and `sb self-update` no longer draw a
  tree per phase. Their questions open on the alternate screen, and
  each answer is noted in the tree.
- **`sb update` ends with its "Re-run" warning** after it has updated sb
  itself: `! Re-run the update command to update Saltbox` is the last
  line, a blank line below the tree, where sb-go showed it among the
  self-update's lines.
- **`sb update` updates both checkouts in one step:** "Updating
  Saltbox and Sandbox" fetches and resets both, at once on 2 or more
  physical CPU cores, after every question for both has been answered; Saltbox's
  Python environment follows, then the permissions. "Updating Saltbox
  tags cache" and "Updating Sandbox tags cache" are steps of their own
  after them, so Sandbox's tags are listed with Saltbox's files already
  updated. A failed Saltbox listing no longer stops the update before
  Sandbox is updated.
- **The Ansible virtual environment's checks and last jobs are steps:**
  inspecting the active environment, validating a new one, cleaning up
  old environments and setting ownership are steps of their own in `sb
  reinstall-venv` and `sb reinstall-python`, and in `sb update`, `sb
  update-venv` and `sb setup` (the last three when they build one), so
  the run no longer sits silent between steps.
- **New layouts** for `sb list`, `sb docker ps`, `sb motd`'s Docker and
  queue lines, `sb bench` and `sb fact`.
- **`sb bench` reads as one report:** each section opens with a heading
  and a rule, as `sb list`'s repositories do, and every section shares
  one label column, with no boxes and no line between rows. Rates are
  right-aligned so their decimals line up, a failed Speedtest node or
  disk run shows in red, and a skipped test's reason in yellow.
- **`sb bench` shows its results as they arrive:** on a terminal, the
  section in progress is drawn live in the report's own layout instead of
  a list of steps: System's rows at once, then Disk write's runs and
  Speedtest's nodes filling in one by one, with a spinner in the cell
  being measured. Each section is printed when it ends, as before, so
  what stays on the screen, and what a pipe or a log gets, is unchanged.
  Ctrl-C leaves the section in progress on the screen marked
  `interrupted`. Resizing the terminal mid-run redraws the section in
  progress at the new width without leaving copies.
- **`sb bench` tests 11 Speedtest nodes, all of them live:** Ookla no
  longer has three of bench.sh's servers, so Los Angeles moves to a live
  server and Suzhou and Ningbo are dropped, and a Johannesburg node is
  added, bench.sh having none in Africa. A node whose server Ookla
  retires now shows `Server gone` as a warning instead of `Test failed`,
  which stays for a test that ran and failed.
- **A missing CA bundle is named, with its fix:** when the system's CA
  certificates are missing, `sb bench`, `sb self-update`, `sb update`,
  the config checks and `sb restore` say so and to run `apt install
  --reinstall ca-certificates`, instead of a TLS builder error; bench no
  longer reports the server offline then.
- **`sb motd` draws its banner itself,** with sb's own ports of toilet
  and boxes, reading the fonts and the box design from where the programs
  read them (`/usr/share/figlet`, boxes' config). `toilet` and `boxes`
  aren't run any more. A title with non-ASCII letters shows them inside
  the box at login instead of `?`; `--banner-file-toilet` takes toilet's
  options, filters and the `-c` centring on every release, and refuses
  the export formats that aren't terminal output; the fallback warnings
  name the missing fonts or box config.
- **`sb motd`'s default colours** are the GitHub Dark Colorblind palette
  (GitHub Primer's dark colorblind terminal colours) wherever motd.yml
  sets none: blue labels, values, successes and low bars, purple app
  names, yellow warnings and high bars, and orange errors and critical
  bars; no green or red is left. `sb motd --generate-config` writes
  them in its `colors` block, in place of sb-go's charmtone colours.
- **Cancellation:** Ctrl-C and a dropped SSH session stop the whole
  process group of what sb started, with a grace period, and the run ends
  by its signal (an attached Ansible run ends with Ansible's own code).
- **Self-update is stricter.** Downloads come only from the release's own
  URL, and the new binary must report the release's version and channel
  before it replaces sb. There is no total timeout for slow links.
- **`sb branch` switches without asking** about the branch; it asks
  before discarding local changes.
- **A branch deleted on GitHub is no longer reported as up to date.**
  `sb update`, `sb branch`, `sb branch-sandbox` and `sb setup --force`
  fetch with pruning, so the deleted branches of the remotes they check
  (the current branch's upstream remote; for a switch, origin and the
  target's) leave their remote-tracking branches. Only refs the remote's
  own fetch mappings into `refs/remotes/` write are pruned (pull request
  refs mapped there stay while the remote has them); tags and other refs
  are never pruned, even where the checkout's git config fetches tags
  explicitly. Kept on a deleted
  branch, the update stops before changing that checkout:
  `<Repo>: branch '<b>' tracks origin/<b>, which is no longer on the
  remote`. Switch with `--reset-branch`, `sb branch master` or `sb
  branch-sandbox master`. A switch to a deleted branch stops naming it.
- **sb changes a checkout only at its top directory:** a Saltbox or
  Sandbox path that is a directory inside another git checkout, or a
  repository without a working tree, stops before changing that
  checkout, where sb-go changed the enclosing repository. `sb update
  --skip-git` refuses such a Sandbox path too, where it read the
  enclosing repository's changes.
- **`sb setup --force` over a root whose `.git` has no commit yet** (a
  setup that stopped before its checkout leaves one) stops, advising
  `<root>/.git` moved aside to a backup named by the time before
  running it again. sb removes nothing there; sb-go's retry deleted
  the root's untracked files.
- **Redirects are not followed** by motd's providers, the credential
  checks, the Docker controller or restore.
- **TLS is rustls on aws-lc** in place of Go's crypto/tls. It verifies
  certificates against the system's roots, as sb-go did, and offers
  post-quantum key exchange first (X25519MLKEM768, with an X25519 key
  share beside it), as sb-go does, so Cloudflare, Docker Hub and Traefik
  answer in one round trip. Commands that open TLS connections start
  faster: `sb motd` with https services in about half sb-go's time.
- **Restore decrypts in memory** and writes atomically, so a wrong password
  can't damage files.
- **Releases come from saltyorg/sb-rust.**
- **Shell completion asks sb at each Tab** (clap_complete's stubs), as
  the calling user and without sudo, so it is quicker, and flag values
  such as `--color`'s complete. As in sb-go, hidden commands and flags
  are never offered, whatever you have typed, and flags are offered once
  you type a `-`: `sb <Tab>` lists the commands and `sb install <Tab>`
  the tags, and Tab adds nothing where only flags would fit (`sb update
  <Tab>`; bash may list file names there). Lists are alphabetical in
  every shell, as sb-go's. A missing or broken sb prints nothing at Tab.
  bash lists show each command's and flag's description, as sb-go's, cut
  to the terminal's width (names only in narrow terminals, in lists
  where some have none, such as install's tags, and under ble.sh);
  `SB_COMPLETION_DESCRIPTIONS` no longer turns them off.
- **Shell completion follows the name sb runs as.** sb installed beside
  sb-go as `sb2`, or as a symlink `sb3`, writes, prints and registers
  completion for that name only (`sb3 completion install`, `sb3 update`,
  `source <(SB_COMPLETE=bash sb2)`), and never touches the files of an
  `sb` that is another program. Installed as `sb` over sb-go, it
  replaces sb-go's completion files in place, as before.
- **`sb update` refreshes shell completion even when validation fails,**
  then ends with validation's error; sb-go's update skipped the refresh
  then. A host whose configuration fails sb's stricter checks gets sb's
  completion files on its first update after the move.
- **The disk space check reports a path it can't look up** (a symlink
  loop, a permission error, a failing mount) as `unable to check disk
  usage for <path>`, where sb-go measured a parent folder's filesystem
  instead. Only a folder that doesn't exist yet is checked at its parent.
- **A failed Ansible virtual environment rebuild leaves every command
  wrapper in `/usr/local/bin` as it was.** sb-go replaced the wrappers
  one by one, so a failure at a later one left the earlier ones
  replaced; sb puts them all back, and removes new ones, also when the
  switch to the new environment fails.
- **sb refuses to write a config file it couldn't read back:** an `sb
  fact` change that would make an app's file bigger than 1 MiB, the most
  sb reads, is refused before anything is saved, and a motd.yml whose
  migration to the current format would grow it past 1 MiB is left as it
  is, with a warning saying so.

### Removed

- **`sb setup` and `sb gha` don't run Saltbox's Git hooks script**
  (`bin/git/init-hooks`), which Saltbox drops.
- **`sb docker logs`.** `sb logs` shows Saltbox's services and Docker
  containers in one picker; `sb docker logs` is an error that names it.
- **`sb announcements`' `-b`, `-a` and `-r`.**
- **`DOCKER_HOST` with TLS or ssh,** and `DOCKER_API_VERSION`.
- **libpq-dev isn't installed any more,** by `sb setup`, `sb gha` or
  the Ansible virtual environment's update: Saltbox's `psycopg[binary]`
  brings its own libpq. A host that has it keeps it.
- **`sb update` doesn't run `apt-get update` any more** (sb-go's
  "Updating apt package cache" step): nothing sb itself runs in it
  installs with apt. A warm update takes about 1.8 s less and half the
  CPU, and a broken apt source no longer fails it. `sb setup`, `sb gha`
  and the deadsnakes cleanup still refresh the lists before they need
  them.
- **Announcements' `required_folder` and `required_file`** aren't read:
  an entry with only them is shown to everyone, and `sb announcements
  check` reports them. sb-go still reads them.

[Unreleased]: https://github.com/saltyorg/sb-rust/compare/1.0.1...HEAD
[1.0.1]: https://github.com/saltyorg/sb-rust/releases/tag/1.0.1
[1.0.0]: https://github.com/saltyorg/sb-rust/releases/tag/1.0.0
