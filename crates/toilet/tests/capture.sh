#!/usr/bin/env bash
# The goldens for sb-toilet (toilet spec, Testing Strategy): the newest
# upstream releases, built from source in a throwaway container of an
# Ubuntu release, run on that release's fonts with invented inputs.
#
#   [CAPTURE_PREFIX=name] [CAPTURE_DOCKER_OPTS=options] \
#     crates/toilet/tests/capture.sh RELEASE OUT [--all-fonts]
#
# RELEASE is 22.04, 24.04 or 26.04; OUT a new directory. The container
# ($CAPTURE_PREFIX-<release>, default toilet-capture-<release>; run with
# --rm and $CAPTURE_DOCKER_OPTS, for example --cpuset-cpus=0-3) installs
# the release's figlet, toilet-fonts and toilet, builds libcaca
# v0.99.beta20 and toilet 0.3 (commit 57eff2e) with Debian's center patch
# from source, and writes into OUT:
# - cases.txt: one case a line, `name|cwd|stdin|arg|arg...`, each field
#   escaped for printf's %b (`\\`, `\t`, `\n`, `\r`, `\e`, `\f`, `\b`,
#   `\xHH`); cwd is `-` (an empty directory) or `here`, stdin `-` (empty)
#   or a file under stdin/;
# - expected/<name>.out (stdout) and expected/<name>.err (`code N` on its
#   first line, then stderr), from the newest build: the goldens;
# - packaged/<name>.out and .err, from the release's own toilet, and a
#   summary of where the two differ (for the records, not committed);
# - with --all-fonts, a case for every font file of the release and every
#   title, and the fonts in fonts/ (the matrix: the golden test run with
#   SB_TOILET_GOLDEN=OUT compares sb-toilet with them).
# It fails when a fixture font differs from the release's file.
#
# Every input is invented; nothing from the host goes in (CLAUDE.md,
# "Public repository rules").
set -euo pipefail

TOILET_COMMIT=57eff2e09293783e1ed78ce45e793a3f016215ac
LIBCACA_TAG=v0.99.beta20
LIBCACA_COMMIT=373c88b9890e67bde91e6acb8f1c442e847d1203
# Debian's add-center-option.patch, from toilet 0.3-5 (26.04's package).
CENTER_PATCH_URL=https://salsa.debian.org/debian/toilet/-/raw/debian/0.3-5/debian/patches/add-center-option.patch
CENTER_PATCH_SHA256=2e964e337c605c89a20f3c03de3a4da1cd3ab26896c1de5ba9e8a71e6d04c9f1

# The fixture fonts (the toilet spec's set), and the titles.
FIXTURE_FONTS=(ascii9 ivrit standard banner mini mnemonic smshadow smblock mono9 bigmono12 wideterm pagga bubble circle)
TITLES=('Saltbox' 'Mediabox Feeder' 'Saltbox Media Server Example' 'Grüße ÄÖÜ ß é 日本' '\x7c/\\[]{}()<>_ x')

inside() {
  local out=/out fix=/fix
  apt-get update -qq >/tmp/apt.log 2>&1
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
    figlet toilet-fonts toilet git ca-certificates curl build-essential autoconf automake \
    libtool pkg-config zlib1g-dev patch >>/tmp/apt.log 2>&1
  mkdir -p /src && cd /src
  git clone -q https://github.com/cacalabs/libcaca
  git -C libcaca checkout -q "$LIBCACA_TAG"
  [[ $(git -C libcaca rev-parse HEAD) == "$LIBCACA_COMMIT" ]] || { echo "libcaca: $LIBCACA_TAG moved" >&2; exit 1; }
  git clone -q https://github.com/cacalabs/toilet
  git -C toilet checkout -q "$TOILET_COMMIT"
  curl -fsSL -o /src/center.patch "$CENTER_PATCH_URL"
  echo "$CENTER_PATCH_SHA256  /src/center.patch" | sha256sum -c --quiet
  (cd libcaca && ./bootstrap && ./configure -q --prefix=/opt/newest --disable-x11 --disable-gl \
    --disable-slang --disable-imlib2 --disable-doc --disable-cxx --disable-java --disable-python \
    --disable-ruby --disable-csharp --disable-cocoa --disable-network --disable-vga \
    --disable-win32 --disable-conio && make -s -j4 -C caca && make -s -C caca install) >/tmp/caca.log 2>&1
  (cd toilet && patch -s -p1 </src/center.patch && AUTOMAKE="automake --foreign" autoreconf -fi \
    && PKG_CONFIG_PATH=/opt/newest/lib/pkgconfig ./configure -q --prefix=/opt/newest \
      --datadir=/usr/share && make -s -j4 && make -s install) >/tmp/toilet.log 2>&1
  export LD_LIBRARY_PATH=/opt/newest/lib

  for f in "${FIXTURE_FONTS[@]}"; do
    local file
    file=$(cd "$fix/fonts" && ls "$f".?lf)
    cmp -s "$fix/fonts/$file" "/usr/share/figlet/$file" || { echo "fixture font $file differs from the release's" >&2; exit 1; }
  done
  # The working directory's fonts are copies of mini.flf.
  for file in "$fix/here/mine.flf" "$fix/here/alt/wee.flf"; do
    cmp -s "$file" /usr/share/figlet/mini.flf || { echo "$file differs from the release's mini.flf" >&2; exit 1; }
  done

  mkdir -p "$out/expected" "$out/packaged" /tmp/empty
  : >/tmp/no-stdin
  : >"$out/cases.txt"
  cases
  if [[ ${ALL_FONTS:-} == 1 ]]; then
    mkdir -p "$out/fonts"
    cp /usr/share/figlet/*.?lf "$out/fonts/"
    local font i
    # `term` is the built-in font, whatever term.flf holds.
    for font in term $(cd /usr/share/figlet && ls *.flf *.tlf | sed 's/\.[ft]lf$//' | grep -vx term | sort -u); do
      for i in "${!TITLES[@]}"; do add "all-$font-$i" - - -f "$font" "${TITLES[$i]}"; done
    done
  fi
  local name cwd stdin args
  while IFS='|' read -r -a fields; do
    name=${fields[0]} cwd=${fields[1]} stdin=${fields[2]}
    args=()
    local field
    for field in "${fields[@]:3}"; do
      local arg
      printf -v arg '%b' "$field"
      args+=("$arg")
    done
    [[ $cwd == - ]] && cwd=/tmp/empty || cwd=$fix/$cwd
    [[ $stdin == - ]] && stdin=/tmp/no-stdin || stdin=$fix/stdin/$stdin
    run /opt/newest/bin "$out/expected/$name" "$cwd" "$stdin" "${args[@]}"
    run /usr/bin "$out/packaged/$name" "$cwd" "$stdin" "${args[@]}"
  done <"$out/cases.txt"
}

# run BINDIR OUTBASE CWD STDIN ARGS...: toilet as `toilet` (its argv[0] in
# getopt's messages), from BINDIR.
run() {
  local bin=$1 base=$2 cwd=$3 stdin=$4 code=0
  shift 4
  (cd "$cwd" && PATH=$bin:/usr/bin:/bin toilet "$@") <"$stdin" >"$base.out" 2>"$base.err.tmp" || code=$?
  { echo "code $code"; cat "$base.err.tmp"; } >"$base.err"
  rm -f "$base.err.tmp"
}

# add NAME CWD STDIN ARG...: one case, its arguments already escaped for %b.
add() {
  local IFS='|'
  echo "$*" >>/out/cases.txt
}

cases() {
  local font i t
  # Every fixture font and term, every title.
  for font in term "${FIXTURE_FONTS[@]}"; do
    for i in "${!TITLES[@]}"; do add "title-$font-$i" - - -f "$font" "${TITLES[$i]}"; done
  done
  # Edge titles: a tab, SGR colours, a cursor move, an erase, an emoji, a
  # long word, CJK, a newline in a word, leading spaces, a no-break space,
  # several words, an OSC, a form feed.
  local edges=('a\tb' 'x\e[31my\e[0mz' 'ab\e[2Dc' 'abcdef\e[3D\e[K' '🙂 ok' 'WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW' \
    '日本語テキスト' 'line1\nline2' '  lead' '\xc2\xa0nbsp' 'x\e]0;t\ay' 'a\f\nb' '\e[1;32mBold\e[22m it' '\e[7mneg\e[27m' 'שלום abc')
  for font in term ivrit standard smblock mono9 wideterm; do
    for i in "${!edges[@]}"; do add "edge-$font-$i" - - -f "$font" "${edges[$i]}"; done
  done
  add words-standard - - -f standard Salt box
  add words-term - - -f term one two three
  add invalid-utf8 - - -f term 'a\xffb\xc3'

  # The importer's controls, one a case, in the term font (each word is
  # imported on its own and only its first row is drawn): CR, BS, tab,
  # ESC ( B, OSCs whole and cut, each cursor move with and without its
  # number, ED and EL in each mode, DCH, ECH, save and restore, unknown,
  # private, intermediate and over-long sequences, a form feed, and
  # fullwidth characters under the cursor.
  local long99 long100
  long99=$(printf '0%.0s' {1..99})
  long100=$(printf '0%.0s' {1..100})
  local ctl=('ab\rc' 'abc\bd' '\bx' 'a\e(Bb' 'a\e(Cb' 'ab\e(' 'ab\e[' 'ab\e[1;'
    'x\e]12;ab\ay' 'x\e];t\ay' 'x\e]0t\ay' 'x\e]0;a\x01b\ay' 'x\e]0;t'
    'abcdef\e[1;3Hx' 'abcdef\e[;4fx' 'abcdef\e[Hx' 'abcdef\e[0;0Hx' 'abc\e[2;1Hzz\e[1;5Hq' 'abc\e[3Hx\e[1;2Hy'
    'ab\e[Bcd\e[Ax' 'ab\e[2Bcd\e[9Ax' 'ab\e[0Ax' 'ab\e[A\e[0Bx' 'ab\e[3Bc\e[2Ad\e[Ae'
    'a\e[3Cb' 'a\e[Cb' 'a\e[0Cb' 'abc\e[Dx' 'abc\e[9Dx' 'abc\e[0Dx'
    'abcdef\e[3Gx' 'abcdef\e[Gx' 'abcdef\e[0Gx'
    'ab\e[2dcd\e[1dx' 'ab\e[3dcd\e[dx' 'ab\e[0dx'
    'abcdef\e[3D\e[J' 'abcdef\e[3D\e[0Jx' 'abcdef\e[3D\e[1Jx' 'abcdef\e[2Jx' 'abcdef\e[3Jx'
    'abcdef\e[B\e[1Jx' 'abcdef\e[2;3H\e[1J' 'abcdef\e[2;3H\e[J\e[Hx' 'abcdef\e[3;3Hgh\e[2;2H\e[0J\e[1;5Hy'
    'abcdef\e[3D\e[1Kx' 'abcdef\e[3D\e[2Kx' 'abcdef\e[2K' 'abcdef\e[5Kx' 'abcdef\e[3D\e[0K'
    'abcdef\e[4D\e[P' 'abcdef\e[4D\e[2P' 'abcdef\e[4D\e[0P' 'abcdef\e[9P' 'abcdef\e[5P'
    'abcdef\e[4D\e[2X' 'abcdef\e[4D\e[Xy' 'abcdef\e[4D\e[0Xy' 'abcdef\e[2D\e[9X' 'abcdef\e[6D\e[1X'
    'ab\e[scd\e[ux' 'ab\e[ux' 'ab\e[3C\e[sx\e[Hy\e[uz'
    'ab\e[5Zc' 'ab\e[?25hc' 'ab\e[=1Dc' 'ab\e[<1Dc' 'ab\e[>1Dc' 'ab\e[;1Dc' 'ab\e[1 Dc' 'ab\e[1!"Dc'
    "ab\\e[${long99}1Dc" "ab\\e[${long100}1Dc" 'ab\e[4294967297Dc' 'ab\fc'
    '日\e[Dx' '日本\e[3Dx' 'ab\e[1;2H日' '日本\e[2D\e[P' 'x日\e[3D\e[1X' 'a日b\e[2K' '日本語\e[4D\e[K'
    '\tx' 'ab\tc' '\f\nb' 'abcdefghij\e]12;t\ay' 'abcdefghij\e[1 Dc' 'ab\e[1\x01cd' 'abcdef\e[2;1Hz\e[1;4H\e[0Jx'
    '\e[31mab\e[32mcd\e[33mef\e[4D\e[2P' '\e[31m日\e[32m本\e[33mx\e[3D\e[P')
  for i in "${!ctl[@]}"; do add "ctl-$i" - - -f term "${ctl[$i]}"; done
  # SGR: every colour range at both ends, bright, negative, concealed,
  # bold on each kind of colour, the resets, ignored codes and a number
  # past 32 bits; through the UTF-8 export and the ANSI one.
  local sgr=('\e[40ma\e[41mb\e[46mc\e[47md\e[49me' '\e[30ma\e[37mb\e[39mc' '\e[90ma\e[91mb\e[96mc\e[97md'
    '\e[100ma\e[101mb\e[106mc\e[107md' '\e[8ma\e[28mb' '\e[7;31;42ma\e[27mb' '\e[8;7;31mx\e[28my'
    '\e[1ma\e[22mb' '\e[1;94ma\e[1;34mb' '\e[1;7;31;42ma' '\e[1;8;31ma' '\e[31;44m\e[mx'
    '\e[38;5;1ma\e[48mb\e[4;5;9mc' '\e[0;1;7mx' '\e[4294967327mx' '\e[031;042mx\e[0;;1my' '\e[7ma\e[1mb'
    '\e[1;90mx')
  for i in "${!sgr[@]}"; do
    add "sgr-$i" - - -f term "${sgr[$i]}"
    add "sgr-ansi-$i" - - -f term -E ansi "${sgr[$i]}"
  done
  add sgr-standard - - -f standard '\e[1;31mS\e[7;44mb'
  # UTF-8 at its edges: cut, five- and six-byte forms, overlong and
  # surrogate forms, past U+10FFFF, C1 bytes; each length's first and
  # last value.
  local bad=('\xe6\x97x' '\xf0\x9f\x99x' '\xf8\x88\x80\x80\x80x' '\xfc\x84\x80\x80\x80\x80x' '\xc0\xafx'
    '\xed\xa0\x80x' '\xf4\x90\x80\x80x' '\x80\x9f\xa0x' '\xc2\x80\xe0\xa0\x80\xf0\x90\x80\x80'
    '\xdf\xbf\xef\xbf\xbf' '\xc3')
  for i in "${!bad[@]}"; do
    add "utf8-$i" - - -f term "${bad[$i]}"
    add "utf8-ansi-$i" - - -f term -E ansi "${bad[$i]}"
  done
  # The term font's wrap at the width: rows past the canvas's first
  # height, words, fullwidth characters, a row of exactly 80 cells.
  add wrap-term-3 - - -f term -w 3 abcdefgh
  add wrap-term-1 - - -f term -w 1 abcde
  add wrap-term-words - - -f term -w 2 ab cd ef
  add wrap-term-wide - - -f term -w 4 '日本語テ'
  add wrap-term-flop - - -f term -w 3 -F flop abcdefg
  add wrap-term-flop2 - - -f term -w 2 -F flop abcd
  add wrap-term-80 - - -f term -w 80 -E ansi --gay "$(printf 'x%.0s' {1..100})"
  add wrap-term-80-utf8 - - -f term -w 80 --metal "$(printf 'y%.0s' {1..100})"
  # The quarter turns on odd and even widths and heights, and the
  # filters after them (the turned canvas's handle moves what crop and
  # border draw); colours carried through each turn; fullwidth cells
  # through every transform.
  for font in term standard wideterm; do
    for t in Sbx Salt; do
      add "turn-$font-left-$t" - - -f "$font" -F left "$t"
      add "turn-$font-right-$t" - - -f "$font" -F right "$t"
    done
    for chain in left:border right:border left:crop right:crop gay:left metal:right left:left right:right:right:right \
      right:flip 180:left border:left border:right border:180 border:flip border:flop left:center \
      left:left:border right:right:border left:right:border right:left:border flip:gay 180:metal; do
      add "turn-$font-${chain//:/-}" - - -f "$font" -w 40 -F "$chain" Sbxy
    done
  done
  for f in flip flop 180 left right border crop gay metal center; do
    add "wide-term-$f" - - -f term -F "$f" '日本語 x'
    add "wide-term-odd-$f" - - -f term -F "$f" 'a日b'
  done
  for font in banner smshadow mini mnemonic; do add "flop-$font" - - -f "$font" -F flop Sb; done
  for f in flip:gay 180:gay; do add "wide-term-${f//:/-}" - - -f term -F "$f" '日本語 x'; done
  add center-one-short - - -f term -w 3 -F center Sb
  add ansi-cp437 - - -f term -E ansi 'Çüé░▒▓│┤'
  add ansi-border - - -f term -E ansi -F border Sb
  # atoi's sign and range; a long option's separate argument.
  add width-plus - - -f term -w +3 abcdef
  add width-space - - -f term -w ' 3' abcdef
  add width-huge - - -f term -w 99999999999999999999 abcdef
  add width-huge-neg - - -f term -w -99999999999999999999 abcdef
  add long-separate - - --font term --width 2 abcd

  # Options: each filter alone and chained, the render modes, the widths,
  # the exports kept, on fonts of each kind.
  for font in term ivrit standard mono9 smblock; do
    add "opt-$font-crop" - - -f "$font" -F crop 'Salt box'
    add "opt-$font-gay" - - -f "$font" --gay 'Salt box'
    add "opt-$font-metal" - - -f "$font" --metal 'Salt box'
    for f in flip flop rotate 180 border center; do add "opt-$font-$f" - - -f "$font" -F "$f" Saltbox; done
    add "opt-$font-left" - - -f "$font" -F left Sb
    add "opt-$font-right" - - -f "$font" -F right Sb
    add "opt-$font-chain" - - -f "$font" -F 'crop:border:gay' -F metal Saltbox
    add "opt-$font-c" - - -f "$font" -c Sb
    add "opt-$font-c100" - - -f "$font" -c -w 100 Sb
    add "opt-$font-w30" - - -f "$font" -w 30 'Saltbox Media Server'
    add "opt-$font-w0" - - -f "$font" -w 0 Sb
    add "opt-$font-wabc" - - -f "$font" -w abc Sb
    add "opt-$font-t" - - -f "$font" -t 'Saltbox Media Server Example'
    for m in s S k W o; do add "opt-$font-$m" - - -f "$font" "-$m" Saltbox; done
    add "opt-$font-utf8cr" - - -f "$font" -E utf8cr --gay Saltbox
    add "opt-$font-ansi" - - -f "$font" -E ansi --metal 'Salt é'
    add "opt-$font-utf8" - - -f "$font" -E utf8 Saltbox
  done
  # The default font, toilet's ascii9, and its stdin.
  add default-words - - Saltbox
  add default-stdin - lines.txt
  add stdin-term - lines.txt -f term
  add stdin-mini - lines.txt -f mini
  add stdin-long - long.txt -f term -w 2000
  add stdin-nul - nul.txt -f term
  # Informational runs.
  add help - - -h
  add help-long - - --help
  add version - - -v
  add info-0 - - -I 0
  add info-1 - - -I 1
  add info-3 - - -I 3 -f big
  add info-4 - - -w 7 -I4
  add info-9 - - -I 9
  add info-minus - - -I -1 -f term x
  add list-filters - - -F list
  add list-exports - - -E list
  # Refusals and errors.
  # troff is left out: toilet 0.3 crashes on it (SIGSEGV), sb refuses it.
  for e in svg html ps tga irc caca bbfr html3 bogus UTF8; do add "export-$e" - - -E "$e" x; done
  add irc - - --irc x
  add html - - --html x
  add filter-bogus - - -F bogus x
  add filter-partial - - -F 'crop:bogus' x
  add filter-prefix - - -F cropx x
  add filter-empty - - -F '::crop::' -f term x
  add getopt-invalid - - -z
  add getopt-missing - - -f
  add getopt-unknown - - --zz
  add getopt-unknown-value - - --zz=1
  add getopt-ambiguous - - --f
  add getopt-ambiguous-h - - --h
  add getopt-no-arg - - --help=x
  add getopt-needs-arg - - --font
  add getopt-help-first - - -h -z
  add getopt-error-first - - -z -h
  add long-prefix - - --fo=term x
  add long-metal - - --met -f term x
  add attached - - -fterm x
  add dashdash - - -f term -- -x
  add permuted - - x -f term y
  add clustered - - -tSfterm x
  # Fonts by path and from the working directory.
  add cwd-font here - -f mine x
  add cwd-dot here - -f ./mine x
  add cwd-dir here - -d alt -f wee x
  add cwd-missing-dir here - -d nowhere -f nofont x
  add font-missing - - -f nofont x
  add font-with-suffix - - -f mini.flf x
  # -S keeps the smush rule the default mode set (libcaca's order of
  # settings): on fonts with old layout 0 and full layout 128, Ubuntu's
  # and an invented one.
  for font in mini smshadow; do add "smush-$font" - - -f "$font" -S 'Hl|| lH x'; done
  add smush-flat here - -f flat -S 'Hl|lxH'
  add default-flat here - -f flat 'Hl|lxH'
  # Invented fonts (here/h*.flf, one glyph a character): headers at
  # the edges of sscanf's reading and of the layout checks, each layout's
  # mode and smush rule, a line length shorter than the glyphs, hardblanks
  # at the glyphs' edges, glyphs in colours, fullwidth ones too, one
  # whose line length ends inside a fullwidth glyph, and one glyph short
  # of the required ones.
  local text='Sb[]_\x7c0!/\\><'
  for font in hspace hhb6 hhb7 hx htf hhex hoct hdec hplus h0x hnone hold64 hfull32767 hfull32768 hfull128 \
    hfull192 hfull320 hkern hsmush hsmushall hoverlap hfive hcomments hnarrow hblank32 hblank1 hcolour hwide hwedge \
    hshort; do
    add "font-$font" here - -f "$font" "$text"
  done
  for font in hhex hoct hdec hplus hoverlap hnarrow hblank32 hblank1 hsmush hcolour; do
    add "font-$font-S" here - -f "$font" -S "$text"
  done
  for m in k W o; do
    add "font-hcolour-$m" here - -f hcolour "-$m" "$text"
    add "font-hwide-$m" here - -f hwide "-$m" "$text"
  done
  add font-hcolour-wrap here - -f hcolour -w 7 "$text"
  add font-hwide-wrap here - -f hwide -w 7 "$text"
  add font-hwide-gay here - -f hwide --gay -F flip "$text"
  # FIGfonts wrapped by glyph at the width over several rows.
  for font in standard mini smshadow ivrit banner; do
    for w in 20 25; do add "wrap-$font-$w" - - -f "$font" -w "$w" 'Saltbox Media Server Example'; done
  done
}

main() {
  local release=$1 out=$2 all=${3:-}
  [[ -e $out ]] && { echo "$out exists" >&2; exit 2; }
  mkdir -p "$out"
  local here fix
  here=$(cd "$(dirname "$0")" && pwd)
  fix=$here/fixtures
  local name=${CAPTURE_PREFIX:-toilet-capture}-$release
  # shellcheck disable=SC2086 # options are words
  docker run --rm --name "$name" ${CAPTURE_DOCKER_OPTS:-} \
    -e ALL_FONTS="$([[ $all == --all-fonts ]] && echo 1 || echo 0)" \
    -v "$here/capture.sh:/capture.sh:ro" -v "$fix:/fix:ro" -v "$(cd "$out" && pwd):/out" \
    "ubuntu:$release" bash /capture.sh --inside
  # The cases' own inputs for the golden test.
  local dir
  for dir in here stdin; do if [[ -d $fix/$dir ]]; then cp -r "$fix/$dir" "$out/"; fi; done
  [[ -d $out/fonts ]] || cp -r "$fix/fonts" "$out/fonts"
  local total=0 same=0 n
  while IFS='|' read -r n _; do
    total=$((total + 1))
    if cmp -s "$out/expected/$n.out" "$out/packaged/$n.out" && cmp -s "$out/expected/$n.err" "$out/packaged/$n.err"; then
      same=$((same + 1))
    else
      echo "differs from the release's toilet: $n"
    fi
  done <"$out/cases.txt"
  echo "ubuntu:$release: $same of $total cases as the release's toilet prints them"
}

if [[ ${1:-} == --inside ]]; then inside; else main "$@"; fi
