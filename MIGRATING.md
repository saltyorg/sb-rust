# Moving from sb-go to sb

sb has sb-go's commands, flags and output wherever they made sense. This page lists the
changes you could trip over, what is new, and where things are now. The
full list of differences is in each module's spec under `docs/specs/`
(the "Differences from sb-go" sections).

## The upgrade

sb-go 0.2.0 moves you across. Its `sb update` replaces sb-go with sb's
newest stable release (never a prerelease) from
[saltyorg/sb-rust](https://github.com/saltyorg/sb-rust); `sb self-update`
does the same after asking, or without asking with `--yes`. It then
replaces sb-go's shell-completion files in place, or tells you to run
`sudo sb completion install` when it can't. If the new sb can't be
downloaded or fails its checks, sb-go says so, updates from its own
releases that time, and tries again on the next run.

An older sb-go takes three runs of `sb update`: the first updates sb-go
to 0.2.0, the second moves you to sb, and the third updates Saltbox.

To switch by hand instead, run the installer with `--repair`, then
`sudo sb completion install`: sb-go's completion files call a command sb
doesn't have.

```sh
curl -sL https://install.saltbox.dev | sudo -H bash -s -- --repair
sudo sb completion install
```

## Changes that could trip you up

### Scripts and automation

- **Prompts read the terminal, not stdin.** Piping `y` into sb no longer
  answers anything. Each question has a flag instead:
  - `update --reset-branch` or `--keep-branch`, and `--migrations run|skip`;
  - `update --discard-local`, and the same flag on `branch`,
    `branch-sandbox` and `setup`, when a checkout has local changes;
  - `setup --keep-branch` or `--reset-branch`;
  - `restore --user` and `--password-file`;
  - `self-update --yes`;
  - `edit --no-edit-again`.

  With no terminal and no flag, sb stops and names the flag it needs. It
  never guesses an answer and never hangs.
- **Parse errors exit 2,** not 1: an unknown command or flag, or a bad
  value. `sb docker` with only a global flag is an error, not help.
- **A failed playbook exits with Ansible's own code,** not 1, and Ctrl-C
  during one exits 99, Ansible's, not 130: `sb install`, and the
  migrations `sb update` runs. A script testing `$? -eq 1` needs `-ne 0`.
- **`-v`/`--verbose`** is accepted on the commands that had it and ignored,
  with a note: the run log has the detail now. `install` keeps `-v` to
  `-vvvv`, which it passes to Ansible.
- **`sb docker logs` is gone** (exit 2): use `sb logs`, which shows
  Saltbox's services and Docker containers in one picker (`Tab` twice
  shows the containers alone). The error names it too.
- **`sb announcements`' `-b`, `-a` and `-r` are gone** (exit 2).
- **`sb branch` switches without asking** about the branch.
- **Local changes in a checkout are no longer discarded silently.**
  sb-go's `update`, `branch` and `branch-sandbox` reset the Saltbox and
  Sandbox checkouts, dropping local commits, tracked edits and untracked
  files without a word. sb asks first on a terminal, and without one
  stops before changing anything, naming what it would discard, unless
  `--discard-local` is given. A clean checkout runs as before.
- **A branch deleted on GitHub stops the update** instead of being
  reported as up to date. On a merged feature branch, `sb update
  --keep-branch` stops naming the branch; move back with
  `--reset-branch`, `sb branch master` or `sb branch-sandbox master`.
- **`sb edit` exits 1** when the file you edited has issues.
- **Host-changing commands run one at a time:** `install`, `update`,
  `setup`, `gha`, `branch`, `branch-sandbox`, `self-update`,
  `update-venv`, the reinstall commands and `restore`. A second one waits,
  printing `another sb command is running (...); waiting… (Ctrl-C to give
  up)`. Read-only commands such as `motd`, `list`, `logs` and
  `validate-config` never wait.
- **libpq-dev isn't installed** by `sb setup`, `sb gha`, `sb update`
  or the venv commands: nothing in Saltbox builds against it since its lock moved
  to `psycopg[binary]`, whose wheels bundle libpq. A host that has it
  keeps it; sb just stops installing it. Install it yourself if your
  own `custom_pip` packages build against PostgreSQL.
- **`sb update` doesn't refresh apt's package lists** (`apt-get
  update`), so they aren't fresh for whatever you run next. Ubuntu's
  `apt-daily.timer`, on by default, refreshes them about twice a day.
  If you turned it off, run `sudo apt-get update` before `sb install`
  or an update that runs migrations.
  An apt source that fails no longer fails `sb update`.
- **`sb setup` and `sb gha` don't run Saltbox's `bin/git/init-hooks`,**
  which Saltbox drops. `sb update` and `sb setup --force` remove the
  links it made in the Saltbox checkout's `.git/hooks` and move a hook
  of your own it kept as `.git/hooks/<name>.local` back to `<name>`. If
  a `<name>` of yours is already there again, both stay, and a warning
  names them: keep the one you want.

### Stricter checks

- **validate-config fails where sb-go passed** on:
  - the schemas' `pattern` and `additionalProperties` rules;
  - YAML that Ansible's libyaml refuses: a second document, a duplicate
    anchor, a key-less `:`, a control character, an unknown `!tag`;
  - merge keys (`<<`), which aren't followed;
  - very deep nesting.

  Each issue now comes with its line and column.
- **validate-config also checks providers.yml,** against
  `schema/providers.schema.yml` where the Saltbox checkout has it (an
  unknown provider or key is then an issue), and for duplicate keys
  otherwise. `sb update` and `sb edit providers` check it too. A
  leftover `duck:` section (Duck DNS's name until Saltbox renamed it in
  2022) is an unknown field: remove it (Saltbox reads `duckdns`; move
  its token there if that section is missing).
- **A missing config file is created from Saltbox's default** instead
  of failing: accounts.yml, settings.yml, adv_settings.yml,
  backup_config.yml, hetzner_vlan.yml and providers.yml. An existing
  file, even an empty or broken one, is never replaced.
- **Redirects aren't followed** by motd's providers, the credential checks,
  the Docker controller or restore. A motd.yml URL that redirects from HTTP
  to HTTPS shows a `status code 3xx` line; use the HTTPS address.
- **Docker:** a `DOCKER_HOST` using TLS or ssh is refused, and
  `DOCKER_API_VERSION` isn't read.
- **Size limits:** config files, schemas, fact files and a motd
  `--banner-file` over 1 MiB are refused.
- **Self-update** takes downloads only from the release's own URL, and
  runs the new binary before swapping it in.
- **`sb announcements check` reports `required_folder` and
  `required_file`** as errors, and checks `conditions`.

### Different output

- **New layouts:** `sb list` (no `(cached)` marker), `sb docker ps`
  (status texts and colours), `sb fact`, and `sb bench`. Bench numbers
  can't be compared with bench.sh's.
- **motd:** idle containers are no longer listed, queue states read "with
  a warning", and redaction is `[REDACTED]`. A colour motd.yml doesn't
  set comes from the GitHub Dark Colorblind palette instead of sb-go's
  charmtone defaults, and `--generate-config` writes those colours.
- **motd's banner** is drawn by sb, not by `toilet` and `boxes`: the
  same fonts and designs, read from the host. Inside the box a title's
  non-ASCII letters show at login, where boxes printed `?`; an emoji with a
  variation selector widens the box by a column; colour codes inside a
  boxed title follow sb's colour setting. In `--banner-file-toilet`, `-c`
  works on every release, and `-E` other than `utf8`, `utf8cr` or `ansi`
  (and `--irc`, `--html`) is refused with toilet's error. The fallback
  warnings read `no fonts in /usr/share/figlet, using fallback banner` and
  `no boxes config file found, using toilet only`. The files decide, not
  the programs: after `apt remove boxes` (not purge), the config file
  stays and the box is still drawn.
- **Announcements** join line breaks inside a paragraph, as Markdown does.
- **A blank line before the prompt** on a terminal, after every run's
  last line (never in a pipe or a log, so scripts see the same bytes).
- **`sb update` and `sb self-update` draw one tree,** printed when the
  run ends. Their questions (the branch questions, `Run all migration
  tags?`, `Do you want to update`) open on the alternate screen, with
  what they are about, and each answer is a `›` line in the tree.
  Skipped migrations are a `!` line there too, not a `warning:` line.
- **Errors** go to stderr as a `✗` block, with a `details:` line pointing
  at the run log. A failed playbook's block has none: Ansible's output
  above it says what failed, as with sb-go.
- **Announcements gated by `required_folder` or `required_file`** are
  shown to everyone: sb reads an entry's `conditions` instead. Saltbox and
  Sandbox move their entries to `conditions`.

## What's new

- **Release channels:** `sb version` shows yours, and
  `sb self-update --channel beta|release` switches once. See the
  [README](README.md#release-channels).
- **arm64 binaries** are published, for when Saltbox supports arm64. The
  install script and Saltbox are x86_64 only until then.
- **The run log** at `/var/log/sb/sb.log`.
- **A log viewer** for `sb logs`, services and containers together: a
  live picker, search across the whole log, wrap and mouse support. To
  get a log's text out, use `journalctl -u <unit>` or `docker logs
  <name>`.
- **Editors:** `sb edit` validates after editing, and `sb fact` is a
  settings page with search and a changes panel. To get a value out,
  select it with Shift-drag or use `sb fact get`.
- **motd** gains a Certificates line (with `--traefik`) and a safer
  `--share`.
- **A theme file** for sb's colours.
- **`--json` for scripts** on `sb docker ps`, `start`, `stop` and
  `restart`, `validate-config`, `list`, `motd` and `sb fact get` and
  `list`, beside `sb version --json`: one JSON object on one line,
  `"schema": 1` first. `sb version --json` keeps sb-go's keys
  (`version`, `git_commit`, `uv_version`) and adds `schema` and
  `channel`.
- **`sb update` ends with what moved:** each checkout's commits
  (`Saltbox  a1b2c3d → e4f5a6b`, or `already up to date`), the tags the
  pull added or removed (when the tag cache held the old commit's
  tags), and how to apply the update: `sb install saltbox` (or your main
  tag), or at least `sb install core` plus your apps; Sandbox's apps by
  their `sandbox-` tags. sb-go printed none of this.
- **Restore** shows a live per-file list and a viewer of the restored
  files with secrets masked, and decrypts in memory.
- **`version` and `self-update` run on an unsupported Ubuntu release,**
  with a warning, so such a host can still reach a newer sb.

## Where things are

| What | sb-go | sb |
|---|---|---|
| The binary | `/usr/local/bin/sb` | the same |
| Releases | saltyorg/sb-go | saltyorg/sb-rust, assets `sb_linux_<arch>` and `sb_linux_<arch>_beta` |
| Logs of a run | the terminal only | `/var/log/sb/sb.log`, rotated |
| Theme | none | `<appdata>/sb/config.toml`, by default `/opt/sb/config.toml` |
| Tag cache | `/srv/git/saltbox/cache.json` | the same |
| Shell completion | sb-go's files | the same paths, replaced by `sb completion install` and by `sb update` |
| Config and schemas | Saltbox's files | the same files, checked more strictly |
| Moved-aside apt sources | deleted | `/var/backups/sb/` |
