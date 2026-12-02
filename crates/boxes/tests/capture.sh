#!/usr/bin/env bash
# The goldens for sb-boxes (boxes spec, Testing Strategy): boxes 2.3.2,
# built from source in a throwaway container of an Ubuntu release, run on
# invented inputs and design files, and on that release's design file.
#
#   [CAPTURE_PREFIX=name] [CAPTURE_DOCKER_OPTS=options] \
#     crates/boxes/tests/capture.sh RELEASE OUT [--all-designs]
#
# RELEASE is 22.04, 24.04 or 26.04; OUT a new directory. The container
# ($CAPTURE_PREFIX-<release>, default boxes-capture-<release>; run with
# --rm and $CAPTURE_DOCKER_OPTS, for example --cpuset-cpus=0-3) installs
# the release's boxes package (its /etc/boxes/boxes-config and its
# program), builds boxes v2.3.2 (commit cebddf7) with Debian's
# GLOBALCONF, and writes into OUT:
# - cases.txt: one case a line,
#   `name|design|stdin|colour|boxes|home|xdg|global`: the design for -d
#   (escaped for printf's %b), the text (a file under stdin/, or `-` for
#   none), `c` for --color or `n` for --no-color, then BOXES, HOME and
#   XDG_CONFIG_HOME (a path relative to crates/boxes, `-` unset, `~` set
#   and empty) and the global locations (`-` none, a set under
#   fixtures/global/, `@release` for the release's own file);
# - expected/<name>.out (stdout) and expected/<name>.err (`code N` on its
#   first line, then stderr), from boxes 2.3.2 under LANG=C.UTF-8: the
#   goldens;
# - packaged-C/ and packaged-UTF8/, the release's own boxes under LANG=C
#   and LANG=C.UTF-8, and a summary of where they differ from the
#   goldens (for the records, not committed);
# - with --all-designs, a case for every design of the release's file and
#   every text, that file in release/ and the texts in stdin/ (the
#   matrix: the golden test run with SB_BOXES_GOLDEN=OUT compares
#   sb-boxes with them).
# It fails when a committed design file differs from its release's file.
# 22.04's file (GPL-2.0-only) stays in OUT, outside the repository.
#
# Every input is invented; nothing from the host goes in (CLAUDE.md,
# "Public repository rules"). The cases run in /crate, so the paths they
# name are crates/boxes' own, as the golden test runs them.
set -euo pipefail

BOXES_REPO=https://github.com/ascii-boxes/boxes
BOXES_TAG=v2.3.2
BOXES_COMMIT=cebddf7abf4d6a5e0846678263f9e420424b57bd

# sb-go's 59 designs (crates/motd/src/banner.rs, TYPES).
TYPES=(ada-box ada-cmt bear boxquote boy c c-cmt c-cmt2 caml capgirl cat cc columns diamonds dog f90-box
  f90-cmt face fence girl headline html html-cmt ian_jones important important2 important3 java-cmt javadoc
  jstone lisp-cmt mouse normand nuke parchment peek pound-cmt right santa scroll scroll-akn shell simple
  spring stark1 stark2 stone sunset tex-box tex-cmt twisted underline unicornsay unicornthink vim-box vim-cmt
  weave whirly xes)
# The texts each design draws: toilet's output for the toilet goldens'
# titles, and invented edge cases (fixtures/stdin/).
TEXTS=(ivrit-saltbox standard-mediabox mini-example smblock-gruesse mixed-ws unicode emoji emoji-vs zwj invalid)
D=tests/fixtures/designs

inside() {
  local out=/out
  apt-get update -qq >/tmp/apt.log 2>&1
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
    boxes git ca-certificates build-essential flex bison libunistring-dev libpcre2-dev libncurses-dev \
    >>/tmp/apt.log 2>&1
  mkdir -p /src && cd /src
  git clone -q "$BOXES_REPO"
  git -C boxes checkout -q "$BOXES_TAG"
  [[ $(git -C boxes rev-parse HEAD) == "$BOXES_COMMIT" ]] || { echo "boxes: $BOXES_TAG moved" >&2; exit 1; }
  make -C boxes GLOBALCONF=/etc/boxes/boxes-config >/tmp/make.log 2>&1 || { tail -20 /tmp/make.log >&2; exit 1; }
  mkdir -p /opt/newest/bin /opt/packaged/bin
  cp boxes/out/boxes /opt/newest/bin/boxes
  cp /usr/bin/boxes /opt/packaged/bin/boxes
  cp /etc/boxes/boxes-config /tmp/release-config

  local release
  release=$(. /etc/os-release && echo "$VERSION_ID")
  if [[ -f /crate/$D/boxes-config-$release ]]; then
    cmp -s "/crate/$D/boxes-config-$release" /tmp/release-config \
      || { echo "$D/boxes-config-$release differs from the release's file" >&2; exit 1; }
  fi
  # --color and --no-color came with boxes 2.3.
  PACKAGED_COLOUR=0
  if /opt/packaged/bin/boxes -h 2>&1 | grep -q -- --no-color; then PACKAGED_COLOUR=1; fi

  mkdir -p "$out/expected" "$out/packaged-C" "$out/packaged-UTF8"
  : >"$out/cases.txt"
  cases
  if [[ ${ALL_DESIGNS:-} == 1 ]]; then
    mkdir -p "$out/release"
    cp /tmp/release-config "$out/release/boxes-config"
    local design t
    for design in $(awk 'tolower($1) == "box" { sub(/,.*/, "", $2); print $2 }' /tmp/release-config); do
      for t in "${TEXTS[@]}"; do add "all-$design-$t" "$design" "$t.txt" n - - - @release; done
      add "all-$design-gay-c" "$design" gay-saltbox.txt c - - - @release
      add "all-$design-gay-n" "$design" gay-saltbox.txt n - - - @release
    done
  fi
  local name design stdin colour boxes home xdg global
  while IFS='|' read -r name design stdin colour boxes home xdg global; do
    printf -v design '%b' "$design"
    setup_global "$global"
    run /opt/newest/bin 1 C.UTF-8 "$out/expected/$name" "$design" "$stdin" "$colour" "$boxes" "$home" "$xdg"
    run /opt/packaged/bin "$PACKAGED_COLOUR" C "$out/packaged-C/$name" "$design" "$stdin" "$colour" "$boxes" "$home" "$xdg"
    run /opt/packaged/bin "$PACKAGED_COLOUR" C.UTF-8 "$out/packaged-UTF8/$name" "$design" "$stdin" "$colour" "$boxes" "$home" "$xdg"
  done <"$out/cases.txt"
}

# setup_global SET: the global locations as the case names them.
CURRENT_GLOBAL=
setup_global() {
  [[ $1 == "$CURRENT_GLOBAL" ]] && return
  CURRENT_GLOBAL=$1
  rm -rf /etc/boxes /etc/xdg/boxes /usr/local/share/boxes /usr/share/boxes
  case $1 in
    -) ;;
    @release) mkdir -p /etc/boxes && cp /tmp/release-config /etc/boxes/boxes-config ;;
    *)
      local src=/crate/tests/fixtures/global/$1 pair
      if [[ -f $src/boxes-config ]]; then mkdir -p /etc/boxes && cp "$src/boxes-config" /etc/boxes/; fi
      for pair in xdg:/etc/xdg/boxes local:/usr/local/share/boxes share:/usr/share/boxes; do
        if [[ -d $src/${pair%%:*} ]]; then mkdir -p "${pair#*:}" && cp -a "$src/${pair%%:*}/." "${pair#*:}/"; fi
      done
      ;;
  esac
}

# run BINDIR COLOURFLAGS LANG OUTBASE DESIGN STDIN COLOUR BOXES HOME XDG:
# boxes as sb calls it, under an empty environment but the case's.
run() {
  local bin=$1 flags=$2 lang=$3 base=$4 design=$5 stdin=$6 colour=$7 code=0
  local -a env=(PATH=/usr/bin:/bin "LANG=$lang") args=(-d "$design" -a hc -p h8)
  local var value
  for var in BOXES:$8 HOME:$9 XDG_CONFIG_HOME:${10}; do
    value=${var#*:}
    [[ $value == - ]] && continue
    [[ $value == '~' ]] && value=
    env+=("${var%%:*}=$value")
  done
  if [[ $flags == 1 ]]; then
    [[ $colour == c ]] && args+=(--color) || args+=(--no-color)
  fi
  [[ $stdin == - ]] && stdin=/tmp/no-stdin || stdin=/crate/tests/fixtures/stdin/$stdin
  : >/tmp/no-stdin
  (cd /crate && env -i "${env[@]}" "$bin/boxes" "${args[@]}") <"$stdin" >"$base.out" 2>"$base.err.tmp" || code=$?
  { echo "code $code"; cat "$base.err.tmp"; } >"$base.err"
  rm -f "$base.err.tmp"
}

# add NAME DESIGN STDIN COLOUR BOXES HOME XDG GLOBAL: one case.
add() {
  local IFS='|'
  echo "$*" >>/out/cases.txt
}

cases() {
  local d t
  # sb-go's designs: every text in 26.04's file, a few in 24.04's.
  for d in "${TYPES[@]}"; do
    for t in "${TEXTS[@]}"; do add "d26-$d-$t" "$d" "$t.txt" n "$D/boxes-config-26.04" - - -; done
    add "d26-$d-gay-c" "$d" gay-saltbox.txt c "$D/boxes-config-26.04" - - -
    add "d26-$d-gay-n" "$d" gay-saltbox.txt n "$D/boxes-config-26.04" - - -
    add "d24-$d-ivrit-saltbox" "$d" ivrit-saltbox.txt n "$D/boxes-config-24.04" - - -
    add "d24-$d-emoji-vs" "$d" emoji-vs.txt n "$D/boxes-config-24.04" - - -
    add "d24-$d-gay-c" "$d" gay-saltbox.txt c "$D/boxes-config-24.04" - - -
  done
  # Texts at their edges, in Saltbox's default design.
  for t in short no-newline words nul cr control long split; do add "text-$t" parchment "$t.txt" n "$D/boxes-config-26.04" - - -; done
  add text-empty parchment - n "$D/boxes-config-26.04" - - -
  add text-sgr-c parchment sgr.txt c "$D/boxes-config-26.04" - - -
  add text-sgr-n parchment sgr.txt n "$D/boxes-config-26.04" - - -
  # Emoji sequences at boxes' width rules' edges: keycaps with and
  # without VS16, VS16 on a non-emoji and on a default-text emoji, a
  # modifier after VS16 and alone, ZWJ sequences of modifiers and of
  # emoji with VS16 or a modifier, a ZWJ before a non-emoji and at the end.
  for d in parchment boxquote; do add "text-emoji-more-$d" "$d" emoji-more.txt n "$D/boxes-config-26.04" - - -; done
  # Trailing blanks before and between escape sequences.
  add text-trailing-c parchment trailing.txt c "$D/boxes-config-26.04" - - -
  add text-trailing-n parchment trailing.txt n "$D/boxes-config-26.04" - - -
  # The grammar's designs, aliases in any case.
  for d in plain multi mlt multi-alias MULTI corners lonely topless fixed toggle indent-text indent-none \
    indent-capital pads delims wide coloured free bad-utf8 tabbed crlf tall nosuch; do
    add "grammar-$d-short" "$d" short.txt n "$D/grammar.cfg" - - -
    add "grammar-$d-mixed" "$d" mixed-ws.txt n "$D/grammar.cfg" - - -
  done
  add grammar-coloured-c coloured sgr.txt c "$D/grammar.cfg" - - -
  add grammar-coloured-n coloured sgr.txt n "$D/grammar.cfg" - - -
  add grammar-w-umlaut 'w\xc3\xb6rter' short.txt n "$D/grammar.cfg" - - -
  add grammar-crlf-file crlf short.txt n "$D/crlf.cfg" - - -
  # Replace rules.
  for d in groups named cases forcing conditional escapes classes bounds empties lazy look anchors widen; do
    add "rules-$d" "$d" words.txt n "$D/rules.cfg" - - -
  done
  add rules-empties-mixed empties mixed-ws.txt n "$D/rules.cfg" - - -
  # Each replacement form at its edges: conditionals' texts with escapes,
  # quotes, case forcing and nesting; a `$`, `${`, `$<` or backslash cut
  # by the end; group numbers past the groups; `\g`, `\c` and the digits'
  # group-or-octal rule.
  for d in whole angle quote backrefs codes nested titles mark twelve condset condesc condquote condcase \
    condcasetail condnest conddollar condunclosed condbad condempty condshort condescend dollarend dollarin \
    bracend angleend angleopen angledigit markopen markother groupsall group13 group3of2 group10of2 gfirst \
    gname gbad ctrl ctrlend octal bigdigit escend quoteend quoteopen hexes quoteE condquote2 condquote3 condquoteend \
    conddollarend gpart gname2 ctrlwide; do
    add "replacements-$d" "$d" letters.txt n "$D/replacements.cfg" - - -
  done
  add rules-anchors-empty anchors - n "$D/rules.cfg" - - -
  for d in nogroup unset badescape; do add "rule-errors-$d" "$d" words.txt n "$D/rule-errors.cfg" - - -; done
  add rule-errors-unclosed unclosed words.txt n "$D/rule-errors.cfg" - - -
  add rule-errors-unclosed-empty unclosed - n "$D/rule-errors.cfg" - - -
  # boxes' messages, one fault a design.
  for d in differs nosample twosamples dupshape noshape unequal heights widths ghost corner stiff adjoining \
    lostelastic sideways crvalue crshape emptyline zerowidth padnotes tagnotes syntax noend after quirk twice \
    good alias-one Alias-Two nosuch; do
    add "errors-$d" "$d" short.txt n "$D/errors.cfg" - - -
  done
  add errors-umlaut 'gr\xc3\xb6\xc3\x9fe' short.txt n "$D/errors.cfg" - - -
  # The scanner.
  for d in first second good; do add "lex-strings-$d" "$d" short.txt n "$D/lex-strings.cfg" - - -; done
  for d in bad custom; do add "lex-delims-$d" "$d" short.txt n "$D/lex-delims.cfg" - - -; done
  for d in empty midline spaced blankonly; do add "lex-sample-$d" "$d" short.txt n "$D/lex-sample.cfg" - - -; done
  add lex-eof tail short.txt n "$D/lex-eof.cfg" - - -
  add lex-eof-ok tail short.txt n "$D/lex-eof-ok.cfg" - - -
  add lex-jam good short.txt n "$D/lex-jam.cfg" - - -
  add lex-bom good short.txt n "$D/lex-bom.cfg" - - -
  add lex-bom-space good short.txt n "$D/lex-bom-space.cfg" - - -
  add lex-comment-eof plain short.txt n "$D/lex-comment-eof.cfg" - - -
  for d in keyval good; do add "lex-illegal-$d" "$d" short.txt n "$D/lex-illegal.cfg" - - -; done
  add lex-nul good short.txt n "$D/lex-nul.cfg" - - -
  for t in rule reverse tag shape sample parent; do add "illegal-$t" a short.txt n "$D/illegal-$t.cfg" - - -; done
  add lex-empty-file good short.txt n "$D/empty.cfg" - - -
  add lex-syntax-only good short.txt n "$D/syntax-only.cfg" - - -
  # Parent configs.
  for d in child shared only-a broken nosuch; do add "parent-chain-$d" "$d" short.txt n "$D/parent-chain.cfg" - - -; done
  add parent-global global-one short.txt n "$D/parent-global.cfg" - - set1
  add parent-global-local local short.txt n "$D/parent-global.cfg" - - set1
  add parent-global-none local short.txt n "$D/parent-global.cfg" - - -
  add parent-bad good short.txt c "$D/parent-bad.cfg" - - -
  add parent-bad-n good short.txt n "$D/parent-bad.cfg" - - -
  add parent-dir good short.txt n "$D/parent-dir.cfg" - - -
  # The lookup, step by step (fixtures/lookup/ and fixtures/global/).
  local L=tests/fixtures/lookup
  add lookup-none where short.txt n - - - -
  add lookup-boxes-file where short.txt n "$L/boxes-file.cfg" "$L/home-dot" - set1
  add lookup-boxes-dir where short.txt n "$L/boxes-dir" - - set1
  add lookup-boxes-dir-slash where short.txt n "$L/boxes-dir/" - - -
  add lookup-boxes-missing where short.txt n "$L/none" "$L/home-dot" - set1
  add lookup-boxes-empty-dir where short.txt n "$L/empty-dir" - - set1
  add lookup-boxes-set-empty where short.txt n '~' - - set1
  add lookup-home-dot where short.txt n - "$L/home-dot" "$L/xdg" set1
  add lookup-xdg where short.txt n - "$L/home-config" "$L/xdg" set1
  add lookup-home-config where short.txt n - "$L/home-config" - set1
  add lookup-home-dirname where short.txt n - "$L/home-dirname" - set1
  add lookup-home-empty where short.txt n - "$L/empty-dir" "$L/empty-dir" set1
  add lookup-home-set-empty where short.txt n - '~' - set1
  add lookup-global-file where short.txt n - - - set1
  add lookup-global-dirs where short.txt n - - - dirs
  add lookup-global-share where short.txt n - - - share-only
  add lookup-global-unknown nosuch short.txt n - - - set1
}

main() {
  local release=$1 out=$2 all=${3:-}
  [[ -e $out ]] && { echo "$out exists" >&2; exit 2; }
  mkdir -p "$out"
  local here fix
  here=$(cd "$(dirname "$0")" && pwd)
  fix=$here/fixtures
  local name=${CAPTURE_PREFIX:-boxes-capture}-$release
  # shellcheck disable=SC2086 # options are words
  docker run --rm --name "$name" ${CAPTURE_DOCKER_OPTS:-} \
    -e ALL_DESIGNS="$([[ $all == --all-designs ]] && echo 1 || echo 0)" \
    -v "$here/capture.sh:/capture.sh:ro" -v "$fix:/crate/tests/fixtures:ro" -v "$(cd "$out" && pwd):/out" \
    "ubuntu:$release" bash /capture.sh --inside
  # The cases' own texts for the golden test.
  cp -r "$fix/stdin" "$out/"
  local total=0 c=0 u=0 n
  while IFS='|' read -r n _; do
    total=$((total + 1))
    if cmp -s "$out/expected/$n.out" "$out/packaged-UTF8/$n.out" && cmp -s "$out/expected/$n.err" "$out/packaged-UTF8/$n.err"; then
      u=$((u + 1))
    else
      echo "differs from the release's boxes under C.UTF-8: $n"
    fi
    if cmp -s "$out/expected/$n.out" "$out/packaged-C/$n.out" && cmp -s "$out/expected/$n.err" "$out/packaged-C/$n.err"; then
      c=$((c + 1))
    fi
  done <"$out/cases.txt"
  echo "ubuntu:$release: $u of $total cases as the release's boxes prints them under C.UTF-8, $c under C"
}

if [[ ${1:-} == --inside ]]; then inside; else main "$@"; fi
