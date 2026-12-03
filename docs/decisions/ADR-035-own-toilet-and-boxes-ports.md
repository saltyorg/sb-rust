# ADR-035: sb's own ports of toilet and boxes for motd's banner

## Status

Accepted (the maintainer, 2026-12-02, with the toilet and boxes specs;
Debian's `-c` ported and the fallback warnings reworded the same day);
amended 2026-12-03 (see Amendments). Supersedes motd decision 1 (toilet and boxes as children);
motd decision 30 records the change in the motd spec.

## Date

2026-12-02

## Context

`sb motd`'s banner is `toilet -f <font> <title> | boxes -d <type> -a hc
-p h8`, with Saltbox's `--title 'Saltbox' --font ivrit --type parchment` at
every SSH login, and `--banner-file-toilet` passing any toilet arguments
for a banner file. The two children need three packages a default Ubuntu
install lacks (`figlet` or `toilet-fonts`, `toilet`, `boxes`). Their output
follows the login's locale (boxes writes `?` for non-ASCII under Saltbox's
`env -i`) and each release's boxes version. They cost 2.3 to 2.5 ms of
spawns per login, hidden behind collection with `--all`.

CLAUDE.md's "Library first" asks for a library before code of sb's own,
and for evidence and an ADR before diverging. This is that record.

## Decision

The banner is drawn in process by two workspace crates of sb's own:
- **`sb-toilet`** ([spec](../specs/toilet.md)): toilet 0.3 and the parts
  of libcaca 0.99.beta20 it draws with: toilet's command line, the font
  files, FIGfont rendering and smushing, the `term` font, the filters and
  the terminal exports.
- **`sb-boxes`** ([spec](../specs/boxes.md)): boxes 2.3.2's drawing for
  `-a hc -p h<n>`: its config lookup, its whole config grammar, its
  replace rules (on fancy-regex) and its generation.

Each ports the newest upstream release, one engine on every Ubuntu
release:

| Upstream | Release | Commit | Licence |
|---|---|---|---|
| toilet ([cacalabs/toilet](https://github.com/cacalabs/toilet)) | 0.3 (no tags in the repository; the source Ubuntu's `toilet_0.3.orig.tar.gz` holds) | [`57eff2e09293783e1ed78ce45e793a3f016215ac`](https://github.com/cacalabs/toilet/commit/57eff2e09293783e1ed78ce45e793a3f016215ac), 2013-09-18 | WTFPL-2 |
| libcaca ([cacalabs/libcaca](https://github.com/cacalabs/libcaca)) | [`v0.99.beta20`](https://github.com/cacalabs/libcaca/releases/tag/v0.99.beta20) | `373c88b9890e67bde91e6acb8f1c442e847d1203`, 2021-10-19 | WTFPL-2 |
| Debian's `add-center-option.patch` for toilet ([salsa](https://salsa.debian.org/debian/toilet)) | toilet 0.3-5 (26.04's package) | tag `debian/0.3-5`, [the patch](https://salsa.debian.org/debian/toilet/-/raw/debian/0.3-5/debian/patches/add-center-option.patch), SHA-256 `2e964e337c605c89a20f3c03de3a4da1cd3ab26896c1de5ba9e8a71e6d04c9f1` | WTFPL-2 |
| boxes ([ascii-boxes/boxes](https://github.com/ascii-boxes/boxes)) | [`v2.3.2`](https://github.com/ascii-boxes/boxes/releases/tag/v2.3.2) | `cebddf7abf4d6a5e0846678263f9e420424b57bd`, 2026-08-29 | GPL-3.0-only |

Unreleased work after these is not ported: toilet's default branch
(2016) renames the `gay` filter to `rainbow` and adds fonts; libcaca's
(18 commits to 2026-08-14) changes bindings, drivers and `img2txt`, and
rewrites one overflow check sb's limits already cover.

What is kept (the maintainer, 2026-12-02):
- **The host's files, read as the programs read them.** Fonts (`.flf`,
  `.tlf`, plain, gzipped or zipped, and the built-in `term`) from
  `/usr/share/figlet` and the working directory; the box design from
  boxes' own lookup order, `/etc/boxes/boxes-config` at a login with no
  `HOME`. Nothing is bundled, so users' fonts and edited designs keep
  working and each release keeps its own design file.
- **The fallbacks:** no fonts' directory takes the missing-toilet path
  (`--- <title> ---`), no boxes config the missing-boxes path (toilet's
  output alone), each with a warning naming what is missing.
- **The programs' messages and exit codes:** an unknown font `error:
  could not load font <font>`, 255; an unknown design `boxes: unknown box
  design -- <type>`, 1; and every other message byte for byte, inside
  motd's unchanged warnings.
- **`--banner-file-toilet`:** every toilet option that draws to a
  terminal: fonts, `-d`, `-w`, `-t`, the render modes, every filter, the
  `utf8`, `utf8cr` and `ansi` exports, `-h`, `-v`, `-I`, getopt's
  messages, and Debian's `-c`/`--center` with its `center` filter.

What is refused or changed:
- **Export formats** other than the three: toilet's ``unknown export
  format `<fmt>'``, exit 255.
- **Glyphs at the login:** the text is always UTF-8, so boxes no longer
  writes `?` under the C locale (motd Difference 39, the maintainer's
  decision).
- **Measured, from the single engine** (motd Difference 41): an emoji
  with a variation selector is two columns wide (boxes 2.3.2); escape
  sequences in a boxed title follow sb's colour decision; Debian's
  `-c`/`--center`, ported, works on 22.04 and 24.04 too.
- **The fallback warnings name what is missing** (motd Difference 44),
  since no command runs.

## Evidence

**No crate meets the need** (crates.io, 2026-12-02; each run on the same
fonts and invented titles as toilet, on 22.04, 24.04 and 26.04):

| Crate | Fonts identical for `Saltbox` | All 200 cases | Why not |
|---|---|---|---|
| figlet-rs 1.0.0 (820,029 downloads) | 31 of 40 | 94 | right-to-left by default, no wrapping, fails on fonts that aren't UTF-8, no `term`; its zip 0.6.6 fails cargo-deny: RUSTSEC-2026-0367, -0368, -0369, -0429, -0545, -0548 |
| rusty-figlet 0.3.5 | 1 of 40 | 5 | can't read the zipped fonts |
| libcaca-rs 0.1.0 (308 downloads) + toilet's glue | 25 of 40 | 123 | the zipped fonts fail |
| anything for boxes | — | — | none reads boxes' designs |

figlet's own renderer isn't toilet's in any case: toilet ignores a
font's right-to-left setting (`ivrit`, Saltbox's default, is one), wraps by
glyph at 80 columns and smushes by libcaca's six rules.

**Ports match the programs.** The research ports matched toilet in 200
of 200 cases per release (40 fonts × 5 titles) and 179 of 180 edge cases
(the miss needs the colour attributes the spec adds), and boxes in 885 of
885 (59 designs × 5 texts × 3 releases; stdout, stderr and exit code).

**One engine fits every release.** The newest releases, built from source
in throwaway containers and run on each release's files against its
packages (2026-12-02; [platform note](../platform-notes/toilet-and-boxes.md)):
- toilet: 200 of 200 title cases and 129 of 129 option cases per release,
  and the unknown-font message; the 39 font files are byte-identical on
  the three releases;
- boxes: 295 of 295 per release under a UTF-8 locale (236 of 295 under
  the C locale, the 59 others being Difference 39); 2.3.2 reads 2.1.1's,
  2.2.1's and 2.3.1's design files with no message and draws every design
  in each; the variation-selector emoji are the one engine difference
  found.

**Cost:**
- Size, production profile (the research's probe, fancy-regex 0.14.0):
  +404 KB for both ports reading the host's files, 266 KB of it
  fancy-regex. The size ratchet's ceiling is 23,722,171 bytes and recent
  gates measured 22,591,680 to 22,649,152, about 1.1 MB of room; the
  plan measures the real crates with fancy-regex 0.20.2.
- Time: the two spawns took 2.3 to 2.5 ms per login; in process, loading
  `ivrit` takes about 0.37 ms, parsing the design 0.1 ms, drawing about
  4 µs. `sb motd --distro --kernel` took 6.4 to 6.6 ms with the banner
  and 2.9 ms without; with `--all` the banner is hidden behind collection
  (29.7 ms before, 29.6 ms after).
- Code: the research ports were about 870 lines (toilet's title path)
  and 1,025 lines (boxes); with the options, filters, exports, parent
  configs and every message, an estimated 3,300 lines of two upstreams'
  rules, plus tests.

## Licences

The reading here is the project's, not legal advice.
- toilet and libcaca are WTFPL-2, which lets sb's GPL-3.0-only crate port
  them; each module names the file it ports and Sam Hocevar's copyright.
  Debian's center patch is WTFPL-2 too (`debian/copyright`); its module
  names it and its author, Kirill Rekhov.
- boxes 2.3.2 is GPL-3.0-only, the workspace's own licence; `sb-boxes`
  keeps boxes' copyright notice (Thomas Jensen and the boxes contributors)
  in each ported module.
- boxes 2.1.1 (22.04's package) is GPL-2.0-only, which can't be combined
  with GPL-3.0-only code. Nothing is copied from it: neither code nor its
  design file. 22.04's behaviour is checked only by running its program
  and the port inside a throwaway container.
- Test fixtures copied unchanged, each with a `PROVENANCE.md`: figlet
  2.2.5's fonts (BSD-3-Clause), toilet 0.3's fonts (WTFPL-2), and
  24.04's and 26.04's design files (boxes 2.2.1 and 2.3.1, GPL-3.0-only).
  None is built into the binary.

## Alternatives Considered

### Keep the children (motd decision 1)
No code; but three packages a default install lacks, the `?` at the
login, a different boxes on each release, two spawns per login.

### figlet-rs for the title, an own port of boxes
A widely used crate, but 31 of 40 fonts, no wrapping, right-to-left by
default, and it fails cargo-deny; patching around it is a port anyway.

### Ports for the title, toilet kept as a child for `--banner-file-toilet`
The login needs no program, but two code paths, and the rare path still
needs toilet installed. The maintainer chose the full port.

### Bundle the fonts and a design file
The default banner would work on a default host, but one boxes design file
everywhere (3 designs differ on 26.04), users' fonts and edits lost
unless the host is read too, and +1.64 MB for every font, past the size
ratchet's room. The maintainer chose the host's files.

### Port each release's version
Three engines to keep for one output that measured identical but for the
emoji width, and boxes 2.1.1's GPL-2.0-only code. The maintainer chose
the newest releases.

### A special case for `headline` instead of fancy-regex
266 KB smaller, but only the shipped `headline` would work; a user's
edited design with a lookaround or a backreference would fail. Kept as
the fallback if fancy-regex 0.20.2 measures much larger (boxes spec).

## Consequences

- sb owns an estimated 3,300 lines of toilet's, libcaca's and boxes'
  rules. toilet is dormant (last release 2013, last commit 2016); boxes
  is active, and a new boxes release is a choice to port, checked with
  the crates' capture scripts.
- The banner works the same with or without the programs installed, at
  the cost of a different picture where Differences 39 to 43 say.
- The golden tests pin the output to the real programs; a new Ubuntu
  release is checked by running the capture scripts on it.
- deny.toml gains `sb-toilet` and `sb-boxes` with `sb-motd` as their only
  wrapper, and fancy-regex enters the tree.

## Amendments

- **2026-12-03, the ports made faster** (the maintainer, with the toilet
  and boxes specs' notes of the same day): toilet builds a plain font's
  glyphs when they are first drawn, and boxes neither builds the
  strings its parser drops nor measures the box's lines it only trims;
  the output is byte for byte the same. Evidence's "loading `ivrit`
  takes about 0.37 ms" becomes: `-f ivrit Saltbox`, the font read and
  the title drawn, takes a median 0.09 ms in process, 0.25 ms before
  (the production profile, `sb_toilet::run` as motd calls it, in a
  throwaway ubuntu:24.04 container on four pinned CPUs with the
  release's fonts, sides alternating over 10 rounds); with the
  `parchment` box around it, 0.19 ms, 0.38 ms before.
