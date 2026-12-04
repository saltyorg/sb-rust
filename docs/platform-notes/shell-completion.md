# Shell completion through clap_complete's stubs

Verified 2026-11-17 for the `completion` module (module build M57;
completion spec, "Verification items").

**Software:** sb's debug build with `clap_complete` 4.6.11
(`unstable-dynamic`), in the `ubuntu:<release>` images, amd64, with the
shells from apt:

| Release | bash | bash-completion | zsh | fish | tmux |
|---|---|---|---|---|---|
| 22.04 | 5.1.16 | 2.11 | 5.8.1 | 3.3.1 | 3.2a |
| 24.04 | 5.2.21 | 2.11 | 5.9 | 3.7.0 | 3.4 |
| 26.04 | 5.3.9 | 2.16.0 | 5.9 | 4.2.1 | 3.6a |

**Method:** `crates/completion/tests/shells.sh`, one throwaway container
per release. sb is copied over an invented sb-go stand-in at
`/usr/local/bin/sb`, as install.sh replaces sb-go (result 6), and `sb
completion install` runs as root; a second name, `invented-sb`
(invented: no Saltbox host has a second name), a symlink to sb, runs
its own install. Each writes
`/usr/local/share/bash-completion/completions/<name>.bash`,
`/usr/local/share/zsh/site-functions/_<name>` and
`$__fish_sysconf_dir/completions/<name>.fish` (`/etc/fish/completions`)
for its own name (module build M58, and the naming decisions of
2026-11-28; before M58, M57 put `sb completion generate`'s stub in the
same places). A tag
cache at the default Saltbox root holds Saltbox's `plex`, `radarr`,
`sonarr` and Sandbox's `plex`. A new user's login shell (bash, zsh, fish)
runs in tmux; each case is typed, Tab pressed once, and a key bound in the
user's rc file copies the edited line to a file. That key is the only
setup in the user's files (with an empty `~/.zshrc`, so zsh's new-user
menu doesn't start). 18 cases per shell, the first Tab of each shell's
session included, and a second session whose first Tab completes a tag.

## Results

The same on all three releases.

1. **zsh autoload (item 1): confirmed, and fixed.** Debian's
   `/etc/zsh/zshrc` runs `compinit`, and the clean `fpath` holds
   `/usr/local/share/zsh/site-functions`. With clap's stub alone as `_sb`,
   the first Tab in a new zsh completed nothing on 24.04, the first
   release run (`sb vers` stayed, and so did `sb install so` when it came
   first); later Tabs worked. compinit
   autoloads the file as the body of `_sb`, which only defines and
   registers clap's completer. That stub's last line, `compdef
   _clap_dynamic_completer_sb sb`, also remaps sb when the file is
   autoloaded. A dump rebuilt in that shell (`rm ~/.zcompdump; compinit`)
   then records `'sb' '_clap_dynamic_completer_sb'`, and every new shell
   fails with "_clap_dynamic_completer_sb: function definition file not
   found". This was seen with sb's first fix too, which only added a call
   after the `compdef`; it is clap issue #6566. sb replaces that line
   with a `funcstack[1]` guard (`zsh_guard`,
   crates/completion/src/lib.rs): when the file runs as `_sb` it calls
   the completer, and only when it is sourced does it run the `compdef`.
   On all three releases the first Tab completes, and a new login shell
   still completes sb after the dump was rebuilt following a completion,
   with the dump keeping `'sb' '_sb'`. A dump that already records
   `'sb' '_clap_dynamic_completer_sb'` keeps it after the new file is
   installed: compinit rebuilds its dump only when the number of files
   in `fpath` changes. Only a host where an earlier sb build was
   installed can have one, and removing `~/.zcompdump*` clears it.
2. **bash loader (item 2):** bash-completion's loader finds the file as
   `sb.bash` and as `sb` in `/usr/local/share/bash-completion/completions`
   on 2.11 and 2.16; sb writes `sb.bash`, as sb-go. A login shell loads
   bash-completion through the user's `~/.bashrc` from `/etc/skel`. The
   second name completes in each shell from its own file, its first
   Tab included (`invented-sb vers`, `invented-sb install plex,so`).
3. **fish (item 3):** fish 3.3.1, 3.7.0 and 4.2.1 load the file from
   `/etc/fish/completions`; the stub's quoting works; an open quote
   (`sb install 'plex, so`) reaches sb with its quote, gets nothing, and
   the line is left as typed (sb-go's rule).
4. **Earlier words (item 4):** every shell passes them. fish passes them
   unquoted; bash and zsh pass them as typed, so `sb install "plex" p`
   offered `plex` until the completer unquoted them (shlex). bash breaks
   `--extra-vars=so` at the `=` (`COMP_WORDBREAKS`), so clap's engine saw
   `so` as a tag after a value `=`; the completer gives no tags after a
   lone `=`, and joins `--skip-tags`, `=`, `plex` again before reading
   the earlier tags (as bash-completion's `-n =`). bash's readline completes inside an open quote and closes it
   (`'plex, so` becomes `'plex, sonarr'`); zsh passes the quote on and
   gets nothing. No fallback to file names: a file `sofile` in the
   user's home was never offered for `--extra-vars so`, `--skip-tags so`
   or a tag.
5. **The completer path (item 5):** each name's zsh and fish file calls
   that name's own path (`/usr/local/bin/invented-sb` for the symlink,
   not the installing run's `argv[0]`), and so does its bash file, which
   registers that name only. Every file is 0644 and carries its marker.
6. **An upgrade from sb-go (module build M59; verification item 8,
   2026-11-28):** with the stand-in at `/usr/local/bin/sb` and sb-go's
   own files in place first (its scripts before 0.1.2 in
   `/etc/bash_completion.d` and `/usr/share/zsh/vendor-completions`,
   which call `sb __complete`, and its current files in the new
   directories; crates/completion/tests/fixtures/sb-go), and sb-go's
   files for a retired, invented name: the stand-in answered `sb
   vers<Tab>` in each shell. sb copied over `/usr/local/bin/sb` and its
   `sb completion install` replaced the current files in place (sb's
   marker, calling `/usr/local/bin/sb`, none of sb-go's text left),
   removed the old scripts and the retired name's files, and `sb
   vers<Tab>` then completed `sb version` from sb in a new shell, zsh's
   dump from before included; every Tab case above passed after it, on
   all three releases.
7. **Startup budget (item 6):** a request for `sb install tag2` against a
   cache of 300 Saltbox and 100 Sandbox tags, release build,
   `hyperfine -N --warmup 5 --runs 50`: about 4 ms mean, as `sb version`
   on the same machine; the budget is 10 ms (CONSTRAINTS.md, Startup).

## bash's descriptions and zsh's failing completer (2026-11-20)

Verified for the completion spec's decisions 13 and 14.

**Software:** sb's release build with `clap_complete` 4.6.11, the three
releases' shells as in the table above, and ble.sh at commit
152942758f567e51fd17bdc7b3783d27b3c476aa, built from its repository in
each container.

**Method:** `crates/completion/tests/shells.sh` on 22.04, 24.04 and
26.04. For the bash cases each is a new login shell in tmux, with its
own `~/.inputrc` (after `$include /etc/inputrc`) and window width; the
keys are sent one by one, the screen saved after the last, and the line
saved by the capture key (under ble.sh, read from the screen's prompt
line). The per-Tab cost is the stub's completion function alone, 20
runs, three rounds, in a 24.04 container with one CPU, as a user, with
a cache of 251 Saltbox and 48 Sandbox tags.

**Results, the same on all three releases:**

1. **Listing:** `sb docker s`, Tab three times, extends the word to
   `st` and then lists `start  (Start Docker containers managed by
   Saltbox)` and `stop   (Stop Docker ...)`; the line stays `sb docker
   st`. readline calls the completion function with `COMP_TYPE` 63 for
   the listing Tab.
2. **show-all-if-ambiguous:** the first Tab (`COMP_TYPE` 33) extends the
   word to the common prefix and lists with descriptions: padded entries
   of different names share exactly the names' common prefix.
3. **No insertion of a description:** a single match (`sb up`) inserts
   `update`; `TAB: menu-complete` (`COMP_TYPE` 37) cycles `start`, then
   `stop`. Under ble.sh, which calls completion with `COMP_TYPE` 9, the
   line holds names only (`sb docker st...`, `sb update`).
4. **Width:** at 40 columns update's flags (the longest name is 18)
   leave less than 20 columns of description, so names; at 60 columns
   the entries are padded and cut with `…` within 59 columns. bash
   passes a current `$COLUMNS` to the stub.
5. **Mixed lists:** `sb install <Tab><Tab>` (tags without help, flags
   with it) shows the grid of names. *Since 2026-12-04* (flags only
   after a `-`, completion spec, difference 6; the same method) the
   grid holds the tags alone, `sb <Tab><Tab>` lists the commands alone,
   `help` among them, and with two cached tags sharing a prefix, `sb
   install <Tab>` inserts that prefix in bash, zsh and fish, which an
   empty word's flags had prevented.
6. **zsh with a failing completer** (a script printing `Error: something
   broke` and exiting 1 at the path a name's file calls): `invented-sb
   install <Tab>` leaves the line as it is; with clap's stub alone it
   inserted `Error`. zsh's `typeset` docs give the rule the patch uses:
   a declaration's status doesn't carry a command substitution's, a
   plain assignment's does.
7. **Cost per Tab:** 305 candidates (`sb install `), 5.6-6.1 ms with
   descriptions built in against 5.6-6.0 ms before (no list there has
   help on every candidate, so none is described); 21 described
   top-level entries on `COMP_TYPE` 63, 4.9-5.1 ms, against 4.9-5.1 ms
   for the names.

## sb under another name beside sb-go (2026-11-28)

Verified for the completion spec's "Names" (verification item 7).

**Software:** sb's release build with `clap_complete` 4.6.11, the
three releases' shells as in the table above, and their sudo (1.9.9,
1.9.15p5, sudo-rs 0.2.13).

**Method:** the last phase of `crates/completion/tests/shells.sh` on
22.04, 24.04 and 26.04. `/usr/local/bin/sb` is an invented stand-in for
sb-go: a script that answers cobra's `__complete` with a candidate of
its own (`version-from-standin`) and logs any other run, with a file of
its own, carrying sb-go's marker, in each shell's directory. sb is a
copy `/usr/local/bin/sb2` and a symlink `/usr/local/bin/sb3` to
`/opt/sbr/sb`. Each name's `completion install` runs as root, then as
a user through sb's relaunch (a sudo rule of `ALL`, and for `sb3` one
naming only `/opt/sbr/sb`); then each shell's Tab in tmux, as above,
and again with `SB_COMPLETE=<shell> sb2` sourced in the user's rc file
and sb's installed files removed.

**Results, the same on all three releases:**

1. **Each name installs its own files only:** `sb2`'s and `sb3`'s files
   in each shell's directory, each calling `/usr/local/bin/sb2` or
   `/usr/local/bin/sb3`; the stand-in's three files keep their SHA-256
   after every install, as root and through sudo, and after the sourced
   stubs. Under the rule naming only `/opt/sbr/sb`, the relaunch with
   `--invoked-as=sb3` runs and writes `sb3`'s files.
2. **Tab:** `sb2 vers` and `sb3 vers` complete to `version`, from the
   installed files and from the sourced stubs, and `sb vers` to the
   stand-in's `version-from-standin`; the stand-in ran only with
   `__complete`.
3. **Before the change** (the same phase on the previous build): `sb3
   completion install`, as root and through sudo, rewrote the stand-in's
   three files, after which `sb vers` completed from sb in every shell;
   the sourced stubs registered `sb`, so `sb2 vers` got nothing and `sb
   vers` was answered by sb. The copy `sb2` already installed its own
   files only.
