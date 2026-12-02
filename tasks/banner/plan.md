# Implementation Plan: motd's banner on sb's own toilet and boxes (approved 2026-12-02)

Approved by the maintainer with the specs it implements (2026-12-02;
Q1 and Q2 answered, Checkpoint C's container proof):
[toilet](../../docs/specs/toilet.md), [boxes](../../docs/specs/boxes.md),
the motd spec's decision 30 and Differences 39 to 43
([motd](../../docs/specs/motd.md)), and
[ADR-035](../../docs/decisions/ADR-035-own-toilet-and-boxes-ports.md).
Per-release facts: [the platform note](../../docs/platform-notes/toilet-and-boxes.md).
Tasks: [todo.md](todo.md). Quality bar: [CONSTRAINTS.md](../../CONSTRAINTS.md).

Base: main at 94a25834.

## Overview

Two new leaf crates port the newest upstream releases: `sb-toilet`
(toilet 0.3 at `57eff2e` with libcaca 0.99.beta20, plus Debian's
`-c`/`--center` patch) and `sb-boxes` (boxes
2.3.2 at `cebddf7`). Then `sb motd` draws its banner with them, in
process, with today's fallbacks and warnings, and the stand-in `toilet`
and `boxes` leave the tests. Every expected output comes from the real
programs, built from source in throwaway containers by checked-in capture
scripts, on invented inputs.

## Architecture decisions

From the specs (not reopened here):
- One entry point per crate, shaped like the program's command line:
  `sb_toilet::run(args, stdin, &FontPaths)` and `sb_boxes::draw(design,
  text, Draw, &Lookup)`. Failures carry the programs' texts and exit
  codes; `fonts_missing()` and `Error::NoConfig` are the only "files
  aren't there" signals motd reads.
- libcaca's part is a private module of `sb-toilet`.
- The crates read files but no environment (`Lookup::from_env` aside),
  start no process and spawn no thread; motd calls them on cli-core's
  blocking pool beside collection.
- fancy-regex for boxes' replace rules, re-measured at 0.20.2 in Task 7.

Choices this plan makes:
1. **Risk first:** the capture scripts and the golden format come in the
   first task of each crate, so every later task is judged against the
   real programs from its first line.
2. **Goldens are plain files** (`case.args`, `case.stdin`, `case.out`,
   `case.err`, `case.code` under `tests/fixtures/golden/<group>/<case>/`),
   compared byte for byte by one test per group that prints a diff. Not
   insta: nothing may be accepted from the port's own output.
3. **The crates come before motd changes,** so motd switches once per path
   (the title, then the banner file) with complete crates under it.
4. **The matrix is the capture script with the test binary mounted:**
   one script per crate, three modes: `capture` (write the goldens),
   `compare` (newest build against the release's package, printed for the
   records) and `check` (the port against the newest build, for every font
   or design file of the release). By hand at each checkpoint, capped,
   one release at a time.
5. **No new seam in sb:** end-to-end tests give sb a fixture font in its
   working directory (toilet's `./<font>`) and `BOXES` naming a fixture
   config, both lookups the programs already have.

## Dependency graph

```
toilet: files + term (T1) ─ FIGfonts (T2) ─ options (T3) ─ filters, colours, exports (T4) ─ limits (T5)
boxes:  config + lookup (T6) ─ drawing + rules (T7) ─ colour, widths, limits (T8)
motd:   title path (T9, needs T2 and T7) ─ banner file (T10, needs T4) ─ time, records (T11)
```

Tasks 1-5 and 6-8 are independent; two lanes may run them in parallel
(one worktree each), joining at Task 9.

## Tasks

Each task: tests first where it changes behaviour
(agent-skills:test-driven-development), `scripts/check.sh fast` after
edits, `task` before hand-back, `full` before committing, one signed
Conventional Commit with `Library-check:` and `Review:` lines. Reviews
per CLAUDE.md's tiers: one `agent-skills:code-reviewer` run on the task's
diff, in parallel with `check.sh full`; the `library-reviewer` where the
task reads files or changes motd's I/O; the `agent-skills:security-auditor`
where this plan names it (files read as root at every login). Briefs say:
edit nothing, run sb only with `SB_LOG_DIR` in the scratchpad, test data
invented, the public-repository rules, never read `/srv`.

### Task 1: sb-toilet: font files, the term font, and the capture (M)

The crate with `run` for `-f term <words>` and the font reader, judged by
the first goldens.
- **Acceptance:**
  - `tests/capture.sh` builds libcaca `v0.99.beta20` and toilet `57eff2e`
    in a throwaway `ubuntu:<release>` container (`--rm`; its name prefix
    and CPU set from the caller's environment, `CAPTURE_PREFIX` and
    `CAPTURE_CPUS`), checks the fixture fonts against the release's
    files, and writes the goldens; its three modes work (choice 4).
  - The term font's goldens pass (the specs' titles, a tab, SGR, a cursor
    move, CJK, an emoji, wrapping at 80, a newline in a word); the file
    reader's unit tests pass (plain, gzip, two members, ZIP with an extra
    field, truncated ZIP, directory, FIFO, each cap).
  - Workspace member, deny.toml wrapper (`sb-motd` only), no `#[expect]`.
- **Proof:** the goldens; a planted change in the importer's tab rule
  fails them (shown in the commit body); mutation on the changed code.
- **Files:** `Cargo.toml`, `deny.toml`, `crates/toilet/{Cargo.toml,src/lib.rs,src/render.rs,src/term.rs,src/caca/{mod,charset,file,import,export}.rs}`, `crates/toilet/tests/{golden.rs,capture.sh,fixtures/}`.
  More than five files: the crate's first slice can't be smaller and
  still produce output; the review covers it as one diff.
- **Reviews:** code-reviewer; library-reviewer on `caca/file.rs`.

### Task 2: sb-toilet: FIGfonts (M)

- **Acceptance:** every fixture font (toilet spec, "The fixture fonts")
  × every title matches its golden: parsing, hardblanks, code-tagged
  glyphs, the six smushing rules, the default mode per font, wrapping by
  glyph, the ignored right-to-left setting; the matrix's `check` mode
  passes for all 39 font files on 26.04.
- **Proof:** goldens; a planted change to one smushing rule fails a named
  case; mutation.
- **Files:** `crates/toilet/src/caca/figfont.rs`, `src/render.rs`,
  `tests/fixtures/`.
- **Reviews:** code-reviewer.

### Task 3: sb-toilet: toilet's options and stdin (M)

- **Acceptance:** glibc `getopt_long`'s rules and messages (permutation,
  `--`, abbreviations, `-fname`, `--font=name`, each error), with Debian's
  `c` and `--center` in the option set; `-f`, `-d`,
  `-w` (`atoi`), `-t` keeping the width, `-s -S -k -W -o`, `-h`, `-v`,
  `-I 0..4`; stdin in 1023-byte pieces and a NUL; the font lookup's
  order with `./<font>`; every case's golden passes.
- **Proof:** goldens; a unit test per getopt rule; mutation.
- **Files:** `crates/toilet/src/args.rs`, `src/lib.rs`, `src/render.rs`,
  `tests/fixtures/`.
- **Reviews:** code-reviewer.

### Task 4: sb-toilet: filters, colours and exports (M)

- **Acceptance:** canvas attributes; `crop`, `gay`, `metal`, `flip`,
  `flop`, `180`, `rotate`, `left`, `right`, `border`, Debian's `center`
  and `-c`, alone and chained;
  `utf8` with colour, `utf8cr`, `ansi` (CP437); `-F list`, `-E list`
  (three formats); every other format, `--irc` and `--html` refused with
  ``unknown export format `<fmt>'``, exit 255; the term font keeps an SGR
  title's colour (the research's one miss).
- **Proof:** goldens for each; the matrix's `check` on 26.04; mutation.
- **Files:** `crates/toilet/src/filter.rs`, `src/caca/{mod,transform,frame,export}.rs`, `tests/fixtures/`.
- **Reviews:** code-reviewer.

### Task 5: sb-toilet: limits and hostile input (S)

- **Acceptance:** every limit in the toilet spec, each with a test at and
  past it; `error: banner too large`; a seeded loop of mutated fixture
  fonts and generated titles with no panic and bounded memory; the slowest
  case at the limits within 250 ms on the production profile (toilet
  criterion 6, measured with hyperfine, recorded in the commit).
- **Proof:** the tests; a planted removal of one cap fails its test.
- **Files:** `crates/toilet/src/{lib,caca/file,caca/mod}.rs`, `tests/hostile.rs`.
- **Reviews:** code-reviewer; security-auditor on the crate (fonts are
  host files read as root).

### Checkpoint A: sb-toilet complete

- `check.sh full` passes (`check full: all passed` in the log).
- The matrix's `check` mode on 22.04, 24.04 and 26.04: every font file of
  each release × every case identical to the newest build; `compare` mode's
  summary matches the platform note (200/200, 129/129), or the note and
  the motd spec's Differences are corrected.

### Task 6: sb-boxes: the config, its lookup and its messages (M)

- **Acceptance:**
  - `tests/capture.sh` builds boxes `cebddf7` with Debian's `GLOBALCONF`
    and has the three modes; 22.04's design file is used only inside its
    container.
  - The lexer and parser for the whole grammar, speed mode, aliases,
    `parent` and `parent :global:`; `Lookup` in boxes' order; every message
    in the boxes spec's table byte for byte, from goldens on invented
    config files; `Error::NoConfig` only when nothing is found.
  - 24.04's and 26.04's design files copied unchanged with `PROVENANCE.md`.
- **Proof:** goldens; a test per lookup step on temporary directories; a
  planted swap of two lookup steps fails; mutation.
- **Files:** `Cargo.toml`, `deny.toml`, `crates/boxes/{Cargo.toml,src/lib.rs,src/discovery.rs,src/lexer.rs,src/parser.rs}`, `crates/boxes/tests/{golden.rs,capture.sh,fixtures/}`.
- **Reviews:** code-reviewer; library-reviewer on `discovery.rs`.

### Task 7: sb-boxes: drawing and replace rules (M)

- **Acceptance:** `-a hc -p h8` for sb-go's 59 designs in 24.04's and
  26.04's files × the specs' texts; the replace rules on fancy-regex with
  PCRE2's ASCII classes and the extended replacement syntax; `headline`
  among them. fancy-regex 0.20.2's production size measured in a scratch
  build (outside the repo), recorded in the commit; above 400 KB, stop and
  ask whether `headline` gets a special case instead (boxes spec,
  Boundaries).
- **Proof:** goldens; the matrix's `check` on 26.04 for all 72 designs;
  mutation.
- **Files:** `crates/boxes/src/{text,input,rules,generate}.rs`, `Cargo.toml` (fancy-regex), `tests/fixtures/`.
- **Reviews:** code-reviewer.

### Task 8: sb-boxes: colour, widths and limits (S)

- **Acceptance:** escapes kept with `colour` and taken out without (as
  2.3.2's `--color`/`--no-color`); widths for CJK, combining marks, emoji
  with and without variation selectors, ZWJ, invalid UTF-8 as `?`; every
  limit with a test at and past it; the hostile loop; the slowest case
  within 250 ms (boxes criterion 5).
- **Proof:** goldens; a planted change to the variation-selector rule
  fails its case; mutation.
- **Files:** `crates/boxes/src/{text,lib,parser}.rs`, `tests/hostile.rs`, `tests/fixtures/`.
- **Reviews:** code-reviewer; security-auditor on the crate.

### Checkpoint B: sb-boxes complete

- `check.sh full` passes.
- The matrix's `check` mode on the three releases: every design of each
  file (59, 61, 72) × every text identical to boxes 2.3.2; `compare`
  matches the platform note (295/295 under `C.UTF-8`, 236/295 under `C`,
  the variation-selector rows).

### Task 9: motd draws the title with the ports (M)

`sb motd --title T --font F --type D` without toilet or boxes on the host.
- **Acceptance:**
  - motd's title path calls `sb_toilet::run(["-f", font, title])` then
    `sb_boxes::draw(type, …, padding 8, colour)` on cli-core's blocking
    pool, still beside collection (decision 25).
  - The fallbacks (motd spec, Command flow step 5, amended): no fonts'
    directory → `--- <title> ---` and today's warning; no config →
    toilet's output alone and today's warning; every other failure →
    today's failing-child warnings with the programs' texts and codes;
    boxes' notes in the run log. The warnings name what is missing (motd
    Difference 44).
  - `Tools` holds the font paths and the boxes `Lookup`; the stand-in
    `toilet` and `boxes` leave `banner.rs`'s title tests and
    `crates/sb/tests/motd.rs`; end-to-end runs use a fixture font in the
    working directory and `BOXES` (choice 5).
  - The production binary's size measured against the ratchet (ceiling
    23,722,171 bytes); within it, recorded in the commit; past it, stop:
    an ADR and the maintainer's approval (CONSTRAINTS.md).
- **Proof:** unit tests for each fallback and failure path with fixture
  directories; e2e with Saltbox's 01-motd flags piped with
  `CLICOLOR_FORCE=1`; a planted swap of the two fallbacks fails.
- **Files:** `crates/motd/{Cargo.toml,src/banner.rs,src/lib.rs}`, `crates/sb/tests/motd.rs`, `crates/motd/tests/fixtures/`.
- **Reviews:** code-reviewer; library-reviewer (the blocking-pool call
  and the removed children); security-auditor (root reads of host files at
  login).

### Task 10: motd's banner file through the port (S)

- **Acceptance:** `--banner-file-toilet` runs `sb_toilet::run(<shlex
  words>, <file bytes>)`; `fonts_missing()` → the file's text and today's
  warning; other failures → today's warnings; the remaining stand-in
  tests replaced; e2e with `-F border`, `-c` and a refused `-E svg`.
- **Proof:** unit and e2e tests; mutation.
- **Files:** `crates/motd/src/banner.rs`, `crates/sb/tests/motd.rs`.
- **Reviews:** code-reviewer; library-reviewer.

### Task 11: time and records (S)

- **Acceptance:**
  - Timed on the production build (hyperfine, 3 warm-up, 30 runs) in a
    throwaway `ubuntu:24.04` container with `figlet toilet boxes`
    installed, against main at 94a25834 in the same container: `sb motd
    --distro --kernel --title Saltbox --font ivrit --type parchment` and
    `--all` with the motd fixtures; `sb --help` and `sb version` within
    their 10 ms budget. Expected: about 3 ms less for the former, `--all`
    unchanged. Recorded in the commit and the motd spec's verification
    notes.
  - CHANGELOG (Changed: the banner needs no `toilet` or `boxes`; glyphs
    at login) and MIGRATING (Differences 39 to 43 as user notes).
- **Proof:** the timing numbers; `check.sh full`.
- **Files:** `CHANGELOG.md`, `MIGRATING.md`, `docs/specs/motd.md`.
- **Reviews:** code-reviewer on the docs with the task's code range.

### Checkpoint C: done

- `check.sh full` passes, the ratchets included.
- Both matrices on the three releases with the final crates.
- **The banner end to end in containers** (the maintainer's rule: what
  agents can't test is left to users' reports after a release, so
  everything agents can test is tested here). The production binary
  `check.sh full` built runs in throwaway containers of 22.04, 24.04 and
  26.04, as root under `env -i` with `SB_LOG_DIR` in the work folder, as
  Saltbox's 01-motd runs it (`CLICOLOR_FORCE=1`, `--all --title
  'Saltbox' --font ivrit --type parchment`, piped):
  - with `figlet`, `toilet-fonts` and `boxes` installed: the banner equals
    the newest builds' `toilet -f ivrit Saltbox | boxes -d parchment -a hc
    -p h8` in the same container, and with `--font smblock` the glyphs
    show, where the packaged boxes under `env -i` shows `?`;
  - on a default install (none of the three): `--- Saltbox ---` and the
    warning naming `/usr/share/figlet`; `--font term` draws the title;
  - with fonts but no `boxes`: toilet's output and the boxes warning;
  - `--banner-file-toilet` with `-F border:gay`, `-c` and `-E svg`.
  The outputs are compared by the capture scripts' `check` mode and kept
  in the work folder, not the repository.
- Every standing agreement walked (worktrees removed, no capture output
  left in the repo).

## Floor-guard approvals the work may need

Never written by an agent (ADR-029): a change that needs one is saved as
a patch with its draft commit message outside the repository and
reported with the rule, the path and the reason, and the work goes on
with what doesn't depend on it. The ones that may come up:
- **`mutation-scope-narrowed`** (scripts/check.sh): only if the mutation
  pass on the two crates is too slow under every crate's tests and an
  entry `MUTATION_TESTERS[sb-toilet]="sb-motd sb"` (and `sb-boxes`) is
  proposed. Default: no entry.
- **`ban-skipped`** (deny.toml): only if cargo-deny needs a duplicate's
  `skip` for fancy-regex's dependencies. The wrappers entries aren't a
  finding.
- **An `#[expect]`** with its Exceptions row: none planned; the ports use
  checked conversions instead of `as`.
- **The size ratchet:** only if Task 9 measures past the tolerance (an
  ADR then).

Reported only, judged by the reviewer from the commit message (no
approval): the stand-in tests and their assertions removed in Tasks 9 and
10, each named with its replacement.

Not a finding: test lines naming `/usr/share/figlet` or
`/etc/boxes/boxes-config` (the defaults' tests) carry the comment the
`host-read` rule asks for, and read nothing.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| A libcaca or boxes quirk the goldens miss | Med | matrix over every font and design file of each release; edge texts in both specs; the capture's `compare` mode |
| fancy-regex 0.20.2 larger than 0.14.0 | Med | measured in Task 7 before motd links it; the special case is the fallback, asked first |
| Size ratchet room shared with other lanes | Med | measured in Task 9 on the production build; stop and ask past it |
| `unicode-width` and libunistring disagree on a character | Low | goldens on CJK, combining, emoji, ZWJ; known limit in the boxes spec |
| A user's design uses PCRE2-only syntax | Low | known limit; the design falls back with the error; no shipped design does |
| Containers slow the host | Low | pinned CPUs, `--rm`, one release at a time, capped |

## Open questions

None: Q1 and Q2 were answered on 2026-12-02 (motd spec).
