# toilet, libcaca and boxes per release

Verified 2026-12-02 for motd's banner (motd spec, decision 30 and
Differences 39 to 43; [ADR-035](../decisions/ADR-035-own-toilet-and-boxes-ports.md);
the [toilet](../specs/toilet.md) and [boxes](../specs/boxes.md) specs).

## Software

The packages each release installs with `apt-get install --no-install-recommends
toilet toilet-fonts figlet boxes`, amd64:

| Release | toilet | libcaca0 | figlet | boxes | libunistring | libpcre2-32 |
|---|---|---|---|---|---|---|
| 22.04 | 0.3-1.4 | 0.99.beta19-2.2ubuntu4.2 | 2.2.5-3 | 2.1.1-2 | 1.0-1 | 10.39-3ubuntu0.2 |
| 24.04 | 0.3-1.4build1 | 0.99.beta20-4ubuntu0.2 | 2.2.5-3 | 2.2.1-1 | 1.1-2build1.1 | 10.42-4ubuntu2.2 |
| 26.04 | 0.3-5 | 0.99.beta20-6ubuntu2.1 | 2.2.5-3.1 | 2.3.1-1build1 | 1.3-2build1 | 10.46-1ubuntu0.1 |

The newest upstream releases, built from source for the comparisons:
toilet 0.3 at `57eff2e`, libcaca `v0.99.beta20` (`373c88b`), boxes
`v2.3.2` (`cebddf7`, built with Debian's `GLOBALCONF =
/etc/boxes/boxes-config`), on `ubuntu:26.04`.

None of these packages is on a default server install (the
`ubuntu-minimal`, `ubuntu-standard`, `ubuntu-server` and `openssh-server`
seeds); Saltbox's motd role installs them.

## Method

Throwaway containers (`--rm`, pinned CPUs, `--network none` where nothing
was downloaded), one per release, with the packages above:
- the source packages (`apt-get source`) for each release's patches and
  build settings;
- each program run on invented inputs: five titles (`Saltbox`, `Mediabox
  Feeder`, `Saltbox Media Server Example`, `Grüße ÄÖÜ ß é 日本`,
  `|/\[]{}()<>_ x`) in every font; toilet's options on six fonts; five
  texts drawn with toilet through sb-go's 59 designs with `-a hc -p h8`,
  under `C` and `C.UTF-8`; emoji with variation selectors; invented
  config files for the lookup and its messages;
- the newest builds run on each release's fonts and design file with the
  same inputs, and the outputs compared byte for byte (stdout, exit code,
  stderr where a case fails).

## Fonts

- The same 39 font files on all three releases: figlet's 18 `.flf` (with
  its `.flc` control files), identical to figlet's tag `2.2.5`, and
  toilet-fonts' 21 `.tlf`, identical to toilet 0.3's. 12 of the `.tlf`
  are ZIP archives. Both packages install into `/usr/share/figlet`.
- The largest is `bigmono12.tlf`: 96,319 bytes, 1,140,384 inflated; the
  tallest fonts have 19 rows.
- `bubble` and `digital` hold Latin-1 bytes, so they aren't valid
  UTF-8.

## toilet

- **The same program on every release,** toilet 0.3's source with
  Debian's build patches, but 26.04's 0.3-5 adds Debian's
  `add-center-option.patch` (salsa's tag `debian/0.3-5`, SHA-256
  `2e964e337c605c89…`): `-c`/`--center` and a `center` filter, which
  read the width from fd 1 when it is a terminal. On 22.04 and 24.04,
  `-c` is `toilet: invalid option -- 'c'` (exit 1) and `-F center`
  ``unknown filter near `center'`` (exit 255).
- **Filters** (`-F list`): `crop`, `gay`, `metal`, `flip`, `flop`, `180`,
  `left`, `right`, `border` (and 26.04's `center`); `rotate` is accepted
  but unlisted. Upstream's later `rainbow` name isn't in any release.
- **Exports** (`-E list`): `caca`, `ansi`, `utf8` (the default),
  `utf8cr`, `html`, `html3`, `bbfr`, `irc`, `ps`, `svg`, `tga`, `troff`.
- **Messages:** an unknown font is `error: could not load font <font>`,
  exit 255; an unknown export format ``unknown export format `<fmt>'``,
  exit 255; an unknown filter ``unknown filter near `<text>'``, exit 255;
  getopt's errors glibc's lines with ``Try `toilet --help' for more
  information.`` on stdout, exit 1. The default font is `ascii9`.
- **`-E troff`** crashes toilet 0.3 (SIGSEGV, exit 139) on 26.04's
  package and on the newest build alike.
- **`-t`** asks fds 1, 2 and 0 for the terminal's width. Run as a child
  with all three on pipes or `/dev/null`, it keeps 80 (or `-w`'s).
- **libcaca** beta19 (22.04) and beta20 (24.04, 26.04) gave the same
  output on every case.
- **The newest build against each release's toilet:** 200 of 200 title
  cases, 129 of 129 option cases (every filter alone and chained, the
  five render modes, `-w 30`, `-w 0`, `-t`, `-E utf8cr`, `-E ansi`,
  stdin) and the unknown-font message, on each release.

## boxes

- **Versions and licences:** 2.1.1 (22.04) is GPL-2.0-only; 2.2.1 (24.04)
  and 2.3.1 (26.04) are GPL-3.0-only. Each release's
  `/etc/boxes/boxes-config` is its source tree's file (22.04's with
  Debian's quoting fix applied).
- **Design files:** 70,517 bytes and 59 designs (22.04), 73,102 and 61
  (24.04), 81,904 and 72 (26.04). Of sb-go's 59 designs, `stark2`,
  `sunset` and `whirly` draw differently on 26.04; the rest draw the same
  on all three. In 26.04's file, eleven of the 59 have replace rules;
  `headline`'s uses negative lookahead.
- **Lookup** (`src/discovery.c`, the same order on all three): `$BOXES`;
  `$HOME`, `$XDG_CONFIG_HOME/boxes`, `$HOME/.config/boxes` (each holding
  `.boxes`, `box-designs`, `boxes-config` or `boxes`); the file
  `/etc/boxes/boxes-config` (Debian's patch sets it); `/etc/xdg/boxes`,
  `/usr/local/share/boxes`, `/usr/share/boxes`. Under `env -i` only the
  global entries apply.
- **Messages,** the same on all three and on 2.3.2: `boxes: unknown box
  design -- <name>`, `boxes: Can't find config file.`, `boxes: Couldn't
  find config file at '<path>' from BOXES environment variable`, `boxes:
  Couldn't find config file in directory '<dir>'`, `boxes: <file>: line
  <n>: syntax error` with `skipping to next design`, `boxes: <file>: line
  <n>: parent config file not found: <path>` (a warning, exit 0); every
  failure exits 1.
- **`parent :global:`** in a user's `~/.boxes` fails on 22.04 (`parent
  reference to global config which cannot be found`) and works on 24.04,
  26.04 and 2.3.2.
- **Without `-a` and `-p`,** `peek` pads the text differently on 2.1.1
  and 2.2.1 than on 2.3.x. With sb's `-a hc -p h8` all versions agree.
- **The locale:** boxes converts its input and output through the
  locale's charset. Under the C locale (Saltbox's login runs under `env
  -i`) every byte of a non-ASCII character becomes `?`; under `C.UTF-8`
  the glyphs show.
- **Escape sequences:** 2.1.1 and 2.2.1 always keep them; 2.3.1 keeps them
  only when terminfo gives `$TERM` 8 colours or more (unset at the login:
  taken out), or with `--color`.
- **The newest build against each release's boxes,** on its own design
  file: 295 of 295 cases identical under `C.UTF-8`, and 236 of 295 under
  `C` (the 59 others are the text with non-ASCII glyphs, in every
  design). 2.3.2 lists and draws every design of all three files with
  exit 0 and nothing on stderr.
- **Emoji with a variation selector** (`❤️` U+2764 U+FE0F, `☺️` U+263A
  U+FE0F): 2.1.1, 2.2.1 and 2.3.1 count each pair one column wide, 2.3.2
  two, so its box is one column wider (`c`, `parchment`, `peek`; `headline`
  is the same). Text without them was identical.
- **boxes 2.3.2 built on each release** (the matrix's reference): on
  22.04 and 24.04 it links libunistring 1.0 and 1.1 and PCRE2 10.39 and
  10.42, which turn an encoded surrogate or a code point past U+10FFFF into
  one `?` (26.04's libunistring 1.3: one per byte) and refuse some
  replacement forms 10.46 takes (`$&`, `$<name>`, `\1`, `\g<1>`).
- **boxes 2.3.2 crashes** (SIGSEGV, exit 139) on a control character it
  refuses in the text, a shape or a tag, after printing its message.
