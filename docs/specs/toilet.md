# Spec: `toilet` (approved 2026-12-02)

Approved by the maintainer as drafted, with Debian's `-c` ported
(2026-12-02). It covers the `toilet` module of the
capability map: the `sb-toilet` crate, sb's own port of toilet and of the
parts of libcaca toilet draws with. `sb motd`'s banner uses it in place of
the `toilet` program (motd spec, decision 30; [ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md)).
Its sibling is the [`boxes` spec](boxes.md). Behaviour per Ubuntu release
is in [docs/platform-notes/toilet-and-boxes.md](../platform-notes/toilet-and-boxes.md).

## Decisions this spec builds on (the maintainer, 2026-12-02)

1. `sb motd`'s banner stops running `toilet` and `boxes`; sb's own Rust
   ports in workspace crates draw it.
2. Fonts are read from the host as toilet reads them: `.flf` and `.tlf`
   files, zipped ones too, and the built-in `term`, from
   `/usr/share/figlet` and the working directory. Nothing is bundled;
   users' own fonts keep working.
3. When the files aren't there, today's `--- <title> ---` fallback and
   its warning remain (motd spec, Command flow step 5).
4. An unknown font gives toilet's own message and exit code.
5. `--banner-file-toilet` covers every toilet option that draws to a
   terminal: fonts, filters and layout. Export formats are refused in
   toilet's own error style.
6. The port is of the newest upstream releases, one engine on every
   Ubuntu release; the fonts still come from the host.
7. Debian's `-c`/`--center` patch is ported too, so 26.04 keeps it and
   22.04 and 24.04 gain it (the motd spec's former Q2).

## Assumptions

1. **The newest upstream releases** (checked 2026-12-02 against
   https://github.com/cacalabs/toilet and https://github.com/cacalabs/libcaca):
   - **toilet 0.3.** The repository has no tags. Release 0.3 is commit
     [`57eff2e09293783e1ed78ce45e793a3f016215ac`](https://github.com/cacalabs/toilet/commit/57eff2e09293783e1ed78ce45e793a3f016215ac)
     ("Prepare ChangeLog for version 0.3", 2013-09-18); its `src/` is
     byte-identical to the `toilet_0.3.orig.tar.gz` that every supported
     Ubuntu release builds from. The default branch ends at `3eb9d58`
     (2016-09-27), unreleased. Its only code change renames the `gay`
     filter to `rainbow` (`be1054f`, 2015-05-05), which breaks `-F gay`;
     the rest adds fonts and touches the build. That is not ported.
   - **libcaca 0.99.beta20**, tag
     [`v0.99.beta20`](https://github.com/cacalabs/libcaca/releases/tag/v0.99.beta20),
     commit `373c88b9890e67bde91e6acb8f1c442e847d1203` (2021-10-19).
     The default branch has 18 commits since, up to `de48e1a`
     (2026-08-14), unreleased. Only one touches code toilet runs:
     `fb77acf` rewrites `caca_resize`'s overflow check without undefined
     behaviour. The port's own size checks (Limits) cover the same case.
   - **Newer than Ubuntu ships:** nothing for toilet. 22.04 ships libcaca
     beta19 and 24.04 and 26.04 beta20, each with Ubuntu's security
     patches. 26.04's toilet (0.3-5) carries Debian's
     `add-center-option.patch` (`-c`/`--center` and a `center` filter),
     which isn't upstream. It is ported (decision 7): the file at
     Debian's tag `debian/0.3-5`,
     <https://salsa.debian.org/debian/toilet/-/raw/debian/0.3-5/debian/patches/add-center-option.patch>,
     SHA-256 `2e964e337c605c89a20f3c03de3a4da1cd3ab26896c1de5ba9e8a71e6d04c9f1`, identical to the one in 26.04's source package;
     WTFPL-2 (`debian/copyright`), by Kirill Rekhov, 2025.
2. **One engine, the same output.** The newest releases, built from
   source in a throwaway container and run on each release's fonts,
   printed exactly what that release's toilet prints (measured
   2026-12-02; the platform note has the method):
   - 200 of 200 cases per release: 40 fonts (`term` and the 39 font
     files) × 5 invented titles, stdout and exit code;
   - 129 of 129 option cases per release: every filter, the five render
     modes, `-w`, `-t`, `-E utf8cr` and `-E ansi`, stdin input, on six
     fonts;
   - the unknown-font message and exit code.
   The 39 font files are the same bytes on 22.04, 24.04 and 26.04:
   figlet 2.2.5's 18 `.flf` (tag
   [`2.2.5`](https://github.com/cmatsuoka/figlet/tree/2.2.5), commit
   `38518633367046425e63fc3328888352ccaae9a3`) and toilet 0.3's 21 `.tlf`.
3. **The research ports** reproduced the title path byte for byte (200 of
   200 per release; 179 of 180 edge titles, the miss being an
   ANSI-coloured title in the `term` font, which needs the attributes
   this spec adds). They covered neither the options nor the filters.
   They are evidence, not the design.
4. **How sb calls toilet today** (motd spec, Command flow step 5): the
   title as `toilet -f <font> <title>`, and a banner file on stdin as
   `toilet <args>`, with `--banner-file-toilet`'s words split by shlex.
   toilet's stdin, stdout and stderr are pipes or `/dev/null` there, so
   `-t`'s terminal query never finds a terminal.

## Objective

`sb-toilet` turns toilet's arguments and input into the bytes toilet would
print, or into the failure toilet would end with, without a child process.
It is what `sb motd` draws its title with, and what it passes a banner file
through when `--banner-file-toilet` is set. Success is byte-identical output
to the newest toilet 0.3 with libcaca 0.99.beta20 on the same fonts and
arguments, for every option that draws to a terminal.

Non-goals: figlet's own renderer (toilet's differs: it ignores a font's
right-to-left setting, wraps by glyph and smushes by its own six rules);
the export formats that aren't terminal output;
libcaca's display drivers, dithering and image import.

## The API at the crate boundary

One entry point, shaped like the call it replaces, so motd's fallbacks and
warnings keep their rules (api-and-interface-design: the contract is
toilet's command line, which users already write in `--banner-file-toilet`).

```rust
/// Where toilet looks for a font: `-d`'s default, then the working
/// directory (toilet's `./<font>`).
#[derive(Clone, Debug)]
pub struct FontPaths {
    pub dir: PathBuf, // toilet's FONTDIR, /usr/share/figlet
    pub cwd: PathBuf, // what `./<font>` is joined to
}

impl FontPaths {
    /// `/usr/share/figlet` and the process's working directory.
    pub fn system() -> io::Result<Self>;
}

/// What `toilet <args>` prints on stdout, with `stdin` as its input.
/// stdin is read only when `args` hold no message word, as toilet reads it.
///
/// # Errors
/// [`Failure`] where toilet ends with a non-zero exit code.
pub fn run<A: AsRef<OsStr>>(args: &[A], stdin: &[u8], fonts: &FontPaths) -> Result<Vec<u8>, Failure>;

/// How toilet would have ended: its exit code, what it had written to
/// stdout and to stderr, byte for byte, and why, for the run log.
#[derive(Debug, thiserror::Error)]
#[error("toilet exited with code {code}")]
pub struct Failure { /* private fields */ }

impl Failure {
    pub fn code(&self) -> u8;            // 255 for toilet's `return -1`
    pub fn stdout(&self) -> &[u8];       // e.g. "Try `toilet --help' ..."
    pub fn stderr(&self) -> &str;        // e.g. "error: could not load font x\n"
    /// The font couldn't be loaded and the font directory isn't there
    /// at all: what motd reads as "the files aren't there".
    pub fn fonts_missing(&self) -> bool;
    /// The cause, for the run log: the file and the reason (not found, not
    /// a regular file, over a limit, not a font), never shown on screen.
    pub fn detail(&self) -> &str;
}
```

- Successful informational runs (`-h`, `-v`, `-I <n>`, `-F list`,
  `-E list`) return their text as output, exit 0, as toilet prints them.
- Nothing else is public: the libcaca port is a private module (`caca`),
  so its types never leak (M-DONT-LEAK-TYPES).
- The crate reads only the font files it is asked for. It reads no
  environment, writes nothing, starts no process and spawns no thread;
  motd runs it on cli-core's blocking pool.

## Behaviour per option (toilet 0.3, `src/main.c`)

Options are parsed as glibc's `getopt_long` parses them for toilet
(`caca_getopt` with Debian's `"f:d:w:ctsSkWoF:E:hI:v"` and the long
options, `--center` among them), with
`argv[0]` = `toilet`, as sb runs it today: options and words may be
interleaved (argument permutation), `--` ends the options, a long option
may be abbreviated to a unique prefix, and `-fivrit` and `--font=ivrit`
both work.

| Option | Kept | What it does |
|---|---|---|
| `-f`, `--font <name>` | yes | the font; default `ascii9` (toilet's default, used by `--banner-file-toilet` without `-f`) |
| `-d`, `--directory <dir>` | yes | the font directory instead of `/usr/share/figlet` |
| `-w`, `--width <n>` | yes | the output width, read with C's `atoi` (garbage is 0); default 80 |
| `-t`, `--termwidth` | yes | keeps the width as it is: toilet asks fds 1, 2 and 0 for a terminal size, and under sb they are pipes or `/dev/null` (assumption 4), so today's output is kept |
| `-s`, `-S`, `-k`, `-W`, `-o` | yes | the render mode: default (smush per the font), smush, kern, full width, overlap |
| `-F`, `--filter <list>` | yes | filters, `:`-separated, applied in order to each rendered line: `crop`, `gay`, `metal`, `flip`, `flop`, `180`, `rotate` (an unlisted alias of `180`), `left`, `right`, `border`, `center` (Debian's) |
| `-c`, `--center` | yes (Debian's patch) | the width from fd 1 when it is a terminal (never under sb, so 80 or `-w`'s), then `-F center`: each rendered line shifted right by half the width it doesn't fill |
| `--gay`, `--metal` | yes | `-F gay`, `-F metal` |
| `-F list` | yes | toilet's filter list, exit 0 |
| `-E`, `--export <fmt>` | `utf8`, `utf8cr`, `ansi` | the terminal formats: UTF-8 with ANSI colour codes (the default), the same with `\r\n`, and CP437 with ANSI codes |
| `-E` any other format | refused | `caca`, `html`, `html3`, `bbfr`, `irc`, `ps`, `svg`, `tga`, `troff`: `unknown export format `<fmt>'` on stderr, exit 255, the error toilet gives for a format it doesn't know |
| `--irc`, `--html` | refused | the same error for `irc` and `html` (toilet itself ignored `export_set`'s result here; refusing is the decided change) |
| `-E list` | yes | toilet's list in its format, holding only the three kept formats |
| `-h`, `--help` | yes | toilet 0.3's help text with Debian's `-c` lines, as 26.04's toilet prints it |
| `-v`, `--version` | yes | toilet 0.3's version text, as Ubuntu's build prints it (empty date) |
| `-I`, `--infocode <n>` | yes | `atoi`; 0: version; 1: `20201`; 2: the font directory; 3: the font; 4: the width; any other: nothing; exit 0 |
| unknown option, missing argument, ambiguous prefix | yes | glibc's message on stderr (`toilet: invalid option -- 'z'`, `toilet: option requires an argument -- 'f'`, `toilet: unrecognized option '--x'`, `toilet: option '--f' is ambiguous; possibilities: '--font' '--filter'`), then ``Try `toilet --help' for more information.`` on stdout, exit 1 |
| an unknown filter | yes | ``unknown filter near `<rest>'`` on stderr, exit 255 |

Rendering, as toilet's `src/render.c`, `figlet.c` and `term.c`:
- **Words:** the message words joined by one space; a `\n` inside a word
  ends a line (each line is rendered, filtered and exported in turn).
- **stdin:** with no word, the input is read in `fgets` pieces of at most
  1023 bytes, each rendered as a line: a longer line is split there, and a
  NUL ends a piece's text, as `strlen` does.
- **Input text** goes through libcaca's `utf8` importer
  (`caca/codec/text.c`, `_import_ansi`): tabs to the next multiple of 8,
  SGR colour codes taken as attributes, cursor movements acted on, other
  escape sequences skipped, UTF-8 decoded without validation, as
  `caca_utf8_to_utf32` decodes it.
- **`term`** (any case) is the built-in font: one cell per character, a
  line break at the width, colours kept from the input.
- **FIGfonts** (`caca/figfont.c`): the header (`flf2a`/`tlf2a`, hardblank,
  height, baseline, max length, old layout, comment lines, and the
  optional full layout), the 95 standard glyphs, the 7 German ones, and
  code-tagged glyphs; the smushing rules libcaca has (the six horizontal
  ones and the default/kern/smush/full/overlap modes); wrapping by glyph at
  the width. The right-to-left print direction is ignored, as libcaca does.
  - **Glyphs built on demand** (the maintainer, 2026-12-03): libcaca
    imports a font's glyph rows onto one canvas at load and takes every
    row's end marks off. sb does so only for a font whose glyph rows hold
    a byte the importer acts on (CR, TAB, BS, FF or ESC). For any other
    font it finds the canvas's rows and size at load, as the import does
    (sb's canvas limit included), and builds a glyph's rows, with the
    canvas's first row, when the glyph is first drawn: the same cells,
    attributes and widths. Once the glyphs built would hold more cells
    than the whole canvas, it imports the font whole and carries on from
    that, so a title of nearly every glyph costs at most about twice the
    import. A unit test compares every glyph built on demand with the
    whole canvas, cell by cell.
- **Filters** (`src/filter.c` and libcaca's `transform.c`, `box.c`,
  `attr.c`): `crop` to the used cells; `gay` and `metal` colour each
  non-space cell by its position and the line count; `flip`, `flop`,
  `180`, `left` and `right` with libcaca's character mirror and rotation
  tables; `border` as a CP437 box one cell outside the canvas; `center`
  (Debian's) blitting the line into a canvas of the width, offset by
  half the difference when that is positive.
- **Export** (`caca/codec/text.c`): `utf8` writes each row's cells, an SGR
  sequence where the attribute changes and a reset at the row's end when a
  colour was set, then `\n`; `utf8cr` ends rows with `\r\n`; `ansi`
  converts to CP437 bytes with libcaca's table.

## Font lookup

As toilet's `init_figlet` and libcaca's `open_charfont`:
1. `term` needs no file.
2. `<dir>/<font>`, then `<dir>/<font>.tlf`, then `<dir>/<font>.flf`; the
   first that opens is parsed. `<dir>` is `-d`'s or `/usr/share/figlet`,
   joined as text (`"%s/%s"`), so an absolute font name stays under it.
3. If that fails to open or parse, the same three under `./`, the working
   directory.
4. Otherwise ``error: could not load font <font>`` on stderr, exit 255.

A file is read as libcaca's `caca_file_open` reads it: plain, gzip
(including concatenated members, as `gzopen` reads them), or a ZIP archive
whose first entry is inflated from its local header (libcaca skips the
30-byte header, the name and the extra field, and inflates raw DEFLATE
from there). A directory or anything else that isn't a regular file
opens but doesn't parse, as a directory does upstream (the lookup stops at
it): the path is checked with `stat` before it is opened, so no device's
driver is ever opened, then opened with `O_NONBLOCK` and checked with
`fstat` to be the same regular file, so a FIFO can't hang a login. libcaca
would block on a FIFO; sb's 5 s timeout used to end that.

## Errors and exit codes

| Case | stderr (exact) | stdout | Exit |
|---|---|---|---|
| a font that doesn't load | `error: could not load font <font>\n` | — | 255 |
| an unknown filter | ``unknown filter near `<text>'\n`` | — | 255 |
| an export format refused or unknown | ``unknown export format `<fmt>'\n`` | — | 255 |
| a getopt error | glibc's line | ``Try `toilet --help' for more information.\n`` | 1 |
| a canvas or output over a limit (sb's) | `error: banner too large\n` | what was rendered before | 255 |

`Failure::detail` names the cause for the run log; the screen shows only
toilet's text. `fonts_missing()` is true only for a font that doesn't load
while the directory it was looked for in doesn't exist (no figlet and no
toilet-fonts package): motd's "the files aren't there".

## Unicode and width

- Text is always UTF-8, whatever the locale: toilet sets none and libcaca
  decodes UTF-8 itself.
- Widths are libcaca's: `caca_utf32_is_fullwidth`'s ranges (U+2E80 to
  U+A6FF, U+AC00 to U+D7FF, U+F900 to U+FAFF, U+FE20 to U+FE6F, U+FF00 to
  U+FF60, U+FFE0 to U+FFE7, U+20000 to U+DFFFF) take two cells, everything
  else one, combining marks included. Not `unicode-width`: its tables are
  Unicode's, and toilet's output follows libcaca's.
- The encoder is libcaca's `caca_utf32_to_utf8`, which writes any value in
  at most four bytes, as toilet's output does.

## Limits on input and untrusted files

Font files are files on the host and the title and banner file are the
user's, and sb motd runs as root at every login. Every limit is far above
what Ubuntu ships (the largest font file is 96 KB, 1.1 MiB inflated; the
tallest font has 19 rows):

| What | Limit | Over it |
|---|---|---|
| a font file as read | 4 MiB | the font doesn't load |
| a font after inflating | 8 MiB, inflation stopped there | the font doesn't load |
| a font's height | 256 rows | the font doesn't load |
| a font's line length (its header's, end marks included; cells past it are never read) | 1,026 | the font doesn't load |
| a font's glyph slots (blank and negative-code lines count, as upstream counts them) | 65,638 | the font doesn't load |
| a canvas | 4,194,304 cells, a row counting as at least one | `error: banner too large`, exit 255 |
| the cells the input's erase sequences (ED, EL, DCH, ECH) touch | 16 canvases' worth per import | the error above |
| the cursor, moved by the input's control sequences | kept within 0 to 4,194,304 | — |
| the output | 1 MiB, as sb-exec kept a child's stdout, checked after each row | rendering stops; the error above |
| stdin | the caller's (motd's banner file: 1 MiB) | — |

No limit is a timeout: each bounds the work, so a run's time is bounded
too (Success criterion 6). Arithmetic on sizes is checked; no input
panics (Success criterion 5).

## Tech Stack

| Crate | Version | Why | Docs | In Cargo.lock |
|---|---|---|---|---|
| flate2 (`rust_backend`) | 1.1.10 | gzip and ZIP's raw DEFLATE (`MultiGzDecoder`, `DeflateDecoder`) | https://docs.rs/flate2/1.1.10/flate2/ | yes (sb-ops, sb-python-env) |
| rustix (`fs`) | 1.1.6 | the `O_NONBLOCK` open and `fstat` | https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html | yes |
| thiserror | workspace | `Failure` | https://docs.rs/thiserror/ | yes |
| insta, tempfile | workspace | tests | — | yes |

No new crate enters the tree. Not used:
- **figlet-rs 1.0.0** (820,029 downloads): 31 of 40 fonts identical for
  `Saltbox`, 94 of 200 cases; right-to-left by default, no wrapping, fails
  on fonts that aren't UTF-8 (`bubble`, `digital`), no `term`; its zip
  0.6.6 fails cargo-deny with six RUSTSEC advisories (RUSTSEC-2026-0367,
  -0368, -0369, -0429, -0545, -0548).
- **rusty-figlet 0.3.5**: 1 of 40 for `Saltbox`, 5 of 200; can't read the
  zipped fonts.
- **libcaca-rs 0.1.0** with toilet's glue: 25 of 40, 123 of 200; the
  zipped fonts fail; 308 downloads in all.
- **libcaca through FFI**: C, `unsafe`, and a library a default install
  lacks.
- **The zip crate** for the ZIP fonts: libcaca reads only the first local
  header, with no central directory, and so must sb to read the same
  files the same way; flate2 inflates.
- **getopts or clap** for toilet's options: neither parses as glibc's
  `getopt_long` (permutation, abbreviations, `-fname`) nor prints its
  messages; this is toilet's command line, so it is domain logic.

## Commands

```
Check:    scripts/check.sh fast | task | full
Test:     cargo test -p sb-toilet
Capture:  crates/toilet/tests/capture.sh RELEASE OUT [--all-fonts]   (a throwaway container, by hand)
Matrix:   SB_TOILET_GOLDEN=OUT cargo test -p sb-toilet --test golden    (after a --all-fonts capture)
```

## Project Structure

```
crates/toilet/                  sb-toilet
  src/lib.rs                    run(), FontPaths, Failure, the limits
  src/args.rs                   toilet's options, glibc getopt_long's rules and messages
  src/render.rs                 words and stdin, the term font, line flushes, the filters, export
  src/caca/mod.rs               the canvas: cells, attributes, put_char, blit, resize, boundaries
  src/caca/charset.rs           UTF-8 and UTF-32, fullwidth, CP437
  src/caca/file.rs              font files: plain, gzip, ZIP's first entry, the caps
  src/caca/figfont.rs           FIGfont parsing, glyph placement, smushing, wrapping
  src/caca/import.rs            the utf8 importer (ANSI parsed)
  src/caca/export.rs            utf8, utf8cr, ansi
  src/caca/transform.rs         flip, flop, rotations
  src/caca/tables.rs            libcaca's transform and CP437 tables
  tests/golden.rs               every golden case
  tests/capture.sh              builds the newest upstream releases and captures the goldens
  tests/fixtures/fonts/         font files copied unchanged, with PROVENANCE.md
  tests/hostile.rs              the limits and mutated input
  tests/fixtures/cases.txt      the cases: name, working directory, stdin, arguments
  tests/fixtures/expected/      each case's stdout, and its exit code and stderr, from the real toilet
  tests/fixtures/decided/       the decided differences, written from this spec
  tests/fixtures/here/, stdin/  the cases' working directory and inputs
```

Workspace: `sb-toilet = { path = "crates/toilet" }`. deny.toml: an entry
for `sb-toilet` whose only wrapper is `sb-motd`.

Licence: GPL-3.0-only, as the workspace. toilet and libcaca are WTFPL
version 2, which allows this; each module's header names the upstream file
it ports and its copyright holder (Sam Hocevar).

## Code Style

As sb's other crates: the rules as small pure functions, tested first,
with the file read at the edge. A ported function says which upstream
function it is and keeps upstream's quirks with a comment.

```rust
/// caca/charset.c, `caca_utf32_is_fullwidth`: libcaca's own ranges, not
/// Unicode's East Asian Width (toilet's output follows these).
#[must_use]
pub(crate) fn is_fullwidth(ch: u32) -> bool {
    matches!(ch,
        0x2e80..0xa700 | 0xac00..0xd800 | 0xf900..0xfb00 | 0xfe20..0xfe70
        | 0xff00..0xff61 | 0xffe0..0xffe8 | 0x2_0000..0xe_0000)
}
```

## Testing Strategy

Every expected output comes from the real upstream programs, never from
the port, and every input is invented (CLAUDE.md, "Public repository
rules").

- **Goldens** (`tests/golden.rs`, the gate): each case is the arguments,
  the stdin and the expected stdout, stderr and exit code, compared byte
  for byte (plain fixture files, not insta, so a mismatch prints both
  outputs and nothing is accepted from sb's output). Where sb differs on purpose
  (the refused exports and `-E list`), the case's expected output is
  written from this spec in `tests/fixtures/decided/` and replaces the
  captured one.
  - Titles: the five of the research (`Saltbox`, `Mediabox Feeder`,
    `Saltbox Media Server Example`, `Grüße ÄÖÜ ß é 日本`,
    `|/\[]{}()<>_ x`) and edge ones (a tab, an SGR colour, a cursor move,
    an emoji, a 58-character word that wraps, CJK, a newline in a word,
    leading spaces, a no-break space, several words).
  - The importer: each control (CR, BS, tab, `ESC ( B`, a form feed,
    OSCs whole and cut, every cursor move with and without its number,
    ED and EL in each mode, DCH, ECH, save and restore, unknown, private,
    intermediate, over-long and cut sequences) one a case, also over
    fullwidth and coloured cells; every SGR colour range at both ends,
    bright, negative, concealed and bold on each kind of colour, through
    the UTF-8 and ANSI exports; UTF-8 cut, overlong, surrogate, five- and
    six-byte and past U+10FFFF, and each length's first and last value.
  - Fonts: the fixture set (below) for every title; invented fonts for
    the header's and the layout's edges, each mode and smush rule,
    hardblanks, colours and fullwidth glyphs; every font file of the
    three releases in the matrix run.
  - Options: every row of the option table, each filter alone and
    chained, the quarter turns on odd and even sizes and the filters
    after them, fullwidth cells through every transform, each render
    mode, `-w 0`, `-w 30`, the term font and FIGfonts wrapped over
    several rows, `-w` with garbage, a sign and past `long`, the three
    kept formats, stdin with a line over 1023 bytes and a NUL, and every
    error and informational run.
- **The fixture fonts:** copied unchanged from figlet's tag 2.2.5 and
  toilet 0.3, with `PROVENANCE.md` (source, commit, licence: figlet's
  BSD-3-Clause, toilet's WTFPL). The set covers each feature once: `ivrit`
  (Saltbox's default; a right-to-left header), `standard` (every smushing
  rule), `banner` (hardblanks), `mini`, `mnemonic` (one row),
  `smshadow`, `smblock` (Unicode in a `.tlf`), `mono9` (ZIP), `bigmono12`
  (the largest ZIP), `wideterm` (fullwidth glyphs), `pagga` (CP437
  glyphs), `bubble` (Latin-1 bytes, not UTF-8), `circle`, and `ascii9`
  (toilet's default font, a ZIP); and two copies of `mini.flf` in
  `here/` for the working directory's lookup, beside the invented fonts.
  About 450 KB.
- **Capture** (`tests/capture.sh`, run by hand when the cases change):
  for each of 22.04, 24.04 and 26.04, a throwaway `ubuntu:<release>`
  container (`--rm`, its CPUs pinned) installs the release's `figlet` and
  `toilet-fonts`, builds libcaca at `v0.99.beta20` and toilet at
  `57eff2e` with Debian's patch (fetched from its tag and checked against
  its SHA-256) from source, checks that the fixture fonts equal the
  release's files byte for byte, runs every case, and writes the
  expected files. It also runs the release's packaged toilet on the same
  cases and prints where the two differ, for the motd spec's Differences
  and the platform note; that output isn't committed. The committed
  expected files are one release's capture; the matrix run of each
  release (below) checks sb against that release's own capture, so the
  three must agree. Run-specific values: none (toilet's output has none).
- **Matrix** (by hand at the checkpoints): the same script with every
  font file of the release and the test binary mounted into the container,
  comparing sb-toilet's output with the newest build's for every case.
- **Unit tests:** the getopt rules (permutation, `--`, abbreviations,
  each message), `atoi`, the importer's escape handling, each smushing
  rule, each transform table, the file reader (plain, gzip, two gzip
  members, ZIP with an extra field, a truncated ZIP, a directory, a FIFO,
  a file over each cap, a ZIP that inflates past 8 MiB), each limit.
- **Hostile input:** a bounded loop over mutated fixture fonts and
  generated titles (seeded, as sb-journal's fuzz harness mutates its
  seeds; no new dependency): no panic, no allocation beyond the limits,
  every run ends.
- **Gates:** CONSTRAINTS.md (changed-line coverage, mutation on the
  changed code, the ratchets). The mutants that change nothing sb-toilet
  can show are listed with the reason in `tests/equivalent-mutants.md`;
  they stay missed in the score.

## Boundaries

- **Always:** keep each ported function's upstream reference; take
  expected outputs only from the real programs; read only the font asked
  for; return toilet's texts byte for byte.
- **Ask first:** any export format beyond the three; a new dependency; changing a limit.
- **Never:** run a process; read the environment; bundle a font in the
  binary; commit a host's file or a captured value that isn't from an
  invented input.

## Success Criteria

1. Every golden case passes: stdout, stderr and exit code identical to the
   newest upstream build's, for the fixture fonts.
2. The matrix run on 22.04, 24.04 and 26.04 is identical for every font
   file of the release and every case.
3. Every option in the option table behaves as listed; the refused
   formats give toilet's error and exit 255.
4. `Failure::fonts_missing()` is true only when the font directory is
   absent; motd's fallback tests rely on it.
5. No input (a font file, a title, stdin, an argument) panics, and none
   allocates past the limits: the hostile-input tests pass, under the
   mutation gate.
6. The slowest invented case at the limits (a 1 MiB stdin, the largest
   fixture font, `-w 1000000`) ends within 250 ms on the production
   build; Saltbox's default title (`ivrit`, `Saltbox`) renders in under
   1 ms, font load included.
7. The library-reviewer has run on `caca/file.rs` (the only I/O), and
   each REPLACE finding is fixed or declined in the commit.

## Decisions

1. **The crate is `sb-toilet`, module id `toilet`, with libcaca's part
   inside it.** It reproduces toilet, whose renderer is libcaca's and not
   figlet's, so a `figlet` name would promise figlet's output. libcaca's
   part has one user and stays a private module.
2. **One entry point shaped like toilet's command line.** The title path
   and `--banner-file-toilet` both go through it, so a title that starts
   with `-` is read as an option, as today, and the failure carries
   toilet's own texts and exit code for motd's unchanged warnings.
3. **The newest upstream releases, not each release's package:** toilet
   0.3 at `57eff2e` and libcaca 0.99.beta20 (decision 6 above). Measured
   identical to all three releases' packages for sb's calls.
4. **Exports:** `utf8`, `utf8cr` and `ansi` draw to a terminal and are
   kept; the others are refused with toilet's message for an unknown
   format, exit 255.
5. **`-t` keeps the width,** as toilet under sb does today (assumption 4).
6. **Files are opened without blocking and must be regular files,** with
   the limits above, where libcaca's `gzopen` would block on a FIFO.

7. **Debian's `-c`/`--center` is ported** (the maintainer, 2026-12-02),
   pinned by its Debian tag and SHA-256 (assumption 1), so `-c` behaves
   on every release as on 26.04.

## Open Questions

None. Q1 and Q2 of the motd spec were answered on 2026-12-02.
