# Spec: `boxes` (approved 2026-12-02)

Approved by the maintainer as drafted (2026-12-02). It covers the `boxes` module of the
capability map: the `sb-boxes` crate, sb's own port of the drawing half of
the boxes program. `sb motd` frames its title with it in place of `boxes -d
<type> -a hc -p h8` (motd spec, decision 30;
[ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)). Its
sibling is the [`toilet` spec](toilet.md). Behaviour per Ubuntu release is
in [docs/platform-notes/toilet-and-boxes.md](../platform-notes/toilet-and-boxes.md).

## Decisions this spec builds on (the maintainer, 2026-12-02)

1. `sb motd`'s banner stops running `boxes`; sb's own Rust port draws the
   box.
2. Box designs are read from the host's boxes config, found in boxes' own
   lookup order. At a login with no `HOME` that is
   `/etc/boxes/boxes-config`. Nothing is bundled; users' edited designs
   keep working.
3. When the files aren't there, today's fallback and its warning remain
   (motd spec, Command flow step 5).
4. An unknown design gives boxes' own message and exit code.
5. Under Saltbox's C-locale login (`env -i`), boxes shows a non-ASCII
   character as `?`. sb shows the glyph instead (motd spec, Difference 39).
6. The port is of the newest upstream release, one engine on every Ubuntu
   release; the designs still come from the host.

## Assumptions

1. **The newest upstream release** (checked 2026-12-02 against
   https://github.com/ascii-boxes/boxes): tag
   [`v2.3.2`](https://github.com/ascii-boxes/boxes/releases/tag/v2.3.2),
   commit `cebddf7abf4d6a5e0846678263f9e420424b57bd` (2026-08-29), the
   head of the default branch that day. GPL-3.0-only. Ubuntu ships
   2.1.1 (22.04, GPL-2.0-only), 2.2.1 (24.04) and 2.3.1 (26.04), each
   built with Debian's `GLOBALCONF = /etc/boxes/boxes-config`.
   - Since 2.3.1, 2.3.2 changed the width of an emoji followed by a
     variation selector (`e7c88dc`, `9a0a012`), right padding removal on
     blank lines (removal only, which sb doesn't use), Windows builds,
     tests and memory leaks.
2. **One engine on each release's file, measured** (2026-12-02; the
   platform note has the method): boxes 2.3.2, built from source in a
   throwaway container with Debian's `GLOBALCONF` and run under
   `LANG=C.UTF-8` on each release's own `boxes-config`, against that
   release's packaged boxes:
   - 295 of 295 cases identical per release (sb-go's 59 designs × 5
     invented inputs drawn with toilet, stdout and exit code) when the
     packaged boxes also runs under `C.UTF-8`;
   - 236 of 295 under the packaged boxes' C locale, today's login: the 59
     others are the one input with non-ASCII glyphs, in every design
     (decision 5);
   - emoji with a variation selector (`❤️`, `☺️`) make the box one
     column wider than 2.3.1 and older drew it, in every boxed design
     tried (motd spec, Difference 41);
   - 2.3.2 reads the 2.1.1, 2.2.1 and 2.3.1 design files with no message
     on stderr (`-l` and `-q '(all)'` exit 0), and draws every design in
     each (59, 61 and 72) with exit 0;
   - the unknown-design message and exit code are the same.
3. **How sb calls boxes today:** `boxes -d <type> -a hc -p h8`, toilet's
   output on stdin, under the login's empty environment (`env -i`: no
   `HOME`, no `BOXES`, no `TERM`, the C locale). sb-go's 59 designs are
   checked before boxes runs (motd spec, Command flow step 3).
4. **The research port** (about 1,025 lines) reproduced boxes 2.3.1 for
   sb's call, 885 of 885 cases over the three releases. It found the
   design, parsed in boxes' speed mode, and used fancy-regex for the
   replace rules. It is evidence, not the design: it skipped parent
   configs, the environment's lookup paths and most error texts.

## Objective

`sb-boxes` draws text in a box design the way boxes 2.3.2 draws it for
`-d <design> -a hc -p h<n>`, reading the design from the boxes config
boxes would find, and fails with boxes' own message and exit code where
boxes would. Success is byte-identical output to the newest boxes under a
UTF-8 locale, on every design file of the supported releases.

Non-goals: removing or repairing boxes (`-r`, `-m`), listing (`-l`) or
querying designs, other alignments and paddings, `-c` command-line
designs, `-n` encodings (the text is always UTF-8), and output files.

## The API at the crate boundary

```rust
/// Where boxes looks for its config: the environment it reads, and the
/// global locations (Debian's GLOBALCONF first). The tests point all of
/// them at temporary directories.
#[derive(Clone, Debug)]
pub struct Lookup {
    pub boxes: Option<PathBuf>,           // $BOXES
    pub home: Option<PathBuf>,            // $HOME
    pub xdg_config_home: Option<PathBuf>, // $XDG_CONFIG_HOME
    pub global_file: PathBuf,             // /etc/boxes/boxes-config
    pub global_dirs: Vec<PathBuf>,        // /etc/xdg/boxes, /usr/local/share/boxes, /usr/share/boxes
}

impl Lookup {
    /// The process's `BOXES`, `HOME` and `XDG_CONFIG_HOME`, and Ubuntu's
    /// global locations.
    pub fn from_env() -> Self;
}

/// How to draw: `-a hc` always; `-p h<padding>`; and whether escape
/// sequences in the text are kept (boxes' `--color`) or taken out
/// (`--no-color`).
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub padding: u16,
    pub colour: bool,
}

/// The text in the box, and the messages boxes would have printed on
/// stderr while still succeeding (a parent config that isn't there, a
/// design skipped for a syntax error), for the run log.
#[derive(Debug)]
pub struct Drawn {
    pub text: String,
    pub notes: Vec<String>,
}

/// `boxes -d <design> -a hc -p h<padding>` on `text`.
///
/// # Errors
/// [`Error::NoConfig`] when no config file is found anywhere (boxes'
/// `Can't find config file.`), [`Error::Failed`] for every other way
/// boxes ends with a non-zero code.
pub fn draw(design: &str, text: &[u8], draw: Draw, lookup: &Lookup) -> Result<Drawn, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No config file found: what motd reads as "the files aren't there".
    #[error("boxes: Can't find config file.")]
    NoConfig,
    /// boxes' stderr, byte for byte, and its exit code.
    #[error("{stderr}")]
    Failed { code: u8, stderr: String, detail: String },
}
```

- The crate reads the config files it finds and nothing else. It reads no
  environment except in `Lookup::from_env`, starts no process and spawns
  no thread; motd runs it on cli-core's blocking pool.
- Nothing else is public: the config model, the regex engine and the
  shapes stay private (M-DONT-LEAK-TYPES).

## Behaviour kept (boxes 2.3.2)

- **The config grammar** (`src/lexer.l`, `src/parser.y`,
  `src/parsecode.c`), whole, because users' files may use any of it:
  `BOX <name>[, <alias>...]` … `END <name>`; `parent`; `sample` …
  `ends`; `shapes` with the 16 shapes; `elastic`; `padding`; `indent`;
  `replace` and `reverse` rules with `global` and `once`; `delimiter`
  (`delim`); `tags`; the free keywords (`author`, `designer`, `revision`,
  `created`, `revdate`); comments and the quoting rules. Speed mode is
  kept: designs before the one asked for are checked for syntax but not
  built, and the search stops at the first design whose name or alias
  matches, case-insensitively. The strings and samples the parser drops
  there are not built either, only checked for a character
  `bxs_from_unicode` refuses, whose message comes at the same moment
  (the maintainer, 2026-12-03).
- **Parent configs:** `parent <file>` and `parent :global:` (the global
  locations only), each file read once, in boxes' order; a parent that
  isn't there is a note and the search goes on, as boxes does.
- **Input** (`src/input.c`, `src/tools.c`, `src/unicode.c`,
  `src/bxstring.c`): the text decoded as UTF-8, an invalid sequence read
  as `?` (iconv's question-mark mode, as boxes under `C.UTF-8`); tabs
  expanded to 8; trailing white space cut; the design's indent mode;
  empty input draws nothing, exit 0.
- **Escape sequences:** with `colour`, kept and not counted in widths;
  without it, taken out first, as boxes 2.3.2's `--color` and
  `--no-color`. motd passes its own colour decision (motd spec,
  Difference 41).
- **Replace rules** (`src/regulex.c`): applied to each input line in
  order, each globally unless `once`, with PCRE2's semantics for boxes'
  options: no UTF or UCP mode, so `\d`, `\w`, `\s`, `\b` and caseless
  matching are ASCII (caseless matching aside: Known limits); the
  replacement in `PCRE2_SUBSTITUTE_EXTENDED`
  syntax (`$n`, `${n}`, `${name}`, `$$`, backslash escapes, `\U`, `\L`,
  `\u`, `\l`, `\E`).
- **Generation** (`src/generate.c`, `src/shape.c`): the shapes and their
  elastic sides, the design's minimum size and padding with `-p h<n>`
  overriding the left and right, each line centred (`-a hc`), trailing
  blanks cut, output in UTF-8. sb cuts a line's trailing blanks without
  measuring its columns, which neither the cut nor the output reads (the
  maintainer, 2026-12-03).

## Config lookup (boxes' order, `src/discovery.c`)

1. `$BOXES`: a readable file, or a directory holding one of `.boxes`,
   `box-designs`, `boxes-config`, `boxes` (in that order). If it is set
   and nothing is found there, boxes stops with its message (below).
2. Otherwise, in order, the first directory that opens and holds one of
   those four names: `$HOME`, `$XDG_CONFIG_HOME/boxes`,
   `$HOME/.config/boxes`; then the file `/etc/boxes/boxes-config`; then
   the directories `/etc/xdg/boxes`, `/usr/local/share/boxes`,
   `/usr/share/boxes`. An unset variable skips its entry; a directory
   counts as a file only when it isn't one (`stat`).
3. Otherwise `boxes: Can't find config file.` (`Error::NoConfig`).

At Saltbox's login (`env -i`) only step 2's global entries apply, so the
design file is `/etc/boxes/boxes-config` when the package is installed.

## Errors and exit codes

boxes' texts, each line prefixed `boxes: `, byte for byte; every failure
exits 1 (measured on 2.3.2 and the three packages, invented files):

| Case | stderr |
|---|---|
| no config anywhere | `boxes: Can't find config file.` |
| `$BOXES` names nothing | `boxes: Couldn't find config file at '<path>' from BOXES environment variable` |
| `$BOXES` is a directory without a config | `boxes: Couldn't find config file in directory '<dir>'` |
| the design isn't there | `boxes: unknown box design -- <name>` |
| a syntax error (a note; parsing goes on to the next design) | `boxes: <file>: line <n>: syntax error`, `boxes: <file>: line <n>: skipping to next design` |
| a parent that isn't there (a note) | `boxes: <file>: line <n>: parent config file not found: <path>` |
| a design's other faults | parsecode.c's and shape.c's texts, as boxes prints them |
| a replace rule that doesn't compile or match | `boxes: <file>: line <n>: ` and the engine's reason (sb's wording: PCRE2's reasons aren't reproduced; Known limits) |
| a file or the output over a limit (sb's) | `boxes: <file>: config file too large`, `boxes: box too large` |

Notes go to `Drawn::notes` on success, as boxes printed them on stderr
while exiting 0. They aren't shown today (sb takes boxes' stdout when it
exits 0); motd writes them to the run log.

## Unicode and width

- The text is always UTF-8, whatever the process locale (decision 5).
  The config is read as UTF-8, as boxes 2.3 reads it
  (`CONFIG_FILE_ENCODING`); a golden pins what a byte that isn't UTF-8
  becomes.
- Widths follow libunistring's `uc_width` for a UTF-8 locale, as boxes
  2.3.2 computes them on 26.04's libunistring 1.3: through
  `unicode-width` 0.2.3 (already in the tree), with boxes 2.3.2's own
  rules on top (a variation selector makes the emoji before it two
  columns; control characters count 0; `is_blank` is TAB or libunistring's
  `uc_is_blank`). The goldens hold CJK, combining marks, emoji with and
  without variation selectors, ZWJ sequences and East Asian ambiguous
  characters, so a mismatch between the crate's tables and libunistring's
  shows as a failing case.

## Limits on input and untrusted files

Design files are files on the host, read as root at every login.
Ubuntu's largest is 82 KB.

| What | Limit | Over it |
|---|---|---|
| a config file | 4 MiB, opened without blocking, a regular file only | `config file too large` / not a file: as unreadable |
| config files per run (the first and its parents) | 16 | further parents are notes, skipped |
| a shape | 256 lines of 1,024 columns | the design's fault, boxes' message form |
| the text | 1 MiB (motd gives toilet's output, itself capped at 1 MiB) | `box too large` |
| the box drawn | 1 MiB, as sb-exec kept boxes' stdout | `box too large` |
| the box before it is built | 16 Mi cells | `box too large` |
| a line of the box before it is written | 1 Mi characters when a shape's or the text's part is added, escape sequences included (they take no columns, so the cells don't bound them) | `box too large` |
| a replace rule | regex's compiled size limit (10 MiB), fancy-regex's backtrack limit (1,000,000 steps) and program size (100,000) | the rule's error |
| a replace rule's pattern | 4,096 characters | `boxes: <file>: line <n>: pattern longer than 4096 characters` |
| a rule's result for one line | 1 MiB | `boxes: box too large` |
| the rules' searches in one drawing | 128 Mi units, each search counting the rest of the line from where it starts, plus one | `boxes: <file>: line <n>: replace rules past sb's work limit` |
| the text's lines | 65,536 | `boxes: box too large` |
| the messages kept | 1 MiB, then `boxes: <N> more messages left out (sb keeps 1048576 bytes of them)` and the last message | — |
| parents past the file limit | one note: `boxes: <N> parent config files skipped: sb reads at most 16 config files` | — |

No timeout: the limits bound the work (Success criterion 5).

## Tech Stack

| Crate | Version | Why | Docs | In Cargo.lock |
|---|---|---|---|---|
| fancy-regex | 0.20.2 (latest, 2026-11-11; 120.9M downloads in 90 days) | replace rules: lookaround and backreferences as PCRE2 has them; patterns without them run on regex's engine | https://docs.rs/fancy-regex/0.20.2/fancy_regex/ | **no** (0.11.0 is in the lock for an optional dependency, not built) |
| regex | 1.13.1 | through fancy-regex | https://docs.rs/regex/1.13.1/regex/ | yes |
| unicode-width | 0.2.3 | widths (above); its tables are Unicode 18.0.0, two versions past 26.04's libunistring 1.3 (Unicode 16.0), so a character assigned in 17 or 18 may differ | https://docs.rs/unicode-width/0.2.3/unicode_width/ | yes |
| regex-syntax | 0.8.11 | the emoji properties boxes 2.3.2's widths read, from its Unicode 16.0.0 tables, libunistring 1.3's version (icu_properties 2.4's data is Unicode 18.0.0) | https://docs.rs/regex-syntax/0.8.11/regex_syntax/ | yes (sb-config) |
| rustix (`fs`) | 1.1.6 | the `O_NONBLOCK` open and `fstat` | https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html | yes |
| thiserror | workspace | `Error` | — | yes |

**Why fancy-regex** (measured):
- 11 of sb-go's 59 designs carry replace rules in 2.3.1's file; 10
  compile with the regex crate; `headline`'s needs negative lookahead
  (`((?:\x1b\[[0-9;]*m)+(?!\x1b).(?!$))|…`), which regex lacks.
- Size, production profile: fancy-regex 0.14.0 added 265,904 bytes alone
  (1,779,824 to 2,045,728), and both ports with it 404 KB; a special case
  for `headline` instead would save those 266 KB. The tree's room under
  the size ratchet is about 1.07 to 1.13 MB (ceiling 23,722,171; recent
  gates 22,591,680 to 22,649,152), so the ports use about 37% of it with
  fancy-regex and 13% without.
- Time: parsing the design 0.1 ms, drawing 4 µs, either way.
- The choice: fancy-regex, so a user's edited design with a lookaround or
  a backreference, or an edited `headline`, keeps working (decision 2); a
  special case covers only the shipped `headline` and refuses every other
  such rule. 0.20.2, measured 2026-12-02 the same way: +285,128 bytes
  (1,754,112 to 2,039,240), under the 400 KB line, so it stays.
- Not used: the `pcre2` crate (links the C library, not on a default
  install, `unsafe`); regex alone (above).

**Not used for the whole port:** no crate draws boxes' designs (the
research's crates.io searches for boxes, ASCII boxes and text box drawing,
2026-12-02, found none that reads boxes' config).

## Commands

```
Check:    scripts/check.sh fast | task | full
Test:     cargo test -p sb-boxes
Capture:  crates/boxes/tests/capture.sh RELEASE OUT [--all-designs]   (a throwaway container, by hand)
Matrix:   SB_BOXES_GOLDEN=OUT cargo test -p sb-boxes --test golden
```

## Project Structure

```
crates/boxes/                   sb-boxes
  src/lib.rs                    draw(), Lookup, Draw, Drawn, Error, the limits
  src/discovery.rs              boxes' lookup order, parent configs
  src/lexer.rs                  lexer.l: tokens, delimiters, sample blocks
  src/parser.rs                 parser.y and parsecode.c: designs, speed mode, messages
  src/text.rs                   bxstring.c, unicode.c, tools.c: the text model, escapes, widths
  src/input.rs                  input.c: reading, tabs, indent
  src/rules.rs                  regulex.c: the replace rules on fancy-regex
  src/generate.rs               generate.c, shape.c: shapes, sides, alignment, padding
  tests/golden.rs               every golden case
  tests/capture.sh              builds boxes v2.3.2 and captures the goldens per release
  tests/fixtures/designs/       design files copied unchanged (24.04's, 26.04's), PROVENANCE.md; invented ones
  tests/fixtures/cases.txt      the cases; expected/ their outputs from boxes 2.3.2; decided/ the
                                decided differences, written from this spec; designs/, stdin/,
                                lookup/, global/ their inputs
```

Workspace: `sb-boxes = { path = "crates/boxes" }`. deny.toml: an entry for
`sb-boxes` whose only wrapper is `sb-motd`.

Licence: GPL-3.0-only, as the workspace and as boxes 2.3.2. Each module's
header names the boxes file it ports and boxes' copyright (Thomas Jensen
and the boxes contributors). Nothing is taken from 2.1.1 (GPL-2.0-only):
22.04's behaviour is observed through its output, never its code or its
design file.

## Code Style

```rust
/// discovery.c, `locate_config_in_dir`: the names boxes tries in a
/// directory, in its order (not the MinGW list).
const CONFIG_NAMES: [&str; 4] = [".boxes", "box-designs", "boxes-config", "boxes"];
```

## Testing Strategy

Every expected output comes from the real boxes, never from the port, and
every text is invented (CLAUDE.md, "Public repository rules").

- **Goldens** (`tests/golden.rs`, the gate): each case is the design, the
  text, the colour switch, and boxes 2.3.2's stdout, stderr and exit code
  for `-d <design> -a hc -p h8` under `LANG=C.UTF-8` with `--color` or
  `--no-color`.
  - Designs: sb-go's 59 in 24.04's and 26.04's files (both GPL-3.0,
    copied unchanged with `PROVENANCE.md`), and invented design files for
    every grammar feature, parent configs, aliases, speed mode, syntax
    errors, each rule form, every replacement syntax at its edges
    (conditionals' texts with escapes, quotes, case forcing and nesting;
    each form cut by the end; groups past the last), and every message.
  - Texts: toilet's output for the toilet goldens' titles in five fonts;
    a tab, leading indent, blank lines, an empty text; CJK, combining
    marks, emoji with and without variation selectors, a ZWJ sequence,
    keycaps, modifiers and ZWJ sequences at the width rules' edges,
    invalid UTF-8; SGR colours with colour on and off, trailing blanks
    around them.
  - Lookup: `Lookup` pointed at temporary directories for each step of
    the order, an unset `HOME`, `BOXES` at a file, a directory and nothing.
- **Capture** (`tests/capture.sh`, by hand when the cases change): for
  each of 22.04, 24.04 and 26.04, a throwaway `ubuntu:<release>` container
  (`--rm`, its CPUs pinned) builds boxes at `cebddf7` with Debian's
  `GLOBALCONF`, installs the release's `boxes` package for its design
  file and its program, and runs every case with the newest build (the
  expected files) and with the packaged boxes under `C` and `C.UTF-8`
  (printed as a comparison for the motd spec's Differences and the
  platform note, not committed). 22.04's design file is used only inside
  its container. Run-specific values: none.
- **Matrix** (by hand at the checkpoints): the same script with the test
  binary mounted, comparing sb-boxes with the newest build for every
  design of each release's file (59, 61, 72) and every text.
- **Unit tests:** the lexer and parser on invented snippets, each width
  rule, escape handling, tab expansion, each generation rule, the limits.
- **Hostile input:** a bounded loop over mutated design files and texts
  (seeded, no new dependency): no panic, no allocation beyond the limits,
  a catastrophic pattern stopped by the backtrack limit.
- **Gates:** CONSTRAINTS.md. The mutants that change nothing sb-boxes
  can show are listed with the reason in `tests/equivalent-mutants.md`;
  they stay missed in the score.

## Boundaries

- **Always:** keep each ported function's boxes reference; take expected
  outputs only from boxes 2.3.2; read only the config files the lookup
  finds.
- **Ask first:** dropping fancy-regex for a `headline` special case;
  supporting another alignment or padding; a new dependency; changing a
  limit.
- **Never:** run a process; bundle a design file in the binary; copy
  anything from boxes 2.1.1; commit 22.04's design file or a captured
  value from anything but an invented input.

## Success Criteria

1. Every golden case passes: stdout, stderr and exit code identical to
   boxes 2.3.2's.
2. The matrix run is identical for every design of each release's file
   and every text, against boxes 2.3.2 built on that release, but where
   the build links an older library than 26.04's: on 22.04 and 24.04,
   libunistring 1.0 and 1.1 turn an encoded surrogate or a code point past
   U+10FFFF into one `?` (1.3 and sb: one per byte), and PCRE2 10.39 and
   10.42 refuse some replacement forms 10.46 takes (`$&`, `$<name>`, `\1`,
   `\g<1>`) or combine case forcing differently. sb follows 26.04's
   libraries, the newest; no shipped design uses those forms. Measured
   2026-12-02: 1921 of 1921 cases on 26.04, 1662 of 1789 on 24.04, 1640
   of 1765 on 22.04, every difference one of these.
3. `Error::NoConfig` only when no config is found; every boxes message
   above byte for byte.
4. No design file or text panics or allocates past the limits: the
   hostile-input tests pass under the mutation gate.
5. The slowest invented case at the limits (a 1 MiB text in `headline`)
   ends within 250 ms on the production build; Saltbox's default
   (`parchment`, toilet's `Saltbox` in `ivrit`) draws in under 1 ms,
   config parse included.
6. The library-reviewer has run on `discovery.rs` (the only I/O).

## Decisions

1. **The crate is `sb-boxes`, module id `boxes`,** independent of
   `sb-toilet`: boxes frames any text, and motd passes toilet's output.
2. **Only sb's call is ported:** `-a hc`, `-p h<n>`, colour on or off.
   The whole config grammar is ported, though, since any design file may
   be read.
3. **boxes 2.3.2, not each release's boxes** (decision 6 above). Measured
   identical for sb-go's designs on all three releases' files under a
   UTF-8 locale.
4. **Always UTF-8** (decision 5 above).
5. **fancy-regex for the replace rules** (Tech Stack, measured).
6. **Escape sequences follow sb's colour decision,** through `Draw::colour`,
   where boxes 2.3 asked terminfo whether `$TERM` has 8 colours and older
   boxes always kept them (motd spec, Difference 41).
7. **No config anywhere is a typed `NoConfig`,** the one failure motd
   reads as "the files aren't there"; every other failure keeps boxes'
   text and code.

## Known limits

- The rules' work budget counts each search as reading to the line's
  end, the only count that holds for any pattern, so a rule that matches
  empty everywhere is refused on a line of more than about 16,000
  characters, where boxes would draw it. Shipped designs' rules stay far
  below it (a mebibyte of text through `headline` uses about a sixth).
- 1 MiB through `headline` takes 220 to 270 ms on the production build,
  around the 250 ms of success criterion 5 depending on the host's load;
  motd's 5 s backstop bounds it in any case.
- Caseless matching (`(?i)`) folds Unicode, where boxes' PCRE2 without
  UCP folds ASCII only, and `$` doesn't also match before a final line
  break as PCRE2's does. No shipped design uses either.
- Where boxes 2.3.2 crashes (a control character it refuses in the text,
  a shape or a tag: SIGSEGV), sb prints the message boxes printed first
  and exits 1 (the `decided/` cases). A directory named as a parent is
  read as not found, a note, where boxes stops with a scanner error.
- Messages sb had to word itself, as the spec's Errors table allows:
  `config file too large`, `skipped, more than 16 config files`, `shape
  too large (more than 256 lines or 1024 columns)`, `box too large`; a
  message holding bytes that aren't UTF-8 is converted lossily.

- A replace rule written in PCRE2 syntax that fancy-regex doesn't accept
  (`\Q…\E`, recursion, callouts, some verbs) fails that design with the
  engine's reason, where boxes would have run it. No design shipped on
  any supported release uses them.
- Widths come from `unicode-width`'s tables, which follow a Unicode
  version that may differ from a release's libunistring for characters
  whose width changed; the reference is 2.3.2 on 26.04's libunistring 1.3.
