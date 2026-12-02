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
